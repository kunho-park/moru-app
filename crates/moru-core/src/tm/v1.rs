//! v1's translation memory, brought into this one.
//!
//! v1 (the Python engine) kept one `tm.sqlite3` keyed by target locale only;
//! every source was English. It lived in platformdirs'
//! `user_data_dir("moru", "moru")`:
//!
//! - Windows: `%LOCALAPPDATA%\moru\moru\tm.sqlite3`
//! - macOS: `~/Library/Application Support/moru/tm.sqlite3`
//! - Linux: `$XDG_DATA_HOME/moru/tm.sqlite3`, else
//!   `~/.local/share/moru/tm.sqlite3`
//!
//! On macOS and Linux that is moru's own data directory, which is why this
//! memory is a different file (`memory.sqlite3`). Rows keep their glossary
//! version, origin and key scope and land under `en_us → <target>`; the
//! import never replaces rows already in the new memory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;

use super::{Tm, TmError, is_cacheable_pair, now};
use crate::glossary::store::is_locale;

/// The source every v1 row was translated from.
pub const V1_SOURCE: &str = "en_us";

/// v1's file name inside its data directory.
pub const V1_FILE: &str = "tm.sqlite3";

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct V1Import {
    /// Rows in the v1 file.
    pub read: usize,
    /// Rows newly inserted.
    pub imported: usize,
    /// Rows carrying no translation, for an invalid target, or already present.
    pub skipped: usize,
    /// `en_us→<target>` -> rows written.
    pub by_pair: BTreeMap<String, usize>,
}

/// Where v1 kept its memory on `os` (`std::env::consts::OS` values), given
/// an environment lookup.
pub fn default_path_for(os: &str, env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let env = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    let dir = match os {
        "windows" => env("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("moru").join("moru")),
        "macos" => env("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("moru")
        }),
        _ => env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".local").join("share")))
            .map(|dir| dir.join("moru")),
    }?;
    Some(dir.join(V1_FILE))
}

/// Where v1 kept its memory on this machine.
pub fn default_path() -> Option<PathBuf> {
    default_path_for(std::env::consts::OS, |name| std::env::var(name).ok())
}

/// Whether `conn` holds v1's table: `tm_entries` without a source locale.
pub(super) fn is_v1_schema(conn: &Connection) -> Result<bool, rusqlite::Error> {
    let columns = table_columns(conn)?;
    Ok(!columns.is_empty() && !columns.iter().any(|column| column == "source_lang"))
}

fn table_columns(conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
    conn.prepare("SELECT name FROM pragma_table_info('tm_entries')")?
        .query_map([], |row| row.get(0))?
        .collect()
}

/// Copy every row of v1's memory at `path` into `memory`.
pub fn import(memory: &Tm, path: &Path) -> Result<V1Import, TmError> {
    if !path.is_file() {
        return Err(TmError::Io {
            path: path.to_owned(),
            error: std::io::Error::from(std::io::ErrorKind::NotFound),
        });
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if !is_v1_schema(&conn)? {
        return Err(TmError::Format(format!(
            "{} is not a v1 translation memory",
            path.display()
        )));
    }
    let scope = if table_columns(&conn)?
        .iter()
        .any(|column| column == "key_scope")
    {
        "key_scope"
    } else {
        "''"
    };
    let sql = format!(
        "SELECT target_lang, glossary_version, origin, {scope}, source_text, translated_text
         FROM tm_entries"
    );
    let mut select = conn.prepare(&sql)?;
    let mut rows = select.query([])?;
    let mut dest = memory.conn();
    let tx = dest.transaction()?;
    let mut insert = tx.prepare(
        "INSERT INTO tm_entries (source_lang, target_lang, glossary_version, origin,
              key_scope, source_text, translated_text, created_at, updated_at)
         VALUES ('en_us', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT (source_lang, target_lang, source_text, glossary_version) DO NOTHING",
    )?;
    let stamp = now();
    let mut report = V1Import::default();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let text = |index| {
            row.get_ref(index)?.as_str().map_err(|_| {
                TmError::Format(format!("expected text in column {index} of tm_entries"))
            })
        };
        let target = text(0)?;
        let source = text(4)?;
        let translated = text(5)?;
        report.read += 1;
        if !is_locale(target)
            || target == V1_SOURCE
            || !is_cacheable_pair(target, source, translated)
        {
            continue;
        }
        if insert.execute(params![
            target,
            text(1)?,
            text(2)?,
            text(3)?,
            source,
            translated,
            stamp
        ])? != 0
        {
            report.imported += 1;
            if let Some(count) = counts.get_mut(target) {
                *count += 1;
            } else {
                counts.insert(target.to_owned(), 1);
            }
        }
    }
    drop(insert);
    tx.commit()?;
    report.skipped = report.read - report.imported;
    report.by_pair = counts
        .into_iter()
        .map(|(target, n)| (format!("{V1_SOURCE}→{target}"), n))
        .collect();
    Ok(report)
}
