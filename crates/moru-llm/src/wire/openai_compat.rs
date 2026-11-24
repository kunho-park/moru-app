//! The resolved OpenAI-family wire policy a catalog row carries in `compat`,
//! and the reasoning policy derived from it (omp `openai-shared.ts`
//! `resolveOpenAICompatPolicy`, `applyChatCompletionsCompatPolicy`,
//! `applyResponsesCompatPolicy`, `resolveOpenAIOutputTokenParam`).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::catalog::Model;
use crate::types::{Effort, ToolChoice};

/// omp's conservative output ceiling for OpenAI-compatible hosts.
pub const OPENAI_MAX_OUTPUT_TOKENS: u64 = 64_000;

fn yes() -> bool {
    true
}

fn default_thinking_format() -> String {
    "openai".into()
}

fn default_disable_mode() -> String {
    "none".into()
}

fn default_max_tokens_field() -> String {
    "max_tokens".into()
}

/// Fields of `compat` the OpenAI-family encoders read. Rows from the catalog
/// carry every field; the defaults describe a generic OpenAI-compatible
/// server for models the catalog does not list.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAiCompat {
    #[serde(default = "default_thinking_format")]
    pub thinking_format: String,
    #[serde(default = "default_disable_mode")]
    pub reasoning_disable_mode: String,
    #[serde(default)]
    pub reasoning_effort_map: BTreeMap<String, String>,
    #[serde(default = "default_max_tokens_field")]
    pub max_tokens_field: String,
    #[serde(default = "yes")]
    pub supports_usage_in_streaming: bool,
    #[serde(default)]
    pub supports_store: bool,
    #[serde(default = "yes")]
    pub supports_sampling_params: bool,
    #[serde(default = "yes")]
    pub supports_penalty_and_stop_params: bool,
    #[serde(default = "yes")]
    pub supports_tool_choice: bool,
    #[serde(default = "yes")]
    pub supports_named_tool_choice: bool,
    #[serde(default = "yes")]
    pub supports_forced_tool_choice: bool,
    #[serde(default)]
    pub disable_reasoning_on_forced_tool_choice: bool,
    #[serde(default)]
    pub disable_reasoning_on_tool_choice: bool,
    #[serde(default)]
    pub disable_reasoning_with_tools: bool,
    #[serde(default = "yes")]
    pub supports_reasoning_effort: bool,
    #[serde(default = "yes")]
    pub supports_reasoning_params: bool,
    #[serde(default)]
    pub omit_reasoning_effort: bool,
    #[serde(default)]
    pub when_thinking: Option<Box<OpenAiCompat>>,
    #[serde(default)]
    pub supports_developer_role: bool,
    #[serde(default = "yes")]
    pub supports_multiple_system_messages: bool,
    #[serde(default)]
    pub is_open_router_host: bool,
    #[serde(default)]
    pub always_send_max_tokens: bool,
    #[serde(default)]
    pub clamp_output_to_model_max: bool,
    #[serde(default)]
    pub zai_reasoning_effort_dialect: bool,
    #[serde(default)]
    pub extra_body: Option<Map<String, Value>>,
    #[serde(default)]
    pub drop_thinking_when_reasoning_effort: bool,
    pub cache_control_format: Option<String>,
    pub reasoning_content_field: Option<String>,
    #[serde(default)]
    pub requires_reasoning_content_for_tool_calls: bool,
    #[serde(default)]
    pub requires_reasoning_content_for_all_assistant_turns: bool,
    #[serde(default)]
    pub allows_synthetic_reasoning_content_for_tool_calls: bool,
    #[serde(default)]
    pub replay_reasoning_content: bool,
    #[serde(default)]
    pub requires_assistant_after_tool_result: bool,
    #[serde(default)]
    pub requires_tool_result_name: bool,
    #[serde(default)]
    pub requires_mistral_tool_ids: bool,
    #[serde(default)]
    pub requires_assistant_content_for_tool_calls: bool,
    #[serde(default)]
    pub supports_strict_mode: bool,
    pub tool_strict_mode: Option<String>,
    #[serde(default)]
    pub reasoning_deltas_may_be_cumulative: bool,
    #[serde(default)]
    pub empty_length_finish_is_context_error: bool,
    #[serde(default)]
    pub strip_deepseek_special_tokens: bool,
    #[serde(default)]
    pub qwen_preserve_thinking: bool,
    #[serde(default)]
    pub qwen_template_reasoning_effort: bool,
    pub thinking_keep: Option<Value>,
    pub wire_model_id_mode: Option<String>,
    pub open_router_routing: Option<Value>,
    #[serde(default)]
    pub include_encrypted_reasoning: bool,
    #[serde(default)]
    pub supports_reasoning_summary: bool,
    #[serde(default)]
    pub supports_obfuscation_opt_out: bool,
    #[serde(default)]
    pub supports_long_prompt_cache_retention: bool,
    #[serde(default)]
    pub supports_prompt_cache_breakpoints: bool,
    #[serde(default)]
    pub uncached_instructions: bool,
    #[serde(default)]
    pub official_endpoint: bool,
}

impl OpenAiCompat {
    pub fn of(model: &Model) -> OpenAiCompat {
        serde_json::from_value((*model.compat).clone()).unwrap_or_else(|_| {
            serde_json::from_value(json!({})).expect("empty compat has defaults")
        })
    }
}

/// omp `mapOpenAIReasoningEffort`.
pub fn map_effort(model: &Model, compat: &OpenAiCompat, effort: Effort) -> String {
    compat
        .reasoning_effort_map
        .get(effort.as_str())
        .cloned()
        .or_else(|| {
            model
                .thinking
                .as_ref()
                .and_then(|thinking| thinking.mapped(effort))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| effort.as_str().to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisableReason {
    Caller,
    ForcedToolChoice,
    ToolChoice,
    Tools,
    NotRequested,
}

/// The resolved reasoning decision for one request.
#[derive(Clone, Debug)]
pub struct Policy {
    pub compat: OpenAiCompat,
    pub model_supported: bool,
    pub requested: Option<Effort>,
    pub wire_effort: Option<String>,
    pub enabled: bool,
    pub disabled: bool,
    pub disable_reason: Option<DisableReason>,
    pub omit_effort: bool,
    pub system_role: &'static str,
}

/// Tool-choice facts the policy looks at.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChoiceFacts {
    pub present: bool,
    pub forced: bool,
}

impl ChoiceFacts {
    pub fn of(choice: Option<&ToolChoice>) -> Self {
        ChoiceFacts {
            present: choice.is_some(),
            forced: matches!(choice, Some(ToolChoice::Required | ToolChoice::Tool(_))),
        }
    }

    pub fn of_wire(choice: Option<&Value>) -> Self {
        let forced = match choice {
            Some(Value::String(choice)) => choice == "required" || choice == "any",
            Some(Value::Object(_)) => true,
            _ => false,
        };
        ChoiceFacts {
            present: choice.is_some(),
            forced,
        }
    }
}

/// omp `resolveOpenAICompatPolicy`.
pub fn resolve_policy(
    model: &Model,
    base: &OpenAiCompat,
    requested: Option<Effort>,
    disable_reasoning: bool,
    choice: ChoiceFacts,
    has_tools: bool,
) -> Policy {
    let model_supported = model.reasoning;
    let forced_suppresses = base.disable_reasoning_on_forced_tool_choice
        && base.supports_forced_tool_choice
        && choice.forced;
    let any_choice_suppresses =
        !forced_suppresses && base.disable_reasoning_on_tool_choice && choice.present;
    let tools_suppress = !forced_suppresses
        && !any_choice_suppresses
        && base.disable_reasoning_with_tools
        && has_tools;
    let requested_and_allowed = requested.is_some() && !disable_reasoning && model_supported;
    let conflict = if forced_suppresses {
        Some(DisableReason::ForcedToolChoice)
    } else if any_choice_suppresses {
        Some(DisableReason::ToolChoice)
    } else if tools_suppress {
        Some(DisableReason::Tools)
    } else {
        None
    };
    let disable_reason = if disable_reasoning {
        Some(DisableReason::Caller)
    } else {
        conflict
    };
    let enabled_before_variant = requested_and_allowed && disable_reason.is_none();
    let base_wire = requested
        .filter(|_| enabled_before_variant)
        .map(|effort| map_effort(model, base, effort));
    let disabled_by_none = enabled_before_variant
        && base.reasoning_disable_mode == "zai-thinking-disabled"
        && base_wire.as_deref() == Some("none");
    let enabled = enabled_before_variant && !disabled_by_none;
    let compat = match (&base.when_thinking, enabled) {
        (Some(when), true) => (**when).clone(),
        _ => base.clone(),
    };
    let omit_effort = compat.omit_reasoning_effort || !compat.supports_reasoning_effort;
    let disable_mode = compat.reasoning_disable_mode.as_str();
    let mut wire_effort = requested
        .filter(|_| enabled)
        .map(|effort| map_effort(model, &compat, effort));
    let implicit_disable = matches!(
        disable_mode,
        "zai-thinking-disabled"
            | "qwen-enable-thinking-false"
            | "qwen-template-false"
            | "chat-template-thinking-false"
    );
    let disabled_without_request =
        model_supported && requested.is_none() && !disable_reasoning && implicit_disable;
    let disabled = (model_supported && disable_reason == Some(DisableReason::Caller))
        || conflict.is_some()
        || disabled_without_request
        || disabled_by_none;
    if disabled && compat.supports_reasoning_effort && !omit_effort {
        if disable_mode == "none-effort" {
            wire_effort = Some("none".into());
        } else if model_supported
            && disable_reason == Some(DisableReason::Caller)
            && requested.is_none()
            && disable_mode == "lowest-effort"
            && let Some(&lowest) = model.efforts().first()
        {
            wire_effort = Some(map_effort(model, &compat, lowest));
        }
    }
    let system_role = if model_supported && compat.supports_developer_role {
        "developer"
    } else {
        "system"
    };
    Policy {
        model_supported,
        requested,
        wire_effort,
        enabled,
        disabled,
        disable_reason: disable_reason
            .or((disabled_without_request || disabled_by_none)
                .then_some(DisableReason::NotRequested)),
        omit_effort,
        system_role,
        compat,
    }
}

fn kwargs(params: &mut Map<String, Value>) -> &mut Map<String, Value> {
    let entry = params
        .entry("chat_template_kwargs")
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("just made an object")
}

fn encode_disabled(params: &mut Map<String, Value>, disable_mode: &str) {
    params.remove("reasoning_effort");
    match disable_mode {
        "none-effort" => {
            params.insert("reasoning_effort".into(), json!("none"));
        }
        "zai-thinking-disabled" => {
            params.insert("thinking".into(), json!({"type": "disabled"}));
        }
        "qwen-enable-thinking-false" => {
            params.insert("enable_thinking".into(), json!(false));
        }
        "qwen-template-false" => {
            kwargs(params).insert("enable_thinking".into(), json!(false));
        }
        "chat-template-thinking-false" => {
            kwargs(params).insert("thinking".into(), json!(false));
        }
        "openrouter-enabled-false" | "cline-enabled-false" => {
            params.insert("reasoning".into(), json!({"enabled": false}));
        }
        "venice-disable-thinking" => {
            let venice = params
                .entry("venice_parameters")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(venice) = venice.as_object_mut() {
                venice.insert("disable_thinking".into(), json!(true));
            }
        }
        _ => {
            params.remove("reasoning");
        }
    }
}

/// omp `applyChatCompletionsCompatPolicy`.
pub fn apply_chat_reasoning(params: &mut Map<String, Value>, policy: &Policy) {
    let compat = &policy.compat;
    if compat.qwen_preserve_thinking {
        if compat.thinking_format == "qwen" {
            params.insert("preserve_thinking".into(), json!(true));
        }
        kwargs(params).insert("preserve_thinking".into(), json!(true));
    }
    if (!policy.model_supported && !policy.disabled) || !compat.supports_reasoning_params {
        return;
    }
    let disable_mode = compat.reasoning_disable_mode.as_str();
    if policy.enabled {
        let wire = policy.wire_effort.clone();
        match disable_mode {
            "zai-thinking-disabled" => {
                if wire.as_deref() == Some("none") {
                    encode_disabled(params, disable_mode);
                    return;
                }
                let mut thinking = Map::new();
                thinking.insert("type".into(), json!("enabled"));
                if compat.thinking_format == "kimi"
                    && let Some(wire) = &wire
                {
                    thinking.insert("effort".into(), json!(wire));
                    if let Some(keep) = &compat.thinking_keep {
                        thinking.insert("keep".into(), keep.clone());
                    }
                    params.insert("thinking".into(), Value::Object(thinking));
                    return;
                }
                if let Some(keep) = &compat.thinking_keep {
                    thinking.insert("keep".into(), keep.clone());
                }
                params.insert("thinking".into(), Value::Object(thinking));
                if compat.supports_reasoning_effort
                    && let Some(wire) = wire
                {
                    params.insert("reasoning_effort".into(), json!(wire));
                }
            }
            "qwen-enable-thinking-false" => {
                params.insert("enable_thinking".into(), json!(true));
                if compat.qwen_template_reasoning_effort
                    && let Some(wire) = wire
                {
                    params.insert("reasoning_effort".into(), json!(wire));
                    kwargs(params).insert("reasoning_effort".into(), json!(wire));
                }
            }
            "qwen-template-false" => {
                let reasoning_kwarg = compat.qwen_template_reasoning_effort;
                let kwargs = kwargs(params);
                kwargs.insert("enable_thinking".into(), json!(true));
                if reasoning_kwarg && let Some(wire) = wire {
                    kwargs.insert("reasoning_effort".into(), json!(wire));
                }
            }
            "chat-template-thinking-false" => {
                let kwargs = kwargs(params);
                kwargs.insert("thinking".into(), json!(true));
                if let Some(wire) = wire {
                    kwargs.insert("reasoning_effort".into(), json!(wire));
                }
            }
            "openrouter-enabled-false" => {
                if let Some(wire) = wire {
                    params.insert("reasoning".into(), json!({"effort": wire}));
                }
            }
            _ => {
                if !policy.omit_effort
                    && let Some(wire) = wire
                {
                    params.insert("reasoning_effort".into(), json!(wire));
                }
            }
        }
        return;
    }
    if !policy.disabled {
        return;
    }
    if policy.disable_reason == Some(DisableReason::Caller)
        && policy.requested.is_none()
        && matches!(disable_mode, "lowest-effort" | "none-effort")
        && let Some(wire) = &policy.wire_effort
    {
        params.insert("reasoning_effort".into(), json!(wire));
        return;
    }
    encode_disabled(params, disable_mode);
}

/// omp's `reasoningSummary` option: unset (default `auto`), explicitly off
/// (`null`: the host has no summaries), or a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Summary {
    Unset,
    Off,
    Value(&'static str),
}

/// omp `applyResponsesCompatPolicy`.
pub fn apply_responses_reasoning(
    params: &mut Map<String, Value>,
    policy: &Policy,
    summary: Summary,
    map: impl Fn(Effort) -> String,
) {
    if !policy.model_supported {
        return;
    }
    if policy.compat.include_encrypted_reasoning {
        push_include(params, "reasoning.encrypted_content");
    }
    let disable_mode = policy.compat.reasoning_disable_mode.as_str();
    if policy.disabled {
        if disable_mode == "openrouter-enabled-false" {
            params.insert("reasoning".into(), json!({"enabled": false}));
        } else if matches!(disable_mode, "lowest-effort" | "none-effort")
            && !policy.omit_effort
            && let Some(wire) = &policy.wire_effort
        {
            params.insert("reasoning".into(), json!({"effort": wire}));
        }
        return;
    }
    if policy.requested.is_none() && summary == Summary::Unset {
        return;
    }
    if policy.omit_effort {
        if let Summary::Value(value) = summary {
            params.insert("reasoning".into(), json!({"summary": value}));
        }
        return;
    }
    let requested = policy.requested.unwrap_or(Effort::Medium);
    let wire = policy.wire_effort.clone().unwrap_or_else(|| map(requested));
    let mut reasoning = Map::new();
    reasoning.insert("effort".into(), json!(wire));
    match summary {
        Summary::Off => {}
        Summary::Unset => {
            reasoning.insert("summary".into(), json!("auto"));
        }
        Summary::Value(value) => {
            reasoning.insert("summary".into(), json!(value));
        }
    }
    params.insert("reasoning".into(), Value::Object(reasoning));
}

pub fn push_include(params: &mut Map<String, Value>, item: &str) {
    let include = params
        .entry("include")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(include) = include.as_array_mut()
        && !include.iter().any(|existing| existing == item)
    {
        include.push(json!(item));
    }
}

/// omp `resolveOpenAIOutputTokenParam`: the output cap to send, if any.
pub fn output_tokens(
    model: &Model,
    max_tokens: Option<u64>,
    explicit: bool,
    is_open_router_host: bool,
    always_send: bool,
    clamp: Option<u64>,
) -> Option<u64> {
    if model.omit_max_output_tokens {
        return None;
    }
    let requested = max_tokens
        .or_else(|| always_send.then(|| model.max_tokens.unwrap_or(OPENAI_MAX_OUTPUT_TOKENS)))?;
    if is_open_router_host && !always_send && !explicit {
        return None;
    }
    let value = requested
        .min(model.max_tokens.unwrap_or(u64::MAX))
        .min(clamp.unwrap_or(OPENAI_MAX_OUTPUT_TOKENS));
    (value > 0).then_some(value)
}

/// omp `shouldDropAutoToolChoiceForReasoning`.
pub fn drop_auto_choice_for_reasoning(
    model: &Model,
    compat: &OpenAiCompat,
    choice: Option<&Value>,
    reasoning: Option<Effort>,
    disable_reasoning: bool,
) -> bool {
    choice.is_some_and(|choice| choice == "auto")
        && compat.disable_reasoning_on_tool_choice
        && model.reasoning
        && reasoning.is_some()
        && !disable_reasoning
}

/// omp `applyWireModelIdTransform`: Fireworks and FirePass want their
/// account path and `p` for version dots (`kimi-k2.6` →
/// `accounts/fireworks/models/kimi-k2p6`); other ids go out as listed.
pub fn wire_model_id(model: &Model) -> String {
    let id = model.wire_id();
    let prefix = match model.compat_str("wireModelIdMode") {
        Some("fireworks") => "accounts/fireworks/models/",
        Some("firepass") => "accounts/fireworks/routers/",
        _ => return id.to_owned(),
    };
    let bare = id.strip_prefix(prefix).unwrap_or(id);
    let chars: Vec<char> = bare.chars().collect();
    let mut wire = String::with_capacity(prefix.len() + bare.len());
    wire.push_str(prefix);
    for (index, ch) in chars.iter().enumerate() {
        let between_digits = index > 0
            && chars[index - 1].is_ascii_digit()
            && chars.get(index + 1).is_some_and(char::is_ascii_digit);
        wire.push(if *ch == '.' && between_digits {
            'p'
        } else {
            *ch
        });
    }
    wire
}

/// Merges `extraBody` into the request, as omp `applyOpenAIExtraBody` does.
pub fn apply_extra_body(
    params: &mut Map<String, Value>,
    extra: Option<&Map<String, Value>>,
    drop_thinking_when_effort: bool,
) {
    let Some(extra) = extra else {
        return;
    };
    for (key, value) in extra {
        if drop_thinking_when_effort && key == "thinking" && params.contains_key("reasoning_effort")
        {
            continue;
        }
        params.insert(key.clone(), value.clone());
    }
}
