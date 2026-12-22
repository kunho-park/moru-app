//! A pack update through the lane: rows an earlier lock translated from the
//! same source text are kept and never asked of the model or stored in the
//! memory, the rest are translated, a resume keeps the same rows, and the
//! export's lock still says who made each kept row. Kept rows also anchor
//! the job's renderings: a recurring label and a name read in new rows the
//! way the earlier version read them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use indexmap::IndexMap;
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::LangPair;
use moru_core::glossary::store::RunGlossary;
use moru_core::lock::{Lock, LockEntry, Origin};
use moru_core::output::{self, OutputConfig};
use moru_core::scanner::Scanner;
use moru_translate::job::{JobDir, JobRecord, JobState, now_ms};
use moru_translate::model::{echo, user_fields};
use moru_translate::previous::{self, Kind, Previous, Source};
use moru_translate::prompt::Messages;
use moru_translate::review::Review;
use moru_translate::sources::harvest_into;
use moru_translate::{
    EntryStatus, JobControl, JobOptions, JobRun, LaneEvent, LaneFile, Reply, ScriptedModel,
    StaticTerms, Stop, TmMemory, TransportPolicy, lane_files, rules, run_job,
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
    new_job_with(
        root,
        JobOptions {
            max_concurrent: 2,
            batch_size: 4,
            use_graph: false,
            reuse_previous: true,
            ..JobOptions::default()
        },
    )
}

fn new_job_with(root: &Path, options: JobOptions) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: String::new(),
            modpack: fixture().to_string_lossy().into_owned(),
            source: "en_us".to_owned(),
            target: "ko_kr".to_owned(),
            model: MODEL.to_owned(),
            options,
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
    assert!(generated.left_out.is_empty(), "{:?}", generated.left_out);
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

/// A lock made before the writer's rule was checked can hold a row it refuses.
#[test]
fn an_earlier_row_the_writer_refuses_is_not_kept_and_a_mendable_one_is_mended() {
    const PAGE: &str = "patchouli_books/drones/en_us/entries/filter.json";
    let sources = [
        ("pages[0].text", "Open the $(item)Hatch/$ to leave."),
        ("pages[1].text", "See the $(item)Portal/$ page."),
    ];
    let file = LaneFile {
        path: PAGE.to_owned(),
        handler: "patchouli".to_owned(),
        namespace: "drones".to_owned(),
        source: sources
            .map(|(key, text)| (key.to_owned(), text.to_owned()))
            .into(),
        existing: IndexMap::new(),
    };
    let mut lock = Lock::new("en_us", "ko_kr");
    lock.insert_file(
        output::file_id(&naming(), PAGE, "drones").unwrap(),
        b"{}",
        [
            (0, "$(item)해치$를 열고 나가세요."),
            (1, "차원문 쪽을 보세요."),
        ]
        .map(|(at, text): (usize, &str)| {
            let (key, source) = sources[at];
            (
                key.to_owned(),
                LockEntry::new(source, text, Origin::Model, None),
            )
        }),
    );
    let source = Source {
        kind: Kind::Job,
        version: None,
        lock,
    };
    let previous = Previous::decide(&[source], &[file], &naming(), || false).unwrap();
    assert_eq!(
        previous.row(PAGE, "pages[0].text").unwrap().text,
        "$(item)해치/$를 열고 나가세요."
    );
    assert!(previous.row(PAGE, "pages[1].text").is_none());
}

// --- renderings the job already has anchor ---------------------------------------

const GROUPS: &str = "config/collapsiblegroups/lang/en_us.json";

/// `rows` collapsible groups headed `Better Blockz:`.
fn groups(rows: usize) -> LaneFile {
    LaneFile {
        path: GROUPS.to_owned(),
        handler: "language".to_owned(),
        namespace: "collapsiblegroups".to_owned(),
        source: (0..rows)
            .map(|i| {
                (
                    format!("collapsible_groups.group.better_blockz_{i}"),
                    format!("Better Blockz: Slab {i}"),
                )
            })
            .collect(),
        existing: IndexMap::new(),
    }
}

/// The earlier version translated the first `kept` groups 「베터 블록즈: …」.
fn kept_groups(file: &LaneFile, kept: usize) -> Lock {
    let mut lock = Lock::new("en_us", "ko_kr");
    let id = output::file_id(&naming(), &file.path, &file.namespace).unwrap();
    lock.insert_file(
        id,
        b"{}",
        file.source
            .iter()
            .take(kept)
            .enumerate()
            .map(|(i, (key, text))| {
                let translation = format!("베터 블록즈: 반 블록 {i}");
                let entry = LockEntry::new(text, &translation, Origin::Model, None);
                (key.clone(), entry)
            }),
    );
    lock
}

/// Keeps the English head of every label, answers a rules call with
/// 「베터 블록즈」 and counts rules calls, as the batches of the reported
/// update did.
fn english_heads(rules_calls: &'static AtomicUsize) -> ScriptedModel {
    ScriptedModel::new(MODEL, move |messages: &Messages| {
        let fields = user_fields(&messages.user);
        let entries: IndexMap<String, String> =
            serde_json::from_str(&fields["entries"]).unwrap_or_default();
        if fields
            .get("context")
            .is_some_and(|context| context.starts_with(rules::CONTEXT))
        {
            rules_calls.fetch_add(1, Ordering::Relaxed);
            let answer: IndexMap<String, &str> = entries
                .into_keys()
                .map(|key| (key, "베터 블록즈"))
                .collect();
            return Reply::text(serde_json::json!({ "translations": answer }).to_string());
        }
        let answer: IndexMap<String, String> = entries
            .into_iter()
            .map(|(key, text)| {
                let out = match text.split_once(": Slab ") {
                    Some((head, rest)) => format!("{head}: 반 블록 {rest}"),
                    None => format!("{text} 번역"),
                };
                (key, out)
            })
            .collect();
        Reply::text(serde_json::json!({ "translations": answer }).to_string())
    })
}

/// The job's label rules after translating `file`, with `kept` rows
/// decided from an earlier version's lock first.
async fn run_groups(
    file: LaneFile,
    kept: Option<Lock>,
    rules_calls: &'static AtomicUsize,
) -> (moru_translate::LaneOutcome, Vec<(String, String)>) {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job_with(
        dir.path(),
        JobOptions {
            batch_size: 8,
            max_concurrent: 1,
            reuse_previous: true,
            ..JobOptions::default()
        },
    );
    let files = [file];
    if let Some(lock) = kept {
        decide(&job, &files, lock);
    }
    let model = english_heads(rules_calls);
    let outcome = run_job(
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
    assert_eq!(outcome.stop, Stop::Completed);
    // Journaled like any rule: a resume and a retranslation in review keep it.
    let saved = job
        .label_rules()
        .unwrap()
        .rules()
        .iter()
        .map(|rule| (rule.source.clone(), rule.target.clone()))
        .collect();
    (outcome, saved)
}

fn settled_rule() -> Vec<(String, String)> {
    vec![("Better Blockz".to_owned(), "베터 블록즈".to_owned())]
}

fn assert_korean_heads(outcome: &moru_translate::LaneOutcome) {
    for entry in &outcome.entries {
        let text = entry.translated_text.as_deref().unwrap();
        assert!(
            text.starts_with("베터 블록즈: 반 블록 "),
            "{}: {text}",
            entry.key
        );
    }
}

async fn update_groups(kept: usize, new: usize, rules_calls: &'static AtomicUsize) {
    let file = groups(kept + new);
    let lock = kept_groups(&file, kept);
    let (outcome, saved) = run_groups(file, Some(lock), rules_calls).await;
    assert_eq!(outcome.stats.previous_version, kept);
    assert_korean_heads(&outcome);
    // Settled from the kept rows, without asking.
    assert_eq!(rules_calls.load(Ordering::Relaxed), 0);
    assert_eq!(saved, settled_rule());
}

/// `rows` groups the pack itself translates the first of as `installed`.
fn installed_groups(rows: usize, installed: &[&str]) -> LaneFile {
    let mut file = groups(rows);
    let keys: Vec<String> = file.source.keys().cloned().collect();
    for (i, (key, head)) in keys.into_iter().zip(installed).enumerate() {
        file.existing.insert(key, format!("{head}: 반 블록 {i}"));
    }
    file
}

#[tokio::test]
async fn a_label_once_among_new_rows_takes_the_packs_own_rendering() {
    static RULES_CALLS: AtomicUsize = AtomicUsize::new(0);
    let file = installed_groups(3, &["베터 블록즈", "베터 블록즈"]);
    let (outcome, saved) = run_groups(file, None, &RULES_CALLS).await;
    assert_korean_heads(&outcome);
    assert_eq!(RULES_CALLS.load(Ordering::Relaxed), 0);
    assert_eq!(saved, settled_rule());
}

#[tokio::test]
async fn installed_labels_that_disagree_never_bring_a_head_to_a_call() {
    static RULES_CALLS: AtomicUsize = AtomicUsize::new(0);
    let disagreeing = ["베터 블록즈", "베터블록즈"];
    // One new row: no rule, and nobody is asked.
    let (outcome, saved) = run_groups(installed_groups(3, &disagreeing), None, &RULES_CALLS).await;
    let new = outcome
        .entries
        .iter()
        .find(|entry| entry.key.ends_with("_2"))
        .unwrap();
    assert_eq!(
        new.translated_text.as_deref(),
        Some("Better Blockz: 반 블록 2")
    );
    assert_eq!(RULES_CALLS.load(Ordering::Relaxed), 0);
    assert!(saved.is_empty(), "{saved:?}");
    // Enough new rows on their own: the rules call decides, as before.
    let (outcome, saved) = run_groups(installed_groups(5, &disagreeing), None, &RULES_CALLS).await;
    assert_eq!(RULES_CALLS.load(Ordering::Relaxed), 1);
    assert_eq!(saved, settled_rule());
    for entry in outcome.entries.iter().skip(2) {
        let text = entry.translated_text.as_deref().unwrap();
        assert!(
            text.starts_with("베터 블록즈: 반 블록 "),
            "{}: {text}",
            entry.key
        );
    }
}

#[tokio::test]
async fn new_label_rows_take_the_rendering_of_the_kept_ones() {
    static RULES_CALLS: AtomicUsize = AtomicUsize::new(0);
    // The reported update: 81 kept, 2 new, too few alone for a rule.
    update_groups(81, 2, &RULES_CALLS).await;
}

#[tokio::test]
async fn a_label_once_among_new_rows_gets_a_rule_from_the_kept_ones() {
    static RULES_CALLS: AtomicUsize = AtomicUsize::new(0);
    update_groups(2, 1, &RULES_CALLS).await;
}

#[tokio::test]
async fn a_new_row_that_renders_a_kept_name_another_way_is_settled_toward_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job_with(
        dir.path(),
        JobOptions {
            max_concurrent: 1,
            term_questions: true,
            reuse_previous: true,
            ..JobOptions::default()
        },
    );
    let path = "kubejs/assets/demo/lang/en_us.json";
    let files = [LaneFile {
        path: path.to_owned(),
        handler: "language".to_owned(),
        namespace: "demo".to_owned(),
        source: [
            ("block.demo.brass_casing", "Brass Casing"),
            ("item.demo.brass_casing", "Brass Casing"),
        ]
        .map(|(key, text)| (key.to_owned(), text.to_owned()))
        .into_iter()
        .collect(),
        existing: IndexMap::new(),
    }];
    let mut lock = Lock::new("en_us", "ko_kr");
    lock.insert_file(
        output::file_id(&naming(), path, "demo").unwrap(),
        b"{}",
        [(
            "block.demo.brass_casing".to_owned(),
            LockEntry::new("Brass Casing", "황동 케이스", Origin::Review, None),
        )],
    );
    let previous = decide(&job, &files, lock);
    // The job's glossary as the app builds it: kept rows are installed
    // translations to the harvest.
    let mut base = Vec::new();
    harvest_into(&mut base, &previous.as_installed(&files), "ko_kr");
    let terms = RunGlossary::new(pair(), base);
    // The new item row comes back another way once, then follows its prompt.
    let asked: Mutex<HashMap<String, usize>> = Mutex::default();
    let model = ScriptedModel::new(MODEL, move |messages: &Messages| {
        let fields = user_fields(&messages.user);
        let entries: IndexMap<String, String> =
            serde_json::from_str(fields.get("entries").map_or("{}", String::as_str))
                .unwrap_or_default();
        let mut asked = asked.lock().unwrap();
        let answer: IndexMap<String, String> = entries
            .into_keys()
            .map(|key| {
                let count = asked.entry(key.clone()).or_default();
                *count += 1;
                let text = if *count == 1 {
                    "황동 외장"
                } else {
                    "황동 케이스"
                };
                (key, text.to_owned())
            })
            .collect();
        Reply::text(serde_json::json!({ "translations": answer }).to_string())
    });
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &files,
            model: &model,
            terms: &terms,
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy::default(),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);
    let row = |key: &str| {
        outcome
            .entries
            .iter()
            .find(|entry| entry.key == key)
            .unwrap()
    };
    assert_eq!(row("block.demo.brass_casing").status, EntryStatus::Previous);
    let item = row("item.demo.brass_casing");
    assert_eq!(item.translated_text.as_deref(), Some("황동 케이스"));
    assert_eq!(item.status, EntryStatus::Passed);
    // Settled toward the kept rendering, as toward the pack's own names.
    let decided = moru_translate::terms::read_messages(&job.dir).unwrap();
    assert!(
        decided.iter().any(|message| message.term == "Brass Casing"
            && message.decided == Some(Some("황동 케이스".to_owned()))),
        "{decided:?}"
    );
}
