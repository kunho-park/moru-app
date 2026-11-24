//! A model that plays back scripted turns, for tests and `moru agent run`.
//! It streams the same events a real client does, prices usage with the
//! model's rate card and classifies scripted errors with `moru-llm`'s rules,
//! so retries, fallbacks and cost accounting behave as they would live.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::stream;
use moru_llm::cost::calculate_usage_cost;
use moru_llm::event::{DoneReason, ErrorReason};
use moru_llm::retry::{self, ErrorFacts};
use moru_llm::{AssistantMessage, Block, Event, Model, Protocol, Request, StopReason, ToolCall};
use serde::Deserialize;
use serde_json::Value;

use crate::model::{EventBoxStream, ModelClient};

/// One turn of the script.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScriptedTurn {
    pub thinking: Option<String>,
    pub text: Option<String>,
    pub tool_calls: Vec<ScriptedToolCall>,
    pub usage: ScriptedUsage,
    /// Fail the turn instead, like a provider error response.
    pub error: Option<ScriptedError>,
    /// `length` for a turn cut off at the output limit; derived otherwise.
    pub stop_reason: Option<StopReason>,
    /// Pause after the content and before the end of the stream.
    pub delay_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScriptedToolCall {
    pub id: Option<String>,
    pub name: String,
    pub arguments: Value,
    /// Argument text sent as is, for broken JSON.
    pub raw_arguments: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScriptedUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ScriptedError {
    pub status: Option<u16>,
    pub message: String,
}

impl ScriptedTurn {
    pub fn text(text: impl Into<String>) -> Self {
        ScriptedTurn {
            text: Some(text.into()),
            ..ScriptedTurn::default()
        }
    }

    pub fn tool_calls(calls: impl IntoIterator<Item = ScriptedToolCall>) -> Self {
        ScriptedTurn {
            tool_calls: calls.into_iter().collect(),
            ..ScriptedTurn::default()
        }
    }

    pub fn error(status: Option<u16>, message: impl Into<String>) -> Self {
        ScriptedTurn {
            error: Some(ScriptedError {
                status,
                message: message.into(),
            }),
            ..ScriptedTurn::default()
        }
    }

    pub fn with_usage(mut self, input: u64, output: u64) -> Self {
        self.usage.input = input;
        self.usage.output = output;
        self
    }

    pub fn with_delay(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }
}

impl ScriptedToolCall {
    pub fn new(name: impl Into<String>, arguments: Value) -> Self {
        ScriptedToolCall {
            name: name.into(),
            arguments,
            ..ScriptedToolCall::default()
        }
    }
}

/// Plays its turns in order and keeps every request it was sent.
pub struct ScriptedClient {
    model: Model,
    turns: Mutex<VecDeque<ScriptedTurn>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedClient {
    pub fn new(model: Model, turns: impl IntoIterator<Item = ScriptedTurn>) -> Self {
        ScriptedClient {
            model,
            turns: Mutex::new(turns.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        }
    }

    /// A catalog-less model for scripts: no prices unless set.
    pub fn model(provider: &str, id: &str, context_window: Option<u64>) -> Model {
        let mut model = Model::unlisted(provider, id, Protocol::Other("scripted".into()), "");
        model.context_window = context_window;
        model
    }

    pub fn push(&self, turn: ScriptedTurn) {
        lock(&self.turns).push_back(turn);
    }

    pub fn requests(&self) -> Vec<Request> {
        lock(&self.requests).clone()
    }

    pub fn remaining(&self) -> usize {
        lock(&self.turns).len()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ModelClient for ScriptedClient {
    fn model(&self) -> &Model {
        &self.model
    }

    fn stream(&self, request: &Request) -> EventBoxStream {
        lock(&self.requests).push(request.clone());
        let turn = lock(&self.turns).pop_front().unwrap_or_else(|| {
            ScriptedTurn::error(None, "the script has no turn left for this request")
        });
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(play(self.model.clone(), turn, sender));
        Box::pin(stream::unfold(receiver, |mut receiver| async move {
            receiver.recv().await.map(|event| (event, receiver))
        }))
    }
}

async fn play(model: Model, turn: ScriptedTurn, sender: tokio::sync::mpsc::UnboundedSender<Event>) {
    let send = |event: Event| sender.send(event).is_ok();
    let mut message = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
    if !send(Event::Start) {
        return;
    }
    if let Some(error) = turn.error {
        if turn.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(turn.delay_ms)).await;
        }
        let facts = ErrorFacts {
            api: Some(model.protocol.as_str()),
            provider: Some(&model.provider),
            model: Some(&model.id),
            message: Some(&error.message),
            status: error.status,
        };
        message.error_id = Some(retry::classify_message(&facts, None));
        message.stop_reason = StopReason::Error;
        message.error_message = Some(error.message);
        message.error_status = error.status;
        send(Event::Error {
            reason: ErrorReason::Error,
            message,
        });
        return;
    }
    let mut index = 0;
    if let Some(thinking) = turn.thinking {
        send(Event::ThinkingStart { index });
        send(Event::ThinkingDelta {
            index,
            delta: thinking.clone(),
        });
        send(Event::ThinkingEnd {
            index,
            content: thinking.clone(),
        });
        message.content.push(Block::Thinking {
            thinking,
            signature: None,
        });
        index += 1;
    }
    if let Some(text) = turn.text {
        send(Event::TextStart { index });
        // Two deltas, so consumers see the text grow.
        let middle = text
            .char_indices()
            .nth(text.chars().count() / 2)
            .map_or(text.len(), |(at, _)| at);
        for delta in [&text[..middle], &text[middle..]] {
            if !delta.is_empty() {
                send(Event::TextDelta {
                    index,
                    delta: delta.to_owned(),
                });
            }
        }
        send(Event::TextEnd {
            index,
            content: text.clone(),
        });
        message.content.push(Block::Text {
            text,
            signature: None,
        });
        index += 1;
    }
    let has_calls = !turn.tool_calls.is_empty();
    for (number, call) in turn.tool_calls.into_iter().enumerate() {
        let raw = call
            .raw_arguments
            .unwrap_or_else(|| call.arguments.to_string());
        send(Event::ToolCallStart { index });
        send(Event::ToolCallDelta {
            index,
            delta: raw.clone(),
        });
        let tool_call = ToolCall {
            id: call.id.unwrap_or_else(|| format!("call_{}", number + 1)),
            name: call.name,
            arguments: moru_llm::json::parse_tool_call_arguments(&raw),
            thought_signature: None,
        };
        send(Event::ToolCallEnd {
            index,
            tool_call: tool_call.clone(),
        });
        message.content.push(Block::ToolCall(tool_call));
        index += 1;
    }
    if turn.delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(turn.delay_ms)).await;
    }
    message.usage.input = turn.usage.input;
    message.usage.output = turn.usage.output;
    message.usage.cache_read = turn.usage.cache_read;
    message.usage.cache_write = turn.usage.cache_write;
    message.usage.total_tokens =
        turn.usage.input + turn.usage.output + turn.usage.cache_read + turn.usage.cache_write;
    calculate_usage_cost(&model.cost, &mut message.usage, None);
    message.stop_reason = turn.stop_reason.unwrap_or(if has_calls {
        StopReason::ToolUse
    } else {
        StopReason::Stop
    });
    let reason = match message.stop_reason {
        StopReason::Length => DoneReason::Length,
        StopReason::ToolUse => DoneReason::ToolUse,
        _ => DoneReason::Stop,
    };
    send(Event::Done { reason, message });
}
