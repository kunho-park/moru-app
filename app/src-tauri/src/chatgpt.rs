//! Native Sign in with ChatGPT for moru, independent of Discord and API keys.

mod inference;
mod oauth;
mod store;
#[cfg(test)]
mod tests;

pub(crate) use inference::ChatGptClient;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use moru_llm::auth::secret::{KeyringBackend, SecretBackend};
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, watch};
use uuid::Uuid;

use crate::{Shell, lock};
use oauth::{CallbackResult, IdentityError, TokenError, TokenResponse};
use store::Store;

const LOGIN_CANCELLED: &str =
    "ChatGPT 로그인을 완료하지 않았어요. 사용 권한은 다시 로그인해서 설정할 수 있어요.";
const LOGIN_REVOCATION_UNCONFIRMED: &str = "로그인 결과를 모루에 저장하지 않았어요. ChatGPT에서 권한이 해제됐는지는 확인하지 못했어요. ChatGPT 설정에서 모루 연결을 확인해 주세요.";
const NEEDS_SIGN_IN: &str = "ChatGPT에 다시 로그인해 주세요.";
const CONSENT_REQUIRED: &str = "ChatGPT 요금제 사용을 허용한 뒤 다시 시도해 주세요.";
const WRONG_ACCOUNT: &str =
    "다른 ChatGPT 계정으로 로그인했어요. 원래 계정을 선택하거나 새 계정으로 추가해 주세요.";
const ACCOUNT_CHANGED: &str =
    "ChatGPT 연결이 바뀌었어요. 사용할 계정을 확인하고 다시 시도해 주세요.";
const STORE_FAILED: &str = "ChatGPT 연결 정보를 안전하게 저장하거나 읽을 수 없어요.";
const SIGNING_OUT: &str = "ChatGPT에서 로그아웃 중이에요.";
const SIGNING_IN: &str = "ChatGPT 로그인이 진행 중이에요. 먼저 로그인을 끝내거나 취소해 주세요.";
const MAX_PROFILES: usize = 24;
const RECENT_CANCELS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatGptAccount {
    Unavailable,
    SignedOut,
    SigningIn,
    NeedsConsent,
    Connected,
}

#[derive(Serialize)]
pub struct ChatGptProfile {
    id: String,
    label: String,
    active: bool,
}

#[derive(Clone)]
pub(crate) struct ChatGpt(Arc<Inner>);

struct Inner {
    enabled: bool,
    http: Client,
    data: PathBuf,
    secrets: Arc<dyn SecretBackend>,
    attempts: StdMutex<LoginAttempts>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    loaded: Option<Loaded>,
    logout: Option<Arc<Completion>>,
}

#[derive(Default)]
struct LoginAttempts {
    active: Option<Arc<Login>>,
    cancelled: VecDeque<Uuid>,
}

impl LoginAttempts {
    fn cancel(&mut self, id: Uuid) -> Option<Arc<Login>> {
        // Cancel and login are separate IPC requests and can arrive out of order.
        if !self.cancelled.contains(&id) {
            if self.cancelled.len() == RECENT_CANCELS {
                self.cancelled.pop_front();
            }
            self.cancelled.push_back(id);
        }
        let login = self.active.as_ref().filter(|login| login.id == Some(id))?;
        login.request_cancel();
        Some(Arc::clone(login))
    }
}

type AccountResult = Result<ChatGptAccount, String>;

struct Completion(watch::Sender<Option<AccountResult>>);

impl Completion {
    fn new() -> Self {
        Self(watch::Sender::new(None))
    }

    async fn wait(&self) -> AccountResult {
        let mut result = self.0.subscribe();
        let result = result
            .wait_for(Option::is_some)
            .await
            .map_err(|_| oauth::LOGIN_FAILED)?;
        result
            .as_ref()
            .cloned()
            .ok_or_else(|| oauth::LOGIN_FAILED.to_owned())?
    }

    fn finish(&self, result: AccountResult) {
        self.0.send_replace(Some(result));
    }
}

const PENDING: u8 = 0;
const CANCELLED: u8 = 1;
const COMPLETING: u8 = 2;

struct Login {
    id: Option<Uuid>,
    phase: AtomicU8,
    cancel: watch::Sender<bool>,
    completion: Completion,
}

impl Login {
    fn new(id: Option<Uuid>) -> Self {
        Self {
            id,
            phase: AtomicU8::new(PENDING),
            cancel: watch::Sender::new(false),
            completion: Completion::new(),
        }
    }

    fn cancelled(&self) -> bool {
        self.phase.load(Ordering::Acquire) == CANCELLED
    }

    fn request_cancel(&self) {
        if self
            .phase
            .compare_exchange(PENDING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.cancel.send_replace(true);
        }
    }

    fn begin_completion(&self) -> bool {
        self.phase
            .compare_exchange(PENDING, COMPLETING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    async fn wait_for_cancel(&self) {
        let mut cancel = self.cancel.subscribe();
        let _ = cancel.wait_for(|cancelled| *cancelled).await;
    }
}

struct CancelOnDrop(Arc<Login>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request_cancel();
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Bundle {
    host: Uuid,
    active: Option<Uuid>,
    profiles: Vec<Profile>,
    pending: Option<PendingClient>,
}

impl Bundle {
    fn new() -> Self {
        Self {
            host: Uuid::new_v4(),
            active: None,
            profiles: Vec::new(),
            pending: None,
        }
    }

    fn active(&self) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|profile| Some(profile.id) == self.active)
    }

    fn status(&self) -> ChatGptAccount {
        self.active()
            .map_or(ChatGptAccount::SignedOut, Profile::status)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct PendingClient {
    client: String,
    new_account: bool,
    expires: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    id: Uuid,
    client: String,
    subject: String,
    label: String,
    session: Option<Session>,
}

impl Profile {
    fn status(&self) -> ChatGptAccount {
        self.session
            .as_ref()
            .map_or(ChatGptAccount::SignedOut, Session::status)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Session {
    generation: Uuid,
    id_token: Arc<str>,
    nonce: String,
    identity_expires: u64,
    tokens: Tokens,
    // If a refresh returns an ID token, do not use the rotated credentials
    // until it verifies. Persist the replacement before fetching public keys.
    rotation: Option<Rotation>,
}

impl Session {
    fn status(&self) -> ChatGptAccount {
        let now = oauth::now();
        if self.tokens.can_invoke() {
            if self.tokens.expires > now || self.tokens.refresh.is_some() || self.rotation.is_some()
            {
                ChatGptAccount::Connected
            } else {
                ChatGptAccount::SignedOut
            }
        } else if self.identity_expires > now || self.tokens.refresh.is_some() {
            ChatGptAccount::NeedsConsent
        } else {
            ChatGptAccount::SignedOut
        }
    }

    fn refresh(&self) -> Option<&str> {
        match &self.rotation {
            Some(rotation) => rotation.tokens.refresh.as_deref(),
            None => self.tokens.refresh.as_deref(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Rotation {
    id_token: Arc<str>,
    received: u64,
    tokens: Tokens,
}

#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    access: Option<Arc<str>>,
    refresh: Option<String>,
    expires: u64,
    #[serde(default)]
    refresh_after: u64,
    scopes: String,
}

impl Tokens {
    fn read(
        response: TokenResponse,
        received: u64,
        previous_scopes: &str,
    ) -> (Self, Option<Arc<str>>) {
        let refresh_after = response.refresh_after();
        let tokens = Self {
            access: response.access_token.map(Arc::from),
            refresh: response.refresh_token,
            expires: received.saturating_add(response.expires_in.unwrap_or_default()),
            refresh_after,
            scopes: response.scope.unwrap_or_else(|| previous_scopes.to_owned()),
        };
        (tokens, response.id_token.map(Arc::from))
    }

    fn can_invoke(&self) -> bool {
        let mut direct = false;
        let mut invoke = false;
        for scope in self.scopes.split_ascii_whitespace() {
            direct |= scope == oauth::DIRECT;
            invoke |= scope == oauth::INVOKE;
        }
        direct && invoke && self.access.is_some()
    }
}

struct Loaded {
    store: Arc<Store>,
    bundle: Arc<Bundle>,
    dirty: bool,
    // Only the active generation owns a sender. Dropping it stops in-flight
    // catalog and inference consumers; turning over a bearer's value does not.
    admission: Option<(Uuid, watch::Sender<()>)>,
}

impl Loaded {
    fn change(&mut self) -> &mut Bundle {
        self.dirty = true;
        Arc::make_mut(&mut self.bundle)
    }

    async fn flush(&mut self) -> Result<(), String> {
        if self.dirty {
            let store = Arc::clone(&self.store);
            let bundle = Arc::clone(&self.bundle);
            tokio::task::spawn_blocking(move || store.save(&bundle))
                .await
                .map_err(|_| STORE_FAILED)??;
            self.dirty = false;
        }
        Ok(())
    }

    fn admission(&mut self, generation: Uuid) -> watch::Receiver<()> {
        if self
            .admission
            .as_ref()
            .is_none_or(|(current, _)| *current != generation)
        {
            self.admission = Some((generation, watch::Sender::new(())));
        }
        self.admission
            .as_ref()
            .expect("admission set above")
            .1
            .subscribe()
    }
}

pub(super) struct Grant {
    generation: Uuid,
    token: Arc<str>,
    admission: watch::Receiver<()>,
}

impl Grant {
    pub(super) fn generation(&self) -> Uuid {
        self.generation
    }

    pub(super) fn authorize(&self, request: RequestBuilder) -> RequestBuilder {
        // reqwest sets its Authorization header's sensitive bit.
        request.bearer_auth(self.token.as_ref())
    }

    pub(super) async fn cancelled(&self) {
        let _ = self.admission.clone().changed().await;
    }

    pub(super) fn redact(&self, text: &mut String) {
        if self.contains_secret(text) {
            *text = text.replace(self.token.as_ref(), "[redacted]");
        }
    }

    pub(super) fn contains_secret(&self, text: &str) -> bool {
        text.contains(self.token.as_ref())
    }

    pub(super) fn safe_output_prefix(&self, text: &str) -> usize {
        let token = self.token.as_bytes();
        for len in (1..=text.len().min(token.len().saturating_sub(1))).rev() {
            if text.as_bytes().ends_with(&token[..len]) {
                return text.len() - len;
            }
        }
        text.len()
    }

    #[cfg(test)]
    pub(super) fn test_fixture(token: &'static str) -> Self {
        static ACTIVE: std::sync::LazyLock<watch::Sender<()>> =
            std::sync::LazyLock::new(|| watch::Sender::new(()));
        Self {
            generation: Uuid::nil(),
            token: Arc::from(token),
            admission: ACTIVE.subscribe(),
        }
    }
}

struct LoginTarget {
    profile: Option<Uuid>,
    subject: Option<String>,
    client: Option<String>,
    hint: Option<Arc<str>>,
    host: Uuid,
    consent: bool,
    new_account: bool,
}

struct Candidate {
    profile: Option<Uuid>,
    client: String,
    identity: oauth::Identity,
    session: Session,
}

enum LoginResult {
    Candidate(Box<Candidate>),
    Pending(PendingClient),
    ClearPending,
    Failed(String),
    Cancelled,
    RevocationUnconfirmed,
}

impl ChatGpt {
    pub(crate) fn new(enabled: bool, data: PathBuf, http: Client) -> Self {
        Self::with_store(enabled, data, http, Arc::new(KeyringBackend))
    }

    fn with_store(
        enabled: bool,
        data: PathBuf,
        http: Client,
        secrets: Arc<dyn SecretBackend>,
    ) -> Self {
        Self(Arc::new(Inner {
            enabled,
            data,
            http,
            secrets,
            attempts: StdMutex::new(LoginAttempts::default()),
            state: Mutex::new(State::default()),
        }))
    }

    pub(crate) fn configured(&self) -> bool {
        self.0.enabled
    }

    pub(super) fn http(&self) -> &Client {
        &self.0.http
    }

    async fn loaded<'a>(&self, state: &'a mut State) -> Result<&'a mut Loaded, String> {
        if state.loaded.is_none() {
            let data = self.0.data.clone();
            let secrets = Arc::clone(&self.0.secrets);
            let (store, bundle) = tokio::task::spawn_blocking(move || Store::open(&data, secrets))
                .await
                .map_err(|_| STORE_FAILED)??;
            let dirty = bundle.is_none();
            state.loaded = Some(Loaded {
                store: Arc::new(store),
                bundle: Arc::new(bundle.unwrap_or_else(Bundle::new)),
                dirty,
                admission: None,
            });
        }
        state.loaded.as_mut().ok_or(STORE_FAILED.into())
    }

    pub(crate) async fn account(&self) -> AccountResult {
        if !self.configured() {
            return Ok(ChatGptAccount::Unavailable);
        }
        let mut state = self.0.state.lock().await;
        if let Some(logout) = state.logout.clone() {
            drop(state);
            return logout.wait().await;
        }
        if lock(&self.0.attempts).active.is_some() {
            return Ok(ChatGptAccount::SigningIn);
        }
        let loaded = self.loaded(&mut state).await?;
        if loaded.dirty && !loaded.bundle.profiles.is_empty() {
            loaded.flush().await?;
        }
        Ok(loaded.bundle.status())
    }

    pub(crate) async fn profiles(&self) -> Result<Vec<ChatGptProfile>, String> {
        if !self.configured() {
            return Ok(Vec::new());
        }
        let mut state = self.0.state.lock().await;
        let loaded = self.loaded(&mut state).await?;
        if loaded.dirty && !loaded.bundle.profiles.is_empty() {
            loaded.flush().await?;
        }
        Ok(loaded
            .bundle
            .profiles
            .iter()
            .map(|profile| ChatGptProfile {
                id: profile.id.to_string(),
                label: profile.label.clone(),
                active: loaded.bundle.active == Some(profile.id),
            })
            .collect())
    }

    pub(crate) async fn login(
        &self,
        shell: Arc<dyn Shell>,
        attempt_id: Uuid,
        profile: Option<String>,
        new_account: bool,
    ) -> AccountResult {
        self.start_login(
            move |url| shell.open_browser(&url),
            Some(attempt_id),
            profile,
            new_account,
        )
        .await
    }

    pub(crate) async fn login_manual(
        &self,
        launch: impl FnOnce(url::Url) -> Result<(), String> + Send + 'static,
        profile: Option<String>,
        new_account: bool,
    ) -> AccountResult {
        self.start_login(launch, None, profile, new_account).await
    }

    async fn start_login(
        &self,
        launch: impl FnOnce(url::Url) -> Result<(), String> + Send + 'static,
        attempt_id: Option<Uuid>,
        profile: Option<String>,
        new_account: bool,
    ) -> AccountResult {
        if !self.configured() {
            return Ok(ChatGptAccount::Unavailable);
        }
        let profile = profile
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| "저장된 ChatGPT 계정을 확인해 주세요.")?;
        if new_account && profile.is_some() {
            return Err("새 ChatGPT 계정을 추가하려면 기존 계정 선택을 해제해 주세요.".into());
        }
        let waiter = {
            let state = self.0.state.lock().await;
            if state.logout.is_some() {
                return Err(SIGNING_OUT.into());
            }
            let mut attempts = lock(&self.0.attempts);
            if attempts.active.is_some() {
                return Ok(ChatGptAccount::SigningIn);
            }
            if attempt_id.is_some_and(|id| attempts.cancelled.contains(&id)) {
                None
            } else {
                let login = Arc::new(Login::new(attempt_id));
                attempts.active = Some(Arc::clone(&login));
                Some(CancelOnDrop(login))
            }
        };
        let Some(waiter) = waiter else {
            return self.account().await;
        };
        let this = self.clone();
        let attempt = Arc::clone(&waiter.0);
        tokio::spawn(async move {
            let outcome = this.sign_in(&attempt, launch, profile, new_account).await;
            this.finish_login(&attempt, outcome).await;
        });
        waiter.0.completion.wait().await
    }

    async fn login_target(
        &self,
        attempt: &Login,
        profile: Option<Uuid>,
        new_account: bool,
    ) -> Result<LoginTarget, String> {
        let mut state = self.0.state.lock().await;
        if attempt.cancelled() {
            return Err(LOGIN_CANCELLED.into());
        }
        let loaded = self.loaded(&mut state).await?;
        if attempt.cancelled() {
            return Err(LOGIN_CANCELLED.into());
        }
        // Persist the installation-specific host before its first authorization.
        loaded.flush().await?;
        let bundle = &loaded.bundle;
        let target = match (profile, new_account) {
            (Some(id), _) => Some(
                bundle
                    .profiles
                    .iter()
                    .find(|profile| profile.id == id)
                    .ok_or("저장된 ChatGPT 계정을 찾지 못했어요.")?,
            ),
            (None, false) => bundle.active(),
            (None, true) => None,
        };
        if let Some(target) = target {
            return Ok(LoginTarget {
                profile: Some(target.id),
                subject: Some(target.subject.clone()),
                client: Some(target.client.clone()),
                hint: target
                    .session
                    .as_ref()
                    .map(|session| Arc::clone(&session.id_token)),
                host: bundle.host,
                consent: target.status() == ChatGptAccount::NeedsConsent,
                new_account,
            });
        }
        if bundle.profiles.len() >= MAX_PROFILES {
            return Err("모루에 저장할 수 있는 ChatGPT 계정 수에 도달했어요.".into());
        }
        let pending = bundle
            .pending
            .as_ref()
            .filter(|pending| pending.expires > oauth::now() && pending.new_account == new_account);
        Ok(LoginTarget {
            profile: None,
            subject: None,
            client: pending.map(|pending| pending.client.clone()),
            hint: None,
            host: bundle.host,
            consent: false,
            new_account,
        })
    }

    async fn sign_in(
        &self,
        attempt: &Arc<Login>,
        launch: impl FnOnce(url::Url) -> Result<(), String> + Send + 'static,
        profile: Option<Uuid>,
        new_account: bool,
    ) -> LoginResult {
        let target = match self.login_target(attempt, profile, new_account).await {
            Ok(target) => target,
            Err(error) => return LoginResult::Failed(error),
        };
        if attempt.cancelled() {
            return LoginResult::Cancelled;
        }
        // Explicit no-browser callers can display the fresh authorization URL,
        // never an ID token or an email hint from a saved account.
        let hint = attempt.id.and(target.hint.as_deref());
        let auth = match oauth::Authorization::start(
            target.host,
            target.client.as_deref(),
            hint,
            target.consent,
        )
        .await
        {
            Ok(auth) => auth,
            Err(error) => return LoginResult::Failed(error.into()),
        };
        let oauth::Authorization {
            url,
            callback,
            nonce,
            verifier,
            redirect_uri,
        } = auth;
        let launch_attempt = Arc::clone(attempt);
        let mut opened =
            tokio::task::spawn_blocking(move || !launch_attempt.cancelled() && launch(url).is_ok());
        // Listen even if the system opener has not returned. A valid callback
        // can arrive before it does; cancellation need not wait for either.
        let result = {
            let callback = callback.wait();
            tokio::pin!(callback);
            let mut opening = true;
            loop {
                tokio::select! {
                    biased;
                    _ = attempt.wait_for_cancel() => return LoginResult::Cancelled,
                    result = &mut opened, if opening => {
                        if !matches!(result, Ok(true)) {
                            return LoginResult::Failed(
                                "ChatGPT 로그인 페이지를 브라우저에서 열지 못했어요.".into(),
                            );
                        }
                        opening = false;
                    }
                    result = &mut callback => break result,
                }
            }
        };
        let (code, client) = match result {
            Ok(CallbackResult::Code { code, client }) => (code, client),
            Ok(CallbackResult::Denied) => return LoginResult::Failed(LOGIN_CANCELLED.into()),
            Err(error) => return LoginResult::Failed(error.into()),
        };
        if attempt.cancelled() {
            return LoginResult::Cancelled;
        }
        // Once sent, wait for the bounded exchange even if cancellation wins.
        // A late renewable session is revoked; it can never become active.
        let response =
            match oauth::exchange(self.http(), &client, &code, &redirect_uri, &verifier).await {
                Ok(response) => response,
                Err(TokenError::InvalidCode) if target.profile.is_none() => {
                    return LoginResult::Pending(PendingClient {
                        client,
                        new_account: target.new_account,
                        expires: oauth::now().saturating_add(20 * 60),
                    });
                }
                Err(TokenError::InvalidClient)
                    if target.profile.is_none() && target.client.is_some() =>
                {
                    return LoginResult::ClearPending;
                }
                Err(error) => return LoginResult::Failed(error.text().into()),
            };
        let received = oauth::now();
        let identity = if attempt.cancelled() {
            Err(IdentityError::Invalid)
        } else if let Some(token) = response.id_token.as_deref() {
            tokio::select! {
                biased;
                _ = attempt.wait_for_cancel() => Err(IdentityError::Invalid),
                identity = oauth::verify(self.http(), token, &client, oauth::NonceProof::Initial(&nonce), received) => identity,
            }
        } else {
            Err(IdentityError::Invalid)
        };
        let expected_subject = target.subject.as_deref();
        let validation = match identity {
            Ok(identity) if expected_subject.is_some_and(|subject| subject != identity.subject) => {
                Err(WRONG_ACCOUNT)
            }
            Ok(identity) => response
                .validate(false)
                .map(|()| identity)
                .map_err(TokenError::text),
            Err(IdentityError::Invalid) => Err(oauth::INVALID_IDENTITY),
            Err(IdentityError::KeysUnavailable) => Err(TokenError::Temporary.text()),
        };
        let identity = match validation {
            Ok(identity) => identity,
            Err(error) => {
                let revoked =
                    oauth::revoke(self.http(), &client, response.refresh_token.as_deref()).await;
                if attempt.cancelled() && !revoked {
                    return LoginResult::RevocationUnconfirmed;
                }
                return LoginResult::Failed(error.into());
            }
        };
        let (tokens, Some(id_token)) = Tokens::read(response, received, "") else {
            return LoginResult::Failed(oauth::INVALID_IDENTITY.into());
        };
        LoginResult::Candidate(Box::new(Candidate {
            profile: target.profile,
            client,
            session: Session {
                generation: Uuid::new_v4(),
                id_token,
                identity_expires: identity.expires,
                nonce,
                tokens,
                rotation: None,
            },
            identity,
        }))
    }

    async fn finish_login(&self, attempt: &Login, outcome: LoginResult) {
        let mut state = self.0.state.lock().await;
        let result = if !attempt.begin_completion() {
            let revoked = match outcome {
                LoginResult::Candidate(candidate) => {
                    drop(state);
                    let revoked =
                        oauth::revoke(self.http(), &candidate.client, candidate.session.refresh())
                            .await;
                    state = self.0.state.lock().await;
                    revoked
                }
                LoginResult::RevocationUnconfirmed => false,
                _ => true,
            };
            if revoked {
                Ok(state
                    .loaded
                    .as_ref()
                    .map_or(ChatGptAccount::SignedOut, |loaded| loaded.bundle.status()))
            } else {
                Err(LOGIN_REVOCATION_UNCONFIRMED.into())
            }
        } else {
            match (outcome, state.loaded.as_mut()) {
                (LoginResult::Candidate(candidate), Some(loaded)) => {
                    Self::accept(loaded, *candidate).await
                }
                (LoginResult::Pending(pending), Some(loaded)) => {
                    loaded.change().pending = Some(pending);
                    loaded
                        .flush()
                        .await
                        .and(Err(TokenError::InvalidCode.text().into()))
                }
                (LoginResult::ClearPending, Some(loaded)) => {
                    loaded.change().pending = None;
                    loaded
                        .flush()
                        .await
                        .and(Err(TokenError::InvalidClient.text().into()))
                }
                (LoginResult::RevocationUnconfirmed, _) => Err(LOGIN_REVOCATION_UNCONFIRMED.into()),
                (LoginResult::Failed(error), _) => Err(error),
                (LoginResult::Cancelled, _) => Ok(ChatGptAccount::SignedOut),
                _ => Err(STORE_FAILED.into()),
            }
        };
        lock(&self.0.attempts).active = None;
        attempt.completion.finish(result);
    }

    async fn accept(loaded: &mut Loaded, candidate: Candidate) -> AccountResult {
        let id = candidate.profile.unwrap_or_else(Uuid::new_v4);
        let bundle = loaded.change();
        if let Some(profile) = bundle.profiles.iter_mut().find(|profile| profile.id == id) {
            if profile.client != candidate.client || profile.subject != candidate.identity.subject {
                return Err(WRONG_ACCOUNT.into());
            }
            profile.session = Some(candidate.session);
        } else {
            if candidate.profile.is_some() {
                return Err(ACCOUNT_CHANGED.into());
            }
            let label = candidate
                .identity
                .label
                .as_deref()
                .unwrap_or("ChatGPT")
                .trim();
            let id_text = id.simple().to_string();
            bundle.profiles.push(Profile {
                id,
                client: candidate.client,
                subject: candidate.identity.subject,
                label: format!("{label} · {}", &id_text[..8]),
                session: Some(candidate.session),
            });
        }
        bundle.active = Some(id);
        bundle.pending = None;
        loaded.admission = None;
        loaded.flush().await?;
        Ok(loaded.bundle.status())
    }

    pub(crate) async fn cancel(&self, attempt_id: Uuid) -> AccountResult {
        if !self.configured() {
            return Ok(ChatGptAccount::Unavailable);
        }
        let login = lock(&self.0.attempts).cancel(attempt_id);
        if let Some(login) = login {
            login.completion.wait().await
        } else {
            self.account().await
        }
    }

    pub(crate) async fn logout(&self) -> AccountResult {
        if !self.configured() {
            return Ok(ChatGptAccount::Unavailable);
        }
        let mut state = self.0.state.lock().await;
        if let Some(logout) = state.logout.clone() {
            drop(state);
            return logout.wait().await;
        }
        if lock(&self.0.attempts).active.is_some() {
            return Err(SIGNING_IN.into());
        }
        if let Some(loaded) = &mut state.loaded {
            loaded.admission = None;
        }
        let logout = Arc::new(Completion::new());
        state.logout = Some(Arc::clone(&logout));
        drop(state);
        let this = self.clone();
        let done = Arc::clone(&logout);
        tokio::spawn(async move {
            let mut state = this.0.state.lock().await;
            let result = match this.loaded(&mut state).await {
                Ok(loaded) => this.sign_out(loaded).await,
                Err(error) => Err(error),
            };
            state.logout = None;
            done.finish(result);
        });
        logout.wait().await
    }

    async fn sign_out(&self, loaded: &mut Loaded) -> AccountResult {
        let Some(active) = loaded.bundle.active() else {
            return Ok(ChatGptAccount::SignedOut);
        };
        let Some(session) = &active.session else {
            loaded.flush().await?;
            return Ok(ChatGptAccount::SignedOut);
        };
        let id = active.id;
        let revoked = oauth::revoke(self.http(), &active.client, session.refresh()).await;
        if let Some(profile) = loaded
            .change()
            .profiles
            .iter_mut()
            .find(|profile| profile.id == id)
        {
            profile.session = None;
        }
        loaded.flush().await?;
        if !revoked {
            return Err(oauth::REVOCATION_UNCONFIRMED.into());
        }
        Ok(ChatGptAccount::SignedOut)
    }

    pub(super) async fn grant(&self) -> Result<Grant, String> {
        self.request_grant(None).await
    }

    pub(super) async fn grant_for(&self, generation: Uuid) -> Result<Grant, String> {
        self.request_grant(Some(generation)).await
    }

    async fn request_grant(&self, generation: Option<Uuid>) -> Result<Grant, String> {
        if !self.configured() {
            return Err(NEEDS_SIGN_IN.into());
        }
        // A cancelled caller does not abandon a possibly consumed refresh token.
        let this = self.clone();
        tokio::spawn(async move { this.prepare_grant(generation).await })
            .await
            .map_err(|_| STORE_FAILED)?
    }

    async fn prepare_grant(&self, expected: Option<Uuid>) -> Result<Grant, String> {
        let mut state = self.0.state.lock().await;
        if state.logout.is_some() {
            return Err(SIGNING_OUT.into());
        }
        let loaded = self.loaded(&mut state).await?;
        let profile = loaded.bundle.active().ok_or(NEEDS_SIGN_IN)?;
        let id = profile.id;
        let session = profile.session.as_ref().ok_or(NEEDS_SIGN_IN)?;
        let generation = session.generation;
        if expected.is_some_and(|expected| expected != generation) {
            return Err(ACCOUNT_CHANGED.into());
        }
        if !session.tokens.can_invoke() {
            return Err(CONSENT_REQUIRED.into());
        }
        loaded.flush().await?;
        self.finish_rotation(loaded, id).await?;
        if let Some(session) = loaded
            .bundle
            .active()
            .and_then(|profile| profile.session.as_ref())
            && session.tokens.can_invoke()
            && session.tokens.expires <= oauth::now().saturating_add(60)
            && session.tokens.refresh.is_some()
            && session.tokens.refresh_after <= oauth::now()
        {
            self.refresh(loaded, id).await?;
        }
        let session = loaded
            .bundle
            .active()
            .and_then(|profile| profile.session.as_ref())
            .ok_or(NEEDS_SIGN_IN)?;
        if !session.tokens.can_invoke() {
            return Err(CONSENT_REQUIRED.into());
        }
        if session.tokens.expires <= oauth::now() {
            return Err(NEEDS_SIGN_IN.into());
        }
        let token = Arc::clone(session.tokens.access.as_ref().ok_or(NEEDS_SIGN_IN)?);
        Ok(Grant {
            generation,
            token,
            admission: loaded.admission(generation),
        })
    }

    async fn refresh(&self, loaded: &mut Loaded, id: Uuid) -> Result<(), String> {
        let active = loaded.bundle.active().ok_or(NEEDS_SIGN_IN)?;
        let session = active.session.as_ref().ok_or(NEEDS_SIGN_IN)?;
        let generation = session.generation;
        let refresh = session.tokens.refresh.as_deref().ok_or(NEEDS_SIGN_IN)?;
        let reply = match oauth::rotate(self.http(), &active.client, refresh).await {
            Ok(reply) => reply,
            Err(TokenError::Unusable) => {
                Self::clear(loaded, generation).await?;
                return Err(TokenError::Unusable.text().into());
            }
            Err(error) => return Err(error.text().into()),
        };
        let received = oauth::now();
        if let Err(error) = reply.validate(true) {
            let _ =
                oauth::revoke(self.http(), &active.client, reply.refresh_token.as_deref()).await;
            Self::clear(loaded, generation).await?;
            return Err(error.text().into());
        }
        let (tokens, identity) = Tokens::read(reply, received, &session.tokens.scopes);
        let session = Self::session_mut(loaded, id)?;
        if let Some(id_token) = identity {
            session.rotation = Some(Rotation {
                id_token,
                received,
                tokens,
            });
        } else {
            session.tokens = tokens;
            if !session.tokens.can_invoke() {
                loaded.admission = None;
            }
        }
        loaded.flush().await?;
        self.finish_rotation(loaded, id).await
    }

    async fn finish_rotation(&self, loaded: &mut Loaded, id: Uuid) -> Result<(), String> {
        let active = loaded.bundle.active().ok_or(NEEDS_SIGN_IN)?;
        let session = active.session.as_ref().ok_or(NEEDS_SIGN_IN)?;
        let Some(rotation) = &session.rotation else {
            return Ok(());
        };
        let verified = oauth::verify(
            self.http(),
            &rotation.id_token,
            &active.client,
            oauth::NonceProof::Refresh(&session.nonce),
            rotation.received,
        )
        .await;
        let identity = match verified {
            Ok(identity) if identity.subject == active.subject => identity,
            Err(IdentityError::KeysUnavailable) => return Err(TokenError::Temporary.text().into()),
            _ => {
                let generation = session.generation;
                let _ = oauth::revoke(
                    self.http(),
                    &active.client,
                    rotation.tokens.refresh.as_deref(),
                )
                .await;
                Self::clear(loaded, generation).await?;
                return Err(oauth::INVALID_IDENTITY.into());
            }
        };
        let session = Self::session_mut(loaded, id)?;
        let rotation = session.rotation.take().ok_or(NEEDS_SIGN_IN)?;
        session.identity_expires = identity.expires;
        session.id_token = rotation.id_token;
        session.tokens = rotation.tokens;
        if !session.tokens.can_invoke() {
            loaded.admission = None;
        }
        loaded.flush().await
    }

    fn session_mut(loaded: &mut Loaded, id: Uuid) -> Result<&mut Session, String> {
        loaded
            .change()
            .profiles
            .iter_mut()
            .find(|profile| profile.id == id)
            .and_then(|profile| profile.session.as_mut())
            .ok_or(NEEDS_SIGN_IN.into())
    }

    async fn clear(loaded: &mut Loaded, generation: Uuid) -> Result<(), String> {
        if let Some(index) = loaded.bundle.profiles.iter().position(|profile| {
            profile
                .session
                .as_ref()
                .is_some_and(|session| session.generation == generation)
        }) {
            if loaded
                .admission
                .as_ref()
                .is_some_and(|(current, _)| *current == generation)
            {
                loaded.admission = None;
            }
            loaded.change().profiles[index].session = None;
            loaded.flush().await?;
        }
        Ok(())
    }
}
