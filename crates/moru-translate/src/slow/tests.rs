//! The driver on its own, with no lane asking: collected answers outlive the
//! run that collected them, results kept before a crash could journal them
//! are counted once, waits never spin, kept results that cannot be read
//! pause the job, and a batch the provider will not report on is given up
//! once it has surely ended.

use std::sync::Mutex;

use moru_llm::{Block, Message, UserContent};
use serde_json::{Value, json};

use super::*;
use crate::budget::Budget;

const MODEL: &str = "anthropic/claude-haiku-5-5";

/// A provider whose batches have ended, answering every request with
/// `ko: <its text>` for a cent.
#[derive(Default)]
struct Ended {
    submissions: Mutex<usize>,
    statuses: Mutex<usize>,
}

fn text_of(request: &Request) -> String {
    match request.messages.first() {
        Some(Message::User(UserContent::Text(text))) => text.clone(),
        _ => String::new(),
    }
}

impl RemoteBatches for Ended {
    fn model(&self) -> String {
        MODEL.to_owned()
    }

    fn ceiling_usd(&self, _request: &Request) -> f64 {
        0.5
    }

    fn item(&self, request: &Request) -> Result<Item, Box<AssistantMessage>> {
        let text = text_of(request);
        Ok(Item {
            custom_id: digest_of(&text),
            bytes: text.len(),
            input_tokens: 1,
        })
    }

    fn limits(&self) -> BatchLimits {
        BatchLimits {
            requests: 100,
            bytes: 1 << 20,
            input_tokens: None,
        }
    }

    fn submit<'a>(
        &'a self,
        _requests: &'a [Request],
        _tag: &'a str,
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        *self.submissions.lock().unwrap() += 1;
        Box::pin(async { Ok(BatchStatus::new("b2", BatchState::Running)) })
    }

    fn newest(&self) -> BoxFuture<'_, Result<Newest, BatchError>> {
        Box::pin(async { Ok(Newest::default()) })
    }

    fn find<'a>(
        &'a self,
        _lookup: &'a Lookup<'a>,
    ) -> BoxFuture<'a, Result<Option<BatchStatus>, BatchError>> {
        Box::pin(async { Ok(None) })
    }

    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        *self.statuses.lock().unwrap() += 1;
        Box::pin(async move { Ok(BatchStatus::new(id, BatchState::Ended)) })
    }

    fn results<'a>(
        &'a self,
        _status: &'a BatchStatus,
    ) -> BoxFuture<'a, Result<String, BatchError>> {
        Box::pin(async { Ok(raw(&["hello"])) })
    }

    fn decode(&self, raw: &str) -> Vec<BatchResult> {
        raw.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .map(|line| {
                let mut message =
                    AssistantMessage::new(Protocol::Other("fake".into()), "anthropic", "haiku");
                message.content.push(Block::Text {
                    text: line["text"].as_str().unwrap_or_default().to_owned(),
                    signature: None,
                });
                message.usage.input = 100;
                message.usage.output = 10;
                message.usage.cost.total = 0.01;
                BatchResult {
                    custom_id: line["custom_id"].as_str().unwrap_or_default().to_owned(),
                    message,
                }
            })
            .collect()
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move { Ok(BatchStatus::new(id, BatchState::Canceling)) })
    }
}

/// The provider's results for requests saying `texts`.
fn raw(texts: &[&str]) -> String {
    texts
        .iter()
        .map(|text| {
            format!(
                "{}\n",
                json!({"custom_id": old_id(text), "text": format!("ko: {text}")})
            )
        })
        .collect()
}

fn request(text: &str) -> Request {
    Request {
        system: vec!["You translate.".into()],
        messages: vec![Message::User(UserContent::Text(text.into()))],
        ..Request::default()
    }
}

fn record(intent: &str, id: &str, texts: &[&str]) -> RemoteRecord {
    RemoteRecord {
        intent: intent.into(),
        id: Some(id.into()),
        found: false,
        rejected: Vec::new(),
        provider: "anthropic".into(),
        model: MODEL.into(),
        custom_ids: texts.iter().map(|text| old_id(text)).collect(),
        reserved_usd: 0.5,
        input_tokens: 1,
        submitted_ms: now_ms(),
        after: None,
        listed_ms: None,
        // Journaled by a build before ids named their submission: read by
        // digest.
        namespaced: false,
    }
}

fn journal(dir: &std::path::Path) -> Checkpoint {
    let journal = Checkpoint::new(dir.join("checkpoint.jsonl"));
    journal.start(json!({"identity": "x"})).unwrap();
    journal
}

/// Ask the provider about everything due, once.
async fn ask_due(slow: &Slow, drive: &Drive<'_>) {
    for (key, ask) in slow.due() {
        let asked = slow.ask(key, ask).await;
        slow.answered(asked, drive);
    }
}

#[tokio::test]
async fn collected_answers_outlive_a_run_that_stops_before_using_them() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(dir.path());
    let remote = Arc::new(Ended::default());
    let out = record("a1", "b1", &["hello"]);
    journal.record_remote(&out).unwrap();

    // A resumed run collects the batch before its lane asks, then quits.
    let control = JobControl::new();
    let slow = Slow::new(remote.clone(), &TransportPolicy::default());
    let resumed = [out];
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &|_| {},
        resumed: &resumed,
    };
    slow.restore(&drive);
    ask_due(&slow, &drive).await;
    // Kept on disk before it was journaled collected, and counted once.
    assert_eq!(journal.kept_results().unwrap().len(), 1);
    let state = journal.load().unwrap();
    assert!(state.remote.is_empty());
    assert_eq!(state.usage.calls, 1);
    assert!((state.usage.cost - 0.01).abs() < 1e-12);
    assert_eq!(control.meter().totals().calls, 1);
    drop(slow);

    // The next run has nothing open; the kept answer answers the request,
    // and nothing is bought again.
    let state = journal.load().unwrap();
    let control = JobControl::new();
    let slow = Slow::new(remote.clone(), &TransportPolicy::default());
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &|_| {},
        resumed: &state.remote,
    };
    slow.restore(&drive);
    let task = slow.task();
    let answer = task.complete(&request("hello")).await;
    assert_eq!(answer.text(), "ko: hello");
    assert_eq!(*remote.submissions.lock().unwrap(), 0);
    assert_eq!(control.meter().totals().calls, 0, "counted when collected");
    // Used: forgotten once the lane is done with it.
    drop(task);
    slow.finish();
    slow.wind_down(&drive).await;
    assert!(journal.kept_results().unwrap().is_empty());
    assert_eq!(journal.load().unwrap().usage.calls, 1);
}

#[tokio::test]
async fn results_kept_before_a_crash_could_journal_them_are_counted_once() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(dir.path());
    let remote = Arc::new(Ended::default());
    let out = record("a1", "b1", &["hello", "world"]);
    journal.record_remote(&out).unwrap();
    // The app died between keeping the results and journaling the end.
    journal
        .keep_results("a1", &raw(&["hello", "world"]))
        .unwrap();

    let control = JobControl::new();
    control.set_budget(Budget::new(Some(5.0), 0.0));
    let slow = Slow::new(remote.clone(), &TransportPolicy::default());
    let resumed = [out];
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &|_| {},
        resumed: &resumed,
    };
    slow.restore(&drive);
    // Collected from what was kept, without asking the provider again.
    assert_eq!(*remote.statuses.lock().unwrap(), 0);
    let state = journal.load().unwrap();
    assert!(state.remote.is_empty());
    assert_eq!(state.usage.calls, 2);
    // Its hold settled at what it cost.
    assert!((control.budget().spent_usd() - 0.02).abs() < 1e-12);
    assert_eq!(control.budget().reserved_usd(), 0.0);
    let task = slow.task();
    assert_eq!(task.complete(&request("world")).await.text(), "ko: world");
    drop(task);

    // Another run finds it closed: nothing counted twice.
    let state = journal.load().unwrap();
    let control = JobControl::new();
    let slow = Slow::new(remote, &TransportPolicy::default());
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &|_| {},
        resumed: &state.remote,
    };
    slow.restore(&drive);
    assert_eq!(journal.load().unwrap().usage.calls, 2);
    assert_eq!(control.meter().totals().calls, 0);
}

#[tokio::test]
async fn a_resumed_run_holds_what_its_open_submissions_may_cost() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(dir.path());
    let mut lost = record("a2", "unused", &["lost"]);
    lost.id = None;
    let records = [record("a1", "b1", &["hello"]), lost];
    for out in &records {
        journal.record_remote(out).unwrap();
    }
    journal.record_remote_id("a1", "b1").unwrap();
    let state = journal.load().unwrap();
    assert!((state.open_hold_usd() - 1.0).abs() < 1e-12);

    let control = JobControl::new();
    control.set_budget(Budget::new(Some(1.2), 0.0));
    let slow = Slow::new(Arc::new(Ended::default()), &TransportPolicy::default());
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &|_| {},
        resumed: &state.remote,
    };
    slow.restore(&drive);
    // Held whether or not they fit: 「과금 여부 미상」 until each ends.
    assert!((control.budget().reserved_usd() - 1.0).abs() < 1e-12);
    // The lost submission's request waits for its lookup instead of going
    // out again, and is kept in case it has to.
    let task = slow.task();
    let waited =
        tokio::time::timeout(Duration::from_millis(20), task.complete(&request("lost"))).await;
    assert!(waited.is_err());
    let state = slow.lock();
    assert!(state.queued.is_empty());
    assert!(state.out[&digest_of("lost")].parked.is_some());
    assert!(
        state
            .batches
            .iter()
            .any(|remote| remote.record.key() == "a2" && remote.phase == Phase::Unconfirmed)
    );
}

/// A provider that throttles the first `throttle` submissions and takes
/// forever over the next, never finishes a lookup, and will not report on
/// any batch: what the driver waits on.
#[derive(Default)]
struct Stubborn {
    throttle: usize,
    submissions: Mutex<usize>,
    lookups: Mutex<usize>,
    statuses: Mutex<usize>,
}

impl RemoteBatches for Stubborn {
    fn model(&self) -> String {
        MODEL.to_owned()
    }

    fn ceiling_usd(&self, _request: &Request) -> f64 {
        0.5
    }

    fn item(&self, request: &Request) -> Result<Item, Box<AssistantMessage>> {
        Ended::default().item(request)
    }

    fn limits(&self) -> BatchLimits {
        BatchLimits {
            requests: 1,
            bytes: 1 << 20,
            input_tokens: None,
        }
    }

    fn submit<'a>(
        &'a self,
        _requests: &'a [Request],
        _tag: &'a str,
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        let mut submissions = self.submissions.lock().unwrap();
        *submissions += 1;
        let throttled = *submissions <= self.throttle;
        Box::pin(async move {
            if !throttled {
                std::future::pending::<()>().await;
            }
            Err(BatchError {
                message: "429 rate_limit_error: Too many requests".into(),
                status: Some(429),
                transient: true,
                retry_after_ms: Some(30),
                uncertain: false,
            })
        })
    }

    fn newest(&self) -> BoxFuture<'_, Result<Newest, BatchError>> {
        Box::pin(async { Ok(Newest::default()) })
    }

    fn find<'a>(
        &'a self,
        _lookup: &'a Lookup<'a>,
    ) -> BoxFuture<'a, Result<Option<BatchStatus>, BatchError>> {
        *self.lookups.lock().unwrap() += 1;
        Box::pin(std::future::pending())
    }

    fn status<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        *self.statuses.lock().unwrap() += 1;
        Box::pin(async {
            Err(BatchError {
                message: "404 not_found_error: No such batch".into(),
                status: Some(404),
                transient: false,
                retry_after_ms: None,
                uncertain: false,
            })
        })
    }

    fn results<'a>(
        &'a self,
        _status: &'a BatchStatus,
    ) -> BoxFuture<'a, Result<String, BatchError>> {
        Box::pin(async { Ok(String::new()) })
    }

    fn decode(&self, _raw: &str) -> Vec<BatchResult> {
        Vec::new()
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move { Ok(BatchStatus::new(id, BatchState::Canceling)) })
    }
}

fn turns(slow: &Slow) -> usize {
    slow.turns.load(std::sync::atomic::Ordering::Relaxed)
}

#[tokio::test]
async fn a_throttled_submission_waits_without_spinning() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(dir.path());
    let remote = Arc::new(Stubborn {
        throttle: 1,
        ..Stubborn::default()
    });
    let control = JobControl::new();
    let policy = TransportPolicy {
        slow_poll_first: Duration::from_millis(20),
        slow_poll_max: Duration::from_millis(40),
        ..TransportPolicy::default()
    };
    let slow = Slow::new(remote.clone(), &policy);
    let events = Mutex::new(Vec::new());
    let sink = |event: &LaneEvent| events.lock().unwrap().push(event.clone());
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &sink,
        interrupt: &|_| {},
        resumed: &[],
    };
    let task = slow.task();
    let (one, two) = (request("one"), request("two"));
    let calls = async { tokio::join!(task.complete(&one), task.complete(&two)) };
    // The first submission is throttled. Once its wait is over, the next
    // carries one request and never ends, while the other waits its turn
    // in the queue: nothing for the driver to do meanwhile.
    let idle = async {
        while *remote.submissions.lock().unwrap() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    tokio::select! {
        _ = async { tokio::join!(slow.drive(&drive), calls) } => panic!("a submission ended"),
        done = tokio::time::timeout(Duration::from_secs(30), idle) => done.unwrap(),
    }
    assert_eq!(*remote.submissions.lock().unwrap(), 2);
    assert_eq!(slow.lock().queued.len(), 1);
    assert!(
        turns(&slow) < 50,
        "the driver turned {} times",
        turns(&slow)
    );
    // The run panel heard about the wait.
    let waits: Vec<Option<u64>> = events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            LaneEvent::SubmitWait { until_ms } => Some(*until_ms),
            _ => None,
        })
        .collect();
    assert!(matches!(waits.as_slice(), [Some(_)]), "{waits:?}");
}

#[tokio::test]
async fn a_lookup_waiting_its_turn_wakes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(dir.path());
    let mut first = record("a1", "unused", &["one"]);
    let mut second = record("a2", "unused", &["two"]);
    first.id = None;
    second.id = None;
    let remote = Arc::new(Stubborn::default());
    let control = JobControl::new();
    let slow = Slow::new(remote.clone(), &TransportPolicy::default());
    let resumed = [first, second];
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &|_| {},
        resumed: &resumed,
    };
    // Both are due at once; the second waits until the first lookup, which
    // never ends, is answered.
    let ran = tokio::time::timeout(Duration::from_millis(300), slow.drive(&drive)).await;
    assert!(ran.is_err());
    assert_eq!(*remote.lookups.lock().unwrap(), 1);
    assert!(
        turns(&slow) < 20,
        "the driver turned {} times",
        turns(&slow)
    );
}

#[tokio::test]
async fn kept_results_that_cannot_be_read_pause_the_job_instead_of_buying_again() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(dir.path());
    // Where kept results should be, something that cannot be read as them.
    std::fs::create_dir_all(journal.results_dir().join("a1.jsonl")).unwrap();
    let remote = Arc::new(Ended::default());
    let control = JobControl::new();
    let slow = Slow::new(remote.clone(), &TransportPolicy::default());
    let pauses = Mutex::new(Vec::new());
    let interrupt = |pause: Pause| {
        pauses.lock().unwrap().push(pause);
        control.stop_for_provider();
    };
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &interrupt,
        resumed: &[],
    };
    let task = slow.task();
    let lane = async {
        let answer = task.complete(&request("hello")).await;
        slow.finish();
        answer
    };
    let (answer, ()) = tokio::join!(lane, slow.drive(&drive));
    assert_eq!(answer.stop_reason, StopReason::Aborted, "never sent");
    assert_eq!(*remote.submissions.lock().unwrap(), 0);
    let pauses = pauses.lock().unwrap();
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].reason, PauseReason::Journal);
}

#[tokio::test]
async fn a_batch_that_will_not_report_counts_its_hold_once_it_has_surely_ended() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(dir.path());
    let day = TransportPolicy::default().slow_surely_ended;
    let recent = record("a1", "b1", &["recent"]);
    let mut old = record("a2", "b2", &["old"]);
    old.submitted_ms = now_ms() - millis(day) - 60_000;
    for out in [&recent, &old] {
        journal.record_remote(out).unwrap();
    }
    let state = journal.load().unwrap();
    let remote = Arc::new(Stubborn::default());
    let control = JobControl::new();
    control.set_budget(Budget::new(Some(5.0), 0.0));
    let slow = Slow::new(remote.clone(), &TransportPolicy::default());
    let pauses = Mutex::new(Vec::new());
    let interrupt = |pause: Pause| pauses.lock().unwrap().push(pause);
    let drive = Drive {
        control: &control,
        journal: Some(&journal),
        events: &|_| {},
        interrupt: &interrupt,
        resumed: &state.remote,
    };
    slow.restore(&drive);
    // A call for the old one's request waits on it, its request kept.
    let task = slow.task();
    let call = request("old");
    let waited = tokio::time::timeout(Duration::from_millis(20), task.complete(&call)).await;
    assert!(waited.is_err());
    ask_due(&slow, &drive).await;
    assert_eq!(*remote.statuses.lock().unwrap(), 2);

    // The recent one waits, held, until it has surely ended.
    let pauses = pauses.lock().unwrap();
    let [pause] = pauses.as_slice() else {
        panic!("{pauses:?}");
    };
    assert_eq!(pause.reason, PauseReason::BatchUnknown);
    assert_eq!(pause.resume_at_ms, Some(recent.submitted_ms + millis(day)));
    assert!(pause.detail.contains("No such batch"));
    // The old one counts its whole hold as spent, once, and its request
    // goes out again.
    let state = journal.load().unwrap();
    assert_eq!(state.remote.len(), 1);
    assert_eq!(state.remote[0].key(), "a1");
    assert_eq!(state.usage.calls, 0);
    assert!((state.usage.cost - old.reserved_usd).abs() < 1e-12);
    assert!((control.budget().spent_usd() - old.reserved_usd).abs() < 1e-12);
    assert!((control.budget().reserved_usd() - recent.reserved_usd).abs() < 1e-12);
    assert!((control.meter().totals().cost - old.reserved_usd).abs() < 1e-12);
    let slow_state = slow.lock();
    assert!(slow_state.queued.contains_key(&digest_of("old")));
    assert!(!slow_state.out.contains_key(&digest_of("old")));
}

/// The replay digest of the request saying `text`: as long as a real one.
fn digest_of(text: &str) -> String {
    format!("{:0<width$}", format!("id{text}"), width = DIGEST_CHARS)
}

/// The bare id a build before submissions named them gave that request: a
/// digest a character longer.
fn old_id(text: &str) -> String {
    format!("{}f", digest_of(text))
}
