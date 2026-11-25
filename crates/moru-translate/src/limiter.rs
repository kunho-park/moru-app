//! Provider-call admission that sheds concurrency under overload (v1's
//! `_AdaptiveLimiter`).
//!
//! A fixed limit turns one slow provider into a congestion collapse: every
//! timed-out call becomes more concurrent load. This starts at `start`
//! permits, halves toward the floor on every transport failure and earns a
//! permit back per [`GROW_AFTER`] consecutive successes, up to `maximum`.

use std::pin::pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

/// Consecutive successes that earn one permit back.
pub const GROW_AFTER: u32 = 8;

#[derive(Debug)]
struct State {
    limit: usize,
    active: usize,
    successes: u32,
    failures: u32,
    /// The first transport failure since the last success.
    failing_since: Option<Instant>,
}

#[derive(Debug)]
pub struct AdaptiveLimiter {
    state: Mutex<State>,
    notify: Notify,
    maximum: usize,
    floor: usize,
    backoff_base: Duration,
    backoff_max: Duration,
}

/// A held admission; dropping it frees the slot.
pub struct Permit<'a> {
    limiter: &'a AdaptiveLimiter,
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
                active: 0,
                successes: 0,
                failures: 0,
                failing_since: None,
            }),
            notify: Notify::new(),
            maximum,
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

    /// How long every call has failed in transport; zero after a success.
    pub fn failing_for(&self) -> Duration {
        self.lock()
            .failing_since
            .map_or(Duration::ZERO, |since| since.elapsed())
    }

    pub async fn acquire(&self) -> Permit<'_> {
        loop {
            let mut notified = pin!(self.notify.notified());
            notified.as_mut().enable();
            {
                let mut state = self.lock();
                if state.active < state.limit {
                    state.active += 1;
                    return Permit { limiter: self };
                }
            }
            notified.await;
        }
    }

    pub fn record_success(&self) {
        let mut state = self.lock();
        state.failures = 0;
        state.failing_since = None;
        if state.limit >= self.maximum {
            return;
        }
        state.successes += 1;
        if state.successes >= GROW_AFTER {
            state.successes = 0;
            state.limit += 1;
            drop(state);
            // A raised ceiling wakes a waiter itself: releases only notify
            // for the slot they free.
            self.notify.notify_waiters();
        }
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
        let doubling = 2u32.saturating_pow(state.failures - 1);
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
}
