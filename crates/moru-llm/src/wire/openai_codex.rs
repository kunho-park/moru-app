//! OpenAI Codex (ChatGPT subscription) Responses requests, ported from omp
//! `providers/openai-codex-responses.ts` and `openai-codex/request-transformer.ts`.
//! The stream decoder is [`super::openai_responses::Stream`] in its Codex
//! dialect.
//!
//! The credential is the ChatGPT OAuth access token; obtaining it (PKCE or
//! device-code login) is not part of this crate yet. Not ported: the
//! WebSocket transport, live steering, turn-state and client-metadata
//! telemetry, zstd request compression and Responses Lite.

use base64::Engine;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value, json};

use super::openai_compat::OpenAiCompat;
use super::openai_responses::{convert_input, prompt_cache_key};
use super::{Prepared, WireRequest, clamp_effort, schema};
use crate::http::{Failure, parse_error_body};
use crate::types::{Effort, ToolChoice};

const CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api";
/// The Codex CLI version the backend gates model availability on (omp
/// follows the npm release; this is the one it sent when the fixtures were
/// recorded).
const CODEX_CLIENT_VERSION: &str = "0.172.0";
const ORIGINATOR: &str = "moru";
const BASE_INSTRUCTIONS_KIND: &str = "model.base_instructions";

/// `…/codex/responses` for any spelling of the base URL.
pub fn responses_url(base_url: &str) -> String {
    let raw = if base_url.trim().is_empty() {
        CODEX_BASE_URL
    } else {
        base_url
    };
    let normalized = raw.trim_end_matches('/');
    if normalized.ends_with("/codex/responses") {
        normalized.to_owned()
    } else if normalized.ends_with("/codex") {
        format!("{normalized}/responses")
    } else {
        format!("{normalized}/codex/responses")
    }
}

/// The ChatGPT account id inside a Codex access token (a JWT).
pub fn account_id(token: &str) -> Option<String> {
    let mut parts = token.split('.');
    let (_, payload, _) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(payload))
        .ok()?;
    let claims: Value = serde_json::from_slice(&decoded).ok()?;
    claims
        .get("https://api.openai.com/auth")?
        .get("chatgpt_account_id")?
        .as_str()
        .map(str::to_owned)
}

/// The Codex wire effort for a requested level, clamped to the model's ladder.
fn wire_effort(prepared: &Prepared<'_>, compat: &OpenAiCompat, effort: Effort) -> String {
    let model = &prepared.model;
    let clamped = clamp_effort(model.efforts(), effort).unwrap_or(effort);
    super::openai_compat::map_effort(model, compat, clamped)
}

pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    let model = &prepared.model;
    let request = prepared.request;
    let token = prepared
        .api_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .ok_or_else(|| Failure::new("Codex needs a ChatGPT access token"))?;
    let compat = OpenAiCompat::of(model);
    let cache_key = prompt_cache_key(&prepared.session_id);

    let mut input: Vec<Value> = convert_input(prepared, &compat);
    for item in &mut input {
        if let Some(item) = item.as_object_mut() {
            item.remove("id");
        }
    }
    let system: Vec<&str> = request
        .system
        .iter()
        .map(String::as_str)
        .filter(|prompt| !prompt.trim().is_empty())
        .collect();
    let developer: Vec<Value> = system
        .iter()
        .skip(1)
        .map(|text| json!({"type": "message", "role": "developer", "content": [{"type": "input_text", "text": text}]}))
        .collect();
    input.splice(0..0, developer);
    let final_instruction = system
        .iter()
        .skip(1)
        .rev()
        .find(|text| !text.trim().is_empty())
        .or(system.first())
        .copied();
    let has_visible = input
        .iter()
        .any(|item| item.get("role").and_then(Value::as_str) != Some("developer"));
    if let (Some(instruction), false) = (final_instruction, has_visible) {
        input.push(json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": instruction}]}));
    }
    if let Some(instructions) = system.first() {
        let thread = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, cache_key.as_bytes());
        let id = uuid::Uuid::new_v5(&thread, instructions.as_bytes());
        input.insert(
            0,
            json!({
                "id": format!("msg_{id}"),
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": instructions}],
                "internal_chat_message_metadata_passthrough": {"content_item_kinds": [BASE_INSTRUCTIONS_KIND]},
            }),
        );
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(model.wire_id()));
    body.insert("stream".into(), json!(true));
    body.insert("input".into(), Value::Array(input));
    body.insert("prompt_cache_key".into(), json!(cache_key));
    body.insert("store".into(), json!(false));
    if let Some(tools) = request.tools.as_ref().filter(|tools| !tools.is_empty()) {
        let wire: Vec<Value> = tools.iter().map(codex_tool).collect();
        body.insert("tools".into(), Value::Array(wire));
        if let Some(choice) = &request.tool_choice {
            let choice = match choice {
                ToolChoice::Auto => json!("auto"),
                ToolChoice::None => json!("none"),
                ToolChoice::Required => json!("required"),
                ToolChoice::Tool(name) => json!({"type": "function", "name": name}),
            };
            body.insert("tool_choice".into(), choice);
        }
    }
    let reasoning = if prepared.disable_reasoning && model.reasoning {
        if compat.reasoning_disable_mode == "none-effort" {
            Some("none".to_owned())
        } else {
            model
                .efforts()
                .first()
                .map(|lowest| wire_effort(prepared, &compat, *lowest))
        }
    } else {
        prepared
            .effort
            .filter(|_| model.reasoning)
            .map(|effort| wire_effort(prepared, &compat, effort))
    };
    if let Some(effort) = reasoning {
        let mut config = Map::new();
        config.insert("effort".into(), json!(effort));
        if compat.supports_reasoning_summary && effort != "none" {
            config.insert("summary".into(), json!("auto"));
        }
        body.insert("reasoning".into(), Value::Object(config));
    }
    body.insert("include".into(), json!(["reasoning.encrypted_content"]));

    let mut wire = WireRequest {
        url: responses_url(&model.base_url),
        headers: vec![
            ("authorization".into(), format!("Bearer {token}")),
            ("originator".into(), ORIGINATOR.into()),
            ("version".into(), CODEX_CLIENT_VERSION.into()),
            (
                "x-codex-routing-hint".into(),
                format!("model={}", model.wire_id()),
            ),
            ("session-id".into(), prepared.session_id.clone()),
            ("x-client-request-id".into(), prepared.session_id.clone()),
            ("accept".into(), "text/event-stream".into()),
            ("content-type".into(), "application/json".into()),
        ],
        body: Value::Object(body),
    };
    if let Some(account) = account_id(token) {
        wire.header("chatgpt-account-id", account);
    }
    Ok(wire)
}

/// omp `parseCodexError`: plan-limit and rate-limit bodies get plain words.
pub(crate) fn http_failure(status: u16, headers: &HeaderMap, body: &str) -> Failure {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let error = parsed
        .as_ref()
        .and_then(|value| value.get("error"))
        .cloned()
        .unwrap_or(Value::Null);
    let code = error
        .get("code")
        .or_else(|| error.get("type"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let header_number = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<f64>().ok())
    };
    let minutes_until = |resets_at: Option<f64>| {
        resets_at.map(|at| {
            ((at * 1000.0 - crate::cost::now_ms() as f64) / 60_000.0)
                .round()
                .max(0.0) as i64
        })
    };
    let error_resets_at = error.get("resets_at").and_then(Value::as_f64);
    let mut friendly = None;
    if let Some(code) = &code {
        let lower = code.to_lowercase();
        if lower.contains("usage_limit_reached") || lower.contains("usage_not_included") {
            let plan = error
                .get("plan_type")
                .and_then(Value::as_str)
                .map(|plan| format!(" ({} plan)", plan.to_lowercase()))
                .unwrap_or_default();
            let resets = error_resets_at
                .or_else(|| header_number("x-codex-primary-reset-at"))
                .or_else(|| header_number("x-codex-secondary-reset-at"));
            let when = minutes_until(resets)
                .map(|minutes| format!(" Try again in ~{minutes} min."))
                .unwrap_or_default();
            friendly = Some(
                format!("You have hit your ChatGPT usage limit{plan}.{when}")
                    .trim()
                    .to_owned(),
            );
        }
    }
    if friendly.is_none()
        && (code
            .as_deref()
            .is_some_and(|c| c.to_lowercase().contains("rate_limit_exceeded"))
            || status == 429)
        && parsed.is_some()
    {
        let exhausted = ["primary", "secondary"]
            .iter()
            .filter(|window| {
                header_number(&format!("x-codex-{window}-used-percent"))
                    .is_some_and(|used| used >= 100.0)
            })
            .filter_map(|window| header_number(&format!("x-codex-{window}-reset-at")))
            .fold(None, |max: Option<f64>, at| {
                Some(max.map_or(at, |max| max.max(at)))
            });
        let when = minutes_until(error_resets_at.or(exhausted))
            .map(|minutes| format!(" Try again in ~{minutes} min."))
            .unwrap_or_default();
        friendly = Some(
            format!("ChatGPT rate limit exceeded.{when}")
                .trim()
                .to_owned(),
        );
    }
    let message = friendly
        .or_else(|| {
            error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| parse_error_body(body).map(|parsed| parsed.core))
        .unwrap_or_else(|| "Request failed".to_owned());
    let message = crate::retry::append_retry_after_hint(&message, headers);
    Failure::http(status, message, code)
}

/// Codex sends `strict` only for tools that ask for it.
fn codex_tool(tool: &crate::types::Tool) -> Value {
    let strict = (tool.strict == Some(true))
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
            if tool.strict == Some(false) {
                wire.insert("strict".into(), json!(false));
            }
        }
    }
    Value::Object(wire)
}
