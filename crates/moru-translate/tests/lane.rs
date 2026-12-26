//! The lane over the fixture modpack with scripted models: v1's requests
//! and outcomes, validator repair and give-up, pause, resume, quota stops,
//! transport retries, the memory, the export and the job's label rules.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{LangPair, TermOrigin, TermRule};
use moru_core::lock::{Lock, Origin};
use moru_core::output::{self, GenerationResult, OutputConfig};
use moru_core::scanner::Scanner;
use moru_translate::job::{
    JobDir, JobRecord, JobState, PauseReason, identity, now_ms, source_digest,
};
use moru_translate::lane::{WorkerStage, WorkerStatus};
use moru_translate::model::echo;
use moru_translate::prompt::{self, Messages};
use moru_translate::review::{Review, ReviewFilter, RowId};
use moru_translate::{
    Budget, EntryResult, EntryStatus, JobControl, JobOptions, JobRun, Lane, LaneConfig, LaneEvent,
    LaneFile, Reply, ScriptedModel, StaticTerms, Stop, TmMemory, TransportPolicy, lane_files,
    run_job,
};
use serde_json::{Value, json};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../moru-core/tests/fixtures/modpack")
        .canonicalize()
        .unwrap()
}

fn files(target: &str) -> Vec<LaneFile> {
    let scan = Scanner::new("en_us", target, &[]).scan(&fixture()).unwrap();
    let (files, unsupported) = lane_files(&scan, None);
    assert!(unsupported.is_empty(), "{unsupported:?}");
    files
}

fn quick_transport() -> TransportPolicy {
    TransportPolicy {
        backoff_base: Duration::from_millis(5),
        backoff_max: Duration::from_millis(20),
        ..TransportPolicy::default()
    }
}

fn user_messages(model: &ScriptedModel) -> Vec<String> {
    model
        .requests()
        .iter()
        .map(|request| moru_translate::model::messages_of(request).user)
        .collect()
}

/// What a lane made of `files` as the pack they go into.
fn write_pack(
    record: &JobRecord,
    out: &Path,
    entries: &[EntryResult],
    files: &[LaneFile],
) -> GenerationResult {
    let mut config = OutputConfig::new(&record.modpack, &out.to_string_lossy());
    config.source_locale.clone_from(&record.source);
    config.target_locale.clone_from(&record.target);
    let outputs = moru_translate::file_outputs(entries, files, &record.model);
    output::generate(&config, &outputs).unwrap()
}

/// The texts a request asked for.
fn requested(user: &str) -> Vec<String> {
    let rows = prompt::asked(user).into_iter();
    rows.map(|row| row.text).collect()
}

/// What `said` makes of each text the request asked for; a row it has
/// nothing for goes unanswered.
fn answer(messages: &Messages, said: impl Fn(&str) -> Option<String>) -> Reply {
    let rows = prompt::asked(&messages.user).into_iter();
    Reply::text(prompt::answer(rows.filter_map(|row| {
        let text = said(&row.text)?;
        Some((row.id, text))
    })))
}

/// Whether a request asks to put answers right.
fn is_repair(user: &str) -> bool {
    prompt::asked(user).iter().any(|row| row.now.is_some())
}

fn drop_first_token(text: &str) -> String {
    let token = regex::Regex::new(r"\{\{[A-Z]+\d*\}\}").unwrap();
    match token.find(text) {
        Some(found) => format!("{}{}", &text[..found.start()], &text[found.end()..]),
        None => text.to_owned(),
    }
}

/// Rows that go wrong once each in a way of their own, and one that never
/// comes back whole.
#[tokio::test]
async fn bad_answers_are_asked_for_again_and_then_given_up() {
    let texts = [
        "Furnace",
        "Potion",
        "Durability: %s",
        "§aEnergy§r stored",
        "The End?",
    ];
    let file = LaneFile {
        path: "menu.json".into(),
        handler: "language".into(),
        namespace: "test".into(),
        source: texts
            .iter()
            .enumerate()
            .map(|(n, text)| (format!("gui.row{n}.x"), (*text).to_owned()))
            .collect(),
        existing: IndexMap::new(),
    };
    let seen: Mutex<HashMap<String, usize>> = Mutex::default();
    let model = ScriptedModel::new("test/faulty", move |messages: &Messages| {
        let mut seen = seen.lock().unwrap();
        for text in requested(&messages.user) {
            *seen.entry(text).or_default() += 1;
        }
        // An unreadable answer splits the batch.
        let ends = requested(&messages.user).contains(&"The End?".to_owned());
        if ends && seen["The End?"] == 1 {
            return Reply::text("I cannot comply.");
        }
        answer(messages, |text| {
            let early = seen[text] <= 2;
            match text {
                "Furnace" if early => None,
                "Potion" if early => Some(text.to_owned()),
                "Durability: {{ARG}}" if early => Some("de_de: Durability".into()),
                "{{COLOR}}Energy{{RESET}} stored" => Some("de_de: Energie{{RESET}}".into()),
                _ => Some(format!("de_de: {text}")),
            }
        })
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "de_de"),
        options: JobOptions {
            max_concurrent: 1,
            ..plain_options()
        },
        transport: quick_transport(),
        session: "s".to_owned(),
    };
    let (control, terms) = (JobControl::new(), StaticTerms::default());
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let outcome = lane.run(&[file]).await;
    let rows: Vec<(EntryStatus, Option<&str>)> = outcome
        .entries
        .iter()
        .map(|row| (row.status, row.translated_text.as_deref()))
        .collect();
    assert_eq!(rows[0], (EntryStatus::Passed, Some("de_de: Furnace")));
    assert_eq!(rows[1], (EntryStatus::Passed, Some("de_de: Potion")));
    assert_eq!(
        rows[2],
        (EntryStatus::Passed, Some("de_de: Durability: %s"))
    );
    assert_eq!(rows[3].0, EntryStatus::Failed);
    assert_eq!(rows[4], (EntryStatus::Passed, Some("de_de: The End?")));
    let why = &outcome.entries[3].errors[0];
    assert!(
        why.starts_with("{{COLOR}} is there 0 times and has to be there 1 times"),
        "{why}"
    );
    let repairs: Vec<String> = user_messages(&model)
        .into_iter()
        .filter(|user| is_repair(user))
        .collect();
    let said = |wrong: &str| repairs.iter().any(|repair| repair.contains(wrong));
    assert!(said("wrong: {{ARG}} is there 0 times"), "{repairs:?}");
    assert!(said("wrong: still as it is in the source"), "{repairs:?}");
}

// --- jobs ---------------------------------------------------------------------------

fn new_job(root: &Path, target: &str, model: &str, options: JobOptions) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: String::new(),
            modpack: fixture().to_string_lossy().into_owned(),
            source: "en_us".to_owned(),
            target: target.to_owned(),
            model: model.to_owned(),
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

fn plain_options() -> JobOptions {
    JobOptions {
        max_concurrent: 2,
        use_graph: false,
        ..JobOptions::default()
    }
}

#[tokio::test]
async fn worker_replies_follow_the_actual_request_not_the_last_active_file() {
    let file = |path: &str, source| LaneFile {
        path: path.into(),
        handler: "language".into(),
        namespace: "test".into(),
        source,
        existing: IndexMap::new(),
    };
    let files = [
        file(
            "left.json",
            IndexMap::from([
                ("same".into(), "café ".repeat(40)),
                ("lost".into(), "An open door".into()),
                ("damage".into(), "Durability: %s".into()),
                ("fourth".into(), "Hidden chest".into()),
            ]),
        ),
        file(
            "right.json",
            IndexMap::from([("same".into(), "A garden gate".into())]),
        ),
    ];
    let model = ScriptedModel::new("test/concurrent", |messages: &Messages| {
        if requested(&messages.user) == ["A garden gate"] {
            return Reply::error(Some(402), "private diagnostic fixture marker");
        }
        let answer = json!({"1": "왼쪽", "3": "내구도", "4": "상자", "9": "not asked"});
        Reply::text(format!("not part of the public reply {answer}"))
            .after(Duration::from_millis(20))
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: JobOptions {
            batch_size: 4,
            max_refine: 0,
            ..plain_options()
        },
        transport: quick_transport(),
        session: "worker-ledger".into(),
    };
    let log = Mutex::new(Vec::new());
    let events = |event: &LaneEvent| {
        let wire = serde_json::to_value(event).unwrap();
        let text = wire.to_string();
        for private in [
            "private diagnostic fixture marker",
            "not part of the public reply",
            "not asked",
        ] {
            assert!(!text.contains(private));
        }
        if matches!(
            event,
            LaneEvent::BatchStarted { .. } | LaneEvent::BatchFinished { .. }
        ) {
            log.lock().unwrap().push(wire);
        }
    };
    let control = JobControl::new();
    let terms = StaticTerms::default();
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    assert!(matches!(lane.run(&files).await.stop, Stop::Paused(_)));
    assert_eq!(model.requests().len(), 2);
    let log = log.into_inner().unwrap();
    let [left, right, refused, partial] = log.as_slice() else {
        panic!("unexpected worker exchange: {log:?}");
    };
    assert_eq!(left["file"], "left.json");
    assert_eq!(right["file"], "right.json");
    assert_ne!(left["request_id"], right["request_id"]);
    assert_eq!(left["stage"], "translate");
    assert_eq!(left["entries"], 4);
    assert_eq!(left["samples"].as_array().unwrap().len(), 3);
    assert_eq!(
        left["samples"][0]["source"],
        format!("{}…", "café ".repeat(32))
    );
    assert_eq!(right["samples"][0]["source"], "A garden gate");
    assert_eq!(refused["request_id"], right["request_id"]);
    assert_eq!(refused["status"], "error");
    assert_eq!(refused["reason"], "credit");
    assert_eq!(refused["samples"], serde_json::json!([]));
    assert_eq!(partial["request_id"], left["request_id"]);
    assert_eq!(partial["status"], "partial");
    assert_eq!(partial["reason"], "validation");
    let samples = partial["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 3);
    assert_eq!(samples[0]["key"], "same");
    assert_eq!(samples[0]["translated"], "왼쪽");
    assert_eq!(samples[1]["key"], "lost");
    assert_eq!(samples[1]["translated"], Value::Null);
    assert_eq!(samples[1]["errors"][0], "missing translation for this key");
    assert_eq!(samples[2]["translated"], "내구도");
    assert!(
        samples[2]["errors"][0]
            .as_str()
            .unwrap()
            .starts_with("{{ARG}} is there 0 times")
    );
}

/// A run binds what it called a thing. By one word that is the thing's name in
/// its own mod only: other mods have buttons.
#[tokio::test]
async fn a_word_the_run_translated_for_one_mod_stays_with_that_mod() {
    let file = |namespace: &str, rows: &[(&str, &str)]| LaneFile {
        path: format!("mods/{namespace}.jar!/assets/{namespace}/lang/en_us.json"),
        handler: "language".into(),
        namespace: namespace.into(),
        source: rows
            .iter()
            .map(|(key, text)| (key.to_string(), text.to_string()))
            .collect(),
        existing: IndexMap::new(),
    };
    let files = [
        file(
            "deer",
            &[
                ("item.deer.hide", "Hide"),
                ("item.deer.hide.tooltip", "The Hide of a deer keeps warm"),
            ],
        ),
        file("map", &[("gui.map.a", "Click to hide all of the map")]),
        file("jade", &[("gui.jade.a", "Whether to hide the overlay")]),
        file("emi", &[("gui.emi.a", "Search or hide the item list")]),
        file("menu", &[("gui.menu.hide", "Hide")]),
    ];
    let model = ScriptedModel::new("test/one-word", |messages: &Messages| {
        answer(messages, |text| {
            let said = if text.contains("Hide") {
                "가죽"
            } else {
                "번역"
            };
            Some(said.to_owned())
        })
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: JobOptions {
            use_graph: true,
            batch_size: 1,
            ..plain_options()
        },
        transport: quick_transport(),
        session: "one-word".into(),
    };
    let control = JobControl::new();
    let terms = StaticTerms::default();
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    lane.run(&files).await;
    let named = |row: &str| {
        let users = user_messages(&model);
        let about = users.iter().filter(|user| requested(user) == [row]);
        about
            .map(|user| user.contains("Hide → 가죽"))
            .collect::<Vec<_>>()
    };
    assert_eq!(named("The Hide of a deer keeps warm"), [true]);
    assert_eq!(named("Click to hide all of the map"), [false]);
    // Its own name, and the button of the menu.
    assert!(named("Hide").iter().all(|told| !told));
}

#[tokio::test]
async fn pause_finishes_in_flight_batches_and_resume_sends_nothing_twice() {
    let dir = tempfile::tempdir().unwrap();
    let options = JobOptions {
        batch_size: 6,
        ..plain_options()
    };
    let mut job = new_job(dir.path(), "ja_jp", "test/echo", options);
    let lane_files = files("ja_jp");
    let model = Arc::new(ScriptedModel::new("test/echo", |messages: &Messages| {
        echo(messages)
            .after(Duration::from_millis(40))
            .costing(100, 50, 0.01)
    }));
    let control = JobControl::new();
    let log: Mutex<Vec<String>> = Mutex::default();
    let events = |event: &LaneEvent| match event {
        LaneEvent::BatchStarted { request_id, .. } => {
            log.lock().unwrap().push(format!("start {request_id}"));
            if *request_id == 2 {
                control.pause();
                log.lock().unwrap().push("pause".to_owned());
            }
        }
        LaneEvent::BatchFinished { request_id, .. } => {
            log.lock().unwrap().push(format!("finish {request_id}"))
        }
        _ => {}
    };
    let terms = StaticTerms::default();
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &lane_files,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();

    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::User);
    // Both batches in flight finished; nothing started after the pause.
    let log = log.into_inner().unwrap();
    assert_eq!(log, ["start 1", "start 2", "pause", "finish 1", "finish 2"]);
    let texts = |model: &ScriptedModel| -> Vec<String> {
        let users = user_messages(model);
        users.iter().flat_map(|user| requested(user)).collect()
    };
    let first_run = texts(&model);
    assert_eq!(model.requests().len(), 2);
    // Echoed "Yes"/"No" run long enough for a length warning.
    let translated = outcome
        .entries
        .iter()
        .filter(|e| matches!(e.status, EntryStatus::Passed | EntryStatus::Warning))
        .count();
    // Rows that say the same share an answer.
    assert!(translated >= first_run.len());
    assert!(
        outcome
            .entries
            .iter()
            .any(|e| e.status == EntryStatus::Pending)
    );
    assert_eq!(
        outcome.stats.pending_entries,
        outcome.stats.total_entries - translated
    );

    // Durable: the record says paused, the journal holds both batches.
    let reopened = JobDir::open(dir.path(), &job.record.id).unwrap();
    assert_eq!(reopened.record.state, JobState::Paused);
    assert_eq!(
        reopened.checkpoint.load().unwrap().entries.len(),
        translated
    );
    assert!((reopened.record.usage.cost - 0.02).abs() < 1e-9);

    // Resume in a fresh process: only what is missing reaches the model.
    let mut job = reopened;
    let model2 = Arc::new(ScriptedModel::new("test/echo", |messages: &Messages| {
        echo(messages).costing(100, 50, 0.01)
    }));
    let control = JobControl::new();
    let events = |_: &LaneEvent| {};
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &lane_files,
            model: &model2,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);
    // Together the two runs asked for what one run asks for.
    let whole = ScriptedModel::new("test/echo", echo);
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ja_jp"),
        options: job.record.options.clone(),
        transport: quick_transport(),
        session: "s".to_owned(),
    };
    let control = JobControl::new();
    let lane = Lane::new(&config, &whole, &terms, None, &control, &|_| {}, None, None);
    lane.run(&lane_files).await;
    let mut both = first_run;
    both.extend(texts(&model2));
    let mut once = texts(&whole);
    both.sort();
    once.sort();
    assert_eq!(both, once);
    assert!(outcome.entries.iter().all(|e| matches!(
        e.status,
        EntryStatus::Passed | EntryStatus::Warning | EntryStatus::Skipped
    )));
    assert_eq!(job.record.state, JobState::Completed);
    let calls = 2.0 + model2.requests().len() as f64;
    assert!(
        (job.record.usage.cost - 0.01 * calls).abs() < 1e-9,
        "cost spans both runs"
    );
}

/// One entry per request, four at once, no repairs: enough separate calls
/// to watch admission change under a moved ceiling.
fn one_line_options() -> JobOptions {
    JobOptions {
        max_concurrent: 4,
        batch_size: 1,
        max_refine: 0,
        ..plain_options()
    }
}

fn slow_echo() -> ScriptedModel {
    ScriptedModel::new("test/echo", |messages: &Messages| {
        echo(messages).after(Duration::from_millis(20))
    })
}

#[tokio::test]
async fn a_lowered_ceiling_holds_back_new_requests_until_fewer_are_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ja_jp", "test/echo", one_line_options());
    let lane_files = files("ja_jp");
    let model = slow_echo();
    let control = JobControl::new();
    // In flight now, the most before the change, the most at any request
    // started after it.
    let flight = Mutex::new((0usize, 0usize, None::<usize>));
    let events = |event: &LaneEvent| {
        let mut flight = flight.lock().unwrap();
        let (now, before, after) = &mut *flight;
        match event {
            LaneEvent::BatchStarted { .. } => {
                *now += 1;
                if let Some(most) = after {
                    *most = (*most).max(*now);
                } else {
                    *before = (*before).max(*now);
                    if *now == 4 {
                        control.set_concurrency(2);
                        *after = Some(0);
                    }
                }
            }
            LaneEvent::BatchFinished { .. } => *now -= 1,
            _ => {}
        }
    };
    let terms = StaticTerms::default();
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &lane_files,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();

    assert_eq!(outcome.stop, Stop::Completed);
    let (now, before, after) = flight.into_inner().unwrap();
    assert_eq!((now, before), (0, 4));
    // Requests kept going, never more than two at once.
    assert!(matches!(after, Some(1..=2)), "{after:?} in flight");
    assert_eq!(job.record.options.max_concurrent, 2);
}

#[tokio::test]
async fn a_changed_ceiling_is_saved_at_once_and_the_resumed_run_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ja_jp", "test/echo", one_line_options());
    let id = job.record.id.clone();
    let lane_files = files("ja_jp");
    let model = slow_echo();
    let control = JobControl::new();
    let in_flight = Mutex::new(0usize);
    let on_disk = Mutex::new(None);
    let events = |event: &LaneEvent| match event {
        LaneEvent::BatchStarted { .. } => {
            let mut now = in_flight.lock().unwrap();
            *now += 1;
            if control.concurrency().is_none() {
                if *now == 4 {
                    control.set_concurrency(1);
                }
            } else if !control.is_paused() {
                // The first request under the new ceiling: job.json has it
                // while the run still goes, so a crash would not lose it.
                let record = JobDir::open(dir.path(), &id).unwrap().record;
                *on_disk.lock().unwrap() = Some(record.options.max_concurrent);
                control.pause();
            }
        }
        LaneEvent::BatchFinished { .. } => *in_flight.lock().unwrap() -= 1,
        _ => {}
    };
    let terms = StaticTerms::default();
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &lane_files,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(outcome.stop, Stop::Paused(_)));
    assert_eq!(on_disk.into_inner().unwrap(), Some(1));

    // Resume in a fresh process: one request at a time.
    let mut job = JobDir::open(dir.path(), &id).unwrap();
    assert_eq!(job.record.state, JobState::Paused);
    assert_eq!(job.record.options.max_concurrent, 1);
    let model = slow_echo();
    let control = JobControl::new();
    let flight = Mutex::new((0usize, 0usize));
    let events = |event: &LaneEvent| {
        let mut flight = flight.lock().unwrap();
        match event {
            LaneEvent::BatchStarted { .. } => {
                flight.0 += 1;
                flight.1 = flight.1.max(flight.0);
            }
            LaneEvent::BatchFinished { .. } => flight.0 -= 1,
            _ => {}
        }
    };
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &lane_files,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(!model.requests().is_empty());
    assert_eq!(flight.into_inner().unwrap(), (0, 1));
    assert_eq!(job.record.options.max_concurrent, 1);
}

#[tokio::test]
async fn quota_errors_pause_with_the_providers_resume_time() {
    let dir = tempfile::tempdir().unwrap();
    let options = JobOptions {
        max_concurrent: 1,
        ..plain_options()
    };
    let mut job = new_job(dir.path(), "ja_jp", "test/broke", options);
    let model = Arc::new(ScriptedModel::new("test/broke", |_: &Messages| {
        Reply::error(
            Some(429),
            "You have hit your usage limit. Try again in 37 minutes.",
        )
    }));
    let control = JobControl::new();
    let events = |_: &LaneEvent| {};
    let terms = StaticTerms::default();
    let before = now_ms();
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &files("ja_jp"),
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::Quota);
    let resume_at = pause.resume_at_ms.unwrap();
    let wait = 37 * 60_000;
    assert!(resume_at >= before + wait && resume_at <= now_ms() + wait);
    // The account is out: nothing else was tried, nothing marked failed.
    assert_eq!(model.requests().len(), 1);
    assert_eq!(outcome.stats.failed_entries, 0);
    let record = JobDir::open(dir.path(), &job.record.id).unwrap().record;
    assert_eq!(record.state, JobState::Paused);
    assert_eq!(record.pause.unwrap().reason, PauseReason::Quota);
}

fn throttled(wait_ms: u64) -> Reply {
    Reply::error(
        Some(429),
        format!("rate_limit_error: exceeds the rate limit per minute retry-after-ms={wait_ms}"),
    )
}

fn quest_file(lines: impl Iterator<Item = String>) -> Vec<LaneFile> {
    vec![LaneFile {
        path: "kubejs/assets/quests/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "quests".into(),
        source: lines
            .enumerate()
            .map(|(n, line)| (format!("quest.line.{n}"), line))
            .collect(),
        existing: IndexMap::new(),
    }]
}

async fn run_quests(
    files: &[LaneFile],
    model: &ScriptedModel,
    max_concurrent: usize,
    events: &(dyn Fn(&LaneEvent) + Send + Sync),
) -> moru_translate::LaneOutcome {
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ja_jp"),
        options: JobOptions {
            max_concurrent,
            batch_size: 2,
            ..plain_options()
        },
        transport: quick_transport(),
        session: "s".to_owned(),
    };
    let (control, terms) = (JobControl::new(), StaticTerms::default());
    let lane = Lane::new(&config, model, &terms, None, &control, events, None, None);
    lane.run(files).await
}

/// An account that takes three calls a window, as a new one's low rate
/// limit does.
#[tokio::test]
async fn a_low_rate_limit_slows_the_run_and_every_line_is_translated() {
    let window = Duration::from_millis(40);
    let taken: Mutex<Vec<std::time::Instant>> = Mutex::default();
    let model = ScriptedModel::new("test/new-account", move |messages: &Messages| {
        let mut taken = taken.lock().unwrap();
        taken.retain(|at| at.elapsed() < window);
        if taken.len() == 3 {
            return throttled(10);
        }
        taken.push(std::time::Instant::now());
        echo(messages)
    });
    let paces = Mutex::new(Vec::new());
    let events = |event: &LaneEvent| {
        if let LaneEvent::Throttled { until_ms, at_once } = event {
            paces.lock().unwrap().push((until_ms.is_some(), *at_once));
        }
    };
    let files = quest_file((0..60).map(|n| format!("Bring {n} logs")));
    let outcome = run_quests(&files, &model, 8, &events).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(outcome.stats.translated_entries, 60, "{:?}", outcome.stats);

    // Slower with each burst it refused, and told so; it never ran at full
    // speed into the limit call after call.
    let paces = paces.into_inner().unwrap();
    assert_eq!(paces[0], (true, 4), "{paces:?}");
    assert!(paces.contains(&(true, 1)), "{paces:?}");
    assert!(paces.iter().any(|(waiting, _)| !waiting), "{paces:?}");
    let sent = user_messages(&model);
    let batches: HashSet<_> = sent.iter().collect();
    assert_eq!(batches.len(), 30);
    assert!(sent.len() < 90, "{} calls", sent.len());
}

/// A batch whose answer dropped a placeholder: the repair is refused once.
fn refusing_the_first_repair(refusal: Reply) -> ScriptedModel {
    let repairs = Mutex::new(0);
    ScriptedModel::new("test/repair", move |messages: &Messages| {
        if !is_repair(&messages.user) {
            return answer(messages, |text| {
                Some(format!("訳 {}", drop_first_token(text)))
            });
        }
        let mut repairs = repairs.lock().unwrap();
        *repairs += 1;
        if *repairs == 1 {
            return refusal.clone();
        }
        answer(messages, |text| Some(format!("訳 {text}")))
    })
}

fn batches_sent(model: &ScriptedModel) -> usize {
    let users = user_messages(model);
    users.iter().filter(|user| !is_repair(user)).count()
}

#[tokio::test]
async fn a_throttled_repair_waits_and_keeps_its_batchs_answers() {
    let files = quest_file(
        ["Bring %s logs", "Find a village"]
            .map(String::from)
            .into_iter(),
    );
    let model = refusing_the_first_repair(throttled(5));
    let outcome = run_quests(&files, &model, 1, &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(outcome.stats.translated_entries, 2, "{:?}", outcome.entries);
    assert_eq!(batches_sent(&model), 1);
}

#[tokio::test]
async fn an_account_out_of_credit_mid_repair_keeps_the_lines_it_paid_for() {
    let files = quest_file(
        ["Bring %s logs", "Find a village"]
            .map(String::from)
            .into_iter(),
    );
    let model = refusing_the_first_repair(Reply::error(
        Some(400),
        "Your credit balance is too low to access the Anthropic API.",
    ));
    let outcome = run_quests(&files, &model, 1, &|_| {}).await;
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(
        (pause.reason, pause.resume_at_ms),
        (PauseReason::Credit, None)
    );
    assert_eq!(outcome.stats.translated_entries, 1, "{:?}", outcome.entries);
    assert_eq!(outcome.stats.pending_entries, 1);
    assert_eq!(model.requests().len(), 2);
}

#[tokio::test]
async fn a_sign_in_refused_mid_run_pauses_instead_of_failing_the_rest() {
    let files = quest_file((0..10).map(|n| format!("Bring {n} logs")));
    let calls = Mutex::new(0);
    let model = ScriptedModel::new("test/expired", move |messages: &Messages| {
        let mut calls = calls.lock().unwrap();
        *calls += 1;
        if *calls <= 2 {
            echo(messages)
        } else {
            Reply::error(Some(401), "signin-expired: Sign in with ChatGPT again")
        }
    });
    let outcome = run_quests(&files, &model, 1, &|_| {}).await;
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(
        (pause.reason, pause.resume_at_ms),
        (PauseReason::AccountRefused, None)
    );
    // The app's own code for what is wrong stays; a provider's words never do.
    assert_eq!(pause.detail, "signin-expired");
    assert_eq!(outcome.stats.translated_entries, 4);
    assert_eq!(outcome.stats.failed_entries, 0);
    assert_eq!(outcome.stats.pending_entries, 6);
    assert_eq!(model.requests().len(), 3);
}

#[tokio::test]
async fn throttling_that_never_lifts_pauses_resumably() {
    let model = ScriptedModel::new("test/throttled", |_: &Messages| {
        Reply::error(Some(429), "Too Many Requests")
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ja_jp"),
        options: JobOptions {
            max_concurrent: 1,
            ..plain_options()
        },
        // Backoff 5 ms then 10 ms: the third refusal comes after the window.
        transport: TransportPolicy {
            throttle_give_up: Duration::from_millis(8),
            ..quick_transport()
        },
        session: "s".to_owned(),
    };
    let control = JobControl::new();
    let events = |_: &LaneEvent| {};
    let terms = StaticTerms::default();
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    // One file, one batch: the slot freed during backoff has no taker.
    let jar: Vec<LaneFile> = files("ja_jp")
        .into_iter()
        .filter(|f| f.path.contains(".jar!"))
        .collect();
    let outcome = lane.run(&jar).await;
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::RateLimit);
    // No wait it named came true, so there is no time to promise.
    assert_eq!(pause.resume_at_ms, None);
    // Retried the same batch with backoff, never split, nothing failed.
    let users = user_messages(&model);
    assert!(users.len() >= 2 && users.iter().all(|u| *u == users[0]));
    assert_eq!(outcome.stats.failed_entries, 0);
}

#[tokio::test]
async fn transport_errors_retry_the_same_batch() {
    let calls = Mutex::new(0);
    let model = ScriptedModel::new("test/flaky", move |messages: &Messages| {
        let mut calls = calls.lock().unwrap();
        *calls += 1;
        if *calls == 1 {
            Reply::error(Some(503), "server busy, please try again.")
        } else {
            echo(messages)
        }
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: JobOptions {
            max_concurrent: 1,
            ..plain_options()
        },
        transport: quick_transport(),
        session: "s".to_owned(),
    };
    let control = JobControl::new();
    let events = |_: &LaneEvent| {};
    let terms = StaticTerms::default();
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    let lane_files: Vec<LaneFile> = files("ko_kr")
        .into_iter()
        .filter(|f| f.path.contains(".jar!"))
        .collect();
    let outcome = lane.run(&lane_files).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let users = user_messages(&model);
    assert_eq!(users.len(), 2);
    assert_eq!(users[0], users[1], "retried whole, not split");
    assert!(
        outcome
            .entries
            .iter()
            .all(|e| e.status == EntryStatus::Passed)
    );
}

#[tokio::test]
async fn cancel_drops_what_is_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ja_jp", "test/slow", plain_options());
    let model = Arc::new(ScriptedModel::new("test/slow", |messages: &Messages| {
        echo(messages).after(Duration::from_secs(30))
    }));
    let control = JobControl::new();
    let completions = Mutex::new(Vec::new());
    let events = |event: &LaneEvent| match event {
        LaneEvent::BatchStarted { .. } => control.cancel(),
        LaneEvent::BatchFinished { status, .. } => completions.lock().unwrap().push(*status),
        _ => {}
    };
    let terms = StaticTerms::default();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_job(
            &mut job,
            JobRun {
                files: &files("ja_jp"),
                model: &model,
                terms: &terms,
                memory: None,
                control: &control,
                events: &events,
                transport: quick_transport(),
            },
        ),
    )
    .await
    .expect("cancel stops at once")
    .unwrap();
    assert_eq!(outcome.stop, Stop::Cancelled);
    assert_eq!(*completions.lock().unwrap(), [WorkerStatus::Cancelled]);
    assert_eq!(job.record.state, JobState::Cancelled);
    assert!(job.checkpoint.load().unwrap().entries.is_empty());
}

#[tokio::test]
async fn memory_hits_skip_the_model_and_reach_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let pair = LangPair::new("en_us", "ko_kr");
    let tm = moru_core::tm::Tm::open_in_memory().unwrap();
    tm.store(
        &pair,
        "Copper Wand",
        "구리 지팡이",
        moru_core::tm::SHARED_VERSION,
        moru_core::tm::MANUAL_ORIGIN,
        &["item.testmod.*"],
    )
    .unwrap();
    let memory = TmMemory::new(tm, StaticTerms::default(), "");
    let model = ScriptedModel::new("anthropic/claude-sonnet-4-5", echo);
    let config = LaneConfig {
        pair: pair.clone(),
        options: plain_options(),
        transport: quick_transport(),
        session: "s".to_owned(),
    };
    let control = JobControl::new();
    let events = |_: &LaneEvent| {};
    let terms = StaticTerms::default();
    let lane = Lane::new(
        &config,
        &model,
        &terms,
        Some(&memory),
        &control,
        &events,
        None,
        None,
    );
    let lane_files = files("ko_kr");
    let outcome = lane.run(&lane_files).await;

    let hit = outcome
        .entries
        .iter()
        .find(|e| e.key == "item.testmod.copper_wand")
        .unwrap();
    assert_eq!(hit.status, EntryStatus::TmHit);
    assert_eq!(hit.translated_text.as_deref(), Some("구리 지팡이"));
    let asked: Vec<String> = user_messages(&model)
        .iter()
        .flat_map(|user| requested(user))
        .collect();
    assert!(!asked.contains(&"Copper Wand".to_owned()));
    // A finished run remembers what it translated.
    assert_eq!(
        memory.answer(&pair, "", "Arcane Stone").unwrap().as_deref(),
        Some("ko_kr: Arcane Stone")
    );

    let out = dir.path().join("out");
    let job = new_job(
        dir.path(),
        "ko_kr",
        "anthropic/claude-sonnet-4-5",
        plain_options(),
    );
    let generated = write_pack(&job.record, &out, &outcome.entries, &lane_files);
    assert!(generated.left_out.is_empty(), "{:?}", generated.left_out);
    let lock = Lock::read(Path::new(generated.lock_path.as_deref().unwrap())).unwrap();
    let origins: HashMap<String, Origin> = lock
        .files()
        .values()
        .flat_map(|file| {
            file.entries()
                .iter()
                .map(|(key, entry)| (key.clone(), entry.origin()))
        })
        .collect();
    assert_eq!(origins["item.testmod.copper_wand"], Origin::Tm);
    assert_eq!(origins["block.testmod.arcane_stone"], Origin::Model);
    // What the pack already shipped is no translation of ours.
    assert!(!origins.contains_key("item.minecraft.diamond"));
}

/// One lane run against `memory`; the model's requests and the outcome.
async fn run_with(memory: &TmMemory, target: &str) -> (Vec<String>, moru_translate::LaneOutcome) {
    let model = ScriptedModel::new("anthropic/claude-sonnet-4-5", echo);
    let config = LaneConfig {
        pair: LangPair::new("en_us", target),
        options: plain_options(),
        transport: quick_transport(),
        session: "s".to_owned(),
    };
    let control = JobControl::new();
    let events = |_: &LaneEvent| {};
    let terms = StaticTerms::default();
    let lane = Lane::new(
        &config,
        &model,
        &terms,
        Some(memory),
        &control,
        &events,
        None,
        None,
    );
    let outcome = lane.run(&files(target)).await;
    assert_eq!(outcome.stop, Stop::Completed);
    (user_messages(&model), outcome)
}

#[tokio::test]
async fn a_second_run_is_answered_by_the_translation_memory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tm.sqlite3");
    let rules = vec![TermRule::new("Diamond", "다이아몬드", TermOrigin::Vanilla)];

    let memory = TmMemory::new(
        moru_core::tm::Tm::open(&path).unwrap(),
        StaticTerms::new(rules.clone()),
        "",
    );
    let (first, _) = run_with(&memory, "ko_kr").await;
    assert!(!first.is_empty());
    drop(memory);

    // Reopened from disk: every finished entry comes back without a call.
    let memory = TmMemory::new(
        moru_core::tm::Tm::open(&path).unwrap(),
        StaticTerms::new(rules.clone()),
        "",
    );
    let (second, outcome) = run_with(&memory, "ko_kr").await;
    assert!(second.is_empty(), "the model was asked again: {second:?}");
    let fresh: Vec<_> = outcome
        .entries
        .iter()
        .filter(|e| e.status != EntryStatus::Skipped)
        .collect();
    assert!(!fresh.is_empty());
    assert!(fresh.iter().all(|e| e.status == EntryStatus::TmHit));

    // Another pair shares nothing.
    let (other, outcome) = run_with(&memory, "ja_jp").await;
    assert!(!other.is_empty());
    assert!(
        outcome
            .entries
            .iter()
            .all(|e| e.status != EntryStatus::TmHit)
    );

    // A changed name asks again for the rows that have it, and no other.
    let changed = vec![TermRule::new("Arcane Stone", "비전석", TermOrigin::Manual)];
    let memory = TmMemory::new(
        moru_core::tm::Tm::open(&path).unwrap(),
        StaticTerms::new(changed),
        "",
    );
    let (again, _) = run_with(&memory, "ko_kr").await;
    let asked: Vec<String> = again.iter().flat_map(|user| requested(user)).collect();
    assert!(asked.contains(&"Arcane Stone".to_owned()));
    assert!(
        asked.iter().all(|text| text.contains("Arcane Stone")),
        "{asked:?}"
    );
}

fn write_lang(dir: &Path, source: &Value, target: &Value) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("en_us.json"), serde_json::to_vec(source).unwrap()).unwrap();
    fs::write(dir.join("ko_kr.json"), serde_json::to_vec(target).unwrap()).unwrap();
}

fn scanned_korean_files(pack: &Path) -> Vec<LaneFile> {
    let scan = Scanner::new("en_us", "ko_kr", &[]).scan(pack).unwrap();
    let (files, unsupported) = lane_files(&scan, None);
    assert!(unsupported.is_empty(), "{unsupported:?}");
    assert_eq!(files.len(), 1);
    files
}

#[tokio::test]
async fn a_mod_with_complete_korean_localization_never_calls_the_model() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path().join("pack");
    let input = temp.path().join("jar");
    let human = "§6JEI에서 %s를 찾아요§r";
    write_lang(
        &input.join("assets/example/lang"),
        &json!({
            "guide.find": "§6Find %s in JEI§r",
            "gui.done": "Done",
            "stat.energy": "32 RF/t",
            "stat.plugin": "JEI",
            "stat.arg": "%s",
        }),
        &json!({"guide.find": human, "gui.done": "완료", "stat.plugin": "JEI"}),
    );
    let archive = pack.join("mods/example.jar");
    moru_core::output::create_zip_from_directory(&input, &archive).unwrap();
    let original = fs::read(&archive).unwrap();
    let files = scanned_korean_files(&pack);
    let model = ScriptedModel::new("test/unexpected", |_: &Messages| {
        panic!("no entry should have reached the model")
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: JobOptions::default(),
        transport: quick_transport(),
        session: "test".to_owned(),
    };
    let terms = StaticTerms::default();
    let control = JobControl::new();
    let events = |event: &LaneEvent| {
        if let LaneEvent::Plan { total, settled } = event {
            assert_eq!((*total, *settled), (0, 0));
        }
    };
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    let outcome = lane.run(&files).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(model.requests().is_empty());
    assert_eq!(outcome.stats.usage.calls, 0);
    assert_eq!(outcome.stats.skipped_entries, 5);
    let outputs = moru_translate::file_outputs(&outcome.entries, &files, "test/unexpected");
    assert_eq!(outputs[0].full["guide.find"], human);
    assert!(outputs[0].fresh.is_empty());
    assert_eq!(fs::read(archive).unwrap(), original);
}

#[tokio::test]
async fn a_partial_korean_pack_only_sends_missing_or_untranslated_entries() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path().join("pack");
    let lang = pack.join("kubejs/assets/example/lang");
    let human = "  §dJEI에서 %1$s를 찾아요§r  ";
    write_lang(
        &lang,
        &json!({
            "gui.keep": "§6Find %1$s in JEI§r",
            "gui.copy": "Read the guide",
            "gui.reworded": "Open the toolbox",
            "gui.blank": "Change difficulty",
            "gui.missing": "Adjust brightness",
            "gui.controls": "§eContinue with %s§r",
            "gui.on": "ON",
            "gui.off": "OFF",
            "stat.energy": "32 RF/t",
            "stat.plugin": "JEI",
            "stat.value": "%s / %s",
            "stat.number": "75%",
            "painting.example.moon.author": "Vincent van Gogh",
        }),
        &json!({
            "gui.keep": human,
            "gui.copy": "&AREAD THE <b>GUIDE</b>&R",
            "gui.reworded": "Click here to open the menu",
            "gui.blank": " \t",
            "gui.controls": "§e%s§r",
            "gui.on": "on",
            "stat.plugin": "JEI",
            "painting.example.moon.author": "Vincent van Gogh",
        }),
    );
    let original_source = fs::read(lang.join("en_us.json")).unwrap();
    let original_target = fs::read(lang.join("ko_kr.json")).unwrap();
    let files = scanned_korean_files(&pack);
    let said = [
        ("Read the guide", "안내서를 읽어요"),
        ("Open the toolbox", "도구 상자를 열어요"),
        ("Change difficulty", "난이도를 바꿔요"),
        ("Adjust brightness", "밝기를 조절해요"),
        (
            "{{COLOR}}Continue with {{ARG}}{{RESET}}",
            "{{COLOR}}{{ARG}}로 계속해요{{RESET}}",
        ),
        ("ON", "켬"),
        ("OFF", "끔"),
    ];
    let model = ScriptedModel::new("test/korean", move |messages: &Messages| {
        answer(messages, |text| {
            let (_, said) = said.iter().find(|(source, _)| *source == text)?;
            Some((*said).to_owned())
        })
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: plain_options(),
        transport: quick_transport(),
        session: "test".to_owned(),
    };
    let control = JobControl::new();
    let terms = StaticTerms::default();
    let events = |event: &LaneEvent| {
        if let LaneEvent::Plan { total, settled } = event {
            assert_eq!((*total, *settled), (7, 0));
        }
    };
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    let outcome = lane.run(&files).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let users = user_messages(&model);
    assert_eq!(users.len(), 1);
    let sent: HashSet<String> = requested(&users[0]).into_iter().collect();
    assert_eq!(sent, said.map(|(text, _)| text.to_owned()).into());
    assert_eq!(outcome.stats.translated_entries, 7);
    assert_eq!(outcome.stats.skipped_entries, 6);
    let outputs = moru_translate::file_outputs(&outcome.entries, &files, "test/korean");
    assert_eq!(outputs[0].full["gui.keep"], human);
    assert!(!outputs[0].fresh.contains_key("gui.keep"));

    let out = temp.path().join("exports");
    let mut record = new_job(temp.path(), "ko_kr", "test/korean", plain_options()).record;
    record.modpack = pack.to_str().unwrap().to_owned();
    let generated = write_pack(&record, &out, &outcome.entries, &files);
    assert!(generated.left_out.is_empty(), "{:?}", generated.left_out);
    assert_eq!(generated.override_files.len(), 1);
    let merged: Value =
        serde_json::from_slice(&fs::read(&generated.override_files[0]).unwrap()).unwrap();
    assert_eq!(merged["gui.keep"], human);
    assert_eq!(merged["gui.controls"], "§e%s(으)로 계속해요§r");
    assert_eq!(merged["stat.value"], "%s / %s");
    assert_eq!(fs::read(lang.join("en_us.json")).unwrap(), original_source);
    assert_eq!(fs::read(lang.join("ko_kr.json")).unwrap(), original_target);
}

#[tokio::test]
async fn installed_targets_win_and_resume_reuses_only_matching_sources() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ko_kr", "test/korean", plain_options());
    let path = "kubejs/assets/example/lang/en_us.json";
    let installed = "§6JEI 안내§r";
    let changed = "Open the revised guide";
    let paid = "Look up recipes";
    let old = "Read the previous guide";
    let file = LaneFile {
        path: path.to_owned(),
        handler: "language".to_owned(),
        namespace: "example".to_owned(),
        source: [
            ("gui.installed", "Open JEI guide"),
            ("gui.changed", changed),
            ("gui.paid", paid),
        ]
        .map(|(key, text)| (key.to_owned(), text.to_owned()))
        .into_iter()
        .collect(),
        existing: [
            ("gui.installed", installed),
            ("gui.changed", "Use the open button"),
        ]
        .map(|(key, text)| (key.to_owned(), text.to_owned()))
        .into_iter()
        .collect(),
    };
    job.checkpoint
        .start(json!({"identity": identity(&fixture(), "en_us", "ko_kr")}))
        .unwrap();
    job.checkpoint
        .record_batch(
            path,
            &[
                (
                    "gui.installed".to_owned(),
                    source_digest("Open JEI guide"),
                    "이전 모델의 결과".to_owned(),
                ),
                (
                    "gui.changed".to_owned(),
                    source_digest(old),
                    "이전 안내".to_owned(),
                ),
                (
                    "gui.paid".to_owned(),
                    source_digest(paid),
                    "조합법 확인".to_owned(),
                ),
            ],
            false,
        )
        .unwrap();
    let tm = moru_core::tm::Tm::open_in_memory().unwrap();
    let memory = TmMemory::new(tm, StaticTerms::default(), "");
    let version = &memory.version("", old);
    assert!(
        memory
            .tm()
            .remember(&LangPair::new("en_us", "ko_kr"), old, "이전 안내", version)
    );
    assert!(memory.tm().remember(
        &LangPair::new("de_de", "ko_kr"),
        changed,
        "다른 언어",
        version
    ));
    let model = ScriptedModel::new("test/korean", |_: &Messages| {
        Reply::text(json!({"1": "새 안내를 열어요"}).to_string())
    });
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &[file],
            model: &model,
            terms: &StaticTerms::default(),
            memory: Some(&memory),
            control: &JobControl::new(),
            events: &|_: &LaneEvent| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);
    let users = user_messages(&model);
    assert_eq!(users.len(), 1);
    assert_eq!(requested(&users[0]), [changed]);
    let translated = |key| {
        outcome
            .entries
            .iter()
            .find(|entry| entry.key == key)
            .unwrap()
            .translated_text
            .as_deref()
            .unwrap()
    };
    assert_eq!(translated("gui.installed"), installed);
    assert_eq!(translated("gui.changed"), "새 안내를 열어요");
    assert_eq!(translated("gui.paid"), "조합법 확인");
}

#[tokio::test]
async fn a_reworded_english_model_answer_is_not_graph_context_or_memory() {
    let temp = tempfile::tempdir().unwrap();
    write_lang(
        &temp.path().join("kubejs/assets/example/lang"),
        &json!({
            "item.example.wrench": "Wrench",
            "item.example.wrench.tooltip": "Tighten the assembly with the Wrench.",
        }),
        &json!({}),
    );
    let files = scanned_korean_files(temp.path());
    let english = "Click here to open the guide";
    let model = ScriptedModel::new("test/korean", move |messages: &Messages| {
        answer(messages, |text| {
            Some(match text {
                "Wrench" => english.to_owned(),
                _ => "렌치로 조여요.".to_owned(),
            })
        })
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: JobOptions::default(),
        transport: quick_transport(),
        session: "test".to_owned(),
    };
    let memory = TmMemory::new(
        moru_core::tm::Tm::open_in_memory().unwrap(),
        StaticTerms::default(),
        "",
    );
    let control = JobControl::new();
    let terms = StaticTerms::default();
    let lane = Lane::new(
        &config,
        &model,
        &terms,
        Some(&memory),
        &control,
        &|_: &LaneEvent| {},
        None,
        None,
    );
    let outcome = lane.run(&files).await;
    let users = user_messages(&model);
    assert_eq!(users.len(), 2, "two waves, no extra retry");
    assert!(!users.iter().any(|user| user.contains(english)));
    let invalid = outcome
        .entries
        .iter()
        .find(|entry| entry.key == "item.example.wrench")
        .unwrap();
    assert_eq!(invalid.status, EntryStatus::Warning);
    assert!(
        invalid
            .errors
            .iter()
            .any(|error| error.contains("still appears to be in English"))
    );
    assert_eq!(memory.answer(&config.pair, "", "Wrench").unwrap(), None,);
}

const FILTER: &str = "$(li)$(#800)'Emi'/$ (or $(#800)\"Emi\"/$) matches the $(item)Drone/$.";
const PORTAL: &str = "See the [guide](https://example.org/portal) for the $(item)Portal/$.";
const HATCH: &str = "Open the $(item)Hatch/$ to leave.";

/// A Patchouli guide entry with one page for each of `texts`.
fn guide_pack(root: &Path, texts: &[&str]) -> Vec<LaneFile> {
    let path = root.join("patchouli_books/drones/en_us/entries/filter.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let pages: Vec<Value> = texts
        .iter()
        .map(|text| json!({"type": "patchouli:text", "text": text}))
        .collect();
    fs::write(path, json!({"pages": pages}).to_string()).unwrap();
    scanned_korean_files(root)
}

/// The answers a guidebook gets: `answers` by the page's text as the model
/// sees it, then `fixed` for every repair.
fn guide_model(answers: &'static [(&'static str, &'static str)], fixed: &str) -> ScriptedModel {
    let fixed = fixed.to_owned();
    ScriptedModel::new("test/korean", move |messages: &Messages| {
        if is_repair(&messages.user) {
            return answer(messages, |_| Some(fixed.clone()));
        }
        answer(messages, |text| {
            assert!(!text.contains("/$"), "the reset is a token: {text}");
            let (_, said) = answers
                .iter()
                .find(|(marker, _)| text.contains(marker))
                .unwrap_or_else(|| panic!("no answer for {text}"));
            Some((*said).to_owned())
        })
    })
}

async fn run_guide(
    files: &[LaneFile],
    model: &ScriptedModel,
    memory: Option<&TmMemory>,
) -> moru_translate::LaneOutcome {
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: plain_options(),
        transport: quick_transport(),
        session: "test".to_owned(),
    };
    let control = JobControl::new();
    let terms = StaticTerms::default();
    Lane::new(
        &config,
        model,
        &terms,
        memory,
        &control,
        &|_: &LaneEvent| {},
        None,
        None,
    )
    .run(files)
    .await
}

#[tokio::test]
async fn an_answer_the_writer_refuses_is_repaired_or_sent_back_to_the_model() {
    let temp = tempfile::tempdir().unwrap();
    let files = guide_pack(temp.path(), &[FILTER, PORTAL]);
    let model = guide_model(
        &[
            // The reset lost its space: mended here, without another call.
            (
                "Emi",
                "{{BR}}{{COLOR1}}'Emi'{{RESET}}(또는 {{COLOR1}}\"Emi\"{{RESET}})는 {{COLOR2}}드론{{RESET}}과 맞아요.",
            ),
            // The link changed: only the model can put it back.
            (
                "Portal",
                "{{COLOR}}차원문{{RESET}}은 [안내서](https://example.org/gate)를 보세요.",
            ),
        ],
        "{{COLOR}}차원문{{RESET}}은 [안내서](https://example.org/portal)를 보세요.",
    );
    let outcome = run_guide(&files, &model, None).await;
    let rows: Vec<_> = outcome
        .entries
        .iter()
        .map(|entry| (entry.status, entry.translated_text.as_deref().unwrap()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                EntryStatus::Passed,
                "$(li)$(#800)'Emi'/$ (또는 $(#800)\"Emi\"/$)는 $(item)드론/$과 맞아요."
            ),
            (
                EntryStatus::Passed,
                "$(item)차원문/$은 [안내서](https://example.org/portal)를 보세요."
            ),
        ]
    );
    let users = user_messages(&model);
    assert_eq!(users.len(), 2, "one batch and one repair");
    assert_eq!(
        prompt::asked(&users[1])[0].wrong,
        [
            "markup https://example.org/portal dropped (1x); it must appear exactly as in the source",
            "markup https://example.org/gate added or duplicated (1x); do not invent markup"
        ]
    );
}

#[tokio::test]
async fn an_answer_the_writer_still_refuses_is_failed_and_never_remembered() {
    const BROKEN: &str = "{{COLOR}}차원문{{RESET}}은 [안내서](https://example.org/gate)를 보세요.";
    let temp = tempfile::tempdir().unwrap();
    let files = guide_pack(temp.path(), &[PORTAL, HATCH]);
    let model = guide_model(
        &[
            ("Portal", BROKEN),
            ("Hatch", "{{COLOR}}해치{{RESET}}를 열고 나가세요."),
        ],
        BROKEN,
    );
    let memory = TmMemory::new(
        moru_core::tm::Tm::open_in_memory().unwrap(),
        StaticTerms::default(),
        "",
    );
    let outcome = run_guide(&files, &model, Some(&memory)).await;
    let [portal, hatch] = outcome.entries.as_slice() else {
        panic!("two pages: {:?}", outcome.entries);
    };
    assert_eq!(portal.status, EntryStatus::Failed);
    assert_eq!(
        portal.errors,
        [
            "markup https://example.org/portal dropped (1x); it must appear exactly as in the source",
            "markup https://example.org/gate added or duplicated (1x); do not invent markup",
        ]
    );
    assert_eq!(outcome.stats.failed_entries, 1);
    assert_eq!(hatch.status, EntryStatus::Passed);
    let pair = LangPair::new("en_us", "ko_kr");
    let remembered = |source| memory.answer(&pair, "", source).unwrap();
    assert_eq!(remembered(PORTAL), None);
    assert!(remembered(HATCH).is_some());

    // The export carries the page that holds and names the one that doesn't.
    let job = new_job(temp.path(), "ko_kr", "test/korean", plain_options());
    let out = temp.path().join("out");
    let record = JobRecord {
        modpack: temp.path().to_string_lossy().into_owned(),
        ..job.record.clone()
    };
    let generated = write_pack(&record, &out, &outcome.entries, &files);
    assert_eq!(generated.override_files.len(), 1);
    let written: Value =
        serde_json::from_slice(&fs::read(&generated.override_files[0]).unwrap()).unwrap();
    assert_eq!(written["pages"][0]["text"], PORTAL);
    assert_eq!(
        written["pages"][1]["text"],
        "$(item)해치/$를 열고 나가세요."
    );
}

/// A text another file kept fine can be one this file's writer refuses.
#[tokio::test]
async fn a_memory_the_writer_refuses_is_translated_again_and_a_mendable_one_is_not() {
    let temp = tempfile::tempdir().unwrap();
    let files = guide_pack(temp.path(), &[PORTAL, HATCH]);
    let pair = LangPair::new("en_us", "ko_kr");
    let tm = moru_core::tm::Tm::open_in_memory().unwrap();
    for (source, text) in [
        (PORTAL, "안내서에서 차원문을 보세요."),
        (HATCH, "$(item)해치$를 열고 나가세요."),
    ] {
        tm.store::<&str>(
            &pair,
            source,
            text,
            moru_core::tm::SHARED_VERSION,
            moru_core::tm::MANUAL_ORIGIN,
            &[],
        )
        .unwrap();
    }
    let memory = TmMemory::new(tm, StaticTerms::default(), "");
    let model = guide_model(
        &[(
            "Portal",
            "{{COLOR}}차원문{{RESET}}은 [안내서](https://example.org/portal)를 보세요.",
        )],
        "",
    );
    let outcome = run_guide(&files, &model, Some(&memory)).await;
    let rows: Vec<_> = outcome
        .entries
        .iter()
        .map(|entry| (entry.status, entry.translated_text.as_deref().unwrap()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                EntryStatus::Passed,
                "$(item)차원문/$은 [안내서](https://example.org/portal)를 보세요."
            ),
            (EntryStatus::TmHit, "$(item)해치/$를 열고 나가세요."),
        ]
    );
    assert_eq!(user_messages(&model).len(), 1);
}

#[tokio::test]
async fn large_first_file_can_stop_in_preparation_and_resume_without_losing_paid_rows() {
    // Thousands of distinct names, one file with an ordinal run, and many
    // later files. A tutorial-sized input doesn't exercise either boundary.
    let mut input = vec![LaneFile {
        path: "assets/factory/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "factory".into(),
        source: (0..4096)
            .map(|i| {
                (
                    format!("item.factory.press{i}"),
                    format!("Copper Press {i}"),
                )
            })
            .collect(),
        existing: IndexMap::new(),
    }];
    input.extend((0..128).map(|i| LaneFile {
        path: format!("quests/chapter{i}.json"),
        handler: "quests".into(),
        namespace: "factory".into(),
        source: IndexMap::from([("title".into(), format!("Find the Copper Press {i}."))]),
        existing: IndexMap::new(),
    }));
    let temp = tempfile::tempdir().unwrap();
    let mut job = new_job(
        temp.path(),
        "ja_jp",
        "test/large",
        JobOptions {
            max_concurrent: 1,
            batch_size: 12,
            ..JobOptions::default()
        },
    );
    let terms = StaticTerms::default();
    let no_call = ScriptedModel::new("test/large", |_: &Messages| {
        panic!("preparation sent a request")
    });
    let control = JobControl::new();
    let (signal, mut received) = tokio::sync::mpsc::unbounded_channel();
    let events = |event: &LaneEvent| {
        assert!(
            !matches!(event, LaneEvent::Progress { .. } | LaneEvent::Plan { .. }),
            "pause must take effect inside the large first file"
        );
        if let LaneEvent::Preparing {
            phase: "classify",
            done: Some(128),
            total: Some(4224),
        } = event
        {
            signal.send(()).unwrap();
        }
    };
    // Pause from a different future on the SAME executor, in the first file.
    let (first, _) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            run_job(
                &mut job,
                JobRun {
                    files: &input,
                    model: &no_call,
                    terms: &terms,
                    memory: None,
                    control: &control,
                    events: &events,
                    transport: quick_transport(),
                }
            ),
            async {
                received.recv().await.unwrap();
                control.pause();
            }
        )
    })
    .await
    .expect("classify must yield to the control task");
    let first = first.unwrap();
    assert!(matches!(first.stop, Stop::Paused(_)));
    assert!(!first.has_result());
    let result = job.dir.join(moru_translate::job::RESULT_FILE);
    assert!(!result.exists());

    // Reach an actual scripted provider call, not just Plan/BatchStarted.
    let control = JobControl::new();
    let model = ScriptedModel::new("test/large", echo);
    let events = |event: &LaneEvent| {
        if let LaneEvent::BatchStarted {
            samples, entries, ..
        } = event
        {
            assert!(!samples.is_empty() && *entries <= 12);
            control.pause();
        }
    };
    let partial = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(partial.stop, Stop::Paused(_)));
    assert_eq!(model.requests().len(), 1);
    let paid = job.checkpoint.load().unwrap().entries;
    assert_eq!(paid.len(), 12);
    let saved = fs::read(&result).unwrap();
    let id = job.record.id.clone();
    for phase in ["memory", "classify", "graph", "batches"] {
        let control = JobControl::new();
        let mut job = JobDir::open(temp.path(), &id).unwrap();
        let stopped = run_job(&mut job, JobRun {
            files: &input, model: &no_call, terms: &terms, memory: None, control: &control,
            events: &|event| {
                if matches!(event, LaneEvent::Preparing { phase: actual, .. } if *actual == phase) {
                    control.cancel();
                }
            }, transport: quick_transport(),
        }).await.unwrap();
        assert_eq!(stopped.stop, Stop::Cancelled);
        assert!(!stopped.has_result());
        assert_eq!(fs::read(&result).unwrap(), saved);
        assert_eq!(job.record.state, JobState::Cancelled);
        assert_eq!(job.record.usage.calls, 1);
        assert_eq!(job.checkpoint.load().unwrap().entries, paid);
        let last: Value = serde_json::from_str(
            fs::read_to_string(job.checkpoint.path())
                .unwrap()
                .lines()
                .last()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(last["t"], "end");
        assert_eq!(last["status"], "cancelled");
    }
    // A second process can resume after even an interrupted replay. Its
    // next admitted call buys only new rows; usage/journal retain both.
    let control = JobControl::new();
    let model = ScriptedModel::new("test/large", echo);
    let mut job = JobDir::open(temp.path(), &id).unwrap();
    let resumed = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &|event| {
                if matches!(event, LaneEvent::BatchStarted { .. }) {
                    control.pause();
                }
            },
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(resumed.stop, Stop::Paused(_)));
    let users = user_messages(&model);
    assert_eq!(users.len(), 1);
    let paid: HashSet<&str> = paid
        .keys()
        .filter(|(file, _)| *file == input[0].path)
        .map(|(_, key)| input[0].source[key].as_str())
        .collect();
    let again = requested(&users[0]);
    assert!(again.iter().all(|text| !paid.contains(text.as_str())));
    assert_eq!(job.record.usage.calls, 2);
    assert_eq!(job.checkpoint.load().unwrap().entries.len(), 24);
}

#[tokio::test]
async fn cancelling_after_pause_interrupts_the_admitted_call() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ja_jp", "test/hung", plain_options());
    let model = ScriptedModel::new("test/hung", |m: &Messages| {
        echo(m).after(Duration::from_secs(60))
    });
    let (signal, mut received) = tokio::sync::mpsc::unbounded_channel();
    let control = JobControl::new();
    let sink = |event: &LaneEvent| {
        if matches!(event, LaneEvent::BatchStarted { .. }) {
            control.pause();
            signal.send(()).unwrap();
        }
    };
    let input = files("ja_jp");
    let terms = StaticTerms::default();
    let (result, _) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(
            run_job(
                &mut job,
                JobRun {
                    files: &input,
                    model: &model,
                    terms: &terms,
                    memory: None,
                    control: &control,
                    events: &sink,
                    transport: quick_transport(),
                }
            ),
            async {
                received.recv().await.unwrap();
                control.cancel();
            }
        )
    })
    .await
    .expect("stop after pause must drop the outstanding provider call");
    assert_eq!(result.unwrap().stop, Stop::Cancelled);
    assert_eq!(model.requests().len(), 1);
    assert_eq!(job.record.state, JobState::Cancelled);
}

#[tokio::test]
async fn pause_keeps_valid_rows_from_a_partial_answer_without_admitting_repairs() {
    let temp = tempfile::tempdir().unwrap();
    let mut job = new_job(temp.path(), "ja_jp", "test/partial", plain_options());
    let input = [LaneFile {
        path: "menu.json".into(),
        handler: "language".into(),
        namespace: "fixture".into(),
        source: IndexMap::from([
            ("left".into(), "Open the door".into()),
            ("right".into(), "Close the window".into()),
        ]),
        existing: IndexMap::new(),
    }];
    let model = ScriptedModel::new("test/partial", |_: &Messages| {
        Reply::text(r#"{"1": "ドアを開ける"}"#)
    });
    let control = JobControl::new();
    let terms = StaticTerms::default();
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &|event| {
                if matches!(event, LaneEvent::BatchStarted { .. }) {
                    control.pause();
                }
            },
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(model.requests().len(), 1);
    assert!(matches!(outcome.stop, Stop::Paused(_)));
    assert_eq!(outcome.stats.pending_entries, 1);
    let journal = job.checkpoint.load().unwrap();
    assert_eq!(journal.entries.len(), 1);
    assert!(
        journal
            .matches("menu.json", "left", &source_digest("Open the door"))
            .is_some()
    );
    let second = ScriptedModel::new("test/partial", echo);
    let complete = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &second,
            terms: &terms,
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(complete.stop, Stop::Completed);
    assert_eq!(second.requests().len(), 1);
    assert_eq!(requested(&user_messages(&second)[0]), ["Close the window"]);
}

#[tokio::test]
async fn a_refused_repair_keeps_the_paid_first_answer_and_pauses_for_budget() {
    let temp = tempfile::tempdir().unwrap();
    let mut job = new_job(temp.path(), "ja_jp", "test/partial", plain_options());
    let input = [LaneFile {
        path: "menu.json".into(),
        handler: "language".into(),
        namespace: "fixture".into(),
        source: IndexMap::from([
            ("left".into(), "Open the door".into()),
            ("right".into(), "Close the window".into()),
        ]),
        existing: IndexMap::new(),
    }];
    // The first answer misses a row and costs $0.50 of the $1 cap; the
    // repair for that row may cost $0.60, and nothing else is out.
    let model = ScriptedModel::new("test/partial", |_: &Messages| {
        Reply::text(r#"{"1": "ドアを開ける"}"#).costing(1_000, 100, 0.5)
    })
    .with_ceiling(0.6);
    let control = JobControl::new();
    control.set_budget(Budget::new(Some(1.0), 0.0));
    let terms = StaticTerms::default();
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &|_| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    // The repair never went out, and the job paused for its budget.
    assert_eq!(model.requests().len(), 1);
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("{:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::Budget);
    assert_eq!(control.budget().refused_usd(), Some(0.6));
    // The paid row is kept; the missing one waits for the next run.
    assert_eq!(outcome.stats.pending_entries, 1);
    let journal = job.checkpoint.load().unwrap();
    assert!(
        journal
            .matches("menu.json", "left", &source_digest("Open the door"))
            .is_some()
    );
    assert!((journal.usage.cost - 0.5).abs() < 1e-12);

    // A larger cap sends only the missing row.
    let second = ScriptedModel::new("test/partial", echo);
    let resumed = JobControl::new();
    resumed.set_budget(Budget::new(Some(5.0), journal.usage.cost));
    let complete = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &second,
            terms: &terms,
            memory: None,
            control: &resumed,
            events: &|_| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(complete.stop, Stop::Completed);
    assert_eq!(requested(&user_messages(&second)[0]), ["Close the window"]);
}

#[tokio::test]
async fn unusable_compact_reply_splits_without_losing_aliases_or_protected_tokens() {
    let mut source: IndexMap<_, _> = (0..60)
        .map(|i| (format!("k.{i}.v"), format!("§6Slot {i}")))
        .collect();
    source.insert("k.alias.v".into(), "§aSlot 0".into());
    let file = LaneFile {
        path: "slots.json".into(),
        handler: "language".into(),
        namespace: "fixture".into(),
        source,
        existing: IndexMap::new(),
    };
    let model = ScriptedModel::new("test/short", |messages| {
        if requested(&messages.user).len() > 30 {
            return Reply::text("no usable answer");
        }
        answer(messages, |text| {
            assert!(text.starts_with("{{COLOR}}Slot "));
            Some(text.replace("Slot", "칸"))
        })
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: JobOptions {
            compact_short_batches: true,
            ..plain_options()
        },
        transport: quick_transport(),
        session: "split-short".into(),
    };
    let terms = StaticTerms::default();
    let control = JobControl::new();
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let outcome = lane.run(&[file]).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let sizes: Vec<_> = user_messages(&model)
        .iter()
        .map(|user| requested(user).len())
        .collect();
    assert_eq!(sizes, [60, 30, 30]);
    assert_eq!(outcome.entries.len(), 61);
    for row in &outcome.entries {
        assert!(matches!(
            row.status,
            EntryStatus::Passed | EntryStatus::Warning
        ));
        assert_eq!(
            row.translated_text.as_ref().unwrap(),
            &row.source_text.replace("Slot", "칸")
        );
    }
}

#[tokio::test]
async fn unchanged_retries_overlap_across_files_and_pause_spends_only_admitted_retries() {
    use moru_llm::{AssistantMessage, Request};
    use moru_translate::TranslationModel;
    use moru_translate::model::BoxFuture;

    // No timer decides who wins. Neither admitted call can reply until the
    // second has actually started and closed admission to the third file.
    struct UntilPause<'a>(&'a ScriptedModel, &'a JobControl);
    impl TranslationModel for UntilPause<'_> {
        fn id(&self) -> String {
            self.0.id()
        }
        fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
            let reply = self.0.complete(request);
            Box::pin(async move {
                self.1.stopped().await;
                reply.await
            })
        }
    }

    const TITLE: &str = "quest.demo.title";
    const KEY: &str = "quest.demo.description";
    let temp = tempfile::tempdir().unwrap();
    let mut job = new_job(
        temp.path(),
        "ko_kr",
        "test/retries",
        JobOptions {
            use_graph: true,
            batch_size: 1,
            ..plain_options()
        },
    );
    // Every first pass was paid for but copied the source. The known title
    // gives each retry a distinct sibling context despite identical key names.
    job.checkpoint
        .start(moru_translate::run::checkpoint_header(&job.record))
        .unwrap();
    let files: Vec<_> = (0..3)
        .map(|i| {
            let path = format!("file{i}.json");
            let source = format!("Explore the cave {i}");
            job.checkpoint
                .record_batch(
                    &path,
                    &[(KEY.to_owned(), source_digest(&source), source.clone())],
                    false,
                )
                .unwrap();
            LaneFile {
                path,
                handler: "language".into(),
                namespace: "demo".into(),
                source: IndexMap::from([
                    (TITLE.into(), format!("Guide {i}")),
                    (KEY.into(), source),
                ]),
                existing: IndexMap::from([(TITLE.into(), format!("길잡이 {i}"))]),
            }
        })
        .collect();
    let model = ScriptedModel::new("test/retries", |messages| {
        let [text] = &requested(&messages.user)[..] else {
            panic!("one row a call: {}", messages.user)
        };
        let i = text.rsplit(' ').next().unwrap();
        assert!(
            messages
                .user
                .contains("A first try left these rows as they were")
        );
        let title = format!("= \"Guide {i}\" → \"길잡이 {i}\"");
        assert!(messages.user.contains(&title), "{}", messages.user);
        // The first one is the source once more.
        answer(messages, |text| match i {
            "0" => Some(text.to_owned()),
            _ => Some(format!("동굴 {i} 탐험")),
        })
    });
    let terms = StaticTerms::default();
    let control = JobControl::new();
    let starts = Mutex::new(HashSet::new());
    let events = |event: &LaneEvent| {
        if let LaneEvent::BatchStarted { file, stage, .. } = event {
            assert_eq!(*stage, WorkerStage::Unchanged);
            let mut starts = starts.lock().unwrap();
            assert!(starts.insert(file.clone()));
            assert!(starts.len() <= 2);
            if starts.len() == 2 {
                control.pause();
            }
        }
    };
    let paused = tokio::time::timeout(
        Duration::from_secs(5),
        run_job(
            &mut job,
            JobRun {
                files: &files,
                model: &UntilPause(&model, &control),
                terms: &terms,
                memory: None,
                control: &control,
                events: &events,
                transport: quick_transport(),
            },
        ),
    )
    .await
    .expect("independent retry files must fill both slots")
    .unwrap();
    assert!(matches!(paused.stop, Stop::Paused(_)));
    assert_eq!(model.requests().len(), 2);
    let journal = job.checkpoint.load().unwrap();
    for (i, file) in files.iter().enumerate() {
        let source = &file.source[KEY];
        let paid = journal
            .matches(&file.path, KEY, &source_digest(source))
            .unwrap();
        assert_eq!(paid.retried, i < 2);
        let expected = if i == 1 { "동굴 1 탐험" } else { source };
        assert_eq!(paid.text, expected);
        assert!(paused.entries.iter().any(|row| {
            row.file == file.path
                && row.key == KEY
                && row.translated_text.as_deref() == Some(expected)
                && matches!(row.status, EntryStatus::Passed | EntryStatus::Warning)
        }));
    }

    let completed = run_job(
        &mut job,
        JobRun {
            files: &files,
            model: &model,
            terms: &terms,
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(completed.stop, Stop::Completed);
    let messages = user_messages(&model);
    assert_eq!(messages.len(), 3);
    assert_eq!(requested(&messages[2]), ["Explore the cave 2"]);
}

// --- label rules ------------------------------------------------------------------

/// The rules call's answer in most tests below.
const RULES: &[(&str, &str)] = &[
    ("Better Blockz", "베터 블록즈"),
    ("Cabletiers", "케이블 티어즈"),
    ("Chisel", "치즐"),
];

/// An excerpt of a real pack's collapsible groups: Better Blockz ×12,
/// Cabletiers ×6, Chisel ×6, heads used once or twice and two entries
/// without a label.
fn collapsible_groups() -> LaneFile {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/collapsible_groups.json");
    LaneFile {
        path: "config/collapsiblegroups/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "collapsiblegroups".into(),
        source: serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap(),
        existing: IndexMap::new(),
    }
}

fn label_options() -> JobOptions {
    JobOptions {
        batch_size: 8,
        max_concurrent: 1,
        max_refine: 0,
        ..JobOptions::default()
    }
}

fn label_config(options: JobOptions) -> LaneConfig {
    LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options,
        transport: quick_transport(),
        session: "labels".into(),
    }
}

fn rules_request(user: &str) -> bool {
    user.contains(moru_translate::rules::HEADING)
}

/// Renders a mod name its own way in every batch and never reads the
/// glossary, as the batches of the reported run did. `rules` answers the
/// rules call; a head it lacks goes unanswered.
fn drifting_model(rules: &'static [(&'static str, &'static str)]) -> ScriptedModel {
    drifting_model_losing(rules, &[])
}

/// [`drifting_model`] that never answers the `lost` texts, so they fail.
fn drifting_model_losing(
    rules: &'static [(&'static str, &'static str)],
    lost: &'static [&'static str],
) -> ScriptedModel {
    let batches = Mutex::new(0usize);
    ScriptedModel::new("test/drift", move |messages: &Messages| {
        if rules_request(&messages.user) {
            return answer(messages, |head| {
                let (_, target) = rules.iter().find(|(source, _)| *source == head)?;
                Some((*target).to_owned())
            });
        }
        let batch = {
            let mut count = batches.lock().unwrap();
            *count += 1;
            *count - 1
        };
        answer(messages, |text| {
            if lost.contains(&text) {
                return None;
            }
            Some(match text.split_once(": ") {
                Some((head, rest)) => format!("{}: {rest} 묶음", drift(head, batch)),
                None => format!("{text} 묶음"),
            })
        })
    })
}

fn drift(head: &str, batch: usize) -> &str {
    let renderings: &[&'static str] = match head {
        "Better Blockz" => &["베터 블록즈", "Better Blockz", "베터블록즈"],
        "Cabletiers" => &["Cabletiers", "케이블 티어", "케이블티어즈"],
        "Chisel" => &["끌", "Chisel", "치즐"],
        _ => return head,
    };
    renderings[batch % renderings.len()]
}

/// How the translations of `head`'s label entries render the head.
fn rendered_heads(outcome: &moru_translate::LaneOutcome, head: &str) -> HashSet<String> {
    let label = format!("{head}: ");
    outcome
        .entries
        .iter()
        .filter(|entry| entry.source_text.starts_with(&label))
        .map(|entry| {
            let text = entry.translated_text.as_deref().unwrap();
            text.split_once(": ")
                .map_or(text, |(rendered, _)| rendered)
                .to_owned()
        })
        .collect()
}

fn heads(rendered: &str) -> HashSet<String> {
    HashSet::from([rendered.to_owned()])
}

#[tokio::test]
async fn one_rules_call_gives_each_recurring_label_one_rendering() {
    let input = [collapsible_groups()];
    let terms = StaticTerms::default();
    // Without the rules the batches disagree, as in the reported run.
    let model = drifting_model(RULES);
    let config = label_config(JobOptions {
        use_graph: false,
        ..label_options()
    });
    let control = JobControl::new();
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let unruled = lane.run(&input).await;
    assert_eq!(rendered_heads(&unruled, "Better Blockz").len(), 3);
    assert_eq!(rendered_heads(&unruled, "Cabletiers").len(), 2);

    let model = drifting_model(RULES);
    let config = label_config(label_options());
    let stages = Mutex::new(Vec::new());
    let phases = Mutex::new(Vec::new());
    let events = |event: &LaneEvent| match event {
        LaneEvent::BatchStarted { stage, file, .. } => {
            stages.lock().unwrap().push((*stage, file.clone()))
        }
        LaneEvent::Preparing { phase, .. } => phases.lock().unwrap().push(*phase),
        _ => {}
    };
    let control = JobControl::new();
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    let outcome = lane.run(&input).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let stages = stages.into_inner().unwrap();
    assert_eq!(
        stages[0],
        (WorkerStage::Rules, input[0].path.clone()),
        "settled before the first wave"
    );
    assert_eq!(
        stages
            .iter()
            .filter(|(stage, _)| *stage == WorkerStage::Rules)
            .count(),
        1
    );
    assert!(phases.into_inner().unwrap().contains(&"rules"));
    let users = user_messages(&model);
    let rules_calls: Vec<&String> = users.iter().filter(|user| rules_request(user)).collect();
    let [rules_call] = rules_calls.as_slice() else {
        panic!("{} rules calls", rules_calls.len());
    };
    assert_eq!(
        requested(rules_call),
        ["Better Blockz", "Cabletiers", "Chisel"]
    );
    // Each with one of the labels it stands in.
    assert!(rules_call.contains("Amber Core") && rules_call.contains("Acacia Planks"));
    // Three short names: the call adds little beyond the shared instructions.
    assert!(rules_call.len() < 2_000, "{}", rules_call.len());

    for (head, target) in [
        ("Better Blockz", "베터 블록즈"),
        ("Cabletiers", "케이블 티어즈"),
        ("Chisel", "치즐"),
    ] {
        // The model ignored every rule; the heads were put back.
        assert_eq!(rendered_heads(&outcome, head), heads(target), "{head}");
        let rule = format!("{head} → {target}");
        for user in users.iter().filter(|user| !rules_request(user)) {
            let label = format!("{head}: ");
            let labelled = requested(user).iter().any(|text| text.starts_with(&label));
            assert_eq!(user.contains(&rule), labelled, "{head}: {user}");
        }
    }
    // Heads used once or twice, and entries without a label, are the model's.
    assert_eq!(rendered_heads(&outcome, "Animal Pen"), heads("Animal Pen"));
    let elevators = outcome
        .entries
        .iter()
        .find(|entry| entry.source_text == "Elevators")
        .unwrap();
    assert_eq!(elevators.translated_text.as_deref(), Some("Elevators 묶음"));
    assert!(
        outcome
            .entries
            .iter()
            .all(|entry| entry.status == EntryStatus::Passed),
        "{:?}",
        outcome.entries
    );
}

#[tokio::test]
async fn a_resumed_job_keeps_its_label_rules_without_asking_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ko_kr", "test/drift", label_options());
    let input = [collapsible_groups()];
    let terms = StaticTerms::default();
    let model = drifting_model(RULES);
    let control = JobControl::new();
    let events = |event: &LaneEvent| {
        if let LaneEvent::BatchStarted {
            stage: WorkerStage::Translate,
            ..
        } = event
        {
            control.pause();
        }
    };
    let paused = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(paused.stop, Stop::Paused(_)));
    assert_eq!(user_messages(&model).len(), 2);
    let pair = LangPair::new("en_us", "ko_kr");
    let journal = JobDir::open(dir.path(), &job.record.id)
        .unwrap()
        .checkpoint
        .load()
        .unwrap();
    let saved: Vec<(&str, &str)> = journal
        .label_rules(&pair)
        .unwrap()
        .iter()
        .map(|rule| (rule.source.as_str(), rule.target.as_str()))
        .collect();
    assert_eq!(
        saved,
        [
            ("Better Blockz", "베터 블록즈"),
            ("Cabletiers", "케이블 티어즈"),
            ("Chisel", "치즐")
        ]
    );

    // Asked again, the model would answer differently; it never is.
    let other = drifting_model(&[
        ("Better Blockz", "더 나은 블록"),
        ("Cabletiers", "케이블 등급"),
        ("Chisel", "끌"),
    ]);
    let resumed = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &other,
            terms: &terms,
            memory: None,
            control: &JobControl::new(),
            events: &|event| {
                assert!(!matches!(
                    event,
                    LaneEvent::BatchStarted {
                        stage: WorkerStage::Rules,
                        ..
                    } | LaneEvent::Preparing { phase: "rules", .. }
                ));
            },
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(resumed.stop, Stop::Completed);
    assert!(!user_messages(&other).iter().any(|user| rules_request(user)));
    assert_eq!(
        rendered_heads(&resumed, "Better Blockz"),
        heads("베터 블록즈")
    );
    assert_eq!(
        rendered_heads(&resumed, "Cabletiers"),
        heads("케이블 티어즈")
    );
    assert_eq!(rendered_heads(&resumed, "Chisel"), heads("치즐"));
}

#[tokio::test]
async fn label_rules_the_shipped_translations_agree_on_need_no_call() {
    let shipped = |chisel: &str| {
        let mut file = collapsible_groups();
        file.existing = [
            ("better_blockz_amber_core", "베터 블록즈: 호박 코어"),
            ("better_blockz_armz", "베터 블록즈: 암즈"),
            (
                "cable_tiers_creative_autocrafters",
                "케이블 티어즈: 크리에이티브 자동 제작기",
            ),
            (
                "cable_tiers_creative_constructors",
                "케이블 티어즈: 크리에이티브 건설기",
            ),
            ("chisel_acacia_planks", "치즐: 아카시아 판자"),
            ("chisel_aluminum", chisel),
        ]
        .map(|(key, text)| (format!("collapsible_groups.group.{key}"), text.to_owned()))
        .into_iter()
        .collect();
        [file]
    };
    let terms = StaticTerms::default();
    let config = label_config(label_options());
    let control = JobControl::new();

    let model = drifting_model(&[]);
    let input = shipped("치즐: 알루미늄");
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let outcome = lane.run(&input).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(!user_messages(&model).iter().any(|user| rules_request(user)));
    assert_eq!(
        rendered_heads(&outcome, "Better Blockz"),
        heads("베터 블록즈")
    );
    assert_eq!(
        rendered_heads(&outcome, "Cabletiers"),
        heads("케이블 티어즈")
    );
    assert_eq!(rendered_heads(&outcome, "Chisel"), heads("치즐"));

    // Only a head the shipped translations split on reaches the model.
    let model = drifting_model(RULES);
    let input = shipped("끌: 알루미늄");
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let outcome = lane.run(&input).await;
    let users = user_messages(&model);
    let asked: Vec<Vec<String>> = users
        .iter()
        .filter(|user| rules_request(user))
        .map(|user| requested(user))
        .collect();
    assert_eq!(asked, [["Chisel"]]);
    assert_eq!(
        rendered_heads(&outcome, "Cabletiers"),
        heads("케이블 티어즈")
    );
}

#[tokio::test]
async fn heads_the_glossary_or_a_definer_already_binds_get_no_label_rule() {
    let terms = StaticTerms::new(vec![TermRule::new(
        "Cabletiers",
        "케이블티어스",
        TermOrigin::Manual,
    )]);
    let items = LaneFile {
        path: "assets/chisel/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "chisel".into(),
        source: IndexMap::from([("item.chisel.chisel".into(), "Chisel".into())]),
        existing: IndexMap::new(),
    };
    let input = [collapsible_groups(), items];
    let model = drifting_model(RULES);
    let config = label_config(label_options());
    let control = JobControl::new();
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let outcome = lane.run(&input).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let users = user_messages(&model);
    let asked: Vec<Vec<String>> = users
        .iter()
        .filter(|user| rules_request(user))
        .map(|user| requested(user))
        .collect();
    assert_eq!(asked, [["Better Blockz"]]);
    let rule = "Cabletiers → 케이블티어스";
    assert!(users.iter().any(|user| user.contains(rule)));
}

#[tokio::test]
async fn hundreds_of_heads_go_out_in_job_sized_batches_most_frequent_first() {
    let mut source = IndexMap::new();
    for i in 0..320 {
        for j in 0..3 {
            source.insert(format!("group.{i}.{j}"), format!("Pack {i:03}: Item {j}"));
        }
    }
    for j in 0..5 {
        source.insert(format!("group.top.{j}"), format!("Top Pack: Item {j}"));
    }
    let input = [LaneFile {
        path: "groups.json".into(),
        handler: "language".into(),
        namespace: "groups".into(),
        source,
        existing: IndexMap::new(),
    }];
    let model = ScriptedModel::new("test/cap", echo);
    let options = JobOptions::default();
    let batch_size = options.batch_size;
    let config = label_config(options);
    let terms = StaticTerms::default();
    let control = JobControl::new();
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    assert_eq!(lane.run(&input).await.stop, Stop::Completed);
    let users = user_messages(&model);
    let asked: Vec<Vec<String>> = users
        .iter()
        .filter(|user| rules_request(user))
        .map(|user| requested(user))
        .collect();
    let max = moru_translate::rules::MAX_RULES;
    assert_eq!(asked.len(), max.div_ceil(batch_size));
    assert!(asked.iter().all(|keys| keys.len() <= batch_size));
    // The cap keeps the most frequent head, then the first heads seen.
    let sent: HashSet<String> = asked.into_iter().flatten().collect();
    let expected: HashSet<String> = std::iter::once("Top Pack".to_owned())
        .chain((0..max - 1).map(|i| format!("Pack {i:03}")))
        .collect();
    assert_eq!(sent, expected);
}

#[tokio::test]
async fn stopping_during_the_rules_call_keeps_no_partial_rules_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ko_kr", "test/drift", label_options());
    let input = [collapsible_groups()];
    let terms = StaticTerms::default();
    let pair = LangPair::new("en_us", "ko_kr");

    // Cancel drops the call in flight: nothing is settled.
    let slow = ScriptedModel::new("test/drift", |messages: &Messages| {
        echo(messages).after(Duration::from_secs(30))
    });
    let control = JobControl::new();
    let events = |event: &LaneEvent| {
        if let LaneEvent::BatchStarted {
            stage: WorkerStage::Rules,
            ..
        } = event
        {
            control.cancel();
        }
    };
    let cancelled = tokio::time::timeout(
        Duration::from_secs(5),
        run_job(
            &mut job,
            JobRun {
                files: &input,
                model: &slow,
                terms: &terms,
                memory: None,
                control: &control,
                events: &events,
                transport: quick_transport(),
            },
        ),
    )
    .await
    .expect("cancel drops the rules call")
    .unwrap();
    assert_eq!(cancelled.stop, Stop::Cancelled);
    assert!(!cancelled.has_result());
    assert_eq!(slow.requests().len(), 1);
    assert_eq!(job.checkpoint.load().unwrap().label_rules(&pair), None);

    // Pause lets the call in flight finish, and its whole answer is kept.
    let model = drifting_model(RULES);
    let control = JobControl::new();
    let events = |event: &LaneEvent| {
        if let LaneEvent::BatchStarted {
            stage: WorkerStage::Rules,
            ..
        } = event
        {
            control.pause();
        }
    };
    let paused = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(paused.stop, Stop::Paused(_)));
    assert_eq!(user_messages(&model).len(), 1);
    let journal = job.checkpoint.load().unwrap();
    assert_eq!(journal.label_rules(&pair).map(<[_]>::len), Some(3));

    let model = drifting_model(RULES);
    let done = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(done.stop, Stop::Completed);
    assert!(!user_messages(&model).iter().any(|user| rules_request(user)));
    assert_eq!(rendered_heads(&done, "Chisel"), heads("치즐"));
    assert_eq!(
        job.record.usage.calls,
        1 + user_messages(&model).len() as u64
    );
}

#[tokio::test]
async fn a_pause_between_rules_batches_keeps_no_partial_rules() {
    let dir = tempfile::tempdir().unwrap();
    let options = JobOptions {
        batch_size: 2,
        ..label_options()
    };
    let mut job = new_job(dir.path(), "ko_kr", "test/drift", options);
    let input = [collapsible_groups()];
    let terms = StaticTerms::default();
    let pair = LangPair::new("en_us", "ko_kr");
    let rules_calls = |model: &ScriptedModel| -> Vec<Vec<String>> {
        user_messages(model)
            .iter()
            .filter(|user| rules_request(user))
            .map(|user| requested(user))
            .collect()
    };

    let model = drifting_model(RULES);
    let control = JobControl::new();
    let events = |event: &LaneEvent| {
        if let LaneEvent::BatchStarted {
            stage: WorkerStage::Rules,
            ..
        } = event
        {
            control.pause();
        }
    };
    let paused = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events: &events,
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(paused.stop, Stop::Paused(_)));
    // The first batch finished; the second never started, so none is kept.
    assert_eq!(rules_calls(&model).len(), 1);
    assert_eq!(job.checkpoint.load().unwrap().label_rules(&pair), None);

    let model = drifting_model(RULES);
    let done = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &model,
            terms: &terms,
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(done.stop, Stop::Completed);
    assert_eq!(
        rules_calls(&model),
        [vec!["Better Blockz", "Cabletiers"], vec!["Chisel"]]
    );
    assert_eq!(rendered_heads(&done, "Chisel"), heads("치즐"));
    assert_eq!(
        job.checkpoint
            .load()
            .unwrap()
            .label_rules(&pair)
            .map(<[_]>::len),
        Some(3)
    );
}

#[tokio::test]
async fn retrying_failed_rows_in_review_keeps_the_jobs_label_rules() {
    const LOST: &[&str] = &[
        "collapsible_groups.group.better_blockz_azur",
        "collapsible_groups.group.better_blockz_bitt",
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), "ko_kr", "test/drift", label_options());
    let input = [collapsible_groups()];
    let first = drifting_model_losing(RULES, &["Better Blockz: Azur", "Better Blockz: Bitt"]);
    let outcome = run_job(
        &mut job,
        JobRun {
            files: &input,
            model: &first,
            terms: &StaticTerms::default(),
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: quick_transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);

    let review = Review::new(&job);
    let failed: Vec<RowId> = review
        .list(ReviewFilter::Failed)
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(
        failed.iter().map(|id| id.key.as_str()).collect::<Vec<_>>(),
        LOST
    );
    // The retry's model keeps the English head and never reads the glossary.
    let retry = ScriptedModel::new("test/drift", |messages: &Messages| {
        answer(messages, |text| Some(format!("{text} 묶음")))
    });
    let preview = review.retranslate(&failed, &retry).await.unwrap();
    assert!(preview.failures.is_empty(), "{:?}", preview.failures);
    let texts: Vec<&str> = preview
        .changes
        .iter()
        .map(|change| change.after.as_str())
        .collect();
    assert_eq!(texts, ["베터 블록즈: Azur 묶음", "베터 블록즈: Bitt 묶음"]);
    let users = user_messages(&retry);
    assert_eq!(users.len(), 1);
    assert!(users[0].contains("Better Blockz → 베터 블록즈"));
}

#[tokio::test]
async fn the_games_interface_strings_stay_out_of_prompts_and_mod_text_warnings() {
    let pair = LangPair::new("en_us", "ko_kr");
    let vanilla = moru_core::glossary::vanilla::rules(&pair).unwrap();
    let terms = RunGlossary::new(pair, vanilla.to_vec());
    // Good Korean that words the mod's text its own way, and an off
    // rendering of one of the game's own keys.
    let rows = [
        (
            "tooltip.drills.drill",
            "Hold right click to drill through Stone",
            "우클릭을 누르고 있으면 암석을 뚫어요",
        ),
        (
            "item.drills.red_alloy",
            "Red Alloy Upgrade",
            "붉은 합금 강화",
        ),
        ("item.drills.diamond_drill", "Diamond Drill", "다이아 드릴"),
        ("item.minecraft.diamond", "Diamond", "다이아"),
    ];
    let file = LaneFile {
        path: "assets/drills/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "drills".into(),
        source: rows
            .iter()
            .map(|(key, source, _)| ((*key).to_owned(), (*source).to_owned()))
            .collect(),
        existing: IndexMap::new(),
    };
    let model = ScriptedModel::new("test/vanilla", move |messages: &Messages| {
        answer(messages, |text| {
            let (_, _, said) = rows.iter().find(|(_, source, _)| *source == text)?;
            Some((*said).to_owned())
        })
    });
    let config = label_config(JobOptions {
        max_refine: 0,
        ..plain_options()
    });
    let control = JobControl::new();
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let outcome = lane.run(&[file]).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let users = user_messages(&model);
    assert_eq!(users.len(), 1);
    for name in ["Diamond → 다이아몬드 (item)", "Stone → 돌 (block)"] {
        assert!(users[0].contains(name), "{}", users[0]);
    }
    for interface in ["Hold →", "Right →", "Red →", "Upgrade →"] {
        assert!(!users[0].contains(interface), "{}", users[0]);
    }
    let row = |key: &str| outcome.entries.iter().find(|e| e.key == key).unwrap();
    for key in [
        "tooltip.drills.drill",
        "item.drills.red_alloy",
        "item.drills.diamond_drill",
    ] {
        assert_eq!(row(key).status, EntryStatus::Passed, "{:?}", row(key));
    }
    // The game's own key still has to use the game's name.
    let game = row("item.minecraft.diamond");
    assert_eq!(game.status, EntryStatus::Warning);
    assert!(
        game.errors
            .iter()
            .any(|error| error.contains("'다이아몬드'")),
        "{:?}",
        game.errors
    );
}

#[tokio::test]
async fn a_mod_name_the_game_uses_as_an_interface_string_never_binds_the_job() {
    let pair = LangPair::new("en_us", "ko_kr");
    let vanilla = moru_core::glossary::vanilla::rules(&pair).unwrap();
    let terms = RunGlossary::new(pair, vanilla.to_vec());
    let rows = [
        ("item.gadgets.upgrade", "Upgrade", "강화 부품"),
        ("block.gadgets.switch_off", "Off", "꺼짐"),
        ("item.gadgets.mana_drill", "Mana Drill", "마나 드릴"),
        (
            "tooltip.gadgets.upgrade",
            "Install an Upgrade to dig faster",
            "업그레이드를 끼우면 더 빨리 파요",
        ),
        (
            "tooltip.gadgets.switch",
            "Turn it off to save power",
            "꺼 두면 전력을 아껴요",
        ),
        (
            "tooltip.gadgets.mana_drill",
            "The Mana Drill digs with mana",
            "마나 드릴은 마나로 파요",
        ),
    ];
    let file = LaneFile {
        path: "assets/gadgets/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "gadgets".into(),
        source: rows
            .iter()
            .map(|(key, source, _)| ((*key).to_owned(), (*source).to_owned()))
            .collect(),
        existing: IndexMap::new(),
    };
    let model = ScriptedModel::new("test/bindings", move |messages: &Messages| {
        answer(messages, |text| {
            let (_, _, said) = rows.iter().find(|(_, source, _)| *source == text)?;
            Some((*said).to_owned())
        })
    });
    let config = label_config(JobOptions {
        max_concurrent: 1,
        ..JobOptions::default()
    });
    let control = JobControl::new();
    let lane = Lane::new(&config, &model, &terms, None, &control, &|_| {}, None, None);
    let outcome = lane.run(&[file]).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let users = user_messages(&model);
    let tooltips = users
        .iter()
        .find(|user| user.contains("Install an Upgrade"))
        .unwrap();
    // A real name of the pack binds; words the game uses in its interface
    // stay free, though no prompt carries the game's reading of them.
    assert!(tooltips.contains("Mana Drill → 마나 드릴"), "{tooltips}");
    for word in ["Upgrade →", "Off →", "OFF →"] {
        assert!(!tooltips.contains(word), "{tooltips}");
    }
    assert!(
        outcome
            .entries
            .iter()
            .all(|entry| entry.status == EntryStatus::Passed),
        "{:?}",
        outcome.entries
    );
}

/// A list of a map's rows, as its scan gives them.
fn map_rows(path: &str, rows: &[(&str, &str)]) -> LaneFile {
    LaneFile {
        path: path.to_owned(),
        handler: "map".to_owned(),
        namespace: String::new(),
        source: rows
            .iter()
            .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect(),
        existing: IndexMap::new(),
    }
}

#[tokio::test]
async fn a_maps_text_is_shortened_to_fit_and_its_names_are_judged_together() {
    let files = [
        map_rows(
            "level.dat!/names",
            &[
                ("item.bread", "Bread"),
                ("item.crimson_key", "Crimson Key"),
                ("item.loaf", "Loaf"),
                ("item.red_key.compared", "Red Key"),
            ],
        ),
        map_rows(
            "level.dat!/signs/overworld",
            &[
                ("1_1_1.front", "Read me"),
                ("2_1_1.front.styled", "Press <2>Start"),
            ],
        ),
    ];
    let model = ScriptedModel::new("test/korean", |messages: &Messages| {
        if is_repair(&messages.user) {
            return answer(messages, |_| Some("읽어 보세요".to_owned()));
        }
        answer(messages, |text| {
            Some(match text {
                "Bread" | "Loaf" => "빵".to_owned(),
                "Red Key" | "Crimson Key" => "빨간 열쇠".to_owned(),
                "Read me" => "이 표지판을 꼭 읽어 보세요 ".repeat(8),
                // The colour of `Start` is a token like any tag.
                "Press {{TAG}}Start" => "{{TAG}}시작".to_owned(),
                other => panic!("no answer for {other}"),
            })
        })
    });
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: plain_options(),
        transport: quick_transport(),
        session: "test".to_owned(),
    };
    let (control, terms) = (JobControl::new(), StaticTerms::default());
    let events = |_: &LaneEvent| {};
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    let outcome = lane.run(&files).await;

    // The sign alone went back to the model, with what was wrong.
    let repairs: Vec<String> = user_messages(&model)
        .iter()
        .flat_map(|user| prompt::asked(user))
        .flat_map(|row| row.wrong)
        .collect();
    assert_eq!(repairs.len(), 1, "{repairs:?}");
    assert!(
        repairs[0].starts_with("text is too long for a sign"),
        "{repairs:?}"
    );
    // Two breads are fine. Two keys that a command tells apart aren't.
    let rows: Vec<_> = outcome
        .entries
        .iter()
        .map(|row| {
            (
                row.key.as_str(),
                row.status,
                row.errors.first().map_or("", String::as_str),
            )
        })
        .collect();
    let same = "another name in this map has the same translation";
    let expected = [
        ("item.bread", EntryStatus::Passed, ""),
        ("item.crimson_key", EntryStatus::Failed, same),
        ("item.loaf", EntryStatus::Passed, ""),
        ("item.red_key.compared", EntryStatus::Failed, same),
        ("1_1_1.front", EntryStatus::Passed, ""),
        ("2_1_1.front.styled", EntryStatus::Passed, ""),
    ];
    assert_eq!(rows.len(), expected.len(), "{rows:?}");
    for ((key, status, error), expected) in rows.into_iter().zip(expected) {
        assert_eq!((key, status), (expected.0, expected.1), "{error}");
        assert!(error.starts_with(expected.2), "{key}: {error}");
    }
}
