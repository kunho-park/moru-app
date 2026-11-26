//! Slow mode over a fake batch endpoint: a wave's batches go out as one
//! remote batch, answers land like streamed ones, what failed goes out in the
//! next round, a restarted job collects what it already sent, pause stops new
//! rounds but still collects what is out, and cancel cancels it.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use moru_llm::batch::{BatchError, BatchResult, BatchState, BatchStatus};
use moru_llm::{AssistantMessage, Request};
use moru_translate::job::{JobDir, JobRecord, JobState, PauseReason, now_ms};
use moru_translate::model::{BoxFuture, echo, messages_of, user_fields};
use moru_translate::prompt::Messages;
use moru_translate::{
    Budget, EntryStatus, JobControl, JobOptions, JobRun, LaneEvent, LaneFile, LaneOutcome,
    RemoteBatches, Reply, ScriptedModel, StaticTerms, Stop, TranslationModel, TransportPolicy,
    run_job,
};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

const MODEL: &str = "anthropic/claude-haiku-5-5";

/// A provider's batch endpoint in memory: a batch ends once the test lets
/// it, and `answers` answers each of its requests.
struct FakeRemote {
    answers: ScriptedModel,
    state: Mutex<Fake>,
}

#[derive(Default)]
struct Fake {
    next: u64,
    /// Every submission, in order: its id and requests.
    batches: IndexMap<String, Vec<Request>>,
    /// Batches stay running while held.
    held: bool,
    cancelled: Vec<String>,
    /// The most one request may cost.
    ceiling: f64,
}

impl FakeRemote {
    fn new(respond: impl Fn(&Messages) -> Reply + Send + Sync + 'static) -> Arc<FakeRemote> {
        Arc::new(FakeRemote {
            answers: ScriptedModel::new(MODEL, respond),
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Fake> {
        self.state.lock().unwrap()
    }

    fn hold(&self, held: bool) {
        self.lock().held = held;
    }

    /// The requests of each submission, in order.
    fn rounds(&self) -> Vec<Vec<Request>> {
        self.lock().batches.values().cloned().collect()
    }
}

fn digest(request: &Request) -> String {
    let messages = messages_of(request);
    Sha256::digest(format!("{}\u{1f}{}", messages.system, messages.user).as_bytes())
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl RemoteBatches for FakeRemote {
    fn model(&self) -> String {
        MODEL.to_owned()
    }

    fn ceiling_usd(&self, _request: &Request) -> f64 {
        self.lock().ceiling
    }

    fn custom_id(&self, request: &Request) -> Result<String, Box<AssistantMessage>> {
        Ok(digest(request))
    }

    fn submit<'a>(
        &'a self,
        requests: &'a [Request],
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            let mut fake = self.lock();
            fake.next += 1;
            let id = format!("msgbatch_{}", fake.next);
            fake.batches.insert(id.clone(), requests.to_vec());
            Ok(BatchStatus::new(id, BatchState::Running))
        })
    }

    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            let state = if self.lock().held {
                BatchState::Running
            } else {
                BatchState::Ended
            };
            Ok(BatchStatus::new(id, state))
        })
    }

    fn results<'a>(
        &'a self,
        status: &'a BatchStatus,
    ) -> BoxFuture<'a, Result<Vec<BatchResult>, BatchError>> {
        Box::pin(async move {
            let requests = self
                .lock()
                .batches
                .get(&status.id)
                .cloned()
                .unwrap_or_default();
            let mut results = Vec::new();
            // Batch results come back in any order.
            for request in requests.iter().rev() {
                results.push(BatchResult {
                    custom_id: digest(request),
                    message: self.answers.complete(request).await,
                });
            }
            Ok(results)
        })
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            self.lock().cancelled.push(id.to_owned());
            Ok(BatchStatus::new(id, BatchState::Canceling))
        })
    }
}

/// The job's model: streaming calls go to `streaming`, the lane's calls to
/// the batch endpoint.
struct BatchModel {
    streaming: ScriptedModel,
    remote: Arc<FakeRemote>,
}

impl BatchModel {
    fn new(remote: &Arc<FakeRemote>) -> BatchModel {
        BatchModel {
            streaming: ScriptedModel::new(MODEL, echo),
            remote: remote.clone(),
        }
    }
}

impl TranslationModel for BatchModel {
    fn id(&self) -> String {
        MODEL.to_owned()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        self.streaming.complete(request)
    }

    fn batches(&self) -> Option<Arc<dyn RemoteBatches>> {
        Some(self.remote.clone())
    }
}

fn file(path: &str, rows: &[(&str, &str)]) -> LaneFile {
    LaneFile {
        path: path.to_owned(),
        handler: "language".to_owned(),
        namespace: "test".to_owned(),
        source: rows
            .iter()
            .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect(),
        existing: IndexMap::new(),
    }
}

fn options() -> JobOptions {
    JobOptions {
        slow: true,
        batch_size: 2,
        use_graph: false,
        ..JobOptions::default()
    }
}

fn new_job(root: &Path, options: JobOptions) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: String::new(),
            modpack: root.to_string_lossy().into_owned(),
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

fn transport() -> TransportPolicy {
    TransportPolicy {
        backoff_base: Duration::from_millis(1),
        backoff_max: Duration::from_millis(5),
        slow_poll_first: Duration::from_millis(5),
        slow_poll_max: Duration::from_millis(20),
        ..TransportPolicy::default()
    }
}

async fn run(
    job: &mut JobDir,
    files: &[LaneFile],
    model: &BatchModel,
    control: &JobControl,
    events: &(dyn Fn(&LaneEvent) + Send + Sync),
) -> LaneOutcome {
    let terms = StaticTerms::default();
    run_job(
        job,
        JobRun {
            files,
            model,
            terms: &terms,
            memory: None,
            control,
            events,
            transport: transport(),
        },
    )
    .await
    .unwrap()
}

fn status_of<'o>(outcome: &'o LaneOutcome, key: &str) -> &'o moru_translate::EntryResult {
    outcome
        .entries
        .iter()
        .find(|entry| entry.key == key)
        .unwrap_or_else(|| panic!("an entry for {key}"))
}

/// Every key of a translate request.
fn keys_of(request: &Request) -> Vec<String> {
    user_fields(&messages_of(request).user)
        .get("entries")
        .and_then(|entries| serde_json::from_str::<IndexMap<String, String>>(entries).ok())
        .map(|entries| entries.into_keys().collect())
        .unwrap_or_default()
}

fn is_refine(request: &Request) -> bool {
    user_fields(&messages_of(request).user).contains_key("bad_translation")
}

/// The record kinds of the job's journal, in order.
fn journal_kinds(job: &JobDir) -> Vec<String> {
    std::fs::read_to_string(job.checkpoint.path())
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|record| record["t"].as_str().map(str::to_owned))
        .collect()
}

fn pack() -> Vec<LaneFile> {
    vec![
        file(
            "assets/test/lang/en_us.json",
            &[
                ("gui.test.door", "Open the heavy door"),
                ("gui.test.window", "Close the small window"),
                ("gui.test.roof", "Fix the leaking roof"),
            ],
        ),
        file(
            "assets/other/lang/en_us.json",
            &[
                ("gui.other.lamp", "Light the old lamp"),
                ("gui.other.bell", "Ring the brass bell"),
                ("gui.other.gate", "Lock the iron gate"),
            ],
        ),
    ]
}

#[tokio::test]
async fn a_wave_goes_out_as_one_batch_and_lands_like_streamed_answers() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(|messages: &Messages| echo(messages).costing(1000, 50, 0.002));
    let model = BatchModel::new(&remote);
    let control = JobControl::new();
    let shown: Mutex<Vec<(usize, bool)>> = Mutex::default();
    let events = |event: &LaneEvent| {
        if let LaneEvent::RemoteBatches { batches, since_ms } = event {
            shown.lock().unwrap().push((*batches, since_ms.is_some()));
        }
    };
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &control, &events).await;

    assert_eq!(outcome.stop, Stop::Completed);
    // Two files of three lines, two lines a request: four batches, one round.
    let rounds = remote.rounds();
    assert_eq!(rounds.len(), 1);
    assert_eq!(rounds[0].len(), 4);
    assert!(model.streaming.requests().is_empty());

    // The same rows a streaming run settles.
    let streamed = ScriptedModel::new(MODEL, echo);
    let streaming_dir = tempfile::tempdir().unwrap();
    let mut streaming_job = new_job(
        streaming_dir.path(),
        JobOptions {
            slow: false,
            ..options()
        },
    );
    let terms = StaticTerms::default();
    let expected = run_job(
        &mut streaming_job,
        JobRun {
            files: &files,
            model: &streamed,
            terms: &terms,
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: transport(),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.entries, expected.entries);
    assert!(
        outcome
            .entries
            .iter()
            .all(|entry| entry.status == EntryStatus::Passed)
    );

    // Journaled as it went out and as it came back; every answer counted once.
    let kinds = journal_kinds(&job);
    let sent = kinds.iter().position(|kind| kind == "remote").unwrap();
    let back = kinds.iter().position(|kind| kind == "remote_end").unwrap();
    assert!(sent < back);
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(job.record.usage.calls, 4);
    assert!((job.record.usage.cost - 0.008).abs() < 1e-9);
    assert_eq!(
        shown.into_inner().unwrap(),
        [(0, false), (1, true), (0, false)]
    );
}

#[tokio::test]
async fn what_fails_goes_out_in_the_next_round_until_the_lane_gives_up() {
    let dir = tempfile::tempdir().unwrap();
    let files = vec![file(
        "assets/test/lang/en_us.json",
        &[
            ("gui.test.missing", "Open the heavy door"),
            ("gui.test.window", "Close the small window"),
            ("tooltip.test.damage", "Deals %s damage"),
            ("tooltip.test.stubborn", "Heals %s hearts"),
            ("gui.test.busy", "Fix the leaking roof"),
            ("gui.test.lamp", "Light the old lamp"),
        ],
    )];
    let token = regex::Regex::new(r"\{\{[A-Z]+\d*\}\}").unwrap();
    let overloaded: Mutex<HashSet<String>> = Mutex::default();
    let remote = FakeRemote::new(move |messages: &Messages| {
        let fields = user_fields(&messages.user);
        if let Some(entries) = fields.get("entries") {
            let mut entries: IndexMap<String, String> = serde_json::from_str(entries).unwrap();
            // The provider was overloaded the first time it saw this batch.
            if entries.contains_key("gui.test.busy")
                && overloaded.lock().unwrap().insert(messages.user.clone())
            {
                return Reply::error(Some(529), "529 overloaded_error: Overloaded");
            }
            // The first answer leaves a line out.
            if entries.len() > 1 {
                entries.shift_remove("gui.test.missing");
            }
            let answers: IndexMap<String, String> = entries
                .into_iter()
                .map(|(key, text)| {
                    let text = if key.starts_with("tooltip.") {
                        token.replace(&text, "").into_owned()
                    } else {
                        text
                    };
                    (key, format!("ko_kr: {text}"))
                })
                .collect();
            return Reply::text(moru_translate::prompt::translations_answer(&answers));
        }
        // A refine call: `Deals` is fixed, `Heals` never is.
        let source = fields.get("source").cloned().unwrap_or_default();
        let fixed = if source.starts_with("Heals") {
            token.replace(&source, "").into_owned()
        } else {
            source
        };
        Reply::text(
            serde_json::json!({ "fixed_translation": format!("ko_kr: {fixed}") }).to_string(),
        )
    });
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);

    let rounds = remote.rounds();
    // Three batches; then the missing line, both refines and the overloaded
    // batch again; then the stubborn line's last refine.
    assert_eq!(
        rounds.len(),
        3,
        "{:?}",
        rounds.iter().map(Vec::len).collect::<Vec<_>>()
    );
    assert_eq!(rounds[0].len(), 3);
    assert!(rounds[0].iter().all(|request| !is_refine(request)));
    let second: Vec<Vec<String>> = rounds[1].iter().map(keys_of).collect();
    assert_eq!(
        rounds[1]
            .iter()
            .filter(|request| is_refine(request))
            .count(),
        2
    );
    assert!(second.contains(&vec!["gui.test.missing".to_owned()]));
    assert!(second.contains(&vec![
        "gui.test.busy".to_owned(),
        "gui.test.lamp".to_owned()
    ]));
    assert_eq!(rounds[2].len(), 1);
    assert!(is_refine(&rounds[2][0]));

    for key in [
        "gui.test.missing",
        "tooltip.test.damage",
        "gui.test.busy",
        "gui.test.lamp",
    ] {
        assert_eq!(
            status_of(&outcome, key).status,
            EntryStatus::Passed,
            "{key}"
        );
    }
    assert_eq!(
        status_of(&outcome, "tooltip.test.damage")
            .translated_text
            .as_deref(),
        Some("ko_kr: Deals %s damage")
    );
    // Within the lane's limits, then failed: the game keeps its source text.
    let stubborn = status_of(&outcome, "tooltip.test.stubborn");
    assert_eq!(stubborn.status, EntryStatus::Failed);
    assert!(!stubborn.errors.is_empty());
}

#[tokio::test]
async fn a_restarted_job_collects_what_it_sent_instead_of_sending_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(|messages: &Messages| echo(messages).costing(1000, 50, 0.002));
    remote.hold(true);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());

    // The app quits while the batch is out.
    let out = Notify::new();
    let events = |event: &LaneEvent| {
        if matches!(event, LaneEvent::RemoteBatches { batches: 1.., .. }) {
            out.notify_one();
        }
    };
    let control = JobControl::new();
    tokio::select! {
        _ = run(&mut job, &files, &model, &control, &events) => panic!("the batch is held"),
        () = out.notified() => {}
    }
    let open = job.checkpoint.open_remote().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].custom_ids.len(), 4);
    assert_eq!(open[0].model, MODEL);
    assert_eq!(job.checkpoint.load().unwrap().remote, open);

    // It ended while the app was closed; the resumed job asks about it.
    remote.hold(false);
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(remote.rounds().len(), 1, "nothing is sent twice");
    assert!(
        outcome
            .entries
            .iter()
            .all(|entry| entry.status == EntryStatus::Passed)
    );
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(job.record.usage.calls, 4);
}

#[tokio::test]
async fn pause_stops_new_rounds_but_collects_what_is_out() {
    let dir = tempfile::tempdir().unwrap();
    let files = vec![file(
        "assets/test/lang/en_us.json",
        &[
            ("gui.test.door", "Open the heavy door"),
            ("tooltip.test.damage", "Deals %s damage"),
            ("gui.test.roof", "Fix the leaking roof"),
            ("gui.test.lamp", "Light the old lamp"),
        ],
    )];
    let token = regex::Regex::new(r"\{\{[A-Z]+\d*\}\}").unwrap();
    let remote = FakeRemote::new(move |messages: &Messages| {
        let reply = echo(messages);
        let moru_translate::model::Outcome::Text(text) = &reply.outcome else {
            return reply;
        };
        // The damage line loses its placeholder until it is refined.
        if user_fields(&messages.user).contains_key("entries") && text.contains("Deals") {
            let broken = text.replacen(token.find(text).map_or("", |found| found.as_str()), "", 1);
            return Reply::text(broken);
        }
        reply
    });
    remote.hold(true);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let control = JobControl::new();
    let paused = std::sync::atomic::AtomicBool::new(false);
    let events = |event: &LaneEvent| {
        if matches!(event, LaneEvent::RemoteBatches { batches: 1.., .. })
            && !paused.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            // Paused while the first round is out; it then ends.
            control.pause();
            remote.hold(false);
        }
    };
    let outcome = run(&mut job, &files, &model, &control, &events).await;

    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::User);
    // The round that was out was collected; its repair never went out.
    assert_eq!(remote.rounds().len(), 1);
    for key in ["gui.test.door", "gui.test.roof", "gui.test.lamp"] {
        assert_eq!(
            status_of(&outcome, key).status,
            EntryStatus::Passed,
            "{key}"
        );
    }
    assert_eq!(
        status_of(&outcome, "tooltip.test.damage").status,
        EntryStatus::Pending
    );
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(job.record.usage.calls, 2);

    // Resumed, only the pending line goes out: its batch, then its refine.
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let rounds = remote.rounds();
    assert_eq!(rounds.len(), 3);
    assert_eq!(keys_of(&rounds[1][0]), ["tooltip.test.damage"]);
    assert!(is_refine(&rounds[2][0]));
    assert_eq!(
        status_of(&outcome, "tooltip.test.damage").status,
        EntryStatus::Passed
    );
}

#[tokio::test]
async fn a_round_the_budget_cannot_hold_is_never_sent() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    remote.lock().ceiling = 0.5;
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let control = JobControl::new();
    control.set_budget(Budget::new(Some(1.0), 0.0));
    let outcome = run(&mut job, &files, &model, &control, &|_| {}).await;

    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::Budget);
    assert!(remote.rounds().is_empty());
    assert!(model.streaming.requests().is_empty());
}

#[tokio::test]
async fn cancel_cancels_what_is_out() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    remote.hold(true);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let control = JobControl::new();
    let events = |event: &LaneEvent| {
        if matches!(event, LaneEvent::RemoteBatches { batches: 1.., .. }) {
            control.cancel();
        }
    };
    let outcome = run(&mut job, &files, &model, &control, &events).await;

    assert_eq!(outcome.stop, Stop::Cancelled);
    assert_eq!(remote.lock().cancelled, ["msgbatch_1"]);
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert!(
        std::fs::read_to_string(job.checkpoint.path())
            .unwrap()
            .contains(r#""end":"cancelled""#)
    );
}

#[tokio::test]
async fn names_go_out_before_the_lines_that_use_them() {
    let dir = tempfile::tempdir().unwrap();
    let files = vec![file(
        "assets/test/lang/en_us.json",
        &[
            ("item.test.ruby", "Ruby Gem"),
            ("block.test.lamp", "Glow Lamp"),
            (
                "item.test.ruby.tooltip",
                "A shiny red gem found deep in caves",
            ),
            (
                "gui.test.lamp",
                "Place the lamp near a wall to light the room",
            ),
        ],
    )];
    let remote = FakeRemote::new(echo);
    let model = BatchModel::new(&remote);
    let mut job = new_job(
        dir.path(),
        JobOptions {
            use_graph: true,
            ..options()
        },
    );
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let rounds: Vec<Vec<String>> = remote
        .rounds()
        .iter()
        .map(|round| round.iter().flat_map(keys_of).collect())
        .collect();
    assert_eq!(rounds.len(), 2, "{rounds:?}");
    assert_eq!(rounds[0], ["item.test.ruby", "block.test.lamp"]);
    assert!(rounds[1].contains(&"gui.test.lamp".to_owned()));
}
