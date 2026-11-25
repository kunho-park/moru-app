//! The conversation, request and response shapes every protocol shares.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::catalog::Protocol;

/// How hard a reasoning model should think. The ladder each model accepts is
/// in [`crate::catalog::Thinking::efforts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 6] = [
        Effort::Minimal,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        }
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Effort {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Effort::ALL
            .into_iter()
            .find(|effort| effort.as_str() == value)
            .ok_or_else(|| format!("unknown reasoning effort `{value}`"))
    }
}

/// One request: the conversation plus the knobs every protocol understands.
/// Protocol-specific details (cache breakpoints, reasoning encodings, token
/// field names) are derived from the model's catalog row.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub system: Vec<String>,
    pub messages: Vec<Message>,
    /// `None` means the caller did not mention tools; `Some(vec![])` means
    /// "no tools this turn" (some hosts need the difference).
    pub tools: Option<Vec<Tool>>,
    pub reasoning: Option<Effort>,
    pub disable_reasoning: bool,
    /// Translation's Ollama default, applied only in the absence of a model
    /// preference or explicit call override.
    pub disable_reasoning_by_default: bool,
    /// Wanted answer length. Reasoning budgets are added on top where the
    /// protocol counts thinking against the same limit.
    pub max_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub tool_choice: Option<ToolChoice>,
    /// Conversation identity for prompt caching; a random one is used when
    /// absent, as omp does.
    pub session_id: Option<String>,
    pub cache_retention: CacheRetention,
    /// Ollama's `options.num_ctx` (native `/api/chat` only).
    pub num_ctx: Option<u64>,
    /// Ollama's `keep_alive` (native `/api/chat` only), e.g. `"30m"`.
    pub keep_alive: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheRetention {
    None,
    #[default]
    Short,
    Long,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolChoice {
    Auto,
    None,
    Required,
    Tool(String),
}

/// A tool the model may call; `parameters` is a JSON Schema object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
}

// Most of a conversation is assistant turns; boxing them would add an
// allocation per turn to save space on the rarer user and tool messages.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    User(UserContent),
    Assistant(AssistantMessage),
    ToolResult(ToolResult),
}

/// User text is either a bare string or a list of parts; several wire formats
/// keep that distinction.
#[derive(Clone, Debug, PartialEq)]
pub enum UserContent {
    Text(String),
    Parts(Vec<Part>),
}

impl From<&str> for UserContent {
    fn from(text: &str) -> Self {
        UserContent::Text(text.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    /// Base64 image bytes.
    Image {
        data: String,
        mime_type: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub tool_call_id: String,
    pub tool_name: String,
    pub content: Vec<Part>,
    pub is_error: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    Stop,
    Length,
    ToolUse,
    Error,
    Aborted,
}

impl StopReason {
    pub fn as_str(self) -> &'static str {
        match self {
            StopReason::Stop => "stop",
            StopReason::Length => "length",
            StopReason::ToolUse => "toolUse",
            StopReason::Error => "error",
            StopReason::Aborted => "aborted",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Map<String, Value>,
    /// Gemini's opaque signature that lets a later turn reuse the thought.
    pub thought_signature: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text {
        text: String,
        /// Responses message metadata or a Gemini thought signature.
        signature: Option<String>,
    },
    Thinking {
        thinking: String,
        /// Anthropic signature, Responses reasoning item, or the reasoning
        /// field name a chat-completions host used.
        signature: Option<String>,
    },
    RedactedThinking {
        data: String,
    },
    ToolCall(ToolCall),
}

/// Money spent on a turn, in US dollars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub total: f64,
}

/// Provider-side tokens billed outside the conversation buckets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Orchestration {
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
}

/// Anthropic's split of cache writes by lifetime.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CacheWriteTtl {
    pub ephemeral_5m: u64,
    pub ephemeral_1h: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    /// Uncached prompt tokens.
    pub input: u64,
    /// Output tokens, thinking included.
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
    /// Thinking tokens inside `output`, when the provider says.
    pub reasoning_tokens: Option<u64>,
    pub orchestration: Option<Orchestration>,
    pub cache_write_ttl: Option<CacheWriteTtl>,
    pub cost: Cost,
}

/// The assistant turn a stream builds; also replayable as history.
#[derive(Clone, Debug, PartialEq)]
pub struct AssistantMessage {
    pub content: Vec<Block>,
    pub protocol: Protocol,
    pub provider: String,
    pub model: String,
    pub usage: Usage,
    pub stop_reason: StopReason,
    pub response_id: Option<String>,
    /// The upstream an aggregator (OpenRouter) routed the request to.
    pub upstream_provider: Option<String>,
    pub error_message: Option<String>,
    pub error_status: Option<u16>,
    /// [`crate::retry::Flag`] bits, or a bare HTTP status when unclassified.
    pub error_id: Option<u32>,
}

impl AssistantMessage {
    pub fn new(protocol: Protocol, provider: &str, model: &str) -> Self {
        AssistantMessage {
            content: Vec::new(),
            protocol,
            provider: provider.to_owned(),
            model: model.to_owned(),
            usage: Usage::default(),
            stop_reason: StopReason::Stop,
            response_id: None,
            upstream_provider: None,
            error_message: None,
            error_status: None,
            error_id: None,
        }
    }

    /// Concatenated answer text, without thinking.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                Block::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.content.iter().filter_map(|block| match block {
            Block::ToolCall(call) => Some(call),
            _ => None,
        })
    }

    pub(crate) fn has_tool_call(&self) -> bool {
        self.tool_calls().next().is_some()
    }

    /// Any text, thinking or tool call worth delivering.
    pub(crate) fn has_visible_content(&self) -> bool {
        self.content.iter().any(|block| match block {
            Block::Text { text, .. } => !text.trim().is_empty(),
            Block::Thinking { thinking, .. } => !thinking.trim().is_empty(),
            Block::ToolCall(_) => true,
            Block::RedactedThinking { .. } => false,
        })
    }
}
