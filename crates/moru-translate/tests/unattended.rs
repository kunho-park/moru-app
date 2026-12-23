//! A paused job's run that goes on by itself: one real batch finds out
//! whether the provider takes calls again, and the job stays paused on disk
//! until it does.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use indexmap::IndexMap;
use moru_translate::job::{JobDir, JobRecord, now_ms};
use moru_translate::model::echo;
use moru_translate::model::probe::Probe;
use moru_translate::prompt::Messages;
use moru_translate::{
    JobControl, JobOptions, JobRun, JobState, LaneEvent, LaneFile, LaneOutcome, Pause, PauseReason,
    Reply, ScriptedModel, StaticTerms, Stop, TransportPolicy, UsageTotals, run_job,
};

const PAUSED_AT: u64 = 1_000;

/// A job of six lines in three batches, paused for a plan's limit.
fn paused_job(root: &Path) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: "waiting".into(),
            modpack: "/packs/fixture".into(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/plan".into(),
            options: JobOptions {
                batch_size: 2,
                max_concurrent: 3,
                use_graph: false,
                term_questions: false,
                ..JobOptions::default()
            },
            state: JobState::Paused,
            pause: Some(Pause {
                reason: PauseReason::Quota,
                resume_at_ms: Some(PAUSED_AT + 1),
                detail: String::new(),
            }),
            usage: UsageTotals::default(),
            created_ms: 1,
            updated_ms: PAUSED_AT,
        },
    )
    .unwrap()
}

fn files() -> Vec<LaneFile> {
    vec![LaneFile {
        path: "kubejs/assets/quests/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "quests".into(),
        source: (0..6)
            .map(|n| (format!("quest.line.{n}"), format!("Bring {n} logs")))
            .collect::<IndexMap<_, _>>(),
        existing: IndexMap::new(),
    }]
}

async fn try_again(
    job: &mut JobDir,
    model: &ScriptedModel,
    events: &(dyn Fn(&LaneEvent) + Send + Sync),
) -> LaneOutcome {
    let control = JobControl::unattended();
    let model = Probe::new(model, control.clone());
    let terms = StaticTerms::default();
    run_job(
        job,
        JobRun {
            files: &files(),
            model: &model,
            terms: &terms,
            memory: None,
            control: &control,
            events,
            transport: TransportPolicy {
                backoff_base: Duration::from_millis(5),
                ..TransportPolicy::default()
            },
        },
    )
    .await
    .unwrap()
}

fn on_disk(root: &Path) -> JobRecord {
    JobDir::open(root, "waiting").unwrap().record
}

#[tokio::test]
async fn refused_again_it_sends_one_batch_and_leaves_the_job_as_it_was() {
    let reset = "You have hit your usage limit. Try again in 3 hours.";
    // The same limit without a time, throttling and a dead connection say
    // nothing new; a new time, or money instead of time, does.
    for (status, refusal, reason, reopens) in [
        (Some(429), "usage limit reached", PauseReason::Quota, None),
        (Some(429), "Too Many Requests", PauseReason::Quota, None),
        (None, "connection refused", PauseReason::Quota, None),
        (Some(429), reset, PauseReason::Quota, Some(3 * 3_600_000)),
        (
            Some(400),
            "Your credit balance is too low to access the Anthropic API.",
            PauseReason::Credit,
            None,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut job = paused_job(root.path());
        let model = ScriptedModel::new("test/plan", move |_: &Messages| {
            Reply::error(status, refusal).after(Duration::from_millis(5))
        });
        let before = now_ms();
        let outcome = try_again(&mut job, &model, &|_| {}).await;
        assert!(matches!(outcome.stop, Stop::Paused(_)), "{refusal}");
        assert_eq!(model.requests().len(), 1, "{refusal}");
        assert_eq!(outcome.stats.failed_entries, 0, "{refusal}");

        let record = on_disk(root.path());
        assert_eq!(record.state, JobState::Paused, "{refusal}");
        assert_eq!(record.updated_ms, PAUSED_AT, "{refusal}");
        let pause = record.pause.unwrap();
        assert_eq!(pause.reason, reason, "{refusal}");
        match reopens {
            Some(wait) => assert!(
                pause
                    .resume_at_ms
                    .is_some_and(|at| (before + wait..=now_ms() + wait).contains(&at)),
                "{pause:?}"
            ),
            None => assert_eq!(pause.resume_at_ms, None, "{refusal}"),
        }
    }
}

#[tokio::test]
async fn a_line_the_provider_declines_does_not_look_like_a_closed_provider() {
    let root = tempfile::tempdir().unwrap();
    let mut job = paused_job(root.path());
    // The declined line is in the batch that goes first, on every try.
    let model = ScriptedModel::new("test/plan", |messages: &Messages| {
        if messages.user.contains("Bring 0 logs") {
            Reply::error(
                Some(400),
                "The request was flagged by our moderation system.",
            )
        } else {
            echo(messages)
        }
    });
    let outcome = try_again(&mut job, &model, &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(outcome.stats.translated_entries, 5);
    assert_eq!(outcome.stats.failed_entries, 1);
    assert_eq!(on_disk(root.path()).state, JobState::Completed);
}

#[tokio::test]
async fn let_through_it_runs_like_any_other_from_the_first_answer() {
    let root = tempfile::tempdir().unwrap();
    let mut job = paused_job(root.path());
    let model = ScriptedModel::new("test/plan", |messages: &Messages| {
        echo(messages).after(Duration::from_millis(5))
    });
    let folder = root.path().to_owned();
    let states = Mutex::new(Vec::new());
    let events = |event: &LaneEvent| {
        if let LaneEvent::Progress { done, .. } = event {
            states.lock().unwrap().push((*done, on_disk(&folder).state));
        }
    };
    let outcome = try_again(&mut job, &model, &events).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(outcome.stats.translated_entries, 6);
    assert_eq!(model.requests().len(), 3);

    // Paused until something got through, and running from there.
    let states = states.into_inner().unwrap();
    assert_eq!(states[0], (0, JobState::Paused));
    assert_eq!(states.last(), Some(&(6, JobState::Running)));
    let record = on_disk(root.path());
    assert_eq!((record.state, record.pause), (JobState::Completed, None));
    assert!(record.updated_ms > PAUSED_AT);
}
