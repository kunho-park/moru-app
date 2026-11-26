//! Budget accounting per provider attempt, through a fallback chain, and
//! the cache warm-up's ordering.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moru_core::glossary::LangPair;
use moru_llm::{AssistantMessage, Request, StopReason};
use moru_translate::budget::{Budget, Metered, is_refusal};
use moru_translate::job::Checkpoint;
use moru_translate::model::{BoxFuture, echo};
use moru_translate::translator::{CallError, classify};
use moru_translate::{
    JobControl, JobOptions, Lane, LaneConfig, LaneFile, PauseReason, Reply, ScriptedModel,
    StaticTerms, Stop, TranslationModel, TransportPolicy,
};
use serde_json::json;

/// Two models; the second answers when the first fails, never when the
/// budget refused the first.
struct Chain(Vec<Box<dyn TranslationModel>>);

impl TranslationModel for Chain {
    fn id(&self) -> String {
        self.0[0].id()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(async move {
            let mut last = None;
            for member in &self.0 {
                let message = member.complete(request).await;
                if message.stop_reason != StopReason::Error || is_refusal(&message) {
                    return message;
                }
                last = Some(message);
            }
            last.expect("a chain has members")
        })
    }

    fn metered(&self) -> bool {
        true
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    journal: Checkpoint,
    control: JobControl,
    fallback: Arc<ScriptedModel>,
    chain: Chain,
}

/// A primary whose error turn was billed $0.40 and a fallback that may cost
/// $0.50 and answers for $0.05, under `cap`.
fn fixture(cap: f64) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let journal = Checkpoint::new(dir.path().join("checkpoint.jsonl"));
    journal.start(json!({"identity": "x"})).unwrap();
    let control = JobControl::new();
    control.set_budget(Budget::new(Some(cap), 0.0));
    control.meter().attach(&journal);
    let primary = ScriptedModel::new("anthropic/primary", |_| {
        Reply::error(Some(500), "overloaded").costing(1_000, 100, 0.4)
    })
    .with_ceiling(0.4);
    let fallback = Arc::new(
        ScriptedModel::new("deepseek/fallback", |_| {
            Reply::text("ok").costing(1_000, 100, 0.05)
        })
        .with_ceiling(0.5),
    );
    let chain = Chain(vec![
        Box::new(Metered::new(primary, control.budget(), control.meter())),
        Box::new(Metered::new(
            fallback.clone(),
            control.budget(),
            control.meter(),
        )),
    ]);
    Fixture {
        _dir: dir,
        journal,
        control,
        fallback,
        chain,
    }
}

#[tokio::test]
async fn a_billed_failure_falls_back_within_the_cap() {
    let run = fixture(1.0);
    let message = run.chain.complete(&Request::default()).await;
    assert_eq!(message.text(), "ok");
    // Both attempts count: the failed one was billed too.
    assert!((run.control.budget().spent_usd() - 0.45).abs() < 1e-12);
    let journaled = run.journal.load().unwrap().usage;
    assert_eq!(journaled.calls, 2);
    assert!((journaled.cost - 0.45).abs() < 1e-12);
    assert_eq!(run.control.meter().totals(), journaled);
}

#[tokio::test]
async fn a_fallback_that_could_pass_the_cap_pauses_the_job_instead() {
    let run = fixture(0.8);
    let message = run.chain.complete(&Request::default()).await;
    // 0.40 spent + up to 0.50 > 0.80 with nothing else out: refused, unsent.
    assert!(is_refusal(&message));
    assert!(run.fallback.requests().is_empty());
    let CallError::Quota(pause) = classify(&message) else {
        panic!("a refusal pauses the job");
    };
    assert_eq!(pause.reason, PauseReason::Budget);
    assert!(run.control.budget().spent_usd() <= 0.8);
    // The next cap has to cover the refused call.
    assert_eq!(run.control.budget().refused_usd(), Some(0.5));

    // After a restart the failed attempt still counts against the cap.
    let reopened = Checkpoint::new(run.journal.path().to_owned());
    let replayed = reopened.load().unwrap().usage;
    assert_eq!((replayed.calls, replayed.cost), (1, 0.4));
}

#[tokio::test]
async fn the_first_call_warms_the_cache_alone_with_the_smallest_batch() {
    let started: Arc<Mutex<Vec<(Instant, usize)>>> = Arc::default();
    let log = started.clone();
    let model = ScriptedModel::new("anthropic/claude-haiku-5-5", move |messages| {
        let rows = moru_translate::model::user_fields(&messages.user)
            .get("entries")
            .map_or(0, |entries| {
                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(entries)
                    .map_or(0, |map| map.len())
            });
        log.lock().unwrap().push((Instant::now(), rows));
        echo(messages).after(Duration::from_millis(60))
    });
    let mut source = moru_core::parsers::Entries::new();
    for index in 0..9 {
        source.insert(format!("tip.demo.{index}"), format!("Hint number {index}"));
    }
    source.insert("tip.demo.last".into(), "Hint".into());
    let files = vec![LaneFile {
        path: "assets/demo/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "demo".into(),
        source,
        existing: Default::default(),
    }];
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ko_kr"),
        options: JobOptions {
            batch_size: 3,
            max_concurrent: 4,
            use_graph: false,
            ..JobOptions::default()
        },
        transport: TransportPolicy::default(),
        session: "warm".into(),
    };
    let (terms, control) = (StaticTerms::default(), JobControl::new());
    let events = |_: &moru_translate::LaneEvent| {};
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    let outcome = lane.run(&files).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let calls = started.lock().unwrap().clone();
    assert!(calls.len() >= 4, "{calls:?}");
    let (first_at, first_rows) = calls[0];
    // The smallest batch went first, and nothing else left before it answered.
    assert_eq!(
        first_rows,
        calls.iter().map(|(_, rows)| *rows).min().unwrap()
    );
    assert!(
        calls[1..]
            .iter()
            .all(|(at, _)| at.duration_since(first_at) >= Duration::from_millis(60)),
        "{calls:?}"
    );
    // Then the rest fanned out together.
    let (second, third) = (calls[1].0, calls[2].0);
    let spread = if third > second {
        third - second
    } else {
        second - third
    };
    assert!(spread < Duration::from_millis(60), "{calls:?}");
}

#[tokio::test]
async fn calls_waiting_for_budget_room_are_shown_until_they_go_out() {
    // Each call may cost $0.60 and costs $0.10: under a $1 cap the second
    // of two batches waits until the first settles.
    let model = ScriptedModel::new("test/budget", |messages| {
        let entries: serde_json::Map<String, serde_json::Value> =
            moru_translate::model::user_fields(&messages.user)
                .get("entries")
                .and_then(|entries| serde_json::from_str(entries).ok())
                .unwrap_or_default();
        let translations: serde_json::Map<String, serde_json::Value> = entries
            .keys()
            .map(|key| (key.clone(), json!("ヒント")))
            .collect();
        Reply::text(json!({ "translations": translations }).to_string())
            .costing(1_000, 100, 0.1)
            .after(Duration::from_millis(40))
    })
    .with_ceiling(0.6);
    let mut source = moru_core::parsers::Entries::new();
    source.insert("tip.demo.a".into(), "First hint".into());
    source.insert("tip.demo.b".into(), "Second hint".into());
    let files = vec![LaneFile {
        path: "assets/demo/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "demo".into(),
        source,
        existing: Default::default(),
    }];
    let config = LaneConfig {
        pair: LangPair::new("en_us", "ja_jp"),
        options: JobOptions {
            batch_size: 1,
            max_concurrent: 2,
            use_graph: false,
            ..JobOptions::default()
        },
        transport: TransportPolicy::default(),
        session: "wait".into(),
    };
    let control = JobControl::new();
    control.set_budget(Budget::new(Some(1.0), 0.0));
    let shown = Mutex::new(Vec::new());
    let events = |event: &moru_translate::LaneEvent| {
        if let moru_translate::LaneEvent::BudgetWait { waiting } = event {
            shown.lock().unwrap().push(*waiting);
        }
    };
    let terms = StaticTerms::default();
    let lane = Lane::new(&config, &model, &terms, None, &control, &events, None, None);
    let outcome = lane.run(&files).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(model.requests().len(), 2);
    // The second call waited, then went out once the first settled.
    assert_eq!(*shown.lock().unwrap(), [true, false]);
    assert!((control.budget().spent_usd() - 0.2).abs() < 1e-12);
}
