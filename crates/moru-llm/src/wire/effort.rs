//! The catalogue describes what a provider knows; a desktop setting must also
//! have a graded control in *our* encoder. A boolean thinking switch isn't one.

use serde_json::Value;

use crate::catalog::{Model, Protocol};
use crate::types::Effort;

impl Model {
    /// Exact catalogue levels supported by the active protocol encoder. Unlike
    /// `efforts()`, safe to expose as user-selectable persistent settings.
    pub fn configurable_efforts(&self) -> impl Iterator<Item = Effort> + '_ {
        self.efforts()
            .iter()
            .copied()
            .filter(|&level| control(self, level).is_some())
    }
}

enum Control<'a> {
    Named(&'static str, &'a str),
    Budget(&'static str, u64),
}

/// JSON pointer to the graded control the encoder must have written. Checked
/// on the actual body too: tools or provider policy can suppress a level for
/// an individual turn. In that case do not send a different request silently.
fn control(model: &Model, level: Effort) -> Option<Control<'_>> {
    use Control::{Budget, Named};
    let thinking = model.thinking.as_ref().filter(|t| !t.unverified)?;
    match model.protocol {
        Protocol::OllamaChat if model.provider == "ollama" => Some(Named("/think", level.as_str())),
        Protocol::ClaudeCode => Some(Named("/effort", level.as_str())),
        Protocol::GoogleGenerativeAi if thinking.mode_is("google-level") => Some(Named(
            "/generationConfig/thinkingConfig/thinkingLevel",
            super::google::thinking_level(model, level),
        )),
        Protocol::GoogleGenerativeAi => {
            let budget = u64::try_from(*thinking.effort_budgets.get(level.as_str())?).ok()?;
            (budget > 0 && model.max_tokens.is_none_or(|max| max > budget)).then_some(Budget(
                "/generationConfig/thinkingConfig/thinkingBudget",
                budget,
            ))
        }
        Protocol::AnthropicMessages if thinking.mode_is("anthropic-adaptive") => {
            let wire = thinking.mapped(level).unwrap_or(level.as_str());
            (!model.compat_bool("disableAdaptiveThinking")
                && model.compat.get("supportsOutputEffort") != Some(&Value::Bool(false))
                && wire != "adaptive")
                .then_some(Named(
                    "/output_config/effort",
                    if wire == "minimal" { "low" } else { wire },
                ))
        }
        Protocol::AnthropicMessages => {
            let budget = super::anthropic::thinking_budget(level);
            model
                .max_tokens
                .is_none_or(|max| max >= budget + super::anthropic::OUTPUT_FALLBACK_BUFFER)
                .then_some(Budget("/thinking/budget_tokens", budget))
        }
        Protocol::OpenAiResponses
        | Protocol::OpenAiCodexResponses
        | Protocol::OpenAiCompletions
        | Protocol::OpenRouter => {
            let c = model
                .compat
                .get("whenThinking")
                .filter(|c| c.is_object())
                .unwrap_or(&model.compat);
            let flag = |key: &str, default| c.get(key).and_then(Value::as_bool).unwrap_or(default);
            let graded =
                flag("supportsReasoningEffort", true) && !flag("omitReasoningEffort", false);
            let wire = c
                .get("reasoningEffortMap")
                .and_then(|map| map.get(level.as_str()))
                .and_then(Value::as_str)
                .or_else(|| thinking.mapped(level))
                .unwrap_or(level.as_str());
            if matches!(wire, "none" | "default" | "adaptive") {
                return None;
            }
            if matches!(
                model.protocol,
                Protocol::OpenAiResponses | Protocol::OpenAiCodexResponses
            ) {
                return graded.then_some(Named("/reasoning/effort", wire));
            }
            if !flag("supportsReasoningParams", true) {
                return None;
            }
            let path = match c.get("reasoningDisableMode").and_then(Value::as_str) {
                Some("zai-thinking-disabled")
                    if c.get("thinkingFormat").and_then(Value::as_str) == Some("kimi") =>
                {
                    "/thinking/effort"
                }
                Some("qwen-enable-thinking-false" | "qwen-template-false")
                    if flag("qwenTemplateReasoningEffort", false) =>
                {
                    "/chat_template_kwargs/reasoning_effort"
                }
                Some("qwen-enable-thinking-false" | "qwen-template-false") => return None,
                Some("chat-template-thinking-false") => "/chat_template_kwargs/reasoning_effort",
                Some("openrouter-enabled-false") => "/reasoning/effort",
                _ if graded => "/reasoning_effort",
                _ => return None,
            };
            Some(Named(path, wire))
        }
        _ => None,
    }
}

pub(super) fn encoded(model: &Model, level: Effort, body: &Value) -> bool {
    model.efforts().contains(&level)
        && match control(model, level) {
            Some(Control::Named(path, expected)) => {
                body.pointer(path).and_then(Value::as_str) == Some(expected)
            }
            Some(Control::Budget(path, expected)) => {
                body.pointer(path).and_then(Value::as_u64) == Some(expected)
            }
            None => false,
        }
}
