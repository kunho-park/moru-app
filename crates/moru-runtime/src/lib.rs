//! Job storage, game language files, exports and publication shared by moru's front ends.

pub mod assets;
mod deliver;
mod fetch;
mod lettering;
pub mod looks;
mod map;
pub mod mods;
mod mojang;
pub mod originals;
pub mod pictures;
pub mod recipes;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use moru_core::glossary::{GlossaryStore, LangPair, TermOrigin, store::RunGlossary};
use moru_core::tm::{Tm, TmError};
use moru_translate::{JobDir, TmMemory, glossary_version, sources};

pub use deliver::{
    ExportKind, Exported, JobPublication, ManualExportOptions, ModShare, ModShareOutcome, PackName,
    PendingMods, PublishError, export_folders, export_job, export_job_with_options, publish_job,
    recipes_of,
};
pub use map::{
    MapExport, MapPackExport, MapPatch, MapPatched, MapPublication, apply_map_patch, export_map,
    export_map_pack, map_copy_path, map_pack_path, map_patch, publish_map,
};
pub use moru_translate::JobGlossary;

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
    let open = || {
        let memory = Tm::open(data.join("memory.sqlite3"))?;
        adopt(&memory, data)?;
        Ok(memory)
    };
    open().map_err(|e: TmError| e.to_string())
}

/// `tm_meta` key: the lines of 2.1 have their new versions.
const ADOPTED: &str = "remembered_by_line";

/// 2.1 remembered a line under the fingerprint of its job's whole glossary.
/// The job's folder still has that, and with it how the line was asked for,
/// so what people paid for goes on being good.
fn adopt(memory: &Tm, data: &Path) -> Result<(), TmError> {
    if memory.get_meta(ADOPTED)?.is_some() {
        return Ok(());
    }
    let jobs = data.join("jobs");
    let ids = fs::read_dir(&jobs).into_iter().flatten().flatten();
    let mut versions: HashMap<(LangPair, String), Option<String>> = HashMap::new();
    for id in ids.filter_map(|entry| entry.file_name().into_string().ok()) {
        let Ok(job) = JobDir::open(&jobs, &id) else {
            continue;
        };
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let Ok(Some(terms)) = job.load_glossary(&pair) else {
            continue;
        };
        let rules = terms.rules();
        let from = glossary_version(rules);
        let mut to = sources::asked(&job.record.style()) + &from;
        // Which of its lines have a name of the person's own nobody can say.
        if rules.iter().any(|rule| rule.origin == TermOrigin::Manual) {
            to.push(sources::PERSONS);
        }
        // Two jobs that asked in different ways: whose lines they are neither.
        versions
            .entry((pair, from))
            .and_modify(|known| *known = known.take().filter(|known| *known == to))
            .or_insert(Some(to.clone()));
    }
    for ((pair, from), to) in versions {
        if let Some(to) = to {
            memory.move_version(&pair, &from, &to)?;
        }
    }
    memory.set_meta(ADOPTED, "1")
}

/// The memory as a run of `files` in `job` would ask it, for what that run
/// costs. A new job's glossary is made up without the network; nothing when
/// the memory has no line of the pair.
pub fn job_memory<'a>(
    data: &Path,
    job: &JobDir,
    files: impl IntoIterator<Item = &'a moru_translate::LaneFile>,
) -> Result<Option<TmMemory>, String> {
    let record = &job.record;
    let pair = LangPair::new(&record.source, &record.target);
    if record.options.no_tm {
        return Ok(None);
    }
    let Some(memory) = known_memory(data, &pair)? else {
        return Ok(None);
    };
    let glossary =
        prepare_job_glossary_controlled(data, job, true, files, || false)?.expect("not stopped");
    let terms = glossary.terms().index().clone();
    Ok(Some(TmMemory::new(memory, terms, &record.style())))
}

/// [`job_memory`] before there is a job: for `version` of the game, asked for
/// in `style`.
pub fn pack_memory<'a>(
    data: &Path,
    pair: &LangPair,
    version: Option<&str>,
    style: &str,
    files: impl IntoIterator<Item = &'a moru_translate::LaneFile>,
) -> Result<Option<TmMemory>, String> {
    let Some(memory) = known_memory(data, pair)? else {
        return Ok(None);
    };
    let (terms, _) =
        fresh_terms(data, pair, version, true, files, &|| false)?.expect("not stopped");
    Ok(Some(TmMemory::new(memory, terms.index().clone(), style)))
}

/// The memory when it has a line of `pair`.
fn known_memory(data: &Path, pair: &LangPair) -> Result<Option<Tm>, String> {
    let memory = open_memory(data)?;
    let knows = memory.knows(pair).map_err(|e| e.to_string())?;
    Ok(knows.then_some(memory))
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
                moru_core::warn!("{notice}");
            }
            (Some(resolved.rules), Some(resolved.version))
        }
        Err(assets::LookupError::Unavailable(reason)) => {
            moru_core::warn!("{reason}; continuing without vanilla terms");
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
    let Some(glossary) = prepare_job_glossary_controlled(data, job, offline, files, &stop)? else {
        return Ok(None);
    };
    glossary
        .keep(job, Vec::new(), stop)
        .map_err(|error| error.to_string())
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
    let version = job.record.options.minecraft_version.as_deref();
    let fresh = fresh_terms(data, &pair, version, offline, files, &stop)?;
    Ok(fresh.map(|(terms, version)| JobGlossary::Fresh { terms, version }))
}

/// What a new job starts with, and the game's release it is from. `None` when
/// stopped.
fn fresh_terms<'a>(
    data: &Path,
    pair: &LangPair,
    version: Option<&str>,
    offline: bool,
    files: impl IntoIterator<Item = &'a moru_translate::LaneFile>,
    stop: &impl Fn() -> bool,
) -> Result<Option<(RunGlossary, Option<String>)>, String> {
    let result = run_glossary_controlled(data, pair, version, offline, stop);
    if stop() {
        return Ok(None);
    }
    let (mut terms, version) = result?;
    let learned = terms.take_one_word();
    let harvested = sources::harvested_rules(terms.rules(), learned, files, &pair.target, stop);
    let Some(harvested) = harvested else {
        return Ok(None);
    };
    terms.append_harvested(harvested);
    Ok(terms.index().prepare(stop).then_some((terms, version)))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use moru_core::glossary::TermRule;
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

    /// Curation lands in the glossary the job saves, and a resumed job keeps
    /// it as it was saved.
    #[test]
    fn a_job_keeps_the_names_its_curation_decided() {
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
        let fresh = prepare_job_glossary_controlled(dir.path(), &job, true, &[], || false)
            .unwrap()
            .unwrap();
        let JobGlossary::Fresh { terms, .. } = &fresh else {
            panic!("a new job has no saved glossary");
        };
        assert!(!job.dir.join("glossary.json").exists());
        assert!(terms.rules().is_empty());
        let curated = vec![TermRule::new(
            "Storm Hammer",
            "폭풍 망치",
            TermOrigin::Extracted,
        )];
        let saved = fresh.keep(&job, curated, || false).unwrap().unwrap();
        assert_eq!(saved.rules().len(), 1);
        let Some(JobGlossary::Saved(resumed)) =
            prepare_job_glossary_controlled(dir.path(), &job, true, &[], || false).unwrap()
        else {
            panic!("a resumed job keeps its saved glossary");
        };
        assert_eq!(resumed.rules(), saved.rules());
    }

    /// A finished job as 2.1 left it, and the lines it had remembered.
    fn old_job(data: &Path, id: &str, terms: &[TermRule], options: JobOptions) {
        let pair = LangPair::new("en_us", "ko_kr");
        let job = JobDir::create(
            &data.join("jobs"),
            JobRecord {
                id: id.into(),
                modpack: "fixture".into(),
                source: pair.source.clone(),
                target: pair.target.clone(),
                model: "local/test".into(),
                options,
                state: JobState::Completed,
                pause: None,
                usage: Default::default(),
                created_ms: 0,
                updated_ms: 0,
            },
        )
        .unwrap();
        job.save_glossary(terms, None).unwrap();
        let memory = Tm::open(data.join("memory.sqlite3")).unwrap();
        let version = glossary_version(terms);
        for (source, text) in [("Storm Hammer", "폭풍 망치"), ("Rusty Gate", "녹슨 문")] {
            assert!(memory.remember(&pair, source, text, &version));
        }
    }

    fn answers(data: &Path, terms: &[TermRule], style: &str) -> [Option<String>; 2] {
        let pair = LangPair::new("en_us", "ko_kr");
        let terms = moru_translate::StaticTerms::new(terms.to_vec());
        let memory = TmMemory::new(open_memory(data).unwrap(), terms, style);
        ["Storm Hammer", "Rusty Gate"].map(|text| memory.answer(&pair, "", text).unwrap())
    }

    #[test]
    fn what_2_1_remembered_is_found_and_never_wrong() {
        let extracted = |name, called| TermRule::new(name, called, TermOrigin::Extracted);
        let hammer = [extracted("Storm Hammer", "폭풍 망치")];
        let (storm, gate) = (Some("폭풍 망치".to_owned()), Some("녹슨 문".to_owned()));

        let dir = tempfile::tempdir().unwrap();
        old_job(dir.path(), "old", &hammer, JobOptions::default());
        let more = [hammer[0].clone(), extracted("Copper Rod", "구리 막대")];
        assert_eq!(answers(dir.path(), &more, ""), [storm, gate.clone()]);
        // Under another name and in another tone it is not what is wanted.
        let renamed = [extracted("Storm Hammer", "스톰 해머")];
        assert_eq!(answers(dir.path(), &renamed, ""), [None, gate]);
        assert_eq!(answers(dir.path(), &more, "Talk casually."), [None, None]);

        // Lines that may have a name the person has taken back since.
        let dir = tempfile::tempdir().unwrap();
        let own = [TermRule::new("Rusty Gate", "녹슨 문", TermOrigin::Manual)];
        old_job(dir.path(), "own", &own, JobOptions::default());
        assert_eq!(answers(dir.path(), &[], ""), [None, None]);

        // Nobody knows which of two jobs a line is from.
        let dir = tempfile::tempdir().unwrap();
        old_job(dir.path(), "one", &hammer, JobOptions::default());
        let casual = JobOptions {
            speech_level: moru_translate::prompt::SpeechLevel::Banmal,
            ..JobOptions::default()
        };
        old_job(dir.path(), "two", &hammer, casual);
        assert_eq!(answers(dir.path(), &hammer, ""), [None, None]);
    }
}
