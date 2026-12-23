//! The review's model calls: held to the job's pace, budget and stops, shown
//! while they run, and sent again when the provider did not take them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use moru_llm::StopReason;
use tokio_util::sync::CancellationToken;

use crate::budget::{Role, RunModel};
use crate::job::{Checkpoint, JobControl, Pause, PauseReason, UsageTotals};
use crate::lane::{
    EventSink, LaneEvent, ReplySample, RequestSample, TransportPolicy, WorkerFailure, WorkerStage,
    WorkerStatus,
};
use crate::limiter::{AdaptiveLimiter, Permit};
use crate::model::{self, TranslationModel};
use crate::prompt::{Messages, Tier};
use crate::throttle::{self, Dropped};
use crate::translator::{CallError, classify};
use crate::warmup::{self, Warmup};

/// A model of the review.
pub(super) struct Asked<'a> {
    model: RunModel<'a>,
    pub id: String,
    /// The first call goes alone where the provider shares its cache only
    /// once it answered.
    warmup: Warmup,
}

impl<'a> Asked<'a> {
    pub fn new(model: &'a dyn TranslationModel, role: Role, control: &JobControl) -> Self {
        let id = model.id();
        Asked {
            warmup: Warmup::new(warmup::needed(&id)),
            model: RunModel::new(model, role, control),
            id,
        }
    }
}

/// One call as it is asked and shown.
pub(super) struct Call<'c> {
    pub stage: WorkerStage,
    /// Where most of its rows are.
    pub file: &'c str,
    pub rows: usize,
    pub samples: Vec<RequestSample>,
    pub messages: Messages,
}

/// Why no answer came of a call.
#[derive(Debug, PartialEq)]
pub(super) enum NoAnswer {
    /// Nothing is asked any more: the run stops, or the budget is spent.
    Unsent,
    /// It came back unusable, whatever was tried.
    Unusable(String),
}

/// Why nothing is asked any more.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Over {
    /// The next call would pass the job's cap. The review ends with what it
    /// has, and the job with it.
    Budget,
    Paused(Pause),
}

/// The usable part of an answer and what of it is shown.
pub(super) type Read<T> = Result<(T, Vec<ReplySample>), String>;

pub(super) struct Calls<'a> {
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    pub journal: &'a Checkpoint,
    pub limiter: AdaptiveLimiter,
    policy: &'a TransportPolicy,
    session: &'a str,
    /// The run's last request number; the lane counts with it too.
    requests: &'a AtomicU64,
    /// The run's meter when it started.
    before: UsageTotals,
    over: Mutex<Option<Over>>,
    closed: CancellationToken,
}

impl<'a> Calls<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        control: &'a JobControl,
        events: EventSink<'a>,
        journal: &'a Checkpoint,
        policy: &'a TransportPolicy,
        session: &'a str,
        requests: &'a AtomicU64,
        before: UsageTotals,
        at_once: usize,
        model: &str,
    ) -> Self {
        let start = match Tier::of_model(model) {
            Tier::Local => policy.local_start,
            Tier::Default => at_once,
        };
        Calls {
            control,
            events,
            journal,
            limiter: AdaptiveLimiter::new(start, at_once, policy.backoff_base, policy.backoff_max),
            policy,
            session,
            requests,
            before,
            over: Mutex::default(),
            closed: CancellationToken::new(),
        }
    }

    fn over(&self) -> MutexGuard<'_, Option<Over>> {
        self.over.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Why nothing is asked any more, if so and not because the person said.
    pub fn ended(&self) -> Option<Over> {
        self.over().clone()
    }

    pub fn is_closed(&self) -> bool {
        self.closed.is_cancelled() || self.control.is_stopping()
    }

    /// The journal could not take an answer: it may only be asked for again
    /// once the journal can.
    pub fn unsaved(&self, error: &std::io::Error) {
        moru_core::warn!("saving a review answer: {error}");
        self.pause(Pause {
            reason: PauseReason::Journal,
            resume_at_ms: None,
            detail: error.to_string(),
        });
    }

    fn pause(&self, pause: Pause) {
        self.over().get_or_insert(Over::Paused(pause));
        self.closed.cancel();
        self.control.stop_for_provider();
    }

    async fn stopped(&self) {
        tokio::select! {
            () = self.closed.cancelled() => {}
            () = self.control.stopped() => {}
        }
    }

    async fn admit(&self) -> Result<Permit<'_>, NoAnswer> {
        let permit = tokio::select! {
            permit = self.limiter.acquire() => permit,
            () = self.stopped() => return Err(NoAnswer::Unsent),
        };
        if self.is_closed() {
            return Err(NoAnswer::Unsent);
        }
        Ok(permit)
    }

    /// Ask `asked` once and `read` its answer. A call nobody took goes out
    /// again; one that was answered, usable or not, never does.
    pub async fn ask<T>(
        &self,
        asked: &Asked<'_>,
        call: Call<'_>,
        read: impl Fn(&str) -> Read<T>,
    ) -> Result<T, NoAnswer> {
        let Call {
            stage,
            file,
            rows,
            samples,
            messages,
        } = call;
        let request = model::request(&asked.id, &messages, self.session);
        drop(messages);
        let mut permit = self.admit().await?;
        let _lead = tokio::select! {
            lead = asked.warmup.enter() => lead,
            () = self.stopped() => return Err(NoAnswer::Unsent),
        };
        let (mut tries, mut passed) = (0, self.limiter.passed());
        loop {
            if self.is_closed() {
                return Err(NoAnswer::Unsent);
            }
            let shown = Shown::start(self, stage, file, rows, samples.clone());
            let message = tokio::select! {
                biased;
                () = self.control.cancelled() => return Err(NoAnswer::Unsent),
                message = asked.model.get().complete(&request) => message,
            };
            asked.warmup.open();
            self.counted(asked);
            if !matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
                if self.limiter.record_success() {
                    (self.events)(&throttle::shown(&self.limiter));
                }
                // Cut short, it may lack corrections without saying so.
                let answer = if message.stop_reason == StopReason::Length {
                    Err("the answer was cut short".to_owned())
                } else {
                    read(&message.text())
                };
                return match answer {
                    Ok((answer, samples)) => {
                        shown.finish(WorkerStatus::Success, None, samples);
                        Ok(answer)
                    }
                    Err(error) => {
                        shown.finish(WorkerStatus::Error, Some(WorkerFailure::Output), Vec::new());
                        Err(NoAnswer::Unusable(error))
                    }
                };
            }
            match classify(&message) {
                CallError::Quota(pause) => {
                    let reason = match pause.reason {
                        PauseReason::Budget => WorkerFailure::Budget,
                        PauseReason::Credit => WorkerFailure::Credit,
                        PauseReason::AccountRefused => WorkerFailure::AccountRefused,
                        _ => WorkerFailure::Quota,
                    };
                    shown.finish(WorkerStatus::Error, Some(reason), Vec::new());
                    if pause.reason == PauseReason::Budget {
                        self.over().get_or_insert(Over::Budget);
                        self.closed.cancel();
                    } else {
                        self.pause(pause.without_body());
                    }
                    return Err(NoAnswer::Unsent);
                }
                CallError::Transport {
                    rate_limited: true,
                    retry_after_ms,
                    ..
                } => {
                    shown.finish(
                        WorkerStatus::Error,
                        Some(WorkerFailure::Transport),
                        Vec::new(),
                    );
                    let next = throttle::readmit(
                        &self.limiter,
                        permit,
                        retry_after_ms,
                        self.policy,
                        self.control,
                        self.events,
                    );
                    permit = match next.await {
                        Ok(permit) => permit,
                        Err(pause) => {
                            if let Some(pause) = pause {
                                self.pause(pause);
                            }
                            return Err(NoAnswer::Unsent);
                        }
                    };
                }
                CallError::Transport { reached, .. } => {
                    shown.finish(
                        WorkerStatus::Error,
                        Some(WorkerFailure::Transport),
                        Vec::new(),
                    );
                    drop(permit);
                    let wait =
                        match throttle::dropped(&self.limiter, &mut passed, reached, self.policy) {
                            Dropped::WithTheRest(wait) => wait,
                            Dropped::Alone(wait) => {
                                tries += 1;
                                if tries > self.policy.max_retries {
                                    return Err(NoAnswer::Unusable(
                                        "provider unavailable after retries".to_owned(),
                                    ));
                                }
                                wait
                            }
                            Dropped::Pause(pause) => {
                                self.pause(pause);
                                return Err(NoAnswer::Unsent);
                            }
                        };
                    tokio::select! {
                        () = tokio::time::sleep(wait) => {}
                        () = self.stopped() => return Err(NoAnswer::Unsent),
                    }
                    permit = self.admit().await?;
                }
                CallError::Output(error) => {
                    shown.finish(WorkerStatus::Error, Some(WorkerFailure::Output), Vec::new());
                    return Err(NoAnswer::Unusable(error));
                }
                CallError::Aborted => return Err(NoAnswer::Unsent),
            }
        }
    }

    /// A call came back and the meter counted it: show the run's totals and
    /// where its model moved to.
    fn counted(&self, asked: &Asked<'_>) {
        (self.events)(&LaneEvent::Usage {
            usage: self.control.meter().totals().since(&self.before),
        });
        for switch in asked.model.get().take_switches() {
            // Like a cost record: a full disk never costs the answer.
            let _ = self.journal.record_switch(&switch);
            (self.events)(&LaneEvent::ModelSwitched { switch });
        }
    }
}

/// A call on the working screen, from its start to its one end: dropped
/// before it has another, it was called off.
struct Shown<'a> {
    events: EventSink<'a>,
    request_id: u64,
    open: bool,
}

impl<'a> Shown<'a> {
    fn start(
        calls: &Calls<'a>,
        stage: WorkerStage,
        file: &str,
        entries: usize,
        samples: Vec<RequestSample>,
    ) -> Self {
        let request_id = calls.requests.fetch_add(1, Ordering::Relaxed) + 1;
        (calls.events)(&LaneEvent::BatchStarted {
            request_id,
            file: file.to_owned(),
            key: samples
                .first()
                .map(|sample| sample.key.clone())
                .unwrap_or_default(),
            entries,
            stage,
            samples,
        });
        Shown {
            events: calls.events,
            request_id,
            open: true,
        }
    }

    fn finish(
        mut self,
        status: WorkerStatus,
        reason: Option<WorkerFailure>,
        samples: Vec<ReplySample>,
    ) {
        self.end(status, reason, samples);
    }

    fn end(
        &mut self,
        status: WorkerStatus,
        reason: Option<WorkerFailure>,
        samples: Vec<ReplySample>,
    ) {
        if std::mem::take(&mut self.open) {
            (self.events)(&LaneEvent::BatchFinished {
                request_id: self.request_id,
                status,
                reason,
                samples,
            });
        }
    }
}

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        self.end(WorkerStatus::Cancelled, None, Vec::new());
    }
}

/// `text` as a sample shows it.
pub(super) fn glimpse(text: &str) -> String {
    match text.char_indices().nth(160) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}
