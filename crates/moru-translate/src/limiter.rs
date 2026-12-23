//! Provider-call admission that sheds concurrency under overload (v1's
//! `_AdaptiveLimiter`).
//!
//! A fixed limit turns one slow provider into a congestion collapse: every
//! timed-out call becomes more concurrent load. This starts at `start`
//! permits, halves toward the floor on every transport failure and earns a
//! permit back per [`GROW_AFTER`] consecutive successes, up to `maximum`.
//! A provider that says 「too much at once」 also closes admission for as
//! long as it asks, and one burst of refusals halves it once: a rate limit
//! is a pace to find, not an outage.
//! The person running the job can move `maximum` while calls are in flight.

use std::pin::pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

/// Consecutive successes that earn one permit back.
pub const GROW_AFTER: u32 = 8;

#[derive(Debug)]
struct State {
    limit: usize,
    maximum: usize,
    active: usize,
    successes: u32,
    /// Every call that got through.
    passed: u64,
    failures: u32,
    /// The first transport failure since the last success.
    failing_since: Option<Instant>,
    /// No call starts before this: a throttling provider asked for the wait.
    opens_at: Option<Instant>,
    /// Goes up with every burst the provider refused.
    burst: u64,
    /// Below the ceiling because the provider throttled.
    throttled: bool,
}

impl State {
    fn opens_in(&self) -> Option<Duration> {
        self.opens_at
            .map(|at| at.saturating_duration_since(Instant::now()))
            .filter(|wait| !wait.is_zero())
    }
}

#[derive(Debug)]
pub struct AdaptiveLimiter {
    state: Mutex<State>,
    notify: Notify,
    floor: usize,
    backoff_base: Duration,
    backoff_max: Duration,
}

/// A held admission; dropping it frees the slot.
pub struct Permit<'a> {
    limiter: &'a AdaptiveLimiter,
    /// The burst its call goes out in.
    burst: u64,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.limiter.lock().active -= 1;
        self.limiter.notify.notify_waiters();
    }
}

impl AdaptiveLimiter {
    pub fn new(
        start: usize,
        maximum: usize,
        backoff_base: Duration,
        backoff_max: Duration,
    ) -> Self {
        let maximum = maximum.max(1);
        let floor = 1;
        AdaptiveLimiter {
            state: Mutex::new(State {
                limit: start.clamp(floor, maximum),
                maximum,
                active: 0,
                successes: 0,
                passed: 0,
                failures: 0,
                failing_since: None,
                opens_at: None,
                burst: 0,
                throttled: false,
            }),
            notify: Notify::new(),
            floor,
            backoff_base,
            backoff_max,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn limit(&self) -> usize {
        self.lock().limit
    }

    pub fn maximum(&self) -> usize {
        self.lock().maximum
    }

    /// A new ceiling. Lowering it holds back new calls until fewer than
    /// `maximum` are in flight; the ones already sent finish. Raising it
    /// lifts the current limit by the same step, so admission that shrank
    /// under overload stays that much below the ceiling.
    pub fn set_maximum(&self, maximum: usize) {
        let maximum = maximum.max(self.floor);
        let mut state = self.lock();
        let previous = std::mem::replace(&mut state.maximum, maximum);
        state.limit = match maximum.checked_sub(previous) {
            Some(raised) => state.limit.saturating_add(raised).min(maximum),
            None => state.limit.min(maximum),
        };
        drop(state);
        self.notify.notify_waiters();
    }

    /// How long every call has failed in transport; zero after a success.
    pub fn failing_for(&self) -> Duration {
        self.lock()
            .failing_since
            .map_or(Duration::ZERO, |since| since.elapsed())
    }

    /// Calls that got through so far. A call that fails while this stands
    /// still met what every other call meets.
    pub fn passed(&self) -> u64 {
        self.lock().passed
    }

    /// How long until a throttling provider takes calls again.
    pub fn opens_in(&self) -> Option<Duration> {
        self.lock().opens_in()
    }

    pub async fn acquire(&self) -> Permit<'_> {
        loop {
            let mut notified = pin!(self.notify.notified());
            notified.as_mut().enable();
            let closed = {
                let mut state = self.lock();
                let closed = state.opens_in();
                if closed.is_none() && state.active < state.limit {
                    state.active += 1;
                    return Permit {
                        limiter: self,
                        burst: state.burst,
                    };
                }
                closed
            };
            match closed {
                Some(wait) => tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = notified => {}
                },
                None => notified.await,
            }
        }
    }

    /// A slot once `wait` is over.
    pub async fn acquire_after(&self, wait: Duration) -> Permit<'_> {
        tokio::time::sleep(wait).await;
        self.acquire().await
    }

    /// Returns whether what a throttled run shows changed: this was its
    /// first call to get through again, or it earned a slot back.
    pub fn record_success(&self) -> bool {
        let mut state = self.lock();
        let was_refused = state.failing_since.take().is_some();
        state.failures = 0;
        state.passed += 1;
        let mut grew = false;
        if state.limit < state.maximum {
            state.successes += 1;
            if state.successes >= GROW_AFTER {
                state.successes = 0;
                state.limit += 1;
                grew = true;
            }
        }
        let changed = state.throttled && (was_refused || grew);
        state.throttled &= state.limit < state.maximum;
        drop(state);
        if grew {
            // A raised ceiling wakes a waiter itself: releases only notify
            // for the slot they free.
            self.notify.notify_waiters();
        }
        changed
    }

    /// The call of `permit` was refused for sending too much at once. No
    /// call starts before the provider's `wait` is over, nor before a
    /// backoff that doubles while nothing gets through. Calls of one burst
    /// are refused together: only the first of them shrinks admission.
    pub fn record_throttled(&self, permit: Permit<'_>, wait: Option<Duration>) {
        let mut state = self.lock();
        let now = Instant::now();
        state.failing_since.get_or_insert(now);
        state.throttled = true;
        let mut closed = wait.unwrap_or_default();
        if permit.burst == state.burst {
            state.burst += 1;
            state.successes = 0;
            state.failures += 1;
            state.limit = (state.limit / 2).max(self.floor);
            closed = closed.max(self.backoff(state.failures));
        }
        state.opens_at = state.opens_at.max(Some(now + closed));
        drop(state);
        drop(permit);
    }

    /// Halve admission; returns how long the caller backs off.
    pub fn record_transport_failure(&self) -> Duration {
        let mut state = self.lock();
        state.successes = 0;
        state.failures += 1;
        if state.failing_since.is_none() {
            state.failing_since = Some(Instant::now());
        }
        state.limit = (state.limit / 2).max(self.floor);
        self.backoff(state.failures)
    }

    fn backoff(&self, failures: u32) -> Duration {
        let doubling = 2u32.saturating_pow(failures.saturating_sub(1));
        self.backoff_base
            .saturating_mul(doubling)
            .min(self.backoff_max)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{AdaptiveLimiter, GROW_AFTER};

    #[test]
    fn halves_on_failure_and_grows_back() {
        let limiter = AdaptiveLimiter::new(8, 8, Duration::from_secs(2), Duration::from_secs(60));
        assert_eq!(limiter.record_transport_failure(), Duration::from_secs(2));
        assert_eq!(limiter.limit(), 4);
        assert_eq!(limiter.record_transport_failure(), Duration::from_secs(4));
        assert_eq!(limiter.limit(), 2);
        for _ in 0..GROW_AFTER {
            limiter.record_success();
        }
        assert_eq!(limiter.limit(), 3);
        assert_eq!(limiter.failing_for(), Duration::ZERO);
    }

    #[test]
    fn backoff_is_capped() {
        let limiter = AdaptiveLimiter::new(1, 1, Duration::from_secs(2), Duration::from_secs(60));
        let mut last = Duration::ZERO;
        for _ in 0..10 {
            last = limiter.record_transport_failure();
        }
        assert_eq!(last, Duration::from_secs(60));
        assert_eq!(limiter.limit(), 1);
    }

    #[tokio::test]
    async fn waits_for_a_free_slot() {
        let limiter = AdaptiveLimiter::new(1, 1, Duration::ZERO, Duration::ZERO);
        let first = limiter.acquire().await;
        let second = tokio::time::timeout(Duration::from_millis(20), limiter.acquire()).await;
        assert!(second.is_err());
        drop(first);
        let third = tokio::time::timeout(Duration::from_millis(200), limiter.acquire()).await;
        assert!(third.is_ok());
    }

    #[tokio::test]
    async fn one_burst_of_refusals_halves_once_and_waits_as_long_as_asked() {
        let ms = Duration::from_millis;
        let limiter = AdaptiveLimiter::new(8, 8, ms(1), ms(20));
        let mut burst = Vec::new();
        for _ in 0..8 {
            burst.push(limiter.acquire().await);
        }
        let last = burst.pop().unwrap();
        for permit in burst {
            limiter.record_throttled(permit, Some(ms(60)));
        }
        assert_eq!(limiter.limit(), 4);
        let started = tokio::time::Instant::now();
        let next = limiter.acquire().await;
        assert!(started.elapsed() >= ms(50), "{:?}", started.elapsed());
        // A straggler of the first burst says nothing about the new pace.
        limiter.record_throttled(last, None);
        assert_eq!((limiter.limit(), limiter.opens_in()), (4, None));
        // Refused again at the new pace: slower still.
        limiter.record_throttled(next, None);
        assert_eq!(limiter.limit(), 2);
        assert!(limiter.opens_in().is_some());
        assert!(limiter.failing_for() > Duration::ZERO);

        // Getting through shows once, then each slot it earns back.
        let shown = (0..GROW_AFTER * 6)
            .filter(|_| limiter.record_success())
            .count();
        assert_eq!((limiter.limit(), shown), (8, 7));
        assert_eq!(limiter.failing_for(), Duration::ZERO);
        assert!(!limiter.record_success());
    }

    #[tokio::test]
    async fn moving_the_ceiling_while_permits_are_held() {
        let limiter = AdaptiveLimiter::new(4, 4, Duration::ZERO, Duration::ZERO);
        let short = Duration::from_millis(20);
        let mut held = Vec::new();
        for _ in 0..4 {
            held.push(limiter.acquire().await);
        }
        // Lowered under four calls in flight: they finish, and nothing new
        // starts until fewer than two remain.
        limiter.set_maximum(2);
        assert_eq!((limiter.maximum(), limiter.limit()), (2, 2));
        held.truncate(2);
        assert!(
            tokio::time::timeout(short, limiter.acquire())
                .await
                .is_err()
        );
        held.pop();
        held.push(
            tokio::time::timeout(short, limiter.acquire())
                .await
                .unwrap(),
        );
        assert!(
            tokio::time::timeout(short, limiter.acquire())
                .await
                .is_err()
        );
        // Raised with every slot taken: a waiting call starts without any
        // other call finishing.
        let (waiter, ()) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(1), limiter.acquire()),
            async {
                tokio::time::sleep(short).await;
                limiter.set_maximum(3);
            }
        );
        held.push(waiter.unwrap());
        assert_eq!((limiter.maximum(), limiter.limit()), (3, 3));
        assert!(
            tokio::time::timeout(short, limiter.acquire())
                .await
                .is_err()
        );
    }

    #[test]
    fn a_raised_ceiling_keeps_the_overload_gap() {
        let limiter = AdaptiveLimiter::new(8, 8, Duration::from_secs(2), Duration::from_secs(60));
        limiter.record_transport_failure();
        assert_eq!(limiter.limit(), 4);
        limiter.set_maximum(10);
        assert_eq!(limiter.limit(), 6);
        limiter.set_maximum(3);
        assert_eq!(limiter.limit(), 3);
        for _ in 0..GROW_AFTER {
            limiter.record_success();
        }
        assert_eq!(limiter.limit(), 3);
        limiter.set_maximum(0);
        assert_eq!((limiter.maximum(), limiter.limit()), (1, 1));
    }
}
