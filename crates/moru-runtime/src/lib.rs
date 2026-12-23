//! Job storage, game language files, exports and publication shared by moru's front ends.

pub mod assets;
mod deliver;
mod map;
pub mod mods;
mod mojang;
pub mod originals;

use std::path::{Path, PathBuf};

use moru_core::glossary::{GlossaryStore, LangPair, TermRule, store::RunGlossary};
use moru_core::tm::Tm;
use moru_translate::JobDir;

pub use deliver::{
    ExportKind, Exported, JobPublication, ManualExportOptions, ModShare, ModShareOutcome, PackName,
    PendingMods, PublishError, export_job, export_job_with_options, publish_job,
};
pub use map::{
    MapExport, MapPatch, MapPatched, apply_map_patch, export_map, map_copy_path, map_patch,
};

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
    run_glossary_controlled(data, pair, version, offline, &|| false)
}

fn run_glossary_controlled(
    data: &Path,
    pair: &LangPair,
    version: Option<&str>,
    offline: bool,
    stop: &dyn Fn() -> bool,
) -> Result<(RunGlossary, Option<String>), String> {
    let store = GlossaryStore::new(data.join("glossaries"));
    let (vanilla, version) = match assets::resolve_controlled(data, pair, version, offline, stop) {
        Ok(resolved) => {
            if let Some(notice) = resolved.notice {
                eprintln!("warning: {notice}");
            }
            (Some(resolved.rules), Some(resolved.version))
        }
        Err(assets::LookupError::Unavailable(reason)) => {
            eprintln!("warning: {reason}; continuing without vanilla terms");
            (None, None)
        }
        Err(e) => return Err(e.to_string()),
    };
    store
        .run_with_resolved(pair, vanilla, stop)
        .map(|run| (run, version))
        .ok_or_else(|| "glossary preparation stopped".to_owned())
}

pub fn job_glossary(
    data: &Path,
    job: &JobDir,
    offline: bool,
    files: &[moru_translate::LaneFile],
) -> Result<RunGlossary, String> {
    Ok(job_glossary_controlled(data, job, offline, files, || false)?.expect("not stopped"))
}

/// Resume the saved glossary verbatim. For a fresh run, index the final
/// vocabulary (including installed translations) before publishing it.
pub fn job_glossary_controlled(
    data: &Path,
    job: &JobDir,
    offline: bool,
    files: &[moru_translate::LaneFile],
    stop: impl Fn() -> bool,
) -> Result<Option<RunGlossary>, String> {
    match prepare_job_glossary_controlled(data, job, offline, files, &stop)? {
        None => Ok(None),
        Some(JobGlossary::Saved(saved)) => Ok(Some(saved)),
        Some(JobGlossary::Fresh { terms, version }) => {
            save_job_glossary_controlled(job, terms, version.as_deref(), Vec::new(), &stop)
        }
    }
}

/// A job's glossary before a run saves it.
pub enum JobGlossary {
    /// What an earlier run of the job saved, verbatim: its memory key.
    Saved(RunGlossary),
    /// A fresh job's: the person's, the game's and the pack's own terms,
    /// not saved until its curation adds what it decided.
    Fresh {
        terms: RunGlossary,
        version: Option<String>,
    },
}

/// The saved glossary on resume; otherwise the fresh one, unsaved. The names
/// already translated in `files` become its rules.
pub fn prepare_job_glossary_controlled<'a>(
    data: &Path,
    job: &JobDir,
    offline: bool,
    files: impl IntoIterator<Item = &'a moru_translate::LaneFile>,
    stop: impl Fn() -> bool,
) -> Result<Option<JobGlossary>, String> {
    if stop() {
        return Ok(None);
    }
    let pair = LangPair::new(&job.record.source, &job.record.target);
    if let Some(saved) = job
        .load_glossary_controlled(&pair, &stop)
        .map_err(|e| e.to_string())?
    {
        return Ok(saved
            .index()
            .prepare(&stop)
            .then_some(JobGlossary::Saved(saved)));
    }
    if stop() {
        return Ok(None);
    }
    let result = run_glossary_controlled(
        data,
        &pair,
        job.record.options.minecraft_version.as_deref(),
        offline,
        &stop,
    );
    if stop() {
        return Ok(None);
    }
    let (mut terms, version) = result?;
    let Some(harvested) =
        moru_translate::sources::harvested_rules(terms.rules(), files, &pair.target, &stop)
    else {
        return Ok(None);
    };
    terms.append_harvested(harvested);
    Ok(terms
        .index()
        .prepare(&stop)
        .then_some(JobGlossary::Fresh { terms, version }))
}

/// Add what curation decided to a fresh glossary and save it as the job's:
/// from here on its fingerprint keys the job's memory.
pub fn save_job_glossary_controlled(
    job: &JobDir,
    mut terms: RunGlossary,
    version: Option<&str>,
    curated: Vec<TermRule>,
    stop: impl Fn() -> bool,
) -> Result<Option<RunGlossary>, String> {
    terms.append_harvested(curated);
    if !terms.index().prepare(&stop) {
        return Ok(None);
    }
    let saved = job
        .save_glossary_controlled(terms.rules(), version, &stop)
        .map_err(|e| e.to_string())?;
    Ok(saved.then_some(terms))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;

    use moru_core::glossary::{TermOrigin, TermRule};
    use moru_translate::{JobOptions, JobRecord, JobState, LaneFile};

    use super::*;

    #[test]
    fn interrupted_harvest_is_not_saved_and_resume_keeps_the_saved_vocabulary() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = JobDir::create(
            dir.path(),
            JobRecord {
                id: "fixture".into(),
                modpack: "fixture".into(),
                source: "zz_zz".into(),
                target: "ko_kr".into(),
                model: "local/test".into(),
                options: JobOptions::default(),
                state: JobState::Running,
                pause: None,
                usage: Default::default(),
                created_ms: 0,
                updated_ms: 0,
            },
        )
        .unwrap();
        let mut file = LaneFile {
            path: "mods/fixture.jar".into(),
            handler: "lang".into(),
            namespace: "fixture".into(),
            source: Default::default(),
            existing: Default::default(),
        };
        for i in 0..4000 {
            let key = format!("item.evolution.press_{i}");
            file.source.insert(key.clone(), "Precision Press".into());
            file.existing.insert(key, "정밀 압착기".into());
        }
        let ticks = Cell::new(0);
        let stop_after = |limit| {
            ticks.set(ticks.get() + 1);
            ticks.get() >= limit
        };
        let files = [file];
        assert!(
            job_glossary_controlled(dir.path(), &job, true, &files, || stop_after(120))
                .unwrap()
                .is_none()
        );
        let path = job.dir.join("glossary.json");
        assert!(!path.exists());
        let ready = job_glossary(dir.path(), &job, true, &files).unwrap();
        assert!(
            ready
                .rules()
                .iter()
                .any(|r| r.source == "Precision Press" && r.from_mod)
        );
        let saved = fs::read(&path).unwrap();
        // Cancellation during buffered serialization cannot replace the old snapshot.
        ticks.set(0);
        let changed = vec![TermRule::new("Changed", "변경", TermOrigin::Manual); 5000];
        assert!(
            !job.save_glossary_controlled(&changed, None, &|| stop_after(3))
                .unwrap()
        );
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert!(!path.with_extension("tmp").exists());
        // A resume must not consult current assets or harvest the now-empty pack.
        job.record.options.minecraft_version = Some("../invalid".into());
        let resumed = job_glossary(dir.path(), &job, true, &[]).unwrap();
        assert_eq!(resumed.rules(), ready.rules());
    }

    /// Curation lands in the glossary before the memory is keyed by it: a
    /// row stored under the pre-curation fingerprint is no hit for the job,
    /// and a resumed job keeps the saved glossary and its fingerprint.
    #[test]
    fn curated_rules_key_the_memory_and_resume_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let job = JobDir::create(
            dir.path(),
            JobRecord {
                id: "curated".into(),
                modpack: "fixture".into(),
                source: "zz_zz".into(),
                target: "ko_kr".into(),
                model: "local/test".into(),
                options: JobOptions {
                    curate_terms: true,
                    ..JobOptions::default()
                },
                state: JobState::Running,
                pause: None,
                usage: Default::default(),
                created_ms: 0,
                updated_ms: 0,
            },
        )
        .unwrap();
        let pair = LangPair::new("zz_zz", "ko_kr");
        let Some(JobGlossary::Fresh { terms, version }) =
            prepare_job_glossary_controlled(dir.path(), &job, true, &[], || false).unwrap()
        else {
            panic!("a new job has no saved glossary");
        };
        assert!(!job.dir.join("glossary.json").exists());
        let before = moru_translate::glossary_version(terms.rules());
        let curated = vec![TermRule::new(
            "Storm Hammer",
            "폭풍 망치",
            TermOrigin::Extracted,
        )];
        let saved =
            save_job_glossary_controlled(&job, terms, version.as_deref(), curated, || false)
                .unwrap()
                .unwrap();
        let after = moru_translate::glossary_version(saved.rules());
        assert_ne!(before, after);
        let tm = open_memory(dir.path()).unwrap();
        tm.store_many(
            &pair,
            [("Storm Hammer", "스톰 해머")],
            &before,
            moru_core::tm::LOCAL_ORIGIN,
            &[] as &[&str],
        )
        .unwrap();
        let memory = moru_translate::TmMemory::new(tm, saved.rules());
        assert_eq!(memory.glossary_version(), after);
        let hits = memory
            .tm()
            .lookup_many(&pair, [("item.x", "Storm Hammer")], &after)
            .unwrap();
        assert!(hits.is_empty());
        let Some(JobGlossary::Saved(resumed)) =
            prepare_job_glossary_controlled(dir.path(), &job, true, &[], || false).unwrap()
        else {
            panic!("a resumed job keeps its saved glossary");
        };
        assert_eq!(moru_translate::glossary_version(resumed.rules()), after);
    }
}
