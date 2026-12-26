//! What a paid job may spend, and the one place its model calls are counted.
//!
//! Every provider attempt goes through [`Metered`]: before sending, it holds
//! back the most the attempt can cost ([`TranslationModel::ceiling_usd`])
//! from the job's [`Budget`]; after, it journals the attempt through the
//! job's [`Meter`] and settles at what the provider says it cost, an error
//! turn that carries usage included. An attempt that does not fit waits
//! while others are out, since they usually cost less than they hold; with
//! nothing out it is refused, and the job pauses with
//! [`crate::job::PauseReason::Budget`].

mod estimate;

use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};

use moru_llm::{AssistantMessage, Protocol, Request, StopReason};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::job::{Checkpoint, UsageTotals};
use crate::model::{BoxFuture, TranslationModel, fallback::ModelSwitch};
pub use estimate::{Estimate, Part, Preset, Price, Reads, Strength, Work, estimate};

/// Float noise a reservation that exactly fills the cap may carry.
const EPSILON: f64 = 1e-9;
/// The protocol of a turn this module made for a call never sent: no
/// provider ever answers with it.
const REFUSED: &str = "moru-budget";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Default)]
struct State {
    spent: f64,
    reserved: f64,
    /// Reservations holding more than nothing.
    holding: usize,
    /// Calls waiting for room.
    waiting: usize,
    /// The largest hold the budget refused.
    refused: f64,
}

#[derive(Debug, Default)]
struct Shared {
    cap: Option<f64>,
    state: Mutex<State>,
    changed: Notify,
    /// Whether any call waits for room.
    waits: watch::Sender<bool>,
}

impl Shared {
    fn release(&self, usd: f64, actual: Option<f64>) {
        let mut state = lock(&self.state);
        if usd > 0.0 {
            state.reserved = (state.reserved - usd).max(0.0);
            state.holding = state.holding.saturating_sub(1);
            if state.holding == 0 {
                state.reserved = 0.0;
            }
        }
        if let Some(actual) = actual.filter(|cost| cost.is_finite() && *cost > 0.0) {
            state.spent += actual;
        }
        drop(state);
        self.changed.notify_waiters();
    }

    /// `needed_usd` does not fit with nothing out: kept as the largest hold
    /// refused, so the job's next cap covers it.
    fn refuse(&self, state: &mut State, needed_usd: f64) -> OverBudget {
        state.refused = state.refused.max(needed_usd);
        OverBudget {
            cap_usd: self.cap.unwrap_or(f64::INFINITY),
            spent_usd: state.spent,
            needed_usd,
        }
    }

    /// One more call waits for room until the guard drops.
    fn waiting(&self, state: &mut State) -> Waiting<'_> {
        state.waiting += 1;
        self.waits
            .send_if_modified(|waits| !std::mem::replace(waits, true));
        Waiting(self)
    }
}

/// A call counted as waiting for room: admitted, refused or dropped, it
/// stops counting.
struct Waiting<'a>(&'a Shared);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.waiting = state.waiting.saturating_sub(1);
        let any = state.waiting > 0;
        // Under the lock, so a call that starts waiting meanwhile is shown.
        self.0
            .waits
            .send_if_modified(|waits| std::mem::replace(waits, any) != any);
    }
}

/// A job's spending: the cap its paid approval set, what its calls cost so
/// far (earlier runs included) and what the calls still out may cost.
/// Clones share it; the default has no cap.
#[derive(Debug, Clone, Default)]
pub struct Budget {
    shared: Arc<Shared>,
}

/// One call's hold on a [`Budget`]. Dropping it unsettled releases the hold
/// and counts nothing.
#[derive(Debug)]
#[must_use = "a reservation is released when dropped"]
pub struct Reservation {
    shared: Arc<Shared>,
    usd: f64,
    open: bool,
}

impl Reservation {
    /// What the call holds back.
    pub fn usd(&self) -> f64 {
        self.usd
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if std::mem::take(&mut self.open) {
            self.shared.release(self.usd, None);
        }
    }
}

/// A call that cannot fit under the cap with nothing else out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverBudget {
    pub cap_usd: f64,
    pub spent_usd: f64,
    /// The most the refused call could cost.
    pub needed_usd: f64,
}

impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the job's budget of ${:.4} has ${:.4} spent; the next call may cost up to ${:.4}",
            self.cap_usd, self.spent_usd, self.needed_usd
        )
    }
}

impl std::error::Error for OverBudget {}

impl Budget {
    /// `cap_usd` is `None` without a cap; `spent_usd` is what the job's
    /// journal says its earlier calls cost.
    pub fn new(cap_usd: Option<f64>, spent_usd: f64) -> Budget {
        Budget {
            shared: Arc::new(Shared {
                cap: cap_usd.filter(|cap| !cap.is_nan()),
                state: Mutex::new(State {
                    spent: spent_usd.max(0.0),
                    ..State::default()
                }),
                ..Shared::default()
            }),
        }
    }

    pub fn cap_usd(&self) -> Option<f64> {
        self.shared.cap
    }

    pub fn spent_usd(&self) -> f64 {
        lock(&self.shared.state).spent
    }

    pub fn reserved_usd(&self) -> f64 {
        lock(&self.shared.state).reserved
    }

    /// Calls out that hold more than nothing.
    pub fn in_flight(&self) -> usize {
        lock(&self.shared.state).holding
    }

    /// Whether calls wait for room: holds are out and the cap is near. The
    /// run panel says so (「예산 대기」), since such a job goes slower.
    pub fn waits(&self) -> watch::Receiver<bool> {
        self.shared.waits.subscribe()
    }

    /// The largest hold the budget refused, if any: the next cap has to
    /// cover it, or the same call is refused again.
    pub fn refused_usd(&self) -> Option<f64> {
        Some(lock(&self.shared.state).refused).filter(|usd| *usd > 0.0)
    }

    /// Hold back `max_usd` for one call. Waits while other holds are out,
    /// since they may cost less than they hold, and fails only when none is
    /// and the call still does not fit. A call that costs nothing, or one
    /// without a cap, never waits.
    pub async fn reserve(&self, max_usd: f64) -> Result<Reservation, OverBudget> {
        self.reserve_some(&[max_usd])
            .await
            .map(|(_, reservation)| reservation)
    }

    /// [`Budget::reserve`] for requests that go out together, such as a slow
    /// round: waits until the first fits, then holds as many of `ceilings`,
    /// in order, as fit, in one reservation, and says how many. Refused
    /// only when nothing is out and the first still does not fit.
    pub async fn reserve_some(&self, ceilings: &[f64]) -> Result<(usize, Reservation), OverBudget> {
        let ceilings: Vec<f64> = ceilings
            .iter()
            .map(|usd| {
                if usd.is_finite() {
                    usd.max(0.0)
                } else {
                    f64::MAX
                }
            })
            .collect();
        let Some(cap) = self.shared.cap else {
            return Ok((ceilings.len(), self.reservation(0.0)));
        };
        // Counted as waiting from the first wait until this returns.
        let mut waiting = None;
        loop {
            let mut changed = pin!(self.shared.changed.notified());
            changed.as_mut().enable();
            let admitted = {
                let mut state = lock(&self.shared.state);
                let (mut count, mut usd) = (0, 0.0);
                for &ceiling in &ceilings {
                    // A call that costs nothing always fits.
                    if ceiling > 0.0 && state.spent + state.reserved + usd + ceiling > cap + EPSILON
                    {
                        break;
                    }
                    count += 1;
                    usd += ceiling;
                }
                if count > 0 || ceilings.is_empty() {
                    if usd > 0.0 {
                        state.reserved += usd;
                        state.holding += 1;
                    }
                    Some(Ok((count, usd)))
                } else if state.holding == 0 {
                    Some(Err(self.shared.refuse(&mut state, ceilings[0])))
                } else {
                    if waiting.is_none() {
                        waiting = Some(self.shared.waiting(&mut state));
                    }
                    None
                }
            };
            match admitted {
                Some(Ok((count, usd))) => return Ok((count, self.reservation(usd))),
                Some(Err(over)) => return Err(over),
                None => changed.await,
            }
        }
    }

    /// Hold back `usd` whether or not it fits: for a call already sent that
    /// a resumed run still waits on.
    pub fn hold(&self, usd: f64) -> Reservation {
        let usd = if usd.is_finite() { usd.max(0.0) } else { 0.0 };
        if usd > 0.0 {
            let mut state = lock(&self.shared.state);
            state.reserved += usd;
            state.holding += 1;
        }
        self.reservation(usd)
    }

    /// The call came back: count what it cost and release what it held.
    pub fn settle(&self, mut reservation: Reservation, actual_usd: f64) {
        reservation.open = false;
        // The reservation knows the budget it holds; a clone of this one.
        debug_assert!(Arc::ptr_eq(&reservation.shared, &self.shared));
        reservation
            .shared
            .release(reservation.usd, Some(actual_usd));
    }

    fn reservation(&self, usd: f64) -> Reservation {
        Reservation {
            shared: self.shared.clone(),
            usd,
            open: true,
        }
    }
}

// --- metering -------------------------------------------------------------------------

/// Whose work a call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Translate,
    /// The brief, the vocabulary and the questions about it.
    Terms,
    /// Reading what is drawn into pictures, and looking at the new ones.
    Pictures,
    /// Reading the translation over, and redoing what was refused.
    Review,
    /// Settling what reviewers disagree on.
    Merge,
}

/// How a provider attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Answered,
    /// An error turn; it may still have been billed.
    Failed,
}

/// One provider attempt: the model that was asked, what it used, how it
/// ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    /// `provider/model`.
    pub model: String,
    pub usage: UsageTotals,
    pub outcome: Outcome,
}

#[derive(Debug, Default)]
struct MeterShared {
    journal: Mutex<Option<Checkpoint>>,
    totals: Mutex<UsageTotals>,
    /// The run closed admission: a call still waiting for room never goes.
    stopped: CancellationToken,
}

/// Where a run's provider attempts go: journaled, then summed. The one count
/// of what the run's calls used. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct Meter {
    shared: Arc<MeterShared>,
    role: Option<Role>,
}

impl Meter {
    /// A run's meter: `stopped` is cancelled when the run closes admission.
    pub(crate) fn new(stopped: CancellationToken) -> Meter {
        Meter {
            shared: Arc::new(MeterShared {
                stopped,
                ..MeterShared::default()
            }),
            role: None,
        }
    }

    /// The same meter for the model in `role`: the journal says whose work
    /// each attempt was.
    pub fn for_role(&self, role: Role) -> Meter {
        Meter {
            shared: self.shared.clone(),
            role: Some(role),
        }
    }

    /// Journal every attempt in `journal` from now on.
    pub fn attach(&self, journal: &Checkpoint) {
        *lock(&self.shared.journal) = Some(journal.clone());
    }

    pub fn record(&self, attempt: &Attempt) {
        if let Some(journal) = lock(&self.shared.journal).as_ref() {
            // A full disk costs the cost record, never the paid answer.
            let _ = journal.record_attempt_of(attempt, self.role);
        }
        lock(&self.shared.totals).add(&attempt.usage);
    }

    /// Count attempts their caller journaled itself: a collected slow-mode
    /// batch's usage rides in the one record that closes it
    /// ([`Checkpoint::record_remote_end`]), so a crash cannot count it twice.
    pub fn count(&self, usage: &UsageTotals) {
        lock(&self.shared.totals).add(usage);
    }

    /// Every attempt recorded so far.
    pub fn totals(&self) -> UsageTotals {
        *lock(&self.shared.totals)
    }
}

/// One concrete model of a job, metered: each call reserves the model's own
/// ceiling, is journaled and settled at what it cost — an error turn that
/// carries usage included — and is then returned. A call the budget refuses
/// comes back as an error turn [`is_refusal`] recognises: a chain passes it
/// on at once and never moves to another model for it.
pub struct Metered<M> {
    member: M,
    budget: Budget,
    meter: Meter,
}

impl<M: TranslationModel> Metered<M> {
    /// `budget` and `meter` are the job's: its control's
    /// [`crate::JobControl::budget`] and [`crate::JobControl::meter`], the
    /// meter for the model's role.
    pub fn new(member: M, budget: Budget, meter: Meter) -> Metered<M> {
        Metered {
            member,
            budget,
            meter,
        }
    }
}

/// A model as a run calls it: held to the run's budget and counted by its
/// meter once, whether it came metered or not. Borrowing only, so a lane
/// holds no destructor over its caller's data.
pub(crate) enum RunModel<'a> {
    Metered(&'a dyn TranslationModel),
    Wrapped(Metered<&'a dyn TranslationModel>),
}

impl<'a> RunModel<'a> {
    pub(crate) fn new(
        model: &'a dyn TranslationModel,
        role: Role,
        control: &crate::JobControl,
    ) -> Self {
        if model.metered() {
            RunModel::Metered(model)
        } else {
            RunModel::Wrapped(Metered::new(
                model,
                control.budget(),
                control.meter().for_role(role),
            ))
        }
    }

    pub(crate) fn get(&self) -> &dyn TranslationModel {
        match self {
            RunModel::Metered(model) => *model,
            RunModel::Wrapped(model) => model,
        }
    }
}

impl<M: TranslationModel> TranslationModel for Metered<M> {
    fn id(&self) -> String {
        self.member.id()
    }

    fn sees(&self) -> bool {
        self.member.sees()
    }

    fn complete<'b>(&'b self, request: &'b Request) -> BoxFuture<'b, AssistantMessage> {
        Box::pin(async move {
            let ceiling = self.member.ceiling_usd(request);
            // Admission closed while the call waited for room: it never goes,
            // and it is unsent rather than refused, so its batch keeps what
            // it paid for.
            let stopped = &self.meter.shared.stopped;
            let reserved = tokio::select! {
                biased;
                reserved = self.budget.reserve(ceiling) => reserved,
                () = stopped.cancelled() => return unsent(&self.member.id()),
            };
            let reservation = match reserved {
                Ok(reservation) => reservation,
                Err(_) if stopped.is_cancelled() => return unsent(&self.member.id()),
                Err(over) => return refusal(&self.member.id(), &over),
            };
            let message = self.member.complete(request).await;
            let outcome = match message.stop_reason {
                StopReason::Error | StopReason::Aborted => Outcome::Failed,
                _ => Outcome::Answered,
            };
            // Journaled before it counts against the cap.
            self.meter.record(&Attempt {
                model: self.member.id(),
                usage: UsageTotals::of_call(&message.usage),
                outcome,
            });
            self.budget.settle(reservation, message.usage.cost.total);
            message
        })
    }

    fn batches(&self) -> Option<Arc<dyn crate::slow::RemoteBatches>> {
        self.member.batches()
    }

    fn take_switches(&self) -> Vec<ModelSwitch> {
        self.member.take_switches()
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        self.member.ceiling_usd(request)
    }

    fn metered(&self) -> bool {
        true
    }
}

/// A turn for a call that was never sent.
fn unsent_turn(model: &str, stop_reason: StopReason) -> AssistantMessage {
    let (provider, name) = model.split_once('/').unwrap_or(("", model));
    let mut message = AssistantMessage::new(Protocol::Other(REFUSED.to_owned()), provider, name);
    message.stop_reason = stop_reason;
    message
}

/// The error turn of a call the budget refused.
fn refusal(model: &str, over: &OverBudget) -> AssistantMessage {
    let mut message = unsent_turn(model, StopReason::Error);
    message.error_message = Some(over.to_string());
    message
}

/// The run stopped while the call waited for room.
fn unsent(model: &str) -> AssistantMessage {
    unsent_turn(model, StopReason::Aborted)
}

/// Whether `message` is a call the job's budget refused: never sent, so a
/// chain must not try another model for it.
pub fn is_refusal(message: &AssistantMessage) -> bool {
    message.stop_reason == StopReason::Error
        && matches!(&message.protocol, Protocol::Other(name) if name == REFUSED)
}

#[cfg(test)]
mod tests;
