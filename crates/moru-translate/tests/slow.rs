//! Slow mode over a fake batch endpoint: a wave's batches go out as one
//! remote batch, answers land like streamed ones, what failed goes out in the
//! next round, a restarted job collects what it already sent, and a
//! submission goes out at most once — a lost answer or a crash before the
//! batch id was kept is looked up, never sent again, and a batch adopted by
//! mistake is given back — while pause returns at once, stop cancels, a
//! refusal pauses resumably (as quota when it says so), throttling waits
//! and then pauses, a batch the provider will not report on is given up once
//! it has surely ended, and rounds are cut to the provider's limits and the
//! budget's room.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use moru_llm::batch::{
    BatchError, BatchLimits, BatchResult, BatchState, BatchStatus, DIGEST_CHARS, Lookup, Newest,
};
use moru_llm::retry::{self, Flag};
use moru_llm::{AssistantMessage, Block, Message, Protocol, Request, StopReason, UserContent};
use moru_translate::job::{JobDir, JobRecord, JobState, PauseReason, now_ms};
use moru_translate::model::{BoxFuture, echo, messages_of, user_fields};
use moru_translate::prompt::Messages;
use moru_translate::{
    Budget, EntryStatus, Item, JobControl, JobOptions, JobRun, LaneEvent, LaneFile, LaneOutcome,
    RemoteBatches, Reply, ScriptedModel, StaticTerms, Stop, TranslationModel, TransportPolicy,
    run_job,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

const MODEL: &str = "anthropic/claude-haiku-5-5";

/// What the fake does with the next submissions, in order.
enum Plan {
    /// Make the batch, then lose the answer on the way back.
    LoseAnswer,
    /// Someone else on the key makes a batch of as many requests first;
    /// then the batch is made and the answer lost.
    LoseAnswerAfterDecoy,
    /// Lose the request on the way there: no batch, and no answer.
    LoseRequest,
    /// Make the batch and never answer: the app dies first.
    Hang,
    /// Refuse it outright: no batch.
    Refuse(BatchError),
}

/// A provider's batch endpoint in memory: a batch ends once the test lets
/// it, and `answers` answers each of its requests.
struct FakeRemote {
    answers: ScriptedModel,
    state: Mutex<Fake>,
    /// A submission reached the provider.
    submitted: Notify,
}

struct Made {
    tag: String,
    requests: Vec<Request>,
    cancelled: bool,
    /// Batches that had ended when this one was made.
    ended_before: usize,
}

struct Fake {
    next: u64,
    /// Every batch the provider made, in order.
    batches: IndexMap<String, Made>,
    /// Batches stay running while held.
    held: bool,
    /// Ids of the batches that ended, in order.
    ended: Vec<String>,
    cancelled: Vec<String>,
    /// The most one request may cost.
    ceiling: f64,
    limits: BatchLimits,
    plans: VecDeque<Plan>,
    /// Status calls never answer.
    hang_status: bool,
    /// Batches the provider will not report on.
    unreported: HashSet<String>,
    /// Cancel calls fail.
    cancel_fails: bool,
    /// Lookups tell a batch by its request count, as on Anthropic, rather
    /// than by its tag.
    by_count: bool,
    /// Batches the job's lookups adopted, in order.
    found: Vec<String>,
}

impl Default for Fake {
    fn default() -> Self {
        Fake {
            next: 0,
            batches: IndexMap::new(),
            held: false,
            ended: Vec::new(),
            cancelled: Vec::new(),
            ceiling: 0.0,
            limits: BatchLimits {
                requests: 10_000,
                bytes: 32 << 20,
                input_tokens: None,
            },
            plans: VecDeque::new(),
            hang_status: false,
            unreported: HashSet::new(),
            cancel_fails: false,
            by_count: false,
            found: Vec::new(),
        }
    }
}

impl FakeRemote {
    fn new(respond: impl Fn(&Messages) -> Reply + Send + Sync + 'static) -> Arc<FakeRemote> {
        Arc::new(FakeRemote {
            answers: ScriptedModel::new(MODEL, respond),
            state: Mutex::default(),
            submitted: Notify::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Fake> {
        self.state.lock().unwrap()
    }

    fn hold(&self, held: bool) {
        self.lock().held = held;
    }

    /// The requests of each batch the provider made, in order.
    fn rounds(&self) -> Vec<Vec<Request>> {
        self.lock()
            .batches
            .values()
            .map(|made| made.requests.clone())
            .collect()
    }

    fn make(&self, requests: &[Request], tag: &str) -> String {
        let mut fake = self.lock();
        fake.next += 1;
        let id = format!("msgbatch_{}", fake.next);
        let ended_before = fake.ended.len();
        fake.batches.insert(
            id.clone(),
            Made {
                tag: tag.to_owned(),
                requests: requests.to_vec(),
                cancelled: false,
                ended_before,
            },
        );
        id
    }

    fn state_of(&self, id: &str) -> BatchState {
        let fake = self.lock();
        let cancelled = fake.batches.get(id).is_some_and(|made| made.cancelled);
        if cancelled || !fake.held {
            BatchState::Ended
        } else {
            BatchState::Running
        }
    }
}

/// A request's replay digest, as long as the batch client's.
fn digest(request: &Request) -> String {
    let messages = messages_of(request);
    let mut hex: String =
        Sha256::digest(format!("{}\u{1f}{}", messages.system, messages.user).as_bytes())
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect();
    hex.truncate(DIGEST_CHARS);
    hex
}

/// A result line as the fake provider keeps it.
fn line(custom_id: &str, turn: &AssistantMessage) -> String {
    json!({
        "custom_id": custom_id,
        "text": turn.text(),
        "usage": turn.usage,
        "stop": turn.stop_reason,
        "error": turn.error_message,
        "status": turn.error_status,
        "error_id": turn.error_id,
    })
    .to_string()
}

fn turn_of(line: &Value) -> AssistantMessage {
    let (provider, model) = MODEL.split_once('/').unwrap();
    let mut turn = AssistantMessage::new(Protocol::Other("fake-batch".into()), provider, model);
    let text = line["text"].as_str().unwrap_or_default();
    if !text.is_empty() {
        turn.content.push(Block::Text {
            text: text.to_owned(),
            signature: None,
        });
    }
    turn.usage = serde_json::from_value(line["usage"].clone()).unwrap_or_default();
    turn.stop_reason = serde_json::from_value(line["stop"].clone()).unwrap_or(StopReason::Stop);
    turn.error_message = line["error"].as_str().map(str::to_owned);
    turn.error_status = line["status"].as_u64().map(|status| status as u16);
    turn.error_id = line["error_id"].as_u64().map(|id| id as u32);
    turn
}

/// A request that never ran: cancelled before its turn.
fn unrun() -> AssistantMessage {
    let (provider, model) = MODEL.split_once('/').unwrap();
    let mut turn = AssistantMessage::new(Protocol::Other("fake-batch".into()), provider, model);
    turn.stop_reason = StopReason::Error;
    turn.error_message = Some("The batch was cancelled before this request ran.".into());
    turn.error_id = Some(retry::create(Flag::TRANSIENT));
    turn
}

impl RemoteBatches for FakeRemote {
    fn model(&self) -> String {
        MODEL.to_owned()
    }

    fn ceiling_usd(&self, _request: &Request) -> f64 {
        self.lock().ceiling
    }

    fn item(&self, request: &Request) -> Result<Item, Box<AssistantMessage>> {
        let messages = messages_of(request);
        let bytes = messages.system.len() + messages.user.len();
        Ok(Item {
            custom_id: digest(request),
            bytes,
            input_tokens: bytes.div_ceil(2) as u64,
        })
    }

    fn limits(&self) -> BatchLimits {
        self.lock().limits
    }

    fn submit<'a>(
        &'a self,
        requests: &'a [Request],
        tag: &'a str,
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            let plan = self.lock().plans.pop_front();
            match plan {
                Some(Plan::Refuse(error)) => return Err(error),
                Some(Plan::LoseRequest) => {
                    return Err(lost("The connection dropped while uploading."));
                }
                Some(Plan::LoseAnswerAfterDecoy) => {
                    let theirs: Vec<Request> = (0..requests.len())
                        .map(|index| Request {
                            system: vec!["Someone else's prompt.".into()],
                            messages: vec![Message::User(UserContent::Text(format!(
                                "their request {index}"
                            )))],
                            ..Request::default()
                        })
                        .collect();
                    self.make(&theirs, "someone-else");
                }
                _ => {}
            }
            let id = self.make(requests, tag);
            self.submitted.notify_one();
            match plan {
                Some(Plan::LoseAnswer | Plan::LoseAnswerAfterDecoy) => {
                    Err(lost("The connection dropped before the answer."))
                }
                Some(Plan::Hang) => std::future::pending().await,
                _ => Ok(BatchStatus::new(id, BatchState::Running)),
            }
        })
    }

    fn newest(&self) -> BoxFuture<'_, Result<Newest, BatchError>> {
        Box::pin(async move {
            Ok(Newest {
                id: self.lock().batches.keys().last().cloned(),
                at_ms: Some(now_ms()),
            })
        })
    }

    /// Lists newest first down to the batch newest before the submission:
    /// on Anthropic the oldest of those as large, else the one tagged so.
    fn find<'a>(
        &'a self,
        lookup: &'a Lookup<'a>,
    ) -> BoxFuture<'a, Result<Option<BatchStatus>, BatchError>> {
        Box::pin(async move {
            let found = {
                let mut fake = self.lock();
                let mut found = None;
                for (id, made) in fake.batches.iter().rev() {
                    if lookup.after == Some(id.as_str()) {
                        break;
                    }
                    if lookup.known.contains(id) {
                        continue;
                    }
                    if fake.by_count {
                        if made.requests.len() as u64 == lookup.requests {
                            found = Some(id.clone());
                        }
                    } else if made.tag == lookup.tag {
                        found = Some(id.clone());
                        break;
                    }
                }
                fake.found.extend(found.clone());
                found
            };
            Ok(found.map(|id| {
                let state = self.state_of(&id);
                BatchStatus::new(id, state)
            }))
        })
    }

    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            if self.lock().hang_status {
                std::future::pending::<()>().await;
            }
            if self.lock().unreported.contains(id) {
                return Err(BatchError {
                    message: "404 not_found_error: No such batch".into(),
                    status: Some(404),
                    transient: false,
                    retry_after_ms: None,
                    uncertain: false,
                });
            }
            Ok(BatchStatus::new(id, self.state_of(id)))
        })
    }

    fn results<'a>(&'a self, status: &'a BatchStatus) -> BoxFuture<'a, Result<String, BatchError>> {
        Box::pin(async move {
            let (requests, cancelled, tag) = {
                let mut fake = self.lock();
                if !fake.ended.contains(&status.id) {
                    fake.ended.push(status.id.clone());
                }
                fake.batches
                    .get(&status.id)
                    .map(|made| (made.requests.clone(), made.cancelled, made.tag.clone()))
                    .unwrap_or_default()
            };
            let mut raw = String::new();
            // Batch results come back in any order, under the ids the
            // submission gave them.
            for request in requests.iter().rev() {
                let turn = if cancelled {
                    unrun()
                } else {
                    self.answers.complete(request).await
                };
                raw.push_str(&line(&format!("{tag}-{}", digest(request)), &turn));
                raw.push('\n');
            }
            Ok(raw)
        })
    }

    fn decode(&self, raw: &str) -> Vec<BatchResult> {
        raw.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .map(|line| BatchResult {
                custom_id: line["custom_id"].as_str().unwrap_or_default().to_owned(),
                message: turn_of(&line),
            })
            .collect()
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            let mut fake = self.lock();
            if fake.cancel_fails {
                return Err(BatchError {
                    message: "The provider failed to cancel.".into(),
                    status: Some(500),
                    transient: true,
                    retry_after_ms: None,
                    uncertain: false,
                });
            }
            fake.cancelled.push(id.to_owned());
            if let Some(made) = fake.batches.get_mut(id) {
                made.cancelled = true;
            }
            Ok(BatchStatus::new(id, BatchState::Canceling))
        })
    }
}

/// A call whose answer never came back.
fn lost(message: &str) -> BatchError {
    BatchError {
        message: message.into(),
        status: None,
        transient: true,
        retry_after_ms: None,
        uncertain: true,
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
        slow_cancel_wait: Duration::from_millis(200),
        slow_lookup_window: Duration::from_secs(600),
        ..TransportPolicy::default()
    }
}

async fn run_with(
    job: &mut JobDir,
    files: &[LaneFile],
    model: &BatchModel,
    control: &JobControl,
    events: &(dyn Fn(&LaneEvent) + Send + Sync),
    transport: TransportPolicy,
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
            transport,
        },
    )
    .await
    .unwrap()
}

async fn run(
    job: &mut JobDir,
    files: &[LaneFile],
    model: &BatchModel,
    control: &JobControl,
    events: &(dyn Fn(&LaneEvent) + Send + Sync),
) -> LaneOutcome {
    run_with(job, files, model, control, events, transport()).await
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

/// The records of the job's journal, in order.
fn journal(job: &JobDir) -> Vec<Value> {
    std::fs::read_to_string(job.checkpoint.path())
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

/// The record kinds of the job's journal, in order.
fn journal_kinds(job: &JobDir) -> Vec<String> {
    journal(job)
        .iter()
        .filter_map(|record| record["t"].as_str().map(str::to_owned))
        .collect()
}

/// How the job's submissions ended, in order.
fn remote_ends(job: &JobDir) -> Vec<String> {
    journal(job)
        .iter()
        .filter(|record| record["t"] == "remote_end")
        .filter_map(|record| record["end"].as_str().map(str::to_owned))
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

fn all_passed(outcome: &LaneOutcome) -> bool {
    outcome
        .entries
        .iter()
        .all(|entry| entry.status == EntryStatus::Passed)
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
    assert!(all_passed(&outcome));

    // Journaled before it went out, its id once the provider gave it, and
    // its end with what it cost; every answer counted once.
    let kinds = journal_kinds(&job);
    let intent = kinds.iter().position(|kind| kind == "remote").unwrap();
    let id = kinds.iter().position(|kind| kind == "remote_id").unwrap();
    let back = kinds.iter().position(|kind| kind == "remote_end").unwrap();
    assert!(intent < id && id < back);
    assert_eq!(
        remote.lock().batches[0].tag.len(),
        32,
        "sent under its name"
    );
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(job.record.usage.calls, 4);
    assert!((job.record.usage.cost - 0.008).abs() < 1e-9);
    assert_eq!(job.checkpoint.load().unwrap().usage.calls, 4);
    // A completed job forgets the results it kept.
    assert!(!job.checkpoint.results_dir().exists());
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
    assert_eq!(open[0].id.as_deref(), Some("msgbatch_1"));
    assert_eq!(job.checkpoint.load().unwrap().remote, open);
    assert!(job.checkpoint.load().unwrap().open_hold_usd() >= 0.0);

    // It ended while the app was closed; the resumed job asks about it.
    remote.hold(false);
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(remote.rounds().len(), 1, "nothing is sent twice");
    assert!(all_passed(&outcome));
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(job.record.usage.calls, 4);
}

#[tokio::test]
async fn pause_returns_at_once_and_the_resumed_run_collects_what_is_out() {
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
    let events = |event: &LaneEvent| {
        if matches!(event, LaneEvent::RemoteBatches { batches: 1.., .. }) {
            control.pause();
        }
    };
    // The batch stays out at the provider; the run does not wait for it.
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run(&mut job, &files, &model, &control, &events),
    )
    .await
    .expect("pause returns without waiting for the batch");

    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::User);
    assert_eq!(remote.rounds().len(), 1);
    assert!(
        outcome
            .entries
            .iter()
            .all(|entry| entry.status == EntryStatus::Pending)
    );
    // Still open: the next run collects it.
    assert_eq!(job.checkpoint.open_remote().unwrap().len(), 1);
    assert!(remote_ends(&job).is_empty());

    // Resumed after it ended: the round is collected, not sent again, and
    // only the damage line's refine goes out.
    remote.hold(false);
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let rounds = remote.rounds();
    assert_eq!(rounds.len(), 2);
    assert!(is_refine(&rounds[1][0]));
    assert!(all_passed(&outcome));
    assert_eq!(job.record.usage.calls, 3);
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
    control.set_budget(Budget::new(Some(0.4), 0.0));
    let outcome = run(&mut job, &files, &model, &control, &|_| {}).await;

    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::Budget);
    assert!(remote.rounds().is_empty());
    assert!(model.streaming.requests().is_empty());
}

#[tokio::test]
async fn a_round_goes_out_as_far_as_the_budget_has_room() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(|messages: &Messages| echo(messages).costing(1000, 50, 0.002));
    // Two requests fit the cap at a time; each costs far less than it holds.
    remote.lock().ceiling = 0.4;
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let control = JobControl::new();
    control.set_budget(Budget::new(Some(1.0), 0.0));
    let outcome = run(&mut job, &files, &model, &control, &|_| {}).await;

    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    let rounds: Vec<usize> = remote.rounds().iter().map(Vec::len).collect();
    assert_eq!(rounds, [2, 2]);
    // The second went out once the first had ended and settled.
    assert_eq!(remote.lock().batches[1].ended_before, 1);
    assert!((control.budget().spent_usd() - 0.008).abs() < 1e-9);
}

#[tokio::test]
async fn rounds_are_cut_to_the_providers_limits() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    remote.lock().limits.requests = 3;
    remote.hold(true);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let events = |event: &LaneEvent| {
        if matches!(event, LaneEvent::RemoteBatches { batches: 2.., .. }) {
            remote.hold(false);
        }
    };
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run(&mut job, &files, &model, &JobControl::new(), &events),
    )
    .await
    .expect("the second batch is submitted while the first is still running");
    assert_eq!(outcome.stop, Stop::Completed);
    let rounds: Vec<usize> = remote.rounds().iter().map(Vec::len).collect();
    assert_eq!(rounds, [3, 1]);
    // Without a queue limit, the second went out before the first ended.
    assert_eq!(remote.lock().batches[1].ended_before, 0);

    // By bytes: each request is a batch of its own.
    let dir = tempfile::tempdir().unwrap();
    let remote = FakeRemote::new(echo);
    remote.lock().limits.bytes = 1;
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(
        remote.rounds().iter().map(Vec::len).collect::<Vec<_>>(),
        [1, 1, 1, 1]
    );

    // By the tokens the provider may hold queued: one batch at a time, each
    // as large as the queue allows.
    let dir = tempfile::tempdir().unwrap();
    let remote = FakeRemote::new(echo);
    let request_tokens = {
        let probe = FakeRemote::new(echo);
        let model = BatchModel::new(&probe);
        let probe_dir = tempfile::tempdir().unwrap();
        let mut job = new_job(probe_dir.path(), options());
        run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
        let rounds = probe.rounds();
        rounds[0]
            .iter()
            .map(|request| probe.item(request).unwrap().input_tokens)
            .max()
            .unwrap()
    };
    remote.lock().limits.input_tokens = Some(request_tokens * 2 + 1);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let fake = remote.lock();
    assert!(fake.batches.len() >= 2);
    for (index, made) in fake.batches.values().enumerate() {
        assert!(made.requests.len() <= 2);
        assert_eq!(
            made.ended_before, index,
            "each waits for the queue to clear"
        );
    }
}

#[tokio::test]
async fn stop_cancels_what_is_out_and_counts_what_it_ran() {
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
    // Kept open until the provider said it ended, then collected.
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(remote_ends(&job), ["collected"]);
}

#[tokio::test]
async fn a_cancel_that_fails_leaves_the_batch_open() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    remote.hold(true);
    remote.lock().cancel_fails = true;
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
    // Never journaled as ended: deletion still sees it and cancels it.
    assert_eq!(job.checkpoint.open_remote().unwrap().len(), 1);
    assert!(remote_ends(&job).is_empty());
}

#[tokio::test]
async fn a_hung_status_call_never_holds_up_pause_or_stop() {
    for stop in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let files = pack();
        let remote = FakeRemote::new(echo);
        remote.lock().hang_status = true;
        let model = BatchModel::new(&remote);
        let mut job = new_job(dir.path(), options());
        let control = JobControl::new();
        let events = |event: &LaneEvent| {
            if matches!(event, LaneEvent::RemoteBatches { batches: 1.., .. }) {
                let control = control.clone();
                // Stopped once the first question about the batch hangs.
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    if stop {
                        control.cancel();
                    } else {
                        control.pause();
                    }
                });
            }
        };
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            run(&mut job, &files, &model, &control, &events),
        )
        .await
        .expect("a hung question to the provider holds nothing up");
        if stop {
            assert_eq!(outcome.stop, Stop::Cancelled);
            assert_eq!(remote.lock().cancelled, ["msgbatch_1"]);
        } else {
            assert!(matches!(outcome.stop, Stop::Paused(_)));
        }
        // Its end was never heard: it stays open.
        assert_eq!(job.checkpoint.open_remote().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn a_lost_submit_answer_pauses_and_the_resumed_run_adopts_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(|messages: &Messages| echo(messages).costing(1000, 50, 0.002));
    remote.lock().plans.push_back(Plan::LoseAnswer);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;

    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::BatchUnknown);
    assert!(pause.detail.contains("connection dropped"));
    // Journaled before it went out, still open without a batch id, and held.
    let open = job.checkpoint.open_remote().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id, None);
    assert_eq!(open[0].custom_ids.len(), 4);
    assert_eq!(remote.rounds().len(), 1);

    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    assert_eq!(
        remote.rounds().len(),
        1,
        "the batch it made is adopted, not made again"
    );
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(job.record.usage.calls, 4);
}

#[tokio::test]
async fn a_crash_before_the_batch_id_was_kept_is_adopted_on_resume() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    remote.lock().plans.push_back(Plan::Hang);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    // The provider made the batch; the app dies before it hears the id.
    let control = JobControl::new();
    tokio::select! {
        _ = run(&mut job, &files, &model, &control, &|_| {}) => panic!("the submission hangs"),
        () = remote.submitted.notified() => {}
    }
    let open = job.checkpoint.open_remote().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id, None);

    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    assert_eq!(remote.rounds().len(), 1, "never sent twice");
    let kinds = journal_kinds(&job);
    assert!(kinds.contains(&"remote_id".to_owned()));
    assert_eq!(remote_ends(&job), ["collected"]);
}

#[tokio::test]
async fn a_submission_the_provider_never_got_goes_out_again_after_the_lookup_window() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    remote.lock().plans.push_back(Plan::LoseRequest);
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::BatchUnknown);
    assert!(remote.rounds().is_empty());

    // Within the window the job keeps waiting for the batch to turn up.
    let control = JobControl::new();
    let waited = tokio::time::timeout(
        Duration::from_millis(300),
        run(&mut job, &files, &model, &control, &|_| {}),
    )
    .await;
    assert!(waited.is_err(), "nothing goes out again inside the window");
    assert!(remote.rounds().is_empty());

    // Past it, the submission never went out: it ends unsent and its
    // requests go out once.
    let outcome = run_with(
        &mut job,
        &files,
        &model,
        &JobControl::new(),
        &|_| {},
        TransportPolicy {
            slow_lookup_window: Duration::ZERO,
            ..transport()
        },
    )
    .await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    assert_eq!(remote.rounds().len(), 1);
    assert_eq!(remote_ends(&job), ["unsent", "collected"]);
}

#[tokio::test]
async fn a_batch_refused_as_a_whole_pauses_the_job_resumably() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    remote.lock().plans.push_back(Plan::Refuse(BatchError {
        message: "413 request_too_large: Request exceeds the maximum size".into(),
        status: Some(413),
        transient: false,
        retry_after_ms: None,
        uncertain: false,
    }));
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;

    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::BatchRefused);
    assert!(pause.detail.contains("request_too_large"));
    // Nothing failed and nothing was split: every line waits for the resume.
    assert!(
        outcome
            .entries
            .iter()
            .all(|entry| entry.status == EntryStatus::Pending)
    );
    assert!(remote.rounds().is_empty());
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(remote_ends(&job), ["unsent"]);

    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    let rounds = remote.rounds();
    assert_eq!(rounds.len(), 1);
    assert_eq!(rounds[0].len(), 4, "the same round, not split");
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

/// A submission the provider turned away without making a batch.
fn turned_away(status: Option<u16>, message: &str) -> BatchError {
    BatchError {
        message: message.into(),
        status,
        transient: true,
        retry_after_ms: None,
        uncertain: false,
    }
}

#[tokio::test]
async fn throttled_submissions_wait_then_pause_with_when_to_try_again() {
    for (status, message, reason) in [
        (
            Some(429),
            "429 rate_limit_error: Too many requests",
            PauseReason::RateLimit,
        ),
        (
            None,
            "error sending request: connection refused",
            PauseReason::Unreachable,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let files = pack();
        let remote = FakeRemote::new(echo);
        for _ in 0..1000 {
            let error = turned_away(status, message);
            remote.lock().plans.push_back(Plan::Refuse(error));
        }
        let model = BatchModel::new(&remote);
        let mut job = new_job(dir.path(), options());
        let waits: Mutex<Vec<Option<u64>>> = Mutex::default();
        let events = |event: &LaneEvent| {
            if let LaneEvent::SubmitWait { until_ms } = event {
                waits.lock().unwrap().push(*until_ms);
            }
        };
        let before = now_ms();
        let outcome = run_with(
            &mut job,
            &files,
            &model,
            &JobControl::new(),
            &events,
            TransportPolicy {
                capacity_give_up: Duration::from_millis(60),
                ..transport()
            },
        )
        .await;

        let Stop::Paused(pause) = &outcome.stop else {
            panic!("not paused: {:?}", outcome.stop);
        };
        assert_eq!(pause.reason, reason);
        assert!(pause.detail.contains(message));
        // Throttling says when to try again; a provider out of reach cannot.
        match status {
            Some(_) => assert!(pause.resume_at_ms.is_some_and(|at| at > before)),
            None => assert_eq!(pause.resume_at_ms, None),
        }
        // Each wait was shown, and cleared when the run ended.
        let waits = waits.into_inner().unwrap();
        assert!(waits.len() >= 3, "{waits:?}");
        assert!(waits[..waits.len() - 1].iter().all(Option::is_some));
        assert_eq!(waits.last(), Some(&None));
        // Nothing was made; every line waits for the resume.
        assert!(remote.rounds().is_empty());
        assert!(
            outcome
                .entries
                .iter()
                .all(|entry| entry.status == EntryStatus::Pending)
        );
        assert!(job.checkpoint.open_remote().unwrap().is_empty());
        assert!(remote_ends(&job).iter().all(|end| end == "unsent"));

        // Resumed once it lifts: the round goes out.
        remote.lock().plans.clear();
        let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
        assert_eq!(outcome.stop, Stop::Completed);
        assert_eq!(remote.rounds().len(), 1);
    }
}

#[tokio::test]
async fn a_long_retry_after_pauses_at_the_job_deadline_without_resubmitting() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), options());
    let remote = FakeRemote::new(echo);
    let retry_after_ms = 3_600_000;
    remote.lock().plans.push_back(Plan::Refuse(BatchError {
        retry_after_ms: Some(retry_after_ms),
        ..turned_away(Some(429), "Too many requests")
    }));
    let deadline = Duration::from_millis(30);
    let before = now_ms();
    let started = tokio::time::Instant::now();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_with(
            &mut job,
            &pack(),
            &BatchModel::new(&remote),
            &JobControl::new(),
            &|_| {},
            TransportPolicy {
                capacity_give_up: deadline,
                ..transport()
            },
        ),
    )
    .await
    .expect("the job must not wait an hour to pause");
    let Stop::Paused(pause) = outcome.stop else {
        panic!("expected a rate-limit pause");
    };
    assert_eq!(pause.reason, PauseReason::RateLimit);
    assert!(started.elapsed() >= deadline);
    assert!(
        pause
            .resume_at_ms
            .is_some_and(|at| at >= before + retry_after_ms)
    );
    // A second attempt would have succeeded; it must not bypass Retry-After.
    assert!(remote.rounds().is_empty());
}

#[tokio::test]
async fn a_submission_refused_for_credit_pauses_as_quota() {
    for refusal in [
        // OpenAI says so with a throttling status.
        turned_away(
            Some(429),
            "429 You exceeded your current quota, please check your plan and billing details. \
             type=insufficient_quota code=insufficient_quota",
        ),
        // Anthropic, as a bad request.
        BatchError {
            transient: false,
            ..turned_away(
                Some(400),
                "400 invalid_request_error: Your credit balance is too low to access the \
                 Anthropic API. Please go to Plans & Billing to upgrade or purchase credits.",
            )
        },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let files = pack();
        let remote = FakeRemote::new(echo);
        let message = refusal.message.clone();
        remote.lock().plans.push_back(Plan::Refuse(refusal));
        let model = BatchModel::new(&remote);
        let mut job = new_job(dir.path(), options());
        let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;

        let Stop::Paused(pause) = &outcome.stop else {
            panic!("not paused: {:?}", outcome.stop);
        };
        assert_eq!(pause.reason, PauseReason::Quota, "{message}");
        assert!(pause.resume_at_ms.is_some());
        assert!(remote.rounds().is_empty());
        assert_eq!(remote_ends(&job), ["unsent"]);
    }
}

#[tokio::test]
async fn a_batch_adopted_by_mistake_is_given_back_and_the_lookup_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(|messages: &Messages| echo(messages).costing(1000, 50, 0.002));
    {
        let mut fake = remote.lock();
        fake.by_count = true;
        fake.plans.push_back(Plan::LoseAnswerAfterDecoy);
    }
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::BatchUnknown);
    // Someone else's batch of as many requests, then the job's own.
    let made: Vec<String> = remote.lock().batches.keys().cloned().collect();
    assert_eq!(made, ["msgbatch_1", "msgbatch_2"]);

    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    // The older one was taken first and given back once its results held
    // none of the job's requests; the next lookup passed over it.
    assert_eq!(remote.lock().found, ["msgbatch_1", "msgbatch_2"]);
    assert_eq!(remote.lock().batches.len(), 2, "nothing sent again");
    assert!(remote.lock().cancelled.is_empty());
    let records = journal(&job);
    let rejected: Vec<&str> = records
        .iter()
        .filter_map(|record| record["rejected"].as_str())
        .collect();
    assert_eq!(rejected, ["msgbatch_1"]);
    assert_eq!(remote_ends(&job), ["collected"]);
    // Only the job's own answers were counted.
    assert_eq!(job.record.usage.calls, 4);
    assert!((job.record.usage.cost - 0.008).abs() < 1e-9);
    assert!(job.checkpoint.remote_batch_ids().unwrap() == ["msgbatch_2"]);
}

#[tokio::test]
async fn a_batch_the_provider_will_not_report_on_is_given_up_once_it_has_surely_ended() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(|messages: &Messages| echo(messages).costing(1000, 50, 0.002));
    {
        let mut fake = remote.lock();
        fake.ceiling = 0.25;
        fake.unreported.insert("msgbatch_1".into());
    }
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("not paused: {:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::BatchUnknown);
    assert!(pause.detail.contains("No such batch"));
    // Held, nothing sent again, until it has surely ended.
    let open = job.checkpoint.open_remote().unwrap();
    assert_eq!(open.len(), 1);
    let day = TransportPolicy::default().slow_surely_ended;
    assert_eq!(
        pause.resume_at_ms,
        Some(open[0].submitted_ms + day.as_millis() as u64)
    );
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert!(
        matches!(&outcome.stop, Stop::Paused(pause) if pause.reason == PauseReason::BatchUnknown)
    );
    assert_eq!(remote.rounds().len(), 1);

    // Once it has: its whole hold counts as spent, and its requests go out
    // again.
    let outcome = run_with(
        &mut job,
        &files,
        &model,
        &JobControl::new(),
        &|_| {},
        TransportPolicy {
            slow_surely_ended: Duration::ZERO,
            ..transport()
        },
    )
    .await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    assert_eq!(remote.rounds().len(), 2);
    assert_eq!(remote_ends(&job), ["lost", "collected"]);
    assert!(job.checkpoint.open_remote().unwrap().is_empty());
    assert_eq!(job.record.usage.calls, 4);
    assert!((job.record.usage.cost - (open[0].reserved_usd + 0.008)).abs() < 1e-9);
}

#[tokio::test]
async fn a_job_never_takes_another_jobs_batch_of_the_same_requests() {
    let files = pack();
    let remote = FakeRemote::new(|messages: &Messages| echo(messages).costing(1000, 50, 0.002));
    remote.lock().by_count = true;
    let model = BatchModel::new(&remote);
    // Job A's submission never reached the provider, but its answer is lost.
    let dir_a = tempfile::tempdir().unwrap();
    let mut job_a = new_job(dir_a.path(), options());
    remote.lock().plans.push_back(Plan::LoseRequest);
    let outcome = run(&mut job_a, &files, &model, &JobControl::new(), &|_| {}).await;
    assert!(
        matches!(&outcome.stop, Stop::Paused(pause) if pause.reason == PauseReason::BatchUnknown)
    );
    // Job B sends the very same requests, as many, while A's lookup window
    // is open, and pays for them.
    let dir_b = tempfile::tempdir().unwrap();
    let mut job_b = new_job(dir_b.path(), options());
    let outcome = run(&mut job_b, &files, &model, &JobControl::new(), &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(remote.rounds().len(), 1);
    let theirs = remote.lock().batches.keys().next().cloned().unwrap();
    assert!((job_b.record.usage.cost - 0.008).abs() < 1e-9);

    // A's lookup takes B's batch by its size, but its results name B's
    // submission: A gives it back, finds none of its own, and sends again.
    let outcome = run_with(
        &mut job_a,
        &files,
        &model,
        &JobControl::new(),
        &|_| {},
        TransportPolicy {
            slow_lookup_window: Duration::ZERO,
            ..transport()
        },
    )
    .await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(all_passed(&outcome));
    assert_eq!(remote.lock().found, std::slice::from_ref(&theirs));
    let rejected: Vec<String> = journal(&job_a)
        .iter()
        .filter_map(|record| record["rejected"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(rejected, [theirs]);
    assert_eq!(remote_ends(&job_a), ["unsent", "collected"]);
    // A counts only its own batch, and nobody's batch was cancelled.
    assert_eq!(remote.rounds().len(), 2);
    assert_eq!(job_a.record.usage.calls, 4);
    assert!((job_a.record.usage.cost - 0.008).abs() < 1e-9);
    assert!(remote.lock().cancelled.is_empty());
}

#[tokio::test]
async fn stop_never_cancels_a_batch_it_has_not_verified() {
    let dir = tempfile::tempdir().unwrap();
    let files = pack();
    let remote = FakeRemote::new(echo);
    {
        let mut fake = remote.lock();
        fake.by_count = true;
        fake.plans.push_back(Plan::LoseAnswerAfterDecoy);
    }
    let model = BatchModel::new(&remote);
    let mut job = new_job(dir.path(), options());
    let outcome = run(&mut job, &files, &model, &JobControl::new(), &|_| {}).await;
    assert!(matches!(&outcome.stop, Stop::Paused(_)));

    // Resumed while both batches still run: the lookup adopts the older one
    // of that size, which is someone else's, and the user stops the job.
    remote.hold(true);
    let control = JobControl::new();
    let watcher = {
        let remote = remote.clone();
        let control = control.clone();
        tokio::spawn(async move {
            while remote.lock().found.is_empty() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            control.cancel();
        })
    };
    let unverified: Mutex<Vec<usize>> = Mutex::default();
    let events = |event: &LaneEvent| {
        if let LaneEvent::RemoteUnverified { batches } = event {
            unverified.lock().unwrap().push(*batches);
        }
    };
    let outcome = run(&mut job, &files, &model, &control, &events).await;
    watcher.await.unwrap();
    assert_eq!(outcome.stop, Stop::Cancelled);
    assert_eq!(remote.lock().found, ["msgbatch_1"]);
    assert!(remote.lock().cancelled.is_empty(), "no cancel call");
    assert_eq!(unverified.into_inner().unwrap(), [1]);
    // Still open, still unverified: a later run or deletion sees it.
    let open = job.checkpoint.open_remote().unwrap();
    assert_eq!(open.len(), 1);
    assert!(open[0].found && open[0].namespaced);
}
