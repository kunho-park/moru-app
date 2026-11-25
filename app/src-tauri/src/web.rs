use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moru_llm::auth::secret::{KeyringBackend, SecretBackend};
use moru_translate::{JobDir, JobState};
use moru_web_client::{
    AppReport, CancellationToken, DesktopLogin, DesktopToken, PackMetadata, ReportKind, WebClient,
    WebError,
};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::jobs::check_source;
use crate::{
    Environment, Settings, VERSION, Workbench, blocking, detail, keychain_entry, lock, read_json,
    safe_id, write_json,
};

const SITE: &str = "https://moru.gg";
const ACCOUNT_CACHE: &str = "account-moru.gg.json";
const PENDING_RECEIPT: &str = "publication-pending.json";
const PUBLISH_UNCERTAIN: &str = "Moru may already have registered this pack. Check the site; this job will not be submitted again.";
const DISCORD_INVITE: &str = "https://discord.gg/UBkvjNgvYX";

#[derive(Clone, Deserialize, Serialize)]
pub struct Account {
    name: String,
}

#[derive(Deserialize, Serialize)]
struct StoredAccount {
    origin: String,
    credential: Uuid,
    account: Account,
}

impl StoredAccount {
    fn keychain_entry(&self) -> String {
        keychain_entry(&format!("web-token:{SITE}:{}", self.credential))
    }
}

#[derive(Default)]
pub(crate) struct WebLoginAttempts(Mutex<LoginState>);

#[derive(Default)]
struct LoginState {
    active: Option<(Uuid, CancellationToken)>,
    // These cover IPC reordering: cancel may be dispatched first.
    early_cancellations: VecDeque<(Uuid, Instant)>,
    // The legacy browser callback has only a port, not a state nonce. Never
    // reopen a port this process has given the browser for an earlier attempt.
    browser_ports: HashSet<u16>,
}

impl LoginState {
    fn prune_cancellations(&mut self) {
        while self
            .early_cancellations
            .front()
            .is_some_and(|(_, when)| when.elapsed() >= Duration::from_secs(300))
        {
            self.early_cancellations.pop_front();
        }
    }

    fn owns(&self, id: Uuid, token: &CancellationToken) -> bool {
        !token.is_cancelled()
            && self
                .active
                .as_ref()
                .is_some_and(|(active, _)| *active == id)
    }

    fn cancel_active(&mut self) {
        if let Some((_, token)) = self.active.take() {
            token.cancel();
        }
    }
}

impl WebLoginAttempts {
    fn start(&self, id: Uuid) -> Result<Option<LoginAttempt<'_>>, String> {
        let mut state = lock(&self.0);
        state.prune_cancellations();
        if let Some(at) = state
            .early_cancellations
            .iter()
            .position(|(cancelled, _)| *cancelled == id)
        {
            state.early_cancellations.remove(at);
            return Ok(None);
        }
        if state.active.is_some() {
            return Err("Another moru sign-in is already in progress.".into());
        }
        let cancel = CancellationToken::new();
        state.active = Some((id, cancel.clone()));
        Ok(Some(LoginAttempt {
            state: self,
            id,
            cancel,
        }))
    }

    fn cancel(&self, id: Uuid) {
        let mut state = lock(&self.0);
        if state
            .active
            .as_ref()
            .is_some_and(|(active, _)| *active == id)
        {
            state.cancel_active();
            return;
        }
        state.prune_cancellations();
        if !state
            .early_cancellations
            .iter()
            .any(|(cancelled, _)| *cancelled == id)
        {
            if state.early_cancellations.len() >= 128 {
                state.early_cancellations.pop_front();
            }
            state.early_cancellations.push_back((id, Instant::now()));
        }
    }
}

struct LoginAttempt<'a> {
    state: &'a WebLoginAttempts,
    id: Uuid,
    cancel: CancellationToken,
}

impl Drop for LoginAttempt<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.state.0);
        if state.owns(self.id, &self.cancel) {
            state.cancel_active();
        }
    }
}

fn login_id(value: &str) -> Result<Uuid, String> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| id.get_version_num() == 4)
        .ok_or_else(|| "Invalid sign-in attempt ID.".into())
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Publication {
    url: String,
    pub(crate) pack_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    excluded_source_files: Option<usize>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Manifest {
    name: String,
    version: String,
    #[serde(rename = "projectID", alias = "projectId")]
    project_id: Option<u32>,
    #[serde(rename = "fileID", alias = "fileId")]
    file_id: Option<u32>,
    minecraft: Minecraft,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Minecraft {
    mod_loaders: Vec<ModLoader>,
}

#[derive(Deserialize)]
struct ModLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

impl Workbench {
    pub(crate) fn web_origin(&self) -> Option<&str> {
        match &self.0.environment {
            Environment::Native { .. } => Some(SITE),
            Environment::Portable { web_origin, .. } => web_origin.as_ref().map(Url::as_str),
        }
    }

    fn web_client(&self, token: Option<DesktopToken>) -> Result<WebClient, String> {
        let origin = self
            .web_origin()
            .ok_or("No local web origin was configured for the QA host.")?;
        WebClient::new(origin, VERSION, token).map_err(detail)
    }

    pub(crate) fn cached_account(&self) -> Result<Option<Account>, String> {
        if self.0.environment.portable() {
            return Ok(lock(&self.0.local_account)
                .as_ref()
                .map(|(account, _)| account.clone()));
        }
        self.native_account()
            .map(|stored| stored.map(|stored| stored.account))
    }

    fn native_account(&self) -> Result<Option<StoredAccount>, String> {
        let stored: Option<StoredAccount> = read_json(&self.0.data.join(ACCOUNT_CACHE))?;
        // Old preview credentials were tied to a loopback server but their
        // cache and keychain names had no origin. Never read or migrate them.
        Ok(stored.filter(|stored| stored.origin == SITE))
    }

    fn native_token(&self, secrets: &impl SecretBackend) -> Result<Option<DesktopToken>, String> {
        let Some(account) = self.native_account()? else {
            return Ok(None);
        };
        let secret = secrets
            .get(&account.keychain_entry())
            .map_err(|_| "Could not read the OS keychain.")?;
        // A sign-out or account swap may have completed during the keychain
        // read. Do not return that old token or downgrade to anonymous.
        if !self
            .native_account()?
            .is_some_and(|current| current.credential == account.credential)
        {
            return Err("The moru account changed. Try again.".into());
        }
        let secret =
            secret.ok_or("The desktop login is missing from the OS keychain. Sign in again.")?;
        DesktopToken::new(&secret).map(Some).map_err(detail)
    }

    async fn web_token(&self) -> Result<Option<DesktopToken>, String> {
        if self.0.environment.portable() {
            return Ok(lock(&self.0.local_account)
                .as_ref()
                .map(|(_, token)| token.clone()));
        }
        let this = self.clone();
        blocking(move || this.native_token(&KeyringBackend)).await
    }

    pub async fn login_web(&self, attempt_id: String) -> Result<Option<Account>, String> {
        let Some(attempt) = self.0.web_login.start(login_id(&attempt_id)?)? else {
            return Ok(None);
        };
        match self.sign_in(&attempt).await {
            Err(_) if attempt.cancel.is_cancelled() => Ok(None),
            result => result,
        }
    }

    pub async fn cancel_web_login(&self, attempt_id: String) -> Result<(), String> {
        self.0.web_login.cancel(login_id(&attempt_id)?);
        Ok(())
    }

    async fn sign_in(&self, attempt: &LoginAttempt<'_>) -> Result<Option<Account>, String> {
        let web = self.web_client(None)?;
        if !self
            .confirm_sign_in(
                &attempt.cancel,
                "디스코드 계정으로 로그인",
                format!(
                    "브라우저에서 {}의 로그인 페이지를 열어요.",
                    self.web_origin().unwrap_or_default()
                ),
            )
            .await?
        {
            return Ok(None);
        }
        let Some(login) = self.listen_for_sign_in(&web, attempt).await? else {
            return Ok(None);
        };
        let url = login.url().clone();
        if !self.is_site_url(&url) {
            return Err("Refused to open an address outside the configured moru site.".into());
        }
        let open = self.open_sign_in_browser(url, &attempt.cancel);
        let wait = async {
            match login.wait(&attempt.cancel).await {
                Ok(signed_in) => Ok(Some(signed_in)),
                Err(WebError::Cancelled) => Ok(None),
                Err(error) => Err(detail(error)),
            }
        };
        let (_, Some(signed_in)) = tokio::try_join!(open, wait)? else {
            return Ok(None);
        };
        let account = Account {
            name: display_text(&signed_in.profile.name, 120),
        };
        if account.name.is_empty() {
            return Err("The verified moru account does not have a usable display name.".into());
        }
        // The legacy loopback callback does not return a state nonce. Never
        // accept the browser-supplied name: verify /api/me, then let the person
        // reject an unexpected account before any credential is saved.
        if !self
            .confirm_sign_in(
                &attempt.cancel,
                "계정 확인",
                format!("브라우저에서 로그인한 계정이 ‘{}’인가요?", account.name),
            )
            .await?
        {
            return Ok(None);
        }
        if self.0.environment.portable() {
            let state = lock(&self.0.web_login.0);
            if !state.owns(attempt.id, &attempt.cancel) {
                return Ok(None);
            }
            *lock(&self.0.local_account) = Some((account.clone(), signed_in.token));
            return Ok(Some(account));
        }
        let this = self.clone();
        let id = attempt.id;
        let cancel = attempt.cancel.clone();
        blocking(move || {
            this.store_native_account(id, &cancel, account, &signed_in.token, &KeyringBackend)
        })
        .await
    }

    async fn listen_for_sign_in(
        &self,
        web: &WebClient,
        attempt: &LoginAttempt<'_>,
    ) -> Result<Option<DesktopLogin>, String> {
        for _ in 0..8 {
            let login = tokio::select! {
                biased;
                () = attempt.cancel.cancelled() => return Ok(None),
                result = web.start_login() => result.map_err(detail)?,
            };
            let mut state = lock(&self.0.web_login.0);
            if !state.owns(attempt.id, &attempt.cancel) {
                return Ok(None);
            }
            if state.browser_ports.insert(login.callback_port()) {
                return Ok(Some(login));
            }
        }
        Err("Could not open a fresh moru sign-in port. Try again.".into())
    }

    async fn confirm_sign_in(
        &self,
        cancel: &CancellationToken,
        title: &'static str,
        message: String,
    ) -> Result<bool, String> {
        // A cancelled prompt may still be presented by the system until it
        // is dismissed. Its result cannot approve a different attempt.
        let gate = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(false),
            gate = self.0.dialogs.clone().lock_owned() => gate,
        };
        let shell = self.0.shell.clone();
        let pending = cancel.clone();
        tokio::select! {
            biased;
            () = cancel.cancelled() => Ok(false),
            result = blocking(move || {
                let _gate = gate;
                if pending.is_cancelled() {
                    return Ok(false);
                }
                shell.confirm(title, &message)
            }) => result,
        }
    }

    async fn open_sign_in_browser(
        &self,
        url: Url,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let shell = self.0.shell.clone();
        let pending = cancel.clone();
        tokio::select! {
            biased;
            () = cancel.cancelled() => Ok(()),
            result = blocking(move || {
                if !pending.is_cancelled() {
                    shell.open_browser(&url)
                        .map_err(|_| "Could not open the browser for moru sign-in.")?;
                }
                Ok(())
            }) => result,
        }
    }

    fn store_native_account(
        &self,
        id: Uuid,
        cancel: &CancellationToken,
        account: Account,
        token: &DesktopToken,
        secrets: &impl SecretBackend,
    ) -> Result<Option<Account>, String> {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let stored = StoredAccount {
            origin: SITE.to_owned(),
            credential: Uuid::new_v4(),
            account,
        };
        // Stage under a private generation. The keychain can block; at no
        // point before the atomic metadata update may it replace the old token.
        let entry = stored.keychain_entry();
        secrets
            .set(&entry, token.expose_secret())
            .map_err(|_| "Could not update the OS keychain.")?;
        let result = (|| {
            let state = lock(&self.0.web_login.0);
            if !state.owns(id, cancel) {
                return Ok(None);
            }
            let previous = self.native_account()?;
            write_json(&self.0.data.join(ACCOUNT_CACHE), &stored)?;
            Ok(Some(previous))
        })();
        match result {
            Ok(Some(previous)) => {
                if let Some(previous) = previous {
                    let _ = secrets.delete(&previous.keychain_entry());
                }
                Ok(Some(stored.account))
            }
            result => {
                let _ = secrets.delete(&entry);
                result.map(|_| None)
            }
        }
    }

    pub async fn logout_web(&self) -> Result<(), String> {
        let lease = self.lease("$account", None)?;
        self.approve("로그아웃", "이 앱에 저장된 모루 로그인을 지워요.".into())
            .await?;
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            this.forget_web_account(&KeyringBackend)
        })
        .await
    }

    fn forget_web_account(&self, secrets: &impl SecretBackend) -> Result<(), String> {
        let previous = {
            let mut state = lock(&self.0.web_login.0);
            state.cancel_active();
            if self.0.environment.portable() {
                lock(&self.0.local_account).take();
                return Ok(());
            }
            let previous = self.native_account()?;
            if previous.is_some() {
                fs::remove_file(self.0.data.join(ACCOUNT_CACHE)).map_err(detail)?;
            }
            previous
        };
        // This signs out the app only; legacy moru has no desktop revoke API.
        if let Some(previous) = previous {
            secrets.delete(&previous.keychain_entry()).map_err(
                |_| "Signed out, but could not remove the credential from the OS keychain.",
            )?;
        }
        Ok(())
    }

    pub async fn join_community(&self) -> Result<(), String> {
        if self.0.environment.portable() {
            return Err("The fixture QA host cannot open the public Discord invite.".into());
        }
        self.approve(
            "디스코드 서버",
            "브라우저에서 모루의 공식 디스코드 초대를 열어요.".into(),
        )
        .await?;
        self.open_browser(Url::parse(DISCORD_INVITE).map_err(detail)?)
            .await
    }

    pub async fn open_pack(&self, id: String) -> Result<(), String> {
        let job = self.fetch_job(id).await?;
        let origin = self.web_origin().ok_or("No web origin is configured.")?;
        let (title, message, url) = if let Some(publication) = self.receipt(&job)? {
            (
                "공개된 번역 열기",
                format!("브라우저에서 {origin}의 번역 페이지를 열어요."),
                Url::parse(&publication.url).map_err(detail)?,
            )
        } else if self.publication_pending(&job)? {
            (
                "공개 여부 확인",
                format!("브라우저에서 {origin}의 모드팩 목록을 열어요."),
                Url::parse(origin)
                    .and_then(|origin| origin.join("/ko/modpacks"))
                    .map_err(detail)?,
            )
        } else {
            return Err("This job has no saved publication.".into());
        };
        self.approve(title, message).await?;
        self.open_site(url).await
    }

    async fn open_site(&self, url: Url) -> Result<(), String> {
        if !self.is_site_url(&url) {
            return Err("Refused to open an address outside the configured moru site.".into());
        }
        self.open_browser(url).await
    }

    fn is_site_url(&self, url: &Url) -> bool {
        url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && self
                .web_origin()
                .and_then(|origin| Url::parse(origin).ok())
                .is_some_and(|origin| url.origin() == origin.origin())
    }

    async fn open_browser(&self, url: Url) -> Result<(), String> {
        let shell = self.0.shell.clone();
        blocking(move || shell.open_browser(&url)).await
    }

    pub async fn publish_job(&self, id: String) -> Result<Publication, String> {
        let _lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        if let Some(publication) = self.reusable_publication(&job)? {
            return Ok(publication);
        }
        let metadata = self.prepare_publication(&job).await?;
        self.approve(
            "번역 공개",
            format!(
                "‘{}’에서 지원하는 파일의 검증된 번역만 {}에 공개해요. 다시 번역하지 않으며, 미지원 파일과 원본 모드팩, API 키는 보내지 않아요.",
                metadata.modpack_name,
                self.web_origin().unwrap_or_default()
            ),
        )
        .await?;
        let web = self.web_client(self.web_token().await?)?;
        let this = self.clone();
        let job = blocking(move || {
            let current = this.open_job(&job.record.id)?;
            if current.record != job.record {
                return Err("The job changed during approval. Check it before publishing.".into());
            }
            this.check_job_source(&current)?;
            Ok(current)
        })
        .await?;
        self.publish_new(&job, metadata, &web, &CancellationToken::new())
            .await
    }

    async fn prepare_publication(&self, job: &JobDir) -> Result<PackMetadata, String> {
        if self.is_example(job) || self.is_mock(job) {
            return Err("Tutorial and scripted test jobs cannot be published.".into());
        }
        if job.record.state != JobState::Completed {
            return Err("Only completed jobs can be published.".into());
        }
        let id = job.record.id.clone();
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            let path = Path::new(&job.record.modpack);
            this.check_job_source(&job)?;
            let manifest = pack_manifest(path);
            let loader = manifest
                .minecraft
                .mod_loaders
                .iter()
                .find(|loader| loader.primary)
                .or_else(|| manifest.minecraft.mod_loaders.first())
                .and_then(|loader| {
                    ["neoforge", "forge", "fabric", "quilt"]
                        .into_iter()
                        .find(|&prefix| {
                            loader.id == prefix
                                || loader
                                    .id
                                    .strip_prefix(prefix)
                                    .is_some_and(|suffix| suffix.starts_with('-'))
                        })
                })
                .map(str::to_owned);
            let modpack_name = nonempty(&manifest.name, 200)
                .or_else(|| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .and_then(|name| nonempty(name, 200))
                })
                .ok_or("The selected modpack does not have a usable name.")?;
            Ok(PackMetadata {
                modpack_name,
                modpack_version: nonempty(&manifest.version, 100),
                curseforge_id: public_project_id(manifest.project_id),
                curseforge_file_id: public_project_id(manifest.file_id),
                loader,
                game_versions: job
                    .record
                    .options
                    .minecraft_version
                    .map(|version| vec![version]),
                source_lang: job.record.source,
                target_lang: job.record.target,
                ..Default::default()
            })
        })
        .await
    }

    pub(crate) async fn publish_approved(&self, job: &JobDir) -> Result<Publication, String> {
        if let Some(publication) = self.reusable_publication(job)? {
            return Ok(publication);
        }
        let metadata = self.prepare_publication(job).await?;
        let web = self.web_client(self.web_token().await?)?;
        self.publish_new(job, metadata, &web, &CancellationToken::new())
            .await
    }

    /// The caller must already hold the job lease and have approved publication.
    pub(crate) async fn publish_new(
        &self,
        job: &JobDir,
        metadata: PackMetadata,
        web: &WebClient,
        cancel: &CancellationToken,
    ) -> Result<Publication, String> {
        if let Some(publication) = self.reusable_publication(job)? {
            return Ok(publication);
        }
        if job.record.state != JobState::Completed || self.is_example(job) || self.is_mock(job) {
            return Err("Only completed jobs outside tutorials and tests can be published.".into());
        }
        let dir = job.dir.clone();
        let path = Path::new(&job.record.modpack).to_owned();
        let pending = job.dir.join(PENDING_RECEIPT);
        let origin = self
            .web_origin()
            .ok_or("No web origin is configured.")?
            .to_owned();
        let marker = pending.clone();
        blocking(move || {
            check_source(&path)?;
            write_json(&marker, &origin)
        })
        .await?;
        let outcome = match moru_runtime::publish_job(job, metadata, web, cancel).await {
            Ok(outcome) => outcome,
            Err(error) if error.may_have_registered() => {
                return Err(format!("{PUBLISH_UNCERTAIN} {error}"));
            }
            Err(error) => {
                blocking(move || remove_if_present(&pending)).await?;
                return Err(detail(error));
            }
        };
        let publication = self
            .validate_receipt(
                outcome.receipt.pack_id,
                &outcome.receipt.url,
                Some(outcome.excluded_source_files),
            )
            .map_err(|error| format!("{PUBLISH_UNCERTAIN} {error}"))?;
        let result = blocking(move || {
            if dir.canonicalize().map_err(detail)? != dir {
                return Err("The app-owned job directory moved.".into());
            }
            write_json(&dir.join("publication.json"), &publication)?;
            // A valid receipt now takes precedence even if marker cleanup fails.
            let _ = remove_if_present(&pending);
            Ok(publication)
        })
        .await;
        result.map_err(|error| format!("{PUBLISH_UNCERTAIN} Could not save the receipt: {error}"))
    }

    fn reusable_publication(&self, job: &JobDir) -> Result<Option<Publication>, String> {
        let found = self.receipt(job)?;
        if found.is_none() && self.pending_for_origin(job)? {
            return Err(PUBLISH_UNCERTAIN.into());
        }
        Ok(found)
    }

    pub(crate) fn publication_pending(&self, job: &JobDir) -> Result<bool, String> {
        Ok(self.pending_for_origin(job)? && self.receipt(job)?.is_none())
    }

    fn pending_for_origin(&self, job: &JobDir) -> Result<bool, String> {
        let Some(origin) = self.web_origin() else {
            return Ok(false);
        };
        let found: Option<String> = read_json(&job.dir.join(PENDING_RECEIPT))?;
        Ok(found.as_deref() == Some(origin))
    }

    pub(crate) fn receipt(&self, job: &JobDir) -> Result<Option<Publication>, String> {
        let found: Option<Publication> = read_json(&job.dir.join("publication.json"))?;
        let Some(receipt) = found else {
            return Ok(None);
        };
        // A saved receipt must already point to the configured origin. The
        // canonical-to-loopback projection applies only at upload time.
        let Ok(url) = Url::parse(&receipt.url) else {
            return Ok(None);
        };
        if !self.is_site_url(&url) {
            return Ok(None);
        }
        self.validate_receipt(receipt.pack_id, &receipt.url, receipt.excluded_source_files)
            .map(Some)
    }

    pub(crate) fn validate_receipt(
        &self,
        pack_id: String,
        url: &str,
        excluded_source_files: Option<usize>,
    ) -> Result<Publication, String> {
        let mut url = Url::parse(url)
            .map_err(|_| "The publication receipt did not contain a valid pack address.")?;
        let local = self
            .web_origin()
            .and_then(|origin| Url::parse(origin).ok())
            .filter(|origin| origin.scheme() == "http" && origin.host_str() == Some("127.0.0.1"));
        // Local moru can return the production canonical URL. Project only
        // a verified pack path onto the local origin; never open production.
        let project = local.is_some()
            && url.scheme() == "https"
            && url.host_str() == Some("moru.gg")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none();
        if !safe_id(&pack_id) || (!self.is_site_url(&url) && !project) || url.query().is_some() {
            return Err(
                "The website returned an unexpected publication receipt; no link was opened."
                    .into(),
            );
        }
        let mut segments = url
            .path_segments()
            .ok_or("The publication link has no pack path.")?;
        let pack = match segments.next() {
            Some("pack") => Some("pack"),
            Some("ko" | "en" | "ja" | "zh" | "zh-cn" | "zh-CN") => segments.next(),
            _ => None,
        };
        if pack != Some("pack")
            || segments.next() != Some(pack_id.as_str())
            || segments.next().is_some()
        {
            return Err("The publication link does not point to the registered pack.".into());
        }
        if project {
            let mut loopback = local.expect("projection requires a local origin");
            loopback.set_path(url.path());
            url = loopback;
        }
        Ok(Publication {
            url: url.to_string(),
            pack_id,
            excluded_source_files,
        })
    }

    pub(crate) async fn report_run(
        &self,
        job: &JobDir,
        approved: &Settings,
        failed: usize,
        unsupported: usize,
    ) -> Result<(), String> {
        // The upload confirmation explicitly covers counts only. Never attach
        // a local path, original text, a provider error body, a log or a stack.
        if self.web_origin().is_none() || self.is_example(job) || self.is_mock(job) {
            return Ok(());
        }
        let current = self.settings();
        let failures = (approved.report_errors && current.report_errors && failed > 0).then(|| {
            (
                ReportKind::Bug,
                "translation-rows-failed",
                format!("{failed} translation rows failed validation or processing"),
            )
        });
        let files =
            (approved.report_untranslatable && current.report_untranslatable && unsupported > 0)
                .then(|| {
                    (
                        ReportKind::Untranslatable,
                        "unsupported-source-files",
                        format!("{unsupported} source files were unsupported"),
                    )
                });
        if failures.is_none() && files.is_none() {
            return Ok(());
        }
        let Some(token) = self.web_token().await? else {
            return Ok(());
        };
        let web = self.web_client(Some(token))?;
        let cancel = CancellationToken::new();
        let install_id = lock(&self.0.preferences).installation_id;
        for (kind, fingerprint, summary) in [failures, files].into_iter().flatten() {
            let mut report = AppReport::new(
                kind,
                fingerprint.to_owned(),
                install_id,
                VERSION.to_owned(),
                summary,
            );
            report.phase = Some("translate".into());
            report.source_lang = Some(job.record.source.clone());
            report.target_lang = Some(job.record.target.clone());
            match web.send_report(&report, &cancel).await {
                Ok(_) => {}
                // A v7 server has no report route.
                Err(WebError::Http { status: 404, .. }) => return Ok(()),
                Err(error) => return Err(detail(error)),
            }
        }
        Ok(())
    }
}

fn remove_if_present(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(detail(error)),
    }
}

fn display_text(value: &str, max: usize) -> String {
    value
        .trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect()
}

fn nonempty(value: &str, max: usize) -> Option<String> {
    let value = display_text(value, max);
    (!value.is_empty() && value.encode_utf16().count() <= max).then_some(value)
}

fn public_project_id(value: Option<u32>) -> Option<u32> {
    value.filter(|&id| id > 0 && i32::try_from(id).is_ok())
}

fn pack_manifest(root: &Path) -> Manifest {
    [
        "manifest.json",
        "minecraftinstance.json",
        "modrinth.index.json",
    ]
    .into_iter()
    .find_map(|name| {
        let path = root.join(name).canonicalize().ok()?;
        if !path.starts_with(root) || !path.is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        let manifest: Manifest =
            serde_json::from_reader(BufReader::new(file.take(1024 * 1024))).ok()?;
        (!manifest.name.trim().is_empty()).then_some(manifest)
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests;
