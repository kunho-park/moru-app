//! The wire protocols. Each one builds a request from a [`Prepared`] turn and
//! decodes the response frames into [`Event`]s with a [`Decoder`].

pub mod anthropic;
mod effort;
pub mod google;
pub mod ollama;
pub mod openai_codex;
pub mod openai_compat;
pub mod openai_completions;
pub mod openai_responses;
pub mod schema;

use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::catalog::{Model, Protocol};
use crate::event::Event;
use crate::http::{Failure, Frame, Framing};
use crate::types::{AssistantMessage, Block, Effort, Message, Request, StopReason};

/// An HTTP request ready to send.
#[derive(Clone, Debug, PartialEq)]
pub struct WireRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

impl WireRequest {
    pub(crate) fn header(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        match self
            .headers
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
        {
            Some(slot) => slot.1 = value,
            None => self.headers.push((name.to_owned(), value)),
        }
    }

    /// The output tokens the request lets the model bill, thinking
    /// included, in whichever field its protocol uses; `None` when it
    /// sends no cap.
    pub fn output_cap(&self) -> Option<u64> {
        let sent = self.sent_cap()?;
        // Counted on top, in case the thinking budget is not part of it.
        let thinking = self.body["generationConfig"]["thinkingConfig"]["thinkingBudget"].as_u64();
        Some(sent + thinking.unwrap_or(0))
    }

    /// The output cap the request sends, in whichever field its protocol
    /// uses; `None` when it sends none.
    pub(crate) fn sent_cap(&self) -> Option<u64> {
        let body = &self.body;
        body["generationConfig"]["maxOutputTokens"]
            .as_u64()
            .or_else(|| {
                ["max_tokens", "max_completion_tokens", "max_output_tokens"]
                    .iter()
                    .find_map(|field| body[*field].as_u64())
            })
            .or_else(|| body["options"]["num_predict"].as_u64())
    }
}

/// Turns response frames into events. One decoder per request.
pub(crate) trait Decoder: Send {
    /// Handles one frame; `Ok(true)` means the protocol's terminal event
    /// arrived and the rest of the body can be dropped.
    fn frame(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<bool, Failure>;
    /// The body ended (or the terminal event arrived): close blocks, settle
    /// the stop reason. An `Err` turns the turn into an error.
    fn end(&mut self, out: &mut Vec<Event>) -> Result<(), Failure>;
    /// A failure is about to be reported: close what the protocol closes.
    fn close_on_failure(&mut self, _out: &mut Vec<Event>) {}
    fn message(&mut self) -> &mut AssistantMessage;
}

#[derive(Clone, Copy)]
pub(crate) enum EffortPolicy {
    /// Existing protocol-specific behavior for callers using the raw client.
    ProtocolDefault,
    /// Workbench: refuse an unsupported choice, even on a per-call override.
    Verified(Option<Effort>),
}

/// The request after omp's protocol-independent preparation
/// (`streamSimple`): unverified reasoning dropped, mandatory reasoning
/// floored, default output cap and session id filled in, history normalized
/// for the target model.
pub(crate) struct Prepared<'a> {
    pub model: Model,
    pub request: &'a Request,
    pub effort: Option<Effort>,
    pub disable_reasoning: bool,
    /// A user-selected model setting (or a caller overriding that setting)
    /// must not be lowered or dropped by per-turn compatibility rules.
    required_effort: Option<Effort>,
    /// `request.max_tokens`, else the model's own cap.
    pub max_tokens: Option<u64>,
    pub max_tokens_explicit: bool,
    pub session_id: String,
    pub messages: Vec<Message>,
    pub api_key: Option<String>,
    /// Who the credential belongs to, when a login supplied it.
    pub account_id: Option<String>,
    /// A stable per-install id for that account (Claude metadata).
    pub device_id: Option<String>,
}

impl<'a> Prepared<'a> {
    pub fn new(
        model: &Model,
        request: &'a Request,
        api_key: Option<String>,
        policy: EffortPolicy,
    ) -> Prepared<'a> {
        let mut model = model.clone();
        let default = match policy {
            EffortPolicy::Verified(default) if !request.disable_reasoning => default,
            _ => None,
        };
        let mut effort = request.reasoning.or(default);
        let mut disable_reasoning =
            request.disable_reasoning || (effort.is_none() && request.disable_reasoning_by_default);
        let required_effort =
            effort.filter(|_| matches!(policy, EffortPolicy::Verified(_)) && !disable_reasoning);
        let effort_requested = effort.is_some() && !disable_reasoning;
        if !effort_requested && model.thinking.as_ref().is_some_and(|t| t.unverified) {
            model.thinking = None;
            model.reasoning = false;
        }
        if let Some(thinking) = model.thinking.as_ref().filter(|_| model.reasoning)
            && thinking.requires_effort
            && !thinking.suppress_when_off
            && !effort_requested
            && let Some(floor) = default_supported_effort(&model)
        {
            effort = Some(floor);
            disable_reasoning = false;
        }
        let session_id = request
            .session_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let messages = transform_messages(&request.messages, &model);
        Prepared {
            max_tokens: request.max_tokens.or(model.max_tokens),
            max_tokens_explicit: request.max_tokens.is_some(),
            model,
            request,
            effort,
            required_effort,
            disable_reasoning,
            session_id,
            messages,
            api_key,
            account_id: None,
            device_id: None,
        }
    }

    /// The effort to send, if reasoning is on and the model supports it.
    pub fn active_effort(&self) -> Option<Effort> {
        self.effort
            .filter(|_| self.model.reasoning && !self.disable_reasoning)
    }

    /// omp `resolveOpenAiReasoningEffort`: the caller's effort, accepted when
    /// the model's ladder or effort maps know it, else clamped down.
    pub fn openai_effort(
        &self,
        compat_map: &std::collections::BTreeMap<String, String>,
    ) -> Option<Effort> {
        let effort = self.effort?;
        let thinking = self
            .model
            .thinking
            .as_ref()
            .filter(|_| self.model.reasoning)?;
        if thinking.efforts.contains(&effort) {
            return Some(effort);
        }
        if let Some(mapped) = compat_map
            .get(effort.as_str())
            .and_then(|mapped| mapped.parse::<Effort>().ok())
            .filter(|mapped| thinking.efforts.contains(mapped))
        {
            return Some(mapped);
        }
        if compat_map.contains_key(effort.as_str()) || thinking.mapped(effort).is_some() {
            return Some(effort);
        }
        clamp_effort(&thinking.efforts, effort)
    }
}

/// The supported effort at or below `wanted`, else the lowest supported.
pub(crate) fn clamp_effort(supported: &[Effort], wanted: Effort) -> Option<Effort> {
    supported
        .iter()
        .copied()
        .filter(|effort| *effort <= wanted)
        .max()
        .or_else(|| supported.iter().copied().min())
}

/// omp `defaultSupportedEffort`: the effort routed to the model's default
/// wire id, else the lowest one.
fn default_supported_effort(model: &Model) -> Option<Effort> {
    let thinking = model.thinking.as_ref()?;
    if let Some(default_id) = &model.request_model_id
        && let Some(effort) = thinking
            .efforts
            .iter()
            .copied()
            .find(|effort| thinking.effort_routing.get(effort.as_str()) == Some(default_id))
    {
        return Some(effort);
    }
    Effort::ALL
        .into_iter()
        .find(|effort| thinking.efforts.contains(effort))
        .or_else(|| thinking.efforts.first().copied())
}

/// History normalization for the target model (a slice of omp
/// `transformMessages`): failed turns are dropped with their tool results,
/// and another model's reasoning and signatures are not replayed.
pub(crate) fn transform_messages(messages: &[Message], model: &Model) -> Vec<Message> {
    let mut dropped_calls: Vec<&str> = Vec::new();
    let mut out = Vec::with_capacity(messages.len());
    for message in messages {
        match message {
            Message::Assistant(turn)
                if matches!(turn.stop_reason, StopReason::Error | StopReason::Aborted) =>
            {
                dropped_calls.extend(turn.tool_calls().map(|call| call.id.as_str()));
            }
            Message::Assistant(turn) if !is_same_model(turn, model) => {
                let mut turn = turn.clone();
                turn.content.retain_mut(|block| match block {
                    Block::Thinking { .. } | Block::RedactedThinking { .. } => false,
                    Block::Text { signature, .. } => {
                        *signature = None;
                        true
                    }
                    Block::ToolCall(call) => {
                        call.thought_signature = None;
                        true
                    }
                });
                out.push(Message::Assistant(turn));
            }
            Message::ToolResult(result)
                if dropped_calls.contains(&result.tool_call_id.as_str()) => {}
            other => out.push(other.clone()),
        }
    }
    out
}

/// omp's Responses and Codex streams announce `start` only once the server
/// answered; the others announce it before (an HTTP error still follows a
/// `start` there).
pub(crate) fn starts_before_response(protocol: &Protocol) -> bool {
    !matches!(
        protocol,
        Protocol::OpenAiResponses | Protocol::OpenAiCodexResponses
    )
}

pub(crate) fn is_same_model(turn: &AssistantMessage, model: &Model) -> bool {
    turn.provider == model.provider && turn.model == model.id && turn.protocol == model.protocol
}

/// Whether any earlier turn called or answered a tool.
pub(crate) fn has_tool_history(messages: &[Message]) -> bool {
    messages.iter().any(|message| match message {
        Message::Assistant(turn) => turn.has_tool_call(),
        Message::ToolResult(_) => true,
        Message::User(_) => false,
    })
}

pub(crate) fn trim_base(url: &str) -> &str {
    url.trim_end_matches('/')
}

pub(crate) fn framing(protocol: &Protocol) -> Framing {
    match protocol {
        Protocol::OllamaChat => Framing::Ndjson,
        _ => Framing::Sse,
    }
}

pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    let mut request = match &prepared.model.protocol {
        Protocol::OpenAiCompletions | Protocol::OpenRouter => openai_completions::build(prepared),
        Protocol::OpenAiResponses => openai_responses::build(prepared),
        Protocol::OpenAiCodexResponses => openai_codex::build(prepared),
        Protocol::AnthropicMessages => anthropic::build(prepared),
        Protocol::GoogleGenerativeAi => google::build(prepared),
        Protocol::OllamaChat => ollama::build(prepared),
        Protocol::Other(api) => Err(Failure::new(format!(
            "moru does not speak the `{api}` protocol yet"
        ))),
    }?;
    if let Some(level) = prepared.required_effort
        && !effort::encoded(&prepared.model, level, &request.body)
    {
        return Err(Failure::new(format!(
            "{}/{}: 이 요청에는 선택한 추론 강도({level})를 적용할 수 없어요.",
            prepared.model.provider, prepared.model.id,
        )));
    }
    for (name, value) in &prepared.model.headers {
        if !request
            .headers
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(name))
        {
            request.headers.push((name.clone(), value.clone()));
        }
    }
    Ok(request)
}

pub(crate) fn decoder(prepared: &Prepared<'_>, started_ms: i64) -> Box<dyn Decoder> {
    let model = prepared.model.clone();
    match &prepared.model.protocol {
        Protocol::OpenAiCompletions | Protocol::OpenRouter => {
            Box::new(openai_completions::Stream::new(model, started_ms))
        }
        Protocol::OpenAiResponses => Box::new(openai_responses::Stream::new(
            model,
            started_ms,
            openai_responses::Dialect::Responses,
        )),
        Protocol::OpenAiCodexResponses => Box::new(openai_responses::Stream::new(
            model,
            started_ms,
            openai_responses::Dialect::Codex,
        )),
        Protocol::AnthropicMessages => {
            let prefixed = prepared
                .api_key
                .as_deref()
                .is_some_and(crate::auth::claude::is_oauth_token);
            Box::new(anthropic::Stream::new(model, started_ms).with_tool_prefix(prefixed))
        }
        Protocol::GoogleGenerativeAi => Box::new(google::Stream::new(model, started_ms)),
        Protocol::OllamaChat | Protocol::Other(_) => {
            Box::new(ollama::Stream::new(model, started_ms))
        }
    }
}

/// Protocol-specific wording of an HTTP error response.
pub(crate) fn http_failure(
    protocol: &Protocol,
    status: u16,
    headers: &HeaderMap,
    body: &str,
    url: &str,
) -> Failure {
    match protocol {
        Protocol::AnthropicMessages => anthropic::http_failure(status, headers, body),
        Protocol::GoogleGenerativeAi => google::http_failure(status, headers, body),
        Protocol::OllamaChat => ollama::http_failure(status, headers, body, url),
        Protocol::OpenAiCodexResponses => openai_codex::http_failure(status, headers, body),
        _ => crate::http::openai_http_failure(status, headers, body),
    }
}

pub(crate) fn push_text_start(message: &mut AssistantMessage, out: &mut Vec<Event>) -> usize {
    message.content.push(Block::Text {
        text: String::new(),
        signature: None,
    });
    let index = message.content.len() - 1;
    out.push(Event::TextStart { index });
    index
}

pub(crate) fn push_thinking_start(
    message: &mut AssistantMessage,
    signature: Option<String>,
    out: &mut Vec<Event>,
) -> usize {
    message.content.push(Block::Thinking {
        thinking: String::new(),
        signature,
    });
    let index = message.content.len() - 1;
    out.push(Event::ThinkingStart { index });
    index
}

pub(crate) fn append_text(
    message: &mut AssistantMessage,
    index: usize,
    delta: &str,
    out: &mut Vec<Event>,
) {
    if let Some(Block::Text { text, .. }) = message.content.get_mut(index) {
        text.push_str(delta);
        out.push(Event::TextDelta {
            index,
            delta: delta.to_owned(),
        });
    }
}

pub(crate) fn append_thinking(
    message: &mut AssistantMessage,
    index: usize,
    delta: &str,
    out: &mut Vec<Event>,
) {
    if let Some(Block::Thinking { thinking, .. }) = message.content.get_mut(index) {
        thinking.push_str(delta);
        out.push(Event::ThinkingDelta {
            index,
            delta: delta.to_owned(),
        });
    }
}

/// `text_end` / `thinking_end` for the block at `index`.
pub(crate) fn push_block_end(message: &AssistantMessage, index: usize, out: &mut Vec<Event>) {
    match message.content.get(index) {
        Some(Block::Text { text, .. }) => out.push(Event::TextEnd {
            index,
            content: text.clone(),
        }),
        Some(Block::Thinking { thinking, .. }) => out.push(Event::ThinkingEnd {
            index,
            content: thinking.clone(),
        }),
        _ => {}
    }
}

/// Promote a natural stop to `toolUse` when the turn called tools.
pub(crate) fn promote_tool_use(message: &mut AssistantMessage) {
    if message.stop_reason == StopReason::Stop && message.has_tool_call() {
        message.stop_reason = StopReason::ToolUse;
    }
}

/// A failure for a stop reason the protocol reported as an error.
pub(crate) fn error_stop(message: &AssistantMessage, fallback: &str) -> Failure {
    Failure::new(
        message
            .error_message
            .clone()
            .unwrap_or_else(|| fallback.to_owned()),
    )
}
