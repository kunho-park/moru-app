//! The calls a job makes before its rows, the reading of its pictures, the
//! brief and the settling of names: they wait for a slot, slow down, warm a
//! cache and stop the way a lane's do.

use std::sync::{Mutex, PoisonError};

use moru_llm::{Message, Part, Request, StopReason, UserContent};

use crate::budget::{Role, RunModel};
use crate::job::{JobControl, JobDir, Pause, UsageTotals};
use crate::lane::{EventSink, LaneEvent, TransportPolicy};
use crate::limiter::AdaptiveLimiter;
use crate::model::{self, TranslationModel};
use crate::prompt::{Messages, Tier};
use crate::throttle::{self, Dropped};
use crate::translator::{CallError, classify};
use crate::warmup::{self, Warmup};

pub(crate) struct Caller<'a> {
    /// Metered: each call holds to the job's budget and is counted once.
    model: RunModel<'a>,
    model_id: String,
    job: &'a JobDir,
    control: &'a JobControl,
    events: EventSink<'a>,
    policy: &'a TransportPolicy,
    pub limiter: AdaptiveLimiter,
    /// The prompt's first call goes alone where the provider shares its
    /// cache only once it answered.
    warmup: Warmup,
    /// The run's meter when these calls started.
    meter_start: UsageTotals,
    /// Why the provider, or the budget, ended them.
    pause: Mutex<Option<Pause>>,
}

impl<'a> Caller<'a> {
    pub fn new(
        job: &'a JobDir,
        model: &'a dyn TranslationModel,
        role: Role,
        control: &'a JobControl,
        events: EventSink<'a>,
        policy: &'a TransportPolicy,
        ceiling: usize,
    ) -> Self {
        let model_id = model.id();
        let start = match Tier::of_model(&model_id) {
            Tier::Local => policy.local_start,
            Tier::Default => ceiling,
        };
        let meter = control.meter();
        meter.attach(&job.checkpoint);
        Caller {
            model: RunModel::new(model, role, control),
            warmup: Warmup::new(warmup::needed(&model_id)),
            model_id,
            job,
            control,
            events,
            policy,
            limiter: AdaptiveLimiter::new(start, ceiling, policy.backoff_base, policy.backoff_max),
            meter_start: meter.totals(),
            pause: Mutex::new(None),
        }
    }

    /// What these calls used so far.
    pub fn usage(&self) -> UsageTotals {
        self.control.meter().totals().since(&self.meter_start)
    }

    /// The pause of a provider out of capacity, once one ended the calls.
    pub fn pause(self) -> Option<Pause> {
        self.pause
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The first pause stands: it is why the rest never went out.
    fn stop_for(&self, pause: Pause) {
        self.pause
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(pause);
        self.control.stop_for_provider();
    }

    /// One answer. `Err` when this call gave none and another may; `None`
    /// when the job stopped first.
    pub async fn ask(&self, messages: &Messages) -> Option<Result<String, String>> {
        self.answered(&self.request(messages), false).await
    }

    /// [`Self::ask`] about `picture`, for a model that sees. A server that
    /// answers with nothing but errors may take words all the same, so it
    /// doesn't stop the job.
    pub async fn ask_about(
        &self,
        messages: &Messages,
        picture: &Part,
    ) -> Option<Result<String, String>> {
        let mut request = self.request(messages);
        let parts = vec![Part::Text(messages.user.clone()), picture.clone()];
        request.messages = vec![Message::User(UserContent::Parts(parts))];
        self.answered(&request, true).await
    }

    fn request(&self, messages: &Messages) -> Request {
        model::request(&self.model_id, messages, &self.job.record.id)
    }

    async fn answered(&self, request: &Request, seen: bool) -> Option<Result<String, String>> {
        let mut passed = self.limiter.passed();
        loop {
            match self.sent(request).await? {
                Ok(text) => return Some(Ok(text)),
                Err(CallError::Transport {
                    message, reached, ..
                }) => {
                    let dropped =
                        throttle::dropped(&self.limiter, &mut passed, reached, self.policy);
                    let (wait, alone) = match dropped {
                        Dropped::Alone(wait) => (wait, true),
                        Dropped::WithTheRest(wait) => (wait, false),
                        Dropped::Pause(_) if seen && reached => return Some(Err(message)),
                        Dropped::Pause(pause) => {
                            self.stop_for(pause);
                            return None;
                        }
                    };
                    tokio::select! {
                        () = tokio::time::sleep(wait) => {}
                        () = self.control.stopped() => return None,
                    }
                    if alone {
                        return Some(Err(message));
                    }
                }
                Err(CallError::Quota(pause)) => {
                    self.stop_for(pause.without_body());
                    return None;
                }
                Err(CallError::Aborted) => return None,
                Err(CallError::Output(message)) => return Some(Err(message)),
            }
        }
    }

    /// The call once, in its turn and at the pace a busy provider asks for.
    async fn sent(&self, request: &Request) -> Option<Result<String, CallError>> {
        if self.control.is_stopping() {
            return None;
        }
        let mut permit = tokio::select! {
            permit = self.limiter.acquire() => permit,
            () = self.control.stopped() => return None,
        };
        // Warming the provider's cache, the first call goes alone.
        let _lead = tokio::select! {
            lead = self.warmup.enter() => lead,
            () = self.control.stopped() => return None,
        };
        if self.control.is_stopping() {
            return None;
        }
        loop {
            let answer = tokio::select! {
                biased;
                () = self.control.cancelled() => Err(CallError::Aborted),
                answer = self.call(request) => answer,
            };
            let Err(CallError::Transport {
                rate_limited: true,
                retry_after_ms,
                ..
            }) = answer
            else {
                return Some(answer);
            };
            let next = throttle::readmit(
                &self.limiter,
                permit,
                retry_after_ms,
                self.policy,
                self.control,
                self.events,
            );
            match next.await {
                Ok(next) => permit = next,
                Err(pause) => {
                    if let Some(pause) = pause {
                        self.stop_for(pause);
                    }
                    return None;
                }
            }
        }
    }

    async fn call(&self, request: &Request) -> Result<String, CallError> {
        let message = self.model.get().complete(request).await;
        self.warmup.open();
        // The meter journaled the call's attempts; show the total.
        (self.events)(&LaneEvent::Usage {
            usage: self.usage(),
        });
        for switch in self.model.get().take_switches() {
            let _ = self.job.checkpoint.record_switch(&switch);
            (self.events)(&LaneEvent::ModelSwitched { switch });
        }
        if matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
            return Err(classify(&message));
        }
        if self.limiter.record_success() {
            (self.events)(&throttle::shown(&self.limiter));
        }
        Ok(message.text())
    }
}
