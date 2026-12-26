use std::collections::BTreeSet;

use std::sync::atomic::AtomicBool;

use moru_translate::job::{RemoteEnd, RemoteRecord};

use super::super::fixtures::{
    Answer, Heard, ModelServer, Refusal, Told, events, go_on, listen, open, open_told, react, run,
    unpriced, write_pack,
};
use super::super::order::{Approved, LIMIT_UNHELD, NEEDS_APPROVAL, PRICE_UNSEEN};
use super::super::quotes::{JobAi, Pays};
use super::*;

/// Bills money at a price nobody knows.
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

struct Paused {
    root: tempfile::TempDir,
    server: ModelServer,
    wb: Workbench,
    id: String,
    told: Told,
    at: u64,
}

impl Paused {
    /// A paid job `refusal` paused at its first calls.
    async fn by(refusal: Refusal) -> Self {
        let root = tempfile::tempdir().unwrap();
        write_pack(&root.path().join("pack"));
        let server = ModelServer::start().await;
        server.answers(Answer::Refuse(refusal));
        let told = Told::default();
        let wb = open_told(root.path(), &server, PAID, told.clone(), None).await;
        let job = run(&wb, unpriced()).await;
        assert_eq!(job.state, JobState::Paused);
        Self {
            root,
            server,
            id: job.id,
            wb,
            told,
            at: job.updated_ms,
        }
    }

    fn job(&self) -> Job {
        super::super::fixtures::now(&self.wb, &self.id)
    }

    /// When it goes on, and whether the provider said so.
    fn next(&self) -> (u64, bool) {
        match self.job().now {
            Now::Waiting { at_ms, sure, .. } => (at_ms, sure),
            other => panic!("it waits, not {other:?}"),
        }
    }

    fn needs(&self) -> Option<Need> {
        match self.job().now {
            Now::Needs { what, .. } => Some(what),
            _ => None,
        }
    }

    /// Whether the job was tried `ms` after it was paused, and the requests
    /// that sent.
    async fn after(&self, ms: u64) -> (bool, usize) {
        let before = self.server.requests();
        let tried = self.wb.run_due(self.at + ms).await;
        (tried, self.server.requests() - before)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_click_starts_one_job_and_asks_nothing() {
    let root = tempfile::tempdir().unwrap();
    write_pack(&root.path().join("pack"));
    let server = ModelServer::start().await;
    let wb = open(root.path(), &server, PAID).await;
    let heard = listen(&wb);

    // A price nobody was shown starts nothing at all.
    let refused = wb
        .start_job("en_us".into(), "ko_kr".into(), Order::default())
        .await;
    assert_eq!(refused.err().as_deref(), Some(PRICE_UNSEEN));
    // Nor does one whose own limit cannot hold.
    let mut settings = wb.settings();
    settings.translation.budget_usd = Some(5);
    wb.save_settings(settings.clone()).await.unwrap();
    let refused = wb
        .start_job("en_us".into(), "ko_kr".into(), unpriced())
        .await;
    assert_eq!(refused.err().as_deref(), Some(LIMIT_UNHELD));
    settings.translation.budget_usd = None;
    wb.save_settings(settings).await.unwrap();
    assert!(wb.workspace_state().await.unwrap().jobs.is_empty());
    assert_eq!(server.requests(), 0);

    // Two clicks are one job, before its run and while it has its turn.
    let first = wb
        .start_job("en_us".into(), "ko_kr".into(), unpriced())
        .await
        .unwrap();
    let again = wb
        .start_job("en_us".into(), "ko_kr".into(), unpriced())
        .await
        .unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(first.now, Now::Queued);
    assert!(wb.run_due(now_ms()).await);
    assert!(!wb.run_due(now_ms()).await);
    let job = super::super::fixtures::now(&wb, &first.id);
    assert_eq!((job.state, job.now), (JobState::Completed, Now::Done));
    assert_eq!(events(&heard), ["run", "done"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_cut_short_by_a_closed_app_goes_on_when_it_is_back() {
    for goes_on in [true, false] {
        let root = tempfile::tempdir().unwrap();
        write_pack(&root.path().join("pack"));
        let server = ModelServer::start().await;
        let id = {
            let wb = open(root.path(), &server, PAID).await;
            let mut settings = wb.settings();
            settings.translation.auto_resume = goes_on;
            wb.save_settings(settings).await.unwrap();
            // It was started, and the app died before its run ended.
            wb.start_job("en_us".into(), "ko_kr".into(), unpriced())
                .await
                .unwrap()
                .id
        };
        tokio::time::sleep(Duration::from_millis(2)).await;
        let wb = open(root.path(), &server, PAID).await;
        let mut settings = wb.settings();
        settings.translation.auto_resume = goes_on;
        wb.save_settings(settings).await.unwrap();
        let job = || super::super::fixtures::now(&wb, &id);
        if goes_on {
            assert_eq!(job().now, Now::Queued);
            assert!(wb.run_due(now_ms()).await);
        } else {
            assert_eq!(job().now, Now::Paused { why: None });
            assert!(!wb.run_due(now_ms()).await);
            assert_eq!(server.requests(), 0);
            go_on(&wb, &id, Order::default()).await;
        }
        assert_eq!(job().state, JobState::Completed);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_goes_on_at_the_time_the_provider_named_without_asking_again() {
    let paused = Paused::by(THREE_HOURS).await;
    let heard = listen(&paused.wb);
    let (at, sure) = paused.next();
    assert!(sure);
    assert!(at.abs_diff(paused.at + 3 * HOUR_MS + SLACK_MS) < 5_000);

    assert_eq!(paused.after(3 * HOUR_MS - MINUTE_MS).await, (false, 0));
    assert!(events(&heard).is_empty());

    // Still closed, and it says until when: one batch asked, and nothing
    // but the time changed.
    let before = paused.job();
    assert_eq!(paused.after(3 * HOUR_MS + 2 * MINUTE_MS).await, (true, 1));
    assert_eq!(events(&heard), ["job"]);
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
    assert_eq!(shown[0]["message"]["job"]["now"]["state"], "running");
    assert_eq!(shown[0]["id"], paused.id.as_str());
    let done = shown.last().unwrap();
    assert_eq!(done["event"], "done");
    assert_eq!(done["result"]["job"]["state"], "completed");
    assert_eq!(done["result"]["stats"]["failed_entries"], 0);
    assert_eq!(events(&heard), ["run", "done"]);
    // A finished job is never tried, and none of this needed the person.
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
    assert!(lock(&paused.told).is_empty());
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

    let wb = open(root.path(), &server, PAID).await;
    let (send, mut done) = tokio::sync::mpsc::unbounded_channel();
    let watch = wb.watch_jobs(move |event| {
        if let JobsEvent::Done { id, result } = event {
            send.send((id.to_owned(), result.job.state)).unwrap();
        }
    });
    tokio::select! {
        _ = watch => panic!("nobody took over the watch"),
        () = wb.clone().keep_going() => unreachable!(),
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
    let mut last = 0;
    for minutes in [15, 30, 60, 60] {
        let wait = minutes * MINUTE_MS;
        let (at, sure) = paused.next();
        assert!(!sure);
        assert_eq!(at.abs_diff(paused.at + last + wait) / 1000, 0);
        assert_eq!(paused.after(last + wait - 1000).await, (false, 0));
        last += wait + 1000;
        assert_eq!(paused.after(last).await, (true, 1), "{minutes}");
        assert_eq!(events(&heard), ["job"]);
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
    paused.server.answers(Answer::Echo);
    let mut settings = paused.wb.settings();
    settings.translation.auto_resume = false;
    paused.wb.save_settings(settings).await.unwrap();
    let limit = Now::Paused {
        why: Some(PauseReason::Quota),
    };
    assert_eq!(
        (paused.job().now, paused.job().goes_on),
        (limit.clone(), false)
    );
    assert_eq!(paused.after(HOUR_MS).await, (false, 0));

    // On for this job, off again, then on.
    let id = || paused.id.clone();
    let job = paused.wb.set_auto_resume(id(), Some(true)).await.unwrap();
    assert!(matches!(job.now, Now::Waiting { .. }));
    let job = paused.wb.set_auto_resume(id(), Some(false)).await.unwrap();
    assert_eq!(job.now, limit);
    assert_eq!(paused.after(HOUR_MS).await, (false, 0));
    paused.wb.set_auto_resume(id(), Some(true)).await.unwrap();
    assert!(paused.after(HOUR_MS).await.0);
    assert_eq!(paused.job().state, JobState::Completed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_the_person_paused_stopped_or_deleted_stays_that_way() {
    for (stop, state) in [
        (Workbench::pause_job as fn(&_, &_) -> _, JobState::Paused),
        (Workbench::cancel_job, JobState::Cancelled),
    ] {
        // While it waits.
        let paused = Paused::by(NO_TIME).await;
        stop(&paused.wb, &paused.id).unwrap();
        paused.server.answers(Answer::Echo);
        assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
        assert_eq!(paused.job().state, state);
        assert_eq!(paused.needs(), None);

        // While it runs, under its own id too.
        let paused = Paused::by(NO_TIME).await;
        paused.server.answers(Answer::Echo);
        let controls = paused.wb.clone();
        let _heard = react(&paused.wb, move |event| {
            if event["message"]["phase"] == "memory" {
                stop(&controls, event["id"].as_str().unwrap()).unwrap();
            }
        });
        let stopped = go_on(&paused.wb, &paused.id, unpriced()).await;
        assert_eq!(stopped.state, state);
        assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
    }

    let paused = Paused::by(NO_TIME).await;
    paused
        .wb
        .delete_jobs(vec![paused.id.clone()])
        .await
        .unwrap();
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
}

/// What the pack has for a model without the mod everyone leaves out.
const LINES: usize = 4;

/// A job of `model` that has its first line, and `then` happens.
async fn after_a_line(
    model: &str,
    then: impl Fn(&Workbench, &ModelServer, &str) + Send + Sync + 'static,
) -> (tempfile::TempDir, ModelServer, Workbench, Job) {
    let root = tempfile::tempdir().unwrap();
    write_pack(&root.path().join("pack"));
    let server = ModelServer::start().await;
    let wb = open(root.path(), &server, model).await;
    let mut settings = wb.settings();
    settings.translation.batch_size = 1;
    settings.translation.max_concurrent = Some(1);
    wb.save_settings(settings).await.unwrap();
    let once = AtomicBool::new(true);
    let (controls, answers) = (wb.clone(), server.clone());
    let _heard = react(&wb, move |event| {
        if event["message"]["event"] == "entry_done" && once.swap(false, Ordering::SeqCst) {
            then(&controls, &answers, event["id"].as_str().unwrap());
        }
    });
    let job = run(&wb, unpriced()).await;
    (root, server, wb, job)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_the_person_gave_up_is_picked_up_where_it_stopped() {
    let gives_up = |wb: &Workbench, _: &ModelServer, id: &str| wb.cancel_job(id).unwrap();
    let (_root, server, wb, job) = after_a_line(PAID, gives_up).await;
    assert_eq!((job.state, job.now), (JobState::Cancelled, Now::Stopped));
    let before = server.take_lines();
    assert!(!before.is_empty() && before.len() < LINES, "{before:?}");
    assert!(!wb.run_due(now_ms() + 100 * HOUR_MS).await);

    let left = wb.job_quote(job.id.clone(), None, false).await.unwrap();
    assert_eq!(left.lines, LINES - before.len());
    // Nothing was approved since, and what was still holds.
    let job = go_on(&wb, &job.id, Order::default()).await;
    assert_eq!((job.state, job.now), (JobState::Completed, Now::Done));
    let rest = server.take_lines();
    assert!(before.is_disjoint(&rest), "{before:?} and {rest:?}");
    assert_eq!(before.len() + rest.len(), LINES);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_ai_goes_on_where_the_first_had_to_stop() {
    let out_of_credit =
        |_: &Workbench, server: &ModelServer, _: &str| server.answers(Answer::Refuse(NO_CREDIT));
    let (_root, server, wb, job) = after_a_line(PAID, out_of_credit).await;
    assert_eq!(job.state, JobState::Paused);
    let before = server.take_lines();
    assert!(!before.is_empty(), "it had begun");

    let others = wb.job_ais(job.id.clone()).await.unwrap();
    let local = |ai: &&JobAi| ai.ai.provider == "ollama";
    let local = others.iter().find(local).expect("it runs here");
    assert!(others.iter().all(|ai| ai.ai.provider != "custom"));
    assert_eq!(local.crew.translate, "ollama/fixture");
    assert_eq!(local.crew.depth, job.crew.depth);
    assert_eq!(local.quote.pays, Pays::Nothing);
    assert_eq!(local.quote.lines, LINES - before.len());

    server.answers(Answer::Echo);
    let with = |ai: &str| Order {
        ai: Some(ai.into()),
        ..Order::default()
    };
    let job = go_on(&wb, &job.id, with("ollama")).await;
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.crew, local.crew);
    let rest = server.take_lines();
    assert!(before.is_disjoint(&rest), "{before:?} and {rest:?}");
    assert_eq!(before.len() + rest.len(), LINES);
    // The next translation is with the AI the person chose.
    assert_eq!(wb.settings().translate_model, PAID);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ai_that_bills_takes_over_only_at_a_price_that_was_shown() {
    let pause = |wb: &Workbench, _: &ModelServer, id: &str| wb.pause_job(id).unwrap();
    let (_root, server, wb, job) = after_a_line("ollama/fixture", pause).await;
    assert_eq!(job.now, Now::Paused { why: None });
    let others = wb.job_ais(job.id.clone()).await.unwrap();
    let paid = |ai: &&JobAi| ai.ai.provider == "custom";
    let paid = others.iter().find(paid).expect("its server answers");
    assert_eq!(paid.crew.translate, PAID);
    assert_eq!(paid.quote.unpriced.as_deref(), Some(PAID));

    let hand = |price: Order| Order {
        ai: Some("custom".into()),
        ..price
    };
    let refused = wb.resume_job(job.id.clone(), hand(Order::default())).await;
    assert_eq!(refused.err().as_deref(), Some(PRICE_UNSEEN));
    let same = super::super::fixtures::now(&wb, &job.id);
    assert_eq!(
        (same.state, same.crew.translate),
        (JobState::Paused, job.crew.translate)
    );

    // Batches the first one still works on are paid for: nobody else starts
    // on their lines.
    let journal = wb.open_job(&job.id).unwrap().checkpoint;
    let sent: RemoteRecord = serde_json::from_value(serde_json::json!({
        "intent": "a1", "provider": "ollama", "model": "ollama/fixture", "custom_ids": ["a"],
        "reserved_usd": 0.1, "submitted_ms": 1,
    }))
    .unwrap();
    journal.record_remote(&sent).unwrap();
    assert!(wb.job_ais(job.id.clone()).await.unwrap().is_empty());
    let refused = wb.resume_job(job.id.clone(), hand(unpriced())).await;
    assert!(refused.err().unwrap().starts_with("batches-out: "));
    journal
        .record_remote_end("a1", RemoteEnd::Unsent, None)
        .unwrap();

    server.take_lines();
    let job = go_on(&wb, &job.id, hand(unpriced())).await;
    assert_eq!(
        (job.state, &*job.crew.translate),
        (JobState::Completed, PAID)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn credit_that_ran_out_is_told_once_and_the_job_goes_on_once_there_is_some() {
    let paused = Paused::by(NO_CREDIT).await;
    let heard = listen(&paused.wb);
    assert_eq!(paused.needs(), Some(Need::Credit));
    assert_eq!(lock(&paused.told).len(), 1);

    // Nobody says when the account was topped up: it asks now and then, and
    // tells nobody again.
    assert_eq!(paused.after(5 * MINUTE_MS).await, (false, 0));
    assert_eq!(paused.after(16 * MINUTE_MS).await, (true, 1));
    assert_eq!(paused.needs(), Some(Need::Credit));
    assert_eq!(lock(&paused.told).len(), 1);
    assert_eq!(events(&heard), ["job"]);

    // A new key is worth a try at once.
    paused.server.answers(Answer::Echo);
    assert_eq!(paused.after(17 * MINUTE_MS).await, (false, 0));
    paused.wb.account_changed();
    assert!(paused.after(17 * MINUTE_MS).await.0);
    assert_eq!(paused.job().state, JobState::Completed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reached_cap_waits_for_a_new_one() {
    let paused = Paused::by(NO_TIME).await;
    let mut job = paused.wb.open_job(&paused.id).unwrap();
    job.record.pause.as_mut().unwrap().reason = PauseReason::Budget;
    job.save().unwrap();
    assert_eq!(paused.needs(), Some(Need::Budget));
    paused.server.answers(Answer::Echo);
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
    let refused = paused.wb.resume_job(paused.id.clone(), Order::default());
    assert_eq!(refused.await.err().as_deref(), Some(PRICE_UNSEEN));
    let done = go_on(&paused.wb, &paused.id, unpriced()).await;
    assert_eq!(done.state, JobState::Completed);
}

#[test]
fn a_run_holds_to_the_cap_that_was_shown_whatever_it_costs_now() {
    let quote = |cap_usd: Option<f64>, unknown: bool| Quote {
        lines: 10,
        remembered: 0,
        pays: if cap_usd.is_some() {
            Pays::Money
        } else {
            Pays::Plan
        },
        expected_usd: None,
        cap_usd,
        spent_usd: 1.5,
        unpriced: unknown.then(|| "custom/fixture".to_owned()),
        minutes: None,
        asks_first: false,
        sees: true,
    };
    let shown = |cap_usd, unpriced| Approved::new(SeenPrice { cap_usd, unpriced }, None);

    // What is left is thought to cost more now: the cap stays, and it says so.
    let mut approved = shown(Some(2.0), false);
    assert_eq!(approved.hold(&quote(Some(9.0), false)), Ok(Some(2.0)));
    assert_eq!(approved.over_usd, Some(9.0));
    assert_eq!(approved.hold(&quote(Some(1.8), false)), Ok(Some(2.0)));
    assert_eq!(approved.over_usd, None);
    // Nothing bills any more: nothing to hold.
    assert_eq!(approved.hold(&quote(None, false)), Ok(None));

    // Money nobody was told about: a model without a price, or a run that
    // was free when it was started.
    for (mut approved, now) in [
        (shown(Some(2.0), false), quote(Some(2.0), true)),
        (shown(None, false), quote(Some(0.1), false)),
    ] {
        assert_eq!(approved.hold(&now), Err(NEEDS_APPROVAL.into()));
    }
    let mut unpriced = shown(None, true);
    assert_eq!(unpriced.hold(&quote(Some(3.0), true)), Ok(Some(3.0)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_widened_since_its_approval_waits_for_a_new_one() {
    let paused = Paused::by(NO_TIME).await;
    paused.server.answers(Answer::Echo);
    // It started without the mod the settings leave out.
    paused
        .wb
        .set_job_scope(paused.id.clone(), Scope::default())
        .await
        .unwrap();
    assert_eq!(paused.needs(), Some(Need::Approval));
    assert_eq!(paused.after(100 * HOUR_MS).await, (false, 0));
    let done = go_on(&paused.wb, &paused.id, unpriced()).await;
    assert_eq!(done.state, JobState::Completed);

    // Leaving more out is within what was agreed to.
    let paused = Paused::by(NO_TIME).await;
    let scope = Scope {
        mods: BTreeSet::from(["jade".to_owned(), "create".to_owned()]),
        ..Scope::default()
    };
    let job = paused.wb.set_job_scope(paused.id.clone(), scope).await;
    assert!(matches!(job.unwrap().now, Now::Waiting { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_waits_for_other_work_and_gives_way_to_it() {
    let paused = Paused::by(NO_TIME).await;
    let heard = listen(&paused.wb);
    paused.server.answers(Answer::Echo);

    // Another run has the floor: this one waits its turn.
    let other = paused
        .wb
        .lease("other", Some((uuid::Uuid::new_v4(), JobControl::new())))
        .unwrap();
    assert_eq!(paused.after(HOUR_MS).await, (false, 0));
    drop(other);

    // A try under way when the person turns to the job: theirs goes first,
    // and the try never happened.
    paused.server.answers(Answer::Silence);
    let wb = paused.wb.clone();
    let due = paused.at + HOUR_MS;
    let sent = paused.server.requests();
    let trying = tokio::spawn(async move { wb.run_due(due).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while paused.server.requests() == sent {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the try sends its call");
    paused.server.answers(Answer::Echo);
    paused
        .wb
        .resume_job(paused.id.clone(), unpriced())
        .await
        .unwrap();
    assert!(!trying.await.unwrap());
    assert!(events(&heard).is_empty());
    let state = AutoState::load(&paused.wb.open_job(&paused.id).unwrap().dir);
    assert_eq!((state.refused, state.failed), (0, 0));
    assert!(paused.wb.run_due(now_ms()).await);
    assert_eq!(paused.job().state, JobState::Completed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_try_that_never_reached_the_provider_comes_back_within_minutes() {
    let paused = Paused::by(THREE_HOURS).await;
    // Just woken up: the network is not there yet.
    paused.server.answers(Answer::HangUp);
    let mut at = 3 * HOUR_MS + 2 * MINUTE_MS;
    for minutes in [1, 2, 4] {
        assert!(paused.after(at).await.0);
        assert_eq!(paused.next().0, paused.at + at + minutes * MINUTE_MS);
        at += minutes * MINUTE_MS;
    }
    // Its reason to wait is still the plan's.
    assert_eq!(paused.job().pause.unwrap().reason, PauseReason::Quota);
    paused.server.answers(Answer::Echo);
    assert!(paused.after(at).await.0);
    assert_eq!(paused.job().state, JobState::Completed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_whose_folder_is_away_goes_on_once_it_is_back() {
    let paused = Paused::by(NO_TIME).await;
    paused.server.answers(Answer::Echo);
    let pack = paused.root.path().join("pack");
    let away = paused.root.path().join("away");
    fs::rename(&pack, &away).unwrap();
    assert_eq!(paused.after(HOUR_MS).await, (true, 0));
    assert_eq!(paused.needs(), Some(Need::Folder));
    assert_eq!(lock(&paused.told).len(), 1);
    assert_eq!(paused.after(2 * HOUR_MS).await, (false, 0));
    fs::rename(&away, &pack).unwrap();
    assert!(paused.after(2 * HOUR_MS).await.0);
    assert_eq!(paused.job().state, JobState::Completed);
}

/// A window that opens in the middle of a run is shown all of it that counts.
#[tokio::test(flavor = "multi_thread")]
async fn a_window_that_opens_late_hears_what_the_run_said() {
    let root = tempfile::tempdir().unwrap();
    write_pack(&root.path().join("pack"));
    let server = ModelServer::start().await;
    server.answers(Answer::Silence);
    let wb = open(root.path(), &server, PAID).await;
    let first = listen(&wb);
    let running = {
        let wb = wb.clone();
        tokio::spawn(async move { run(&wb, unpriced()).await })
    };
    let said = |heard: &Heard, kind: &str| {
        lock(heard)
            .iter()
            .filter(|event| event["message"]["event"] == kind)
            .count()
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while said(&first, "batch_started") == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the run sends its calls");
    let late = listen(&wb);
    assert_eq!(lock(&late)[0]["message"]["event"], "job");
    assert_eq!(said(&late, "batch_started"), said(&first, "batch_started"));
    let id = lock(&late)[0]["id"].as_str().unwrap().to_owned();
    wb.cancel_job(&id).unwrap();
    assert_eq!(running.await.unwrap().state, JobState::Cancelled);
    assert_eq!(lock(&late).last().unwrap()["event"], "done");
    assert_ne!(lock(&first).last().unwrap()["event"], "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_window_leaves_what_goes_on_by_itself_and_says_so_once() {
    let paused = Paused::by(THREE_HOURS).await;
    let (wb, id) = (&paused.wb, &paused.id);
    // It waits a limit out.
    assert_eq!(wb.at_work().as_ref(), Some(id));
    wb.tell_background(id);
    wb.tell_background(id);
    assert_eq!(lock(&paused.told).len(), 1);
    // One that is told not to go on is nothing to stay for.
    wb.set_auto_resume(id.clone(), Some(false)).await.unwrap();
    assert_eq!(wb.at_work(), None);
}
