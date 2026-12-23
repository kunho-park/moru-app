use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, OnceLock};

use moru_core::archive::{NewMember, write_zip};
use moru_translate::job::Fallback;
use moru_translate::model::fallback::{ChainRole, SwitchCause};
use moru_web_client::DesktopToken;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use url::Url;

use super::fixtures::{Heard, Told, go_on, listen, now, react, run, stats};
use super::*;
use crate::models::Role;
use crate::{Environment, Shell, ToolPickKind};

pub(super) struct FixtureShell {
    pub(super) folder: PathBuf,
    pub(super) told: Told,
}

impl FixtureShell {
    pub(super) fn new(folder: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            folder,
            told: Told::default(),
        })
    }
}

impl Shell for FixtureShell {
    fn pick_folder(&self, purpose: FolderPurpose) -> Result<Option<PathBuf>, String> {
        assert!(matches!(purpose, FolderPurpose::Modpack));
        Ok(Some(self.folder.clone()))
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!()
    }

    fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
        // Only a deletion still asks.
        assert_eq!(title, "작업 삭제", "{message}");
        Ok(true)
    }

    fn open_browser(&self, _: &Url) -> Result<(), String> {
        unreachable!()
    }

    fn open_directory(&self, _: &Path) -> Result<(), String> {
        panic!("completing a job must not open its automatic export")
    }

    fn notify(&self, title: &str, body: &str, _: &str) {
        lock(&self.told).push((title.into(), body.into()));
    }
}

pub(super) async fn listener() -> (TcpListener, Url) {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin = Url::parse(&format!("http://{}", socket.local_addr().unwrap())).unwrap();
    (socket, origin)
}

pub(super) async fn serve(
    listener: TcpListener,
    status: &str,
    content_type: &str,
    mut respond: impl FnMut(&str, &[u8]) -> String,
) {
    loop {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = BufReader::new(&mut socket);
        let mut first = String::new();
        request.read_line(&mut first).await.unwrap();
        let mut length = 0;
        let mut header = String::new();
        loop {
            header.clear();
            assert_ne!(request.read_line(&mut header).await.unwrap(), 0);
            if header == "\r\n" {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        request.read_exact(&mut body).await.unwrap();
        let reply = respond(first.trim_end(), &body);
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    }
}

fn model_reply(first: &str, body: &[u8]) -> String {
    assert_eq!(first, "POST /api/chat HTTP/1.1");
    let request: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(request["model"], "fixture");
    let user = request["messages"][1]["content"].as_str().unwrap();
    // New jobs curate terms first and may ask about them; nothing to decide here.
    let desk = if user.contains("[[ ## candidates ## ]]") {
        Some(json!({"term_rules": []}))
    } else if user.contains("[[ ## questions ## ]]") {
        Some(json!({"answers": {}}))
    } else {
        None
    };
    if let Some(content) = desk {
        return format!(
            "{}\n",
            json!({"model": "fixture", "message": {"role": "assistant", "content": content.to_string()}, "done": true, "done_reason": "stop"})
        );
    }
    let entries = user.split_once("[[ ## entries ## ]]\n").unwrap().1;
    let entries: Value = serde_json::from_str(entries.lines().next().unwrap()).unwrap();
    let translations = if entries == json!({"item.fixture.compass": "Trail Compass"}) {
        json!({"item.fixture.compass": "탐험 나침반"})
    } else {
        assert_eq!(entries, json!({"gui.fixture.map": "Open the map"}));
        json!({"gui.fixture.map": "지도 열기"})
    };
    let content = json!({"translations": translations}).to_string();
    format!(
        "{}\n",
        json!({"model": "fixture", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"})
    )
}

/// Pause every run at its first translation call.
fn pause_on_batch(wb: &Workbench) -> Heard {
    let controls = wb.clone();
    react(wb, move |event| {
        if event["message"]["event"] == "batch_started" {
            controls.pause_job(event["id"].as_str().unwrap()).unwrap();
        }
    })
}

fn sharing(on: bool) -> Order {
    Order {
        share: Some(on),
        ..Order::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_job_stays_private_after_a_restart() {
    restart_private_job(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_stays_private_once_sharing_was_turned_off_even_when_it_is_on_again() {
    restart_private_job(true).await;
}

async fn restart_private_job(withdrawn: bool) {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path().canonicalize().unwrap().join("fixture");
    let mods = pack.join("mods");
    fs::create_dir_all(&mods).unwrap();
    // One name-defining entry and one ordinary entry force two separate model waves.
    let mut members = vec![NewMember {
        name: "assets/fixture/lang/en_us.json",
        data: br#"{"item.fixture.compass":"Trail Compass","gui.fixture.map":"Open the map"}"#,
        deflate: false,
    }];
    if withdrawn {
        // Without a game version this server-side overlay is reportable, but not installable.
        members.push(NewMember {
            name: "data/fixture/advancement/unversioned.json",
            data: br#"{"display":{"title":"Unversioned advancement"}}"#,
            deflate: false,
        });
    }
    fs::write(mods.join("fixture.jar"), write_zip(&members).unwrap()).unwrap();
    let (model, model_origin) = listener().await;
    let (web, web_origin) = listener().await;
    let open = || {
        Workbench::new(
            temp.path().join("data"),
            Environment::Portable {
                fixture: pack.clone(),
                model_origin: Some(model_origin.clone()),
                web_origin: Some(web_origin.clone()),
            },
            FixtureShell::new(pack.clone()),
        )
        .unwrap()
    };
    let calls = Mutex::new(Vec::new());
    let web = serve(web, "403 Forbidden", "application/json", |first, _| {
        lock(&calls).push(first.to_owned());
        "{}".into()
    });
    let scenario = async {
        let id = {
            let wb = open();
            wb.choose_folder().await.unwrap().unwrap();
            let mut settings = Settings {
                translate_model: "ollama/fixture".into(),
                review: Some(moru_translate::ReviewDepth::Off),
                ..Settings::default()
            };
            wb.save_settings(settings.clone()).await.unwrap();
            let heard = pause_on_batch(&wb);
            let paused = run(&wb, sharing(withdrawn)).await;
            assert_eq!(paused.state, JobState::Paused);
            assert_eq!(stats(&heard)["pending_entries"], 1);
            assert_eq!(paused.auto_publish, withdrawn);
            // Off and on again: what was started before stays here.
            settings.auto_upload = false;
            wb.save_settings(settings.clone()).await.unwrap();
            settings.auto_upload = true;
            wb.save_settings(settings).await.unwrap();
            paused.id
        };
        let wb = open();
        // A disposable local account makes reports eligible without touching the keychain.
        *lock(&wb.0.local_account) = Some((
            serde_json::from_value(json!({"name": "fixture"})).unwrap(),
            DesktopToken::new("loopback-fixture").unwrap(),
        ));
        let workspace = wb.workspace_state().await.unwrap();
        assert!(workspace.settings.auto_upload && workspace.settings.report_untranslatable);
        assert_eq!(workspace.jobs.len(), 1);
        assert_eq!(workspace.jobs[0].id, id);
        assert!(!workspace.jobs[0].auto_publish);
        let heard = listen(&wb);
        let done = go_on(&wb, &id, Order::default()).await;
        assert_eq!(done.state, JobState::Completed);
        assert!(!done.auto_publish);
        assert_eq!(stats(&heard)["translated_entries"], 2);
        wb.finish_due(now_ms()).await;
        let after = now(&wb, &id).after.unwrap();
        assert_eq!((after.files.state, after.share.state), ("done", "off"));
        // Reading moru.gg's public terms is the one call the run makes on its
        // own; it carries the language pair and nothing about the pack.
        let terms = "GET /api/glossary/manifest?lang=ko_kr&source=en_us HTTP/1.1";
        assert_eq!(*lock(&calls), [terms], "automatic web calls");
        // What the window asks for later leaves nothing of a private job
        // either: no term proposals, no candidate lookups.
        assert!(!wb.jobs_dir().join(&id).join("term-proposals.json").exists());
        assert!(wb.send_term_proposals().await.unwrap().is_empty());
        let asked = wb.term_candidates(id.clone(), vec!["Fixture".into()]);
        assert!(asked.await.unwrap().is_empty());
        assert_eq!(*lock(&calls), [terms], "term calls of a private job");
        if !withdrawn {
            // Same job, same transport. Only the person's own action reaches the
            // server: it asks which CurseForge files the jars are, then uploads.
            assert!(wb.publish_job(id).await.is_err());
            assert_eq!(
                *lock(&calls),
                [
                    terms,
                    "POST /api/curseforge/fingerprints HTTP/1.1",
                    "POST /api/upload-url HTTP/1.1"
                ]
            );
        }
    };
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", model_reply) => unreachable!(),
        () = web => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(30), scenario) => result.unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn resumed_jobs_use_their_approved_effort_not_todays_preference() {
    use moru_llm::Effort;
    for legacy in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path().canonicalize().unwrap().join("fixture");
        let lang = pack.join("kubejs/assets/fixture/lang");
        fs::create_dir_all(&lang).unwrap();
        fs::write(
            lang.join("en_us.json"),
            br#"{"item.fixture.compass":"Trail Compass","gui.fixture.map":"Open the map"}"#,
        )
        .unwrap();
        let (socket, origin) = listener().await;
        let open = || {
            Workbench::new(
                temp.path().join("data"),
                Environment::Portable {
                    fixture: pack.clone(),
                    model_origin: Some(origin.clone()),
                    web_origin: None,
                },
                FixtureShell::new(pack.clone()),
            )
            .unwrap()
        };
        let sent = Mutex::new(Vec::new());
        let provider = serve(socket, "200 OK", "application/x-ndjson", |path, body| {
            if path == "POST /api/show HTTP/1.1" {
                return json!({"thinking":{"values":["low","high"]}}).to_string();
            }
            let params: Value = serde_json::from_slice(body).unwrap();
            lock(&sent).push(params.get("think").cloned());
            model_reply(path, body)
        });
        let scenario = async {
            let model_id = "ollama/fixture".to_owned();
            let wb = open();
            wb.choose_folder().await.unwrap();
            let chosen = (!legacy).then_some(Effort::Low);
            let mut settings = Settings {
                translate_model: model_id.clone(),
                model_efforts: chosen.map(|e| (model_id.clone(), e)).into_iter().collect(),
                compact_short_batches: !legacy,
                review: Some(moru_translate::ReviewDepth::Off),
                ..Settings::default()
            };
            wb.save_settings(settings.clone()).await.unwrap();
            let heard = pause_on_batch(&wb);
            let paused = run(&wb, Order::default()).await;
            assert_eq!(paused.state, JobState::Paused);
            assert_eq!(stats(&heard)["pending_entries"], 1);
            let id = paused.id;
            if legacy {
                let job = wb.open_job(&id).unwrap();
                let mut older = serde_json::to_value(&job.record).unwrap();
                let options = older["options"].as_object_mut().unwrap();
                options.remove("reasoning_effort");
                options.remove("compact_short_batches");
                crate::write_json(&job.dir.join(moru_translate::job::JOB_FILE), &older).unwrap();
            }
            settings.model_efforts.insert(model_id, Effort::High);
            settings.compact_short_batches = legacy;
            wb.save_settings(settings).await.unwrap();
            drop(wb);
            let reopened = open();
            let heard = listen(&reopened);
            let done = go_on(&reopened, &id, Order::default()).await;
            assert_eq!(done.state, JobState::Completed);
            assert_eq!(done.reasoning_effort, chosen);
            assert_eq!(
                stats(&heard)["usage"]["calls"],
                1,
                "resume didn't repay the first call"
            );
            assert_eq!(
                reopened
                    .open_job(&id)
                    .unwrap()
                    .record
                    .options
                    .compact_short_batches,
                !legacy
            );
            // The first run curates its terms before its batch, at the same effort.
            assert_eq!(*lock(&sent), vec![chosen.map(|e| json!(e)); 3]);
        };
        tokio::select! {
            () = provider => unreachable!(),
            done = tokio::time::timeout(Duration::from_secs(15),scenario) => done.unwrap(),
        }
    }
}

async fn preflight_fixture(root: &Path, origin: Url) -> Workbench {
    preflight_fixture_at(root, "pack", origin).await
}

async fn preflight_fixture_at(root: &Path, folder: &str, origin: Url) -> Workbench {
    let pack = root.canonicalize().unwrap().join(folder);
    let lang = pack.join("kubejs/assets/fixture/lang");
    fs::create_dir_all(&lang).unwrap();
    fs::write(
        lang.join("en_us.json"),
        r#"{"gui.fixture.map":"Open the map"}"#,
    )
    .unwrap();
    let wb = Workbench::new(
        root.join("data"),
        Environment::Portable {
            fixture: pack.clone(),
            model_origin: Some(origin.clone()),
            web_origin: Some(origin),
        },
        FixtureShell::new(pack),
    )
    .unwrap();
    // These runs are about something else: their pair counts as just synced.
    super::preparation::community::mark_synced(&wb, &LangPair::new("en_us", "ko_kr"));
    wb.choose_folder().await.unwrap().unwrap();
    wb.save_settings(Settings {
        translate_model: "ollama/fixture".into(),
        review: Some(moru_translate::ReviewDepth::Off),
        ..Default::default()
    })
    .await
    .unwrap();
    wb
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_while_scanning_resumes_and_a_stale_control_never_stops_the_next_run() {
    let temp = tempfile::tempdir().unwrap();
    let (model, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let token = Arc::new(OnceLock::new());
    let (saved, controls) = (token.clone(), wb.clone());
    let heard = react(&wb, move |event| {
        let message = &event["message"];
        if message["event"] == "job" {
            let control = message["control_id"].as_str().unwrap().to_owned();
            saved.set(control).unwrap();
        } else if message["phase"] == "scan" && message["done"].is_u64() {
            controls.pause_job(saved.get().unwrap()).unwrap();
        }
    });
    let paused = run(&wb, sharing(false)).await;
    assert_eq!(paused.state, JobState::Paused);
    assert!(
        !lock(&heard)
            .iter()
            .any(|event| event["message"]["event"] == "batch_started"),
        "a paused scan sent something"
    );
    let prior = wb.open_job(&paused.id).unwrap();
    let checkpoint = prior.checkpoint.load().unwrap();
    assert!(checkpoint.identity().is_some() && checkpoint.entries.is_empty());
    let controls = wb.clone();
    let heard = react(&wb, move |event| {
        let message = &event["message"];
        if message["event"] == "job" {
            let stale = token.get().unwrap();
            assert_ne!(message["control_id"], stale.as_str());
            assert!(controls.cancel_job(stale).is_err());
        }
    });
    let resume = go_on(&wb, &paused.id, Order::default());
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", model_reply) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(15), resume) => {
            let done = result.unwrap();
            assert_eq!(done.state, JobState::Completed);
            assert_eq!(done.usage.calls, 1);
            assert_eq!(stats(&heard)["translated_entries"], 1);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn new_jobs_take_the_translation_settings_and_keep_a_ceiling_moved_mid_run() {
    use crate::TranslationDefaults;
    use moru_translate::prompt::SpeechLevel;
    let temp = tempfile::tempdir().unwrap();
    let (model, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let mut settings = wb.settings();
    settings.translation = TranslationDefaults {
        max_concurrent: Some(6),
        speech_level: SpeechLevel::Polite,
        no_tm: true,
        ..TranslationDefaults::default()
    };
    wb.save_settings(settings.clone()).await.unwrap();
    settings.translation.max_concurrent = Some(33);
    assert!(wb.save_settings(settings).await.is_err());
    assert_eq!(wb.settings().translation.max_concurrent, Some(6));

    let token = Arc::new(OnceLock::new());
    let (saved, controls) = (token.clone(), wb.clone());
    let _heard = react(&wb, move |event| {
        let message = &event["message"];
        if message["event"] == "job" {
            let control = message["control_id"].as_str().unwrap();
            assert_eq!(message["job"]["max_concurrent"], 6);
            assert!(controls.set_job_concurrency(control, 0).is_err());
            assert!(controls.set_job_concurrency(control, 33).is_err());
            // Moved before the lane starts, then paused: the job keeps it.
            controls.set_job_concurrency(control, 2).unwrap();
            controls.pause_job(control).unwrap();
            saved.set(control.to_owned()).unwrap();
        }
    });
    let paused = run(&wb, Order::default()).await;
    assert_eq!(paused.state, JobState::Paused);
    assert_eq!(paused.max_concurrent, 2);
    assert!(wb.set_job_concurrency(token.get().unwrap(), 3).is_err());
    let options = wb.open_job(&paused.id).unwrap().record.options;
    assert_eq!(
        (options.max_concurrent, options.speech_level, options.no_tm),
        (2, SpeechLevel::Polite, true)
    );

    // Today's settings never reach a paused job.
    let mut settings = wb.settings();
    settings.translation = TranslationDefaults::default();
    wb.save_settings(settings).await.unwrap();
    let _heard = listen(&wb);
    let resume = go_on(&wb, &paused.id, Order::default());
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", model_reply) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(15), resume) => {
            let done = result.unwrap();
            assert_eq!(done.state, JobState::Completed);
            assert_eq!(done.max_concurrent, 2);
            let options = wb.open_job(&done.id).unwrap().record.options;
            assert_eq!((options.speech_level, options.no_tm), (SpeechLevel::Polite, true));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_after_a_pause_wins_before_anything_is_sent() {
    let temp = tempfile::tempdir().unwrap();
    let (_model, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    for phase in ["model", "glossary", "memory"] {
        let controls = wb.clone();
        let heard = react(&wb, move |event| {
            if event["message"]["phase"] == phase {
                let id = event["id"].as_str().unwrap();
                controls.pause_job(id).unwrap();
                controls.cancel_job(id).unwrap();
            }
        });
        let stopped = run(&wb, Order::default()).await;
        assert_eq!(stopped.state, JobState::Cancelled, "{phase}");
        assert_eq!(stopped.usage.calls, 0);
        assert!(stopped.after.is_none());
        assert!(
            !lock(&heard)
                .iter()
                .any(|event| event["message"]["event"] == "batch_started")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_emptied_since_its_check_says_so_and_lets_go_of_the_job() {
    let temp = tempfile::tempdir().unwrap();
    let (_model, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let preview = wb
        .scan_selected("en_us".into(), "ko_kr".into(), |_| {})
        .await
        .unwrap();
    assert_eq!(preview.entries, 1);
    let lang = Path::new(&preview.folder).join("kubejs/assets/fixture/lang/en_us.json");
    fs::remove_file(lang).unwrap();
    let job = run(&wb, sharing(true)).await;
    assert!(
        matches!(
            &job.now,
            Now::Needs {
                what: keeper::Need::Nothing,
                ..
            }
        ),
        "{:?}",
        job.now
    );
    assert_eq!(job.usage.calls, 0);
    // Nothing tries it again, and it can be given up.
    assert!(!wb.run_due(now_ms() + 1_000_000_000).await);
    wb.cancel_job(&job.id).unwrap();
    assert_eq!(now(&wb, &job.id).state, JobState::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_waiting_for_another_scan_stops_without_unlocking_its_cache() {
    let temp = tempfile::tempdir().unwrap();
    let (_model, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let cache_gate = wb.0.scanner.lock().await;
    let (started, waiting) = tokio::sync::oneshot::channel();
    let send = Mutex::new(Some(started));
    let _heard = react(&wb, move |event| {
        if event["message"]["event"] == "job" {
            lock(&send).take().unwrap().send(()).unwrap();
        }
    });
    let worker = wb.clone();
    let running = tokio::spawn(async move { run(&worker, Order::default()).await });
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap();
    let id = wb.job_ids().pop().unwrap();
    wb.cancel_job(&id).unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(3), running)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped.state, JobState::Cancelled);
    drop(cache_gate);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_that_changes_version_while_a_run_prepares_gets_nothing_sent() {
    let temp = tempfile::tempdir().unwrap();
    let (_model, origin) = listener().await;
    let manifest = temp.path().join("pack/manifest.json");
    let metadata = |version: &str| {
        json!({"manifestType":"minecraftModpack","minecraft":{"version":version}}).to_string()
    };
    let wb = preflight_fixture(temp.path(), origin).await;
    fs::write(&manifest, metadata("1.21.1")).unwrap();
    let heard = react(&wb, move |event| {
        if event["message"]["phase"] == "model" {
            fs::write(&manifest, metadata("1.20.1")).unwrap();
        }
    });
    let job = run(&wb, Order::default()).await;
    assert!(
        matches!(
            &job.now,
            Now::Needs {
                what: keeper::Need::Version,
                ..
            }
        ),
        "{:?}",
        job.now
    );
    assert_eq!(job.usage.calls, 0);
    assert!(
        !lock(&heard)
            .iter()
            .any(|event| event["message"]["event"] == "batch_started")
    );
}

/// A 2.0 job of a profile whose version file was beyond it stored none, and
/// this app can read it.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_without_a_stored_version_goes_on_whatever_the_pack_says_now() {
    let temp = tempfile::tempdir().unwrap();
    let (model, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let controls = wb.clone();
    let _heard = react(&wb, move |event| {
        if event["message"]["phase"] == "model" {
            controls.pause_job(event["id"].as_str().unwrap()).unwrap();
        }
    });
    let paused = run(&wb, Order::default()).await;
    let job = wb.open_job(&paused.id).unwrap();
    assert_eq!(job.record.options.minecraft_version, None);
    let manifest =
        json!({"manifestType":"minecraftModpack","minecraft":{"version":"1.21.1"}}).to_string();
    fs::write(temp.path().join("pack/manifest.json"), manifest).unwrap();
    wb.check_job_source(&job).unwrap();
    let _heard = listen(&wb);
    let resume = go_on(&wb, &paused.id, Order::default());
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", model_reply) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(15), resume) => {
            assert_eq!(result.unwrap().state, JobState::Completed);
        }
    }
}

#[tokio::test]
async fn translating_failed_rows_again_keeps_every_slice_that_finished() {
    let temp = tempfile::tempdir().unwrap();
    let (socket, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let job = JobDir::create(
        &wb.jobs_dir(),
        JobRecord {
            id: "retry".into(),
            modpack: path_text(&temp.path().canonicalize().unwrap().join("pack")),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "ollama/fixture".into(),
            // One row per model batch: six rows need two deadline slices.
            options: JobOptions {
                batch_size: 1,
                max_refine: 0,
                ..JobOptions::default()
            },
            state: JobState::Completed,
            pause: None,
            usage: Default::default(),
            created_ms: 1,
            updated_ms: 2,
        },
    )
    .unwrap();
    let entries: Vec<_> = (0..6)
        .map(|n| {
            json!({
                "file": "kubejs/assets/fixture/lang/en_us.json",
                "key": format!("gui.fixture.door{n}"),
                "source_text": format!("Open door {n}"),
                "translated_text": null,
                "status": "failed",
                "errors": ["missing translation for this key"],
            })
        })
        .collect();
    job.write_result(&json!({"job": "retry", "entries": entries}))
        .unwrap();
    let calls = Mutex::new(0);
    let provider = serve(socket, "200 OK", "application/x-ndjson", |path, body| {
        if path == "POST /api/show HTTP/1.1" {
            return "{}".into();
        }
        assert_eq!(path, "POST /api/chat HTTP/1.1");
        *lock(&calls) += 1;
        let request: Value = serde_json::from_slice(body).unwrap();
        let user = request["messages"][1]["content"].as_str().unwrap();
        let entries = user.split_once("[[ ## entries ## ]]\n").unwrap().1;
        let entries: serde_json::Map<String, Value> =
            serde_json::from_str(entries.lines().next().unwrap()).unwrap();
        let translations: serde_json::Map<String, Value> = entries
            .into_iter()
            .map(|(key, source)| {
                let door = source.as_str().unwrap().rsplit(' ').next().unwrap();
                (key, json!(format!("{door}번 문 열기")))
            })
            .collect();
        let content = json!({"translations": translations}).to_string();
        format!(
            "{}\n",
            json!({"model": "fixture", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"})
        )
    });
    let scenario = async {
        let failed = wb
            .review_rows("retry".into(), ReviewFilter::Failed)
            .await
            .unwrap();
        let ids: Vec<_> = failed.into_iter().map(|row| row.id).collect();
        assert_eq!(ids.len(), 6);
        let mut twice = ids.clone();
        twice.push(ids[0].clone());
        let free = SeenPrice::default();
        let refused = wb
            .review_retranslate("retry".into(), twice, free, |_| {})
            .await;
        assert!(refused.unwrap_err().contains("duplicate"));

        // A cancel after the first slice keeps its answers and sends nothing more.
        let control = Mutex::new(None::<String>);
        let progress = Mutex::new(Vec::new());
        let partial = wb
            .review_retranslate("retry".into(), ids.clone(), free, |event| match event {
                RetranslateEvent::Control { control_id } => *lock(&control) = Some(control_id),
                RetranslateEvent::Progress { done, total } => {
                    lock(&progress).push((done, total));
                    if done == 4 {
                        wb.cancel_job(lock(&control).as_deref().unwrap()).unwrap();
                    }
                }
                RetranslateEvent::ModelSwitched(switch) => {
                    unreachable!("a chain of one model moved: {switch:?}")
                }
            })
            .await
            .unwrap();
        assert_eq!(*lock(&progress), [(0, 6), (4, 6), (6, 6)]);
        assert_eq!(*lock(&calls), 4);
        assert_eq!(partial.changes.len(), 4);
        let unsent: Vec<_> = partial.failures.iter().map(|failure| &failure.id).collect();
        assert_eq!(unsent, ids[4..].iter().collect::<Vec<_>>());
        assert!(
            partial
                .failures
                .iter()
                .all(|failure| failure.errors == ["Model request was cancelled"])
        );

        let preview = wb
            .review_retranslate("retry".into(), ids.clone(), free, |_| {})
            .await
            .unwrap();
        assert_eq!(*lock(&calls), 10);
        assert!(preview.failures.is_empty(), "{:?}", preview.failures);
        let answered: Vec<_> = preview.changes.iter().map(|change| &change.id).collect();
        assert_eq!(answered, ids.iter().collect::<Vec<_>>());
        assert_eq!(preview.changes[5].after, "5번 문 열기");
        let saved = wb
            .review_commit("retry".into(), preview, ids)
            .await
            .unwrap();
        assert_eq!(saved.rows, 6);
        assert!(
            wb.review_rows("retry".into(), ReviewFilter::Failed)
                .await
                .unwrap()
                .is_empty()
        );
    };
    tokio::select! {
        () = provider => unreachable!(),
        done = tokio::time::timeout(Duration::from_secs(15), scenario) => done.unwrap(),
    }
}

#[tokio::test]
async fn a_spent_quota_sends_no_further_retry_slices() {
    let temp = tempfile::tempdir().unwrap();
    let (socket, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let job = JobDir::create(
        &wb.jobs_dir(),
        JobRecord {
            id: "quota".into(),
            modpack: path_text(&temp.path().canonicalize().unwrap().join("pack")),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "ollama/fixture".into(),
            // One row per model batch: six rows need two slices.
            options: JobOptions {
                batch_size: 1,
                max_refine: 0,
                ..JobOptions::default()
            },
            state: JobState::Completed,
            pause: None,
            usage: Default::default(),
            created_ms: 1,
            updated_ms: 2,
        },
    )
    .unwrap();
    let entries: Vec<_> = (0..6)
        .map(|n| {
            json!({
                "file": "kubejs/assets/fixture/lang/en_us.json",
                "key": format!("gui.fixture.door{n}"),
                "source_text": format!("Open door {n}"),
                "translated_text": null,
                "status": "failed",
                "errors": ["missing translation for this key"],
            })
        })
        .collect();
    job.write_result(&json!({"job": "quota", "entries": entries}))
        .unwrap();
    let calls = Mutex::new(0);
    let provider = serve(socket, "200 OK", "application/x-ndjson", |path, _| {
        if path == "POST /api/show HTTP/1.1" {
            return "{}".into();
        }
        *lock(&calls) += 1;
        format!("{}\n", json!({"error": "insufficient_quota"}))
    });
    let scenario = async {
        let ids: Vec<_> = wb
            .review_rows("quota".into(), ReviewFilter::Failed)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.id)
            .collect();
        let progress = Mutex::new(Vec::new());
        let preview = wb
            .review_retranslate("quota".into(), ids.clone(), SeenPrice::default(), |event| {
                if let RetranslateEvent::Progress { done, total } = event {
                    lock(&progress).push((done, total));
                }
            })
            .await
            .unwrap();
        // The first slice stops at its first request; the second is never sent.
        assert_eq!(*lock(&calls), 1);
        assert_eq!(*lock(&progress), [(0, 6), (4, 6), (6, 6)]);
        assert!(preview.changes.is_empty());
        let failed: Vec<_> = preview.failures.iter().map(|failure| &failure.id).collect();
        assert_eq!(failed, ids.iter().collect::<Vec<_>>());
        let reason = &preview.failures[0].errors;
        assert!(
            reason[0].starts_with("Model credit exhausted"),
            "{reason:?}"
        );
        assert!(
            preview
                .failures
                .iter()
                .all(|failure| &failure.errors == reason)
        );
    };
    tokio::select! {
        () = provider => unreachable!(),
        done = tokio::time::timeout(Duration::from_secs(15), scenario) => done.unwrap(),
    }
}

/// A completed job on `model`, started with `fallbacks`, whose six door
/// rows failed; one row per model batch.
fn failed_doors(wb: &Workbench, root: &Path, id: &str, model: &str, fallbacks: &[&str]) {
    let job = JobDir::create(
        &wb.jobs_dir(),
        JobRecord {
            id: id.into(),
            modpack: path_text(&root.canonicalize().unwrap().join("pack")),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: model.into(),
            options: JobOptions {
                batch_size: 1,
                max_refine: 0,
                fallbacks: fallbacks
                    .iter()
                    .map(|model| Fallback {
                        model: (*model).into(),
                        effort: None,
                    })
                    .collect(),
                ..JobOptions::default()
            },
            state: JobState::Completed,
            pause: None,
            usage: Default::default(),
            created_ms: 1,
            updated_ms: 2,
        },
    )
    .unwrap();
    let entries: Vec<_> = (0..6)
        .map(|n| {
            json!({
                "file": "kubejs/assets/fixture/lang/en_us.json",
                "key": format!("gui.fixture.door{n}"),
                "source_text": format!("Open door {n}"),
                "translated_text": null,
                "status": "failed",
                "errors": ["missing translation for this key"],
            })
        })
        .collect();
    job.write_result(&json!({"job": id, "entries": entries}))
        .unwrap();
}

/// The model a one-door batch went to, and the door's key and source.
fn door_batch(body: &[u8]) -> (String, String, String) {
    let request: Value = serde_json::from_slice(body).unwrap();
    let user = request["messages"][1]["content"].as_str().unwrap();
    let entries = user.split_once("[[ ## entries ## ]]\n").unwrap().1;
    let entries: serde_json::Map<String, Value> =
        serde_json::from_str(entries.lines().next().unwrap()).unwrap();
    let (key, source) = entries.into_iter().next().unwrap();
    let model = request["model"].as_str().unwrap().to_owned();
    (model, key, source.as_str().unwrap().to_owned())
}

/// The answer translating that door, or the error the provider gives.
fn door_reply(key: &str, source: &str, error: Option<&str>) -> String {
    if let Some(error) = error {
        return format!("{}\n", json!({ "error": error }));
    }
    let door = source.rsplit(' ').next().unwrap();
    let content = json!({"translations": {key: format!("{door}번 문 열기")}}).to_string();
    format!(
        "{}\n",
        json!({"model": "fixture", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"})
    )
}

/// Retranslates `id`'s failed rows; the progress and the moves, as read.
async fn retranslate_failed(
    wb: &Workbench,
    id: &str,
) -> (ReviewPreview, Vec<String>, Vec<ModelSwitch>) {
    let ids: Vec<_> = wb
        .review_rows(id.into(), ReviewFilter::Failed)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    let (events, switches) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let preview = wb
        .review_retranslate(id.into(), ids, SeenPrice::default(), |event| match event {
            RetranslateEvent::Control { .. } => {}
            RetranslateEvent::Progress { done, total } => {
                lock(&events).push(format!("{done}/{total}"));
            }
            RetranslateEvent::ModelSwitched(switch) => {
                lock(&events).push(format!("→ {}", switch.to));
                lock(&switches).push(switch);
            }
        })
        .await
        .unwrap();
    (
        preview,
        events.into_inner().unwrap(),
        switches.into_inner().unwrap(),
    )
}

#[tokio::test]
async fn a_retranslation_out_of_quota_hands_the_rest_to_the_review_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let (socket, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    let mut settings = wb.settings();
    settings.review_model = "ollama/reviewer".into();
    settings
        .fallbacks
        .insert(Role::ReviewModel, vec!["ollama/standby".into()]);
    wb.save_settings(settings).await.unwrap();
    failed_doors(&wb, temp.path(), "quota", "ollama/fixture", &[]);
    let calls = Mutex::new(Vec::new());
    let provider = serve(socket, "200 OK", "application/x-ndjson", |path, body| {
        if path == "POST /api/show HTTP/1.1" {
            return "{}".into();
        }
        let (model, key, source) = door_batch(body);
        lock(&calls).push(format!("{model} {key}"));
        let spent = (model == "reviewer").then_some("insufficient_quota");
        door_reply(&key, &source, spent)
    });
    let scenario = async {
        let (preview, events, switches) = retranslate_failed(&wb, "quota").await;
        assert!(preview.failures.is_empty(), "{:?}", preview.failures);
        assert_eq!(preview.changes.len(), 6);
        assert_eq!(preview.changes[5].after, "5번 문 열기");
        // The spent model is asked once; its fallback takes that call and
        // every one after it, and the move shows with the slice it came in.
        let calls = lock(&calls).clone();
        assert_eq!(
            calls[..2],
            ["reviewer gui.fixture.door0", "standby gui.fixture.door0"]
        );
        assert!(calls[2..].iter().all(|call| call.starts_with("standby ")));
        assert_eq!(calls.len(), 7);
        assert_eq!(events, ["0/6", "→ ollama/standby", "4/6", "6/6"]);
        assert_eq!(
            switches,
            [ModelSwitch {
                role: ChainRole::Review,
                from: "ollama/reviewer".into(),
                to: "ollama/standby".into(),
                cause: SwitchCause::Quota,
            }]
        );
    };
    tokio::select! {
        () = provider => unreachable!(),
        done = tokio::time::timeout(Duration::from_secs(15), scenario) => done.unwrap(),
    }
}

#[tokio::test]
async fn without_a_review_model_the_jobs_own_chain_moves_on_quota_never_on_a_refusal() {
    const REFUSED: &str = "Your request was flagged by moderation (content_policy_violation)";
    let temp = tempfile::tempdir().unwrap();
    let (socket, origin) = listener().await;
    let wb = preflight_fixture(temp.path(), origin).await;
    failed_doors(
        &wb,
        temp.path(),
        "own",
        "ollama/fixture",
        &["ollama/standby"],
    );
    let calls = Mutex::new(Vec::new());
    let provider = serve(socket, "200 OK", "application/x-ndjson", |path, body| {
        if path == "POST /api/show HTTP/1.1" {
            return "{}".into();
        }
        let (model, key, source) = door_batch(body);
        lock(&calls).push(format!("{model} {key}"));
        // The job's model refuses one door's text, then runs out of quota.
        let error = match (model.as_str(), key.as_str()) {
            ("fixture", "gui.fixture.door1") => Some(REFUSED),
            ("fixture", "gui.fixture.door3") => Some("insufficient_quota"),
            _ => None,
        };
        door_reply(&key, &source, error)
    });
    let scenario = async {
        let (preview, events, switches) = retranslate_failed(&wb, "own").await;
        // The refusal fails its row alone and moves nothing.
        assert_eq!(preview.failures.len(), 1);
        assert_eq!(preview.failures[0].id.key, "gui.fixture.door1");
        assert!(preview.failures[0].errors[0].contains(REFUSED));
        assert_eq!(preview.changes.len(), 5);
        assert_eq!(
            *lock(&calls),
            [
                "fixture gui.fixture.door0",
                "fixture gui.fixture.door1",
                "fixture gui.fixture.door2",
                "fixture gui.fixture.door3",
                "standby gui.fixture.door3",
                "standby gui.fixture.door4",
                "standby gui.fixture.door5",
            ]
        );
        assert_eq!(events, ["0/6", "→ ollama/standby", "4/6", "6/6"]);
        assert_eq!(
            switches,
            [ModelSwitch {
                role: ChainRole::Translate,
                from: "ollama/fixture".into(),
                to: "ollama/standby".into(),
                cause: SwitchCause::Quota,
            }]
        );
    };
    tokio::select! {
        () = provider => unreachable!(),
        done = tokio::time::timeout(Duration::from_secs(15), scenario) => done.unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_without_a_name_is_shared_only_once_the_person_names_it() {
    let temp = tempfile::tempdir().unwrap();
    let (model, model_origin) = listener().await;
    let folder = "AppData/Roaming/.minecraft";
    let wb = preflight_fixture_at(temp.path(), folder, model_origin).await;
    let selected = wb.selected_instance().await.unwrap().unwrap();
    assert!(selected.name.is_none());
    let scenario = async {
        let done = run(&wb, sharing(true)).await;
        assert_eq!(done.state, JobState::Completed);
        assert!(done.auto_publish);
        wb.finish_due(now_ms()).await;
        let share = now(&wb, &done.id).after.unwrap().share;
        assert_eq!(
            (share.state, share.hold),
            ("waiting", Some(after::Hold::Name))
        );
        // Waiting longer names nothing.
        wb.finish_due(now_ms() + 1_000_000_000).await;
        assert!(now(&wb, &done.id).publication.is_none());
        wb.rename_job(done.id.clone(), "우리 서버 팩".into())
            .await
            .unwrap();
        let share = now(&wb, &done.id).after.unwrap().share;
        assert_eq!((share.state, share.hold), ("waiting", None));
    };
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", model_reply) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(15), scenario) => result.unwrap(),
    }
}

/// Answers every lane with each source line marked as translated, placeholders intact.
fn echo_reply(first: &str, body: &[u8]) -> String {
    assert_eq!(first, "POST /api/chat HTTP/1.1");
    let request: Value = serde_json::from_slice(body).unwrap();
    let user = request["messages"][1]["content"].as_str().unwrap();
    let content = if user.contains("[[ ## candidates ## ]]") {
        json!({"term_rules": []})
    } else if user.contains("[[ ## questions ## ]]") {
        json!({"answers": {}})
    } else {
        let entries = user.split_once("[[ ## entries ## ]]\n").unwrap().1;
        let entries: serde_json::Map<String, Value> =
            serde_json::from_str(entries.lines().next().unwrap()).unwrap();
        let translations: serde_json::Map<String, Value> = entries
            .into_iter()
            .map(|(key, source)| (key, format!("번역 {}", source.as_str().unwrap()).into()))
            .collect();
        json!({"translations": translations})
    };
    format!(
        "{}\n",
        json!({"model": "fixture", "message": {"role": "assistant", "content": content.to_string()}, "done": true, "done_reason": "stop"})
    )
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_bundled_tutorial_translates_and_saves_its_export() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // Shipped beside the app, outside every launcher, as setup offers it.
    let example = root.join("moru 2").join("tutorial");
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/tutorial"),
        &example,
    );
    let (model, origin) = listener().await;
    let wb = Workbench::new(
        root.join("data"),
        Environment::Portable {
            fixture: example.clone(),
            model_origin: Some(origin),
            web_origin: None,
        },
        FixtureShell::new(example),
    )
    .unwrap();
    super::preparation::community::mark_synced(&wb, &LangPair::new("en_us", "ko_kr"));
    wb.save_settings(Settings {
        translate_model: "ollama/fixture".into(),
        review: Some(moru_translate::ReviewDepth::Off),
        ..Default::default()
    })
    .await
    .unwrap();
    wb.choose_example().await.unwrap();
    wb.scan_selected("en_us".into(), "ko_kr".into(), |_| {})
        .await
        .unwrap();
    let scenario = async {
        let done = run(&wb, Order::default()).await;
        assert_eq!(done.state, JobState::Completed);
        wb.finish_due(now_ms()).await;
        let after = now(&wb, &done.id).after.unwrap();
        // It is no pack of the person's: it goes nowhere.
        assert_eq!(
            (after.files.state, after.place.state, after.share.state),
            ("done", "off", "off")
        );
        let export = wb.export_manifest(done.id).await.unwrap().unwrap();
        assert!(
            export.files.iter().any(|file| file.ends_with(".zip")),
            "{:?}",
            export.files
        );
    };
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", echo_reply) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(30), scenario) => result.unwrap(),
    }
}
