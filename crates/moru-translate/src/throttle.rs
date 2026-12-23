//! Carrying on under a provider's rate limit: a call refused for sending
//! too much at once gives its slot back, waits as long as the provider asks
//! and goes out again at a slower pace. Only a provider that lets nothing
//! through for [`TransportPolicy::throttle_give_up`] pauses the run.

use std::time::Duration;

use crate::job::{JobControl, Pause, PauseReason, now_ms};
use crate::lane::{EventSink, LaneEvent, TransportPolicy};
use crate::limiter::{AdaptiveLimiter, Permit};

/// What a throttled run shows: when calls go again and how many at once.
pub(crate) fn shown(limiter: &AdaptiveLimiter) -> LaneEvent {
    LaneEvent::Throttled {
        until_ms: limiter
            .opens_in()
            .map(|wait| now_ms() + wait.as_millis() as u64),
        at_once: limiter.limit(),
    }
}

/// The next slot for the call `permit` held when the provider refused it.
/// `Err` when the run ends first: with a pause when the provider let
/// nothing through for too long, without one when something else stopped it.
pub(crate) async fn readmit<'l>(
    limiter: &'l AdaptiveLimiter,
    permit: Permit<'l>,
    retry_after_ms: Option<u64>,
    policy: &TransportPolicy,
    control: &JobControl,
    events: EventSink<'_>,
) -> Result<Permit<'l>, Option<Pause>> {
    limiter.record_throttled(permit, retry_after_ms.map(Duration::from_millis));
    if limiter.failing_for() >= policy.throttle_give_up {
        // Whatever wait it named has not been true so far.
        return Err(Some(Pause {
            reason: PauseReason::RateLimit,
            resume_at_ms: None,
            detail: String::new(),
        }));
    }
    events(&shown(limiter));
    let permit = tokio::select! {
        permit = limiter.acquire() => permit,
        () = control.stopped() => return Err(None),
    };
    if control.is_stopping() {
        return Err(None);
    }
    Ok(permit)
}
