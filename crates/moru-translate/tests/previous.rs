//! A pack update through the lane: rows an earlier lock translated from the
//! same source text are kept and never asked of the model or stored in the
//! memory, the rest are translated, a resume keeps the same rows, and the
//! export's lock still says who made each kept row.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use indexmap::IndexMap;
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::LangPair;
use moru_core::lock::{Lock, LockEntry, Origin};
use moru_core::output::{self, OutputConfig};
use moru_core::scanner::Scanner;
use moru_translate::job::{JobDir, JobRecord, JobState, now_ms};
use moru_translate::model::{echo, user_fields};
use moru_translate::previous::{self, Kind, Previous, Source};
use moru_translate::prompt::Messages;
use moru_translate::review::Review;
use moru_translate::{
    EntryStatus, JobControl, JobOptions, JobRun, LaneEvent, LaneFile, ScriptedModel, StaticTerms,
    Stop, TmMemory, TransportPolicy, lane_files, run_job,
};

const MODEL: &str = "test/echo";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../moru-core/tests/fixtures/modpack")
        .canonicalize()
        .unwrap()
}

fn pair() -> LangPair {
    LangPair::new("en_us", "ko_kr")
}

fn scanned() -> Vec<LaneFile> {
    let scan = Scanner::new("en_us", "ko_kr", &[])
        .scan(&fixture())
        .unwrap();
    lane_files(&scan, None).0
}

fn naming() -> OutputConfig {
    previous::naming(&fixture().to_string_lossy(), &pair(), None)
}

fn new_job(root: &Path) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: String::new(),
            modpack: fixture().to_string_lossy().into_owned(),
            source: "en_us".to_owned(),
            target: "ko_kr".to_owned(),
            model: MODEL.to_owned(),
            options: JobOptions {
                max_concurrent: 2,
                batch_size: 4,
                use_graph: false,
                reuse_previous: true,
                ..JobOptions::default()
            },
            state: JobState::Running,
            pause: None,
            usage: Default::default(),
            created_ms: now_ms(),
            updated_ms: now_ms(),
        },
    )
    .unwrap()
}

/// `(file, key)` → `(source text, kept translation)`.
type Kept = BTreeMap<(String, String), (String, String)>;

/// The previous version's lock: every other row the lane would translate,
/// a hand edit and a review among them, and one row whose source text has
/// changed since.
fn earlier_lock(files: &[LaneFile]) -> (Lock, Kept, (String, String)) {
    let naming = naming();
    let mut lock = Lock::new("en_us", "ko_kr");
    let mut kept = Kept::new();
    let mut changed = None;
    let mut index = 0;
    for file in files {
        let Some(id) = output::file_id(&naming, &file.path, &file.namespace) else {
            continue;
        };
        if lock.files().contains_key(&id) {
            continue;
        }
        let mut entries = Vec::new();
        for (key, text) in &file.source {
            let existing = file.existing.get(key).map(String::as_str);
            if classify_entry("ko_kr", key, text, existing) != EntryAction::Translate {
                continue;
            }
            index += 1;
            if changed.is_none() && index % 2 == 1 {
                let old = format!("{text} (before the update)");
                entries.push((
                    key.clone(),
                    LockEntry::new(&old, "옛 번역", Origin::Model, None),
                ));
                changed = Some((file.path.clone(), key.clone()));
            } else if index % 2 == 0 {
                let origin = [Origin::Model, Origin::Hand, Origin::Review][index / 2 % 3];
                let translation = format!("이전 판: {text}");
                let model = (origin == Origin::Model).then_some("openai/gpt-5-mini");
                entries.push((
                    key.clone(),
                    LockEntry::new(text, &translation, origin, model),
                ));
                kept.insert(
                    (file.path.clone(), key.clone()),
                    (text.clone(), translation),
                );
            }
        }
        if !entries.is_empty() {
            lock.insert_file(id, b"{}", entries);
        }
    }
    (lock, kept, changed.expect("a translatable row"))
}

fn decide(job: &JobDir, files: &[LaneFile], lock: Lock) -> Previous {
    let source = Source {
        kind: Kind::Job,
        version: Some("1.0.0".to_owned()),
        lock,
    };
    let previous = Previous::decide(&[source], files, &naming(), || false).unwrap();
    previous.save(&job.dir).unwrap();
    previous
}

fn asked_keys(model: &ScriptedModel) -> HashSet<String> {
    model
        .requests()
        .iter()
        .flat_map(|request| {
            let user = moru_translate::model::messages_of(request).user;
            user_fields(&user)
                .get("entries")
                .and_then(|entries| serde_json::from_str::<IndexMap<String, String>>(entries).ok())
                .map(|entries| entries.into_keys().collect::<Vec<_>>())
                .unwrap_or_default()
        })
        .collect()
}

fn translatable(files: &[LaneFile]) -> usize {
    files
        .iter()
        .flat_map(|file| {
            file.source.iter().filter(|(key, text)| {
                let existing = file.existing.get(*key).map(String::as_str);
                classify_entry("ko_kr", key, text, existing) == EntryAction::Translate
            })
        })
        .count()
}

#[tokio::test]
async fn kept_rows_skip_the_model_and_the_memory_and_the_rest_are_translated() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path());
    let files = scanned();
    let (lock, kept, changed) = earlier_lock(&files);
    let previous = decide(&job, &files, lock);
    assert_eq!(previous.reused(), kept.len());
    assert!(!previous.covers(&changed.0, &changed.1));

    let memory = TmMemory::new(moru_core::tm::Tm::open_in_memory().unwrap(), &[]);
    let model = ScriptedModel::new(MODEL, echo);
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &files,
            model: &model,
            terms: &StaticTerms::default(),
            memory: Some(&memory),
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy::default(),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);

    let asked = asked_keys(&model);
    for ((file, key), (source, translation)) in &kept {
        assert!(!asked.contains(key), "{key} reached the model");
        let row = outcome
            .entries
            .iter()
            .find(|e| &e.file == file && &e.key == key)
            .unwrap();
        assert_eq!(row.status, EntryStatus::Previous);
        assert_eq!(row.translated_text.as_deref(), Some(translation.as_str()));
        // Kept rows are not this run's work for the memory to learn.
        let remembered = memory
            .tm()
            .exact(&pair(), source, memory.glossary_version());
        assert_ne!(remembered.as_deref(), Some(translation.as_str()));
    }
    // A row whose source text changed is translated anew.
    assert!(asked.contains(&changed.1));

    let stats = &outcome.stats;
    assert_eq!(stats.previous_version, kept.len());
    assert_eq!(
        stats.translated_entries + stats.previous_version,
        translatable(&files)
    );
    assert_eq!(stats.tm_hits, 0);
    assert_eq!(stats.coverage_percent, 100.0);
    // The saved result carries the count for publishing.
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(job.dir.join("result.json")).unwrap()).unwrap();
    assert_eq!(saved["stats"]["previous_version"], kept.len());
}

#[tokio::test]
async fn a_resume_keeps_the_decided_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path());
    let files = scanned();
    let (lock, kept, _) = earlier_lock(&files);
    decide(&job, &files, lock);

    let control = JobControl::new();
    let started = Mutex::new(0);
    let events = |event: &LaneEvent| {
        if let LaneEvent::BatchStarted { .. } = event {
            let mut count = started.lock().unwrap();
            *count += 1;
            if *count == 1 {
                control.pause();
            }
        }
    };
    let first = ScriptedModel::new(MODEL, |messages: &Messages| echo(messages));
    let paused = run_job(
        &mut job,
        JobRun {
            files: &files,
            model: &first,
            terms: &StaticTerms::default(),
            memory: None,
            control: &control,
            events: &events,
            transport: TransportPolicy::default(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(paused.stop, Stop::Paused(_)), "{:?}", paused.stop);

    // A fresh process resumes from what the job kept.
    let mut job = JobDir::open(dir.path(), &job.record.id).unwrap();
    let second = ScriptedModel::new(MODEL, echo);
    let resumed = run_job(
        &mut job,
        JobRun {
            files: &files,
            model: &second,
            terms: &StaticTerms::default(),
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy::default(),
        },
    )
    .await
    .unwrap();
    assert_eq!(resumed.stop, Stop::Completed);
    let asked: HashSet<String> = asked_keys(&first)
        .into_iter()
        .chain(asked_keys(&second))
        .collect();
    assert!(kept.keys().all(|(_, key)| !asked.contains(key)));
    assert_eq!(resumed.stats.previous_version, kept.len());
    let previous: Vec<_> = resumed
        .entries
        .iter()
        .filter(|e| e.status == EntryStatus::Previous)
        .map(|e| {
            (
                (e.file.clone(), e.key.clone()),
                e.translated_text.clone().unwrap(),
            )
        })
        .collect();
    let expected: Vec<_> = kept
        .iter()
        .map(|(row, (_, translation))| (row.clone(), translation.clone()))
        .collect();
    let mut previous = previous;
    previous.sort();
    assert_eq!(previous, expected);
}

#[tokio::test]
async fn the_exported_lock_says_who_made_each_kept_row() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path());
    let files = scanned();
    let (lock, kept, _) = earlier_lock(&files);
    let decided = decide(&job, &files, lock.clone());
    let model = ScriptedModel::new(MODEL, echo);
    run_job(
        &mut job,
        JobRun {
            files: &files,
            model: &model,
            terms: &StaticTerms::default(),
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy::default(),
        },
    )
    .await
    .unwrap();

    let out = dir.path().join("export");
    let mut config = OutputConfig::new(&job.record.modpack, &out.to_string_lossy());
    config.model = Some(MODEL.to_owned());
    let generated = Review::new(&job).materialize(&config, &files).unwrap();
    assert!(generated.errors.is_empty(), "{:?}", generated.errors);
    let exported = generated.lock.unwrap();
    let naming = naming();
    let mut origins = HashSet::new();
    for (path, key) in kept.keys() {
        let namespace = &files.iter().find(|f| &f.path == path).unwrap().namespace;
        let id = output::file_id(&naming, path, namespace).unwrap();
        let entry = &exported.files()[&id].entries()[key];
        let earlier = &lock.files()[&id].entries()[key];
        assert_eq!(
            (entry.origin(), entry.model(), entry.translation()),
            (earlier.origin(), earlier.model(), earlier.translation())
        );
        assert_eq!(decided.row(path, key).unwrap().origin, earlier.origin());
        origins.insert(entry.origin());
    }
    assert_eq!(origins.len(), 3, "model, hand and review rows were kept");
    // Rows this run translated are the job model's.
    let fresh = exported
        .files()
        .values()
        .flat_map(|file| file.entries().values())
        .filter(|entry| entry.translation().starts_with("ko_kr: "))
        .collect::<Vec<_>>();
    assert!(!fresh.is_empty());
    assert!(
        fresh
            .iter()
            .all(|entry| entry.origin() == Origin::Model && entry.model() == Some(MODEL))
    );
}
