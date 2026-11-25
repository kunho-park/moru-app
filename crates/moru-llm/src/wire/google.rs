//! Gemini API (`generativelanguage.googleapis.com`), ported from omp
//! `providers/google.ts` and `google-shared.ts` (request parameters, message
//! conversion, `consumeGoogleStream`) plus the Google arm of `stream.ts`
//! `mapOptionsForApi`.
//!
//! Not ported: segmented generations (`CONTINUATION` tokens), the
//! empty-response retry, the leaked thinking-fence stripper, cached content
//! and Vertex / Cloud Code Assist variants.

use std::sync::atomic::{AtomicU64, Ordering};

use reqwest::header::HeaderMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Decoder, Prepared, WireRequest, clamp_effort, trim_base};
use crate::catalog::Model;
use crate::cost::{calculate_usage_cost, now_ms};
use crate::event::Event;
use crate::http::{Failure, Frame};
use crate::types::{
    AssistantMessage, Block, Effort, Message, Part, StopReason, ToolCall, ToolChoice, Usage,
    UserContent,
};

const DEFAULT_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
const SKIP_THOUGHT_SIGNATURE: &str = "skip_thought_signature_validator";
const MIN_OUTPUT_TOKENS: u64 = 1_024;
const OUTPUT_CAP_WHEN_UNKNOWN: u64 = 64_000;
const NON_VISION_IMAGE_PLACEHOLDER: &str = "(image omitted: model does not support images)";

static TOOL_CALL_COUNTER: AtomicU64 = AtomicU64::new(0);

/// omp `GOOGLE_THINKING_BUDGETS`.
fn default_budget(effort: Effort) -> u64 {
    match effort {
        Effort::Minimal => 1_024,
        Effort::Low => 4_096,
        Effort::Medium => 8_192,
        Effort::High => 16_384,
        Effort::XHigh => 24_575,
        Effort::Max => 32_768,
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GoogleCompat {
    requires_skip_thought_signature: bool,
    requires_skip_thought_signature_on_first_function_call: bool,
    base64_skip_thought_signature: bool,
    supports_function_part_id: bool,
    drop_unsigned_thinking: bool,
    multimodal_function_response: bool,
}

impl GoogleCompat {
    fn of(model: &Model) -> GoogleCompat {
        serde_json::from_value((*model.compat).clone()).unwrap_or_default()
    }
}

#[derive(Debug, Default)]
struct Thinking {
    enabled: bool,
    level: Option<&'static str>,
    budget: Option<i64>,
}

fn max_tokens_with_budget(base: Option<u64>, model_max: Option<u64>, budget: u64) -> Option<u64> {
    let base = base?;
    Some((base + budget).min(model_max.unwrap_or(u64::MAX)))
}

fn headroom(model: &Model, effort: Effort) -> u64 {
    model
        .thinking
        .as_ref()
        .and_then(|thinking| thinking.effort_budgets.get(effort.as_str()))
        .filter(|budget| **budget > 0)
        .map(|budget| *budget as u64)
        .unwrap_or_else(|| default_budget(effort))
}

/// omp `mapEffortToGoogleThinkingLevel`.
pub(super) fn thinking_level(model: &Model, effort: Effort) -> &'static str {
    match effort {
        Effort::Minimal => {
            let routing = model
                .thinking
                .as_ref()
                .map(|thinking| &thinking.effort_routing);
            let same_as_low = routing.is_some_and(|routing| {
                routing.get("minimal").is_some() && routing.get("minimal") == routing.get("low")
            });
            if same_as_low { "LOW" } else { "MINIMAL" }
        }
        Effort::Low => "LOW",
        Effort::Medium => "MEDIUM",
        Effort::High | Effort::Max => "HIGH",
        Effort::XHigh => "xhigh",
    }
}

/// The Google arm of omp `mapOptionsForApi`: thinking config and output cap.
fn thinking_and_cap(prepared: &Prepared<'_>) -> (Thinking, Option<u64>) {
    let model = &prepared.model;
    let off = || {
        let mut thinking = Thinking::default();
        if let Some(config) = model.thinking.as_ref().filter(|_| model.reasoning) {
            if config.mode_is("budget") && (!config.requires_effort || config.suppress_when_off) {
                thinking.budget = Some(0);
            } else if config.mode_is("google-level") && config.suppress_when_off {
                thinking.level = Some("MINIMAL");
            }
        }
        (thinking, prepared.max_tokens)
    };
    let Some(effort) = prepared.active_effort() else {
        return off();
    };
    let effort = clamp_effort(model.efforts(), effort).unwrap_or(effort);
    let config = model.thinking.clone().unwrap_or_default();
    if config.mode_is("google-level") {
        let cap = max_tokens_with_budget(
            prepared.max_tokens,
            model.max_tokens,
            headroom(model, effort),
        );
        let thinking = Thinking {
            enabled: true,
            level: Some(thinking_level(model, effort)),
            budget: None,
        };
        return (thinking, cap);
    }
    let requested = config
        .effort_budgets
        .get(effort.as_str())
        .copied()
        .unwrap_or(-1);
    let room = if requested > 0 {
        requested as u64
    } else {
        headroom(model, effort)
    };
    let cap = max_tokens_with_budget(prepared.max_tokens, model.max_tokens, room);
    let mut budget = requested;
    if requested > 0
        && let Some(cap) = cap.filter(|cap| *cap <= requested as u64)
    {
        budget = cap as i64 - MIN_OUTPUT_TOKENS as i64;
        if budget <= 0 {
            return off();
        }
    }
    let _ = OUTPUT_CAP_WHEN_UNKNOWN;
    (
        Thinking {
            enabled: true,
            level: None,
            budget: Some(budget),
        },
        cap,
    )
}

fn image_part(data: &str, mime_type: &str) -> Value {
    json!({"inlineData": {"mimeType": mime_type, "data": data}})
}

fn valid_signature(signature: Option<&str>) -> Option<&str> {
    let signature = signature?;
    let valid = !signature.is_empty()
        && signature.len() % 4 == 0
        && signature
            .trim_end_matches('=')
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
        && signature.len() - signature.trim_end_matches('=').len() <= 2;
    valid.then_some(signature)
}

fn convert_messages(prepared: &Prepared<'_>, compat: &GoogleCompat) -> Vec<Value> {
    let model = &prepared.model;
    let supports_images = model.accepts_images();
    let mut contents: Vec<Value> = Vec::new();
    let mut call_names: Vec<(String, String)> = Vec::new();
    let mut pending_images: Vec<Value> = Vec::new();
    for message in &prepared.messages {
        if !matches!(message, Message::ToolResult(_)) && !pending_images.is_empty() {
            contents.push(json!({"role": "user", "parts": std::mem::take(&mut pending_images)}));
        }
        match message {
            Message::User(UserContent::Text(text)) => {
                if !text.trim().is_empty() {
                    contents.push(json!({"role": "user", "parts": [{"text": text}]}));
                }
            }
            Message::User(UserContent::Parts(parts)) => {
                let mut wire = Vec::new();
                let mut omitted = false;
                for part in parts {
                    match part {
                        Part::Text(text) if !text.trim().is_empty() => {
                            wire.push(json!({"text": text}))
                        }
                        Part::Text(_) => {}
                        Part::Image { data, mime_type } if supports_images => {
                            wire.push(image_part(data, mime_type))
                        }
                        Part::Image { .. } => omitted = true,
                    }
                }
                if omitted {
                    wire.push(json!({"text": NON_VISION_IMAGE_PLACEHOLDER}));
                }
                if !wire.is_empty() {
                    contents.push(json!({"role": "user", "parts": wire}));
                }
            }
            Message::Assistant(turn) => {
                let same = turn.provider == model.provider && turn.model == model.id;
                let mut parts = Vec::new();
                let mut first_call = true;
                for block in &turn.content {
                    match block {
                        Block::Text { text, signature } => {
                            if text.trim().is_empty() {
                                continue;
                            }
                            let mut part = Map::new();
                            part.insert("text".into(), json!(text));
                            if let Some(signature) =
                                valid_signature(signature.as_deref()).filter(|_| same)
                            {
                                part.insert("thoughtSignature".into(), json!(signature));
                            }
                            parts.push(Value::Object(part));
                        }
                        Block::Thinking {
                            thinking,
                            signature,
                        } => {
                            let signature = valid_signature(signature.as_deref()).filter(|_| same);
                            if thinking.trim().is_empty() && signature.is_none() {
                                continue;
                            }
                            if compat.drop_unsigned_thinking && signature.is_none() {
                                continue;
                            }
                            if same {
                                let mut part = Map::new();
                                part.insert("thought".into(), json!(true));
                                part.insert("text".into(), json!(thinking));
                                if let Some(signature) = signature {
                                    part.insert("thoughtSignature".into(), json!(signature));
                                }
                                parts.push(Value::Object(part));
                            }
                        }
                        Block::ToolCall(call) => {
                            call_names.push((call.id.clone(), call.name.clone()));
                            let signature = valid_signature(call.thought_signature.as_deref())
                                .filter(|_| same)
                                .map(str::to_owned);
                            let fallback = compat.requires_skip_thought_signature
                                || (first_call
                                    && compat
                                        .requires_skip_thought_signature_on_first_function_call);
                            let skip = if compat.base64_skip_thought_signature {
                                use base64::Engine;
                                base64::engine::general_purpose::STANDARD
                                    .encode(SKIP_THOUGHT_SIGNATURE)
                            } else {
                                SKIP_THOUGHT_SIGNATURE.to_owned()
                            };
                            let signature = signature.or_else(|| fallback.then_some(skip));
                            first_call = false;
                            let mut function = Map::new();
                            function.insert("name".into(), json!(call.name));
                            function.insert("args".into(), Value::Object(call.arguments.clone()));
                            if compat.supports_function_part_id {
                                function.insert("id".into(), json!(call.id));
                            }
                            let mut part = Map::new();
                            part.insert("functionCall".into(), Value::Object(function));
                            if let Some(signature) = signature {
                                part.insert("thoughtSignature".into(), json!(signature));
                            }
                            parts.push(Value::Object(part));
                        }
                        Block::RedactedThinking { .. } => {}
                    }
                }
                if !parts.is_empty() {
                    contents.push(json!({"role": "model", "parts": parts}));
                }
            }
            Message::ToolResult(result) => {
                let text: Vec<&str> = result
                    .content
                    .iter()
                    .filter_map(|part| match part {
                        Part::Text(text) => Some(text.as_str()),
                        Part::Image { .. } => None,
                    })
                    .collect();
                let text = text.join("\n");
                let images: Vec<Value> = result
                    .content
                    .iter()
                    .filter_map(|part| match part {
                        Part::Image { data, mime_type } if supports_images => {
                            Some(image_part(data, mime_type))
                        }
                        _ => None,
                    })
                    .collect();
                let omitted = !supports_images
                    && result
                        .content
                        .iter()
                        .any(|part| matches!(part, Part::Image { .. }));
                let value = if omitted {
                    [text.as_str(), NON_VISION_IMAGE_PLACEHOLDER]
                        .iter()
                        .filter(|piece| !piece.is_empty())
                        .copied()
                        .collect::<Vec<_>>()
                        .join("\n")
                } else if !text.is_empty() {
                    text
                } else if !images.is_empty() {
                    "(see attached image)".to_owned()
                } else {
                    String::new()
                };
                let name = call_names
                    .iter()
                    .rev()
                    .find(|(id, _)| *id == result.tool_call_id)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| result.tool_name.clone());
                let mut response = Map::new();
                response.insert("name".into(), json!(name));
                response.insert(
                    "response".into(),
                    if result.is_error {
                        json!({"error": value})
                    } else {
                        json!({"output": value})
                    },
                );
                if !images.is_empty() && compat.multimodal_function_response {
                    response.insert("parts".into(), Value::Array(images.clone()));
                }
                if compat.supports_function_part_id {
                    response.insert("id".into(), json!(result.tool_call_id));
                }
                let part = json!({"functionResponse": response});
                let merge = contents.last().is_some_and(|last| {
                    last["role"] == "user"
                        && last["parts"].as_array().is_some_and(|parts| {
                            parts.iter().any(|p| p.get("functionResponse").is_some())
                        })
                });
                if merge {
                    if let Some(parts) = contents
                        .last_mut()
                        .and_then(|last| last["parts"].as_array_mut())
                    {
                        parts.push(part);
                    }
                } else {
                    contents.push(json!({"role": "user", "parts": [part]}));
                }
                if !images.is_empty() && !compat.multimodal_function_response {
                    pending_images.push(json!({"text": "Tool result image:"}));
                    pending_images.extend(images);
                }
            }
        }
    }
    if !pending_images.is_empty() {
        contents.push(json!({"role": "user", "parts": pending_images}));
    }
    contents
}

pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    let model = &prepared.model;
    let request = prepared.request;
    let compat = GoogleCompat::of(model);
    let (thinking, cap) = thinking_and_cap(prepared);
    let mut body = Map::new();
    body.insert(
        "contents".into(),
        Value::Array(convert_messages(prepared, &compat)),
    );
    let system: Vec<Value> = request
        .system
        .iter()
        .filter(|prompt| !prompt.trim().is_empty())
        .map(|prompt| json!({"text": prompt}))
        .collect();
    if !system.is_empty() {
        body.insert("systemInstruction".into(), json!({"parts": system}));
    }
    let tools = request.tools.as_ref().filter(|tools| !tools.is_empty());
    if let Some(tools) = tools {
        let declarations: Vec<Value> = tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parametersJsonSchema": tool.parameters,
                })
            })
            .collect();
        body.insert(
            "tools".into(),
            json!([{"functionDeclarations": declarations}]),
        );
        let config = match &request.tool_choice {
            Some(ToolChoice::None) => Some(json!({"mode": "NONE"})),
            Some(ToolChoice::Required) => Some(json!({"mode": "ANY"})),
            Some(ToolChoice::Tool(name)) => {
                Some(json!({"mode": "ANY", "allowedFunctionNames": [name]}))
            }
            Some(ToolChoice::Auto) | None => None,
        };
        if let Some(config) = config {
            body.insert(
                "toolConfig".into(),
                json!({"functionCallingConfig": config}),
            );
        }
    }
    let mut generation = Map::new();
    if let Some(temperature) = request.temperature {
        generation.insert("temperature".into(), json!(temperature));
    }
    if let Some(cap) = cap {
        generation.insert("maxOutputTokens".into(), json!(cap));
    }
    if let Some(top_p) = request.top_p {
        generation.insert("topP".into(), json!(top_p));
    }
    if model.reasoning
        && (thinking.enabled || thinking.level.is_some() || thinking.budget.is_some())
    {
        let mut config = Map::new();
        config.insert("includeThoughts".into(), json!(thinking.enabled));
        if let Some(level) = thinking.level {
            config.insert("thinkingLevel".into(), json!(level));
        } else if let Some(budget) = thinking.budget {
            config.insert("thinkingBudget".into(), json!(budget));
        }
        generation.insert("thinkingConfig".into(), Value::Object(config));
    }
    if !generation.is_empty() {
        body.insert("generationConfig".into(), Value::Object(generation));
    }
    let base = if model.base_url.trim().is_empty() {
        DEFAULT_BASE
    } else {
        trim_base(&model.base_url)
    };
    let mut wire = WireRequest {
        url: format!(
            "{base}/models/{}:streamGenerateContent?alt=sse",
            model.wire_id()
        ),
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("accept".into(), "text/event-stream".into()),
        ],
        body: Value::Object(body),
    };
    if let Some(key) = prepared.api_key.as_deref().filter(|key| !key.is_empty()) {
        wire.header("x-goog-api-key", key);
    }
    Ok(wire)
}

/// omp `extractGoogleErrorMessage`: on a quota status the RPC status and
/// details stay, so a billing cap reads differently from a throttle.
pub(crate) fn http_failure(status: u16, _headers: &HeaderMap, body: &str) -> Failure {
    let detail = if body.is_empty() {
        "Unknown error".to_owned()
    } else {
        match serde_json::from_str::<Value>(body) {
            Ok(parsed) => match parsed["error"]["message"].as_str() {
                None => body.to_owned(),
                Some(message) if !matches!(status, 429 | 402) => message.to_owned(),
                Some(message) => {
                    let error = &parsed["error"];
                    if error.get("status").is_none() && error.get("details").is_none() {
                        message.to_owned()
                    } else {
                        let mut residue = Map::new();
                        if let Some(status) = error.get("status") {
                            residue.insert("status".into(), status.clone());
                        }
                        if let Some(details) = error.get("details") {
                            residue.insert("details".into(), details.clone());
                        }
                        format!("{message} {}", json!({"error": residue}))
                    }
                }
            },
            Err(_) => body.to_owned(),
        }
    };
    let code = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|parsed| parsed["error"]["status"].as_str().map(str::to_owned));
    Failure::http(
        status,
        format!("Google API error ({status}): {detail}"),
        code,
    )
}

/// omp `mapGoogleUsage`.
fn map_usage(metadata: &Value) -> Usage {
    let count = |key: &str| metadata[key].as_u64().unwrap_or(0);
    let candidates = count("candidatesTokenCount");
    let thinking = count("thoughtsTokenCount");
    let total = count("totalTokenCount");
    let prompt = match count("promptTokenCount") {
        0 => total.saturating_sub(candidates + thinking),
        prompt => prompt,
    };
    let cache_read = count("cachedContentTokenCount").min(prompt);
    Usage {
        input: prompt - cache_read,
        output: candidates + thinking,
        cache_read,
        cache_write: 0,
        total_tokens: total,
        reasoning_tokens: (thinking > 0).then_some(thinking),
        ..Usage::default()
    }
}

fn map_finish_reason(reason: &str) -> StopReason {
    match reason {
        "STOP" => StopReason::Stop,
        "MAX_TOKENS" | "CONTINUATION" => StopReason::Length,
        _ => StopReason::Error,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenKind {
    Text,
    Thinking,
}

pub(crate) struct Stream {
    model: Model,
    started_ms: i64,
    message: AssistantMessage,
    open: Option<(OpenKind, usize)>,
    saw_finish: bool,
}

impl Stream {
    pub fn new(model: Model, started_ms: i64) -> Self {
        Stream {
            message: AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id),
            model,
            started_ms,
            open: None,
            saw_finish: false,
        }
    }

    fn close(&mut self, out: &mut Vec<Event>) {
        if let Some((_, index)) = self.open.take() {
            super::push_block_end(&self.message, index, out);
        }
    }

    fn open(&mut self, kind: OpenKind, out: &mut Vec<Event>) -> usize {
        self.close(out);
        let index = match kind {
            OpenKind::Text => super::push_text_start(&mut self.message, out),
            OpenKind::Thinking => super::push_thinking_start(&mut self.message, None, out),
        };
        self.open = Some((kind, index));
        index
    }

    fn sign(&mut self, index: usize, signature: Option<&str>) {
        let Some(signature) = signature.filter(|s| !s.is_empty()) else {
            return;
        };
        match &mut self.message.content[index] {
            Block::Text {
                signature: slot, ..
            }
            | Block::Thinking {
                signature: slot, ..
            } => {
                *slot = Some(signature.to_owned());
            }
            _ => {}
        }
    }

    fn text_part(&mut self, part: &Value, out: &mut Vec<Event>) {
        let Some(text) = part.get("text").and_then(Value::as_str) else {
            return;
        };
        let thought = part["thought"] == true;
        let signature = part["thoughtSignature"].as_str();
        if text.is_empty() {
            if signature.is_some() && part.get("functionCall").is_none() {
                let index = match self.open {
                    Some((OpenKind::Thinking, index)) => Some(index),
                    _ if thought => Some(self.open(OpenKind::Thinking, out)),
                    Some((_, index)) => Some(index),
                    None => None,
                };
                if let Some(index) = index {
                    self.sign(index, signature);
                }
            }
            return;
        }
        let kind = if thought {
            OpenKind::Thinking
        } else {
            OpenKind::Text
        };
        let index = match self.open {
            Some((open, index)) if open == kind => index,
            _ => self.open(kind, out),
        };
        self.sign(index, signature);
        match kind {
            OpenKind::Text => super::append_text(&mut self.message, index, text, out),
            OpenKind::Thinking => super::append_thinking(&mut self.message, index, text, out),
        }
    }
}

impl Decoder for Stream {
    fn frame(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<bool, Failure> {
        let Ok(chunk) = serde_json::from_str::<Value>(&frame.data) else {
            return Ok(false);
        };
        if let Some(error) = chunk.get("error").filter(|e| e.is_object()) {
            let message = error["message"].as_str().filter(|m| !m.is_empty());
            let status = error["status"].as_str().filter(|s| !s.is_empty());
            let detail = match (message, status) {
                (Some(message), Some(status)) => format!("{message} ({status})"),
                (Some(message), None) => message.to_owned(),
                (None, Some(status)) => status.to_owned(),
                (None, None) => "unknown error".to_owned(),
            };
            let residue = match error["details"].as_array().filter(|d| !d.is_empty()) {
                Some(details) => format!(
                    " {}",
                    json!({"error": {"status": error["status"], "details": details}})
                ),
                None => String::new(),
            };
            let text = format!("Google API stream error: {detail}{residue}");
            let code = error["code"].as_u64().filter(|code| *code >= 400);
            return Err(match code {
                Some(code) => Failure::http(code as u16, text, status.map(str::to_owned)),
                None => Failure::new(text),
            });
        }
        let candidates = chunk["candidates"].as_array().filter(|c| !c.is_empty());
        if candidates.is_none()
            && let Some(reason) = chunk
                .pointer("/promptFeedback/blockReason")
                .and_then(Value::as_str)
        {
            let detail = chunk
                .pointer("/promptFeedback/blockReasonMessage")
                .and_then(Value::as_str)
                .map(|detail| format!(": {detail}"))
                .unwrap_or_default();
            return Err(Failure::new(format!(
                "Request blocked by Google ({reason}){detail}"
            )));
        }
        let candidate = candidates
            .and_then(|c| c.first())
            .cloned()
            .unwrap_or(Value::Null);
        if let Some(parts) = candidate
            .pointer("/content/parts")
            .and_then(Value::as_array)
        {
            for part in parts {
                self.text_part(part, out);
                if let Some(call) = part.get("functionCall").filter(|c| c.is_object()) {
                    self.close(out);
                    let name = call["name"].as_str().unwrap_or("");
                    let provided = call["id"].as_str().filter(|id| !id.is_empty());
                    let duplicate =
                        provided.is_some_and(|id| self.message.tool_calls().any(|c| c.id == id));
                    let id = match provided {
                        Some(id) if !duplicate => id.to_owned(),
                        _ => format!(
                            "{}_{}_{}",
                            if name.is_empty() { "tool" } else { name },
                            now_ms(),
                            TOOL_CALL_COUNTER.fetch_add(1, Ordering::Relaxed) + 1
                        ),
                    };
                    let tool_call = ToolCall {
                        id,
                        name: name.to_owned(),
                        arguments: call["args"].as_object().cloned().unwrap_or_default(),
                        thought_signature: part["thoughtSignature"].as_str().map(str::to_owned),
                    };
                    self.message
                        .content
                        .push(Block::ToolCall(tool_call.clone()));
                    let index = self.message.content.len() - 1;
                    out.push(Event::ToolCallStart { index });
                    out.push(Event::ToolCallDelta {
                        index,
                        delta: Value::Object(tool_call.arguments.clone()).to_string(),
                    });
                    out.push(Event::ToolCallEnd { index, tool_call });
                }
            }
        }
        if let Some(reason) = candidate["finishReason"].as_str() {
            self.saw_finish = true;
            let mapped = map_finish_reason(reason);
            if matches!(mapped, StopReason::Stop | StopReason::Length)
                && self.message.has_tool_call()
            {
                self.message.stop_reason = StopReason::ToolUse;
            } else {
                self.message.stop_reason = mapped;
                if mapped == StopReason::Error {
                    self.message.error_message =
                        Some(format!("Generation failed with finish reason: {reason}"));
                }
            }
        }
        if let Some(metadata) = chunk.get("usageMetadata").filter(|m| m.is_object()) {
            self.message.usage = map_usage(metadata);
            calculate_usage_cost(
                &self.model.cost,
                &mut self.message.usage,
                Some(self.started_ms),
            );
        }
        Ok(false)
    }

    fn end(&mut self, out: &mut Vec<Event>) -> Result<(), Failure> {
        self.close(out);
        if !self.saw_finish {
            return Err(Failure::new(
                "Google API stream ended without a finish reason (connection dropped or response truncated)",
            ));
        }
        if matches!(
            self.message.stop_reason,
            StopReason::Error | StopReason::Aborted
        ) {
            return Err(super::error_stop(
                &self.message,
                "An unknown error occurred",
            ));
        }
        Ok(())
    }

    fn message(&mut self) -> &mut AssistantMessage {
        &mut self.message
    }
}
