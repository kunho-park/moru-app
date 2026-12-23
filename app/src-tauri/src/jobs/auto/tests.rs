use std::sync::atomic::AtomicUsize;

use moru_translate::JobBudget;

use super::*;
use crate::jobs::fixtures::{Answer, ModelServer, Refusal, open, write_pack};

/// Paid to the app, so a run asks before it sends anything.
const PAID: &str = "custom/fixture";
const HOUR_MS: u64 = 60 * MINUTE_MS;

const THREE_HOURS: Refusal = Refusal {
    status: 429,
    body: r#"{"error":{"message":"You have hit your usage limit. Try again in 180 min.","type":"usage_limit_reached"}}"#,
};
const NO_TIME: Refusal = Refusal {
    status: 429,
    body: r#"{"error":{"message":"The usage limit has been reached","type":"usage_limit_reached"}}"#,
};
const NO_CREDIT: Refusal = Refusal {
    status: 402,
    body: r#"{"error":{"message":"Insufficient Balance"}}"#,
};

/// What the window hears, without the clock that would try jobs on its own.
type Heard = Arc<Mutex<Vec<Value>>>;

fn listen(wb: &Workbench) -> Heard {
    let heard = Heard::default();
    let sink = heard.clone();
    *lock(&wb.0.auto.sink) = Some(Arc::new(move |event: AutoEvent<'_>| {
        lock(&sink).push(serde_json::to_value(event).unwrap());
    }));
    heard
}

fn events(heard: &Heard) -> Vec<String> {
    let mut events: Vec<String> = std::mem::take(&mut *lock(heard))
        .iter()
        .map(|event| event["event"].as_str().unwrap().to_owned())
        .collect();
    events.dedup();
    events
}

struct Paused {
    root: tempfile::TempDir,
    server: ModelServer,
    wb: Workbench,
    id: String,
    /// Questions asked so far.
    asked: Arc<AtomicUsize>,
    at: u64,
}

impl Paused {
    /// A paid job `refusal` paused at its first calls.
    async fn by(refusal: Refusal) -> Self {
        let root = tempfile::tempdir().unwrap();
        write_pack(&root.path().join("pack"));
        let server = ModelServer::start().await;
        server.answers(Answer::Refuse(refusal));
        let asked = Arc::new(AtomicUsize::new(0));
        let questions = asked.clone();
        let wb = open(root.path(), &server, PAID, move || {
            questions.fetch_add(1, Ordering::SeqCst);
            true
        })
        .await;
        let result = wb
            .start_job("en_us".into(), "ko_kr".into(), false, None, None, |_| {})
            .await
            .unwrap();
        assert_eq!(result.job.state, JobState::Paused);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        Self {
            root,
            server,
            id: result.job.id,
            wb,
            asked,
            at: result.job.updated_ms,
        }
    }

    fn job(&self) -> Job {
        self.wb
            .view(&self.wb.open_job(&self.id).unwrap(), true)
            .unwrap()
    }

    fn view(&self) -> AutoView {
        self.job().auto_resume.expect("a limit has it paused")
    }

    /// Whether the job was tried `ms` after it was paused, and the requests
    /// that sent.
    async fn after(&self, ms: u64) -> (bool, usize) {
        let before = self.server.requests();
        let tried = self.wb.resume_due(self.at + ms).await;
        (tried, self.server.requests() - before)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_goes_on_at_the_time_the_provider_named_without_asking_again() {
    let paused = Paused::by(THREE_HOURS).await;
    let heard = listen(&paused.wb);
    let view = paused.view();
    assert!(view.on && !view.probing && !view.needs_approval);
    let at = view.at_ms.unwrap();
    assert!(at.abs_diff(paused.at + 3 * HOUR_MS + SLACK_MS) < 5_000);

    assert_eq!(paused.after(3 * HOUR_MS - MINUTE_MS).await, (false, 0));
    assert!(events(&heard).is_empty());

    // Still closed, and it says until when: one batch asked, and nothing
    // but the time changed.
    let before = paused.job();
    assert_eq!(paused.after(3 * HOUR_MS + 2 * MINUTE_MS).await, (true, 1));
    assert_eq!(events(&heard), ["waiting"]);
    let after = paused.job();
    assert_eq!(after.state, JobState::Paused);
    assert_eq!(after.updated_ms, before.updated_ms);
    assert_eq!(after.pause.unwrap().reason, PauseReason::Quota);
    assert_eq!(paused.after(3 * HOUR_MS + 30 * MINUTE_MS).await, (false, 0));

    paused.server.answers(Answer::Echo);
    let (tried, _) = paused.after(7 * HOUR_MS).await;
    assert!(tried);
    let shown = lock(&heard).clone();
    assert_eq!(shown[0]["message"]["event"], "job");
    assert_eq!(shown[0]["message"]["job"]["state"], "running");
    assert_eq!(shown[0]["id"], paused.id.as_str());
    let done = shown.last().unwrap();
    assert_eq!(done["event"], "done");
    assert_eq!(done["result"]["job"]["state"], "completed");
    assert_eq!(done["result"]["stats"]["failed_entries"], 0);
    assert_eq!(events(&heard), ["run", "done"]);
    // The approval it had was enough, and a finished job is never tried.
    assert_eq!(paused.asked.load(Ordering::SeqCst), 1);
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_time_that_passed_while_the_app_was_off_is_caught_up_on() {
    let paused = Paused::by(THREE_HOURS).await;
    let Paused {
        root, server, id, ..
    } = paused;
    drop(paused.wb);
    // The clock went on without the app.
    let file = root.path().join("data/jobs").join(&id).join("job.json");
    let mut record: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    record["pause"]["resume_at_ms"] = (now_ms() - HOUR_MS).into();
    fs::write(&file, record.to_string()).unwrap();
    server.answers(Answer::Echo);

    let wb = open(root.path(), &server, PAID, || panic!("it was approved")).await;
    let (send, mut done) = tokio::sync::mpsc::unbounded_channel();
    let watch = wb.watch_auto_resume(move |event| {
        if let AutoEvent::Done { id, result } = event {
            send.send((id.to_owned(), result.job.state)).unwrap();
        }
    });
    tokio::select! {
        _ = watch => panic!("nobody took over the watch"),
        done = done.recv() => assert_eq!(done, Some((id, JobState::Completed))),
        () = tokio::time::sleep(Duration::from_secs(10)) => {
            panic!("it goes on as soon as the app is back")
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_known_time_it_asks_at_growing_intervals_out_of_sight() {
    let paused = Paused::by(NO_TIME).await;
    let heard = listen(&paused.wb);
    let before = paused.job();
    assert!(paused.view().probing);
    let mut last = 0;
    for minutes in [15, 30, 60, 60] {
        let wait = minutes * MINUTE_MS;
        assert_eq!(
            paused
                .view()
                .at_ms
                .unwrap()
                .abs_diff(paused.at + last + wait)
                / 1000,
            0
        );
        assert_eq!(paused.after(last + wait - 1000).await, (false, 0));
        last += wait + 1000;
        assert_eq!(paused.after(last).await, (true, 1), "{minutes}");
        assert_eq!(events(&heard), ["waiting"]);
        let now = paused.job();
        assert_eq!(
            (now.state, now.updated_ms, now.usage.cost),
            (before.state, before.updated_ms, before.usage.cost)
        );
    }

    // Once it is through, the next limit starts over.
    paused.server.answers(Answer::Echo);
    assert!(paused.after(last + HOUR_MS).await.0);
    assert_eq!(events(&heard), ["run", "done"]);
    let state = AutoState::load(&paused.wb.open_job(&paused.id).unwrap().dir);
    assert_eq!((state.refused, state.failed), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_switches_decide_the_jobs_own_before_the_settings() {
    let paused = Paused::by(NO_TIME).await;
    let _heard = listen(&paused.wb);
    paused.server.answers(Answer::Echo);
    let mut settings = paused.wb.settings();
    settings.translation.auto_resume = false;
    paused.wb.save_settings(settings).await.unwrap();
    let view = paused.view();
    assert_eq!((view.on, view.at_ms), (false, None));
    assert_eq!(paused.after(HOUR_MS).await, (false, 0));

    // On for this job, off again, then on.
    let id = || paused.id.clone();
    let job = paused.wb.set_auto_resume(id(), Some(true)).await.unwrap();
    assert!(job.auto_resume.unwrap().at_ms.is_some());
    paused.wb.set_auto_resume(id(), Some(false)).await.unwrap();
    assert_eq!(paused.after(HOUR_MS).await, (false, 0));
    paused.wb.set_auto_resume(id(), Some(true)).await.unwrap();
    assert!(paused.after(HOUR_MS).await.0);
    assert_eq!(paused.job().state, JobState::Completed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_the_person_paused_stopped_or_deleted_stays_that_way() {
    for stop in [Workbench::pause_job, Workbench::cancel_job] {
        let paused = Paused::by(NO_TIME).await;
        let _heard = listen(&paused.wb);
        paused.server.answers(Answer::Silence);
        let (wb, id) = (paused.wb.clone(), paused.id.clone());
        let stopped = wb
            .clone()
            .resume_job(id, false, move |event| {
                if let JobEvent::Started { control_id, .. } = event {
                    stop(&wb, control_id).unwrap();
                }
            })
            .await
            .unwrap();
        assert_ne!(stopped.job.state, JobState::Completed);
        assert_eq!(stopped.job.auto_resume, None);
        paused.server.answers(Answer::Echo);
        assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
    }

    let paused = Paused::by(NO_TIME).await;
    let _heard = listen(&paused.wb);
    paused
        .wb
        .delete_jobs(vec![paused.id.clone()])
        .await
        .unwrap();
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn money_and_a_reached_budget_wait_for_the_person() {
    let paused = Paused::by(NO_CREDIT).await;
    let _heard = listen(&paused.wb);
    assert_eq!(paused.job().pause.unwrap().reason, PauseReason::Credit);
    assert_eq!(paused.job().auto_resume, None);
    paused.server.answers(Answer::Echo);
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));

    // Topped up and resumed by hand, then the plan's own limit.
    paused.server.answers(Answer::Refuse(NO_TIME));
    let resumed = paused.wb.resume_job(paused.id.clone(), false, |_| {});
    assert!(resumed.await.unwrap().job.auto_resume.is_some());

    let mut job = paused.wb.open_job(&paused.id).unwrap();
    job.record.pause.as_mut().unwrap().reason = PauseReason::Budget;
    job.save().unwrap();
    assert_eq!(paused.job().auto_resume, None);
}

#[test]
fn a_run_nobody_asked_for_keeps_the_cap_and_never_sends_more() {
    let root = tempfile::tempdir().unwrap();
    let mut job = JobDir::create(
        root.path(),
        JobRecord {
            id: "paid".into(),
            modpack: "/packs/fixture".into(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "anthropic/claude-haiku-5-5".into(),
            options: JobOptions::default(),
            state: JobState::Paused,
            pause: None,
            usage: Default::default(),
            created_ms: 1,
            updated_ms: 1,
        },
    )
    .unwrap();
    let budget = |cap: Option<f64>, lines: usize, unpriced: bool| RunBudget {
        work: ScanWork {
            pending: lines,
            ..ScanWork::default()
        },
        estimate: None,
        spent: 1.5,
        unpriced_model: unpriced.then(|| "custom/fixture".to_owned()),
        cap,
    };
    job.save_budget(Some(&JobBudget {
        cap_usd: 2.0,
        ..JobBudget::default()
    }))
    .unwrap();
    Approved::new(&job, &budget(Some(2.0), 100, false), false, None)
        .save(&job)
        .unwrap();
    let approved = Approved::load(&job).unwrap();

    // What is left is thought to cost more now: the cap stays.
    let held = approved
        .hold(&job, budget(Some(9.0), 100, false), false)
        .unwrap();
    assert_eq!(held.cap, Some(2.0));
    assert_eq!(held.budget().cap_usd(), Some(2.0));
    // More lines, a model without a price, or publishing: not agreed to.
    for (budget, upload) in [
        (budget(Some(2.0), 101, false), false),
        (budget(Some(2.0), 100, true), false),
        (budget(Some(2.0), 100, false), true),
    ] {
        assert_eq!(
            approved.hold(&job, budget, upload).err().as_deref(),
            Some(NEEDS_APPROVAL)
        );
    }
    // Putting back what was left out widens the job past the approval.
    let leaving = |id: &str| {
        Some(Scope {
            mods: BTreeSet::from([id.to_owned()]),
            ..Scope::default()
        })
    };
    job.record.options.scope = leaving("create");
    assert!(approved.covers_scope(&job));
    let narrower = Approved::new(&job, &budget(Some(2.0), 100, false), false, None);
    job.record.options.scope = leaving("jade");
    assert!(!narrower.covers_scope(&job));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_widened_since_its_approval_waits_for_a_new_one() {
    let paused = Paused::by(NO_TIME).await;
    let _heard = listen(&paused.wb);
    paused.server.answers(Answer::Echo);
    // It started without the mod the settings leave out.
    paused
        .wb
        .set_job_scope(paused.id.clone(), Scope::default())
        .await
        .unwrap();
    let view = paused.view();
    assert_eq!((view.needs_approval, view.at_ms), (true, None));
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));

    let done = paused.wb.resume_job(paused.id.clone(), false, |_| {});
    assert_eq!(done.await.unwrap().job.state, JobState::Completed);
    assert_eq!(paused.asked.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_waits_for_other_work_and_gives_way_to_it() {
    let paused = Paused::by(NO_TIME).await;
    let heard = listen(&paused.wb);
    paused.server.answers(Answer::Echo);

    // Another job runs: this one waits its turn.
    let other = paused
        .wb
        .lease("other", Some((Uuid::new_v4(), JobControl::new())))
        .unwrap();
    assert_eq!(paused.after(HOUR_MS).await, (false, 0));
    drop(other);

    // A try under way when the person turns to the job: theirs goes first,
    // and the try never happened.
    paused.server.answers(Answer::Silence);
    let wb = paused.wb.clone();
    let due = paused.at + HOUR_MS;
    let sent = paused.server.requests();
    let trying = tokio::spawn(async move { wb.resume_due(due).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while paused.server.requests() == sent {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the try sends its call");
    let state = AutoState::load(&paused.wb.open_job(&paused.id).unwrap().dir);
    paused.server.answers(Answer::Echo);
    let done = paused.wb.resume_job(paused.id.clone(), false, |_| {}).await;
    assert_eq!(done.unwrap().job.state, JobState::Completed);
    assert!(!trying.await.unwrap());
    assert!(events(&heard).is_empty());
    assert_eq!((state.refused, state.failed), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_try_that_never_reached_the_provider_comes_back_within_minutes() {
    let paused = Paused::by(THREE_HOURS).await;
    let _heard = listen(&paused.wb);
    // Just woken up: the network is not there yet.
    paused.server.answers(Answer::HangUp);
    let mut at = 3 * HOUR_MS + 2 * MINUTE_MS;
    for minutes in [1, 2, 4] {
        assert!(paused.after(at).await.0);
        assert_eq!(
            paused.view().at_ms,
            Some(paused.at + at + minutes * MINUTE_MS)
        );
        at += minutes * MINUTE_MS;
    }
    // Its reason to wait is still the plan's.
    assert_eq!(paused.job().pause.unwrap().reason, PauseReason::Quota);
    paused.server.answers(Answer::Echo);
    assert!(paused.after(at).await.0);
    assert_eq!(paused.job().state, JobState::Completed);
}
