//! OpenAI Responses: the request builder (omp `providers/openai-responses.ts`
//! `buildParams`, `openai-shared.ts` `buildResponsesInput`) and the stream
//! decoder shared with Codex (omp `processResponsesStream` and the Codex
//! handler, which differ only in terminal events and error wording).
//!
//! Not ported: stateful `previous_response_id` chaining, WebSocket transport,
//! custom (grammar) and computer-use tools, service-tier price multipliers,
//! sequential-cutoff reasoning summaries and omp's stream-retry ladders.

use std::collections::HashMap;

use reqwest::header::HeaderMap;
use serde_json::{Map, Value, json};

use super::openai_compat::{
    self, ChoiceFacts, OpenAiCompat, Summary, apply_responses_reasoning, resolve_policy,
};
use super::{Decoder, Prepared, WireRequest, schema, trim_base};
use crate::catalog::Model;
use crate::cost::calculate_usage_cost;
use crate::event::Event;
use crate::http::{Failure, Frame};
use crate::json::parse_tool_call_arguments;
use crate::types::{
    AssistantMessage, Block, Message, Orchestration, Part, StopReason, ToolCall, ToolChoice, Usage,
    UserContent,
};
use crate::wire::openai_completions::{UsageAccounting, apply_provider_reported_cost};

pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    let model = &prepared.model;
    let request = prepared.request;
    let base = OpenAiCompat::of(model);
    let effort = prepared.openai_effort(&base.reasoning_effort_map);
    let first = resolve_policy(
        model,
        &base,
        effort,
        prepared.disable_reasoning,
        ChoiceFacts::of(request.tool_choice.as_ref()),
        false,
    );
    let mut input = convert_input(prepared, &first.compat);
    let system: Vec<&str> = request
        .system
        .iter()
        .map(String::as_str)
        .filter(|prompt| !prompt.trim().is_empty())
        .collect();
    let mut instructions = None;
    if !system.is_empty() {
        if first.system_role == "developer" || base.uncached_instructions {
            let developer: Vec<Value> = system
                .iter()
                .map(|prompt| json!({"role": "developer", "content": prompt}))
                .collect();
            input.splice(0..0, developer);
        } else {
            instructions = Some(system.join("\n\n"));
        }
    }

    let mut params = Map::new();
    params.insert("model".into(), json!(openai_compat::wire_model_id(model)));
    params.insert("input".into(), Value::Array(input));
    if let Some(instructions) = instructions {
        params.insert("instructions".into(), json!(instructions));
    }
    params.insert("stream".into(), json!(true));
    let cache_on = request.cache_retention != crate::types::CacheRetention::None;
    if cache_on {
        params.insert(
            "prompt_cache_key".into(),
            json!(prompt_cache_key(&prepared.session_id)),
        );
        if request.cache_retention == crate::types::CacheRetention::Long
            && base.supports_long_prompt_cache_retention
            && !base.supports_prompt_cache_breakpoints
        {
            params.insert("prompt_cache_retention".into(), json!("24h"));
        }
    }
    if base.is_open_router_host && cache_on {
        params.insert("session_id".into(), json!(prepared.session_id));
    }
    params.insert("store".into(), json!(false));
    if base.supports_obfuscation_opt_out {
        params.insert(
            "stream_options".into(),
            json!({"include_obfuscation": false}),
        );
    }
    let clamp = base.clamp_output_to_model_max.then(|| {
        model
            .max_tokens
            .unwrap_or(openai_compat::OPENAI_MAX_OUTPUT_TOKENS)
    });
    let output = openai_compat::output_tokens(
        model,
        prepared.max_tokens,
        prepared.max_tokens_explicit,
        base.is_open_router_host,
        base.always_send_max_tokens,
        clamp,
    );
    if let Some(output) = output.filter(|_| !model.omit_max_output_tokens) {
        let cap = output
            .min(model.max_tokens.unwrap_or(u64::MAX))
            .min(clamp.unwrap_or(openai_compat::OPENAI_MAX_OUTPUT_TOKENS));
        params.insert("max_output_tokens".into(), json!(cap));
    }
    if base.supports_sampling_params {
        if let Some(temperature) = request.temperature {
            params.insert("temperature".into(), json!(temperature));
        }
        if let Some(top_p) = request.top_p {
            params.insert("top_p".into(), json!(top_p));
        }
    }
    if let Some(tools) = &request.tools {
        let strict_mode = base.supports_strict_mode;
        let wire = convert_tools(tools, strict_mode);
        let names: Vec<String> = wire
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect();
        params.insert("tools".into(), Value::Array(wire));
        if let Some(choice) = request
            .tool_choice
            .as_ref()
            .filter(|_| base.supports_tool_choice)
            && let Some(choice) = responses_tool_choice(choice, &names, &base)
            && !names.is_empty()
        {
            let named = choice
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            match named.filter(|_| !base.supports_named_tool_choice) {
                Some(name) => {
                    if let Some(Value::Array(tools)) = params.get_mut("tools") {
                        tools.retain(|tool| tool["name"].as_str() == Some(&name));
                    }
                    params.insert("tool_choice".into(), json!("required"));
                }
                None => {
                    params.insert("tool_choice".into(), choice);
                }
            }
        }
    }
    if openai_compat::drop_auto_choice_for_reasoning(
        model,
        &base,
        params.get("tool_choice"),
        effort,
        prepared.disable_reasoning,
    ) {
        params.remove("tool_choice");
    }
    let policy = resolve_policy(
        model,
        &base,
        effort,
        prepared.disable_reasoning,
        ChoiceFacts::of_wire(params.get("tool_choice")),
        false,
    );
    // omp `resolveReasoningSummaryOption`: hosts without summaries get an
    // explicit `null`, which keeps the effort and drops the summary field.
    let summary = if base.supports_reasoning_summary || effort.is_none() {
        Summary::Unset
    } else {
        Summary::Off
    };
    apply_responses_reasoning(&mut params, &policy, summary, |effort| {
        openai_compat::map_effort(model, &base, effort)
    });
    if base.is_open_router_host
        && let Some(routing) = &base.open_router_routing
    {
        params.insert("provider".into(), routing.clone());
    }

    let mut wire = WireRequest {
        url: format!("{}/responses", trim_base(&model.base_url)),
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("accept".into(), "text/event-stream".into()),
        ],
        body: Value::Object(params),
    };
    if let Some(key) = prepared.api_key.as_deref().filter(|key| !key.is_empty()) {
        wire.header("authorization", format!("Bearer {key}"));
    }
    if model.provider == "openai" {
        wire.header("session_id", prepared.session_id.clone());
        wire.header("x-client-request-id", prepared.session_id.clone());
    }
    Ok(wire)
}

/// OpenAI caps cache keys at 64 characters; longer ids are hashed down.
pub(crate) fn prompt_cache_key(session_id: &str) -> String {
    if session_id.chars().count() <= 64 {
        return session_id.to_owned();
    }
    let hash = session_id
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("pc_{hash:x}")
}

fn responses_tool_choice(
    choice: &ToolChoice,
    names: &[String],
    compat: &OpenAiCompat,
) -> Option<Value> {
    let forced = matches!(choice, ToolChoice::Required | ToolChoice::Tool(_));
    if forced && !compat.supports_forced_tool_choice {
        return Some(json!("auto"));
    }
    match choice {
        ToolChoice::Auto => Some(json!("auto")),
        ToolChoice::None => Some(json!("none")),
        ToolChoice::Required => Some(json!("required")),
        ToolChoice::Tool(name) => names
            .iter()
            .any(|known| known == name)
            .then(|| json!({"type": "function", "name": name})),
    }
}

pub(crate) fn convert_tools(tools: &[crate::types::Tool], strict_mode: bool) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            let wants_strict = strict_mode && tool.strict != Some(false);
            let strict = wants_strict
                .then(|| schema::strict(&tool.parameters))
                .flatten();
            let mut wire = Map::new();
            wire.insert("type".into(), json!("function"));
            wire.insert("name".into(), json!(tool.name));
            wire.insert("description".into(), json!(tool.description));
            match strict {
                Some(parameters) => {
                    wire.insert("parameters".into(), parameters);
                    wire.insert("strict".into(), json!(true));
                }
                None => {
                    wire.insert("parameters".into(), tool.parameters.clone());
                    if strict_mode && tool.strict == Some(false) {
                        wire.insert("strict".into(), json!(false));
                    }
                }
            }
            Value::Object(wire)
        })
        .collect()
}

pub(crate) fn input_content(parts: &[Part], supports_images: bool) -> Vec<Value> {
    let mut content = Vec::new();
    let mut omitted = false;
    for part in parts {
        match part {
            Part::Text(text) => content.push(json!({"type": "input_text", "text": text})),
            Part::Image { data, mime_type } if supports_images => content.push(json!({
                "type": "input_image",
                "detail": "auto",
                "image_url": format!("data:{mime_type};base64,{data}"),
            })),
            Part::Image { .. } => omitted = true,
        }
    }
    if omitted {
        content.push(
            json!({"type": "input_text", "text": "(image omitted: model does not support images)"}),
        );
    }
    content
}

/// The Responses input items for the conversation.
pub(crate) fn convert_input(prepared: &Prepared<'_>, _compat: &OpenAiCompat) -> Vec<Value> {
    let supports_images = prepared.model.accepts_images();
    let mut items = Vec::new();
    for (index, message) in prepared.messages.iter().enumerate() {
        match message {
            Message::User(UserContent::Text(text)) => {
                if !text.trim().is_empty() {
                    items.push(
                        json!({"role": "user", "content": [{"type": "input_text", "text": text}]}),
                    );
                }
            }
            Message::User(UserContent::Parts(parts)) => {
                let content = input_content(parts, supports_images);
                if !content.is_empty() {
                    items.push(json!({"role": "user", "content": content}));
                }
            }
            Message::Assistant(turn) => items.extend(assistant_items(turn, index)),
            Message::ToolResult(result) => {
                let text: Vec<&str> = result
                    .content
                    .iter()
                    .filter_map(|part| match part {
                        Part::Text(text) => Some(text.as_str()),
                        Part::Image { .. } => None,
                    })
                    .collect();
                let call_id = result
                    .tool_call_id
                    .split(['|', '\n'])
                    .next()
                    .unwrap_or(&result.tool_call_id);
                items.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": text.join("\n"),
                }));
            }
        }
    }
    items
}

fn reasoning_item(signature: Option<&str>) -> Option<Value> {
    let item: Value = serde_json::from_str(signature?).ok()?;
    (item.get("type")? == "reasoning" && item.get("id")?.is_string()).then_some(item)
}

fn assistant_items(turn: &AssistantMessage, position: usize) -> Vec<Value> {
    let replayable = turn.stop_reason != StopReason::Error
        && turn.content.iter().any(|block| {
            matches!(block, Block::Thinking { signature, .. } if reasoning_item(signature.as_deref()).is_some())
        });
    let mut items = Vec::new();
    let mut unsigned = 0;
    for block in &turn.content {
        match block {
            Block::Thinking { signature, .. } => {
                if let Some(item) = reasoning_item(signature.as_deref()) {
                    items.push(item);
                }
            }
            Block::Text { text, signature } => {
                let signed_id = signature.as_deref().and_then(text_signature_id);
                let id = match signed_id {
                    Some(id) if replayable => Some(id),
                    Some(_) => None,
                    None if replayable => {
                        let id = if unsigned == 0 {
                            format!("msg_{position}")
                        } else {
                            format!("msg_{position}_{unsigned}")
                        };
                        unsigned += 1;
                        Some(id)
                    }
                    None => None,
                };
                let mut item = Map::new();
                item.insert("type".into(), json!("message"));
                item.insert("role".into(), json!("assistant"));
                item.insert(
                    "content".into(),
                    json!([{"type": "output_text", "text": text, "annotations": []}]),
                );
                item.insert("status".into(), json!("completed"));
                if let Some(id) = id {
                    item.insert("id".into(), json!(id));
                }
                items.push(Value::Object(item));
            }
            Block::ToolCall(call) => {
                let (call_id, item_id) = match call.id.split_once('|') {
                    Some((call_id, item_id)) => (call_id, Some(item_id)),
                    None => (call.id.as_str(), None),
                };
                let mut item = Map::new();
                item.insert("type".into(), json!("function_call"));
                if let Some(item_id) = item_id.filter(|_| replayable) {
                    item.insert("id".into(), json!(item_id));
                }
                item.insert("call_id".into(), json!(call_id));
                item.insert("name".into(), json!(call.name));
                item.insert(
                    "arguments".into(),
                    json!(Value::Object(call.arguments.clone()).to_string()),
                );
                items.push(Value::Object(item));
            }
            Block::RedactedThinking { .. } => {}
        }
    }
    items
}

fn text_signature_id(signature: &str) -> Option<String> {
    if signature.starts_with('{')
        && let Ok(parsed) = serde_json::from_str::<Value>(signature)
        && parsed.get("v") == Some(&json!(1))
    {
        return parsed.get("id").and_then(Value::as_str).map(str::to_owned);
    }
    Some(signature.to_owned())
}

fn encode_text_signature(id: &str, phase: Option<&str>) -> String {
    let mut payload = Map::new();
    payload.insert("v".into(), json!(1));
    payload.insert("id".into(), json!(id));
    if let Some(phase) = phase {
        payload.insert("phase".into(), json!(phase));
    }
    Value::Object(payload).to_string()
}

/// `call_id|item_id`, the id omp gives Responses tool calls.
fn encode_tool_call_id(call_id: &str, item_id: Option<&str>) -> String {
    match item_id.filter(|id| !id.is_empty()) {
        Some(item_id) => format!("{call_id}|{item_id}"),
        None => {
            let hash = call_id
                .bytes()
                .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                    (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
                });
            format!("{call_id}|fc_{hash:x}")
        }
    }
}

/// omp `populateResponsesUsageFromResponse`.
pub(crate) fn responses_usage(raw: &Value) -> Usage {
    let number = |pointer: &str| raw.pointer(pointer).and_then(Value::as_f64);
    let input = number("/input_tokens").unwrap_or(0.0) as u64;
    let output = number("/output_tokens").unwrap_or(0.0) as u64;
    let cached = number("/input_tokens_details/cached_tokens")
        .or_else(|| number("/prompt_cache_hit_tokens"))
        .unwrap_or(0.0) as u64;
    let orchestration_input =
        number("/input_tokens_details/orchestration_input_tokens").unwrap_or(0.0) as u64;
    let orchestration_cached =
        number("/input_tokens_details/orchestration_input_cached_tokens").unwrap_or(0.0) as u64;
    let orchestration_output =
        number("/output_tokens_details/orchestration_output_tokens").unwrap_or(0.0) as u64;
    let reported_total = number("/total_tokens").map(|total| total as u64);
    let primary = input + output;
    let separate = primary + orchestration_input + orchestration_output;
    let includes_orchestration = reported_total.is_some_and(|total| {
        orchestration_input + orchestration_output > 0
            && total.abs_diff(primary) <= total.abs_diff(separate)
    });
    let orchestration_cached = orchestration_input.min(orchestration_cached);
    let orchestration_uncached = orchestration_input.saturating_sub(orchestration_cached);
    let subtract = |value: u64, part: u64| {
        if includes_orchestration {
            value.saturating_sub(part)
        } else {
            value
        }
    };
    let accounting = UsageAccounting {
        prompt: subtract(input, orchestration_input),
        output: subtract(output, orchestration_output),
        cached: subtract(cached, orchestration_cached),
        reasoning: number("/output_tokens_details/reasoning_tokens").unwrap_or(0.0) as u64,
        cache_write_openrouter: number("/input_tokens_details/cache_write_tokens")
            .map(|v| v as u64),
        cache_write_deepseek: number("/prompt_cache_miss_tokens").map(|v| v as u64),
        deepseek_hit_and_miss: raw.get("prompt_cache_hit_tokens").is_some()
            && raw.get("prompt_cache_miss_tokens").is_some(),
    };
    let mut usage = accounting.usage();
    let orchestration_total = orchestration_uncached + orchestration_cached + orchestration_output;
    if orchestration_total > 0 {
        usage.orchestration = Some(Orchestration {
            input: orchestration_uncached,
            cache_read: orchestration_cached,
            output: orchestration_output,
        });
        usage.total_tokens = reported_total.unwrap_or(usage.total_tokens + orchestration_total);
    }
    usage
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    Responses,
    Codex,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Reasoning,
    Message,
    FunctionCall,
}

struct OpenItem {
    kind: ItemKind,
    content_index: usize,
    item: Map<String, Value>,
    /// Streamed argument text; `None` once a non-blank `.done` replaced it.
    partial: Option<String>,
    arguments_done: bool,
    output_index: Option<i64>,
    item_id: Option<String>,
}

pub(crate) struct Stream {
    model: Model,
    started_ms: i64,
    dialect: Dialect,
    message: AssistantMessage,
    open: Vec<OpenItem>,
    by_output_index: HashMap<i64, usize>,
    saw_terminal: bool,
}

impl Stream {
    pub fn new(model: Model, started_ms: i64, dialect: Dialect) -> Self {
        Stream {
            message: AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id),
            model,
            started_ms,
            dialect,
            open: Vec::new(),
            by_output_index: HashMap::new(),
            saw_terminal: false,
        }
    }

    fn lookup(&self, event: &Value) -> Option<usize> {
        if let Some(position) = event
            .get("output_index")
            .and_then(Value::as_i64)
            .and_then(|index| self.by_output_index.get(&index))
        {
            return Some(*position);
        }
        if let Some(id) = event.get("item_id").and_then(Value::as_str)
            && let Some(position) = self
                .open
                .iter()
                .position(|item| item.item_id.as_deref() == Some(id))
        {
            return Some(position);
        }
        (!self.open.is_empty()).then(|| self.open.len() - 1)
    }

    fn close(&mut self, position: usize) {
        let item = self.open.remove(position);
        if let Some(index) = item.output_index {
            self.by_output_index.remove(&index);
        }
        for value in self.by_output_index.values_mut() {
            if *value > position {
                *value -= 1;
            }
        }
    }

    fn added(&mut self, event: &Value, out: &mut Vec<Event>) {
        let Some(item) = event.get("item").and_then(Value::as_object) else {
            return;
        };
        let kind = match item.get("type").and_then(Value::as_str) {
            Some("reasoning") => ItemKind::Reasoning,
            Some("message") => ItemKind::Message,
            Some("function_call") => ItemKind::FunctionCall,
            _ => return,
        };
        let id = item.get("id").and_then(Value::as_str);
        let content_index = match kind {
            ItemKind::Reasoning => super::push_thinking_start(&mut self.message, None, out),
            ItemKind::Message => {
                self.message.content.push(Block::Text {
                    text: String::new(),
                    signature: Some(encode_text_signature(
                        id.unwrap_or(""),
                        item.get("phase").and_then(Value::as_str),
                    )),
                });
                let index = self.message.content.len() - 1;
                out.push(Event::TextStart { index });
                index
            }
            ItemKind::FunctionCall => {
                let call_id = item.get("call_id").and_then(Value::as_str).unwrap_or("");
                self.message.content.push(Block::ToolCall(ToolCall {
                    id: encode_tool_call_id(call_id, id),
                    name: item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    arguments: Map::new(),
                    thought_signature: None,
                }));
                let index = self.message.content.len() - 1;
                out.push(Event::ToolCallStart { index });
                index
            }
        };
        let output_index = event.get("output_index").and_then(Value::as_i64);
        let partial = (kind == ItemKind::FunctionCall).then(|| {
            item.get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        });
        self.open.push(OpenItem {
            kind,
            content_index,
            item: item.clone(),
            partial,
            arguments_done: false,
            output_index,
            item_id: id.map(str::to_owned),
        });
        if let Some(index) = output_index {
            self.by_output_index.insert(index, self.open.len() - 1);
        }
    }

    fn summary_parts(item: &mut Map<String, Value>) -> &mut Vec<Value> {
        let summary = item
            .entry("summary")
            .or_insert_with(|| Value::Array(Vec::new()));
        if !summary.is_array() {
            *summary = Value::Array(Vec::new());
        }
        summary.as_array_mut().expect("summary is an array")
    }

    fn summary_delta(&mut self, event: &Value, out: &mut Vec<Event>) {
        let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
        let Some(position) = self.lookup(event) else {
            return;
        };
        let open = &mut self.open[position];
        if open.kind != ItemKind::Reasoning || delta.is_empty() {
            return;
        }
        let index = event
            .get("summary_index")
            .and_then(Value::as_u64)
            .map(|index| index as usize);
        let parts = Self::summary_parts(&mut open.item);
        let slot = match index {
            Some(index) => {
                while parts.len() <= index {
                    parts.push(json!({"type": "summary_text", "text": ""}));
                }
                index
            }
            None => {
                if parts.is_empty() {
                    parts.push(json!({"type": "summary_text", "text": ""}));
                }
                parts.len() - 1
            }
        };
        let text = format!("{}{delta}", parts[slot]["text"].as_str().unwrap_or(""));
        parts[slot]["text"] = Value::String(text);
        let content_index = open.content_index;
        super::append_thinking(&mut self.message, content_index, delta, out);
    }

    fn summary_text_done(&mut self, event: &Value, out: &mut Vec<Event>) {
        let Some(text) = event.get("text").and_then(Value::as_str) else {
            return;
        };
        let Some(position) = self.lookup(event) else {
            return;
        };
        let open = &mut self.open[position];
        if open.kind != ItemKind::Reasoning {
            return;
        }
        let index = event
            .get("summary_index")
            .and_then(Value::as_u64)
            .map(|index| index as usize);
        let parts = Self::summary_parts(&mut open.item);
        let slot = match index {
            Some(index) => {
                while parts.len() <= index {
                    parts.push(json!({"type": "summary_text", "text": ""}));
                }
                index
            }
            None => {
                if parts.is_empty() {
                    parts.push(json!({"type": "summary_text", "text": ""}));
                }
                parts.len() - 1
            }
        };
        let previous = parts[slot]["text"].as_str().unwrap_or("").to_owned();
        parts[slot]["text"] = Value::String(text.to_owned());
        if text.is_empty() || text == previous {
            return;
        }
        let content_index = open.content_index;
        let current = match &self.message.content[content_index] {
            Block::Thinking { thinking, .. } => thinking.clone(),
            _ => return,
        };
        if current.is_empty() {
            super::append_thinking(&mut self.message, content_index, text, out);
        } else if let Some(rest) = text.strip_prefix(previous.as_str())
            && current.ends_with(&previous)
            && !rest.is_empty()
        {
            super::append_thinking(&mut self.message, content_index, rest, out);
        }
    }

    fn summary_part_done(&mut self, event: &Value, out: &mut Vec<Event>) {
        let Some(position) = self.lookup(event) else {
            return;
        };
        let open = &mut self.open[position];
        if open.kind != ItemKind::Reasoning {
            return;
        }
        let parts = Self::summary_parts(&mut open.item);
        let Some(last) = parts.last_mut() else {
            return;
        };
        let text = format!("{}\n\n", last["text"].as_str().unwrap_or(""));
        last["text"] = Value::String(text);
        let content_index = open.content_index;
        super::append_thinking(&mut self.message, content_index, "\n\n", out);
    }

    fn reasoning_text_delta(&mut self, event: &Value, out: &mut Vec<Event>) {
        let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
        if let Some(position) = self.lookup(event) {
            let open = &self.open[position];
            if open.kind == ItemKind::Reasoning && !delta.is_empty() {
                let index = open.content_index;
                super::append_thinking(&mut self.message, index, delta, out);
            }
        }
    }

    fn content_part_added(&mut self, event: &Value) {
        let Some(position) = self.lookup(event) else {
            return;
        };
        let open = &mut self.open[position];
        if open.kind != ItemKind::Message {
            return;
        }
        if let Some(part) = event.get("part").filter(|part| {
            matches!(
                part.get("type").and_then(Value::as_str),
                Some("output_text" | "refusal")
            )
        }) {
            message_parts(&mut open.item).push(part.clone());
        }
    }

    fn text_delta(&mut self, event: &Value, part_type: &str, out: &mut Vec<Event>) {
        let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
        let Some(position) = self.lookup(event) else {
            return;
        };
        let open = &mut self.open[position];
        if open.kind != ItemKind::Message || delta.is_empty() {
            return;
        }
        let field = if part_type == "refusal" {
            "refusal"
        } else {
            "text"
        };
        let parts = message_parts(&mut open.item);
        if parts
            .last()
            .and_then(|part| part.get("type"))
            .and_then(Value::as_str)
            != Some(part_type)
        {
            parts.push(if part_type == "refusal" {
                json!({"type": "refusal", "refusal": ""})
            } else {
                json!({"type": "output_text", "text": "", "annotations": []})
            });
        }
        let last = parts.last_mut().expect("just ensured a part");
        let text = format!("{}{delta}", last[field].as_str().unwrap_or(""));
        last[field] = Value::String(text);
        let index = open.content_index;
        super::append_text(&mut self.message, index, delta, out);
    }

    fn text_done(&mut self, event: &Value, part_type: &str, out: &mut Vec<Event>) {
        let field = if part_type == "refusal" {
            "refusal"
        } else {
            "text"
        };
        let Some(snapshot) = event.get(field).and_then(Value::as_str) else {
            return;
        };
        let Some(position) = self.lookup(event) else {
            return;
        };
        if self.open[position].kind != ItemKind::Message {
            return;
        }
        let previous = message_parts(&mut self.open[position].item)
            .last()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some(part_type))
            .map(|part| part[field].as_str().unwrap_or("").to_owned());
        let previous_text = previous.clone().unwrap_or_default();
        if let Some(rest) = snapshot.strip_prefix(previous_text.as_str()) {
            if !rest.is_empty() {
                let rest = json!({"delta": rest, "output_index": self.open[position].output_index});
                self.text_delta(&rest, part_type, out);
            }
        } else if previous.is_some() {
            let open = &mut self.open[position];
            if let Some(last) = message_parts(&mut open.item).last_mut() {
                last[field] = Value::String(snapshot.to_owned());
            }
            let text = final_message_text(&open.item, "");
            if let Block::Text { text: block, .. } = &mut self.message.content[open.content_index] {
                *block = text;
            }
        }
    }

    fn arguments_delta(&mut self, event: &Value, out: &mut Vec<Event>) {
        let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
        let position = self.lookup_function(event);
        let Some(open) = position.map(|position| &mut self.open[position]) else {
            return;
        };
        if delta.is_empty() {
            return;
        }
        let Some(partial) = open.partial.as_mut() else {
            return;
        };
        partial.push_str(delta);
        let index = open.content_index;
        out.push(Event::ToolCallDelta {
            index,
            delta: delta.to_owned(),
        });
    }

    fn arguments_done(&mut self, event: &Value) {
        let Some(arguments) = event.get("arguments").and_then(Value::as_str) else {
            return;
        };
        let Some(position) = self.lookup_function(event) else {
            return;
        };
        let open = &mut self.open[position];
        let parsed = if arguments.trim().is_empty() {
            parse_tool_call_arguments(open.partial.as_deref().unwrap_or(""))
        } else {
            open.partial = None;
            parse_tool_call_arguments(arguments)
        };
        if let Block::ToolCall(call) = &mut self.message.content[open.content_index] {
            call.arguments = parsed;
        }
        open.arguments_done = true;
    }

    fn lookup_function(&self, event: &Value) -> Option<usize> {
        if event.get("output_index").is_some() || event.get("item_id").is_some() {
            return self
                .lookup(event)
                .filter(|position| self.open[*position].kind == ItemKind::FunctionCall);
        }
        self.open
            .iter()
            .position(|item| item.kind == ItemKind::FunctionCall && !item.arguments_done)
    }

    fn item_done(&mut self, event: &Value, out: &mut Vec<Event>) {
        let Some(item) = event.get("item").and_then(Value::as_object) else {
            return;
        };
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| item.get("call_id").and_then(Value::as_str));
        let lookup = json!({"output_index": event.get("output_index"), "item_id": id});
        let position = self.lookup(&lookup).filter(|position| {
            let kind = self.open[*position].kind;
            matches!(
                (kind, item_type),
                (ItemKind::Reasoning, "reasoning")
                    | (ItemKind::Message, "message")
                    | (ItemKind::FunctionCall, "function_call")
            )
        });
        match item_type {
            "reasoning" => {
                let index = position.map(|position| self.open[position].content_index);
                if let Some(index) = index {
                    let streamed = match &self.message.content[index] {
                        Block::Thinking { thinking, .. } => thinking.clone(),
                        _ => String::new(),
                    };
                    let text = final_reasoning_text(item, &streamed);
                    self.message.content[index] = Block::Thinking {
                        thinking: text.clone(),
                        signature: Some(Value::Object(item.clone()).to_string()),
                    };
                    out.push(Event::ThinkingEnd {
                        index,
                        content: text,
                    });
                }
                if let Some(position) = position {
                    self.close(position);
                }
            }
            "message" => {
                let streamed = position
                    .map(|position| self.open[position].content_index)
                    .and_then(|index| match &self.message.content[index] {
                        Block::Text { text, .. } => Some(text.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let text = final_message_text(item, &streamed);
                let signature = encode_text_signature(
                    item.get("id").and_then(Value::as_str).unwrap_or(""),
                    item.get("phase").and_then(Value::as_str),
                );
                let index = match position {
                    Some(position) => self.open[position].content_index,
                    None => {
                        self.message.content.push(Block::Text {
                            text: String::new(),
                            signature: None,
                        });
                        self.message.content.len() - 1
                    }
                };
                self.message.content[index] = Block::Text {
                    text: text.clone(),
                    signature: Some(signature),
                };
                out.push(Event::TextEnd {
                    index,
                    content: text,
                });
                if let Some(position) = position {
                    self.close(position);
                }
            }
            "function_call" => {
                let open = position.map(|position| &self.open[position]);
                let streamed_arguments =
                    open.and_then(|open| match &self.message.content[open.content_index] {
                        Block::ToolCall(call) => Some(call.arguments.clone()),
                        _ => None,
                    });
                let arguments = match (open, item.get("arguments").and_then(Value::as_str)) {
                    (Some(open), _) if open.arguments_done && open.partial.is_none() => {
                        streamed_arguments.unwrap_or_default()
                    }
                    (_, Some(raw)) if !raw.is_empty() => parse_tool_call_arguments(raw),
                    (Some(open), _) => {
                        parse_tool_call_arguments(open.partial.as_deref().unwrap_or(""))
                    }
                    (None, _) => Map::new(),
                };
                let call = ToolCall {
                    id: encode_tool_call_id(
                        item.get("call_id").and_then(Value::as_str).unwrap_or(""),
                        item.get("id").and_then(Value::as_str),
                    ),
                    name: item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    arguments,
                    thought_signature: None,
                };
                let index = match position {
                    Some(position) => {
                        let index = self.open[position].content_index;
                        self.message.content[index] = Block::ToolCall(call.clone());
                        self.close(position);
                        index
                    }
                    None => {
                        self.message.content.push(Block::ToolCall(call.clone()));
                        self.message.content.len() - 1
                    }
                };
                out.push(Event::ToolCallEnd {
                    index,
                    tool_call: call,
                });
            }
            _ => {}
        }
    }

    /// Calls whose `output_item.done` never came get their streamed arguments.
    fn finalize_pending_tool_calls(&mut self) {
        for open in &self.open {
            if open.kind != ItemKind::FunctionCall || open.arguments_done {
                continue;
            }
            if let (Some(partial), Block::ToolCall(call)) = (
                open.partial.as_deref(),
                &mut self.message.content[open.content_index],
            ) && !partial.is_empty()
            {
                call.arguments = parse_tool_call_arguments(partial);
            }
        }
    }

    fn incomplete_tool_calls_complete(&self) -> bool {
        let mut any = false;
        for (index, block) in self.message.content.iter().enumerate() {
            if !matches!(block, Block::ToolCall(_)) {
                continue;
            }
            any = true;
            if let Some(open) = self.open.iter().find(|open| open.content_index == index) {
                if open.arguments_done {
                    continue;
                }
                match &open.partial {
                    Some(partial) if serde_json::from_str::<Value>(partial).is_ok() => {}
                    _ => return false,
                }
            }
        }
        any
    }

    fn terminal(&mut self, event: &Value) -> Result<(), Failure> {
        self.saw_terminal = true;
        let response = event.get("response").cloned().unwrap_or(Value::Null);
        let status = response.get("status").and_then(Value::as_str);
        let incomplete_reason = response
            .pointer("/incomplete_details/reason")
            .and_then(Value::as_str);
        let promote_incomplete = status == Some("incomplete")
            && incomplete_reason == Some("max_output_tokens")
            && self.incomplete_tool_calls_complete();
        self.finalize_pending_tool_calls();
        if let Some(id) = response.get("id").and_then(Value::as_str) {
            self.message.response_id = Some(id.to_owned());
        }
        if let Some(usage) = response.get("usage").filter(|usage| usage.is_object()) {
            self.message.usage = responses_usage(usage);
            calculate_usage_cost(
                &self.model.cost,
                &mut self.message.usage,
                Some(self.started_ms),
            );
            apply_provider_reported_cost(&self.model, &mut self.message.usage, usage);
        }
        self.message.stop_reason = match status {
            Some("incomplete") => StopReason::Length,
            Some("failed" | "cancelled") => StopReason::Error,
            _ => StopReason::Stop,
        };
        if let Some(error) =
            super::openai_completions::native_finish_error(response.get("native_finish_reason"))
        {
            let message = match response.get("id").and_then(Value::as_str) {
                Some(id) => format!("{error}; response ID: {id}"),
                None => error,
            };
            return Err(Failure::new(message));
        }
        if matches!(status, Some("failed" | "cancelled")) {
            return Err(self.event_failure(event));
        }
        if status == Some("incomplete") && incomplete_reason == Some("content_filter") {
            return Err(Failure::new("incomplete: content_filter"));
        }
        if self.message.has_tool_call()
            && (self.message.stop_reason == StopReason::Stop
                || (promote_incomplete && self.message.stop_reason == StopReason::Length))
        {
            self.message.stop_reason = StopReason::ToolUse;
        }
        Ok(())
    }

    fn event_failure(&mut self, event: &Value) -> Failure {
        if self.dialect == Dialect::Codex {
            return Failure::new(codex_failure_message(event));
        }
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "error" {
            let error = event
                .get("error")
                .filter(|error| error.is_object())
                .unwrap_or(event);
            let code = scalar_text(error.get("code")).unwrap_or_else(|| "unknown".into());
            let message = scalar_text(error.get("message")).unwrap_or_else(|| "no message".into());
            return Failure::new(format!("Error Code {code}: {message}"));
        }
        let response = event.get("response").cloned().unwrap_or(Value::Null);
        if kind == "response.failed"
            && let Some(usage) = response.get("usage").filter(|usage| usage.is_object())
        {
            self.message.usage = responses_usage(usage);
        }
        let error = response
            .get("error")
            .filter(|error| error.is_object())
            .or_else(|| {
                response
                    .pointer("/status_details/error")
                    .filter(|e| e.is_object())
            });
        let details = response.get("incomplete_details").filter(|d| d.is_object());
        let message = if let Some(error) = error {
            let code = scalar_text(error.get("code"))
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| "unknown".into());
            let message = scalar_text(error.get("message"))
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "no message".into());
            format!("{code}: {message}")
        } else if let Some(reason) = details
            .and_then(|d| d.get("reason"))
            .and_then(Value::as_str)
        {
            format!("incomplete: {reason}")
        } else if let Some(reason) = response
            .pointer("/status_details/reason")
            .and_then(Value::as_str)
            .filter(|reason| !reason.is_empty() && kind != "response.failed")
        {
            format!("status_details: {reason}")
        } else {
            "Unknown error (no error details in response)".into()
        };
        Failure::new(message)
    }
}

fn scalar_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn message_parts(item: &mut Map<String, Value>) -> &mut Vec<Value> {
    let content = item
        .entry("content")
        .or_insert_with(|| Value::Array(Vec::new()));
    if !content.is_array() {
        *content = Value::Array(Vec::new());
    }
    content.as_array_mut().expect("content is an array")
}

/// omp `finalizeMessageText`: non-empty terminal content wins.
fn final_message_text(item: &Map<String, Value>, streamed: &str) -> String {
    match item.get("content").and_then(Value::as_array) {
        Some(parts) if !parts.is_empty() => parts
            .iter()
            .map(|part| {
                if part.get("type").and_then(Value::as_str) == Some("output_text") {
                    part.get("text").and_then(Value::as_str).unwrap_or("")
                } else {
                    part.get("refusal").and_then(Value::as_str).unwrap_or("")
                }
            })
            .collect(),
        _ => streamed.to_owned(),
    }
}

/// omp `finalizeReasoningThinking`: the summary, else the reasoning text,
/// else what streamed.
fn final_reasoning_text(item: &Map<String, Value>, streamed: &str) -> String {
    let summary: Vec<&str> = item
        .get("summary")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .map(|part| part.get("text").and_then(Value::as_str).unwrap_or(""))
                .collect()
        })
        .unwrap_or_default();
    let summary = summary.join("\n\n");
    if !summary.is_empty() {
        return summary;
    }
    let content = item
        .get("content")
        .and_then(Value::as_array)
        .and_then(|parts| parts.first())
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("reasoning_text"))
        .and_then(|part| part.get("text").and_then(Value::as_str))
        .unwrap_or("");
    if !content.is_empty() {
        content.to_owned()
    } else {
        streamed.to_owned()
    }
}

/// omp `createCodexProviderStreamError` wording.
pub(crate) fn codex_failure_message(event: &Value) -> String {
    let kind = event.get("type").and_then(Value::as_str);
    let error = event
        .get("error")
        .filter(|error| error.is_object())
        .or_else(|| {
            event
                .pointer("/response/error")
                .filter(|error| error.is_object())
        });
    let message = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .or_else(|| event.get("message").and_then(Value::as_str))
        .or_else(|| event.pointer("/response/message").and_then(Value::as_str));
    let code = error
        .and_then(|error| error.get("code").or_else(|| error.get("type")))
        .and_then(Value::as_str)
        .or_else(|| event.get("code").and_then(Value::as_str));
    let status = event
        .pointer("/response/status")
        .or_else(|| event.get("status"))
        .and_then(|status| {
            status
                .as_str()
                .map(str::to_owned)
                .or_else(|| status.as_u64().map(|s| s.to_string()))
        });
    let mut meta = Vec::new();
    if let Some(code) = code.filter(|code| !code.is_empty()) {
        meta.push(format!("code={code}"));
    }
    if let Some(status) = status.filter(|status| !status.is_empty()) {
        meta.push(format!("status={status}"));
    }
    // The answer's headers, and the server's clock with them, are gone by now.
    let wait = error.and_then(|error| super::openai_codex::reset_wait_ms(error, &HeaderMap::new()));
    let detail = match message.filter(|message| !message.is_empty()) {
        Some(message) => {
            let meta = if meta.is_empty() {
                String::new()
            } else {
                format!(" ({})", meta.join(", "))
            };
            format!("Codex response failed: {message}{meta}")
        }
        None if !meta.is_empty() => format!("Codex response failed ({})", meta.join(", ")),
        None => {
            let raw = event.to_string();
            let raw = if raw.chars().count() <= 800 {
                raw
            } else {
                let head: String = raw.chars().take(800).collect();
                format!("{head}…[truncated {}]", raw.chars().count() - 800)
            };
            format!("Codex response failed: {raw}")
        }
    };
    let detail = if kind == Some("error") {
        detail.replacen("response failed", "error event", 1)
    } else {
        detail
    };
    match wait {
        Some(ms) => crate::retry::with_retry_after(detail, ms),
        None => detail,
    }
}

impl Decoder for Stream {
    fn frame(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<bool, Failure> {
        let Ok(event) = serde_json::from_str::<Value>(&frame.data) else {
            return Ok(false);
        };
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .or(frame.event.as_deref())
            .unwrap_or("")
            .to_owned();
        match kind.as_str() {
            "response.created" => {
                if self.dialect == Dialect::Responses {
                    self.message.response_id = event
                        .pointer("/response/id")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
            }
            "response.output_item.added" => self.added(&event, out),
            "response.reasoning_summary_part.added" => {
                if let (Some(position), Some(part)) = (self.lookup(&event), event.get("part")) {
                    let open = &mut self.open[position];
                    if open.kind == ItemKind::Reasoning {
                        let mut part = part.clone();
                        if !part.get("text").is_some_and(Value::is_string) {
                            part["text"] = json!("");
                        }
                        Self::summary_parts(&mut open.item).push(part);
                    }
                }
            }
            "response.reasoning_summary_text.delta" => self.summary_delta(&event, out),
            "response.reasoning_summary_text.done" => {
                if self.dialect == Dialect::Responses {
                    self.summary_text_done(&event, out);
                }
            }
            "response.reasoning_summary_part.done" => self.summary_part_done(&event, out),
            "response.reasoning_text.delta" => self.reasoning_text_delta(&event, out),
            "response.content_part.added" => self.content_part_added(&event),
            "response.output_text.delta" => self.text_delta(&event, "output_text", out),
            "response.refusal.delta" => self.text_delta(&event, "refusal", out),
            "response.output_text.done" => {
                if self.dialect == Dialect::Responses {
                    self.text_done(&event, "output_text", out);
                }
            }
            "response.refusal.done" => {
                if self.dialect == Dialect::Responses {
                    self.text_done(&event, "refusal", out);
                }
            }
            "response.function_call_arguments.delta" => self.arguments_delta(&event, out),
            "response.function_call_arguments.done" => self.arguments_done(&event),
            "response.output_item.done" => self.item_done(&event, out),
            "response.completed" | "response.incomplete" | "response.done" => {
                self.terminal(&event)?;
                return Ok(true);
            }
            "error" | "response.failed" => return Err(self.event_failure(&event)),
            _ => {}
        }
        Ok(false)
    }

    fn end(&mut self, _out: &mut Vec<Event>) -> Result<(), Failure> {
        if !self.saw_terminal {
            return Err(Failure::new(match self.dialect {
                Dialect::Responses => {
                    "OpenAI responses stream closed before a terminal response event was received"
                }
                Dialect::Codex => "Codex stream ended before terminal completion event",
            }));
        }
        Ok(())
    }

    fn message(&mut self) -> &mut AssistantMessage {
        &mut self.message
    }
}
