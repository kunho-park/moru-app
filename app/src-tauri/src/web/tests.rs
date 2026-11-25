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
async fn cancel_before_ipc_registration_and_dismissal_do_not_open_a_browser() {
    let origin = Url::parse("http://127.0.0.1:9").unwrap();
    let mut fixture = Fixture::new(Some(origin));
    let early = Uuid::new_v4().to_string();
    fixture.wb.cancel_web_login(early.clone()).await.unwrap();
    assert!(fixture.wb.login_web(early).await.unwrap().is_none());
    assert!(fixture.prompts.try_recv().is_err());

    let dismissed = fixture.begin(Uuid::new_v4());
    fixture.prompt("디스코드 계정으로 로그인").await;
    fixture.choices.send(false).unwrap();
    assert!(resolved(dismissed).await.is_none());
    assert!(fixture.tabs.try_recv().is_err());
    assert!(fixture.wb.cached_account().unwrap().is_none());
}

#[tokio::test]
async fn native_sign_in_opens_the_canonical_site_not_a_qa_service() {
    let mut fixture = Fixture::new(None);
    let id = Uuid::new_v4();
    let login = fixture.begin(id);
    fixture.accept("디스코드 계정으로 로그인").await;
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
    fixture.accept("디스코드 계정으로 로그인").await;
    let url = fixture.opened().await;
    assert_eq!(url.origin(), origin.origin());
    let old_port = browser_port(&url);
    fixture.wb.cancel_web_login(old.to_string()).await.unwrap();

    let verifying = Uuid::new_v4();
    let waiting_for_confirmation = fixture.begin(verifying);
    fixture.accept("디스코드 계정으로 로그인").await;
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
    fixture.accept("디스코드 계정으로 로그인").await;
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
    fixture.accept("로그아웃").await;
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
            .publish_new(&job, PackMetadata::default(), &web, &cancel)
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
    fixture.accept("공개 여부 확인").await;
    assert_eq!(
        fixture.opened().await.as_str(),
        "http://127.0.0.1:9/ko/modpacks"
    );
    check.await.unwrap().unwrap();

    let saved = fixture
        .wb
        .validate_receipt(
            "fixture".into(),
            "https://moru.gg/ko/pack/fixture",
            Some(16),
        )
        .unwrap();
    // A valid 0.1.3 receipt has no exclusion count. Its presence still
    // prevents a second registration, including when its marker survived.
    write_json(&receipt, &json!({"pack_id": "fixture", "url": saved.url})).unwrap();
    let legacy = fixture.wb.publish_job(job.record.id.clone()).await.unwrap();
    assert_eq!(legacy.url, saved.url);
    assert_eq!(legacy.excluded_source_files, None);

    write_json(&receipt, &saved).unwrap();
    assert!(!fixture.wb.publication_pending(&job).unwrap());
    let reopened = fixture.wb.publish_job(job.record.id).await.unwrap();
    assert_eq!(reopened.url, saved.url);
    assert_eq!(reopened.excluded_source_files, Some(16));
    assert!(fixture.prompts.try_recv().is_err());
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
