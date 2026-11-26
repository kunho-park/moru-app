//! Cache warm-up (HARNESS §5-2): where a provider shares a prompt cache
//! only after the first response to that prompt (Anthropic's API, DeepSeek),
//! many first calls at once would each write the cache. The first call with
//! a prompt goes alone and the rest follow once it returns or fails. The
//! requests are the same bytes either way; only their order changes.

use std::pin::pin;
use std::sync::Mutex;

use tokio::sync::Notify;

/// Whether `model_id`'s route needs a first call alone to share its cache.
pub fn needed(model_id: &str) -> bool {
    let (provider, model) = model_id.split_once('/').unwrap_or((model_id, ""));
    match provider {
        "anthropic" | "deepseek" => true,
        // An aggregator keeps the upstream's cache rules.
        "openrouter" => model.starts_with("anthropic/") || model.starts_with("deepseek/"),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Cold,
    Warming,
    Warm,
}

/// One prompt's gate: the first caller leads, the others wait until it
/// opens.
#[derive(Debug)]
pub struct Warmup {
    state: Mutex<State>,
    opened: Notify,
}

/// The leading call's hold on the gate; dropping it opens the gate, so a
/// leader that gives up never leaves the others waiting.
#[derive(Debug)]
pub struct Lead<'a>(&'a Warmup);

impl Drop for Lead<'_> {
    fn drop(&mut self) {
        self.0.open();
    }
}

impl Warmup {
    /// Open from the start when the route does not need it.
    pub fn new(needed: bool) -> Warmup {
        Warmup {
            state: Mutex::new(if needed { State::Cold } else { State::Warm }),
            opened: Notify::new(),
        }
    }

    /// No call has gone out yet.
    pub fn is_cold(&self) -> bool {
        *self.lock() == State::Cold
    }

    /// `Some` for the call that goes first, after which the gate opens;
    /// everyone else returns once it is open.
    pub async fn enter(&self) -> Option<Lead<'_>> {
        loop {
            let mut opened = pin!(self.opened.notified());
            opened.as_mut().enable();
            {
                let mut state = self.lock();
                match *state {
                    State::Warm => return None,
                    State::Cold => {
                        *state = State::Warming;
                        return Some(Lead(self));
                    }
                    State::Warming => {}
                }
            }
            opened.await;
        }
    }

    /// A response came back: the cache is shared from now on.
    pub fn open(&self) {
        let mut state = self.lock();
        if *state != State::Warm {
            *state = State::Warm;
            drop(state);
            self.opened.notify_waiters();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn routes_that_share_a_cache_only_after_a_response() {
        for id in [
            "anthropic/claude-haiku-5-5",
            "deepseek/deepseek-v4-flash",
            "openrouter/anthropic/claude-sonnet-5-5",
            "openrouter/deepseek/deepseek-v4-flash",
        ] {
            assert!(needed(id), "{id}");
        }
        for id in [
            "openai/gpt-5.5",
            "google/gemini-3.5-flash",
            "openrouter/qwen/qwen3.7-flash",
            "ollama/qwen3:8b",
            "chatgpt/gpt-5.5",
            "scripted/model",
        ] {
            assert!(!needed(id), "{id}");
        }
    }

    #[tokio::test]
    async fn the_first_caller_goes_alone_until_it_opens_the_gate() {
        let gate = Arc::new(Warmup::new(true));
        assert!(gate.is_cold());
        let lead = gate.enter().await;
        assert!(lead.is_some());
        assert!(!gate.is_cold());
        let follower = {
            let gate = gate.clone();
            tokio::spawn(async move { gate.enter().await.is_none() })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!follower.is_finished());
        drop(lead);
        assert!(follower.await.unwrap());
        assert!(Warmup::new(false).enter().await.is_none());
    }
}
