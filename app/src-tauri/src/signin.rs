//! What the sign-ins to a plan share: the causes they end with, and the one
//! attempt at a time the window starts and cancels by its id.

#[cfg(test)]
pub(crate) mod fake;

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use moru_llm::http::Failure;
use moru_llm::retry::Flag;
use tokio::sync::watch;
use uuid::Uuid;

const RECENT_CANCELS: usize = 64;

/// Why a sign-in ended without an account, or an account cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The answer in the browser was no.
    Denied,
    /// The browser never came back.
    TimedOut,
    Cancelled,
    /// The system opened no browser.
    Browser,
    /// Another moru window is using the connection.
    InUse,
    /// The OS keychain is locked or missing.
    Keychain,
    /// The connection could not be read or saved.
    Storage,
    Network,
    /// The answer is not one this sign-in can trust.
    Unverified,
    /// Nothing but this computer's clock dates the answer, and it does not fit.
    Clock,
    /// This account, workspace or region cannot use its plan this way.
    NotEligible,
    /// The account does not offer the model.
    Model,
    /// Another account than the one asked for.
    WrongAccount,
    /// Nobody is signed in any more.
    Expired,
    /// Signed in without the permission to use the plan.
    Consent,
    /// The account behind running work was changed.
    Changed,
    /// Another sign-in or sign-out is still going.
    Busy,
    /// Signed out here; the provider did not confirm it.
    Unrevoked,
    /// The program that has the sign-in is not on this computer.
    NotInstalled,
    /// That program is older than moru can work with.
    TooOld,
    Failed,
}

impl Cause {
    fn code(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::TimedOut => "timed-out",
            Self::Cancelled => "cancelled",
            Self::Browser => "browser",
            Self::InUse => "in-use",
            Self::Keychain => "keychain",
            Self::Storage => "storage",
            Self::Network => "network",
            Self::Unverified => "unverified",
            Self::Clock => "clock",
            Self::NotEligible => "not-eligible",
            Self::Model => "model",
            Self::WrongAccount => "wrong-account",
            Self::Expired => "expired",
            Self::Consent => "consent",
            Self::Changed => "changed",
            Self::Busy => "busy",
            Self::Unrevoked => "unrevoked",
            Self::NotInstalled => "not-installed",
            Self::TooOld => "too-old",
            Self::Failed => "failed",
        }
    }
}

/// A cause, which the window puts in the person's language, and the words
/// that go with its details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Problem {
    pub(crate) cause: Cause,
    pub(crate) text: Cow<'static, str>,
}

impl Problem {
    pub(crate) const fn new(cause: Cause, text: &'static str) -> Self {
        Self {
            cause,
            text: Cow::Borrowed(text),
        }
    }
}

const CODE: &str = "signin-";

/// How a problem crosses to the window: `signin-<cause>: <text>`.
impl From<Problem> for String {
    fn from(problem: Problem) -> Self {
        format!("{CODE}{}: {}", problem.cause.code(), problem.text)
    }
}

/// An error as a person reads it where nothing takes its cause off.
pub(crate) fn plain(error: &str) -> &str {
    error
        .strip_prefix(CODE)
        .and_then(|coded| coded.split_once(": "))
        .map_or(error, |(_, text)| text)
}

/// What a failed request made with an account says about that account.
fn cause_of(failure: &Failure) -> Cause {
    let any = |flags: u32| failure.flags & flags != 0;
    if failure.code.as_deref() == Some("model_not_found") {
        Cause::Model
    } else if any(Flag::ACCOUNT_POLICY) {
        Cause::NotEligible
    } else if any(Flag::AUTH_FAILED) {
        Cause::Expired
    } else if any(Flag::TRANSIENT | Flag::TIMEOUT) {
        Cause::Network
    } else {
        Cause::Failed
    }
}

impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        Self {
            cause: cause_of(&failure),
            text: failure.message.into(),
        }
    }
}

impl From<Problem> for Failure {
    /// What a call that needed the account ends with, its cause still in its
    /// words: only a connection that did not answer is worth another try.
    fn from(problem: Problem) -> Self {
        let flags = match problem.cause {
            Cause::Network => Flag::TRANSIENT,
            Cause::NotEligible | Cause::Model => Flag::ACCOUNT_POLICY,
            _ => Flag::AUTH_FAILED,
        };
        Failure {
            flags,
            ..Failure::new(String::from(problem))
        }
    }
}

/// `failure` with its cause in its words when the account is it.
pub(crate) fn named(failure: Failure) -> Failure {
    let refused = failure.flags & (Flag::ACCOUNT_POLICY | Flag::AUTH_FAILED) != 0;
    if !refused || failure.message.starts_with(CODE) {
        return failure;
    }
    Failure {
        message: format!("{CODE}{}: {}", cause_of(&failure).code(), failure.message),
        ..failure
    }
}

const INTERRUPTED: Problem = Problem::new(
    Cause::Failed,
    "로그인을 마치지 못했어요. 다시 시도해 주세요.",
);

/// One result many callers may wait for.
pub(crate) struct Completion<T>(watch::Sender<Option<Result<T, Problem>>>);

impl<T: Clone> Completion<T> {
    pub(crate) fn new() -> Self {
        Self(watch::Sender::new(None))
    }

    pub(crate) async fn wait(&self) -> Result<T, Problem> {
        let mut result = self.0.subscribe();
        let result = result
            .wait_for(Option::is_some)
            .await
            .map_err(|_| INTERRUPTED)?;
        result.as_ref().cloned().ok_or(INTERRUPTED)?
    }

    pub(crate) fn finish(&self, result: Result<T, Problem>) {
        self.0.send_replace(Some(result));
    }
}

const PENDING: u8 = 0;
const CANCELLED: u8 = 1;
const COMPLETING: u8 = 2;

/// One sign-in, from its start to its result.
pub(crate) struct Login<T> {
    pub(crate) id: Option<Uuid>,
    phase: AtomicU8,
    cancel: watch::Sender<bool>,
    pub(crate) completion: Completion<T>,
}

impl<T: Clone> Login<T> {
    pub(crate) fn new(id: Option<Uuid>) -> Self {
        Self {
            id,
            phase: AtomicU8::new(PENDING),
            cancel: watch::Sender::new(false),
            completion: Completion::new(),
        }
    }
}

impl<T> Login<T> {
    pub(crate) fn cancelled(&self) -> bool {
        self.phase.load(Ordering::Acquire) == CANCELLED
    }

    pub(crate) fn request_cancel(&self) {
        if self
            .phase
            .compare_exchange(PENDING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.cancel.send_replace(true);
        }
    }

    /// Settles which came first: `false` when the attempt was cancelled, and
    /// from then on a cancel is too late.
    pub(crate) fn begin_completion(&self) -> bool {
        self.phase
            .compare_exchange(PENDING, COMPLETING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(crate) async fn wait_for_cancel(&self) {
        let mut cancel = self.cancel.subscribe();
        let _ = cancel.wait_for(|cancelled| *cancelled).await;
    }
}

/// The caller's hold on its attempt: a caller that goes away gives it up.
pub(crate) struct CancelOnDrop<T>(pub(crate) Arc<Login<T>>);

impl<T> Drop for CancelOnDrop<T> {
    fn drop(&mut self) {
        self.0.request_cancel();
    }
}

/// The attempt that is running, and the ids cancelled lately.
pub(crate) struct Attempts<T> {
    pub(crate) active: Option<Arc<Login<T>>>,
    cancelled: VecDeque<Uuid>,
}

impl<T> Default for Attempts<T> {
    fn default() -> Self {
        Self {
            active: None,
            cancelled: VecDeque::new(),
        }
    }
}

impl<T: Clone> Attempts<T> {
    /// Makes attempt `id` the running one; `None` when it was cancelled before
    /// it arrived.
    pub(crate) fn start(&mut self, id: Option<Uuid>) -> Option<CancelOnDrop<T>> {
        if id.is_some_and(|id| self.cancelled.contains(&id)) {
            return None;
        }
        let login = Arc::new(Login::new(id));
        self.active = Some(Arc::clone(&login));
        Some(CancelOnDrop(login))
    }

    pub(crate) fn cancel(&mut self, id: Uuid) -> Option<Arc<Login<T>>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_crosses_with_its_cause_and_reads_without_it() {
        let crossed = String::from(Problem::new(Cause::NotEligible, "요금제: 쓸 수 없어요."));
        assert_eq!(crossed, "signin-not-eligible: 요금제: 쓸 수 없어요.");
        assert_eq!(plain(&crossed), "요금제: 쓸 수 없어요.");
        for other in ["Cancelled by the user.", "chat-connect: offline", "signin"] {
            assert_eq!(plain(other), other);
        }
    }
}
