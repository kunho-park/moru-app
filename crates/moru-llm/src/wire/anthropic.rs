//! Anthropic Messages, ported from omp `providers/anthropic.ts` (`buildParams`,
//! prompt caching, the stream event loop) and the Anthropic branch of
//! `stream.ts` `mapOptionsForApi`.
//!
//! A subscription token (`sk-ant-oat…`, from a Claude Pro/Max login) turns
//! the request into Claude Code's, per [`crate::auth::claude`]: its headers,
//! system lines, metadata and tool-name prefix. Not ported: per-message
//! effort and tool-change control records, server-side compaction and
//! fallbacks, message threads, strict tool schemas (omp allow-lists a few of
//! its own tools), fast mode and omp's retry ladders.

use reqwest::header::HeaderMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Decoder, Prepared, WireRequest, clamp_effort, schema, trim_base};
use crate::auth::claude;
use crate::catalog::Model;
use crate::cost::calculate_usage_cost;
use crate::event::Event;
use crate::http::{Failure, Frame};
use crate::json::parse_tool_call_arguments;
use crate::retry;
use crate::types::{
    AssistantMessage, Block, CacheRetention, CacheWriteTtl, Effort, Message, Part, StopReason,
    ToolCall, ToolChoice, UserContent,
};

pub(crate) const API_VERSION: &str = "2023-06-01";
const UNKNOWN_MODEL_MAX_OUTPUT_TOKENS: u64 = 64_000;
pub(super) const OUTPUT_FALLBACK_BUFFER: u64 = 4_000;
const OUTPUT_CAP_WHEN_UNKNOWN: u64 = 64_000;
const MAX_BREAKPOINTS: usize = 4;
const DECIMATION_INTERVAL: usize = 15;
const STREAM_ENVELOPE_PREFIX: &str = "Anthropic stream envelope error:";

/// omp `ANTHROPIC_THINKING`: budget per effort.
pub(super) fn thinking_budget(effort: Effort) -> u64 {
    match effort {
        Effort::Minimal => 1_024,
        Effort::Low => 4_096,
        Effort::Medium => 8_192,
        Effort::High => 16_384,
        Effort::XHigh | Effort::Max => 32_768,
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnthropicCompat {
    #[serde(default)]
    disable_adaptive_thinking: bool,
    #[serde(default = "yes")]
    supports_forced_tool_choice: bool,
    #[serde(default = "yes")]
    supports_context_management: bool,
    #[serde(default = "yes")]
    supports_eager_tool_input_streaming: bool,
    #[serde(default)]
    supports_long_cache_retention: bool,
    #[serde(default = "yes")]
    supports_output_effort: bool,
    #[serde(default = "yes")]
    supports_sampling_params: bool,
    #[serde(default)]
    supports_between_tools_thinking: bool,
    #[serde(default)]
    requires_thinking_enabled: bool,
    #[serde(default)]
    first_party_provider: bool,
    disabled_thinking: Option<String>,
    between_tools_effort: Option<String>,
}

impl AnthropicCompat {
    fn of(model: &Model) -> AnthropicCompat {
        serde_json::from_value((*model.compat).clone())
            .unwrap_or_else(|_| serde_json::from_value(json!({})).expect("defaults"))
    }
}

fn uses_budget_thinking(model: &Model, compat: &AnthropicCompat) -> bool {
    !model
        .thinking
        .as_ref()
        .is_some_and(|thinking| thinking.mode_is("anthropic-adaptive"))
        || compat.disable_adaptive_thinking
}

/// Models whose every effort maps to the bare `adaptive` tag (MiniMax).
fn adaptive_tag_only(model: &Model) -> bool {
    let Some(thinking) = model
        .thinking
        .as_ref()
        .filter(|thinking| thinking.mode_is("anthropic-adaptive"))
    else {
        return false;
    };
    !thinking.efforts.is_empty()
        && !thinking.effort_map.is_empty()
        && thinking
            .efforts
            .iter()
            .all(|effort| thinking.mapped(*effort) == Some("adaptive"))
}

fn adaptive_only(model: &Model, compat: &AnthropicCompat) -> bool {
    model
        .thinking
        .as_ref()
        .is_some_and(|thinking| thinking.mode_is("anthropic-adaptive"))
        && !compat.disable_adaptive_thinking
        && !adaptive_tag_only(model)
}

/// omp `mapEffortToAnthropicAdaptiveEffort`, clamped to the ladder instead of
/// failing on an effort the model lacks.
fn adaptive_effort(model: &Model, effort: Effort) -> String {
    let supported = clamp_effort(model.efforts(), effort).unwrap_or(effort);
    let mapped = model
        .thinking
        .as_ref()
        .and_then(|thinking| thinking.mapped(supported))
        .unwrap_or(supported.as_str());
    if mapped == "minimal" {
        "low".into()
    } else {
        mapped.to_owned()
    }
}

fn max_tokens_with_budget(base: Option<u64>, model_max: Option<u64>, budget: u64) -> u64 {
    let uncapped = base.map_or(OUTPUT_CAP_WHEN_UNKNOWN, |base| base + budget);
    uncapped.min(model_max.unwrap_or(u64::MAX))
}

struct ThinkingRequest {
    enabled: bool,
    budget: Option<u64>,
    effort: Option<String>,
    max_tokens: Option<u64>,
}

/// The Anthropic arm of omp `mapOptionsForApi`.
fn thinking_request(prepared: &Prepared<'_>) -> ThinkingRequest {
    let model = &prepared.model;
    let off = ThinkingRequest {
        enabled: false,
        budget: None,
        effort: None,
        max_tokens: prepared.max_tokens,
    };
    let Some(effort) = prepared.active_effort() else {
        return off;
    };
    let mut budget = thinking_budget(effort);
    let mode = model
        .thinking
        .as_ref()
        .and_then(|thinking| thinking.mode.as_deref());
    let mapped = matches!(mode, Some("anthropic-adaptive" | "anthropic-budget-effort"))
        .then(|| adaptive_effort(model, effort));
    let with_budget = prepared
        .max_tokens
        .map(|base| max_tokens_with_budget(Some(base), model.max_tokens, budget));
    if mode == Some("anthropic-adaptive") {
        return ThinkingRequest {
            enabled: true,
            budget: None,
            effort: mapped,
            max_tokens: with_budget,
        };
    }
    if let Some(model_max) = model.max_tokens
        && model_max < budget + OUTPUT_FALLBACK_BUFFER
    {
        budget = model_max.saturating_sub(OUTPUT_FALLBACK_BUFFER);
    }
    if budget >= thinking_budget(Effort::Minimal) {
        return ThinkingRequest {
            enabled: true,
            budget: Some(budget),
            effort: mapped,
            max_tokens: with_budget,
        };
    }
    off
}

fn cache_control(
    model: &Model,
    compat: &AnthropicCompat,
    retention: CacheRetention,
) -> Option<Value> {
    match retention {
        CacheRetention::None => None,
        CacheRetention::Long if compat.supports_long_cache_retention => {
            Some(json!({"type": "ephemeral", "ttl": "1h"}))
        }
        _ => {
            let _ = model;
            Some(json!({"type": "ephemeral"}))
        }
    }
}

pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    let model = &prepared.model;
    let request = prepared.request;
    let compat = AnthropicCompat::of(model);
    let cache = cache_control(model, &compat, request.cache_retention);
    let wanted = thinking_request(prepared);

    let mut system: Vec<Value> = request
        .system
        .iter()
        .filter(|prompt| !prompt.trim().is_empty())
        .map(|prompt| json!({"type": "text", "text": prompt}))
        .collect();

    let mut tools: Option<Vec<Value>> = request.tools.as_ref().map(|tools| {
        tools
            .iter()
            .map(|tool| {
                let mut wire = Map::new();
                wire.insert("name".into(), json!(tool.name));
                wire.insert("description".into(), json!(tool.description));
                wire.insert("input_schema".into(), schema::anthropic(&tool.parameters));
                if compat.supports_eager_tool_input_streaming {
                    wire.insert("eager_input_streaming".into(), json!(tool.name != "yield"));
                }
                Value::Object(wire)
            })
            .collect()
    });

    let mut thinking: Option<Value> = None;
    let mut effort: Option<String> = None;
    if model.reasoning {
        if !wanted.enabled && compat.disabled_thinking.is_some() {
            match compat.disabled_thinking.as_deref() {
                Some("between-tools") => {
                    thinking = Some(json!({"type": "between_tools"}));
                    effort = compat.between_tools_effort.clone();
                }
                Some("omit") => {}
                Some("adaptive") => {
                    let mut adaptive = Map::new();
                    adaptive.insert("type".into(), json!("adaptive"));
                    if model.thinking.as_ref().and_then(|t| t.supports_display) == Some(true) {
                        adaptive.insert("display".into(), json!("summarized"));
                    }
                    thinking = Some(Value::Object(adaptive));
                }
                _ => thinking = Some(json!({"type": "disabled"})),
            }
        } else if wanted.enabled || compat.requires_thinking_enabled {
            if !uses_budget_thinking(model, &compat) {
                let mut adaptive = Map::new();
                adaptive.insert("type".into(), json!("adaptive"));
                if model.thinking.as_ref().and_then(|t| t.supports_display) == Some(true) {
                    adaptive.insert("display".into(), json!("summarized"));
                }
                thinking = Some(Value::Object(adaptive));
                let resolved = if adaptive_tag_only(model) {
                    wanted.effort.as_ref().map(|_| "adaptive".to_owned())
                } else {
                    wanted.effort.clone()
                };
                effort = resolved.filter(|effort| effort != "adaptive");
            } else {
                let mut enabled = Map::new();
                enabled.insert("type".into(), json!("enabled"));
                enabled.insert("budget_tokens".into(), json!(wanted.budget.unwrap_or(1024)));
                if model.thinking.as_ref().and_then(|t| t.supports_display) != Some(false) {
                    enabled.insert("display".into(), json!("summarized"));
                }
                thinking = Some(Value::Object(enabled));
                let budget_effort = model
                    .thinking
                    .as_ref()
                    .is_some_and(|t| t.mode_is("anthropic-budget-effort"));
                if budget_effort {
                    effort = wanted.effort.clone().filter(|effort| effort != "adaptive");
                }
            }
        } else if compat.supports_between_tools_thinking {
            thinking = Some(json!({"type": "between_tools"}));
            effort = compat.between_tools_effort.clone();
        } else if adaptive_only(model, &compat) {
            effort = Some("low".into());
        } else {
            thinking = Some(json!({"type": "disabled"}));
        }
    }
    if thinking
        .as_ref()
        .is_some_and(|t| t["type"] == "between_tools")
        && matches!(effort.as_deref(), Some("xhigh" | "max"))
    {
        thinking = None;
    }
    let thinking_on = thinking
        .as_ref()
        .is_some_and(|t| t["type"] == "adaptive" || t["type"] == "enabled");

    let mut messages = encode_messages(prepared);
    apply_head_caching(&mut system, tools.as_mut(), cache.as_ref());
    let oauth = prepared
        .api_key
        .as_deref()
        .is_some_and(claude::is_oauth_token);
    if oauth {
        if model.compat.get("injectClaudeCodeInstruction") != Some(&Value::Bool(false)) {
            let first = claude::first_user_text(&messages);
            system = claude::system_blocks(system, &first, cache.as_ref());
        }
        // Claude Code always sends the list, empty or not.
        tools.get_or_insert_with(Vec::new);
    }

    let max_output = model.max_tokens.unwrap_or(UNKNOWN_MODEL_MAX_OUTPUT_TOKENS);
    let mut params = Map::new();
    params.insert("model".into(), json!(model.wire_id()));
    params.insert("messages".into(), json!([]));
    if !system.is_empty() {
        params.insert("system".into(), Value::Array(system));
    }
    if let Some(tools) = tools {
        params.insert("tools".into(), Value::Array(tools));
    }
    if oauth {
        let user_id = claude::metadata_user_id(
            &prepared.session_id,
            prepared.account_id.as_deref(),
            prepared.device_id.as_deref(),
        );
        params.insert("metadata".into(), json!({"user_id": user_id}));
    }
    params.insert(
        "max_tokens".into(),
        json!(max_output.min(wanted.max_tokens.unwrap_or(max_output))),
    );
    if let Some(thinking) = thinking.clone() {
        params.insert("thinking".into(), thinking);
    }
    if thinking_on && compat.supports_context_management {
        params.insert(
            "context_management".into(),
            json!({"edits": [{"type": "clear_thinking_20251015", "keep": "all"}]}),
        );
    }
    if let Some(effort) = effort.filter(|_| compat.supports_output_effort) {
        params.insert("output_config".into(), json!({"effort": effort}));
    }
    params.insert("stream".into(), json!(true));
    let thinking_type = thinking.as_ref().and_then(|t| t["type"].as_str());
    if compat.supports_sampling_params && matches!(thinking_type, None | Some("disabled")) {
        if let Some(temperature) = request.temperature {
            params.insert("temperature".into(), json!(temperature));
        }
        if let Some(top_p) = request.top_p {
            params.insert("top_p".into(), json!(top_p));
        }
    }
    if let Some(choice) = &request.tool_choice {
        let mut wire = match choice {
            ToolChoice::Auto => json!({"type": "auto"}),
            ToolChoice::None => json!({"type": "none"}),
            ToolChoice::Required => json!({"type": "any"}),
            ToolChoice::Tool(name) => json!({"type": "tool", "name": name}),
        };
        let forced = matches!(choice, ToolChoice::Required | ToolChoice::Tool(_));
        if forced && !compat.supports_forced_tool_choice {
            wire = json!({"type": "auto"});
        }
        params.insert("tool_choice".into(), wire);
    }
    disable_thinking_if_choice_forced(&mut params, model, &compat);
    ensure_max_tokens_for_thinking(&mut params, max_output)?;
    apply_prompt_caching(&mut messages, &params, cache.as_ref());
    params.insert("messages".into(), Value::Array(messages));

    if let Some(token) = prepared.api_key.as_deref().filter(|_| oauth) {
        claude::prefix_tools(&mut params);
        let betas = claude::betas(model.reasoning, compat.supports_context_management);
        let mut wire = WireRequest {
            url: format!("{}/v1/messages", trim_base(&model.base_url)),
            headers: Vec::new(),
            body: Value::Object(params),
        };
        claude::apply_headers(&mut wire, token, &prepared.session_id, API_VERSION, &betas);
        return Ok(wire);
    }

    let mut betas = Vec::new();
    // omp's API-key profile: the effort beta for every reasoning model,
    // interleaved thinking for budget-thinking ones.
    if model.reasoning {
        betas.push("effort-2025-11-24");
    }
    if compat.first_party_provider {
        betas.push("fallback-credit-2026-06-01");
    }
    if model.reasoning && uses_budget_thinking(model, &compat) {
        betas.push("interleaved-thinking-2025-05-14");
    }
    if params.contains_key("context_management") {
        betas.push("context-management-2025-06-27");
    }
    let mut wire = WireRequest {
        url: format!("{}/v1/messages", trim_base(&model.base_url)),
        headers: vec![
            ("accept".into(), "text/event-stream".into()),
            ("anthropic-version".into(), API_VERSION.into()),
            ("content-type".into(), "application/json".into()),
        ],
        body: Value::Object(params),
    };
    if !betas.is_empty() {
        wire.header("anthropic-beta", betas.join(","));
    }
    if let Some(key) = prepared.api_key.as_deref().filter(|key| !key.is_empty()) {
        wire.header("x-api-key", key);
    }
    Ok(wire)
}

fn disable_thinking_if_choice_forced(
    params: &mut Map<String, Value>,
    model: &Model,
    compat: &AnthropicCompat,
) {
    let forced = params
        .get("tool_choice")
        .and_then(|choice| choice["type"].as_str())
        .is_some_and(|kind| kind == "any" || kind == "tool");
    if !forced {
        return;
    }
    params.remove("thinking");
    params.remove("context_management");
    if adaptive_only(model, compat) && compat.supports_output_effort {
        params.insert("output_config".into(), json!({"effort": "low"}));
        return;
    }
    params.remove("output_config");
}

/// omp `ensureMaxTokensForThinking` / `budgetThinkingOutput`.
fn ensure_max_tokens_for_thinking(
    params: &mut Map<String, Value>,
    max_allowed: u64,
) -> Result<(), Failure> {
    let budget = match params.get("thinking") {
        Some(thinking) if thinking["type"] == "enabled" => {
            thinking["budget_tokens"].as_u64().unwrap_or(0)
        }
        _ => return Ok(()),
    };
    if budget == 0 {
        return Ok(());
    }
    let current = params["max_tokens"]
        .as_u64()
        .unwrap_or(max_allowed)
        .min(max_allowed);
    let raised = current
        .max(budget + OUTPUT_FALLBACK_BUFFER)
        .min(max_allowed);
    params.insert("max_tokens".into(), json!(raised));
    let new_budget = budget.min(raised.saturating_sub(OUTPUT_FALLBACK_BUFFER));
    if new_budget == budget {
        return Ok(());
    }
    if new_budget == 0 {
        return Err(Failure::new(format!(
            "Anthropic thinking budget requires max_tokens greater than {OUTPUT_FALLBACK_BUFFER}; got {raised}"
        )));
    }
    params["thinking"]["budget_tokens"] = json!(new_budget);
    Ok(())
}

fn image_block(data: &str, mime_type: &str) -> Value {
    json!({"type": "image", "source": {"type": "base64", "media_type": mime_type, "data": data}})
}

fn encode_messages(prepared: &Prepared<'_>) -> Vec<Value> {
    let model = &prepared.model;
    let supports_images = model.accepts_images();
    let messages = &prepared.messages;
    let mut out: Vec<Value> = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        match &messages[index] {
            Message::User(UserContent::Text(text)) => {
                if !text.trim().is_empty() {
                    out.push(json!({"role": "user", "content": text}));
                }
            }
            Message::User(UserContent::Parts(parts)) => {
                let content: Vec<Value> = parts
                    .iter()
                    .filter_map(|part| match part {
                        Part::Text(text) if !text.trim().is_empty() => {
                            Some(json!({"type": "text", "text": text}))
                        }
                        Part::Text(_) => None,
                        Part::Image { data, mime_type } if supports_images => {
                            Some(image_block(data, mime_type))
                        }
                        Part::Image { .. } => Some(json!({"type": "text", "text": "(image omitted: model does not support images)"})),
                    })
                    .collect();
                if !content.is_empty() {
                    out.push(json!({"role": "user", "content": content}));
                }
            }
            Message::Assistant(turn) => {
                let content = assistant_blocks(turn, model);
                if !content.is_empty() {
                    out.push(json!({"role": "assistant", "content": content}));
                }
            }
            Message::ToolResult(_) => {
                let mut results = Vec::new();
                while let Some(Message::ToolResult(result)) = messages.get(index) {
                    let content: Vec<Value> = result
                        .content
                        .iter()
                        .map(|part| match part {
                            Part::Text(text) => json!({"type": "text", "text": text}),
                            Part::Image { data, mime_type } if supports_images => image_block(data, mime_type),
                            Part::Image { .. } => json!({"type": "text", "text": "(image omitted: model does not support images)"}),
                        })
                        .collect();
                    let content = if content.is_empty() {
                        json!([{"type": "text", "text": "(no output)"}])
                    } else {
                        Value::Array(content)
                    };
                    results.push(json!({
                        "type": "tool_result",
                        "tool_use_id": result.tool_call_id,
                        "content": content,
                        "is_error": result.is_error,
                    }));
                    index += 1;
                }
                out.push(json!({"role": "user", "content": results}));
                continue;
            }
        }
        index += 1;
    }
    // Anthropic rejects a conversation ending on the assistant (prefill).
    if out
        .last()
        .is_some_and(|message| message["role"] == "assistant")
    {
        out.push(json!({"role": "user", "content": "Continue."}));
    }
    out
}

fn assistant_blocks(turn: &AssistantMessage, model: &Model) -> Vec<Value> {
    let same_model = super::is_same_model(turn, model);
    turn.content
        .iter()
        .filter_map(|block| match block {
            Block::Text { text, .. } if !text.trim().is_empty() => {
                Some(json!({"type": "text", "text": text}))
            }
            Block::Text { .. } => None,
            Block::Thinking {
                thinking,
                signature: Some(signature),
            } if same_model && !signature.is_empty() => Some(json!({
                "type": "thinking",
                "thinking": thinking,
                "signature": signature,
            })),
            Block::Thinking { .. } => None,
            Block::RedactedThinking { data } if same_model => {
                Some(json!({"type": "redacted_thinking", "data": data}))
            }
            Block::RedactedThinking { .. } => None,
            Block::ToolCall(call) => Some(json!({
                "type": "tool_use",
                "id": call.id,
                "name": call.name,
                "input": Value::Object(call.arguments.clone()),
            })),
        })
        .collect()
}

/// omp `applyHeadCaching`: the last tool and the last system block.
fn apply_head_caching(system: &mut [Value], tools: Option<&mut Vec<Value>>, cache: Option<&Value>) {
    let Some(cache) = cache else {
        return;
    };
    if let Some(tool) = tools.and_then(|tools| tools.last_mut()) {
        tool["cache_control"] = cache.clone();
    }
    const VOLATILE: [&str; 2] = ["<memories>", "<project-context>"];
    let suffix_start = system
        .iter()
        .position(|block| {
            block["text"]
                .as_str()
                .is_some_and(|text| VOLATILE.iter().any(|marker| text.starts_with(marker)))
        })
        .unwrap_or(system.len());
    let anchor = if suffix_start == 0 {
        system.len().checked_sub(1)
    } else {
        Some(suffix_start - 1)
    };
    if let Some(anchor) = anchor {
        for block in system.iter_mut() {
            if let Some(block) = block.as_object_mut() {
                block.remove("cache_control");
            }
        }
        system[anchor]["cache_control"] = cache.clone();
    }
}

fn is_conversational_user(message: &Value) -> bool {
    if message["role"] != "user" {
        return false;
    }
    match &message["content"] {
        Value::String(_) => true,
        Value::Array(blocks) => blocks.iter().any(|block| block["type"] != "tool_result"),
        _ => false,
    }
}

fn apply_cache_to_message(message: &mut Value, cache: &Value) -> bool {
    if let Value::String(text) = &message["content"] {
        let text = text.clone();
        message["content"] = json!([{"type": "text", "text": text, "cache_control": cache}]);
        return true;
    }
    let Some(blocks) = message["content"].as_array_mut() else {
        return false;
    };
    for block in blocks.iter_mut().rev() {
        if matches!(
            block["type"].as_str(),
            Some("thinking" | "redacted_thinking" | "fallback")
        ) {
            continue;
        }
        if block.get("cache_control").is_some_and(|c| !c.is_null()) {
            return false;
        }
        block["cache_control"] = cache.clone();
        return true;
    }
    false
}

/// omp `applyPromptCaching`: the two newest messages plus a checkpoint every
/// fifteen conversational turns, within Anthropic's four breakpoints.
fn apply_prompt_caching(
    messages: &mut [Value],
    params: &Map<String, Value>,
    cache: Option<&Value>,
) {
    let Some(cache) = cache else {
        return;
    };
    let head = params
        .get("system")
        .and_then(Value::as_array)
        .map_or(0, |blocks| {
            blocks
                .iter()
                .filter(|b| b.get("cache_control").is_some())
                .count()
        })
        + params
            .get("tools")
            .and_then(Value::as_array)
            .map_or(0, |tools| {
                tools
                    .iter()
                    .filter(|t| t.get("cache_control").is_some())
                    .count()
            });
    let budget = MAX_BREAKPOINTS.saturating_sub(head);
    if budget == 0 || messages.is_empty() {
        return;
    }
    let last = messages.len() - 1;
    let trailing_pad = messages[last]["role"] == "user"
        && messages[last]["content"] == "Continue."
        && last > 0
        && messages[last - 1]["role"] == "assistant";
    let end = if trailing_pad { last - 1 } else { last };
    let mut trailing = Vec::new();
    let mut user_turns = 0;
    for index in (0..=end).rev() {
        if trailing.len() < 2 {
            trailing.push(index);
        }
        if is_conversational_user(&messages[index]) {
            user_turns += 1;
        }
    }
    let mut applied = 0;
    if let Some(&first) = trailing.first()
        && applied < budget
        && apply_cache_to_message(&mut messages[first], cache)
    {
        applied += 1;
    }
    if user_turns >= DECIMATION_INTERVAL {
        let mut since_checkpoint = user_turns % DECIMATION_INTERVAL;
        for index in (0..=end).rev() {
            if applied >= budget {
                break;
            }
            if !is_conversational_user(&messages[index]) {
                continue;
            }
            if since_checkpoint > 0 {
                since_checkpoint -= 1;
                continue;
            }
            since_checkpoint = DECIMATION_INTERVAL - 1;
            if apply_cache_to_message(&mut messages[index], cache) {
                applied += 1;
            }
        }
    }
    for index in trailing {
        if applied >= budget {
            break;
        }
        if apply_cache_to_message(&mut messages[index], cache) {
            applied += 1;
        }
    }
}

/// HTTP errors read `"<status> <body>"` with the retry hint, as the
/// Anthropic SDK words them.
pub(crate) fn http_failure(status: u16, headers: &HeaderMap, body: &str) -> Failure {
    let trimmed = body.trim();
    let text = if trimmed.is_empty() {
        format!("{status} status code (no body)")
    } else {
        format!("{status} {trimmed}")
    };
    let code = serde_json::from_str::<Value>(trimmed)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/type")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    Failure::http(status, retry::append_retry_after_hint(&text, headers), code)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenKind {
    Text,
    Thinking,
    Tool,
    Redacted,
    Ignored,
}

struct OpenBlock {
    wire_index: i64,
    content_index: Option<usize>,
    kind: OpenKind,
    partial: String,
    signature_started: bool,
}

pub(crate) struct Stream {
    model: Model,
    started_ms: i64,
    message: AssistantMessage,
    open: Vec<OpenBlock>,
    saw_start: bool,
    saw_terminal: bool,
    saw_stop: bool,
    /// Tool names come back with Claude Code's prefix (subscription token).
    tool_prefix: bool,
}

impl Stream {
    pub fn new(model: Model, started_ms: i64) -> Self {
        Stream {
            message: AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id),
            model,
            started_ms,
            open: Vec::new(),
            saw_start: false,
            saw_terminal: false,
            saw_stop: false,
            tool_prefix: false,
        }
    }

    pub fn with_tool_prefix(mut self, prefixed: bool) -> Self {
        self.tool_prefix = prefixed;
        self
    }

    fn apply_usage(&mut self, usage: &Value, replace: bool) {
        let field = |key: &str| usage.get(key).and_then(Value::as_u64);
        let usage_out = &mut self.message.usage;
        if replace {
            usage_out.input = field("input_tokens").unwrap_or(0);
            usage_out.output = field("output_tokens").unwrap_or(0);
            usage_out.cache_read = field("cache_read_input_tokens").unwrap_or(0);
            usage_out.cache_write = field("cache_creation_input_tokens").unwrap_or(0);
        } else {
            if let Some(value) = field("input_tokens") {
                usage_out.input = value;
            }
            if let Some(value) = field("output_tokens") {
                usage_out.output = value;
            }
            if let Some(value) = field("cache_read_input_tokens") {
                usage_out.cache_read = value;
            }
            if let Some(value) = field("cache_creation_input_tokens") {
                usage_out.cache_write = value;
            }
        }
        if let Some(creation) = usage.get("cache_creation").filter(|c| !c.is_null()) {
            let five = creation["ephemeral_5m_input_tokens"].as_u64().unwrap_or(0);
            let hour = creation["ephemeral_1h_input_tokens"].as_u64().unwrap_or(0);
            usage_out.cache_write_ttl = (five > 0 || hour > 0).then_some(CacheWriteTtl {
                ephemeral_5m: five,
                ephemeral_1h: hour,
            });
        }
        usage_out.total_tokens =
            usage_out.input + usage_out.output + usage_out.cache_read + usage_out.cache_write;
        calculate_usage_cost(&self.model.cost, usage_out, Some(self.started_ms));
    }

    fn finalize_block(&mut self, position: usize, out: &mut Vec<Event>) {
        let block = self.open.remove(position);
        let Some(index) = block.content_index else {
            return;
        };
        match block.kind {
            OpenKind::Text | OpenKind::Thinking => super::push_block_end(&self.message, index, out),
            OpenKind::Tool => {
                let Block::ToolCall(call) = &mut self.message.content[index] else {
                    return;
                };
                let json = if block.partial.is_empty() {
                    Value::Object(call.arguments.clone()).to_string()
                } else {
                    block.partial
                };
                call.arguments = parse_tool_call_arguments(&json);
                out.push(Event::ToolCallEnd {
                    index,
                    tool_call: call.clone(),
                });
            }
            OpenKind::Redacted | OpenKind::Ignored => {}
        }
    }

    fn block_start(&mut self, event: &Value, out: &mut Vec<Event>) {
        let wire_index = event["index"].as_i64().unwrap_or(-1);
        if self.saw_terminal || self.open.iter().any(|block| block.wire_index == wire_index) {
            return;
        }
        let Some(block) = event.get("content_block").filter(|b| b["type"].is_string()) else {
            return;
        };
        let (kind, content_index) = match block["type"].as_str().unwrap_or("") {
            "text" => (
                OpenKind::Text,
                Some(super::push_text_start(&mut self.message, out)),
            ),
            "thinking" => {
                let signature = block["signature"].as_str().unwrap_or("").to_owned();
                let index = super::push_thinking_start(&mut self.message, Some(signature), out);
                if let Some(text) = block["thinking"].as_str().filter(|text| !text.is_empty()) {
                    super::append_thinking(&mut self.message, index, text, out);
                }
                (OpenKind::Thinking, Some(index))
            }
            "redacted_thinking" => {
                self.message.content.push(Block::RedactedThinking {
                    data: block["data"].as_str().unwrap_or("").to_owned(),
                });
                (OpenKind::Redacted, Some(self.message.content.len() - 1))
            }
            "tool_use" => {
                self.message.content.push(Block::ToolCall(ToolCall {
                    id: block["id"].as_str().unwrap_or("").to_owned(),
                    name: {
                        let name = block["name"].as_str().unwrap_or("");
                        if self.tool_prefix {
                            claude::strip_tool_name(name).to_owned()
                        } else {
                            name.to_owned()
                        }
                    },
                    arguments: block["input"].as_object().cloned().unwrap_or_default(),
                    thought_signature: None,
                }));
                let index = self.message.content.len() - 1;
                out.push(Event::ToolCallStart { index });
                (OpenKind::Tool, Some(index))
            }
            _ => (OpenKind::Ignored, None),
        };
        self.open.push(OpenBlock {
            wire_index,
            content_index,
            kind,
            partial: String::new(),
            signature_started: false,
        });
    }

    fn block_delta(&mut self, event: &Value, out: &mut Vec<Event>) {
        if self.saw_terminal {
            return;
        }
        let wire_index = event["index"].as_i64().unwrap_or(-1);
        let Some(open) = self
            .open
            .iter_mut()
            .find(|block| block.wire_index == wire_index)
        else {
            return;
        };
        let (Some(index), Some(delta)) = (open.content_index, event.get("delta")) else {
            return;
        };
        match (delta["type"].as_str(), open.kind) {
            (Some("text_delta"), OpenKind::Text) => {
                let text = delta["text"].as_str().unwrap_or("");
                super::append_text(&mut self.message, index, text, out);
            }
            (Some("thinking_delta"), OpenKind::Thinking) => {
                let text = delta["thinking"].as_str().unwrap_or("");
                super::append_thinking(&mut self.message, index, text, out);
            }
            (Some("input_json_delta"), OpenKind::Tool) => {
                let partial = delta["partial_json"].as_str().unwrap_or("");
                open.partial.push_str(partial);
                out.push(Event::ToolCallDelta {
                    index,
                    delta: partial.to_owned(),
                });
            }
            (Some("signature_delta"), OpenKind::Thinking) => {
                let piece = delta["signature"].as_str().unwrap_or("");
                if let Block::Thinking { signature, .. } = &mut self.message.content[index] {
                    let next = if open.signature_started {
                        format!("{}{piece}", signature.as_deref().unwrap_or(""))
                    } else {
                        piece.to_owned()
                    };
                    *signature = Some(next);
                }
                open.signature_started = true;
            }
            _ => {}
        }
    }

    fn message_delta(&mut self, event: &Value) {
        if self.saw_terminal {
            return;
        }
        let delta = &event["delta"];
        let raw = delta["stop_reason"].as_str();
        if let Some(raw) = raw {
            self.message.stop_reason = map_stop_reason(raw);
            self.saw_terminal = true;
        }
        if self.message.stop_reason == StopReason::Error {
            let details = &delta["stop_details"];
            if details["type"] == "refusal" {
                let explanation = details["explanation"]
                    .as_str()
                    .map(str::trim)
                    .filter(|e| !e.is_empty());
                let label = match details["category"].as_str() {
                    Some(category) => format!("Refusal ({category})"),
                    None => "Refusal".to_owned(),
                };
                self.message.error_message = Some(match explanation {
                    Some(explanation) => format!("{label}: {explanation}"),
                    None => label,
                });
            }
            if self.message.error_message.is_none() {
                self.message.error_message = Some(match raw {
                    Some("refusal") => "Refusal (no details provided)".into(),
                    Some("sensitive") => "Content flagged by safety filters".into(),
                    other => format!(
                        "Anthropic stream ended with stop_reason: {}",
                        other.unwrap_or("unknown")
                    ),
                });
            }
        }
        if let Some(usage) = event.get("usage").filter(|u| u.is_object()) {
            self.apply_usage(usage, false);
        }
    }
}

fn map_stop_reason(reason: &str) -> StopReason {
    match reason {
        "max_tokens" | "model_context_window_exceeded" => StopReason::Length,
        "tool_use" => StopReason::ToolUse,
        "refusal" | "sensitive" => StopReason::Error,
        _ => StopReason::Stop,
    }
}

/// omp `createAnthropicSseStreamError`.
fn error_frame(data: &str, mid_message: bool) -> Failure {
    let parsed: Option<Value> = serde_json::from_str(data).ok();
    let error = parsed.as_ref().map(|value| &value["error"]);
    let kind = error.and_then(|e| e["type"].as_str());
    let code = error.and_then(|e| e["code"].as_str());
    let message = error.and_then(|e| e["message"].as_str());
    let text = match (message, kind) {
        (Some(message), Some(kind)) => format!("Anthropic stream error ({kind}): {message}"),
        (Some(message), None) => format!("Anthropic stream error: {message}"),
        _ => data.to_owned(),
    };
    let facts = retry::ErrorFacts {
        api: Some("anthropic-messages"),
        provider: Some("anthropic"),
        message: Some(&text),
        ..retry::ErrorFacts::default()
    };
    if !mid_message || !retry::retriable(retry::classify_message(&facts, None)) {
        let mut failure = Failure::new(text);
        failure.code = kind.map(str::to_owned);
        return failure;
    }
    let fields: Vec<String> = [
        kind.map(|k| format!("type={k}")),
        code.map(|c| format!("code={c}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let fields = if fields.is_empty() {
        String::new()
    } else {
        format!(" ({})", fields.join(" "))
    };
    Failure::new(format!(
        "{STREAM_ENVELOPE_PREFIX} error frame received before message_stop{fields}: {}",
        message.unwrap_or(data)
    ))
}

impl Decoder for Stream {
    fn frame(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<bool, Failure> {
        if frame.event.as_deref() == Some("ping") {
            return Ok(false);
        }
        if frame.event.as_deref() == Some("error") {
            return Err(error_frame(
                &frame.data,
                self.saw_start && !self.saw_terminal,
            ));
        }
        let Ok(event) = serde_json::from_str::<Value>(&frame.data) else {
            return Ok(false);
        };
        let kind = event["type"].as_str().unwrap_or("");
        if kind == "error" {
            return Err(error_frame(
                &frame.data,
                self.saw_start && !self.saw_terminal,
            ));
        }
        if kind == "message_start" {
            if self.saw_start {
                return Ok(false);
            }
            self.saw_start = true;
            let message = &event["message"];
            if let Some(id) = message["id"].as_str() {
                self.message.response_id = Some(id.to_owned());
            }
            if let Some(usage) = message.get("usage").filter(|u| u.is_object()) {
                self.apply_usage(usage, true);
            }
            return Ok(false);
        }
        if !self.saw_start {
            if kind == "ping" || kind.is_empty() {
                return Ok(false);
            }
            return Err(Failure::new(format!(
                "{STREAM_ENVELOPE_PREFIX} received {kind} before message_start"
            )));
        }
        match kind {
            "content_block_start" => self.block_start(&event, out),
            "content_block_delta" => self.block_delta(&event, out),
            "content_block_stop" => {
                if !self.saw_terminal {
                    let wire_index = event["index"].as_i64().unwrap_or(-1);
                    if let Some(position) =
                        self.open.iter().position(|b| b.wire_index == wire_index)
                    {
                        self.finalize_block(position, out);
                    }
                }
            }
            "message_delta" => self.message_delta(&event),
            "message_stop" => {
                self.saw_terminal = true;
                self.saw_stop = true;
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn end(&mut self, out: &mut Vec<Event>) -> Result<(), Failure> {
        if !self.saw_start {
            return Err(Failure::new(format!(
                "{STREAM_ENVELOPE_PREFIX} stream ended before message_start"
            )));
        }
        if !self.saw_terminal {
            return Err(Failure::new(format!(
                "{STREAM_ENVELOPE_PREFIX} stream ended before message_stop"
            )));
        }
        let _ = self.saw_stop;
        while !self.open.is_empty() {
            self.finalize_block(0, out);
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
