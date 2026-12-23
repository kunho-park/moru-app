mod candidates;
mod mods;
mod proposals;

pub(crate) use mods::ModShares;

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moru_core::jar::HardcodedMod;
use moru_llm::auth::secret::{KeyringBackend, SecretBackend};
use moru_runtime::{JobPublication, ModShare, ModShareOutcome};
use moru_translate::review::{Review, Withheld};
use moru_translate::{JobDir, JobState};
use moru_web_client::{
    AppReport, CancellationToken, DesktopLogin, DesktopToken, PackMetadata, ReportKind, WebClient,
    WebError,
};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::jobs::check_source;
use crate::locations::identity::pack_identity;
use crate::locations::label;
use crate::prompts::Lang;
use crate::{
    Environment, Lease, Settings, VERSION, Workbench, blocking, detail, keychain_entry, lock,
    read_json, safe_id, write_json,
};

pub(crate) use candidates::Candidates;
pub use candidates::{Candidate, TermCandidates};
pub(crate) use proposals::Proposals;
pub use proposals::{ProposalSummary, ProposalUpdate};

const SITE: &str = "https://moru.gg";
const ACCOUNT_CACHE: &str = "account-moru.gg.json";
const PENDING_RECEIPT: &str = "publication-pending.json";
const PUBLISH_UNCERTAIN: &str = "Moru may already have registered this pack. Check the site; this job will not be submitted again.";
const UPDATE_UNCERTAIN: &str =
    "Moru may already have registered this update. Check the site before sending it again.";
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
    #[serde(flatten)]
    facts: PublicationFacts,
    /// Reviewed rows changed after this publication. Computed when the
    /// receipt is read; a saved receipt never claims it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    changed: bool,
    /// Mod packs of this publication are still uploading. Computed when the
    /// receipt is read; a saved receipt never claims it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    sharing: bool,
    /// What the upload that just ran left in the source language. A saved
    /// receipt keeps only how many rows, since review moves on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) withheld: Option<Withheld>,
}

/// What this app knew when it published. None of it is sent to the site.
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub(crate) struct PublicationFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    excluded_source_files: Option<usize>,
    /// Rows published in the source language. Older receipts have none:
    /// publication then required every row to be finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    withheld_rows: Option<usize>,
    /// The review revision the published files reflect. Without one, a
    /// receipt cannot tell whether reviewed rows changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_revision: Option<u64>,
    /// The site lets only the same kind of uploader revise a pack: the
    /// owning account, or any anonymous upload of the same release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anonymous: Option<bool>,
    /// Mod packs shared with this publication; none when it shared none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mods: Option<ModShareOutcome>,
}

impl PublicationFacts {
    pub(crate) fn of(outcome: &JobPublication, web: &WebClient) -> Self {
        Self {
            excluded_source_files: Some(outcome.excluded_source_files),
            withheld_rows: Some(outcome.withheld.count()),
            review_revision: Some(outcome.review_revision),
            anonymous: Some(!web.signed_in()),
            mods: outcome.mods,
        }
    }
}

impl Publication {
    /// How the site lets `web`'s uploader revise this pack: an account
    /// appends to its own pack by id; an anonymous upload revises the
    /// anonymous pack of the same release. Any other pairing cannot.
    fn revision_target(&self, web: &WebClient) -> Option<Option<String>> {
        match (self.facts.anonymous, web.signed_in()) {
            (Some(false), true) => Some(Some(self.pack_id.clone())),
            (Some(true), false) => Some(None),
            _ => None,
        }
    }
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
        let lang = Lang::of(&self.settings().ui_locale);
        let name = &account.name;
        let question = match lang {
            Lang::Ko => format!("브라우저에서 로그인한 계정이 ‘{name}’인가요?"),
            Lang::En => format!("Did you sign in as ‘{name}’ in the browser?"),
            Lang::Ja => format!("ブラウザーでログインしたアカウントは ‘{name}’ ですか？"),
            Lang::Zh => format!("你在浏览器中登录的账号是‘{name}’吗？"),
        };
        if !self
            .confirm_sign_in(
                &attempt.cancel,
                lang.pick([
                    "계정 확인",
                    "Confirm account",
                    "アカウントの確認",
                    "确认账号",
                ]),
                question,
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
        // Signing out spends and publishes nothing, so it never asks.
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
        self.open_browser(Url::parse(DISCORD_INVITE).map_err(detail)?)
            .await
    }

    pub async fn open_pack(&self, id: String) -> Result<(), String> {
        let job = self.fetch_job(id).await?;
        let origin = self.web_origin().ok_or("No web origin is configured.")?;
        let url = if let Some(publication) = self.receipt(&job)? {
            Url::parse(&publication.url).map_err(detail)?
        } else if self.publication_pending(&job)? {
            Url::parse(origin)
                .and_then(|origin| origin.join("/ko/modpacks"))
                .map_err(detail)?
        } else {
            return Err("This job has no saved publication.".into());
        };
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

    /// Publish a completed job, or send reviewed changes made after its
    /// publication. An unchanged publication is returned as it is.
    pub async fn publish_job(&self, id: String) -> Result<Publication, String> {
        let mut lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        let previous = self.receipt(&job)?;
        if let Some(receipt) = previous.clone().filter(|receipt| !receipt.changed) {
            return Ok(receipt);
        }
        if previous.is_none() && self.pending_for_origin(&job)? {
            return Err(PUBLISH_UNCERTAIN.into());
        }
        let mut metadata = self.prepare_publication(&job).await?;
        let web = self.web_client(self.web_token().await?)?;
        let origin = self.web_origin().unwrap_or_default();
        let lang = Lang::of(&self.settings().ui_locale);
        let target = previous
            .as_ref()
            .map(|receipt| receipt.revision_target(&web));
        if let Some(Some(pack_id)) = &target {
            metadata.pack_id = pack_id.clone();
        }
        let name = &metadata.modpack_name;
        let (title, place) = match target {
            None => (
                lang.pick(["번역 공개", "Publish translation", "翻訳を公開", "发布翻译"]),
                lang.pick(["새 게시물", "New post", "新しい投稿", "新帖子"]),
            ),
            Some(Some(_)) => (
                lang.pick([
                    "변경 사항 공개",
                    "Publish changes",
                    "変更を公開",
                    "发布更改",
                ]),
                lang.pick([
                    "같은 게시물 · 새 버전",
                    "Same post · new version",
                    "同じ投稿 · 新しいバージョン",
                    "同一帖子 · 新版本",
                ]),
            ),
            Some(None) => (
                lang.pick(["번역 공개", "Publish translation", "翻訳を公開", "发布翻译"]),
                lang.pick(["다른 게시물", "Separate post", "別の投稿", "另一帖子"]),
            ),
        };
        let question = match lang {
            Lang::Ko => format!("‘{name}’ 번역을 {origin}에 올릴까요?"),
            Lang::En => format!("Publish ‘{name}’ to {origin}?"),
            Lang::Ja => format!("‘{name}’ の翻訳を {origin} に公開しますか？"),
            Lang::Zh => format!("将‘{name}’的翻译发布到 {origin} 吗？"),
        };
        // Mods shared with the pack, counted before the question asks.
        let share = self
            .mod_share(&job, &web, metadata.loader.clone(), None)
            .await
            .unwrap_or_default();
        let place = match share.as_ref().map(|share| share.identities.len()) {
            Some(mods) if mods > 0 => {
                let mods = crate::prompts::count(mods);
                match lang {
                    Lang::Ko => format!("{place} · 모드별 팩 {mods}개"),
                    Lang::En => format!("{place} · {mods} mod packs"),
                    Lang::Ja => format!("{place} · Mod 別パック {mods}"),
                    Lang::Zh => format!("{place} · 模组单独包 {mods} 个"),
                }
            }
            _ => place.to_owned(),
        };
        self.approve(title, format!("{question}\n{place}")).await?;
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
        let update = previous.is_some();
        self.register(
            &job,
            metadata,
            &web,
            &CancellationToken::new(),
            update,
            share.as_ref().map(|share| (share, &mut lease)),
        )
        .await
    }

    async fn prepare_publication(&self, job: &JobDir) -> Result<PackMetadata, String> {
        if self.is_example(job) || self.is_mock(job) {
            return Err("Tutorial and scripted test jobs cannot be published.".into());
        }
        if job.record.options.map {
            return Err(
                "moru.gg takes translations of modpacks, not of maps. Save a translated copy instead."
                    .into(),
            );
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
            // The same reader as the launcher list and the start prompt.
            let pack = pack_identity(path);
            let modpack_name = pack.name.or_else(|| this.given_name(&job)).ok_or(
                "The selected modpack does not have a usable name. Rename the job, then publish it.",
            )?;
            Ok(PackMetadata {
                modpack_name,
                modpack_version: pack
                    .version
                    .as_deref()
                    .and_then(|version| label(version, 100)),
                curseforge_id: public_project_id(pack.curseforge_id),
                curseforge_file_id: public_project_id(pack.curseforge_file_id),
                loader: pack
                    .loader
                    .as_deref()
                    .and_then(loader_kind)
                    .map(str::to_owned),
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

    /// `approved_mods`: the jars the run's approval named for sharing; the
    /// run shares none when it named none. Mod packs still uploading keep
    /// `lease` until they are done.
    pub(crate) async fn publish_approved(
        &self,
        job: &JobDir,
        approved_mods: Option<&BTreeSet<String>>,
        lease: &mut Lease,
    ) -> Result<Publication, String> {
        if let Some(publication) = self.reusable_publication(job)? {
            return Ok(publication);
        }
        let metadata = self.prepare_publication(job).await?;
        let web = self.web_client(self.web_token().await?)?;
        // Identification failures never hold back the pack itself.
        let share = match approved_mods.filter(|jars| !jars.is_empty()) {
            Some(jars) => self
                .mod_share(job, &web, metadata.loader.clone(), Some(jars))
                .await
                .unwrap_or_default(),
            None => None,
        };
        self.publish_new(
            job,
            metadata,
            &web,
            &CancellationToken::new(),
            share.as_ref().map(|share| (share, lease)),
        )
        .await
    }

    /// The caller must already hold the job lease and have approved
    /// publication; mod packs take that lease along until they are done.
    pub(crate) async fn publish_new(
        &self,
        job: &JobDir,
        metadata: PackMetadata,
        web: &WebClient,
        cancel: &CancellationToken,
        share: Option<(&ModShare, &mut Lease)>,
    ) -> Result<Publication, String> {
        if let Some(publication) = self.reusable_publication(job)? {
            return Ok(publication);
        }
        self.register(job, metadata, web, cancel, false, share)
            .await
    }

    /// Upload and register under an approved lease. An update replaces the
    /// saved receipt only once the site confirms the new version.
    async fn register(
        &self,
        job: &JobDir,
        metadata: PackMetadata,
        web: &WebClient,
        cancel: &CancellationToken,
        update: bool,
        share: Option<(&ModShare, &mut Lease)>,
    ) -> Result<Publication, String> {
        // A lost update response can only add a version to the same pack,
        // so an update may be sent again; a lost first registration may not.
        let uncertain = if update {
            UPDATE_UNCERTAIN
        } else {
            PUBLISH_UNCERTAIN
        };
        if job.record.state != JobState::Completed || self.is_example(job) || self.is_mock(job) {
            return Err("Only completed jobs outside tutorials and tests can be published.".into());
        }
        let publishing = self.busy(crate::updater::Activity::Publishing);
        let dir = job.dir.clone();
        let path = Path::new(&job.record.modpack).to_owned();
        let pending = job.dir.join(PENDING_RECEIPT);
        let origin = self
            .web_origin()
            .ok_or("No web origin is configured.")?
            .to_owned();
        let marker = pending.clone();
        // A translation applied to the instance is read as it was before.
        let _originals = self.lend_originals(job)?;
        blocking(move || {
            check_source(&path)?;
            write_json(&marker, &origin)
        })
        .await?;
        let (share, lease) = share.unzip();
        let mut outcome = match moru_runtime::publish_job(job, metadata, web, cancel, share).await {
            Ok(outcome) => outcome,
            Err(error) if error.may_have_registered() => {
                return Err(format!("{uncertain} {error}"));
            }
            Err(error) => {
                blocking(move || remove_if_present(&pending)).await?;
                return Err(detail(error));
            }
        };
        // Nothing to upload: the first receipt already says what happened.
        if let Some(done) = outcome
            .pending_mods
            .as_ref()
            .and_then(|pending| pending.finished())
        {
            outcome.mods = Some(done);
            outcome.pending_mods = None;
        }
        let facts = PublicationFacts::of(&outcome, web);
        let publication = self
            .validate_receipt(outcome.receipt.pack_id, &outcome.receipt.url, facts)
            .map_err(|error| format!("{uncertain} {error}"))?;
        let this = self.clone();
        let id = job.record.id.clone();
        let result = blocking(move || {
            if dir.canonicalize().map_err(detail)? != dir {
                return Err("The app-owned job directory moved.".into());
            }
            write_json(&dir.join("publication.json"), &publication)?;
            // A valid receipt now takes precedence even if marker cleanup fails.
            let _ = remove_if_present(&pending);
            // A published job's terms go to moru.gg too, once.
            if let Err(error) = this
                .open_job(&id)
                .and_then(|job| this.propose_finished(&job))
            {
                eprintln!("warning: the job's terms will not be offered to moru.gg: {error}");
            }
            Ok(publication)
        })
        .await;
        let mut publication =
            result.map_err(|error| format!("{uncertain} Could not save the receipt: {error}"))?;
        publication.withheld = Some(outcome.withheld);
        // The pack's receipt is kept and returned at once: a crash from here
        // leaves a published job, at most without its mod-pack counts.
        if let (Some(pending), Some(lease)) = (outcome.pending_mods, lease) {
            publication.sharing = true;
            self.share_in_background(
                job,
                &publication,
                pending,
                web,
                lease.hand_over(),
                publishing,
            );
        }
        Ok(publication)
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
        let facts = receipt.facts;
        let mut publication = self.validate_receipt(receipt.pack_id, &receipt.url, facts)?;
        // Unreadable review history surfaces where it is used, not in the list.
        publication.changed = facts.review_revision.is_some_and(|published| {
            Review::new(job)
                .revision()
                .is_ok_and(|current| current != published)
        });
        publication.sharing = self.0.mod_shares.running(&job.record.id);
        Ok(Some(publication))
    }

    pub(crate) fn validate_receipt(
        &self,
        pack_id: String,
        url: &str,
        facts: PublicationFacts,
    ) -> Result<Publication, String> {
        let url = self.pack_page(&pack_id, url)?;
        Ok(Publication {
            url: url.to_string(),
            pack_id,
            facts,
            changed: false,
            sharing: false,
            withheld: None,
        })
    }

    /// `url` checked to be the page of pack `pack_id` on the configured site.
    pub(crate) fn pack_page(&self, pack_id: &str, url: &str) -> Result<Url, String> {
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
        if !safe_id(pack_id) || (!self.is_site_url(&url) && !project) || url.query().is_some() {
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
        if pack != Some("pack") || segments.next() != Some(pack_id) || segments.next().is_some() {
            return Err("The publication link does not point to the registered pack.".into());
        }
        if project {
            let mut loopback = local.expect("projection requires a local origin");
            loopback.set_path(url.path());
            url = loopback;
        }
        Ok(url)
    }

    pub(crate) async fn report_run(
        &self,
        job: &JobDir,
        approved: &Settings,
        failed: usize,
        unsupported: usize,
        hardcoded: &[HardcodedMod],
    ) -> Result<(), String> {
        // The upload confirmation covers counts, and for code-bound text the
        // mod's own short strings (A27). Never attach a local path, a
        // provider error body, a log or a stack.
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
        let untranslatable = approved.report_untranslatable && current.report_untranslatable;
        let files = (untranslatable && unsupported > 0).then(|| {
            (
                ReportKind::Untranslatable,
                "unsupported-source-files",
                format!("{unsupported} source files were unsupported"),
            )
        });
        let hardcoded = if untranslatable { hardcoded } else { &[] };
        if failures.is_none() && files.is_none() && hardcoded.is_empty() {
            return Ok(());
        }
        let Some(token) = self.web_token().await? else {
            return Ok(());
        };
        let web = self.web_client(Some(token))?;
        let cancel = CancellationToken::new();
        let install_id = lock(&self.0.preferences).installation_id;
        let mut reports = Vec::new();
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
            reports.push(report);
        }
        if !hardcoded.is_empty() {
            reports.extend(
                self.hardcoded_reports(job, hardcoded, &web, install_id)
                    .await,
            );
        }
        for report in reports {
            match web.send_report(&report, &cancel).await {
                Ok(_) => {}
                // A v7 server has no report route; a full hour's quota
                // refuses the rest the same way.
                Err(WebError::Http {
                    status: 404 | 429, ..
                }) => return Ok(()),
                // The client refuses only that report; the rest still go.
                Err(WebError::InvalidInput(_)) => {}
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

fn public_project_id(value: Option<u32>) -> Option<u32> {
    value.filter(|&id| id > 0 && i32::try_from(id).is_ok())
}

/// The loader as moru.gg files it, from a launcher's `neoforge-21.1.172`,
/// `Forge 47.2.0` or `fabric-loader-0.16.5`.
fn loader_kind(loader: &str) -> Option<&'static str> {
    loader.split(['-', '_', ' ']).find_map(|token| {
        ["neoforge", "forge", "fabric", "quilt"]
            .into_iter()
            .find(|kind| token.eq_ignore_ascii_case(kind))
    })
}

#[cfg(test)]
mod tests;
