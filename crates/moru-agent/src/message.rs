//! Conversation messages as the agent keeps them, and their JSON form in omp's
//! session files (`packages/ai/src/types.ts` `Message`, plus the
//! `compactionSummary` role from `packages/agent/src/compaction/messages.ts`).

use moru_llm::{
    AssistantMessage, Block, Message, Part, Protocol, StopReason, ToolCall, ToolResult, Usage,
    UserContent,
};
use serde_json::{Map, Value, json};

use crate::time::now_ms;

const COMPACTION_SUMMARY_CONTEXT: &str = include_str!("../prompts/compaction-summary-context.md");

/// One message of the conversation. Every message carries the Unix-ms time it
/// was made, as omp's do.
// Assistant turns are most of a conversation; boxing them would add an
// allocation per turn to shrink the rarer variants.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum AgentMessage {
    User {
        content: UserContent,
        timestamp: i64,
    },
    Assistant {
        message: AssistantMessage,
        timestamp: i64,
    },
    ToolResult {
        result: ToolResult,
        /// Structured data for the UI and logs; never sent to the model.
        details: Option<Value>,
        timestamp: i64,
    },
    /// The summary that stands in for compacted history. Built from the
    /// session's compaction entry; reaches the model as a user message.
    CompactionSummary {
        summary: String,
        tokens_before: u64,
        timestamp: i64,
    },
}

impl AgentMessage {
    pub fn user(text: impl Into<String>) -> Self {
        AgentMessage::User {
            content: UserContent::Text(text.into()),
            timestamp: now_ms(),
        }
    }

    pub fn assistant(message: AssistantMessage) -> Self {
        AgentMessage::Assistant {
            message,
            timestamp: now_ms(),
        }
    }

    /// omp's `role` field.
    pub fn role(&self) -> &'static str {
        match self {
            AgentMessage::User { .. } => "user",
            AgentMessage::Assistant { .. } => "assistant",
            AgentMessage::ToolResult { .. } => "toolResult",
            AgentMessage::CompactionSummary { .. } => "compactionSummary",
        }
    }

    pub fn timestamp(&self) -> i64 {
        match self {
            AgentMessage::User { timestamp, .. }
            | AgentMessage::Assistant { timestamp, .. }
            | AgentMessage::ToolResult { timestamp, .. }
            | AgentMessage::CompactionSummary { timestamp, .. } => *timestamp,
        }
    }

    pub fn as_assistant(&self) -> Option<&AssistantMessage> {
        match self {
            AgentMessage::Assistant { message, .. } => Some(message),
            _ => None,
        }
    }

    /// The message as the model sees it, or `None` when it is left out of the
    /// request: an error or aborted turn with nothing in it (omp
    /// `isEmptyErrorTurn`).
    pub fn to_llm(&self) -> Option<Message> {
        match self {
            AgentMessage::User { content, .. } => Some(Message::User(content.clone())),
            AgentMessage::Assistant { message, .. } => {
                let failed = matches!(message.stop_reason, StopReason::Error | StopReason::Aborted);
                (!failed || !message.content.is_empty())
                    .then(|| Message::Assistant(message.clone()))
            }
            AgentMessage::ToolResult { result, .. } => Some(Message::ToolResult(result.clone())),
            AgentMessage::CompactionSummary { summary, .. } => Some(Message::User(
                UserContent::Parts(vec![Part::Text(render_summary_context(summary))]),
            )),
        }
    }

    /// omp's JSON for this message.
    pub fn to_json(&self) -> Value {
        match self {
            AgentMessage::User { content, timestamp } => json!({
                "role": "user",
                "content": user_content_json(content),
                "timestamp": timestamp,
            }),
            AgentMessage::Assistant { message, timestamp } => assistant_json(message, *timestamp),
            AgentMessage::ToolResult {
                result,
                details,
                timestamp,
            } => {
                let mut object = Map::new();
                object.insert("role".into(), "toolResult".into());
                object.insert("toolCallId".into(), result.tool_call_id.clone().into());
                object.insert("toolName".into(), result.tool_name.clone().into());
                object.insert(
                    "content".into(),
                    Value::Array(result.content.iter().map(part_json).collect()),
                );
                if let Some(details) = details {
                    object.insert("details".into(), details.clone());
                }
                object.insert("isError".into(), result.is_error.into());
                object.insert("timestamp".into(), (*timestamp).into());
                Value::Object(object)
            }
            AgentMessage::CompactionSummary {
                summary,
                tokens_before,
                timestamp,
            } => json!({
                "role": "compactionSummary",
                "summary": summary,
                "tokensBefore": tokens_before,
                "timestamp": timestamp,
            }),
        }
    }

    /// Reads omp's JSON. Roles moru does not model (`custom`, `bashExecution`,
    /// `developer`, …) are an error; callers keep such records verbatim.
    pub fn from_json(value: &Value) -> Result<AgentMessage, String> {
        let object = value.as_object().ok_or("a message is not an object")?;
        let timestamp = object.get("timestamp").and_then(Value::as_i64).unwrap_or(0);
        match object.get("role").and_then(Value::as_str) {
            Some("user") => Ok(AgentMessage::User {
                content: user_content_from_json(object.get("content"))?,
                timestamp,
            }),
            Some("assistant") => Ok(AgentMessage::Assistant {
                message: assistant_from_json(object)?,
                timestamp,
            }),
            Some("toolResult") => Ok(AgentMessage::ToolResult {
                result: ToolResult {
                    tool_call_id: string_field(object, "toolCallId")?,
                    tool_name: string_field(object, "toolName")?,
                    content: parts_from_json(object.get("content"))?,
                    is_error: object
                        .get("isError")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
                details: object.get("details").cloned(),
                timestamp,
            }),
            Some("compactionSummary") => Ok(AgentMessage::CompactionSummary {
                summary: string_field(object, "summary")?,
                tokens_before: object
                    .get("tokensBefore")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                timestamp,
            }),
            Some(other) => Err(format!("message role `{other}` is not one moru reads")),
            None => Err("a message has no role".into()),
        }
    }
}

impl From<&str> for AgentMessage {
    fn from(text: &str) -> Self {
        AgentMessage::user(text)
    }
}

impl From<String> for AgentMessage {
    fn from(text: String) -> Self {
        AgentMessage::user(text)
    }
}

/// The user-turn text that carries a compaction summary to the model.
pub fn render_summary_context(summary: &str) -> String {
    COMPACTION_SUMMARY_CONTEXT
        .replace("{{summary}}", summary)
        .trim_end()
        .to_owned()
}

fn user_content_json(content: &UserContent) -> Value {
    match content {
        UserContent::Text(text) => Value::String(text.clone()),
        UserContent::Parts(parts) => Value::Array(parts.iter().map(part_json).collect()),
    }
}

fn part_json(part: &Part) -> Value {
    match part {
        Part::Text(text) => json!({ "type": "text", "text": text }),
        Part::Image { data, mime_type } => {
            json!({ "type": "image", "data": data, "mimeType": mime_type })
        }
    }
}

fn block_json(block: &Block) -> Value {
    let mut object = Map::new();
    match block {
        Block::Text { text, signature } => {
            object.insert("type".into(), "text".into());
            object.insert("text".into(), text.clone().into());
            if let Some(signature) = signature {
                object.insert("textSignature".into(), signature.clone().into());
            }
        }
        Block::Thinking {
            thinking,
            signature,
        } => {
            object.insert("type".into(), "thinking".into());
            object.insert("thinking".into(), thinking.clone().into());
            if let Some(signature) = signature {
                object.insert("thinkingSignature".into(), signature.clone().into());
            }
        }
        Block::RedactedThinking { data } => {
            object.insert("type".into(), "redactedThinking".into());
            object.insert("data".into(), data.clone().into());
        }
        Block::ToolCall(call) => {
            object.insert("type".into(), "toolCall".into());
            object.insert("id".into(), call.id.clone().into());
            object.insert("name".into(), call.name.clone().into());
            object.insert("arguments".into(), Value::Object(call.arguments.clone()));
            if let Some(signature) = &call.thought_signature {
                object.insert("thoughtSignature".into(), signature.clone().into());
            }
        }
    }
    Value::Object(object)
}

fn assistant_json(message: &AssistantMessage, timestamp: i64) -> Value {
    let mut object = Map::new();
    object.insert("role".into(), "assistant".into());
    object.insert(
        "content".into(),
        Value::Array(message.content.iter().map(block_json).collect()),
    );
    object.insert("api".into(), message.protocol.as_str().into());
    object.insert("provider".into(), message.provider.clone().into());
    object.insert("model".into(), message.model.clone().into());
    if let Some(id) = &message.response_id {
        object.insert("responseId".into(), id.clone().into());
    }
    if let Some(upstream) = &message.upstream_provider {
        object.insert("upstreamProvider".into(), upstream.clone().into());
    }
    object.insert("usage".into(), usage_json(&message.usage));
    object.insert("stopReason".into(), message.stop_reason.as_str().into());
    if let Some(error) = &message.error_message {
        object.insert("errorMessage".into(), error.clone().into());
    }
    if let Some(status) = message.error_status {
        object.insert("errorStatus".into(), status.into());
    }
    if let Some(id) = message.error_id {
        object.insert("errorId".into(), id.into());
    }
    object.insert("timestamp".into(), timestamp.into());
    Value::Object(object)
}

/// Usage without the keys omp leaves out when unknown.
pub(crate) fn usage_json(usage: &Usage) -> Value {
    let mut value = serde_json::to_value(usage).unwrap_or_default();
    if let Value::Object(object) = &mut value {
        object.retain(|_, field| !field.is_null());
    }
    value
}

/// Usage from omp's JSON; missing counters read as zero.
pub(crate) fn usage_from_json(value: Option<&Value>) -> Result<Usage, String> {
    let mut merged = serde_json::to_value(Usage::default()).unwrap_or_default();
    if let (Value::Object(base), Some(Value::Object(given))) = (&mut merged, value) {
        for (key, field) in given {
            base.insert(key.clone(), field.clone());
        }
    }
    serde_json::from_value(merged).map_err(|error| format!("usage: {error}"))
}

fn string_field(object: &Map<String, Value>, key: &str) -> Result<String, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("`{key}` is missing"))
}

fn optional_string(object: &Map<String, Value>, key: &str) -> Option<String> {
    object.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn user_content_from_json(value: Option<&Value>) -> Result<UserContent, String> {
    match value {
        Some(Value::String(text)) => Ok(UserContent::Text(text.clone())),
        other => parts_from_json(other).map(UserContent::Parts),
    }
}

fn parts_from_json(value: Option<&Value>) -> Result<Vec<Part>, String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut parts = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        match object.get("type").and_then(Value::as_str) {
            Some("text") => parts.push(Part::Text(string_field(object, "text")?)),
            Some("image") => parts.push(Part::Image {
                data: string_field(object, "data")?,
                mime_type: string_field(object, "mimeType")?,
            }),
            _ => {}
        }
    }
    Ok(parts)
}

fn assistant_from_json(object: &Map<String, Value>) -> Result<AssistantMessage, String> {
    let protocol = Protocol::parse(object.get("api").and_then(Value::as_str).unwrap_or(""));
    let provider = optional_string(object, "provider").unwrap_or_default();
    let model = optional_string(object, "model").unwrap_or_default();
    let mut message = AssistantMessage::new(protocol, &provider, &model);
    for block in object
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(block) = block.as_object() else {
            continue;
        };
        let parsed = match block.get("type").and_then(Value::as_str) {
            Some("text") => Block::Text {
                text: string_field(block, "text")?,
                signature: optional_string(block, "textSignature"),
            },
            Some("thinking") => Block::Thinking {
                thinking: string_field(block, "thinking")?,
                signature: optional_string(block, "thinkingSignature"),
            },
            Some("redactedThinking") => Block::RedactedThinking {
                data: string_field(block, "data")?,
            },
            Some("toolCall") => Block::ToolCall(ToolCall {
                id: string_field(block, "id")?,
                name: string_field(block, "name")?,
                arguments: block
                    .get("arguments")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
                thought_signature: optional_string(block, "thoughtSignature"),
            }),
            // Server-tool and fallback blocks of other hosts: nothing moru replays.
            _ => continue,
        };
        message.content.push(parsed);
    }
    message.usage = usage_from_json(object.get("usage"))?;
    message.stop_reason = match object.get("stopReason") {
        Some(value) => {
            serde_json::from_value(value.clone()).map_err(|error| format!("stopReason: {error}"))?
        }
        None => StopReason::Stop,
    };
    message.response_id = optional_string(object, "responseId");
    message.upstream_provider = optional_string(object, "upstreamProvider");
    message.error_message = optional_string(object, "errorMessage");
    message.error_status = object
        .get("errorStatus")
        .and_then(Value::as_u64)
        .and_then(|status| u16::try_from(status).ok());
    message.error_id = object
        .get("errorId")
        .and_then(Value::as_u64)
        .and_then(|id| u32::try_from(id).ok());
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_through_omp_json() {
        let mut assistant =
            AssistantMessage::new(Protocol::AnthropicMessages, "anthropic", "claude-x");
        assistant.content = vec![
            Block::Thinking {
                thinking: "hmm".into(),
                signature: Some("sig".into()),
            },
            Block::Text {
                text: "Let me look.".into(),
                signature: None,
            },
            Block::ToolCall(ToolCall {
                id: "call_1".into(),
                name: "lookup".into(),
                arguments: serde_json::from_str(r#"{"term":"Diamond Sword"}"#).unwrap(),
                thought_signature: None,
            }),
        ];
        assistant.usage.input = 120;
        assistant.usage.output = 30;
        assistant.usage.total_tokens = 150;
        assistant.usage.cost.total = 0.000_42;
        assistant.stop_reason = StopReason::ToolUse;
        let messages = [
            AgentMessage::User {
                content: UserContent::Text("hi".into()),
                timestamp: 1,
            },
            AgentMessage::Assistant {
                message: assistant,
                timestamp: 2,
            },
            AgentMessage::ToolResult {
                result: ToolResult {
                    tool_call_id: "call_1".into(),
                    tool_name: "lookup".into(),
                    content: vec![Part::Text("다이아몬드 검".into())],
                    is_error: false,
                },
                details: Some(json!({ "hits": 1 })),
                timestamp: 3,
            },
            AgentMessage::CompactionSummary {
                summary: "## Goal".into(),
                tokens_before: 9000,
                timestamp: 4,
            },
        ];
        for message in &messages {
            let json = message.to_json();
            assert_eq!(&AgentMessage::from_json(&json).unwrap(), message, "{json}");
        }
        let usage = &messages[1].to_json()["usage"];
        assert!(usage.get("reasoningTokens").is_none());
        assert_eq!(usage["cacheRead"], 0);
    }

    #[test]
    fn empty_failed_turns_stay_out_of_the_request() {
        let mut failed = AssistantMessage::new(Protocol::OpenAiCompletions, "p", "m");
        failed.stop_reason = StopReason::Error;
        assert!(AgentMessage::assistant(failed.clone()).to_llm().is_none());
        failed.content.push(Block::Text {
            text: "partial".into(),
            signature: None,
        });
        assert!(AgentMessage::assistant(failed).to_llm().is_some());
    }
}
