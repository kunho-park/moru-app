use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use moru_llm::auth::secret::MemoryBackend;
use moru_translate::JobRecord;
use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc as async_mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::*;
use crate::{FolderPurpose, Shell, ToolPickKind};

const LIMIT: Duration = Duration::from_secs(5);

struct TestShell {
    prompts: async_mpsc::UnboundedSender<String>,
    choices: Mutex<mpsc::Receiver<bool>>,
    tabs: async_mpsc::UnboundedSender<Url>,
}

impl Shell for TestShell {
    fn pick_folder(&self, _: FolderPurpose) -> Result<Option<PathBuf>, String> {
        unreachable!("A web command does not pick a folder");
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!("A web command does not pick a tool path");
    }

    fn confirm(&self, title: &str, _: &str) -> Result<bool, String> {
        self.prompts.send(title.to_owned()).map_err(detail)?;
        lock(&self.choices).recv_timeout(LIMIT).map_err(detail)
    }

    fn open_browser(&self, url: &Url) -> Result<(), String> {
        self.tabs
            .send(url.clone())
            .map_err(|_| "Test browser is closed.".into())
    }
}

struct Fixture {
    _temp: TempDir,
    wb: Workbench,
    pack: PathBuf,
    prompts: async_mpsc::UnboundedReceiver<String>,
    choices: mpsc::Sender<bool>,
    tabs: async_mpsc::UnboundedReceiver<Url>,
}

impl Fixture {
    fn new(portable_origin: Option<Url>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let pack = root.join("fixture");
        fs::create_dir(&pack).unwrap();
        let (pending, prompts) = async_mpsc::unbounded_channel();
        let (tabs, opened) = async_mpsc::unbounded_channel();
        let (choices, decision) = mpsc::channel();
        let shell = Arc::new(TestShell {
            prompts: pending,
            choices: Mutex::new(decision),
            tabs,
        });
        let environment = match portable_origin {
            Some(web_origin) => Environment::Portable {
                fixture: pack.clone(),
                web_origin: Some(web_origin),
                model_origin: None,
            },
            None => Environment::Native {
                example: root.join("example"),
            },
        };
        let wb = Workbench::new(root.join("data"), environment, shell).unwrap();
        Self {
            _temp: temp,
            wb,
            pack,
            prompts,
            choices,
            tabs: opened,
        }
    }

    async fn prompt(&mut self, title: &str) {
        assert_eq!(
            timeout(LIMIT, self.prompts.recv())
                .await
                .unwrap()
                .as_deref(),
            Some(title)
        );
    }

    async fn accept(&mut self, title: &str) {
        self.prompt(title).await;
        self.choices.send(true).unwrap();
    }

    async fn opened(&mut self) -> Url {
        timeout(LIMIT, self.tabs.recv()).await.unwrap().unwrap()
    }

    fn begin(&self, id: Uuid) -> JoinHandle<Result<Option<Account>, String>> {
        let wb = self.wb.clone();
        tokio::spawn(async move { wb.login_web(id.to_string()).await })
    }

    fn job(&self) -> JobDir {
        JobDir::create(
            &self.wb.jobs_dir(),
            JobRecord {
                id: "fixture-job".into(),
                modpack: self.pack.to_str().unwrap().into(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: "mock/fixture".into(),
                options: Default::default(),
                state: JobState::Completed,
                pause: None,
                usage: Default::default(),
                created_ms: 0,
                updated_ms: 0,
            },
        )
        .unwrap()
    }
}

async fn resolved(result: JoinHandle<Result<Option<Account>, String>>) -> Option<Account> {
    timeout(LIMIT, result).await.unwrap().unwrap().unwrap()
}

fn browser_port(url: &Url) -> u16 {
    assert_eq!(url.path(), "/auth/desktop-login");
    let (key, value) = url.query_pairs().next().unwrap();
    assert_eq!(key, "port");
    value.parse().unwrap()
}

async fn approve_in_browser(api: &TcpListener, port: u16, name: &str) {
    let browser = async {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        let request = format!(
            "GET /callback?token=fixture-bearer&name=Unverified HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"));
    };
    let service = async {
        let (mut stream, _) = api.accept().await.unwrap();
        let mut request = String::new();
        let mut lines = tokio::io::BufReader::new(&mut stream);
        while !request.ends_with("\r\n\r\n") {
            assert_ne!(lines.read_line(&mut request).await.unwrap(), 0);
        }
        assert!(request.starts_with("GET /api/me HTTP/1.1\r\n"));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("\r\nauthorization: bearer fixture-bearer\r\n")
        );
        let body = json!({
            "id": "fixture",
            "name": name,
            "bio": null,
            "avatar": null,
            "isAdmin": false,
            "contributionScore": 0,
            "discordDmOptIn": false,
        });
        let body = body.to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    };
    timeout(LIMIT, async { tokio::join!(browser, service) })
        .await
        .unwrap();
}

#[tokio::test]
async fn cancel_before_ipc_registration_does_not_open_a_browser() {
    let origin = Url::parse("http://127.0.0.1:9").unwrap();
    let mut fixture = Fixture::new(Some(origin));
    let early = Uuid::new_v4().to_string();
    fixture.wb.cancel_web_login(early.clone()).await.unwrap();
    assert!(fixture.wb.login_web(early).await.unwrap().is_none());
    assert!(fixture.prompts.try_recv().is_err());

    assert!(fixture.wb.cached_account().unwrap().is_none());
}

#[tokio::test]
async fn native_sign_in_opens_the_canonical_site_not_a_qa_service() {
    let mut fixture = Fixture::new(None);
    let id = Uuid::new_v4();
    let login = fixture.begin(id);
    // The fixture only captures the URL; it never contacts this site.
    let url = fixture.opened().await;
    assert_eq!(url.origin().ascii_serialization(), SITE);
    assert!(browser_port(&url) >= 1024);
    fixture.wb.cancel_web_login(id.to_string()).await.unwrap();
    assert!(resolved(login).await.is_none());
}

#[tokio::test]
async fn stale_callback_and_native_confirmation_cannot_affect_the_replacement_attempt() {
    let api = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin = Url::parse(&format!("http://{}", api.local_addr().unwrap())).unwrap();
    let mut fixture = Fixture::new(Some(origin.clone()));

    let old = Uuid::new_v4();
    let waiting = fixture.begin(old);
    let url = fixture.opened().await;
    assert_eq!(url.origin(), origin.origin());
    let old_port = browser_port(&url);
    fixture.wb.cancel_web_login(old.to_string()).await.unwrap();

    let verifying = Uuid::new_v4();
    let waiting_for_confirmation = fixture.begin(verifying);
    let next_port = browser_port(&fixture.opened().await);
    assert!(resolved(waiting).await.is_none());
    assert_ne!(old_port, next_port);
    assert!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, old_port))
            .await
            .is_err()
    );
    fixture.wb.cancel_web_login(old.to_string()).await.unwrap();

    approve_in_browser(&api, next_port, "Do not commit").await;
    fixture.prompt("계정 확인").await;
    fixture
        .wb
        .cancel_web_login(verifying.to_string())
        .await
        .unwrap();
    assert!(resolved(waiting_for_confirmation).await.is_none());
    // The old blocking platform prompt can still return after this retry starts.
    let replacement = fixture.begin(Uuid::new_v4());
    fixture.choices.send(true).unwrap();
    let replacement_port = browser_port(&fixture.opened().await);
    assert!(fixture.wb.cached_account().unwrap().is_none());
    approve_in_browser(&api, replacement_port, "Verified replacement").await;
    fixture.accept("계정 확인").await;
    assert_eq!(
        resolved(replacement).await.unwrap().name,
        "Verified replacement"
    );
    assert_eq!(
        fixture.wb.cached_account().unwrap().unwrap().name,
        "Verified replacement"
    );
    assert!(!fixture.wb.0.data.join(ACCOUNT_CACHE).exists());

    let wb = fixture.wb.clone();
    let logout = tokio::spawn(async move { wb.logout_web().await });
    timeout(LIMIT, logout).await.unwrap().unwrap().unwrap();
    assert!(fixture.wb.cached_account().unwrap().is_none());
    assert!(fixture.wb.web_token().await.unwrap().is_none());
}

struct HookedSecrets<'a> {
    memory: &'a MemoryBackend,
    after_access: &'a (dyn Fn() + Sync),
}

impl SecretBackend for HookedSecrets<'_> {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let value = self.memory.get(key)?;
        (self.after_access)();
        Ok(value)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.memory.set(key, value)?;
        (self.after_access)();
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.memory.delete(key)
    }
}

#[test]
fn native_credentials_ignore_legacy_scope_and_cannot_be_committed_or_read_after_invalidation() {
    let fixture = Fixture::new(None);
    let wb = &fixture.wb;
    let secrets = MemoryBackend::default();
    let legacy_key = keychain_entry("web-token");
    secrets.set(&legacy_key, "qa-fixture").unwrap();
    write_json(
        &wb.0.data.join("account.json"),
        &Account {
            name: "Legacy QA".into(),
        },
    )
    .unwrap();
    assert_eq!(wb.web_origin(), Some("https://moru.gg"));
    assert!(wb.cached_account().unwrap().is_none());
    assert!(wb.native_token(&secrets).unwrap().is_none());

    let first = wb.0.web_login.start(Uuid::new_v4()).unwrap().unwrap();
    let verified = DesktopToken::new("live-fixture").unwrap();
    wb.store_native_account(
        first.id,
        &first.cancel,
        Account {
            name: "Verified".into(),
        },
        &verified,
        &secrets,
    )
    .unwrap()
    .unwrap();
    let entry = wb.native_account().unwrap().unwrap().keychain_entry();
    drop(first);

    let later = wb.0.web_login.start(Uuid::new_v4()).unwrap().unwrap();
    let cancelled = DesktopToken::new("cancelled-fixture").unwrap();
    let during_keychain_write = || wb.0.web_login.cancel(later.id);
    let hooked = HookedSecrets {
        memory: &secrets,
        after_access: &during_keychain_write,
    };
    assert!(
        wb.store_native_account(
            later.id,
            &later.cancel,
            Account {
                name: "Stale".into()
            },
            &cancelled,
            &hooked
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(wb.cached_account().unwrap().unwrap().name, "Verified");
    assert_eq!(
        wb.native_token(&secrets).unwrap().unwrap().expose_secret(),
        "live-fixture"
    );

    let during_keychain_read = || wb.forget_web_account(&secrets).unwrap();
    let hooked = HookedSecrets {
        memory: &secrets,
        after_access: &during_keychain_read,
    };
    assert!(wb.native_token(&hooked).is_err());
    assert!(wb.cached_account().unwrap().is_none());
    assert!(secrets.get(&entry).unwrap().is_none());
    assert_eq!(
        secrets.get(&legacy_key).unwrap().as_deref(),
        Some("qa-fixture")
    );
}

#[tokio::test]
async fn publication_receipts_and_pending_attempts_are_scoped_and_do_not_reupload() {
    let mut fixture = Fixture::new(Some(Url::parse("http://127.0.0.1:9").unwrap()));
    let job = fixture.job();
    let marker = job.dir.join(PENDING_RECEIPT);
    let receipt = job.dir.join("publication.json");
    write_json(
        &receipt,
        &json!({"url": "http://127.0.0.1:4194/ko/pack/fixture", "pack_id": "fixture"}),
    )
    .unwrap();
    write_json(&marker, &SITE).unwrap();
    assert!(fixture.wb.receipt(&job).unwrap().is_none());
    assert!(!fixture.wb.publication_pending(&job).unwrap());

    let cancel = CancellationToken::new();
    cancel.cancel();
    let web = fixture.wb.web_client(None).unwrap();
    assert!(
        fixture
            .wb
            .publish_new(&job, PackMetadata::default(), &web, &cancel, None)
            .await
            .is_err()
    );
    assert!(!fixture.wb.publication_pending(&job).unwrap());

    write_json(&marker, &fixture.wb.web_origin().unwrap()).unwrap();
    assert!(fixture.wb.publication_pending(&job).unwrap());
    assert_eq!(
        fixture
            .wb
            .publish_job(job.record.id.clone())
            .await
            .err()
            .unwrap(),
        PUBLISH_UNCERTAIN
    );
    assert!(fixture.prompts.try_recv().is_err());
    let wb = fixture.wb.clone();
    let id = job.record.id.clone();
    let check = tokio::spawn(async move { wb.open_pack(id).await });
    assert_eq!(
        fixture.opened().await.as_str(),
        "http://127.0.0.1:9/ko/modpacks"
    );
    check.await.unwrap().unwrap();

    let facts = PublicationFacts {
        excluded_source_files: Some(16),
        withheld_rows: Some(3),
        review_revision: Some(0),
        anonymous: Some(true),
        mods: Some(ModShareOutcome {
            shared: 2,
            skipped: 1,
            failed: 0,
            unknown: 0,
        }),
    };
    let saved = fixture
        .wb
        .validate_receipt("fixture".into(), "https://moru.gg/ko/pack/fixture", facts)
        .unwrap();
    // A valid 0.1.3 receipt has no local facts. Its presence still prevents
    // a second registration, including when its marker survived.
    write_json(&receipt, &json!({"pack_id": "fixture", "url": saved.url})).unwrap();
    let legacy = fixture.wb.publish_job(job.record.id.clone()).await.unwrap();
    assert_eq!(legacy.url, saved.url);
    assert_eq!(legacy.facts.excluded_source_files, None);
    assert_eq!(legacy.facts.withheld_rows, None);
    assert!(!legacy.changed);

    // Unchanged since publication: the receipt is reused without a prompt.
    write_json(&receipt, &saved).unwrap();
    assert!(!fixture.wb.publication_pending(&job).unwrap());
    let reopened = fixture.wb.publish_job(job.record.id).await.unwrap();
    assert_eq!(reopened.url, saved.url);
    assert_eq!(reopened.facts.excluded_source_files, Some(16));
    assert_eq!(reopened.facts.withheld_rows, Some(3));
    assert!(!reopened.changed);
    assert!(fixture.prompts.try_recv().is_err());
}

/// The moru web service as the publication flow sees it: upload slots for
/// every requested file, accepted PUTs, and registrations answered with
/// `fixture-pack`. Each registration body is handed to `registrations`.
async fn serve_site(
    api: TcpListener,
    origin: Url,
    registrations: async_mpsc::UnboundedSender<serde_json::Value>,
) {
    serve_site_with_batches(api, origin, registrations, None).await;
}

/// A mod batch registration and how the site answers it: a reply body, or
/// `None` to close the connection without one.
type Batch = (
    serde_json::Value,
    tokio::sync::oneshot::Sender<Option<String>>,
);

/// [`serve_site`], handing each mod batch to `batches` and answering it as
/// the test says, which holds the batch until then.
async fn serve_site_with_batches(
    api: TcpListener,
    origin: Url,
    registrations: async_mpsc::UnboundedSender<serde_json::Value>,
    batches: Option<async_mpsc::UnboundedSender<Batch>>,
) {
    loop {
        let (mut stream, _) = api.accept().await.unwrap();
        let (request, body) = {
            let mut reader = tokio::io::BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).await.unwrap();
            let mut length = 0;
            loop {
                let mut header = String::new();
                assert_ne!(reader.read_line(&mut header).await.unwrap(), 0);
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
            reader.read_exact(&mut body).await.unwrap();
            (request, body)
        };
        let (status, reply) = if request.starts_with("POST /api/upload-url ") {
            let files: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let uploads: Vec<_> = files["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|file| {
                    let kind = file["kind"].as_str().unwrap();
                    let name = if kind == "moru_lock" {
                        "moru.lock".to_owned()
                    } else {
                        format!("{kind}.zip")
                    };
                    // Each upload group has its own prefix, as the site gives.
                    let prefix = match file["group"].as_str() {
                        Some(group) => format!(
                            "{:08x}-0000-4000-8000-000000000000",
                            group.parse::<u32>().unwrap()
                        ),
                        None => "11111111-1111-4111-8111-111111111111".to_owned(),
                    };
                    let key = format!("translations/{prefix}/{name}");
                    let mut slot = json!({"kind": kind, "url": format!("{origin}fake-r2/{key}"), "object_key": key});
                    if !file["group"].is_null() {
                        slot["group"] = file["group"].clone();
                    }
                    slot
                })
                .collect();
            ("200 OK", json!({ "uploads": uploads }).to_string())
        } else if request.starts_with("PUT /fake-r2/") {
            ("200 OK", String::new())
        } else if request.starts_with("POST /api/translations ") {
            // A test that does not read registrations may have let go.
            let _ = registrations.send(serde_json::from_slice(&body).unwrap());
            let receipt =
                json!({"pack_id": "fixture-pack", "url": format!("{origin}ko/pack/fixture-pack")});
            ("201 Created", receipt.to_string())
        } else if request.starts_with("POST /api/translations/batch ")
            && let Some(batches) = &batches
        {
            let (answer, answered) = tokio::sync::oneshot::channel();
            batches
                .send((serde_json::from_slice(&body).unwrap(), answer))
                .unwrap();
            match answered.await.unwrap() {
                Some(reply) => ("201 Created", reply),
                // The registration arrived; its answer never leaves.
                None => continue,
            }
        } else {
            panic!("unexpected request: {request}");
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }
}

/// A signed-in job whose one translated mod jar the CurseForge app named, and
/// a site that holds that jar's batch registration until the test answers.
async fn sharing_fixture() -> (
    Fixture,
    JobDir,
    async_mpsc::UnboundedReceiver<Batch>,
    JoinHandle<()>,
) {
    let api = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin = Url::parse(&format!("http://{}", api.local_addr().unwrap())).unwrap();
    let fixture = Fixture::new(Some(origin.clone()));
    let (sent, _registrations) = async_mpsc::unbounded_channel();
    let (held, batches) = async_mpsc::unbounded_channel();
    let site = tokio::spawn(serve_site_with_batches(api, origin, sent, Some(held)));
    let lang = br#"{"item.fixture.gate":"Gate"}"#;
    let jar = moru_core::archive::write_zip(&[moru_core::archive::NewMember {
        name: "assets/fixture/lang/en_us.json",
        data: lang,
        deflate: false,
    }])
    .unwrap();
    fs::create_dir_all(fixture.pack.join("mods")).unwrap();
    fs::write(fixture.pack.join("mods/fixture.jar"), jar).unwrap();
    fs::write(
        fixture.pack.join("minecraftinstance.json"),
        json!({"name": "Fixture", "gameVersion": "1.20.1", "installedAddons": [
            {"addonID": 4242, "fileNameOnDisk": "fixture.jar", "installedFile": {"id": 4343}}
        ]})
        .to_string(),
    )
    .unwrap();
    let mut job = fixture.job();
    job.record.options.minecraft_version = Some("1.20.1".into());
    job.save().unwrap();
    job.write_result(&json!({
        "job": job.record.id,
        "entries": [{"file": "mods/fixture.jar!/assets/fixture/lang/en_us.json",
            "key": "item.fixture.gate", "source_text": "Gate", "translated_text": "문",
            "errors": [], "status": "passed"}],
        "stats": moru_translate::Stats { total_entries: 1, ..Default::default() },
    }))
    .unwrap();
    *lock(&fixture.wb.0.local_account) = Some((
        Account {
            name: "Fixture".into(),
        },
        DesktopToken::new("fixture-bearer").unwrap(),
    ));
    (fixture, job, batches, site)
}

#[tokio::test]
async fn the_receipt_returns_while_mod_packs_upload_and_the_job_stays_held() {
    use crate::updater::{Blocker, NotNow};

    let (mut fixture, job, mut batches, site) = sharing_fixture().await;
    let id = job.record.id.clone();
    let wb = fixture.wb.clone();
    let publish = tokio::spawn({
        let id = id.clone();
        async move { wb.publish_job(id).await }
    });
    fixture.accept("번역 공개").await;
    let published = timeout(LIMIT, publish).await.unwrap().unwrap().unwrap();
    // The pack's receipt is kept and returned before the mod packs are done.
    assert!(published.sharing);
    assert!(published.facts.mods.is_none());
    assert!(job.dir.join("publication.json").is_file());
    assert!(!job.dir.join(PENDING_RECEIPT).exists());
    let (batch, answer) = timeout(LIMIT, batches.recv()).await.unwrap().unwrap();
    assert_eq!(batch["mods"][0]["curseforge_id"], 4242);

    // While the batch is held: the job is busy and a restart must wait.
    assert!(fixture.wb.receipt(&job).unwrap().unwrap().sharing);
    assert!(matches!(
        fixture.wb.begin_restart(),
        Err(NotNow::Busy(Blocker::Publishing))
    ));
    let refused = fixture.wb.delete_jobs(vec![id.clone()]).await.unwrap();
    let refused = serde_json::to_value(&refused).unwrap();
    assert_eq!(refused["deleted"], json!([]));
    assert_eq!(refused["refused"][0]["id"], id.as_str());
    assert!(fixture.wb.publish_job(id.clone()).await.is_err());
    assert!(fixture.prompts.try_recv().is_err());

    let receipt = json!({"packs": [{"curseforge_id": 4242, "pack_id": "mod-pack",
        "url": "https://moru.gg/ko/pack/mod-pack"}], "failed": []});
    answer.send(Some(receipt.to_string())).unwrap();
    let done = timeout(LIMIT, fixture.wb.await_mod_share(id.clone()))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!done.sharing);
    assert_eq!(
        done.facts
            .mods
            .map(|mods| (mods.shared, mods.failed, mods.unknown)),
        Some((1, 0, 0))
    );
    // The task let go: the same receipt comes back, then deletion goes.
    let again = fixture.wb.publish_job(id.clone()).await.unwrap();
    assert_eq!(again.url, published.url);
    let delete = tokio::spawn({
        let wb = fixture.wb.clone();
        let id = id.clone();
        async move { wb.delete_jobs(vec![id]).await }
    });
    fixture.accept("작업 삭제").await;
    let deleted = timeout(LIMIT, delete).await.unwrap().unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&deleted).unwrap()["deleted"],
        json!([id])
    );
    site.abort();
}

#[tokio::test]
async fn a_batch_whose_answer_is_lost_counts_as_unknown() {
    let (mut fixture, job, mut batches, site) = sharing_fixture().await;
    let id = job.record.id.clone();
    let wb = fixture.wb.clone();
    let publish = tokio::spawn({
        let id = id.clone();
        async move { wb.publish_job(id).await }
    });
    fixture.accept("번역 공개").await;
    timeout(LIMIT, publish).await.unwrap().unwrap().unwrap();
    let (_, answer) = timeout(LIMIT, batches.recv()).await.unwrap().unwrap();
    answer.send(None).unwrap();
    let done = timeout(LIMIT, fixture.wb.await_mod_share(id))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // The site may have registered it: never counted as failed or sent again.
    assert_eq!(
        done.facts
            .mods
            .map(|mods| (mods.shared, mods.failed, mods.unknown)),
        Some((0, 0, 1))
    );
    assert!(
        timeout(Duration::from_millis(200), batches.recv())
            .await
            .is_err()
    );
    site.abort();
}

#[tokio::test]
async fn reviewed_changes_after_publishing_update_the_same_pack_only_when_offered() {
    use moru_translate::job::source_digest;
    use moru_translate::review::{ManualEdit, RowId};

    let api = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin = Url::parse(&format!("http://{}", api.local_addr().unwrap())).unwrap();
    let mut fixture = Fixture::new(Some(origin.clone()));
    let (sent, mut registrations) = async_mpsc::unbounded_channel();
    let site = tokio::spawn(serve_site(api, origin, sent));
    let file = "kubejs/assets/fixture/lang/en_us.json";
    fs::create_dir_all(fixture.pack.join(file).parent().unwrap()).unwrap();
    fs::write(
        fixture.pack.join(file),
        br#"{"gui.fixture.open":"Open the gate","gui.fixture.close":"Close the gate"}"#,
    )
    .unwrap();
    let job = fixture.job();
    job.write_result(&json!({
        "job": job.record.id,
        "entries": [
            {"file": file, "key": "gui.fixture.open", "source_text": "Open the gate",
                "translated_text": "문 열기", "errors": [], "status": "passed"},
            {"file": file, "key": "gui.fixture.close", "source_text": "Close the gate",
                "translated_text": null, "errors": ["missing translation for this key"], "status": "failed"},
        ],
        "stats": moru_translate::Stats { total_entries: 2, failed_entries: 1, ..Default::default() },
    }))
    .unwrap();
    *lock(&fixture.wb.0.local_account) = Some((
        Account {
            name: "Fixture".into(),
        },
        DesktopToken::new("fixture-bearer").unwrap(),
    ));
    let publish = |fixture: &Fixture| {
        let wb = fixture.wb.clone();
        let id = job.record.id.clone();
        tokio::spawn(async move { wb.publish_job(id).await })
    };

    let first = publish(&fixture);
    fixture.accept("번역 공개").await;
    let first = first.await.unwrap().unwrap();
    let registration = registrations.recv().await.unwrap();
    assert!(registration.get("pack_id").is_none());
    assert_eq!(registration["stats"]["failed_entries"], 1);
    assert_eq!(first.facts.withheld_rows, Some(1));
    assert_eq!(first.facts.review_revision, Some(0));
    assert_eq!(first.facts.anonymous, Some(false));

    // Unchanged since publication: the receipt comes back without a prompt or upload.
    assert!(!first.changed);
    assert!(!fixture.wb.receipt(&job).unwrap().unwrap().changed);
    let reused = publish(&fixture).await.unwrap().unwrap();
    assert_eq!(reused.url, first.url);
    assert!(fixture.prompts.try_recv().is_err());
    assert!(registrations.try_recv().is_err());

    // A retried row after publication: the same pack receives a new version.
    let review = Review::new(&job);
    let preview = review
        .propose_manual(&[ManualEdit {
            id: RowId {
                file: file.into(),
                key: "gui.fixture.close".into(),
                source_digest: source_digest("Close the gate"),
            },
            text: "문 닫기".into(),
        }])
        .unwrap();
    let rows: Vec<_> = preview
        .changes
        .iter()
        .map(|change| change.id.clone())
        .collect();
    review.commit(&preview, &rows).unwrap();
    assert!(fixture.wb.receipt(&job).unwrap().unwrap().changed);
    let update = publish(&fixture);
    fixture.accept("변경 사항 공개").await;
    let updated = update.await.unwrap().unwrap();
    let registration = registrations.recv().await.unwrap();
    assert_eq!(registration["pack_id"], "fixture-pack");
    assert_eq!(registration["stats"]["failed_entries"], 0);
    assert_eq!(updated.pack_id, "fixture-pack");
    assert_eq!(updated.facts.withheld_rows, Some(0));
    assert_eq!(updated.facts.review_revision, Some(1));
    assert!(!fixture.wb.receipt(&job).unwrap().unwrap().changed);

    // Signed out, the account's pack cannot be targeted: the normal path
    // registers without a pack id under the anonymous uploader.
    review.undo(1).unwrap();
    *lock(&fixture.wb.0.local_account) = None;
    let separate = publish(&fixture);
    fixture.accept("번역 공개").await;
    let separate = separate.await.unwrap().unwrap();
    let registration = registrations.recv().await.unwrap();
    assert!(registration.get("pack_id").is_none());
    assert_eq!(separate.facts.anonymous, Some(true));
    assert_eq!(separate.facts.review_revision, Some(2));
    site.abort();
}

#[tokio::test]
async fn manual_publish_rechecks_bound_directory_and_version_after_approval() {
    for replace_directory in [false, true] {
        let mut fixture = Fixture::new(Some(Url::parse("http://127.0.0.1:9").unwrap()));
        let launcher = fixture.pack.join("minecraftinstance.json");
        fs::write(&launcher, br#"{"gameVersion":"1.21"}"#).unwrap();
        let mut job = fixture.job();
        job.record.options.minecraft_version = Some("1.21".into());
        job.save().unwrap();
        let wb = fixture.wb.clone();
        wb.select(fixture.pack.clone(), false).unwrap();
        wb.bind_job_instance(&job, &wb.selection().unwrap())
            .unwrap();
        let id = job.record.id.clone();
        let pending = tokio::spawn(async move { wb.publish_job(id).await });
        fixture.prompt("번역 공개").await;
        let expected = if replace_directory {
            fs::rename(&fixture.pack, fixture.pack.with_extension("old")).unwrap();
            fs::create_dir(&fixture.pack).unwrap();
            fs::write(&launcher, br#"{"gameVersion":"1.21"}"#).unwrap();
            "folder moved or was replaced"
        } else {
            fs::remove_file(&launcher).unwrap();
            "Minecraft version has changed"
        };
        fixture.choices.send(true).unwrap();
        let failure = pending.await.unwrap().err().unwrap();
        assert!(failure.contains(expected), "{failure}");
        assert!(!job.dir.join(PENDING_RECEIPT).exists());
        assert!(!job.dir.join("publication.json").exists());
    }
}

#[tokio::test]
async fn publication_carries_the_launcher_name_version_game_and_loader() {
    let api = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin = Url::parse(&format!("http://{}", api.local_addr().unwrap())).unwrap();
    let mut fixture = Fixture::new(Some(origin.clone()));
    let (sent, mut registrations) = async_mpsc::unbounded_channel();
    let site = tokio::spawn(serve_site(api, origin, sent));
    let file = "kubejs/assets/fixture/lang/en_us.json";
    fs::create_dir_all(fixture.pack.join(file).parent().unwrap()).unwrap();
    fs::write(
        fixture.pack.join(file),
        br#"{"gui.fixture.open":"Open the gate"}"#,
    )
    .unwrap();
    // A CurseForge app instance as the app writes it: no top-level version.
    // The name is as long and as decorated as authors make them.
    let name = "The Last War - TaCZ Guns And Adventure  (Survival Horror Zombie Apocalypse Modpack) [\"Remain's\"]";
    let instance = json!({
        "baseModLoader": {"name": "neoforge-21.1.172", "minecraftVersion": "1.21.1"},
        "name": name,
        "gameVersion": "1.21.1",
        "installedModpack": {"addonID": 1107203, "name": "FTB Evolution",
            "installedFile": {"id": 6372421, "displayName": "FTB Evolution-1.11.0",
                "fileNameOnDisk": "FTBEvolution-1.11.0.zip"}},
        "manifest": {"manifestType": "minecraftModpack", "name": "FTB Evolution",
            "version": "1.11.0", "minecraft": {"version": "1.21.1",
                "modLoaders": [{"id": "neoforge-21.1.172", "primary": true}]}},
        "installedAddons": [],
    });
    fs::write(
        fixture.pack.join("minecraftinstance.json"),
        instance.to_string(),
    )
    .unwrap();
    let mut job = fixture.job();
    job.record.options.minecraft_version = Some("1.21.1".into());
    job.save().unwrap();
    job.write_result(&json!({
        "job": job.record.id,
        "entries": [{"file": file, "key": "gui.fixture.open", "source_text": "Open the gate",
            "translated_text": "문 열기", "errors": [], "status": "passed"}],
        "stats": moru_translate::Stats { total_entries: 1, ..Default::default() },
    }))
    .unwrap();
    let wb = fixture.wb.clone();
    let id = job.record.id.clone();
    let publishing = tokio::spawn(async move { wb.publish_job(id).await });
    fixture.accept("번역 공개").await;
    publishing.await.unwrap().unwrap();
    let registration = registrations.recv().await.unwrap();
    assert_eq!(registration["modpack_name"], name.replace("  ", " "));
    assert_eq!(registration["modpack_version"], "1.11.0");
    assert_eq!(registration["game_versions"], json!(["1.21.1"]));
    assert_eq!(registration["loader"], "neoforge");
    assert_eq!(registration["curseforge_id"], 1107203);
    assert_eq!(registration["curseforge_file_id"], 6372421);
    site.abort();
}

#[test]
fn every_launcher_loader_form_files_under_its_kind() {
    for (loader, kind) in [
        ("neoforge-21.1.172", Some("neoforge")),
        ("forge-47.2.0", Some("forge")),
        ("Forge 47.2.0", Some("forge")),
        ("NeoForge 21.1.172", Some("neoforge")),
        ("Fabric 0.16.5", Some("fabric")),
        ("fabric-loader-0.15.11-1.20.1", Some("fabric")),
        ("1.20.1-forge-47.2.0", Some("forge")),
        ("quilt_loader 0.26.4", Some("quilt")),
        ("liteloader-1.12.2", None),
    ] {
        assert_eq!(loader_kind(loader), kind, "{loader}");
    }
}

#[tokio::test]
async fn a_vanilla_game_folder_is_published_only_under_the_jobs_own_name() {
    // The installed app: the QA host only ever opens its own fixture.
    let mut fixture = Fixture::new(None);
    let root = fixture.pack.parent().unwrap().to_owned();
    let games = [
        "AppData/Roaming/.minecraft",
        "Library/Application Support/minecraft",
    ];
    for (n, game) in games.into_iter().enumerate() {
        let pack = root.join(game);
        fs::create_dir_all(pack.join("mods")).unwrap();
        let job = JobDir::create(
            &fixture.wb.jobs_dir(),
            JobRecord {
                id: format!("vanilla-{n}"),
                modpack: pack.to_str().unwrap().into(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: "mock/fixture".into(),
                options: Default::default(),
                state: JobState::Completed,
                pause: None,
                usage: Default::default(),
                created_ms: 0,
                updated_ms: 0,
            },
        )
        .unwrap();
        let refused = fixture
            .wb
            .publish_job(job.record.id.clone())
            .await
            .err()
            .unwrap();
        assert!(refused.contains("does not have a usable name"), "{refused}");
        // Refused before anything is asked or sent.
        assert!(fixture.prompts.try_recv().is_err());

        let id = job.record.id.clone();
        fixture.wb.rename_job(id, "내 모드팩".into()).await.unwrap();
        let metadata = fixture.wb.prepare_publication(&job).await.unwrap();
        assert_eq!(metadata.modpack_name, "내 모드팩");
    }
}
