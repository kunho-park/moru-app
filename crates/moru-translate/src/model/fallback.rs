//! A role's model and the ones that stand in for it. A job keeps calling its
//! first model until the route itself fails: the account is out of quota,
//! the key is refused, the model is gone, or throttling has refused every
//! call for as long as the lane waits before it pauses. Those would pause or
//! stop the job, so the chain moves to the next model instead, for the rest
//! of the run; a resumed run starts from the first model again.
//!
//! The chain only routes calls. Each member meters its own attempts, so a
//! failed attempt's usage is never folded into the answer that follows it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use moru_llm::retry::{self, Flag};
use moru_llm::{AssistantMessage, Request, StopReason};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{BoxFuture, TranslationModel, retarget};
use crate::translator::{CallError, classify};

/// Why a chain moved to its next model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchCause {
    /// Credit, a daily quota or a plan window ran out.
    Quota,
    /// The key or the sign-in was refused.
    Auth,
    /// The provider no longer serves the model.
    ModelGone,
    /// Throttled or overloaded with nothing getting through for as long as
    /// the lane waits before it pauses.
    Capacity,
}

/// Which of a job's chains moved: the translation model's, or the term
/// model's when it has its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChainRole {
    Translate,
    Terms,
}

/// One move of a chain, as the job journals and shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSwitch {
    pub role: ChainRole,
    /// `provider/model` that stopped answering.
    pub from: String,
    /// `provider/model` that answers from now on.
    pub to: String,
    pub cause: SwitchCause,
}

/// The provider's wording for a model it does not serve (any more). Only
/// wording about the model itself: a refused parameter is the call's problem.
static MODEL_GONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)model_not_found|\bno such model\b|\bunknown model\b|\bno endpoints found\b|\bnot found for api version\b|\bmodel\b[^\n]{0,120}\b(?:not found|does not exist|doesn't exist|no longer (?:available|supported)|decommissioned|deprecated|retired)\b",
    )
    .expect("a valid pattern")
});

/// What a failed answer says about the route behind it.
enum Failure {
    /// The route is unusable now; another model may still answer.
    Route(SwitchCause),
    /// Throttled, overloaded, timed out or dropped: worth a switch only
    /// once it has lasted.
    Transport,
    /// This call's own problem: no other model fixes it.
    Call,
    /// The job's budget refused the call before it was sent: no model may
    /// go past the cap, so the refusal goes back at once.
    Refused,
}

fn failure(message: &AssistantMessage) -> Option<Failure> {
    if !matches!(message.stop_reason, StopReason::Error) {
        return None;
    }
    if crate::budget::is_refusal(message) {
        return Some(Failure::Refused);
    }
    Some(match classify(message) {
        CallError::Quota(_) => Failure::Route(SwitchCause::Quota),
        CallError::Transport { .. } => Failure::Transport,
        CallError::Aborted => return None,
        CallError::Output(_) => {
            let id = message.error_id.unwrap_or(0);
            let text = message.error_message.as_deref().unwrap_or("");
            if retry::is(id, Flag::AUTH_FAILED) || matches!(message.error_status, Some(401 | 403)) {
                Failure::Route(SwitchCause::Auth)
            } else if message.error_status == Some(404) || MODEL_GONE.is_match(text) {
                Failure::Route(SwitchCause::ModelGone)
            } else {
                Failure::Call
            }
        }
    })
}

struct State {
    /// When the active model's current run of transport failures began.
    failing_since: Option<Instant>,
    /// Moves the job has not journaled yet.
    switches: Vec<ModelSwitch>,
}

/// A primary model and up to a few stand-ins, tried in order. It answers as
/// the primary: the job record names the model a run starts with.
pub struct FallbackModel {
    role: ChainRole,
    members: Vec<Box<dyn TranslationModel>>,
    ids: Vec<String>,
    /// Only ever moves forward within a run.
    active: AtomicUsize,
    state: Mutex<State>,
    /// How long transport failures may last before the chain moves on: the
    /// lane's own wait before it pauses.
    give_up: Duration,
}

impl FallbackModel {
    pub fn new(
        role: ChainRole,
        primary: Box<dyn TranslationModel>,
        fallbacks: Vec<Box<dyn TranslationModel>>,
        give_up: Duration,
    ) -> Self {
        let members: Vec<_> = std::iter::once(primary).chain(fallbacks).collect();
        FallbackModel {
            role,
            ids: members.iter().map(|member| member.id()).collect(),
            members,
            active: AtomicUsize::new(0),
            state: Mutex::new(State {
                failing_since: None,
                switches: Vec::new(),
            }),
            give_up,
        }
    }

    /// `provider/model` of every member, the primary first.
    pub fn members(&self) -> &[String] {
        &self.ids
    }

    /// The member calls go to now.
    pub fn current(&self) -> &str {
        &self.ids[self.active.load(Ordering::Acquire)]
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where a call that member `index` answered goes next, if anywhere.
    fn next(&self, index: usize, message: &AssistantMessage) -> Option<usize> {
        let mut state = self.lock();
        let active = self.active.load(Ordering::Acquire);
        let Some(failure) = failure(message) else {
            if index == active && message.stop_reason != StopReason::Aborted {
                state.failing_since = None;
            }
            return None;
        };
        let cause = match (failure, index < active) {
            (Failure::Refused, _) => return None,
            // Sent before an earlier move: the model that took over answers.
            (Failure::Route(_) | Failure::Transport, true) => return Some(active),
            (Failure::Call, true) => return None,
            (Failure::Route(cause), false) => cause,
            (Failure::Transport, false) => {
                let since = *state.failing_since.get_or_insert_with(Instant::now);
                if since.elapsed() < self.give_up {
                    return None;
                }
                SwitchCause::Capacity
            }
            (Failure::Call, false) => {
                // The provider answered: whatever this is, it is not refusing.
                state.failing_since = None;
                return None;
            }
        };
        let next = index + 1;
        if next >= self.members.len() {
            return None;
        }
        self.active.store(next, Ordering::Release);
        state.failing_since = None;
        state.switches.push(ModelSwitch {
            role: self.role,
            from: self.ids[index].clone(),
            to: self.ids[next].clone(),
            cause,
        });
        Some(next)
    }
}

impl TranslationModel for FallbackModel {
    fn id(&self) -> String {
        self.ids[0].clone()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(async move {
            let mut index = self.active.load(Ordering::Acquire);
            loop {
                let member = &self.members[index];
                let message = if index == 0 {
                    member.complete(request).await
                } else {
                    member.complete(&retarget(request, &self.ids[index])).await
                };
                match self.next(index, &message) {
                    Some(next) => index = next,
                    None => return message,
                }
            }
        })
    }

    fn take_switches(&self) -> Vec<ModelSwitch> {
        std::mem::take(&mut self.lock().switches)
    }

    /// The dearest member's: the start estimate and the paid approval
    /// cover whichever model the run ends up on.
    fn ceiling_usd(&self, request: &Request) -> f64 {
        self.members
            .iter()
            .zip(&self.ids)
            .map(|(member, id)| member.ceiling_usd(&retarget(request, id)))
            .fold(0.0, f64::max)
    }

    /// Each member meters its own attempts, so a failed one and the one
    /// that takes over are both counted, once.
    fn metered(&self) -> bool {
        self.members.iter().all(|member| member.metered())
    }

    /// A remote batch never moves to another model: only the first one's
    /// endpoint takes it.
    fn batches(&self) -> Option<std::sync::Arc<dyn crate::slow::RemoteBatches>> {
        self.members[0].batches()
    }
}

#[cfg(test)]
mod tests;
