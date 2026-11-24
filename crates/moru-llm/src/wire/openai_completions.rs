//! OpenAI chat completions and its OpenRouter flavour, ported from omp
//! `providers/openai-completions.ts` (request building, chunk decoding) with
//! the policy in [`super::openai_compat`].
//!
//! Not ported: leaked-markup healing (`<think>` / DSML text in `content`),
//! LiteLLM `thinking_blocks`, Mistral content-part reasoning, Gemini thought
//! signatures behind OpenAI-compatible hosts, and omp's retry ladders for
//! strict-tool and reasoning-effort rejections.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::openai_compat::{
    self, ChoiceFacts, OPENAI_MAX_OUTPUT_TOKENS, OpenAiCompat, Policy, apply_chat_reasoning,
    resolve_policy,
};
use super::{Decoder, Prepared, WireRequest, schema, trim_base};
use crate::catalog::Model;
use crate::cost::calculate_usage_cost;
use crate::event::Event;
use crate::http::{Failure, Frame};
use crate::json::parse_tool_call_arguments;
use crate::retry::Flag;
use crate::types::{
    AssistantMessage, Block, Message, Part, StopReason, ToolCall, ToolChoice, Usage, UserContent,
};

const NON_VISION_IMAGE_PLACEHOLDER: &str = "(image omitted: model does not support images)";
const REASONING_FIELDS: [&str; 3] = ["reasoning_content", "reasoning", "reasoning_text"];

pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    let model = &prepared.model;
    let request = prepared.request;
    let base = OpenAiCompat::of(model);
    let effort = prepared.openai_effort(&base.reasoning_effort_map);
    let has_tools = request
        .tools
        .as_ref()
        .is_some_and(|tools| !tools.is_empty());
    let initial = resolve_policy(
        model,
        &base,
        effort,
        prepared.disable_reasoning,
        ChoiceFacts::of(request.tool_choice.as_ref()),
        has_tools,
    );
    let compat = &initial.compat;

    let mut params = Map::new();
    params.insert("model".into(), json!(openai_compat::wire_model_id(model)));
    params.insert("messages".into(), json!([]));
    params.insert("stream".into(), json!(true));
    if compat.supports_usage_in_streaming {
        params.insert("stream_options".into(), json!({"include_usage": true}));
    }
    if compat.supports_store {
        params.insert("store".into(), json!(false));
    }
    if compat.supports_sampling_params {
        if let Some(temperature) = request.temperature {
            params.insert("temperature".into(), json!(temperature));
        }
        if let Some(top_p) = request.top_p {
            params.insert("top_p".into(), json!(top_p));
        }
    }

    let mut tools: Option<Vec<Value>> = None;
    if let Some(declared) = request.tools.as_ref().filter(|tools| !tools.is_empty()) {
        tools = Some(convert_tools(declared, compat));
    } else if request.tools.is_none() && super::has_tool_history(&prepared.messages) {
        // LiteLLM-fronted Anthropic needs `tools` whenever history holds tool
        // calls, even on a turn that offers none.
        tools = Some(Vec::new());
    }

    let mut choice = request
        .tool_choice
        .as_ref()
        .filter(|_| compat.supports_tool_choice)
        .map(wire_tool_choice);
    let forced_name = forced_tool_name(choice.as_ref());
    let offers = |tools: &Option<Vec<Value>>, name: &str| {
        tools.as_ref().is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool["function"]["name"].as_str() == Some(name))
        })
    };
    if choice.as_ref().is_some_and(Value::is_object) && !compat.supports_named_tool_choice {
        if let Some(name) = &forced_name
            && offers(&tools, name)
            && let Some(list) = tools.as_mut()
        {
            list.retain(|tool| tool["function"]["name"].as_str() == Some(name));
        }
        choice = Some(json!("required"));
    }
    if ChoiceFacts::of_wire(choice.as_ref()).forced && !compat.supports_forced_tool_choice {
        choice = Some(json!("auto"));
    }
    let tools_empty = tools.as_ref().is_none_or(Vec::is_empty);
    if tools_empty
        && choice
            .as_ref()
            .is_some_and(|choice| choice == "none" || ChoiceFacts::of_wire(Some(choice)).forced)
    {
        choice = None;
    }
    if forced_name
        .as_ref()
        .is_some_and(|name| !offers(&tools, name))
    {
        choice = None;
    }
    if openai_compat::drop_auto_choice_for_reasoning(
        model,
        compat,
        choice.as_ref(),
        effort,
        prepared.disable_reasoning,
    ) {
        choice = None;
    }

    let has_wire_tools = tools.as_ref().is_some_and(|tools| !tools.is_empty());
    let policy = resolve_policy(
        model,
        &base,
        effort,
        prepared.disable_reasoning,
        ChoiceFacts::of_wire(choice.as_ref()),
        has_wire_tools,
    );
    let compat = &policy.compat;
    let mut messages = convert_messages(prepared, &policy);
    if compat.cache_control_format.as_deref() == Some("anthropic") {
        add_anthropic_cache_control(&mut messages);
    }
    params.insert("messages".into(), Value::Array(messages));
    if let Some(tools) = tools {
        params.insert("tools".into(), Value::Array(tools));
    }
    if let Some(choice) = choice {
        params.insert("tool_choice".into(), choice);
    }

    let clamp = (model.provider == "cline-pass"
        || (compat.thinking_format == "zai" && compat.zai_reasoning_effort_dialect)
        || compat.clamp_output_to_model_max)
        .then(|| model.max_tokens.unwrap_or(OPENAI_MAX_OUTPUT_TOKENS));
    if let Some(value) = openai_compat::output_tokens(
        model,
        prepared.max_tokens,
        prepared.max_tokens_explicit,
        compat.is_open_router_host,
        compat.always_send_max_tokens,
        clamp,
    ) {
        let field = if compat.max_tokens_field == "max_tokens" {
            "max_tokens"
        } else {
            "max_completion_tokens"
        };
        params.insert(field.into(), json!(value));
    }
    if compat.thinking_format == "zai"
        && compat.zai_reasoning_effort_dialect
        && compat.supports_reasoning_effort
        && has_wire_tools
    {
        params.insert("tool_stream".into(), json!(true));
    }
    apply_chat_reasoning(&mut params, &policy);
    if compat.is_open_router_host
        && let Some(routing) = &compat.open_router_routing
    {
        params.insert("provider".into(), routing.clone());
    }
    openai_compat::apply_extra_body(
        &mut params,
        compat.extra_body.as_ref(),
        compat.drop_thinking_when_reasoning_effort,
    );
    if model.compat_bool("supportsPromptCacheKey") {
        params.insert("prompt_cache_key".into(), json!(prepared.session_id));
    }

    let mut wire = WireRequest {
        url: format!("{}/chat/completions", trim_base(&model.base_url)),
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("accept".into(), "text/event-stream".into()),
        ],
        body: Value::Object(params),
    };
    if let Some(key) = prepared.api_key.as_deref().filter(|key| !key.is_empty()) {
        wire.header("authorization", format!("Bearer {key}"));
    }
    Ok(wire)
}

fn wire_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => json!("auto"),
        ToolChoice::None => json!("none"),
        ToolChoice::Required => json!("required"),
        ToolChoice::Tool(name) => json!({"type": "function", "function": {"name": name}}),
    }
}

fn forced_tool_name(choice: Option<&Value>) -> Option<String> {
    choice?
        .get("function")?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

fn convert_tools(tools: &[crate::types::Tool], compat: &OpenAiCompat) -> Vec<Value> {
    let strict_mode = compat.tool_strict_mode.as_deref().unwrap_or("mixed");
    let adapted: Vec<(Option<Value>, &crate::types::Tool)> = tools
        .iter()
        .map(|tool| {
            let wants_strict = compat.supports_strict_mode && tool.strict != Some(false);
            (
                wants_strict
                    .then(|| schema::strict(&tool.parameters))
                    .flatten(),
                tool,
            )
        })
        .collect();
    let mode = match strict_mode {
        "none" => "none",
        "all_strict" if adapted.iter().all(|(strict, _)| strict.is_some()) => "all_strict",
        "all_strict" => "none",
        _ => "mixed",
    };
    adapted
        .into_iter()
        .map(|(strict, tool)| {
            let include_strict = mode != "none" && strict.is_some();
            let explicit_false = !include_strict
                && tool.strict == Some(false)
                && mode == "mixed"
                && compat.supports_strict_mode;
            let mut function = Map::new();
            function.insert("name".into(), json!(tool.name));
            function.insert("description".into(), json!(tool.description));
            function.insert(
                "parameters".into(),
                if include_strict {
                    strict.expect("checked")
                } else {
                    tool.parameters.clone()
                },
            );
            if include_strict {
                function.insert("strict".into(), json!(true));
            } else if explicit_false {
                function.insert("strict".into(), json!(false));
            }
            json!({"type": "function", "function": function})
        })
        .collect()
}

fn image_url(data: &str, mime_type: &str) -> Value {
    json!({"type": "image_url", "image_url": {"url": format!("data:{mime_type};base64,{data}")}})
}

fn convert_messages(prepared: &Prepared<'_>, policy: &Policy) -> Vec<Value> {
    let model = &prepared.model;
    let compat = &policy.compat;
    let supports_images = model.accepts_images();
    let mut out = Vec::new();
    let system: Vec<&str> = prepared
        .request
        .system
        .iter()
        .map(String::as_str)
        .filter(|prompt| !prompt.trim().is_empty())
        .collect();
    if !system.is_empty() {
        let role = policy.system_role;
        if compat.supports_multiple_system_messages {
            out.extend(
                system
                    .iter()
                    .map(|prompt| json!({"role": role, "content": prompt})),
            );
        } else {
            out.push(json!({"role": role, "content": system.join("\n\n")}));
        }
    }
    let mut last_was_tool_result = false;
    let messages = &prepared.messages;
    let mut index = 0;
    while index < messages.len() {
        let message = &messages[index];
        if compat.requires_assistant_after_tool_result
            && last_was_tool_result
            && matches!(message, Message::User(_))
        {
            out.push(json!({"role": "assistant", "content": "I have processed the tool results."}));
        }
        match message {
            Message::User(UserContent::Text(text)) => {
                if !text.trim().is_empty() {
                    out.push(json!({"role": "user", "content": text}));
                }
                last_was_tool_result = false;
            }
            Message::User(UserContent::Parts(parts)) => {
                let mut content = Vec::new();
                let mut omitted = false;
                for part in parts {
                    match part {
                        Part::Text(text) if !text.trim().is_empty() => {
                            content.push(json!({"type": "text", "text": text}));
                        }
                        Part::Text(_) => {}
                        Part::Image { data, mime_type } if supports_images => {
                            content.push(image_url(data, mime_type));
                        }
                        Part::Image { .. } => omitted = true,
                    }
                }
                if omitted {
                    content.push(json!({"type": "text", "text": NON_VISION_IMAGE_PLACEHOLDER}));
                }
                if !content.is_empty() {
                    out.push(json!({"role": "user", "content": content}));
                }
                last_was_tool_result = false;
            }
            Message::Assistant(turn) => {
                if let Some(message) = convert_assistant(turn, model, compat) {
                    out.push(message);
                }
                last_was_tool_result = false;
            }
            Message::ToolResult(_) => {
                let mut images = Vec::new();
                while let Some(Message::ToolResult(result)) = messages.get(index) {
                    let text: Vec<&str> = result
                        .content
                        .iter()
                        .filter_map(|part| match part {
                            Part::Text(text) => Some(text.as_str()),
                            Part::Image { .. } => None,
                        })
                        .collect();
                    let text = text.join("\n");
                    let has_images = result
                        .content
                        .iter()
                        .any(|part| matches!(part, Part::Image { .. }));
                    let content = if has_images && !supports_images {
                        if text.is_empty() {
                            NON_VISION_IMAGE_PLACEHOLDER.to_owned()
                        } else {
                            format!("{text}\n{NON_VISION_IMAGE_PLACEHOLDER}")
                        }
                    } else if !text.is_empty() {
                        text
                    } else if has_images {
                        "(see attached image)".to_owned()
                    } else {
                        String::new()
                    };
                    let mut tool = Map::new();
                    tool.insert("role".into(), json!("tool"));
                    tool.insert("content".into(), json!(content));
                    tool.insert(
                        "tool_call_id".into(),
                        json!(tool_call_id(&result.tool_call_id, compat)),
                    );
                    if compat.requires_tool_result_name {
                        tool.insert("name".into(), json!(result.tool_name));
                    }
                    out.push(Value::Object(tool));
                    if has_images && supports_images {
                        for part in &result.content {
                            if let Part::Image { data, mime_type } = part {
                                images.push(image_url(data, mime_type));
                            }
                        }
                    }
                    index += 1;
                }
                if images.is_empty() {
                    last_was_tool_result = true;
                } else {
                    if compat.requires_assistant_after_tool_result {
                        out.push(json!({"role": "assistant", "content": "I have processed the tool results."}));
                    }
                    let mut content = vec![
                        json!({"type": "text", "text": "Attached image(s) from tool result:"}),
                    ];
                    content.extend(images);
                    out.push(json!({"role": "user", "content": content}));
                    last_was_tool_result = false;
                }
                continue;
            }
        }
        index += 1;
    }
    out
}

/// Mistral accepts only 9 alphanumeric characters as a tool-call id.
fn tool_call_id(id: &str, compat: &OpenAiCompat) -> String {
    if !compat.requires_mistral_tool_ids {
        return id.to_owned();
    }
    let alnum: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
    if alnum.len() == 9 {
        return alnum;
    }
    let hash = alnum.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}{alnum}")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(9)
        .collect()
}

fn convert_assistant(
    turn: &AssistantMessage,
    model: &Model,
    compat: &OpenAiCompat,
) -> Option<Value> {
    let mut message = Map::new();
    message.insert("role".into(), json!("assistant"));
    let text: String = turn
        .content
        .iter()
        .filter_map(|block| match block {
            Block::Text { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let thinking: Vec<(&str, Option<&str>)> = turn
        .content
        .iter()
        .filter_map(|block| match block {
            Block::Thinking {
                thinking,
                signature,
            } if !thinking.trim().is_empty() => Some((thinking.as_str(), signature.as_deref())),
            _ => None,
        })
        .collect();
    let joined_thinking = || {
        thinking
            .iter()
            .map(|(text, _)| *text)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let configured_field = compat
        .reasoning_content_field
        .clone()
        .unwrap_or_else(|| "reasoning_content".into());
    let streamed_field = thinking
        .first()
        .and_then(|(_, signature)| signature_reasoning_field(*signature));
    if !thinking.is_empty() {
        if compat.requires_reasoning_content_for_tool_calls {
            let field = match streamed_field {
                Some(_) if !compat.allows_synthetic_reasoning_content_for_tool_calls => {
                    Some(configured_field.clone())
                }
                other => other.map(str::to_owned),
            };
            if let Some(field) = field {
                message.insert(field, json!(joined_thinking()));
            }
        } else if compat.thinking_format == "zai" && model.reasoning {
            message.insert(configured_field.clone(), json!(joined_thinking()));
        } else if compat.replay_reasoning_content {
            let field = streamed_field
                .map(str::to_owned)
                .unwrap_or_else(|| configured_field.clone());
            message.insert(field, json!(joined_thinking()));
        }
    }
    let has_reasoning = |message: &Map<String, Value>| {
        REASONING_FIELDS
            .iter()
            .any(|field| message.contains_key(*field))
    };
    let calls: Vec<&ToolCall> = turn.tool_calls().collect();
    let needs_reasoning =
        compat.requires_reasoning_content_for_all_assistant_turns || !calls.is_empty();
    if needs_reasoning
        && !has_reasoning(&message)
        && compat.requires_reasoning_content_for_tool_calls
        && !compat.allows_synthetic_reasoning_content_for_tool_calls
    {
        message.insert(configured_field.clone(), json!(""));
    }
    let synthetic_ok = compat.requires_reasoning_content_for_tool_calls
        && compat.allows_synthetic_reasoning_content_for_tool_calls
        && matches!(
            compat.thinking_format.as_str(),
            "openai" | "openrouter" | "zai"
        );
    if !calls.is_empty() && synthetic_ok && !has_reasoning(&message) {
        message.insert(configured_field, json!("."));
    }
    let reasoning_present = has_reasoning(&message);
    if !calls.is_empty() {
        let wire_calls: Vec<Value> = calls
            .iter()
            .map(|call| {
                json!({
                    "id": tool_call_id(&call.id, compat),
                    "type": "function",
                    "function": {
                        "name": call.name,
                        "arguments": Value::Object(call.arguments.clone()).to_string(),
                    },
                })
            })
            .collect();
        message.insert("tool_calls".into(), Value::Array(wire_calls));
    }
    let details: Vec<Value> = turn
        .content
        .iter()
        .filter_map(|block| match block {
            Block::Thinking {
                signature: Some(signature),
                ..
            } => stored_reasoning_details(signature),
            _ => None,
        })
        .flatten()
        .collect();
    if !details.is_empty() {
        message.insert("reasoning_details".into(), Value::Array(details));
    }
    let has_text = !text.is_empty();
    if has_text {
        message.insert("content".into(), json!(text));
    } else if reasoning_present || !calls.is_empty() {
        message.insert("content".into(), json!(""));
    } else {
        message.insert("content".into(), Value::Null);
    }
    if !has_text && !calls.is_empty() && compat.requires_assistant_content_for_tool_calls {
        message.insert("content".into(), json!("."));
    }
    if !has_text && calls.is_empty() && !reasoning_present {
        return None;
    }
    // Keep omp's field order: role, content, reasoning, tool_calls.
    let mut ordered = Map::new();
    for key in ["role", "content"] {
        if let Some(value) = message.remove(key) {
            ordered.insert(key.into(), value);
        }
    }
    ordered.extend(message);
    Some(Value::Object(ordered))
}

/// The reasoning field name a streamed thinking block came from, when its
/// signature is one (or a stored `reasoning_details` envelope naming one).
fn signature_reasoning_field(signature: Option<&str>) -> Option<&'static str> {
    let signature = signature?;
    if let Some(field) = REASONING_FIELDS.iter().find(|field| **field == signature) {
        return Some(field);
    }
    let stored: Value = serde_json::from_str(signature).ok()?;
    let field = stored.get("field")?.as_str()?;
    REASONING_FIELDS
        .iter()
        .copied()
        .find(|known| *known == field)
}

fn stored_reasoning_details(signature: &str) -> Option<Vec<Value>> {
    let stored: Value = serde_json::from_str(signature).ok()?;
    stored.get("reasoningDetails")?.as_array().cloned()
}

/// omp `maybeAddAnthropicCacheControl`: one breakpoint on the last text.
fn add_anthropic_cache_control(messages: &mut [Value]) {
    for message in messages.iter_mut().rev() {
        let role = message["role"].as_str().unwrap_or("");
        if !matches!(role, "user" | "assistant" | "developer" | "tool") {
            continue;
        }
        match message.get_mut("content") {
            Some(Value::String(text)) => {
                if text.trim().is_empty() {
                    continue;
                }
                let text = std::mem::take(text);
                message["content"] =
                    json!([{"type": "text", "text": text, "cache_control": {"type": "ephemeral"}}]);
                return;
            }
            Some(Value::Array(parts)) => {
                for part in parts.iter_mut().rev() {
                    if part["type"] == "text"
                        && part["text"]
                            .as_str()
                            .is_some_and(|text| !text.trim().is_empty())
                    {
                        part["cache_control"] = json!({"type": "ephemeral"});
                        return;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Token accounting for one usage payload (omp `parseChunkUsage` and
/// `calculateOpenAIUsageAccounting`), priced, with OpenRouter's own figure
/// when it reports one.
pub(crate) fn parse_usage(raw: &Value, model: &Model, started_ms: i64) -> Usage {
    let number = |value: Option<&Value>| value.and_then(Value::as_f64);
    let prompt_details = raw.get("prompt_tokens_details").filter(|v| v.is_object());
    let completion_details = raw
        .get("completion_tokens_details")
        .filter(|v| v.is_object());
    let cached_candidates = [
        number(raw.get("cached_tokens")),
        number(raw.get("prompt_cache_hit_tokens")),
        number(prompt_details.and_then(|d| d.get("cached_tokens"))),
        number(raw.get("cachedContentTokenCount")),
    ];
    let cached = cached_candidates
        .iter()
        .flatten()
        .copied()
        .find(|value| *value > 0.0)
        .unwrap_or(0.0) as u64;
    let accounting = UsageAccounting {
        prompt: number(raw.get("prompt_tokens")).unwrap_or(0.0) as u64,
        output: number(raw.get("completion_tokens")).unwrap_or(0.0) as u64,
        cached,
        reasoning: number(completion_details.and_then(|d| d.get("reasoning_tokens"))).unwrap_or(0.0)
            as u64,
        cache_write_openrouter: number(prompt_details.and_then(|d| d.get("cache_write_tokens")))
            .map(|v| v as u64),
        cache_write_deepseek: number(raw.get("prompt_cache_miss_tokens")).map(|v| v as u64),
        deepseek_hit_and_miss: raw
            .get("prompt_cache_hit_tokens")
            .is_some_and(Value::is_number)
            && raw
                .get("prompt_cache_miss_tokens")
                .is_some_and(Value::is_number),
    };
    let mut usage = accounting.usage();
    calculate_usage_cost(&model.cost, &mut usage, Some(started_ms));
    apply_provider_reported_cost(model, &mut usage, raw);
    usage
}

/// omp `calculateOpenAIUsageAccounting`.
pub(crate) struct UsageAccounting {
    pub prompt: u64,
    pub output: u64,
    pub cached: u64,
    pub reasoning: u64,
    pub cache_write_openrouter: Option<u64>,
    pub cache_write_deepseek: Option<u64>,
    pub deepseek_hit_and_miss: bool,
}

impl UsageAccounting {
    pub fn usage(&self) -> Usage {
        let cache_write = self
            .cache_write_openrouter
            .or(self.cache_write_deepseek)
            .unwrap_or(0);
        let deepseek = self.deepseek_hit_and_miss
            && self.cache_write_openrouter.is_none()
            && self.cache_write_deepseek.unwrap_or(0) > 0;
        let input = if deepseek {
            self.prompt.saturating_sub(self.cached)
        } else {
            self.prompt
                .saturating_sub(self.cached)
                .saturating_sub(cache_write)
        };
        let cache_write = if deepseek { 0 } else { cache_write };
        Usage {
            input,
            output: self.output,
            cache_read: self.cached,
            cache_write,
            total_tokens: input + self.output + self.cached + cache_write,
            reasoning_tokens: (self.reasoning > 0).then_some(self.reasoning),
            ..Usage::default()
        }
    }
}

/// OpenRouter (and ClinePass) report what the turn actually cost; scale the
/// catalog estimate to it.
pub(crate) fn apply_provider_reported_cost(model: &Model, usage: &mut Usage, raw: &Value) {
    if model.provider != "openrouter" && model.provider != "cline-pass" {
        return;
    }
    let mut reported = raw.get("cost").and_then(Value::as_f64);
    if raw.get("is_byok") == Some(&Value::Bool(true))
        && let Some(upstream) = raw
            .pointer("/cost_details/upstream_inference_cost")
            .and_then(Value::as_f64)
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
    {
        let credits = reported
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
            .unwrap_or(0.0);
        reported = Some(credits + upstream);
    }
    let Some(reported) = reported.filter(|cost| cost.is_finite() && *cost >= 0.0) else {
        return;
    };
    let estimated = usage.cost.total;
    if estimated.is_finite() && estimated > 0.0 {
        let scale = reported / estimated;
        usage.cost.input *= scale;
        usage.cost.output *= scale;
        usage.cost.cache_read *= scale;
        usage.cost.cache_write *= scale;
    } else {
        usage.cost.input = reported;
        usage.cost.output = 0.0;
        usage.cost.cache_read = 0.0;
        usage.cost.cache_write = 0.0;
    }
    usage.cost.total = reported;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Current {
    Text(usize),
    Thinking(usize),
    Tool(usize),
}

struct PendingCall {
    content_index: usize,
    id: String,
    name: String,
    partial: String,
    stream_index: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReasoningSource {
    Field,
    Details,
}

pub(crate) struct Stream {
    model: Model,
    started_ms: i64,
    message: AssistantMessage,
    compat: OpenAiCompat,
    current: Option<Current>,
    pending: Vec<PendingCall>,
    unkeyed: Vec<Option<usize>>,
    finished: bool,
    saw_done: bool,
    saw_usage: bool,
    await_trailing_usage: bool,
    native_finish_error: Option<String>,
    repetition_stop: Option<String>,
    last_cumulative: HashMap<String, String>,
    reasoning_source: Option<ReasoningSource>,
    mirrored_field: Option<String>,
    reasoning_details: Vec<Value>,
    deepseek_buffer: String,
}

impl Stream {
    pub fn new(model: Model, started_ms: i64) -> Self {
        let compat = OpenAiCompat::of(&model);
        Stream {
            message: AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id),
            model,
            started_ms,
            compat,
            current: None,
            pending: Vec::new(),
            unkeyed: Vec::new(),
            finished: false,
            saw_done: false,
            saw_usage: false,
            await_trailing_usage: false,
            native_finish_error: None,
            repetition_stop: None,
            last_cumulative: HashMap::new(),
            reasoning_source: None,
            mirrored_field: None,
            reasoning_details: Vec::new(),
            deepseek_buffer: String::new(),
        }
    }

    fn finish_tool(&mut self, content_index: usize, out: &mut Vec<Event>) {
        let Some(position) = self
            .pending
            .iter()
            .position(|call| call.content_index == content_index)
        else {
            return;
        };
        let call = self.pending.remove(position);
        for slot in &mut self.unkeyed {
            if *slot == Some(content_index) {
                *slot = None;
            }
        }
        let tool_call = ToolCall {
            id: call.id,
            name: call.name,
            arguments: parse_tool_call_arguments(&call.partial),
            thought_signature: None,
        };
        self.message.content[content_index] = Block::ToolCall(tool_call.clone());
        out.push(Event::ToolCallEnd {
            index: content_index,
            tool_call,
        });
    }

    fn finish_pending_tools(&mut self, out: &mut Vec<Event>) {
        let indices: Vec<usize> = self.pending.iter().map(|call| call.content_index).collect();
        for index in indices {
            self.finish_tool(index, out);
        }
    }

    fn finish_current(&mut self, out: &mut Vec<Event>) {
        match self.current {
            Some(Current::Text(index) | Current::Thinking(index)) => {
                super::push_block_end(&self.message, index, out);
            }
            Some(Current::Tool(index)) => self.finish_tool(index, out),
            None => {}
        }
    }

    /// Text and thinking leave tool calls pending: later chunks often carry
    /// only an `index`, and a closed call would be reborn as a phantom.
    fn close_non_tool(&mut self, out: &mut Vec<Event>) {
        if !matches!(self.current, Some(Current::Tool(_))) {
            self.finish_current(out);
        }
    }

    fn append_text(&mut self, text: &str, out: &mut Vec<Event>) {
        if text.is_empty() {
            return;
        }
        let index = match self.current {
            Some(Current::Text(index)) => index,
            _ => {
                self.close_non_tool(out);
                let index = super::push_text_start(&mut self.message, out);
                self.current = Some(Current::Text(index));
                index
            }
        };
        super::append_text(&mut self.message, index, text, out);
    }

    fn append_processed_text(&mut self, text: &str, out: &mut Vec<Event>) {
        if text.is_empty() {
            return;
        }
        if self.compat.strip_deepseek_special_tokens {
            self.deepseek_buffer.push_str(text);
            self.flush_deepseek(false, out);
        } else {
            self.append_text(text, out);
        }
    }

    fn flush_deepseek(&mut self, last: bool, out: &mut Vec<Event>) {
        if self.deepseek_buffer.is_empty() {
            return;
        }
        let flushable = if last {
            std::mem::take(&mut self.deepseek_buffer)
        } else {
            let keep = trailing_partial_deepseek_token(&self.deepseek_buffer).len();
            let split = self.deepseek_buffer.len() - keep;
            let rest = self.deepseek_buffer.split_off(split);
            std::mem::replace(&mut self.deepseek_buffer, rest)
        };
        let stripped = strip_deepseek_special_tokens(&flushable);
        if !stripped.is_empty() && (stripped == flushable || !stripped.trim().is_empty()) {
            self.append_text(&stripped, out);
        }
    }

    fn open_thinking(&mut self, signature: Option<String>, out: &mut Vec<Event>) -> usize {
        self.close_non_tool(out);
        let index = super::push_thinking_start(&mut self.message, signature, out);
        self.current = Some(Current::Thinking(index));
        index
    }

    fn append_thinking(
        &mut self,
        delta: &str,
        signature: Option<&str>,
        cumulative: bool,
        out: &mut Vec<Event>,
    ) {
        if delta.is_empty() {
            return;
        }
        let mut emitted = delta.to_owned();
        if cumulative {
            let key = signature.unwrap_or("").to_owned();
            let last = self.last_cumulative.get(&key).cloned().unwrap_or_default();
            if let Some(rest) = delta.strip_prefix(last.as_str()) {
                emitted = rest.to_owned();
            }
            self.last_cumulative.insert(key, delta.to_owned());
            if emitted.is_empty() {
                return;
            }
        }
        let reuse = match self.current {
            Some(Current::Thinking(index)) => match &self.message.content[index] {
                Block::Thinking {
                    signature: current, ..
                } => signature.is_none() || current.as_deref() == signature,
                _ => false,
            },
            _ => false,
        };
        let index = match (reuse, self.current) {
            (true, Some(Current::Thinking(index))) => index,
            _ => self.open_thinking(signature.map(str::to_owned), out),
        };
        if let (
            Some(signature),
            Block::Thinking {
                signature: slot, ..
            },
        ) = (signature, &mut self.message.content[index])
            && slot.as_deref().is_none_or(str::is_empty)
        {
            *slot = Some(signature.to_owned());
        }
        super::append_thinking(&mut self.message, index, &emitted, out);
    }

    fn apply_usage(&mut self, raw: &Value) {
        self.message.usage = parse_usage(raw, &self.model, self.started_ms);
        self.saw_usage = true;
        let positive_cache = [
            "cached_tokens",
            "prompt_cache_hit_tokens",
            "cachedContentTokenCount",
        ]
        .iter()
        .any(|key| {
            raw.get(*key)
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 0.0)
        }) || raw
            .pointer("/prompt_tokens_details/cached_tokens")
            .and_then(Value::as_f64)
            .is_some_and(|v| v > 0.0);
        self.await_trailing_usage = !positive_cache;
    }

    fn tool_calls(&mut self, calls: &[Value], out: &mut Vec<Event>) {
        for (offset, call) in calls.iter().enumerate() {
            let stream_index = call.get("index").and_then(Value::as_i64);
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let unkeyed_entry = calls.len() > 1 && stream_index.is_none() && id.is_none();
            let mut target = id.and_then(|id| {
                self.pending
                    .iter()
                    .find(|pending| pending.id == id)
                    .map(|pending| pending.content_index)
            });
            let indexed = stream_index.and_then(|wanted| {
                self.pending
                    .iter()
                    .rev()
                    .find(|pending| pending.stream_index == Some(wanted))
            });
            if target.is_none()
                && let Some(indexed) = indexed
                && (id.is_none() || indexed.id.is_empty() || name.is_empty())
            {
                target = Some(indexed.content_index);
            }
            if target.is_none() && unkeyed_entry {
                target = self.unkeyed.get(offset).copied().flatten();
            }
            if target.is_none()
                && !unkeyed_entry
                && let Some(Current::Tool(index)) = self.current
            {
                let current_id = self
                    .pending
                    .iter()
                    .find(|pending| pending.content_index == index)
                    .map(|pending| pending.id.as_str());
                if id.is_none() || current_id == id {
                    target = Some(index);
                }
            }
            let content_index = match target {
                Some(index) => {
                    if self.current != Some(Current::Tool(index)) {
                        self.close_non_tool(out);
                    }
                    self.current = Some(Current::Tool(index));
                    if let Some(pending) =
                        self.pending.iter_mut().find(|p| p.content_index == index)
                        && stream_index.is_some()
                    {
                        pending.stream_index = stream_index;
                    }
                    index
                }
                None => {
                    self.close_non_tool(out);
                    self.message.content.push(Block::ToolCall(ToolCall {
                        id: id.unwrap_or("").to_owned(),
                        name: name.to_owned(),
                        arguments: Map::new(),
                        thought_signature: None,
                    }));
                    let index = self.message.content.len() - 1;
                    self.pending.push(PendingCall {
                        content_index: index,
                        id: id.unwrap_or("").to_owned(),
                        name: name.to_owned(),
                        partial: String::new(),
                        stream_index,
                    });
                    self.current = Some(Current::Tool(index));
                    out.push(Event::ToolCallStart { index });
                    if unkeyed_entry {
                        if self.unkeyed.len() <= offset {
                            self.unkeyed.resize(offset + 1, None);
                        }
                        self.unkeyed[offset] = Some(index);
                    }
                    index
                }
            };
            let pending = self
                .pending
                .iter_mut()
                .find(|pending| pending.content_index == content_index)
                .expect("tool call is pending");
            if let Some(id) = id {
                pending.id = id.to_owned();
            }
            if !name.is_empty() {
                pending.name = name.to_owned();
            }
            let delta = match call.pointer("/function/arguments") {
                Some(Value::String(arguments)) => {
                    pending.partial.push_str(arguments);
                    arguments.clone()
                }
                // MiniMax-compatible hosts send the arguments as an object.
                Some(Value::Object(arguments)) => {
                    pending.partial = Value::Object(arguments.clone()).to_string();
                    String::new()
                }
                _ => String::new(),
            };
            out.push(Event::ToolCallDelta {
                index: content_index,
                delta,
            });
        }
    }

    fn accumulate_detail(&mut self, detail: &Map<String, Value>) {
        let kind = detail.get("type").and_then(Value::as_str);
        let fragment = match kind {
            Some("reasoning.text") => Some("text"),
            Some("reasoning.summary") => Some("summary"),
            _ => None,
        };
        let merges = match (fragment, self.reasoning_details.last()) {
            (Some(_), Some(Value::Object(last))) => {
                last.get("type") == detail.get("type")
                    && last.get("index") == detail.get("index")
                    && !matches!(
                        (detail.get("id"), last.get("id")),
                        (Some(a), Some(b)) if !a.is_null() && !b.is_null() && a != b
                    )
            }
            _ => false,
        };
        if !merges {
            self.reasoning_details.push(Value::Object(detail.clone()));
            return;
        }
        let Some(Value::Object(last)) = self.reasoning_details.last_mut() else {
            return;
        };
        for (key, value) in detail {
            if Some(key.as_str()) == fragment
                && let Value::String(text) = value
            {
                let merged = format!(
                    "{}{text}",
                    last.get(key).and_then(Value::as_str).unwrap_or("")
                );
                last.insert(key.clone(), Value::String(merged));
                continue;
            }
            if !value.is_null() || !last.contains_key(key) {
                last.insert(key.clone(), value.clone());
            }
        }
    }
}

impl Decoder for Stream {
    fn frame(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<bool, Failure> {
        if frame.data.trim() == "[DONE]" {
            self.saw_done = true;
            return Ok(true);
        }
        let Ok(chunk) = serde_json::from_str::<Value>(&frame.data) else {
            return Ok(false);
        };
        if !chunk.is_object() {
            return Ok(false);
        }
        if let Some(failure) = in_band_error(&chunk) {
            return Err(failure);
        }
        if self.message.response_id.is_none() {
            self.message.response_id = chunk.get("id").and_then(Value::as_str).map(str::to_owned);
        }
        if self.message.upstream_provider.is_none() {
            self.message.upstream_provider = chunk
                .get("provider")
                .and_then(Value::as_str)
                .filter(|provider| !provider.is_empty())
                .map(str::to_owned);
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| usage.is_object()) {
            self.apply_usage(usage);
        }
        let Some(choice) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
        else {
            return Ok(self.finished && self.saw_usage);
        };
        if chunk.get("usage").is_none_or(|usage| !usage.is_object())
            && let Some(usage) = choice.get("usage").filter(|usage| usage.is_object())
        {
            self.apply_usage(usage);
        }
        if self.repetition_stop.is_none() {
            self.repetition_stop = repetition_stop(choice);
        }
        if self.repetition_stop.is_some() {
            self.finished = true;
        }
        if self.native_finish_error.is_none() {
            self.native_finish_error = native_finish_error(choice.get("native_finish_reason"));
        }
        if let Some(error) = &self.native_finish_error {
            self.message.stop_reason = StopReason::Error;
            self.message.error_message = Some(error.clone());
            self.finished = true;
        } else if let Some(reason) = choice
            .get("finish_reason")
            .filter(|reason| !reason.is_null())
        {
            let (stop, error) = map_stop_reason(reason.as_str().unwrap_or(""));
            self.message.stop_reason = stop;
            if let Some(error) = error {
                self.message.error_message = Some(error);
            }
            self.finished = true;
        }
        if let Some(delta) = choice.get("delta").filter(|delta| delta.is_object()) {
            let found = REASONING_FIELDS.iter().find_map(|field| {
                delta
                    .get(*field)
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                    .map(|text| (*field, text))
            });
            let details: Vec<&Map<String, Value>> = delta
                .get("reasoning_details")
                .and_then(Value::as_array)
                .map(|details| details.iter().filter_map(Value::as_object).collect())
                .unwrap_or_default();
            let details_text: String = details
                .iter()
                .filter(|detail| {
                    detail.get("type").and_then(Value::as_str) == Some("reasoning.text")
                })
                .filter_map(|detail| detail.get("text").and_then(Value::as_str))
                .collect();
            if let Some((field, text)) =
                found.filter(|_| self.reasoning_source != Some(ReasoningSource::Details))
            {
                self.reasoning_source = Some(ReasoningSource::Field);
                let cumulative = self.compat.reasoning_deltas_may_be_cumulative;
                self.append_thinking(text, Some(field), cumulative, out);
            } else if self.reasoning_source != Some(ReasoningSource::Field) {
                if let Some((field, _)) = found {
                    self.mirrored_field.get_or_insert_with(|| field.to_owned());
                }
                if !details_text.is_empty() {
                    self.reasoning_source = Some(ReasoningSource::Details);
                    self.append_thinking(&details_text, None, false, out);
                }
            }
            let content = streaming_content_text(delta.get("content"));
            if !content.is_empty() {
                self.append_processed_text(&content, out);
            }
            if let Some(calls) = delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .filter(|calls| !calls.is_empty())
            {
                self.tool_calls(calls, out);
            }
            for detail in details {
                self.accumulate_detail(detail);
            }
        }
        Ok(self.finished && self.saw_usage && !self.await_trailing_usage)
    }

    fn end(&mut self, out: &mut Vec<Event>) -> Result<(), Failure> {
        if self.compat.strip_deepseek_special_tokens {
            self.flush_deepseek(true, out);
        }
        if !self.finished && !self.saw_done && !self.message.content.is_empty() {
            return Err(Failure::new(
                "OpenAI completions stream closed before a finish_reason was received",
            ));
        }
        if !self.reasoning_details.is_empty() {
            let holder = self.message.content.iter().position(|block| {
                matches!(block, Block::Thinking { signature, .. }
                    if signature.as_deref().is_none_or(|s| REASONING_FIELDS.contains(&s)))
            });
            let holder_field = holder.and_then(|index| match &self.message.content[index] {
                Block::Thinking { signature, .. } => signature.clone(),
                _ => None,
            });
            let field = holder_field
                .filter(|field| REASONING_FIELDS.contains(&field.as_str()))
                .or_else(|| self.mirrored_field.clone());
            let mut stored = Map::new();
            stored.insert(
                "reasoningDetails".into(),
                Value::Array(std::mem::take(&mut self.reasoning_details)),
            );
            if let Some(field) = field {
                stored.insert("field".into(), Value::String(field));
            }
            let stored = Value::Object(stored).to_string();
            match holder {
                Some(index) => {
                    if let Block::Thinking { signature, .. } = &mut self.message.content[index] {
                        *signature = Some(stored);
                    }
                }
                None if !self.message.content.is_empty() => {
                    self.open_thinking(Some(stored), out);
                }
                None => {}
            }
        }
        if matches!(self.current, Some(Current::Tool(_))) {
            self.finish_pending_tools(out);
        } else {
            self.finish_current(out);
            self.finish_pending_tools(out);
        }
        self.current = None;
        super::promote_tool_use(&mut self.message);
        if self.compat.empty_length_finish_is_context_error
            && self.message.stop_reason == StopReason::Length
            && !self.message.has_visible_content()
        {
            self.message.stop_reason = StopReason::Error;
            self.message.error_message = Some(
                "Model returned no content: prompt filled the context window; raise Ollama num_ctx or shorten the prompt.".into(),
            );
        }
        if let Some(stop) = &self.repetition_stop {
            self.message.content.clear();
            let mut failure = Failure::new(format!("Provider reported a repetition stop: {stop}"));
            failure.flags = Flag::THINKING_LOOP;
            return Err(failure);
        }
        if self.message.stop_reason == StopReason::Error {
            return Err(super::error_stop(
                &self.message,
                "Provider returned an error stop reason",
            ));
        }
        self.message.error_message = None;
        Ok(())
    }

    fn close_on_failure(&mut self, out: &mut Vec<Event>) {
        self.close_non_tool(out);
        self.finish_pending_tools(out);
        self.current = None;
    }

    fn message(&mut self) -> &mut AssistantMessage {
        &mut self.message
    }
}

fn streaming_content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| match part {
                Value::String(text) => Some(text.as_str()),
                Value::Object(part) if part.get("type").and_then(Value::as_str) == Some("text") => {
                    part.get("text").and_then(Value::as_str)
                }
                _ => None,
            })
            .collect(),
        _ => String::new(),
    }
}

/// omp `mapStopReason`.
fn map_stop_reason(reason: &str) -> (StopReason, Option<String>) {
    let normalized = reason.to_lowercase();
    match normalized.as_str() {
        "stop" | "end" => (StopReason::Stop, None),
        "length" | "max_tokens" => (StopReason::Length, None),
        "function_call" | "tool_calls" => (StopReason::ToolUse, None),
        "content_filter" => (
            StopReason::Error,
            Some("Provider finish_reason: content_filter".into()),
        ),
        "network_error" => (
            StopReason::Error,
            Some("Provider finish_reason: network_error".into()),
        ),
        "error" => (
            StopReason::Error,
            Some("Provider returned error finish_reason".into()),
        ),
        "insufficient_system_resource" => (
            StopReason::Error,
            Some("Provider returned error finish_reason: insufficient_system_resource".into()),
        ),
        "unknown" | "other" | "unspecified" | "finish_reason_unspecified" => (
            StopReason::Error,
            Some(format!(
                "Provider returned error finish_reason: {normalized}"
            )),
        ),
        _ => (
            StopReason::Error,
            Some(format!("Provider finish_reason: {reason}")),
        ),
    }
}

fn repetition_stop(choice: &Value) -> Option<String> {
    let finish = choice.get("finish_reason").and_then(Value::as_str);
    let stop = choice.get("stop_reason").and_then(Value::as_str);
    let names = |value: &str| {
        let lower = value.to_lowercase();
        lower == "repetition" || lower == "repetition_detected"
    };
    if !finish.is_some_and(names) && !stop.is_some_and(names) {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(finish) = finish.filter(|value| !value.is_empty()) {
        parts.push(format!("finish_reason={finish}"));
    }
    if let Some(stop) = stop.filter(|value| !value.is_empty()) {
        parts.push(format!("stop_reason={stop}"));
    }
    Some(if parts.is_empty() {
        "repetition".into()
    } else {
        parts.join(" ")
    })
}

/// Gateways report an upstream failure in `native_finish_reason` while
/// normalizing `finish_reason` to a clean stop.
pub(crate) fn native_finish_error(value: Option<&Value>) -> Option<String> {
    let reason = value?.as_str()?;
    match reason.to_uppercase().as_str() {
        "MALFORMED_RESPONSE"
        | "MALFORMED_FUNCTION_CALL"
        | "UNEXPECTED_TOOL_CALL"
        | "NETWORK_ERROR" => Some(format!(
            "Provider returned error (native_finish_reason: {reason})"
        )),
        _ => None,
    }
}

/// An error carried inside a 200 stream: an `error` member, or a bare
/// `message` with no choices.
fn in_band_error(chunk: &Value) -> Option<Failure> {
    let error = chunk.get("error");
    let flat_message = chunk.get("message").and_then(Value::as_str);
    let structured = error.is_some_and(Value::is_object);
    let string_error = error.and_then(Value::as_str);
    if !structured && string_error.is_none() {
        if chunk.get("choices").is_some() {
            return None;
        }
        flat_message?;
    }
    let detail = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .or(string_error)
        .or(flat_message)
        .unwrap_or("Provider returned an in-band OpenAI completions stream error")
        .to_owned();
    if !structured {
        return Some(Failure::new(detail));
    }
    let error = error.expect("structured");
    let code = error.get("code");
    let status = match code {
        Some(Value::Number(number)) => number.as_u64().map(|n| n as u16),
        Some(Value::String(text)) if text.trim().len() == 3 => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|status| (400..=599).contains(status))
    .or_else(|| {
        match error
            .get("type")
            .and_then(Value::as_str)
            .map(|kind| kind.trim().to_uppercase())
            .as_deref()
        {
            Some("SERVICE_UNAVAILABLE") => Some(503),
            Some("TOO_MANY_REQUESTS") => Some(429),
            Some("REQUEST_TIMEOUT") => Some(408),
            _ => None,
        }
    });
    let code = code.and_then(Value::as_str).map(str::to_owned);
    Some(match status {
        Some(status) => Failure::http(status, format!("{status} {detail}"), code),
        None => Failure::new(detail),
    })
}

fn strip_deepseek_special_tokens(text: &str) -> String {
    use std::sync::LazyLock;
    static TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"<(?:｜|\|)[A-Za-z0-9_.｜|▁]{1,64}(?:｜|\|)>").expect("token pattern")
    });
    static AT_START: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^\s*<(?:｜|\|)[A-Za-z0-9_.｜|▁]{1,64}(?:｜|\|)>")
            .expect("start pattern")
    });
    static AT_END: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"<(?:｜|\|)[A-Za-z0-9_.｜|▁]{1,64}(?:｜|\|)>\s*$").expect("end pattern")
    });
    let stripped = TOKEN.replace_all(text, "");
    if stripped == text {
        return text.to_owned();
    }
    let mut normalized: &str = &stripped;
    if AT_START.is_match(text) {
        normalized = normalized.trim_start();
    }
    if AT_END.is_match(text) {
        normalized = normalized.trim_end();
    }
    normalized.to_owned()
}

fn trailing_partial_deepseek_token(text: &str) -> &str {
    let start = ["<｜", "<|"]
        .iter()
        .filter_map(|delimiter| text.rfind(delimiter))
        .max();
    let Some(start) = start else {
        return if text.ends_with('<') {
            &text[text.len() - 1..]
        } else {
            ""
        };
    };
    let tail = &text[start..];
    if tail.contains("｜>") || tail.contains("|>") || tail.chars().count() > 256 {
        ""
    } else {
        tail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepseek_tokens_are_stripped() {
        assert_eq!(
            strip_deepseek_special_tokens("<｜tool▁calls▁begin｜>안녕"),
            "안녕"
        );
        assert_eq!(trailing_partial_deepseek_token("abc<｜tool"), "<｜tool");
        assert_eq!(trailing_partial_deepseek_token("abc<"), "<");
    }
}
