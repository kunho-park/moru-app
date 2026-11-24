//! Steering and follow-up queues (omp `Agent.steer` / `followUp`,
//! `packages/agent/src/agent.ts`).
//!
//! Steering lands at the next turn boundary: after the running tool batch,
//! cancelling only the calls marked interruptible. A follow-up waits until the
//! agent would otherwise stop.

use std::collections::VecDeque;
use std::sync::Mutex;

use tokio::sync::Notify;

use crate::message::AgentMessage;

/// How many queued messages one delivery takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeliveryMode {
    /// Everything queued, at once.
    All,
    /// One message per turn (omp's default).
    #[default]
    OneAtATime,
}

#[derive(Debug, Default)]
pub struct MessageQueue {
    state: Mutex<QueueState>,
    pushed: Notify,
}

#[derive(Debug, Default)]
struct QueueState {
    items: VecDeque<AgentMessage>,
    mode: DeliveryMode,
}

impl MessageQueue {
    pub fn new(mode: DeliveryMode) -> Self {
        MessageQueue {
            state: Mutex::new(QueueState {
                items: VecDeque::new(),
                mode,
            }),
            pushed: Notify::new(),
        }
    }

    pub fn push(&self, message: AgentMessage) {
        self.lock().items.push_back(message);
        self.pushed.notify_waiters();
    }

    pub fn set_mode(&self, mode: DeliveryMode) {
        self.lock().mode = mode;
    }

    pub fn is_empty(&self) -> bool {
        self.lock().items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lock().items.len()
    }

    /// The next delivery, removed from the queue.
    pub fn take(&self) -> Vec<AgentMessage> {
        let mut state = self.lock();
        let count = match state.mode {
            DeliveryMode::All => state.items.len(),
            DeliveryMode::OneAtATime => state.items.len().min(1),
        };
        state.items.drain(..count).collect()
    }

    pub fn clear(&self) -> Vec<AgentMessage> {
        self.lock().items.drain(..).collect()
    }

    /// Resolves once the queue holds something.
    pub async fn wait_pending(&self) {
        loop {
            let pushed = self.pushed.notified();
            tokio::pin!(pushed);
            pushed.as_mut().enable();
            if !self.is_empty() {
                return;
            }
            pushed.await;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
