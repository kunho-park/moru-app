//! The models a role talks to: a primary and its fallback chain (omp
//! `coding-agent/src/session/retry-fallback-chains.ts` and the retry handling
//! around it), with retries, cooldowns and per-call cost records.
//!
//! A failed attempt is classified with `moru-llm`'s error flags. Rate limits,
//! used-up quotas and overloaded hosts move the role to the next model in its
//! chain and put the failed one on a cooldown; when the cooldown runs out the
//! role returns to it (omp's `cooldown-expiry` revert policy). Other
//! retriable failures are retried on the same model with backoff.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{Stream, StreamExt};
use moru_llm::retry::{self, Flag, RateLimitReason};
use moru_llm::{
    AssistantMessage, Block, Client, Effort, Event, Model, Request, StopReason, ToolCall,
};
use tokio_util::sync::CancellationToken;

use crate::cost::CostLedger;
use crate::event::RetryNotice;
use crate::time::now_ms;

pub type EventBoxStream = Pin<Box<dyn Stream<Item = Event> + Send>>;

/// Something that streams assistant turns: `moru_llm::Client`, or a scripted
/// stand-in in tests and dev runs.
pub trait ModelClient: Send + Sync {
    fn model(&self) -> &Model;
    fn stream(&self, request: &Request) -> EventBoxStream;
}

impl ModelClient for Client {
    fn model(&self) -> &Model {
        Client::model(self)
    }

    fn stream(&self, request: &Request) -> EventBoxStream {
        Box::pin(Client::stream(self, request))
    }
}

/// One entry of a chain: a client and the reasoning effort to use with it
/// (omp's `provider/model:effort` selector).
#[derive(Clone)]
pub struct ModelSlot {
    pub client: Arc<dyn ModelClient>,
    pub reasoning: Option<Effort>,
}

impl ModelSlot {
    pub fn new(client: Arc<dyn ModelClient>) -> Self {
        ModelSlot {
            client,
            reasoning: None,
        }
    }

    pub fn with_reasoning(mut self, effort: Effort) -> Self {
        self.reasoning = Some(effort);
        self
    }

    /// `provider/model`, without the effort.
    pub fn name(&self) -> String {
        let model = self.client.model();
        format!("{}/{}", model.provider, model.id)
    }

    /// `provider/model[:effort]`.
    pub fn selector(&self) -> String {
        match self.reasoning {
            Some(effort) => format!("{}:{effort}", self.name()),
            None => self.name(),
        }
    }
}

/// Retries on one model before giving up on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_retries: u32,
    /// First backoff; doubles per retry up to `max_delay_ms`, minus up to
    /// 25 % jitter (omp `calculateRetryBackoffDelayMs`).
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    /// A server asking for a longer wait than this is not waited for.
    pub max_wait_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            max_retries: 3,
            base_delay_ms: 2_000,
            max_delay_ms: 8_000,
            max_wait_ms: 60_000,
        }
    }
}

impl RetryPolicy {
    pub fn backoff_ms(&self, retries_done: u32) -> u64 {
        let doubled = self
            .base_delay_ms
            .saturating_mul(1u64 << retries_done.min(20))
            .min(self.max_delay_ms);
        let jitter = (now_ms().unsigned_abs() % 1000) as f64 / 1000.0 * 0.25;
        (doubled as f64 * (1.0 - jitter)) as u64
    }
}

/// Why an attempt failed, as far as switching models is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// The account's quota or plan limit is spent.
    UsageLimit,
    RateLimit,
    /// The host or model is out of capacity.
    Overloaded,
    /// Worth retrying as is (network, 5xx, empty response, …).
    Transient,
    /// Retrying will not help (bad request, auth, context overflow, …).
    Fatal,
}

pub fn classify_failure(message: &AssistantMessage) -> FailureKind {
    let id = message.error_id.unwrap_or(0);
    let status = message.error_status;
    let text = message.error_message.as_deref();
    if retry::is_context_overflow(id, text, status) || retry::is(id, Flag::AUTH_FAILED) {
        return FailureKind::Fatal;
    }
    if retry::is(id, Flag::USAGE_LIMIT) || retry::is_usage_limit_outcome(status, text) {
        return FailureKind::UsageLimit;
    }
    let reason = text.map(retry::parse_rate_limit_reason);
    if status == Some(429)
        || matches!(
            reason,
            Some(RateLimitReason::RateLimitExceeded | RateLimitReason::ConcurrentLimit)
        )
    {
        return FailureKind::RateLimit;
    }
    if matches!(status, Some(503 | 529))
        || reason == Some(RateLimitReason::ModelCapacityExhausted)
        || text.is_some_and(|text| text.to_ascii_lowercase().contains("overloaded"))
    {
        return FailureKind::Overloaded;
    }
    if retry::retriable(id) {
        return FailureKind::Transient;
    }
    FailureKind::Fatal
}

/// Live notices of one turn.
// Passed by value to a callback and never stored; boxing deltas would cost
// an allocation per streamed event.
#[allow(clippy::large_enum_variant)]
pub enum TurnEvent<'a> {
    /// An attempt's stream opened on this model.
    Started(&'a Model),
    /// A content event of the open attempt (never `Start`, `Done` or `Error`).
    Delta(Event),
    /// The open attempt failed and another follows.
    Retry(RetryNotice),
}

enum Decision {
    Switch(usize),
    Retry(u64),
    GiveUp,
}

/// The models of one role (`default`, `compaction`, a translation lane, …).
pub struct RoleModels {
    role: String,
    chain: Vec<ModelSlot>,
    cooldowns: Mutex<Vec<Option<Instant>>>,
    retry: RetryPolicy,
    ledger: Arc<CostLedger>,
}

impl RoleModels {
    pub fn new(role: impl Into<String>, primary: ModelSlot) -> Self {
        RoleModels {
            role: role.into(),
            chain: vec![primary],
            cooldowns: Mutex::new(vec![None]),
            retry: RetryPolicy::default(),
            ledger: Arc::new(CostLedger::new()),
        }
    }

    /// Models to try, in order, when the primary is rate limited, out of
    /// quota or overloaded.
    pub fn with_fallbacks(mut self, fallbacks: impl IntoIterator<Item = ModelSlot>) -> Self {
        self.chain.extend(fallbacks);
        *self.lock_cooldowns() = vec![None; self.chain.len()];
        self
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Records into a ledger shared with other roles.
    pub fn with_ledger(mut self, ledger: Arc<CostLedger>) -> Self {
        self.ledger = ledger;
        self
    }

    pub fn role(&self) -> &str {
        &self.role
    }

    pub fn chain(&self) -> &[ModelSlot] {
        &self.chain
    }

    pub fn ledger(&self) -> &Arc<CostLedger> {
        &self.ledger
    }

    /// The slot the next turn starts on: the first one not cooling down, or
    /// the one whose cooldown ends first.
    pub fn current(&self) -> &ModelSlot {
        &self.chain[self.pick()]
    }

    fn pick(&self) -> usize {
        let now = Instant::now();
        let cooldowns = self.lock_cooldowns();
        if let Some(index) = cooldowns
            .iter()
            .position(|until| until.is_none_or(|until| until <= now))
        {
            return index;
        }
        cooldowns
            .iter()
            .enumerate()
            .min_by_key(|(_, until)| **until)
            .map_or(0, |(index, _)| index)
    }

    fn next_available(&self, after: usize) -> Option<usize> {
        let now = Instant::now();
        let cooldowns = self.lock_cooldowns();
        (after + 1..self.chain.len())
            .chain(0..after)
            .find(|&index| cooldowns[index].is_none_or(|until| until <= now))
    }

    fn cool_down(&self, index: usize, ms: u64) {
        self.lock_cooldowns()[index] = Some(Instant::now() + Duration::from_millis(ms));
    }

    fn decide(&self, index: usize, retries: u32, message: &AssistantMessage) -> Decision {
        let kind = classify_failure(message);
        let text = message.error_message.as_deref();
        let hint = text.and_then(|text| retry::extract_retry_hint(None, Some(text), None));
        let can_retry = retries < self.retry.max_retries;
        let wait = |fallback: u64| {
            let delay = hint.unwrap_or(fallback);
            (delay <= self.retry.max_wait_ms).then_some(delay)
        };
        match kind {
            FailureKind::UsageLimit | FailureKind::RateLimit | FailureKind::Overloaded => {
                let reason = text.map_or(RateLimitReason::Unknown, retry::parse_rate_limit_reason);
                let cooldown = hint.unwrap_or_else(|| match kind {
                    FailureKind::Overloaded => {
                        retry::rate_limit_backoff_ms(RateLimitReason::ModelCapacityExhausted)
                    }
                    FailureKind::RateLimit if reason == RateLimitReason::Unknown => {
                        retry::rate_limit_backoff_ms(RateLimitReason::RateLimitExceeded)
                    }
                    _ => retry::rate_limit_backoff_ms(reason),
                });
                self.cool_down(index, cooldown);
                if let Some(next) = self.next_available(index) {
                    return Decision::Switch(next);
                }
                match wait(self.retry.backoff_ms(retries)) {
                    Some(delay) if can_retry && kind != FailureKind::UsageLimit => {
                        Decision::Retry(delay)
                    }
                    _ => Decision::GiveUp,
                }
            }
            FailureKind::Transient => match wait(self.retry.backoff_ms(retries)) {
                Some(delay) if can_retry => Decision::Retry(delay),
                _ => self
                    .next_available(index)
                    .map_or(Decision::GiveUp, Decision::Switch),
            },
            FailureKind::Fatal => Decision::GiveUp,
        }
    }

    /// Runs one assistant turn: streams it, retries or falls back on
    /// classified failures, records every attempt in the ledger, and returns
    /// the final message. A cancelled turn returns `aborted` with what had
    /// streamed so far (completed tool calls only).
    pub async fn run_turn(
        &self,
        mut request: Request,
        purpose: &str,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(TurnEvent<'_>) + Send),
    ) -> AssistantMessage {
        let base_reasoning = request.reasoning;
        let mut index = self.pick();
        let mut retries = 0;
        loop {
            let slot = &self.chain[index];
            let model = slot.client.model();
            request.reasoning = slot.reasoning.or(base_reasoning);
            let mut stream = slot.client.stream(&request);
            let mut partial = Partial::default();
            let finished = loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break None,
                    event = stream.next() => match event {
                        Some(Event::Start) => on_event(TurnEvent::Started(model)),
                        Some(Event::Done { message, .. } | Event::Error { message, .. }) => {
                            break Some(message)
                        }
                        Some(event) => {
                            partial.apply(&event);
                            on_event(TurnEvent::Delta(event));
                        }
                        None => break Some(ended_without_result(model, std::mem::take(&mut partial))),
                    },
                }
            };
            drop(stream);
            let Some(message) = finished else {
                let message = aborted(model, partial);
                self.ledger.record(&self.role, purpose, &message, now_ms());
                return message;
            };
            self.ledger.record(&self.role, purpose, &message, now_ms());
            if message.stop_reason != StopReason::Error {
                return message;
            }
            let (next, delay) = match self.decide(index, retries, &message) {
                Decision::GiveUp => return message,
                Decision::Switch(next) => (next, 0),
                Decision::Retry(delay) => (index, delay),
            };
            retries = if next == index { retries + 1 } else { 0 };
            on_event(TurnEvent::Retry(RetryNotice {
                role: self.role.clone(),
                from: slot.name(),
                to: self.chain[next].name(),
                attempt: retries,
                delay_ms: delay,
                error: message.error_message.clone().unwrap_or_default(),
            }));
            index = next;
            if delay > 0 {
                tokio::select! {
                    _ = cancel.cancelled() => return aborted(model, Partial::default()),
                    _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
                }
            }
        }
    }

    fn lock_cooldowns(&self) -> std::sync::MutexGuard<'_, Vec<Option<Instant>>> {
        self.cooldowns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The content an attempt streamed so far, folded from its deltas. Only tool
/// calls that reached `ToolCallEnd` count: partial arguments are unsafe to
/// keep (omp `retainCompletedToolCalls`).
#[derive(Default)]
struct Partial {
    blocks: Vec<(usize, Block)>,
}

impl Partial {
    fn block(&mut self, index: usize, empty: impl FnOnce() -> Block) -> &mut Block {
        let position = match self.blocks.iter().position(|(at, _)| *at == index) {
            Some(position) => position,
            None => {
                self.blocks.push((index, empty()));
                self.blocks.len() - 1
            }
        };
        &mut self.blocks[position].1
    }

    fn apply(&mut self, event: &Event) {
        let text = || Block::Text {
            text: String::new(),
            signature: None,
        };
        let thinking = || Block::Thinking {
            thinking: String::new(),
            signature: None,
        };
        match event {
            Event::TextStart { index } => {
                self.block(*index, text);
            }
            Event::TextDelta { index, delta } => {
                if let Block::Text { text, .. } = self.block(*index, text) {
                    text.push_str(delta);
                }
            }
            Event::TextEnd { index, content } => {
                if let Block::Text { text, .. } = self.block(*index, text) {
                    text.clone_from(content);
                }
            }
            Event::ThinkingStart { index } => {
                self.block(*index, thinking);
            }
            Event::ThinkingDelta { index, delta } => {
                if let Block::Thinking { thinking, .. } = self.block(*index, thinking) {
                    thinking.push_str(delta);
                }
            }
            Event::ThinkingEnd { index, content } => {
                if let Block::Thinking { thinking, .. } = self.block(*index, thinking) {
                    thinking.clone_from(content);
                }
            }
            Event::ToolCallEnd { index, tool_call } => {
                let block = Block::ToolCall(tool_call.clone());
                match self.blocks.iter_mut().find(|(at, _)| at == index) {
                    Some((_, existing)) => *existing = block,
                    None => self.blocks.push((*index, block)),
                }
            }
            _ => {}
        }
    }

    fn into_blocks(mut self) -> Vec<Block> {
        self.blocks.sort_by_key(|(index, _)| *index);
        self.blocks.into_iter().map(|(_, block)| block).collect()
    }
}

fn aborted(model: &Model, partial: Partial) -> AssistantMessage {
    let mut message = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
    message.content = partial.into_blocks();
    message.stop_reason = StopReason::Aborted;
    message.error_message = Some("Request was aborted".into());
    message.error_id = Some(retry::create(Flag::ABORT));
    message
}

fn ended_without_result(model: &Model, partial: Partial) -> AssistantMessage {
    let mut message = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
    message.content = partial.into_blocks();
    message.stop_reason = StopReason::Error;
    message.error_message = Some("The stream ended without a result".into());
    message.error_id = Some(retry::create(Flag::TRANSIENT));
    message
}

/// Gives every tool call of a message a unique, non-empty id (omp
/// `ensureUniqueToolCallIds`, within the turn).
pub(crate) fn ensure_unique_tool_call_ids(message: &mut AssistantMessage) {
    let mut seen: Vec<String> = Vec::new();
    for block in &mut message.content {
        let Block::ToolCall(ToolCall { id, .. }) = block else {
            continue;
        };
        if id.trim().is_empty() {
            *id = format!("call_{}", seen.len() + 1);
        }
        while seen.contains(id) {
            id.push_str("_dup");
        }
        seen.push(id.clone());
    }
}
