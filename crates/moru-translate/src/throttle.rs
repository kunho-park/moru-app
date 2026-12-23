//! Carrying on when a provider does not take a call. One refused for sending
//! too much at once gives its slot back, waits as long as the provider asks
//! and goes out again at a slower pace; only a provider that lets nothing
//! through for [`TransportPolicy::throttle_give_up`] pauses the run. A call
//! the connection or the server dropped goes out again too, and it is the
//! call's own failure only while others get through ([`dropped`]).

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

/// What a dropped call does next.
#[derive(Debug, PartialEq)]
pub(crate) enum Dropped {
    /// It may be the call: one of its own tries is spent, and it backs off
    /// this long before the next.
    Alone(Duration),
    /// The server is out of reach for every call: no try is spent. It goes
    /// out again after this.
    WithTheRest(Duration),
    /// Nothing got through for [`TransportPolicy::capacity_give_up`]: the run
    /// pauses, and what it still had to ask waits.
    Pause(Pause),
}

/// Count a call the connection or the server dropped. `passed` is what
/// [`AdaptiveLimiter::passed`] said when the call was first sent, or when it
/// last spent a try. `reached`: the server answered, if only with an error,
/// so it may be this call it can't serve.
///
/// Without this a lost connection used up every call's tries within a minute
/// and the run ended with all its rows failed.
pub(crate) fn dropped(
    limiter: &AdaptiveLimiter,
    passed: &mut u64,
    reached: bool,
    policy: &TransportPolicy,
) -> Dropped {
    let wait = limiter.record_transport_failure();
    let now = limiter.passed();
    if std::mem::replace(passed, now) != now {
        return Dropped::Alone(wait);
    }
    if limiter.failing_for() >= policy.capacity_give_up {
        return Dropped::Pause(Pause {
            reason: PauseReason::Unreachable,
            resume_at_ms: None,
            detail: String::new(),
        });
    }
    if reached {
        Dropped::Alone(wait)
    } else {
        Dropped::WithTheRest(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_call_is_its_own_fault_only_while_others_get_through() {
        let second = Duration::from_secs(1);
        let limiter = AdaptiveLimiter::new(4, 4, second, second * 8);
        let policy = TransportPolicy {
            capacity_give_up: Duration::from_millis(30),
            ..TransportPolicy::default()
        };
        let mut passed = limiter.passed();
        let mut lost = |reached| dropped(&limiter, &mut passed, reached, &policy);
        assert_eq!(lost(false), Dropped::WithTheRest(second));
        assert_eq!(lost(false), Dropped::WithTheRest(second * 2));
        limiter.record_success();
        assert_eq!(lost(false), Dropped::Alone(second));
        // Since then nothing did, but a server that answers may mean the call.
        assert_eq!(lost(false), Dropped::WithTheRest(second * 2));
        assert_eq!(lost(true), Dropped::Alone(second * 4));
        std::thread::sleep(policy.capacity_give_up);
        let Dropped::Pause(pause) = lost(true) else {
            panic!("nothing got through for as long as a run waits");
        };
        assert_eq!(pause.reason, PauseReason::Unreachable);
    }
}
