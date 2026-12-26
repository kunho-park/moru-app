//! Translation memory: an exact-match cache in one SQLite file. A hit skips
//! the model call entirely.
//!
//! Rows are keyed by language pair, source text and a version, so an en_us →
//! ko_kr memory never answers a de_de → ko_kr lookup. A machine row's version
//! says how the text was asked for and which agreed names it mentions; who
//! writes and reads them decides what it is made of. Community and hand-made
//! rows sit under [`SHARED_VERSION`] and are consulted on every lookup.
//!
//! Precedence per entry: a human's row beats a machine row valid under this
//! run's glossary, which beats a community row approved against no local
//! glossary at all. A row is only served to keys its `key_scope` covers, and
//! a pair that carries no translation is neither stored nor served
//! ([`is_cacheable_pair`]).
//!
//! v1 kept its memory under another schema; [`v1::import`] brings it over.

#[cfg(test)]
mod tests;
pub mod v1;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::entry::translation_filler;
use crate::glossary::{LangPair, key_scope_covers, normalize_key_scope};
use crate::placeholder;

/// Glossary version of rows that hold under any glossary: community
/// snapshots and hand translations.
pub const SHARED_VERSION: &str = "shared";

/// `origin` of a hand translation.
pub const MANUAL_ORIGIN: &str = "manual";
/// `origin` of a machine translation cached by a run.
pub const LOCAL_ORIGIN: &str = "local";
/// `origin` of one a reviewer model read over; it ranks with the others.
pub const REVIEWED_ORIGIN: &str = "reviewed";
/// `origin` of a row merged from moru.gg's shared TM snapshot.
pub const COMMUNITY_ORIGIN: &str = "community";

/// Serving precedence. An origin written by a future build ranks with
/// `local` rather than outranking a human edit.
fn origin_rank(origin: &str) -> u8 {
    match origin {
        MANUAL_ORIGIN => 3,
        COMMUNITY_ORIGIN | "vanilla" => 1,
        _ => 2,
    }
}

/// Patterns are stored joined by the unit separator, which no dotted glob
/// holds; "" is the unscoped row.
const SCOPE_SEPARATOR: char = '\x1f';

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS tm_entries (
    source_lang TEXT NOT NULL,
    target_lang TEXT NOT NULL,
    glossary_version TEXT NOT NULL,
    source_text TEXT NOT NULL,
    translated_text TEXT NOT NULL,
    origin TEXT NOT NULL DEFAULT 'local',
    key_scope TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (source_lang, target_lang, source_text, glossary_version)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS tm_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

const UPSERT: &str = "
INSERT INTO tm_entries (source_lang, target_lang, glossary_version, source_text,
    translated_text, origin, key_scope, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
ON CONFLICT (source_lang, target_lang, source_text, glossary_version) DO UPDATE SET
    translated_text = excluded.translated_text,
    origin = excluded.origin,
    key_scope = excluded.key_scope,
    updated_at = excluded.updated_at
";

#[derive(Debug)]
pub enum TmError {
    Sqlite(rusqlite::Error),
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
    /// An import file that is not a TM export or snapshot body.
    Format(String),
    /// The file is v1's memory, which this schema cannot open in place.
    V1Database(PathBuf),
}

impl fmt::Display for TmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TmError::Sqlite(error) => write!(f, "translation memory: {error}"),
            TmError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            TmError::Format(message) => write!(f, "translation memory import: {message}"),
            TmError::V1Database(path) => write!(
                f,
                "{} is a v1 translation memory; import it with `moru tm import-v1` instead",
                path.display()
            ),
        }
    }
}

impl std::error::Error for TmError {}

impl From<rusqlite::Error> for TmError {
    fn from(error: rusqlite::Error) -> Self {
        TmError::Sqlite(error)
    }
}

/// Whether `(source, translated)` may be cached. A cache row is permanent,
/// so a pair carrying no translation would pin the string to its degenerate
/// form: a blank source, a target that is untranslated filler (the same
/// rule that rejects copied lang files), or a target still holding
/// protected tokens. Refused on write and never served on read, so rows
/// written before the gate are inert without a migration.
fn is_cacheable_pair(target_locale: &str, source: &str, translated: &str) -> bool {
    !source.trim().is_empty()
        && translation_filler(target_locale, source, translated).is_none()
        && placeholder::tokens(translated).next().is_none()
}

/// Pair, source and glossary version of every row [`is_cacheable_pair`]
/// rejects.
fn degenerate_keys(conn: &Connection) -> rusqlite::Result<Vec<(String, String, String, String)>> {
    let mut select = conn.prepare(
        "SELECT source_lang, target_lang, source_text, glossary_version, translated_text
         FROM tm_entries",
    )?;
    select
        .query_map([], |row| {
            Ok((
                (
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ),
                row.get::<_, String>(4)?,
            ))
        })?
        .filter_map(|row| match row {
            Ok((key, translated)) if !is_cacheable_pair(&key.1, &key.2, &translated) => {
                Some(Ok(key))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

fn encode_scope<S: AsRef<str>>(scope: &[S]) -> String {
    normalize_key_scope(scope).join(&SCOPE_SEPARATOR.to_string())
}

fn decode_scope(stored: &str) -> Vec<&str> {
    if stored.is_empty() {
        Vec::new()
    } else {
        stored.split(SCOPE_SEPARATOR).collect()
    }
}

/// A row selected as translation, scope, origin and version.
fn read_row(row: &rusqlite::Row<'_>, source: String) -> rusqlite::Result<TmRow> {
    let scope: String = row.get(1)?;
    Ok(TmRow {
        source,
        target: row.get(0)?,
        key_scope: decode_scope(&scope)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        origin: row.get(2)?,
        glossary_version: row.get(3)?,
    })
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

fn pair_meta(prefix: &str, pair: &LangPair) -> String {
    format!("{prefix}:{}:{}", pair.source, pair.target)
}

/// `tm_meta` key of the last merged shared-TM snapshot version of a pair.
pub fn shared_version_meta(pair: &LangPair) -> String {
    pair_meta("last_shared_version", pair)
}

/// `tm_meta` key of the last merged glossary snapshot version of a pair.
pub fn glossary_version_meta(pair: &LangPair) -> String {
    pair_meta("community_glossary_version", pair)
}

/// One row as exported and imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TmRow {
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub key_scope: Vec<String>,
    #[serde(default = "default_import_origin")]
    pub origin: String,
    #[serde(default = "default_import_version")]
    pub glossary_version: String,
}

impl TmRow {
    /// Which of several rows is served: the highest.
    pub fn rank(&self) -> u8 {
        origin_rank(&self.origin)
    }

    pub fn covers(&self, key: &str) -> bool {
        key_scope_covers(&self.key_scope, key)
    }
}

fn default_import_origin() -> String {
    COMMUNITY_ORIGIN.to_owned()
}

fn default_import_version() -> String {
    SHARED_VERSION.to_owned()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TmStats {
    pub total_entries: u64,
    pub by_origin: BTreeMap<String, u64>,
    /// `source→target` -> entries.
    pub by_pair: BTreeMap<String, u64>,
    /// `source→target` -> last merged shared snapshot version.
    pub last_shared_versions: BTreeMap<String, String>,
}

/// The translation memory. One connection behind a lock: every operation
/// is a short point read or write.
pub struct Tm {
    conn: Mutex<Connection>,
    path: Option<PathBuf>,
}

impl fmt::Debug for Tm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tm").field("path", &self.path).finish()
    }
}

impl Tm {
    pub fn open(path: impl AsRef<Path>) -> Result<Tm, TmError> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| TmError::Io {
                path: parent.to_owned(),
                error,
            })?;
        }
        let conn = Connection::open(path)?;
        Tm::init(conn, Some(path.to_owned()))
    }

    pub fn open_in_memory() -> Result<Tm, TmError> {
        Tm::init(Connection::open_in_memory()?, None)
    }

    fn init(conn: Connection, path: Option<PathBuf>) -> Result<Tm, TmError> {
        if v1::is_v1_schema(&conn)? {
            return Err(TmError::V1Database(path.unwrap_or_default()));
        }
        if path.is_some() {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        conn.execute_batch(SCHEMA)?;
        Ok(Tm {
            conn: Mutex::new(conn),
            path,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Hits for `entry key -> source text` under `glossary_version`; misses
    /// are absent. Each source is probed under the run's version and under
    /// [`SHARED_VERSION`]; the higher-ranked origin wins, and on equal rank
    /// the run's own row.
    pub fn lookup_many<K, V>(
        &self,
        pair: &LangPair,
        entries: impl IntoIterator<Item = (K, V)>,
        glossary_version: &str,
    ) -> Result<IndexMap<String, String>, TmError>
    where
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut by_source: IndexMap<String, Vec<String>> = IndexMap::new();
        for (key, source) in entries {
            by_source
                .entry(source.as_ref().to_owned())
                .or_default()
                .push(key.as_ref().to_owned());
        }
        let conn = self.conn();
        let mut select = conn.prepare_cached(
            "SELECT glossary_version, translated_text, origin, key_scope FROM tm_entries
             WHERE source_lang = ?1 AND target_lang = ?2 AND source_text = ?3
               AND glossary_version IN (?4, ?5)",
        )?;
        let mut hits: IndexMap<String, (u8, String)> = IndexMap::new();
        for (source, keys) in &by_source {
            let mut rows: Vec<(String, String, String, String)> = select
                .query_map(
                    params![
                        pair.source,
                        pair.target,
                        source,
                        glossary_version,
                        SHARED_VERSION
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )?
                .collect::<Result<_, _>>()?;
            // Shared first, so the run's own row takes an equal-rank tie.
            rows.sort_by_key(|(version, ..)| {
                version != SHARED_VERSION || glossary_version == SHARED_VERSION
            });
            for (_, translated, origin, scope) in rows {
                if !is_cacheable_pair(&pair.target, source, &translated) {
                    continue;
                }
                let rank = origin_rank(&origin);
                let covered = decode_scope(&scope);
                for key in keys {
                    if !key_scope_covers(&covered, key) {
                        continue;
                    }
                    if hits.get(key).is_some_and(|(best, _)| rank < *best) {
                        continue;
                    }
                    hits.insert(key.clone(), (rank, translated.clone()));
                }
            }
        }
        Ok(hits
            .into_iter()
            .map(|(key, (_, text))| (key, text))
            .collect())
    }

    /// The hit for one `source` applied to lang key `key`. Without a key
    /// only unscoped rows can match.
    pub fn lookup(
        &self,
        pair: &LangPair,
        source: &str,
        glossary_version: &str,
        key: &str,
    ) -> Result<Option<String>, TmError> {
        Ok(self
            .lookup_many(pair, [(key, source)], glossary_version)?
            .shift_remove(key))
    }

    /// What there is for `source`, the oldest first: the shared rows, and
    /// those whose version begins with `made`.
    pub fn rows_of(
        &self,
        pair: &LangPair,
        source: &str,
        made: &str,
    ) -> Result<Vec<TmRow>, TmError> {
        let conn = self.conn();
        let mut select = conn.prepare_cached(
            "SELECT translated_text, key_scope, origin, glossary_version FROM tm_entries
             WHERE source_lang = ?1 AND target_lang = ?2 AND source_text = ?3
               AND (glossary_version = ?4 OR substr(glossary_version, 1, length(?5)) = ?5)
             ORDER BY updated_at",
        )?;
        let mut rows = select
            .query_map(
                params![pair.source, pair.target, source, SHARED_VERSION, made],
                |row| read_row(row, source.to_owned()),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        rows.retain(|row| is_cacheable_pair(&pair.target, source, &row.target));
        Ok(rows)
    }

    /// Whether there is a row of `pair` at all.
    pub fn knows(&self, pair: &LangPair) -> Result<bool, TmError> {
        let conn = self.conn();
        let mut select = conn.prepare_cached(
            "SELECT 1 FROM tm_entries WHERE source_lang = ?1 AND target_lang = ?2 LIMIT 1",
        )?;
        Ok(select.exists([&pair.source, &pair.target])?)
    }

    /// Rows of the version `from` are of the version `to` from now on, those
    /// aside that have one there. Returns how many.
    pub fn move_version(&self, pair: &LangPair, from: &str, to: &str) -> Result<usize, TmError> {
        Ok(self.conn().execute(
            "UPDATE OR IGNORE tm_entries SET glossary_version = ?4
             WHERE source_lang = ?1 AND target_lang = ?2 AND glossary_version = ?3",
            [&pair.source, &pair.target, from, to],
        )?)
    }

    /// Exact match for `source` with no lang key, failures read as a miss —
    /// the shape a translation lane's memory wants.
    pub fn exact(&self, pair: &LangPair, source: &str, glossary_version: &str) -> Option<String> {
        self.lookup(pair, source, glossary_version, "")
            .ok()
            .flatten()
    }

    /// Cache a machine translation as a `local` row; whether it was stored.
    pub fn remember(
        &self,
        pair: &LangPair,
        source: &str,
        translated: &str,
        glossary_version: &str,
    ) -> bool {
        self.store(
            pair,
            source,
            translated,
            glossary_version,
            LOCAL_ORIGIN,
            &[] as &[&str],
        )
        .unwrap_or(false)
    }

    /// Insert or update one row; a degenerate pair is dropped (`Ok(false)`).
    pub fn store<S: AsRef<str>>(
        &self,
        pair: &LangPair,
        source: &str,
        translated: &str,
        glossary_version: &str,
        origin: &str,
        key_scope: &[S],
    ) -> Result<bool, TmError> {
        Ok(self.store_many(
            pair,
            [(source, translated)],
            glossary_version,
            origin,
            key_scope,
        )? == 1)
    }

    /// Upsert many pairs in one transaction under one origin and scope;
    /// degenerate pairs are skipped and a repeated source keeps its last
    /// value. Returns rows written.
    pub fn store_many<S, T, P>(
        &self,
        pair: &LangPair,
        items: impl IntoIterator<Item = (S, T)>,
        glossary_version: &str,
        origin: &str,
        key_scope: &[P],
    ) -> Result<usize, TmError>
    where
        S: AsRef<str>,
        T: AsRef<str>,
        P: AsRef<str>,
    {
        let items = items
            .into_iter()
            .map(|(source, translated)| (source, translated, glossary_version));
        self.store_each(pair, items, origin, key_scope)
    }

    /// [`Tm::store_many`] with a version for each of `items` (`source,
    /// translated, version`).
    pub fn store_each<S, T, G, P>(
        &self,
        pair: &LangPair,
        items: impl IntoIterator<Item = (S, T, G)>,
        origin: &str,
        key_scope: &[P],
    ) -> Result<usize, TmError>
    where
        S: AsRef<str>,
        T: AsRef<str>,
        G: AsRef<str>,
        P: AsRef<str>,
    {
        let mut rows: IndexMap<(String, String), String> = IndexMap::new();
        for (source, translated, version) in items {
            let (source, translated) = (source.as_ref(), translated.as_ref());
            if is_cacheable_pair(&pair.target, source, translated) {
                let row = (source.to_owned(), version.as_ref().to_owned());
                rows.insert(row, translated.to_owned());
            }
        }
        if rows.is_empty() {
            return Ok(0);
        }
        let scope = encode_scope(key_scope);
        let stamp = now();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut upsert = tx.prepare_cached(UPSERT)?;
            for ((source, version), translated) in &rows {
                upsert.execute(params![
                    pair.source,
                    pair.target,
                    version,
                    source,
                    translated,
                    origin,
                    scope,
                    stamp
                ])?;
            }
        }
        tx.commit()?;
        Ok(rows.len())
    }

    /// The rows [`Self::purge_degenerate`] would delete, counted first so a
    /// caller can ask before any of them is gone.
    pub fn degenerate_count(&self) -> Result<usize, TmError> {
        Ok(degenerate_keys(&self.conn())?.len())
    }

    /// Delete rows [`is_cacheable_pair`] rejects. They are never served
    /// anyway; this only reclaims space. Returns rows removed.
    pub fn purge_degenerate(&self) -> Result<usize, TmError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let doomed = degenerate_keys(&tx)?;
        {
            let mut delete = tx.prepare(
                "DELETE FROM tm_entries WHERE source_lang = ?1 AND target_lang = ?2
                 AND source_text = ?3 AND glossary_version = ?4",
            )?;
            for (source_lang, target_lang, source, version) in &doomed {
                delete.execute(params![source_lang, target_lang, source, version])?;
            }
        }
        tx.commit()?;
        Ok(doomed.len())
    }

    pub fn stats(&self) -> Result<TmStats, TmError> {
        let conn = self.conn();
        let total: i64 = conn.query_row("SELECT COUNT(*) FROM tm_entries", [], |row| row.get(0))?;
        let counts = |sql: &str| -> Result<BTreeMap<String, u64>, rusqlite::Error> {
            conn.prepare(sql)?
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
                })?
                .collect()
        };
        let by_origin = counts("SELECT origin, COUNT(*) FROM tm_entries GROUP BY origin")?;
        let by_pair = counts(
            "SELECT source_lang || '→' || target_lang, COUNT(*) FROM tm_entries
             GROUP BY source_lang, target_lang",
        )?;
        let last_shared_versions = conn
            .prepare("SELECT key, value FROM tm_meta WHERE key LIKE 'last_shared_version:%'")?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .filter_map(|row| {
                row.map(|(key, value)| {
                    let mut parts = key.splitn(3, ':').skip(1);
                    let (source, target) = (parts.next()?, parts.next()?);
                    Some((format!("{source}→{target}"), value))
                })
                .transpose()
            })
            .collect::<Result<_, _>>()?;
        Ok(TmStats {
            total_entries: total as u64,
            by_origin,
            by_pair,
            last_shared_versions,
        })
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>, TmError> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM tm_meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), TmError> {
        self.conn().execute(
            "INSERT INTO tm_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Every row of `pair`, ordered by source then version.
    pub fn export(&self, pair: &LangPair) -> Result<Vec<TmRow>, TmError> {
        let conn = self.conn();
        let mut select = conn.prepare(
            "SELECT translated_text, key_scope, origin, glossary_version, source_text FROM tm_entries
             WHERE source_lang = ?1 AND target_lang = ?2 ORDER BY source_text, glossary_version",
        )?;
        let rows = select
            .query_map(params![pair.source, pair.target], |row| {
                read_row(row, row.get(4)?)
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The export document of `pair`.
    pub fn export_json(&self, pair: &LangPair) -> Result<Value, TmError> {
        Ok(serde_json::json!({
            "source_lang": pair.source,
            "target_lang": pair.target,
            "entries": self.export(pair)?,
        }))
    }

    /// Merge rows into `pair`, each under its own origin, version and scope.
    /// Returns rows written.
    pub fn import(&self, pair: &LangPair, rows: &[TmRow]) -> Result<usize, TmError> {
        // store_many takes one origin, version and scope per call.
        let mut groups: IndexMap<(&str, &str, Vec<String>), Vec<&TmRow>> = IndexMap::new();
        for row in rows {
            let group = (
                row.origin.as_str(),
                row.glossary_version.as_str(),
                normalize_key_scope(&row.key_scope),
            );
            groups.entry(group).or_default().push(row);
        }
        let mut written = 0;
        for ((origin, version, scope), members) in groups {
            let items = members.iter().map(|row| (&row.source, &row.target));
            written += self.store_many(pair, items, version, origin, &scope)?;
        }
        Ok(written)
    }

    /// [`Tm::import`] from an export document or a shared-TM snapshot body
    /// (a bare array or `{"entries": [...]}`); missing origins read as
    /// `community` under [`SHARED_VERSION`], as a snapshot merge does.
    pub fn import_json(&self, pair: &LangPair, body: &Value) -> Result<usize, TmError> {
        let entries = match body {
            Value::Array(entries) => entries,
            Value::Object(map) => map
                .get("entries")
                .and_then(Value::as_array)
                .ok_or_else(|| TmError::Format("no entries list".to_owned()))?,
            _ => return Err(TmError::Format("expected an array or an object".to_owned())),
        };
        let rows: Vec<TmRow> = entries
            .iter()
            .filter_map(|entry| serde_json::from_value(entry.clone()).ok())
            .collect();
        self.import(pair, &rows)
    }
}
