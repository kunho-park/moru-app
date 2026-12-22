use std::sync::{Arc, Mutex};

use moru_core::glossary::{TermOrigin, TermRule};
use moru_translate::JobState;
use serde_json::{Map, Value, json};

use super::*;
use crate::jobs::JobEvent;
use crate::jobs::privacy_tests::{FixtureShell, listener, serve};
use crate::{Environment, Settings, lock};

const MANIFEST: &str = "GET /api/glossary/manifest?lang=ko_kr&source=en_us HTTP/1.1";
const GLOSSARY: &str = "GET /snapshots/glossary.json HTTP/1.1";
const TM_MANIFEST: &str = "GET /api/tm/manifest?lang=ko_kr&source=en_us HTTP/1.1";
const TM: &str = "GET /snapshots/tm.json HTTP/1.1";

fn en_ko() -> LangPair {
    LangPair::new("en_us", "ko_kr")
}

/// Two lines, each with a term the person's glossary already has a reading for.
async fn fixture(model: Url, web: Url) -> (tempfile::TempDir, Workbench) {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path().canonicalize().unwrap().join("pack");
    let lang = pack.join("kubejs/assets/fixture/lang");
    fs::create_dir_all(&lang).unwrap();
    fs::write(
        lang.join("en_us.json"),
        r#"{"gui.fixture.ward":"Charge the Aether Ward","gui.fixture.kiln":"Tend the Rune Kiln"}"#,
    )
    .unwrap();
    let wb = Workbench::new(
        temp.path().join("data"),
        Environment::Portable {
            fixture: pack.clone(),
            model_origin: Some(model),
            web_origin: Some(web),
        },
        Arc::new(FixtureShell(pack, Box::new(|| true))),
    )
    .unwrap();
    wb.choose_folder().await.unwrap().unwrap();
    wb.save_settings(Settings {
        translate_model: "ollama/fixture".into(),
        ..Settings::default()
    })
    .await
    .unwrap();
    // The person's own reading, and one an earlier run mined.
    GlossaryStore::new(wb.0.data.join("glossaries"))
        .save(
            &en_ko(),
            &[
                TermRule::new("Aether Ward", "에테르 수호막", TermOrigin::Manual),
                TermRule::new("Rune Kiln", "룬 화로", TermOrigin::Extracted),
            ],
        )
        .unwrap();
    (temp, wb)
}

/// moru.gg with one glossary snapshot and an empty memory snapshot.
fn site<'a>(origin: &Url, calls: &'a Mutex<Vec<String>>) -> impl FnMut(&str, &[u8]) -> String + 'a {
    let glossary = origin.join("snapshots/glossary.json").unwrap().to_string();
    let tm = origin.join("snapshots/tm.json").unwrap().to_string();
    move |first, _| {
        lock(calls).push(first.to_owned());
        match first {
            MANIFEST => json!({"version": "g1", "url": glossary, "entry_count": 2}).to_string(),
            GLOSSARY => json!({"entries": [
                {"source": "Aether Ward", "target": "에테르 결계", "scope": "global", "key_scope": []},
                {"source": "Rune Kiln", "target": "룬 가마", "scope": "global", "key_scope": []}
            ]})
            .to_string(),
            TM_MANIFEST => json!({"version": "t1", "url": tm, "entry_count": 0}).to_string(),
            TM => "[]".into(),
            other => panic!("unexpected request {other}"),
        }
    }
}

/// Writes each term the way the batch's glossary says; keeps every glossary it was sent.
fn model(sent: &Mutex<Vec<String>>) -> impl FnMut(&str, &[u8]) -> String + '_ {
    move |first, body| {
        assert_eq!(first, "POST /api/chat HTTP/1.1");
        let request: Value = serde_json::from_slice(body).unwrap();
        let user = request["messages"][1]["content"].as_str().unwrap();
        let field = |name: &str| {
            let rest = user.split_once(&format!("[[ ## {name} ## ]]\n")).unwrap().1;
            rest.split_once("\n\n[[ ## ")
                .map_or(rest, |(value, _)| value)
                .to_owned()
        };
        let glossary = field("glossary");
        let reading = |term: &str| {
            let (_, rest) = glossary
                .split_once(&format!("- **{term}** → **"))
                .unwrap_or_else(|| panic!("no reading for {term}: {glossary}"));
            rest.split_once("**").unwrap().0.to_owned()
        };
        let entries: Map<String, Value> =
            serde_json::from_str(field("entries").lines().next().unwrap()).unwrap();
        let translations: Map<String, Value> = entries
            .keys()
            .map(|key| {
                let text = match key.as_str() {
                    "gui.fixture.ward" => format!("{} 충전", reading("Aether Ward")),
                    "gui.fixture.kiln" => format!("{} 관리", reading("Rune Kiln")),
                    other => panic!("unexpected entry {other}"),
                };
                (key.clone(), json!(text))
            })
            .collect();
        lock(sent).push(glossary);
        let content = json!({"translations": translations}).to_string();
        format!(
            "{}\n",
            json!({"model": "fixture", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"})
        )
    }
}

/// As if the pair was last read seven hours ago.
fn expire(wb: &Workbench) {
    let earlier = now_ms() - 7 * 60 * 60 * 1000;
    moru_runtime::open_memory(&wb.0.data)
        .unwrap()
        .set_meta(&synced_meta(&en_ko()), &earlier.to_string())
        .unwrap();
}

async fn start(wb: &Workbench) -> crate::jobs::JobResult {
    wb.start_job("en_us".into(), "ko_kr".into(), false, None, None, |_| {})
        .await
        .unwrap()
}

#[tokio::test]
async fn a_fresh_job_takes_in_community_terms_once_and_the_persons_rows_win() {
    let (model_socket, model_origin) = listener().await;
    let (web_socket, web_origin) = listener().await;
    let (_temp, wb) = fixture(model_origin, web_origin.clone()).await;
    let sent = Mutex::new(Vec::<String>::new());
    let calls = Mutex::new(Vec::<String>::new());
    let scenario = async {
        let first = start(&wb).await;
        assert_eq!(first.job.state, JobState::Completed);
        assert_eq!(first.stats.translated_entries, 2);
        assert_eq!(*lock(&calls), [MANIFEST, GLOSSARY, TM_MANIFEST, TM]);
        {
            let sent = lock(&sent);
            let [glossary] = sent.as_slice() else {
                panic!("one batch expected: {sent:?}");
            };
            // The person's reading beats the community's, which beats a mined one.
            assert!(
                glossary.contains("- **Aether Ward** → **에테르 수호막**"),
                "{glossary}"
            );
            assert!(
                glossary.contains("- **Rune Kiln** → **룬 가마**"),
                "{glossary}"
            );
            assert!(
                !glossary.contains("에테르 결계") && !glossary.contains("룬 화로"),
                "{glossary}"
            );
        }
        let saved = wb
            .open_job(&first.job.id)
            .unwrap()
            .load_glossary(&en_ko())
            .unwrap()
            .unwrap();
        assert!(saved.rules().contains(&TermRule::new(
            "Rune Kiln",
            "룬 가마",
            TermOrigin::Community
        )));
        // The sync adds beside the person's rows and replaces none of them.
        let stored = GlossaryStore::new(wb.0.data.join("glossaries")).load(&en_ko());
        assert!(stored.contains(&TermRule::new(
            "Aether Ward",
            "에테르 수호막",
            TermOrigin::Manual
        )));
        assert!(stored.contains(&TermRule::new(
            "Rune Kiln",
            "룬 화로",
            TermOrigin::Extracted
        )));

        // Within six hours another job reads nothing.
        assert_eq!(start(&wb).await.job.state, JobState::Completed);
        assert_eq!(lock(&calls).len(), 4);

        // Later the manifests are read again; unchanged versions download nothing.
        expire(&wb);
        assert_eq!(start(&wb).await.job.state, JobState::Completed);
        assert_eq!(lock(&calls)[4..], [MANIFEST, TM_MANIFEST]);
    };
    tokio::select! {
        () = serve(model_socket, "200 OK", "application/x-ndjson", model(&sent)) => unreachable!(),
        () = serve(web_socket, "200 OK", "application/json", site(&web_origin, &calls)) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(30), scenario) => result.unwrap(),
    }
}

#[tokio::test]
async fn a_resumed_job_keeps_its_saved_glossary_and_reads_nothing() {
    let (model_socket, model_origin) = listener().await;
    let (web_socket, web_origin) = listener().await;
    let (_temp, wb) = fixture(model_origin, web_origin.clone()).await;
    let sent = Mutex::new(Vec::<String>::new());
    let calls = Mutex::new(Vec::<String>::new());
    let scenario = async {
        // Paused once its glossary is saved, before any model request.
        let control = Arc::new(Mutex::new(None::<String>));
        let controls = wb.clone();
        let paused = wb
            .start_job(
                "en_us".into(),
                "ko_kr".into(),
                false,
                None,
                None,
                move |event| match event {
                    JobEvent::Started { control_id, .. } => {
                        *lock(&control) = Some(control_id.to_owned());
                    }
                    JobEvent::Preparing {
                        phase: "memory", ..
                    } => {
                        controls
                            .pause_job(lock(&control).as_deref().unwrap())
                            .unwrap();
                    }
                    _ => {}
                },
            )
            .await
            .unwrap();
        assert_eq!(paused.job.state, JobState::Paused);
        assert_eq!(*lock(&calls), [MANIFEST, GLOSSARY, TM_MANIFEST, TM]);
        // Even with the pair due again, the resumed run uses what it saved.
        expire(&wb);
        let done = wb.resume_job(paused.job.id, false, |_| {}).await.unwrap();
        assert_eq!(done.job.state, JobState::Completed);
        assert_eq!(lock(&calls).len(), 4);
        assert!(lock(&sent)[0].contains("- **Rune Kiln** → **룬 가마**"));
    };
    tokio::select! {
        () = serve(model_socket, "200 OK", "application/x-ndjson", model(&sent)) => unreachable!(),
        () = serve(web_socket, "200 OK", "application/json", site(&web_origin, &calls)) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(30), scenario) => result.unwrap(),
    }
}

#[tokio::test]
async fn a_failing_site_never_fails_the_job() {
    let (model_socket, model_origin) = listener().await;
    let (web_socket, web_origin) = listener().await;
    let (_temp, wb) = fixture(model_origin, web_origin).await;
    let sent = Mutex::new(Vec::<String>::new());
    let calls = Mutex::new(Vec::<String>::new());
    let scenario = async {
        let done = start(&wb).await;
        assert_eq!(done.job.state, JobState::Completed);
        assert_eq!(done.stats.translated_entries, 2);
        assert_eq!(*lock(&calls), [MANIFEST]);
        // The run went on with the person's rows alone.
        let glossary = lock(&sent)[0].clone();
        assert!(
            glossary.contains("- **Aether Ward** → **에테르 수호막**"),
            "{glossary}"
        );
        assert!(
            glossary.contains("- **Rune Kiln** → **룬 화로**"),
            "{glossary}"
        );
        // A failed read waits as long as a finished one.
        assert_eq!(start(&wb).await.job.state, JobState::Completed);
        assert_eq!(lock(&calls).len(), 1);
    };
    let down = |first: &str, _: &[u8]| {
        lock(&calls).push(first.to_owned());
        String::new()
    };
    tokio::select! {
        () = serve(model_socket, "200 OK", "application/x-ndjson", model(&sent)) => unreachable!(),
        () = serve(web_socket, "503 Service Unavailable", "application/json", down) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(30), scenario) => result.unwrap(),
    }
}

#[tokio::test]
async fn stopping_during_the_read_stops_the_job_and_leaves_the_pair_due() {
    let (model_socket, model_origin) = listener().await;
    let (web_socket, web_origin) = listener().await;
    let (_temp, wb) = fixture(model_origin, web_origin.clone()).await;
    let sent = Mutex::new(Vec::<String>::new());
    let calls = Mutex::new(Vec::<String>::new());
    let control = Arc::new(Mutex::new(None::<String>));
    let web = {
        let (wb, control) = (wb.clone(), control.clone());
        let mut answer = site(&web_origin, &calls);
        // The run is cancelled while its first read is in flight.
        serve(
            web_socket,
            "200 OK",
            "application/json",
            move |first, body| {
                if let Some(id) = lock(&control).take() {
                    wb.cancel_job(&id).unwrap();
                }
                answer(first, body)
            },
        )
    };
    let scenario = async {
        let slot = control.clone();
        let cancelled = wb
            .start_job(
                "en_us".into(),
                "ko_kr".into(),
                false,
                None,
                None,
                move |event| {
                    if let JobEvent::Started { control_id, .. } = event {
                        *lock(&slot) = Some(control_id.to_owned());
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(cancelled.job.state, JobState::Cancelled);
        assert_eq!(cancelled.job.usage.calls, 0);
        assert_eq!(*lock(&calls), [MANIFEST]);
        // A stopped read is no attempt: the next run reads the pair.
        assert_eq!(start(&wb).await.job.state, JobState::Completed);
        assert_eq!(lock(&calls)[1..], [MANIFEST, GLOSSARY, TM_MANIFEST, TM]);
    };
    tokio::select! {
        () = serve(model_socket, "200 OK", "application/x-ndjson", model(&sent)) => unreachable!(),
        () = web => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(30), scenario) => result.unwrap(),
    }
}

#[tokio::test]
async fn a_silent_site_costs_the_run_its_budget_and_no_more() {
    let (_model, model_origin) = listener().await;
    // Bound but never accepted: every request hangs.
    let (_silent, web_origin) = listener().await;
    let (_temp, wb) = fixture(model_origin, web_origin).await;
    let (worker, runtime) = (wb.clone(), Handle::current());
    let started = Instant::now();
    let result = tokio::task::spawn_blocking(move || {
        let budget = Duration::from_millis(300);
        sync_due(&worker, &en_ko(), &JobControl::new(), &runtime, budget)
    })
    .await
    .unwrap();
    assert!(result.unwrap_err().contains("out of time"));
    assert!(started.elapsed() < Duration::from_secs(5));
    // The attempt counts: the pair waits six hours like after a good read.
    let memory = moru_runtime::open_memory(&wb.0.data).unwrap();
    assert!(memory.get_meta(&synced_meta(&en_ko())).unwrap().is_some());
}

#[tokio::test]
async fn a_glossary_the_store_cannot_read_is_left_as_it_is() {
    let (_model, model_origin) = listener().await;
    let (web, web_origin) = listener().await;
    let (_temp, wb) = fixture(model_origin, web_origin).await;
    let path = GlossaryStore::new(wb.0.data.join("glossaries"))
        .path(&en_ko())
        .unwrap();
    fs::write(&path, r#"{"terms": [{"source": "Aether Ward""#).unwrap();
    let (worker, runtime) = (wb.clone(), Handle::current());
    let result = tokio::task::spawn_blocking(move || {
        sync_due(&worker, &en_ko(), &JobControl::new(), &runtime, BUDGET)
    })
    .await
    .unwrap();
    assert!(result.unwrap_err().contains("left as it is"));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        r#"{"terms": [{"source": "Aether Ward""#
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), web.accept())
            .await
            .is_err(),
        "nothing was read"
    );
}
