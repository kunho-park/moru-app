//! Job storage, game language files, exports and publication shared by moru's front ends.

pub mod assets;
mod deliver;
mod mojang;

use std::path::{Path, PathBuf};

use moru_core::glossary::{GlossaryStore, LangPair, store::RunGlossary};
use moru_core::tm::Tm;
use moru_translate::JobDir;

pub use deliver::{PublishError, export_job, publish_job};

pub fn default_data_dir() -> Result<PathBuf, String> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = env("MORU_DATA_DIR") {
        return Ok(dir);
    }
    let home = || env("HOME").or_else(|| env("USERPROFILE"));
    let base = if cfg!(windows) {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        home().map(|dir| dir.join("Library/Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| home().map(|dir| dir.join(".local/share")))
    };
    base.map(|dir| dir.join("moru"))
        .ok_or_else(|| "no data directory: set MORU_DATA_DIR".to_owned())
}

pub fn open_memory(data: &Path) -> Result<Tm, String> {
    Tm::open(data.join("memory.sqlite3")).map_err(|e| e.to_string())
}

/// Blocking: a cache miss may fetch verified game files. Async front ends run this on a worker.
pub fn run_glossary(
    data: &Path,
    pair: &LangPair,
    version: Option<&str>,
    offline: bool,
) -> Result<(RunGlossary, Option<String>), String> {
    let store = GlossaryStore::new(data.join("glossaries"));
    match assets::resolve(data, pair, version, offline) {
        Ok(resolved) => {
            if let Some(notice) = resolved.notice {
                eprintln!("warning: {notice}");
            }
            Ok((
                store.run_glossary_with_vanilla(pair, resolved.rules),
                Some(resolved.version),
            ))
        }
        Err(assets::LookupError::Unavailable(reason)) => {
            eprintln!("warning: {reason}; continuing without vanilla terms");
            Ok((store.run_glossary(pair, false), None))
        }
        Err(e) => Err(e.to_string()),
    }
}

pub fn job_glossary(
    data: &Path,
    job: &JobDir,
    offline: bool,
    files: &[moru_translate::LaneFile],
) -> Result<RunGlossary, String> {
    let pair = LangPair::new(&job.record.source, &job.record.target);
    if let Some(saved) = job.load_glossary(&pair).map_err(|e| e.to_string())? {
        return Ok(saved);
    }
    let (mut terms, version) = run_glossary(
        data,
        &pair,
        job.record.options.minecraft_version.as_deref(),
        offline,
    )?;
    moru_translate::sources::harvest_into(
        std::sync::Arc::make_mut(&mut terms.rules),
        files,
        &pair.target,
    );
    job.save_glossary(&terms.rules, version.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(terms)
}
