//! Ollama's native `/api/chat` (NDJSON), ported from omp
//! `providers/ollama.ts`. moru also sends `options.num_ctx` and `keep_alive`
//! when the request sets them, as its first desktop app did; omp leaves both
//! to the server.
//!
//! Not ported: leaked-markup healing and the empty-completion retry.

use reqwest::header::HeaderMap;
use serde_json::{Map, Value, json};

use super::{Decoder, Prepared, WireRequest};
use crate::catalog::Model;
use crate::cost::calculate_usage_cost;
use crate::event::Event;
use crate::http::{Failure, Frame, parse_error_body};
use crate::json::parse_tool_call_arguments;
use crate::retry;
use crate::types::{
    AssistantMessage, Block, Effort, Message, Part, StopReason, ToolCall, ToolChoice, UserContent,
};

const EMPTY_LENGTH_MESSAGE: &str = "Model returned no content: prompt filled the context window; raise Ollama num_ctx or shorten the prompt.";
const EMPTY_LOAD_MESSAGE: &str = "Ollama loaded the model but generated nothing (done_reason: load): the request contained no user-role message.";
const NON_VISION_IMAGE_PLACEHOLDER: &str = "(image omitted: model does not support images)";

/// The server root: no trailing slash, no `/api`.
pub fn base_url(base_url: &str) -> String {
    let value = base_url.trim();
    if value.is_empty() {
        return "https://ollama.com".into();
    }
    let trimmed = value.strip_suffix('/').unwrap_or(value);
    trimmed.strip_suffix("/api").unwrap_or(trimmed).to_owned()
}

/// omp `mapReasoning`: Ollama's `think` value.
fn think(prepared: &Prepared<'_>) -> Option<Value> {
    let model = &prepared.model;
    if prepared.disable_reasoning && model.reasoning {
        return Some(json!(false));
    }
    let effort = prepared.effort?;
    if model.provider == "ollama" && model.efforts().contains(&effort) {
        return Some(json!(effort.as_str()));
    }
    let mapped = if model.provider == "ollama-cloud" {
        model
            .thinking
            .as_ref()
            .and_then(|thinking| thinking.mapped(effort))
            .unwrap_or(effort.as_str())
    } else {
        effort.as_str()
    };
    let level = match mapped.parse::<Effort>().ok()? {
        Effort::Minimal | Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High | Effort::XHigh => "high",
        Effort::Max => "max",
    };
    Some(json!(level))
}

fn plain_content(parts: &[Part], supports_images: bool) -> (String, Vec<String>) {
    let mut text = Vec::new();
    let mut images = Vec::new();
    let mut omitted = false;
    for part in parts {
        match part {
            Part::Text(piece) => text.push(piece.as_str()),
            Part::Image { data, .. } if supports_images => images.push(data.clone()),
            Part::Image { .. } => omitted = true,
        }
    }
    let mut joined = text.join("\n");
    if omitted {
        if !joined.is_empty() {
            joined.push('\n');
        }
        joined.push_str(NON_VISION_IMAGE_PLACEHOLDER);
    }
    (joined, images)
}

fn with_images(mut message: Map<String, Value>, images: Vec<String>) -> Value {
    if !images.is_empty() {
        message.insert("images".into(), json!(images));
    }
    Value::Object(message)
}

/// Some Ollama Cloud models rejected thinking in history; rows without the
/// compat flag strip it to be safe.
fn strips_thinking_history(model: &Model) -> bool {
    match model.compat.get("stripThinkingHistory") {
        Some(Value::Bool(strip)) => *strip,
        _ => true,
    }
}

fn convert_messages(prepared: &Prepared<'_>) -> Vec<Value> {
    let model = &prepared.model;
    let supports_images = model.accepts_images();
    let strip_thinking = strips_thinking_history(model);
    let mut out: Vec<Value> = prepared
        .request
        .system
        .iter()
        .filter(|prompt| !prompt.trim().is_empty())
        .map(|prompt| json!({"role": "system", "content": prompt}))
        .collect();
    for message in &prepared.messages {
        match message {
            Message::User(UserContent::Text(text)) => {
                out.push(json!({"role": "user", "content": text}));
            }
            Message::User(UserContent::Parts(parts)) => {
                let (content, images) = plain_content(parts, supports_images);
                let mut message = Map::new();
                message.insert("role".into(), json!("user"));
                message.insert("content".into(), json!(content));
                out.push(with_images(message, images));
            }
            Message::ToolResult(result) => {
                let (content, images) = plain_content(&result.content, supports_images);
                let mut message = Map::new();
                message.insert("role".into(), json!("tool"));
                message.insert("tool_name".into(), json!(result.tool_name));
                message.insert("content".into(), json!(content));
                out.push(with_images(message, images));
            }
            Message::Assistant(turn) => {
                let mut text = Vec::new();
                let mut thinking = Vec::new();
                let mut calls = Vec::new();
                for block in &turn.content {
                    match block {
                        Block::Text { text: piece, .. } => text.push(piece.as_str()),
                        Block::Thinking { thinking: piece, .. } => thinking.push(piece.as_str()),
                        Block::ToolCall(call) => calls.push(json!({
                            "type": "function",
                            "function": {"name": call.name, "arguments": Value::Object(call.arguments.clone())},
                        })),
                        Block::RedactedThinking { .. } => {}
                    }
                }
                let mut message = Map::new();
                message.insert("role".into(), json!("assistant"));
                message.insert("content".into(), json!(text.join("\n")));
                if !thinking.is_empty() && !strip_thinking {
                    message.insert("thinking".into(), json!(thinking.join("\n")));
                }
                if !calls.is_empty() {
                    message.insert("tool_calls".into(), Value::Array(calls));
                }
                out.push(Value::Object(message));
            }
        }
    }
    out
}

pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    let model = &prepared.model;
    let request = prepared.request;
    let base = base_url(&model.base_url);
    let mut body = Map::new();
    body.insert("model".into(), json!(model.wire_id()));
    body.insert("messages".into(), Value::Array(convert_messages(prepared)));
    let named = match &request.tool_choice {
        Some(ToolChoice::Tool(name)) => Some(name.as_str()),
        _ => None,
    };
    if let Some(tools) = request.tools.as_ref().filter(|tools| !tools.is_empty()) {
        let selected: Vec<Value> = tools
            .iter()
            .filter(|tool| named.is_none_or(|name| tool.name == name))
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {"name": tool.name, "description": tool.description, "parameters": tool.parameters},
                })
            })
            .collect();
        if !selected.is_empty() || named.is_none() {
            body.insert("tools".into(), Value::Array(selected));
        }
    }
    if let Some(think) = think(prepared) {
        body.insert("think".into(), think);
    }
    let choice = match &request.tool_choice {
        Some(ToolChoice::None) => Some("none"),
        Some(ToolChoice::Required | ToolChoice::Tool(_)) => Some("required"),
        _ => None,
    };
    if let Some(choice) = choice {
        body.insert("tool_choice".into(), json!(choice));
    }
    let mut options = Map::new();
    if let Some(max_tokens) = prepared
        .max_tokens
        .filter(|_| !model.omit_max_output_tokens)
    {
        let limit = if model.provider == "ollama-cloud" {
            max_tokens.min(65_536)
        } else {
            max_tokens
        };
        options.insert("num_predict".into(), json!(limit));
    }
    if let Some(temperature) = request.temperature {
        options.insert("temperature".into(), json!(temperature));
    }
    if let Some(top_p) = request.top_p {
        options.insert("top_p".into(), json!(top_p));
    }
    if let Some(num_ctx) = request.num_ctx {
        options.insert("num_ctx".into(), json!(num_ctx));
    }
    if !options.is_empty() {
        body.insert("options".into(), Value::Object(options));
    }
    if let Some(keep_alive) = &request.keep_alive {
        body.insert("keep_alive".into(), json!(keep_alive));
    }
    body.insert("stream".into(), json!(true));
    let mut wire = WireRequest {
        url: format!("{base}/api/chat"),
        headers: vec![("content-type".into(), "application/json".into())],
        body: Value::Object(body),
    };
    if let Some(key) = prepared.api_key.as_deref().filter(|key| !key.is_empty()) {
        wire.header("authorization", format!("Bearer {key}"));
    }
    Ok(wire)
}

/// `"HTTP <status> from <url>"` plus the server's own words.
pub(crate) fn http_failure(status: u16, headers: &HeaderMap, body: &str, url: &str) -> Failure {
    let mut message = format!("HTTP {status} from {url}");
    if let Some(parsed) = parse_error_body(body) {
        message = format!("{message}\n{}", parsed.text());
    }
    let message = retry::append_retry_after_hint(&message, headers);
    let lower = message.to_lowercase();
    let message = if lower.contains("failed to parse tool call arguments as json")
        || lower.contains("[json.exception.parse_error.101]")
    {
        format!(
            "Local Ollama model emitted malformed tool-call JSON and llama.cpp rejected it (HTTP 500). This is usually a deterministic model-output failure after context degradation, not a transient server outage; reload the model or reduce context, then retry.\n{message}"
        )
    } else {
        message
    };
    Failure::http(status, message, None)
}

pub(crate) struct Stream {
    model: Model,
    started_ms: i64,
    message: AssistantMessage,
    thinking: Option<usize>,
    text: Option<usize>,
    tools: Vec<(usize, String)>,
}

impl Stream {
    pub fn new(model: Model, started_ms: i64) -> Self {
        Stream {
            message: AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id),
            model,
            started_ms,
            thinking: None,
            text: None,
            tools: Vec::new(),
        }
    }

    fn end_text(&mut self, out: &mut Vec<Event>) {
        if let Some(index) = self.text.take() {
            super::push_block_end(&self.message, index, out);
        }
    }

    fn end_thinking(&mut self, out: &mut Vec<Event>) {
        if let Some(index) = self.thinking.take() {
            super::push_block_end(&self.message, index, out);
        }
    }

    fn end_tools(&mut self, out: &mut Vec<Event>) {
        for (index, partial) in std::mem::take(&mut self.tools) {
            if let Block::ToolCall(call) = &mut self.message.content[index] {
                if !partial.is_empty() {
                    call.arguments = parse_tool_call_arguments(&partial);
                }
                out.push(Event::ToolCallEnd {
                    index,
                    tool_call: call.clone(),
                });
            }
        }
    }
}

impl Decoder for Stream {
    fn frame(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<bool, Failure> {
        let Ok(chunk) = serde_json::from_str::<Value>(&frame.data) else {
            return Ok(false);
        };
        if let Some(error) = chunk["error"].as_str().filter(|error| !error.is_empty()) {
            return Err(Failure::new(format!("Ollama stream error: {error}")));
        }
        let message = &chunk["message"];
        if let Some(thinking) = message["thinking"].as_str().filter(|t| !t.is_empty()) {
            self.end_text(out);
            let index = match self.thinking {
                Some(index) => index,
                None => {
                    let index = super::push_thinking_start(&mut self.message, None, out);
                    self.thinking = Some(index);
                    index
                }
            };
            super::append_thinking(&mut self.message, index, thinking, out);
        }
        if let Some(content) = message["content"].as_str().filter(|c| !c.is_empty()) {
            self.end_thinking(out);
            let index = match self.text {
                Some(index) => index,
                None => {
                    let index = super::push_text_start(&mut self.message, out);
                    self.text = Some(index);
                    index
                }
            };
            super::append_text(&mut self.message, index, content, out);
        }
        if let Some(calls) = message["tool_calls"]
            .as_array()
            .filter(|calls| !calls.is_empty())
        {
            self.end_thinking(out);
            self.end_text(out);
            for call in calls {
                let name = call
                    .pointer("/function/name")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown_tool")
                    .to_owned();
                let partial = match call.pointer("/function/arguments") {
                    Some(Value::String(raw)) => raw.clone(),
                    Some(other) if !other.is_null() => other.to_string(),
                    _ => "{}".to_owned(),
                };
                let id = format!("ollama:{}:{name}", self.message.content.len());
                self.message.content.push(Block::ToolCall(ToolCall {
                    id,
                    name,
                    arguments: parse_tool_call_arguments(&partial),
                    thought_signature: None,
                }));
                let index = self.message.content.len() - 1;
                out.push(Event::ToolCallStart { index });
                out.push(Event::ToolCallDelta {
                    index,
                    delta: partial.clone(),
                });
                self.tools.push((index, partial));
            }
        }
        if chunk["done"] == true {
            self.end_thinking(out);
            self.end_text(out);
            self.end_tools(out);
            self.message.stop_reason = match chunk["done_reason"].as_str() {
                Some("length") => StopReason::Length,
                Some("tool_calls") => StopReason::ToolUse,
                Some("load") => StopReason::Error,
                None if self.message.has_tool_call() => StopReason::ToolUse,
                _ => StopReason::Stop,
            };
            let cached = chunk["prompt_eval_cached_count"].as_u64().unwrap_or(0);
            let usage = &mut self.message.usage;
            usage.cache_read = cached;
            usage.input = chunk["prompt_eval_count"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(cached);
            usage.output = chunk["eval_count"].as_u64().unwrap_or(0);
            usage.total_tokens = usage.input + usage.output + usage.cache_read;
            calculate_usage_cost(&self.model.cost, usage, Some(self.started_ms));
        }
        Ok(false)
    }

    fn end(&mut self, out: &mut Vec<Event>) -> Result<(), Failure> {
        self.end_thinking(out);
        self.end_text(out);
        self.end_tools(out);
        if self.message.stop_reason == StopReason::Length && !self.message.has_visible_content() {
            self.message.stop_reason = StopReason::Error;
            self.message.error_message = Some(EMPTY_LENGTH_MESSAGE.into());
        }
        if self.message.stop_reason == StopReason::Error && self.message.error_message.is_none() {
            self.message.error_message = Some(EMPTY_LOAD_MESSAGE.into());
        }
        super::promote_tool_use(&mut self.message);
        if self.message.stop_reason == StopReason::Error {
            return Err(super::error_stop(&self.message, EMPTY_LOAD_MESSAGE));
        }
        Ok(())
    }

    fn close_on_failure(&mut self, out: &mut Vec<Event>) {
        self.end_thinking(out);
        self.end_text(out);
    }

    fn message(&mut self) -> &mut AssistantMessage {
        &mut self.message
    }
}
