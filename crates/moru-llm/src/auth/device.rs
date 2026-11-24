//! Polling an RFC 8628 device-code grant, ported from omp
//! `registry/oauth/device-code.ts`: the provider's interval (five seconds by
//! default, one at least), five more seconds for every `slow_down`, and a
//! deadline from the code's lifetime.

use std::time::Duration;

use tokio::time::Instant;

use super::AuthError;

const MINIMUM_INTERVAL_SECONDS: f64 = 1.0;
const DEFAULT_INTERVAL_SECONDS: f64 = 5.0;
const SLOW_DOWN_INCREMENT_SECONDS: f64 = 5.0;

/// The length of one protocol second. Always one real second in the product;
/// tests shrink it so a slow_down costs milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pacing {
    pub second: Duration,
}

impl Default for Pacing {
    fn default() -> Self {
        Pacing {
            second: Duration::from_secs(1),
        }
    }
}

impl Pacing {
    pub fn seconds(&self, seconds: f64) -> Duration {
        self.second.mul_f64(seconds.max(0.0))
    }
}

/// One poll's verdict.
#[derive(Debug)]
pub enum PollOutcome<T> {
    Complete(T),
    Pending,
    /// Poll less often: five seconds more from now on, or exactly
    /// `retry_after` seconds before the next poll when the provider says so.
    SlowDown {
        retry_after: Option<f64>,
    },
    Failed(AuthError),
}

/// Polls until the grant completes, fails or the code expires.
pub async fn poll_device_code<T, F, Fut>(
    pacing: Pacing,
    interval_seconds: Option<f64>,
    expires_in_seconds: Option<f64>,
    mut poll: F,
) -> Result<T, AuthError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = PollOutcome<T>>,
{
    let deadline = expires_in_seconds.map(|seconds| Instant::now() + pacing.seconds(seconds));
    let mut interval = interval_seconds
        .unwrap_or(DEFAULT_INTERVAL_SECONDS)
        .max(MINIMUM_INTERVAL_SECONDS);
    let mut slowed_down = false;
    let expired = |now: Instant| deadline.is_some_and(|deadline| now >= deadline);
    loop {
        if expired(Instant::now()) {
            break;
        }
        let wait = match poll().await {
            PollOutcome::Complete(value) => return Ok(value),
            PollOutcome::Failed(error) => return Err(error),
            PollOutcome::Pending => interval,
            PollOutcome::SlowDown { retry_after: None } => {
                slowed_down = true;
                interval += SLOW_DOWN_INCREMENT_SECONDS;
                interval
            }
            PollOutcome::SlowDown {
                retry_after: Some(seconds),
            } => interval.max(seconds),
        };
        let now = Instant::now();
        if expired(now) {
            break;
        }
        let mut sleep = pacing.seconds(wait);
        if let Some(deadline) = deadline {
            sleep = sleep.min(deadline - now);
        }
        tokio::time::sleep(sleep).await;
    }
    Err(AuthError::Timeout(if slowed_down {
        "the device code expired after the provider asked to slow down; this is often clock drift in WSL or a VM, so sync the clock and try again".into()
    } else {
        "the device code expired before the sign-in finished".into()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slow_down_stretches_the_interval_and_expiry_stops_polling() {
        let pacing = Pacing {
            second: Duration::from_millis(5),
        };
        let mut calls = 0;
        let mut stamps = Vec::new();
        let result: Result<(), AuthError> = poll_device_code(pacing, Some(1.0), Some(20.0), || {
            calls += 1;
            stamps.push(Instant::now());
            let outcome = if calls == 2 {
                PollOutcome::SlowDown { retry_after: None }
            } else {
                PollOutcome::Pending
            };
            async move { outcome }
        })
        .await;
        assert!(
            matches!(result, Err(AuthError::Timeout(message)) if message.contains("slow down"))
        );
        // One second between the first polls, six after the slow_down.
        assert!(stamps[1] - stamps[0] >= Duration::from_millis(5));
        assert!(stamps[2] - stamps[1] >= Duration::from_millis(30));
    }
}
