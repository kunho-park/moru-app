//! ChatGPT through the sign-in the Codex CLI uses, which every ChatGPT plan
//! includes. The login is moru's own, in this app's keychain entries: another
//! program's is never looked at.

#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moru_agent::model::EventBoxStream;
use moru_llm::auth::secret::{KeyringBackend, SecretBackend};
use moru_llm::auth::{
    AuthError, AuthStore, LoginOptions, OAuthCredentials, Pacing, ResolvedCredential,
};
use moru_llm::catalog::Thinking;
use moru_llm::http::Failure;
use moru_llm::retry::{self, Flag};
use moru_llm::wire::openai_codex::list_models;
use moru_llm::{AssistantMessage, Client, Effort, Event, Model, Request, catalog};
use serde::Serialize;
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use url::Url;
use uuid::Uuid;

use crate::models::plan::{self, CODEX_PROVIDER, PlanModel};
use crate::models::{redact_event, redact_message};
use crate::signin::{Attempts, Cause, Login, Problem};
use crate::{keychain_entry, lock};

const LOGIN_WAIT: Duration = Duration::from_secs(300);

const UNAVAILABLE: Problem = Problem::new(
    Cause::Failed,
    "이 앱에서는 ChatGPT 요금제를 연결할 수 없어요.",
);
const FAILED: Problem = Problem::new(
    Cause::Failed,
    "ChatGPT (Codex) 로그인을 마치지 못했어요. 다시 시도해 주세요.",
);
const DENIED: Problem = Problem::new(
    Cause::Denied,
    "ChatGPT (Codex) 로그인을 완료하지 않았어요. 다시 로그인할 수 있어요.",
);
const LOGIN_CANCELLED: Problem =
    Problem::new(Cause::Cancelled, "ChatGPT (Codex) 로그인을 취소했어요.");
const TIMED_OUT: Problem = Problem::new(
    Cause::TimedOut,
    "ChatGPT (Codex) 로그인 시간이 지났어요. 다시 시도해 주세요.",
);
const NO_BROWSER: Problem = Problem::new(
    Cause::Browser,
    "ChatGPT (Codex) 로그인 페이지를 브라우저에서 열지 못했어요.",
);
const UNVERIFIED: Problem = Problem::new(
    Cause::Unverified,
    "ChatGPT (Codex)의 로그인 응답을 확인하지 못했어요. 다시 로그인해 주세요.",
);
const NO_KEYCHAIN: Problem = Problem::new(
    Cause::Keychain,
    "ChatGPT (Codex) 연결을 저장할 운영체제의 키 저장소를 열지 못했어요. 잠금을 풀고 다시 시도해 주세요.",
);
const NO_STORAGE: Problem = Problem::new(
    Cause::Storage,
    "ChatGPT (Codex) 연결 정보를 읽거나 저장하지 못했어요.",
);
const UNREACHABLE: Problem = Problem::new(
    Cause::Network,
    "ChatGPT에 연결하지 못했어요. 인터넷 연결을 확인하고 다시 시도해 주세요.",
);
const NOT_ELIGIBLE: Problem = Problem::new(
    Cause::NotEligible,
    "이 ChatGPT 계정, 워크스페이스나 지역에서는 Codex를 사용할 수 없어요. 다른 계정으로 로그인해 주세요.",
);
const NEEDS_SIGN_IN: Problem = Problem::new(Cause::Expired, "ChatGPT (Codex)에 로그인해 주세요.");
const EXPIRED: Problem = Problem::new(
    Cause::Expired,
    "ChatGPT (Codex) 로그인이 만료됐어요. 다시 로그인해 주세요.",
);
const UNREVOKED: Problem = Problem::new(
    Cause::Unrevoked,
    "모루에서 ChatGPT (Codex) 연결을 지웠어요. OpenAI에서 로그인이 끝났는지는 확인하지 못했어요. ChatGPT 설정에서 확인해 주세요.",
);
const ACCOUNT_CHANGED: Problem = Problem::new(
    Cause::Changed,
    "ChatGPT (Codex) 연결이 바뀌었어요. 사용할 계정을 확인하고 다시 시도해 주세요.",
);
const SIGNING_IN: Problem = Problem::new(
    Cause::Busy,
    "ChatGPT (Codex) 로그인이 진행 중이에요. 먼저 로그인을 끝내거나 취소해 주세요.",
);

/// Why a login or its tokens could not be had, without the server's words: an
/// answer may repeat what it was sent.
impl From<AuthError> for Problem {
    fn from(error: AuthError) -> Self {
        match error {
            // How OpenAI says a workspace has Codex turned off.
            AuthError::Denied(reason) if reason.contains("missing_codex_entitlement") => {
                NOT_ELIGIBLE
            }
            AuthError::Denied(_) => DENIED,
            AuthError::Timeout(_) => TIMED_OUT,
            AuthError::Cancelled => LOGIN_CANCELLED,
            AuthError::NotLoggedIn { .. } => NEEDS_SIGN_IN,
            AuthError::Expired { .. } => EXPIRED,
            AuthError::Keychain(_) => NO_KEYCHAIN,
            AuthError::Io(_) => NO_STORAGE,
            AuthError::StateMismatch | AuthError::Invalid(_) => UNVERIFIED,
            AuthError::Http { status, .. } => answered(status).unwrap_or(FAILED),
            AuthError::PortInUse { .. } | AuthError::Unsupported { .. } => FAILED,
        }
    }
}

/// What an answer other than success says by its status alone.
fn answered(status: Option<u16>) -> Option<Problem> {
    match status {
        None | Some(408 | 425 | 429 | 500..=599) => Some(UNREACHABLE),
        Some(403) => Some(NOT_ELIGIBLE),
        _ => None,
    }
}

/// What a failed turn says of the account rather than of the request.
fn refused(message: &AssistantMessage) -> Option<Cause> {
    let is = |flags| retry::is(message.error_id.unwrap_or(0), flags);
    let text = message.error_message.as_deref()?;
    if text.contains("model is not supported when using Codex with a ChatGPT account") {
        return Some(Cause::Model);
    }
    match message.error_status {
        Some(401) => Some(Cause::Expired),
        Some(403) if is(Flag::AUTH_FAILED) && !is(Flag::USAGE_LIMIT | Flag::CONTENT_BLOCKED) => {
            Some(Cause::NotEligible)
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexState {
    Unavailable,
    SignedOut,
    SigningIn,
    /// Signed in once; ChatGPT no longer renews it.
    Expired,
    Connected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CodexAccount {
    state: CodexState,
    pub(crate) email: Option<String>,
    pub(crate) plan: Option<String>,
    /// The renewed sign-in could not be saved: it works until the app closes.
    pub(crate) unsaved: bool,
}

impl CodexAccount {
    pub(crate) fn state(&self) -> CodexState {
        self.state
    }
}

impl From<CodexState> for CodexAccount {
    fn from(state: CodexState) -> Self {
        Self {
            state,
            email: None,
            plan: None,
            unsaved: false,
        }
    }
}

/// What the person does next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum CodexStep {
    /// Sign in on the page the browser opened.
    Browser,
    /// Enter `code` at `url`, in any browser.
    Device { url: String, code: String },
}

/// The keychain entries of this app, apart from the command line's.
struct AppKeychain<B>(B);

impl<B: SecretBackend> SecretBackend for AppKeychain<B> {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        self.0.get(&keychain_entry(name))
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.set(&keychain_entry(name), value)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.delete(&keychain_entry(name))
    }
}

#[derive(Clone)]
pub(crate) struct Codex(Arc<Inner>);

struct Inner {
    /// `None` where the OS keychain is off limits.
    store: Option<AuthStore>,
    http: reqwest::Client,
    /// The backend that lists and runs the models; empty for ChatGPT's own.
    base_url: String,
    wait: Duration,
    pacing: Pacing,
    attempts: Mutex<Attempts<CodexAccount>>,
    /// Sent when the account behind running calls signs out or is replaced.
    ended: watch::Sender<()>,
}

type AccountResult = Result<CodexAccount, Problem>;

impl Codex {
    pub(crate) fn new(enabled: bool, data: &Path, http: reqwest::Client) -> Self {
        let store = enabled.then(|| {
            AuthStore::builder()
                .secrets(AppKeychain(KeyringBackend))
                .data_dir(data.join("codex"))
                .home(None)
                .env(|_| None)
                .cli_logins(false)
                .http(http.clone())
                .build()
                .expect("the data directory is given")
        });
        Self::with(store, http, String::new(), LOGIN_WAIT, Pacing::default())
    }

    fn with(
        store: Option<AuthStore>,
        http: reqwest::Client,
        base_url: String,
        wait: Duration,
        pacing: Pacing,
    ) -> Self {
        Self(Arc::new(Inner {
            store,
            http,
            base_url,
            wait,
            pacing,
            attempts: Mutex::default(),
            ended: watch::Sender::new(()),
        }))
    }

    pub(crate) fn configured(&self) -> bool {
        self.0.store.is_some()
    }

    /// Runs one store operation to its end, whoever still waits for it: a
    /// refresh token works once, so a renewal cannot be dropped half way. Off
    /// the async threads, since the keychain may stop to ask the person.
    async fn on_store<T, F>(
        &self,
        run: impl FnOnce(AuthStore) -> F + Send + 'static,
    ) -> Result<T, Problem>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, AuthError>>,
    {
        let store = self.0.store.clone().ok_or(UNAVAILABLE)?;
        let runtime = Handle::current();
        Ok(
            tokio::task::spawn_blocking(move || runtime.block_on(run(store)))
                .await
                .map_err(|_| FAILED)??,
        )
    }

    pub(crate) async fn account(&self) -> AccountResult {
        if !self.configured() {
            return Ok(CodexState::Unavailable.into());
        }
        if lock(&self.0.attempts).active.is_some() {
            return Ok(CodexState::SigningIn.into());
        }
        self.saved().await
    }

    /// The account of the login in the store.
    async fn saved(&self) -> AccountResult {
        let (login, unsaved) = self
            .on_store(|store| async move {
                let unsaved = store.unsaved(CODEX_PROVIDER).is_some();
                Ok((store.login_meta(CODEX_PROVIDER)?, unsaved))
            })
            .await?;
        Ok(match login {
            Some(login) => CodexAccount {
                state: if login.refused {
                    CodexState::Expired
                } else {
                    CodexState::Connected
                },
                email: login.email,
                plan: login.org_name,
                unsaved,
            },
            None => CodexState::SignedOut.into(),
        })
    }

    /// Signs in through the browser, or with a code when `device` asks for one
    /// or the browser has no way back to moru. `launch` opens the sign-in page.
    pub(crate) async fn login(
        &self,
        launch: impl FnOnce(Url) -> Result<(), String> + Send + 'static,
        attempt_id: Option<Uuid>,
        device: bool,
        step: impl Fn(CodexStep) + Send + Sync + 'static,
    ) -> AccountResult {
        let Some(store) = self.0.store.clone() else {
            return Ok(CodexState::Unavailable.into());
        };
        let waiter = {
            let mut attempts = lock(&self.0.attempts);
            if attempts.active.is_some() {
                return Ok(CodexState::SigningIn.into());
            }
            attempts.start(attempt_id)
        };
        let Some(waiter) = waiter else {
            return self.account().await;
        };
        let this = self.clone();
        let attempt = Arc::clone(&waiter.0);
        tokio::spawn(async move {
            let outcome = this.sign_in(&store, &attempt, launch, device, step).await;
            // Nothing is saved before this: a cancelled attempt leaves the
            // account as it was.
            let result = match outcome {
                _ if !attempt.begin_completion() => this.saved().await,
                Ok(credentials) => this.keep(credentials).await,
                Err(problem) => Err(problem),
            };
            lock(&this.0.attempts).active = None;
            attempt.completion.finish(result);
        });
        waiter.0.completion.wait().await
    }

    async fn sign_in(
        &self,
        store: &AuthStore,
        attempt: &Login<CodexAccount>,
        launch: impl FnOnce(Url) -> Result<(), String> + Send + 'static,
        device: bool,
        step: impl Fn(CodexStep) + Send + Sync + 'static,
    ) -> Result<OAuthCredentials, Problem> {
        let launch = Mutex::new(Some(launch));
        let (unopened, mut no_browser) = mpsc::unbounded_channel();
        let options = LoginOptions {
            on_auth: Box::new(move |prompt| {
                if let Some(code) = &prompt.user_code {
                    return step(CodexStep::Device {
                        url: prompt.url.clone(),
                        code: code.clone(),
                    });
                }
                step(CodexStep::Browser);
                let page = Url::parse(&prompt.url);
                let launch = lock(&launch).take();
                let unopened = unopened.clone();
                // The system may take its time to answer; the callback does
                // not wait for it.
                tokio::task::spawn_blocking(move || {
                    let opened = match (page, launch) {
                        (Ok(page), Some(launch)) => launch(page).is_ok(),
                        _ => false,
                    };
                    if !opened {
                        let _ = unopened.send(());
                    }
                });
            }),
            prefer_device: device,
            timeout: self.0.wait,
            pacing: self.0.pacing,
            ..LoginOptions::default()
        };
        tokio::select! {
            biased;
            _ = attempt.wait_for_cancel() => Err(LOGIN_CANCELLED),
            Some(()) = no_browser.recv() => Err(NO_BROWSER),
            credentials = store.authorize(CODEX_PROVIDER, options) => Ok(credentials?),
        }
    }

    async fn keep(&self, credentials: OAuthCredentials) -> AccountResult {
        let replaced = self
            .on_store(|store| async move {
                // A login too damaged to read is one to replace.
                let before = store.login_meta(CODEX_PROVIDER).ok().flatten();
                store.store_login(CODEX_PROVIDER, &credentials)?;
                Ok(before.is_some_and(|before| before.account_id != credentials.account_id))
            })
            .await?;
        if replaced {
            self.0.ended.send_replace(());
        }
        self.saved().await
    }

    pub(crate) async fn cancel(&self, attempt_id: Uuid) -> AccountResult {
        let login = lock(&self.0.attempts).cancel(attempt_id);
        match login {
            Some(login) => login.completion.wait().await,
            None => self.account().await,
        }
    }

    pub(crate) async fn logout(&self) -> AccountResult {
        if !self.configured() {
            return Ok(CodexState::Unavailable.into());
        }
        if lock(&self.0.attempts).active.is_some() {
            return Err(SIGNING_IN);
        }
        self.0.ended.send_replace(());
        let ended = self
            .on_store(|store| async move { store.sign_out(CODEX_PROVIDER).await })
            .await?;
        if ended {
            Ok(CodexState::SignedOut.into())
        } else {
            Err(UNREVOKED)
        }
    }

    async fn credential(&self) -> Result<ResolvedCredential, Problem> {
        self.on_store(|store| async move { store.access_token(CODEX_PROVIDER).await })
            .await
    }

    /// The credential after ChatGPT refused `token` before it ran out.
    async fn replaced(&self, token: String) -> Result<ResolvedCredential, Problem> {
        self.on_store(|store| async move { store.replaced(CODEX_PROVIDER, &token).await })
            .await
    }

    /// The models the signed-in account may use, in ChatGPT's order.
    pub(crate) async fn catalog(&self) -> Result<Vec<PlanModel>, Problem> {
        Ok(self.listed().await?.1)
    }

    /// The account asked, and what it lists.
    async fn listed(&self) -> Result<(Option<String>, Vec<PlanModel>), Problem> {
        let mut credential = self.credential().await?;
        let mut answer = list_models(&self.0.http, &self.0.base_url, &credential.token).await;
        if matches!(&answer, Err(failure) if failure.status == Some(401)) {
            credential = self.replaced(credential.token).await?;
            answer = list_models(&self.0.http, &self.0.base_url, &credential.token).await;
        }
        let mut body = answer.map_err(|failure| match failure.status {
            Some(401) => EXPIRED,
            status => answered(status).unwrap_or_else(|| failure.into()),
        })?;
        if let Some(rows) = body.get_mut("models").and_then(Value::as_array_mut) {
            rows.sort_by_key(|row| row["priority"].as_i64().unwrap_or(i64::MAX));
        }
        let mut rows = plan::rows(body, |text| text.contains(&credential.token))?;
        for row in &mut rows {
            // The list states less than some models take.
            if let Some(known) = catalog().model(CODEX_PROVIDER, &row.id) {
                row.context_window = known.context_window.or(row.context_window);
            }
        }
        Ok((credential.account_id, rows))
    }

    /// `model` on the signed-in account, once the account lists it.
    pub(crate) async fn connect(
        &self,
        mut model: Model,
        effort: Option<Effort>,
    ) -> Result<CodexClient, Problem> {
        let (account, rows) = self.listed().await?;
        let row = plan::select(rows, &model.id, effort)?;
        model.name = row.name;
        model.base_url = self.0.base_url.clone();
        model.context_window = row.context_window;
        if let Some(input) = row.input {
            model.input = input;
        }
        model.reasoning = !row.efforts.is_empty();
        model.thinking.get_or_insert_with(Thinking::default).efforts = row.efforts;
        let client =
            Client::with_http_client(model, None, self.0.http.clone()).with_default_effort(effort);
        Ok(CodexClient(Arc::new(Connected {
            codex: self.clone(),
            client,
            account,
        })))
    }
}

struct Connected {
    codex: Codex,
    client: Client,
    /// Work started for one account never goes on with another.
    account: Option<String>,
}

#[derive(Clone)]
pub(crate) struct CodexClient(Arc<Connected>);

impl CodexClient {
    pub(crate) fn model(&self) -> &Model {
        self.0.client.model()
    }

    pub(crate) async fn complete(&self, request: &Request) -> AssistantMessage {
        self.turn(request, None).await
    }

    pub(crate) fn stream(&self, request: &Request) -> EventBoxStream {
        let client = self.clone();
        let request = request.clone();
        let (send, receive) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let _ = send.send(Event::Start);
            let message = tokio::select! {
                biased;
                _ = send.closed() => return,
                message = client.turn(&request, Some(&send)) => message,
            };
            let _ = send.send(plan::last_event(message));
        });
        Box::pin(futures_util::stream::unfold(receive, |mut receive| async {
            let event = receive.recv().await?;
            Some((event, receive))
        }))
    }

    /// One turn to its end, with what comes before it passed on to `send`.
    async fn turn(
        &self,
        request: &Request,
        send: Option<&mpsc::UnboundedSender<Event>>,
    ) -> AssistantMessage {
        let mut ended = self.0.codex.0.ended.subscribe();
        let result = tokio::select! {
            biased;
            _ = ended.changed() => Err(ACCOUNT_CHANGED),
            message = self.signed_turn(request, send) => message,
        };
        result.unwrap_or_else(|problem| self.failed(problem.into()))
    }

    async fn signed_turn(
        &self,
        request: &Request,
        send: Option<&mpsc::UnboundedSender<Event>>,
    ) -> Result<AssistantMessage, Problem> {
        let codex = &self.0.codex;
        let mut credential = codex.credential().await?;
        let mut renewed = false;
        loop {
            if credential.account_id != self.0.account {
                return Err(ACCOUNT_CHANGED);
            }
            let token = credential.token.clone();
            let mut message = self.send(request, credential, send).await;
            let Some(cause) = refused(&message) else {
                return Ok(message);
            };
            // Refused before it ran out, and before a word was answered.
            if cause == Cause::Expired && !renewed {
                renewed = true;
                credential = codex.replaced(token).await?;
                continue;
            }
            let refusal = Failure {
                status: message.error_status,
                ..Failure::from(Problem {
                    cause,
                    text: message.error_message.take().unwrap_or_default().into(),
                })
            };
            plan::fail(&mut message, refusal);
            return Ok(message);
        }
    }

    async fn send(
        &self,
        request: &Request,
        credential: ResolvedCredential,
        send: Option<&mpsc::UnboundedSender<Event>>,
    ) -> AssistantMessage {
        let token = credential.token.clone();
        let mut events = self.0.client.stream_as(request, credential);
        while let Some(event) = events.next().await {
            match (event, send) {
                (Event::Done { mut message, .. } | Event::Error { mut message, .. }, _) => {
                    redact_message(&mut message, &token);
                    return message;
                }
                (Event::Start, _) | (_, None) => {}
                (mut event, Some(send)) => {
                    redact_event(&mut event, &token);
                    let _ = send.send(event);
                }
            }
        }
        self.failed(UNREACHABLE.into())
    }

    fn failed(&self, failure: Failure) -> AssistantMessage {
        let model = self.model();
        let mut message = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
        plan::fail(&mut message, failure);
        message
    }
}
