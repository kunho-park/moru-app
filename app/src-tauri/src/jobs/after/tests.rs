use std::fs::File;
use std::sync::Arc;

use tokio::runtime::Handle;

use super::super::fixtures::{
    ModelServer, Refusal, Site, Told, go_on, now, open_told, react, run, unpriced, write_pack,
};
use super::super::order::Order;
use super::*;

const MODEL: &str = "ollama/fixture";
const DOWN: Refusal = Refusal {
    status: 503,
    body: r#"{"error":"down"}"#,
};
const LIMITED: Refusal = Refusal {
    status: 429,
    body: r#"{"error":"limit"}"#,
};
const OPTIONS: &str = "version:3955\nresourcePacks:[\"vanilla\"]\nlang:en_us\n";

/// A translation that just finished, of a pack that has been played, with
/// moru.gg there. Nothing that follows it was done yet.
struct Finished {
    root: tempfile::TempDir,
    pack: PathBuf,
    server: ModelServer,
    site: Site,
    told: Told,
    wb: Workbench,
    id: String,
}

impl Finished {
    async fn new() -> Self {
        Self::with(Order::default()).await
    }

    async fn with(order: Order) -> Self {
        let root = tempfile::tempdir().unwrap();
        let pack = root.path().canonicalize().unwrap().join("pack");
        write_pack(&pack);
        fs::write(
            pack.join("manifest.json"),
            r#"{"manifestType":"minecraftModpack","name":"Trail","version":"1.2","minecraft":{"version":"1.20.1"}}"#,
        )
        .unwrap();
        fs::write(pack.join("options.txt"), OPTIONS).unwrap();
        fs::create_dir_all(pack.join("logs")).unwrap();
        fs::write(pack.join("logs/latest.log"), "[main/INFO]: Stopping!\n").unwrap();
        let (server, site) = (ModelServer::start().await, Site::start().await);
        let told = Told::default();
        let wb = open_told(root.path(), &server, MODEL, told.clone(), Some(&site)).await;
        let id = run(&wb, order).await.id;
        Self {
            root,
            pack,
            server,
            site,
            told,
            wb,
            id,
        }
    }

    /// The app is closed and opened again.
    async fn restart(&mut self) {
        let (root, told) = (self.root.path(), self.told.clone());
        self.wb = open_told(root, &self.server, MODEL, told, Some(&self.site)).await;
    }

    /// `(state, hold)` of putting it into the game and of sharing it.
    fn stand(&self) -> [(&'static str, Option<Hold>); 2] {
        let after = now(&self.wb, &self.id).after.unwrap();
        [after.place, after.share].map(|step| (step.state, step.hold))
    }

    fn quests(&self) -> String {
        fs::read_to_string(self.pack.join("config/ftbquests/quests/chapters/one.snbt")).unwrap()
    }

    fn told(&self) -> usize {
        lock(&self.told).len()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_goes_into_the_game_once_that_is_closed_and_to_the_site_at_once() {
    let done = Finished::new().await;
    let playing = File::open(done.pack.join("logs/latest.log")).unwrap();
    let start = now_ms();
    done.wb.finish_due(start).await;
    assert_eq!(
        done.stand(),
        [("waiting", Some(Hold::Game)), ("done", None)]
    );
    assert_eq!(done.site.registered().len(), 1);
    assert_eq!(done.site.registered()[0]["modpack_name"], "Trail");
    assert!(!done.quests().contains("번역"));
    assert_eq!(done.told(), 1);
    assert_eq!(done.wb.at_work().as_ref(), Some(&done.id));

    done.wb.finish_due(start + LOOK.as_millis() as u64).await;
    assert_eq!(done.stand()[0], ("waiting", Some(Hold::Game)));
    drop(playing);
    done.wb
        .finish_due(start + 2 * LOOK.as_millis() as u64)
        .await;
    assert_eq!(done.stand(), [("done", None), ("done", None)]);
    assert_eq!(done.wb.at_work(), None);
    assert!(done.quests().contains("번역 Punch a tree"));
    let options = fs::read_to_string(done.pack.join("options.txt")).unwrap();
    assert!(options.contains("lang:ko_kr"), "{options}");
    // Told once, not again when the rest came after.
    assert_eq!(done.told(), 1);
    assert_eq!(done.site.registered().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_file_is_told_as_it_lands_and_the_rows_can_be_read_meanwhile() {
    let done = Finished::new().await;
    let (wb, id, here) = (done.wb.clone(), done.id.clone(), Handle::current());
    let landed = Arc::new(Mutex::new(Vec::new()));
    let seen = landed.clone();
    react(&done.wb, move |event| {
        if event["event"] == "placed" {
            let rows = here.block_on(wb.review_rows(id.clone(), ReviewFilter::All));
            let file = event["file"].as_str().unwrap().to_owned();
            lock(&seen).push((file, rows.unwrap().len()));
        }
    });
    done.wb.finish_due(now_ms()).await;
    let landed = lock(&landed);
    let files: Vec<&str> = landed.iter().map(|(file, _)| file.as_str()).collect();
    assert!(
        files.contains(&"options.txt")
            && files.contains(&"config/ftbquests/quests/chapters/one.snbt"),
        "{files:?}"
    );
    assert!(landed.iter().all(|(_, rows)| *rows > 0), "{landed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_person_takes_out_of_the_game_stays_out() {
    let mut done = Finished::new().await;
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand()[0], ("done", None));
    let undone = done.wb.undo_apply(done.id.clone(), false).await.unwrap();
    assert!(matches!(undone, UndoOutcome::Undone { kept: 0 }));
    assert_eq!(done.stand()[0], ("off", None));
    assert_eq!(
        fs::read_to_string(done.pack.join("options.txt")).unwrap(),
        OPTIONS
    );
    done.restart().await;
    done.wb.finish_due(now_ms() + 60 * MINUTE_MS).await;
    assert_eq!(done.stand()[0], ("off", None));
    assert!(!done.quests().contains("번역"));
    // Asked for by hand it goes in again.
    let job = done
        .wb
        .take_step(done.id.clone(), FinishStep::Place, false)
        .await
        .unwrap();
    assert!(job.applied);
    assert!(done.quests().contains("번역 Punch a tree"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_site_that_is_down_or_full_is_tried_again_also_after_a_restart() {
    let mut done = Finished::new().await;
    let start = now_ms();
    done.site.refuses(Some(DOWN));
    done.wb.finish_due(start).await;
    assert_eq!(done.stand()[1], ("waiting", Some(Hold::Site)));
    assert_eq!(done.told(), 1);
    // It refuses for a while more, for another reason.
    done.site.refuses(Some(LIMITED));
    done.wb.finish_due(start + MINUTE_MS).await;
    assert_eq!(done.stand()[1], ("waiting", Some(Hold::Site)));

    done.site.refuses(None);
    done.restart().await;
    done.wb.finish_due(start + 2 * MINUTE_MS).await;
    assert!(done.site.registered().is_empty(), "too early");
    done.wb.finish_due(start + 40 * MINUTE_MS).await;
    assert_eq!(done.stand()[1], ("done", None));
    assert_eq!(done.site.registered().len(), 1);
    assert_eq!(done.told(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_translation_the_site_took_down_is_not_sent_again() {
    let done = Finished::new().await;
    done.site.refuses(Some(Refusal {
        status: 403,
        body: r#"{"error":"taken down"}"#,
    }));
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand()[1], ("failed", None));
    done.site.refuses(None);
    done.wb.finish_due(now_ms() + 48 * 60 * MINUTE_MS).await;
    assert!(done.site.registered().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_is_away_keeps_it_waiting() {
    let done = Finished::new().await;
    let away = done.pack.with_extension("away");
    fs::rename(&done.pack, &away).unwrap();
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand()[0], ("waiting", Some(Hold::Folder)));
    fs::rename(&away, &done.pack).unwrap();
    done.wb.finish_due(now_ms() + 60 * MINUTE_MS).await;
    assert_eq!(done.stand(), [("done", None), ("done", None)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_translation_takes_the_place_of_the_one_in_the_game() {
    let done = Finished::new().await;
    done.wb.finish_due(now_ms()).await;
    let newer = run(&done.wb, unpriced()).await;
    assert_ne!(newer.id, done.id);
    done.wb.finish_due(now_ms()).await;
    assert!(now(&done.wb, &newer.id).applied);
    assert!(!now(&done.wb, &done.id).applied);
    assert_eq!(done.stand()[0], ("off", None));
    // What the game had before the first one comes back.
    let undone = done.wb.undo_apply(newer.id, false).await.unwrap();
    assert!(matches!(undone, UndoOutcome::Undone { kept: 0 }));
    assert!(!done.quests().contains("번역"));
}

/// What the job translated cannot be read any more, so nothing goes in.
fn spoil(wb: &Workbench, id: &str) {
    fs::write(wb.open_job(id).unwrap().dir.join("result.json"), "{").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_translation_that_does_not_go_in_leaves_the_game_the_one_it_had() {
    let done = Finished::new().await;
    done.wb.finish_due(now_ms()).await;
    let newer = run(&done.wb, unpriced()).await;
    spoil(&done.wb, &newer.id);
    done.wb.finish_due(now_ms()).await;
    let place = now(&done.wb, &newer.id).after.unwrap().place;
    assert_eq!(place.state, "failed", "{place:?}");
    assert!(!now(&done.wb, &newer.id).applied);
    assert!(now(&done.wb, &done.id).applied);
    assert_eq!(done.stand()[0], ("done", None));
    assert!(done.quests().contains("번역 Punch a tree"));
    let options = fs::read_to_string(done.pack.join("options.txt")).unwrap();
    assert!(options.contains("lang:ko_kr"), "{options}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_translation_that_can_not_be_written_again_stays_in_the_game() {
    let done = Finished::new().await;
    done.wb.finish_due(now_ms()).await;
    spoil(&done.wb, &done.id);
    let again = done.wb.take_step(done.id.clone(), FinishStep::Place, false);
    assert_eq!(again.await.unwrap().after.unwrap().place.state, "failed");
    assert!(done.quests().contains("번역 Punch a tree"));
    // It can still be taken out.
    let undone = done.wb.undo_apply(done.id.clone(), false).await.unwrap();
    assert!(matches!(undone, UndoOutcome::Undone { kept: 0 }));
    assert!(!done.quests().contains("번역"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_brings_up_to_date_what_is_in_the_game_and_shares_nothing_kept_private() {
    let done = Finished::with(Order {
        apply: Some(false),
        share: Some(false),
        ..Order::default()
    })
    .await;
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand(), [("off", None), ("off", None)]);
    let place = done.wb.take_step(done.id.clone(), FinishStep::Place, false);
    assert!(place.await.unwrap().applied);

    done.server.corrects("Punch a tree", "나무를 주먹으로 쳐요");
    let review = done.wb.review_job(done.id.clone(), Order::default());
    review.await.unwrap();
    assert!(done.wb.run_due(now_ms()).await);
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand(), [("done", None), ("off", None)]);
    assert!(done.quests().contains("나무를 주먹으로 쳐요"));
    assert!(done.site.registered().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_corrected_line_and_its_undo_are_told_to_the_windows() {
    let done = Finished::new().await;
    done.wb.finish_due(now_ms()).await;
    let changed = Arc::new(Mutex::new(Vec::new()));
    let seen = changed.clone();
    react(&done.wb, move |event| {
        if event["event"] == "job" {
            lock(&seen).push(event["job"]["publication"]["changed"] == true);
        }
    });
    let id = || done.id.clone();
    let every = moru_translate::review::ReviewFilter::All;
    let rows = done.wb.review_rows(id(), every).await.unwrap();
    let row = serde_json::to_value(&rows[0]).unwrap();
    let edits = serde_json::from_value(serde_json::json!([{ "id": row["id"], "text": "고친 줄" }]));
    let preview = done.wb.review_edit(id(), edits.unwrap()).await.unwrap();
    let rows = vec![serde_json::from_value(row["id"].clone()).unwrap()];
    let batch = done.wb.review_commit(id(), preview, rows).await.unwrap();
    assert_eq!(*lock(&changed), [true]);
    done.wb.review_undo(id(), batch.id).await.unwrap();
    assert_eq!(lock(&changed).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_put_in_by_hand_is_told_as_in_the_game() {
    let done = Finished::with(Order {
        apply: Some(false),
        ..Order::default()
    })
    .await;
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand()[0], ("off", None));
    let told = Arc::new(Mutex::new(Vec::new()));
    let seen = told.clone();
    react(&done.wb, move |event| {
        if event["event"] == "job" {
            let job = &event["job"];
            lock(&seen).push((
                job["applied"].clone(),
                job["after"]["place"]["state"].clone(),
            ));
        }
    });
    let id = done.id.clone();
    let applied = done.wb.apply_to_instance(id.clone(), false, false).await;
    assert!(matches!(applied, Ok(ApplyOutcome::Applied { .. })));
    let undone = done.wb.undo_apply(id, false).await;
    assert!(matches!(undone, Ok(UndoOutcome::Undone { .. })));
    let (yes, no) = (
        serde_json::json!((true, "done")),
        serde_json::json!((false, "off")),
    );
    assert_eq!(
        serde_json::json!(*lock(&told)),
        serde_json::json!([yes, no])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_that_reads_the_rows_stands_in_the_way_of_nothing() {
    let done = Finished::new().await;
    let path = done.wb.open_job(&done.id).unwrap().dir.join("review.lock");
    // Windows locks a file only through a handle that may read it.
    let options = || File::options().read(true).write(true).open(&path);
    let reading = options().unwrap();
    reading.lock_shared().unwrap();
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand(), [("done", None), ("done", None)]);
    drop(reading);

    // Someone who changes it is waited for, however long that takes.
    let place = || done.wb.take_step(done.id.clone(), FinishStep::Place, false);
    let changing = options().unwrap();
    changing.lock().unwrap();
    let waits = place().await.unwrap().after.unwrap().place;
    assert_eq!((waits.state, waits.hold), ("waiting", None), "{waits:?}");
    drop(changing);
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand()[0], ("done", None));
}

/// Somebody has the job for a moment, as reading its rows does.
fn hold(wb: &Workbench, id: &str) -> std::thread::JoinHandle<()> {
    let lease = wb.lease(id, None).unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(lease);
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn whatever_a_person_does_waits_for_who_reads_the_job_right_then() {
    let done = Finished::new().await;
    let (wb, id) = (&done.wb, || done.id.clone());
    let reads = || hold(wb, &done.id);
    let mut readers = vec![reads()];
    // Not left for the next look, which is a while away.
    wb.finish_due(now_ms()).await;
    assert_eq!(done.stand(), [("done", None), ("done", None)]);
    readers.push(reads());
    wb.take_step(id(), FinishStep::Place, false).await.unwrap();
    assert_eq!(done.stand()[0], ("done", None));
    readers.push(reads());
    let undone = wb.undo_apply(id(), false).await;
    assert!(matches!(undone, Ok(UndoOutcome::Undone { .. })));
    readers.push(reads());
    let again = wb.review_job(id(), Order::default()).await;
    assert!(again.is_ok(), "{:?}", again.err());
    for reader in readers {
        reader.join().unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_pack_got_since_costs_and_sends_its_own_lines_alone() {
    let done = Finished::new().await;
    done.wb.finish_due(now_ms()).await;
    let quote = || done.wb.job_quote(done.id.clone(), None, false);
    assert_eq!(quote().await.unwrap().lines, 0);
    let lang = done.pack.join("kubejs/assets/trail/lang");
    fs::create_dir_all(&lang).unwrap();
    fs::write(
        lang.join("en_us.json"),
        r#"{"trail.fork":"The path forks"}"#,
    )
    .unwrap();
    assert_eq!(quote().await.unwrap().lines, 1);

    done.server.take_lines();
    let more = go_on(&done.wb, &done.id, Order::default()).await;
    assert_eq!(more.state, JobState::Completed);
    let sent = done.server.take_lines();
    assert_eq!(sent, BTreeSet::from(["The path forks".to_owned()]));
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand(), [("done", None), ("done", None)]);
    assert!(done.quests().contains("번역 Punch a tree"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_job_that_translated_more_since_is_delivered_again() {
    let without = |mods: &[&str]| Scope {
        mods: mods.iter().map(|id| (*id).to_owned()).collect(),
        ..Scope::default()
    };
    let done = Finished::with(Order {
        scope: Some(without(&["create"])),
        ..Order::default()
    })
    .await;
    done.wb.finish_due(now_ms()).await;
    let translated = || {
        let packs = fs::read_dir(done.pack.join("resourcepacks")).unwrap();
        packs
            .map(|pack| fs::read(pack.unwrap().path()).unwrap())
            .any(|bytes| {
                let zip = moru_core::archive::Archive::from_bytes(bytes).unwrap();
                zip.names()
                    .iter()
                    .any(|name| name.contains("assets/create/"))
            })
    };
    assert!(!translated());
    let applied = |job: &Job| (job.applied, job.publication.as_ref().unwrap().changed);
    assert_eq!(applied(&now(&done.wb, &done.id)), (true, false));

    go_on(
        &done.wb,
        &done.id,
        Order {
            scope: Some(without(&[])),
            ..Order::default()
        },
    )
    .await;
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand(), [("done", None), ("done", None)]);
    assert!(translated());
    assert_eq!(applied(&now(&done.wb, &done.id)), (true, false));
    assert_eq!(done.site.registered().len(), 2);

    // Leaving something out again changes what it delivers, without a run.
    let less = done
        .wb
        .set_job_scope(done.id.clone(), without(&["create"]))
        .await
        .unwrap();
    assert_eq!(less.state, JobState::Completed);
    assert_eq!(applied(&less), (true, true));
    let state = done.wb.apply_state(done.id.clone()).await.unwrap();
    let state = serde_json::to_value(state).unwrap();
    assert_eq!(state["applied"]["behind"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_translation_the_site_has_is_taken_with_one_action_and_never_shared_back() {
    let made = Finished::new().await;
    made.wb.finish_due(now_ms()).await;
    let job = made.wb.open_job(&made.id).unwrap();
    let record = made.wb.auto_folder(&job).unwrap().join("moru.lock");

    // Another computer with the same pack, where nothing waits.
    let other = Finished::with(Order {
        apply: Some(false),
        share: Some(false),
        ..Order::default()
    })
    .await;
    let mut settings = other.wb.settings();
    settings.auto_apply = true;
    other.wb.save_settings(settings).await.unwrap();
    other.site.offers(fs::read(record).unwrap());
    let requests = other.server.requests();
    let job = other
        .wb
        .take_existing(
            "fixture-pack".into(),
            "en_us".into(),
            "ko_kr".into(),
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!((job.state, job.applied), (JobState::Completed, true));
    assert!(other.quests().contains("번역 Punch a tree"));
    assert_eq!(other.server.requests(), requests, "no model was asked");
    assert_eq!(job.taken.as_ref().unwrap().pack_id, "fixture-pack");
    assert!(other.site.registered().is_empty());
    for refused in [
        other.wb.publish_job(job.id.clone()).await.err(),
        other
            .wb
            .review_job(job.id.clone(), Order::default())
            .await
            .err(),
    ] {
        assert!(refused.unwrap().contains("came from moru.gg"));
    }
    let undone = other.wb.undo_apply(job.id, false).await.unwrap();
    assert!(matches!(undone, UndoOutcome::Undone { kept: 0 }));
    assert!(!other.quests().contains("번역"));

    // One that is gone, or for another pack, takes nothing.
    let gone = other
        .wb
        .take_existing("other".into(), "en_us".into(), "ko_kr".into(), |_| {})
        .await;
    assert!(gone.err().unwrap().starts_with("taken-gone: "));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_the_person_points_at_is_the_jobs_from_then_on() {
    let done = Finished::new().await;
    let folder = now(&done.wb, &done.id).modpack;
    let found = done.wb.relocate_job(done.id.clone()).await.unwrap();
    assert_eq!(found.unwrap().modpack, folder);
    done.wb.finish_due(now_ms()).await;
    assert_eq!(done.stand()[0], ("done", None));
    let more = Order {
        scope: Some(Scope::default()),
        ..Order::default()
    };
    let more = go_on(&done.wb, &done.id, more).await;
    assert_eq!(more.state, JobState::Completed);
}
