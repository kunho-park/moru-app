//! Claude through the Claude Code the person has on this computer. The sign-in
//! is that program's own: moru asks it who is signed in, runs it for answers
//! and never sees a token.

#[cfg(all(test, unix))]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moru_llm::claude_code::{
    self, Account, ClaudeCode, MINIMUM, Pays, Pick, Refusal, Status, Trouble, refusal,
};
use moru_llm::{AssistantMessage, Client, Effort, Model};
use serde::Serialize;
use uuid::Uuid;

use crate::models::rated;
use crate::signin::{Attempts, Cause, Problem};
use crate::{lock, path_text};

pub(crate) use claude_code::PROVIDER;

/// Whether this app offers Claude Code. A product that runs it needs its maker
/// to agree to Anthropic's commercial terms first:
/// <https://code.claude.com/docs/en/legal-and-compliance>
pub(crate) const OFFERED: bool = false;

/// `claude_path` for the one inside Windows' Linux. No path is only a word.
const IN_WSL: &str = "wsl";
/// Less than the program waits, so that the person hears why.
const LOGIN_WAIT: Duration = Duration::from_secs(14 * 60);

const UNAVAILABLE: Problem =
    Problem::new(Cause::Failed, "이 앱에서는 Claude Code를 연결할 수 없어요.");
const NOT_INSTALLED: Problem = Problem::new(
    Cause::NotInstalled,
    "이 컴퓨터에서 Claude Code를 찾지 못했어요.",
);
const TOO_OLD: Problem = Problem::new(
    Cause::TooOld,
    "Claude Code가 오래된 버전이에요. 업데이트한 뒤 다시 시도해 주세요.",
);
const NEEDS_SIGN_IN: Problem = Problem::new(Cause::Expired, "Claude Code에 로그인해 주세요.");
const LOGIN_CANCELLED: Problem = Problem::new(Cause::Cancelled, "Claude Code 로그인을 취소했어요.");
const TIMED_OUT: Problem = Problem::new(
    Cause::TimedOut,
    "Claude Code 로그인 시간이 지났어요. 다시 시도해 주세요.",
);
const NOT_SIGNED_IN: Problem = Problem::new(
    Cause::Denied,
    "Claude Code 로그인을 마치지 못했어요. 다시 로그인할 수 있어요.",
);
const ACCOUNT_CHANGED: Problem = Problem::new(
    Cause::Changed,
    "Claude Code에 로그인한 계정이 바뀌었어요. 쓸 계정을 확인하고 다시 시도해 주세요.",
);

impl From<Trouble> for Problem {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::NotInstalled => NOT_INSTALLED,
            Trouble::TooOld(_) => TOO_OLD,
            Trouble::SignedOut => NEEDS_SIGN_IN,
            Trouble::Switched => ACCOUNT_CHANGED,
            Trouble::Failed(reason) => Problem {
                cause: Cause::Failed,
                text: reason.into(),
            },
        }
    }
}

/// Puts the cause into the words of a turn that failed because of the program
/// or its account, not of what was asked.
pub(crate) fn name_cause(message: &mut AssistantMessage) {
    let cause = match refusal(message) {
        Some(Refusal::NotInstalled) => Cause::NotInstalled,
        Some(Refusal::TooOld) => Cause::TooOld,
        Some(Refusal::SignedOut) => Cause::Expired,
        Some(Refusal::Switched) => Cause::Changed,
        Some(Refusal::NotAllowed) => Cause::NotEligible,
        Some(Refusal::Model) => Cause::Model,
        None => return,
    };
    let text = message.error_message.take().unwrap_or_default().into();
    message.error_message = Some(Problem { cause, text }.into());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeState {
    /// This app runs none of the person's programs.
    Unavailable,
    NotInstalled,
    TooOld,
    SignedOut,
    SigningIn,
    Ready,
    /// It is there and does not work; `detail` has its own words.
    Failed,
}

/// Who pays for the answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudePays {
    /// The person's plan, up to its limits.
    Plan,
    /// `organization`, for each answer.
    Usage,
}

impl From<Pays> for ClaudePays {
    fn from(pays: Pays) -> Self {
        match pays {
            Pays::Plan => Self::Plan,
            Pays::Usage => Self::Usage,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClaudeAccount {
    pub(crate) state: ClaudeState,
    version: Option<String>,
    /// The first version moru works with.
    minimum: String,
    path: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) organization: Option<String>,
    /// As Claude Code names it, such as `pro`.
    pub(crate) plan: Option<String>,
    pub(crate) pays: Option<ClaudePays>,
    /// How it signed in, in Claude Code's own word.
    method: Option<String>,
    /// Variables of this computer that would have picked another account. Not
    /// used.
    ignored: Vec<String>,
    pub(crate) detail: Option<String>,
}

impl From<ClaudeState> for ClaudeAccount {
    fn from(state: ClaudeState) -> Self {
        Self {
            state,
            version: None,
            minimum: MINIMUM.to_string(),
            path: None,
            email: None,
            organization: None,
            plan: None,
            pays: None,
            method: None,
            ignored: Vec::new(),
            detail: None,
        }
    }
}

impl From<Status> for ClaudeAccount {
    fn from(status: Status) -> Self {
        let state = match &status.account {
            Ok(_) => ClaudeState::Ready,
            Err(Trouble::NotInstalled) => ClaudeState::NotInstalled,
            Err(Trouble::TooOld(_)) => ClaudeState::TooOld,
            Err(Trouble::SignedOut) => ClaudeState::SignedOut,
            Err(Trouble::Switched | Trouble::Failed(_)) => ClaudeState::Failed,
        };
        let mut shown = Self {
            version: status.version.map(|version| version.to_string()),
            path: status.program,
            ignored: status.ignored,
            ..state.into()
        };
        match status.account {
            Ok(account) => {
                shown.pays = Some(account.pays.into());
                shown.method = Some(account.method().to_owned()).filter(|how| !how.is_empty());
                let Account {
                    email,
                    organization,
                    plan,
                    ..
                } = account;
                (shown.email, shown.organization, shown.plan) = (email, organization, plan);
            }
            Err(Trouble::Failed(reason)) => shown.detail = Some(reason),
            Err(_) => {}
        }
        shown
    }
}

/// What the person does next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum ClaudeStep {
    /// Sign in on the page Claude Code opens in the browser.
    Browser,
}

#[derive(Clone)]
pub(crate) struct Claude(Arc<Inner>);

struct Inner {
    /// `None` where the person's own programs are off limits.
    on: Option<Installed>,
    attempts: Mutex<Attempts<ClaudeAccount>>,
}

struct Installed {
    /// moru's folder for its runs.
    work: PathBuf,
    code: Mutex<ClaudeCode>,
    /// Who paid when it was last asked, kept for the next start.
    payer: Mutex<Option<Pays>>,
    payer_file: PathBuf,
}

/// A plan's price tags are gone from its models, so whoever paid last is known
/// before Claude Code is asked again.
const PLAN_PAID: &str = "plan\n";

type AccountResult = Result<ClaudeAccount, Problem>;

impl Claude {
    /// `path`: the setting `claude_path`.
    pub(crate) fn new(enabled: bool, data: &Path, path: &str) -> Self {
        let work = data.join(PROVIDER);
        let pick = match path {
            "" => Pick::Installed,
            IN_WSL => Pick::Wsl,
            path => Pick::Program(path.into()),
        };
        Self::with(enabled.then(|| {
            let code = ClaudeCode::new(&work, pick);
            (work, code)
        }))
    }

    fn with(installed: Option<(PathBuf, ClaudeCode)>) -> Self {
        Self(Arc::new(Inner {
            on: installed.map(|(work, code)| {
                let payer_file = work.join("payer");
                let payer = match fs::read_to_string(&payer_file) {
                    Ok(kept) if kept == PLAN_PAID => Some(Pays::Plan),
                    _ => None,
                };
                Installed {
                    work,
                    code: Mutex::new(code),
                    payer: Mutex::new(payer),
                    payer_file,
                }
            }),
            attempts: Mutex::default(),
        }))
    }

    pub(crate) fn configured(&self) -> bool {
        self.0.on.is_some()
    }

    fn installed(&self) -> Option<(&Installed, ClaudeCode)> {
        let on = self.0.on.as_ref()?;
        Some((on, lock(&on.code).clone()))
    }

    /// Looks for Claude Code and asks it who is signed in, now.
    pub(crate) async fn account(&self) -> ClaudeAccount {
        let Some((on, code)) = self.installed() else {
            return ClaudeState::Unavailable.into();
        };
        if lock(&self.0.attempts).active.is_some() {
            return ClaudeState::SigningIn.into();
        }
        on.seen(code.status().await).into()
    }

    /// Signs in with Claude Code's own sign-in, which opens the browser.
    pub(crate) async fn login(
        &self,
        attempt_id: Option<Uuid>,
        step: impl Fn(ClaudeStep) + Send + Sync + 'static,
    ) -> AccountResult {
        let Some((_, code)) = self.installed() else {
            return Ok(ClaudeState::Unavailable.into());
        };
        let waiter = {
            let mut attempts = lock(&self.0.attempts);
            if attempts.active.is_some() {
                return Ok(ClaudeState::SigningIn.into());
            }
            attempts.start(attempt_id)
        };
        let Some(waiter) = waiter else {
            return Ok(self.account().await);
        };
        let this = self.clone();
        let attempt = Arc::clone(&waiter.0);
        tokio::spawn(async move {
            step(ClaudeStep::Browser);
            // Dropping the sign-in ends the program that waits for it.
            let outcome = tokio::select! {
                biased;
                () = attempt.wait_for_cancel() => Err(LOGIN_CANCELLED),
                ended = tokio::time::timeout(LOGIN_WAIT, code.login()) => ended.map_err(|_| TIMED_OUT),
            };
            let on = this.0.on.as_ref().expect("checked above");
            let result = if attempt.begin_completion() {
                outcome.map(|status| on.seen(status)).and_then(signed_in)
            } else {
                Ok(on.seen(code.status().await).into())
            };
            lock(&this.0.attempts).active = None;
            attempt.completion.finish(result);
        });
        waiter.0.completion.wait().await
    }

    pub(crate) async fn cancel(&self, attempt_id: Uuid) -> AccountResult {
        let login = lock(&self.0.attempts).cancel(attempt_id);
        match login {
            Some(login) => login.completion.wait().await,
            None => Ok(self.account().await),
        }
    }

    /// Uses the program at `path`, or finds one again without it: the setting
    /// to keep, and what is there. A file that is not Claude Code changes
    /// nothing.
    pub(crate) async fn choose(
        &self,
        path: Option<PathBuf>,
    ) -> Result<(String, ClaudeAccount), Problem> {
        let (on, current) = self.installed().ok_or(UNAVAILABLE)?;
        let look = async |pick| {
            let code = current.instead(pick);
            let status = code.status().await;
            (code, status)
        };
        let (setting, (code, status)) = match path {
            Some(path) => {
                let setting = path_text(&path);
                let found = look(Pick::Program(path)).await;
                if found.1.version.is_none() {
                    return Err(match found.1.account {
                        Err(trouble) => trouble.into(),
                        Ok(_) => NOT_INSTALLED,
                    });
                }
                (setting, found)
            }
            None => {
                let here = look(Pick::Installed).await;
                if cfg!(windows) && here.1.account == Err(Trouble::NotInstalled) {
                    let in_wsl = look(Pick::Wsl).await;
                    if in_wsl.1.version.is_some() {
                        (IN_WSL.to_owned(), in_wsl)
                    } else {
                        (String::new(), here)
                    }
                } else {
                    (String::new(), here)
                }
            }
        };
        *lock(&on.code) = code;
        Ok((setting, on.seen(status).into()))
    }

    /// The model of this full name at what its answers cost the account; at
    /// Anthropic's price until Claude Code was asked who pays. One without a
    /// price here cannot hold a run to its budget, so there is none.
    pub(crate) fn model(&self, name: &str) -> Option<Model> {
        let mut model =
            claude_code::model(name).filter(|model| model.id == name && rated(model))?;
        let payer = self.0.on.as_ref().and_then(|on| *lock(&on.payer));
        if payer == Some(Pays::Plan) {
            model.cost = Default::default();
        }
        Some(model)
    }

    /// The models to choose from, the quickest first.
    pub(crate) fn models(&self) -> Vec<Model> {
        claude_code::models()
            .iter()
            .filter_map(|model| self.model(&model.id))
            .collect()
    }

    /// `model` on the account that is signed in.
    pub(crate) async fn connect(
        &self,
        model: Model,
        effort: Option<Effort>,
    ) -> Result<Client, Problem> {
        let (on, code) = self.installed().ok_or(UNAVAILABLE)?;
        let account = on.seen(code.recent_status().await).account?;
        // Work that began on a plan never becomes a bill.
        if account.pays == Pays::Usage && !rated(&model) {
            return Err(ACCOUNT_CHANGED);
        }
        Ok(code.client(model, account).with_default_effort(effort))
    }
}

impl Installed {
    fn seen(&self, status: Status) -> Status {
        if let Ok(account) = &status.account {
            let before = lock(&self.payer).replace(account.pays);
            if before != Some(account.pays) {
                // Without the file the next start shows prices until it asks.
                let _ = match account.pays {
                    Pays::Plan => fs::create_dir_all(&self.work)
                        .and_then(|()| fs::write(&self.payer_file, PLAN_PAID)),
                    Pays::Usage => fs::remove_file(&self.payer_file),
                };
            }
        }
        status
    }
}

fn signed_in(status: Status) -> AccountResult {
    match status.account {
        Ok(_) => Ok(status.into()),
        // The page was closed, or the answer there was no.
        Err(Trouble::SignedOut) => Err(NOT_SIGNED_IN),
        Err(trouble) => Err(trouble.into()),
    }
}
