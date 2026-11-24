//! Events the loop emits for the UI and the logs (omp `AgentEvent`,
//! `packages/agent/src/types.ts`), plus the retry and compaction notices omp's
//! session layer emits.

use serde_json::Value;

use crate::message::AgentMessage;
use crate::tool::ToolOutput;

#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    AgentStart,
    /// The run is over; `messages` are the ones it added.
    AgentEnd {
        messages: Vec<AgentMessage>,
    },
    /// A turn is one assistant response plus the tool calls it made.
    TurnStart,
    TurnEnd {
        message: AgentMessage,
        tool_results: Vec<AgentMessage>,
    },
    /// User and tool-result messages arrive whole. An assistant message starts
    /// empty when its stream opens and grows through `MessageUpdate`.
    MessageStart {
        message: AgentMessage,
    },
    MessageUpdate {
        event: moru_llm::Event,
    },
    MessageEnd {
        message: AgentMessage,
    },
    ToolExecutionStart {
        tool_call_id: String,
        tool_name: String,
        args: Value,
    },
    ToolExecutionUpdate {
        tool_call_id: String,
        tool_name: String,
        args: Value,
        partial: ToolOutput,
    },
    ToolExecutionEnd {
        tool_call_id: String,
        tool_name: String,
        result: ToolOutput,
        is_error: bool,
    },
    /// The streaming assistant message failed and is thrown away; another
    /// attempt follows, on the same model or the next one in the role's chain.
    Retry(RetryNotice),
    /// The conversation passed the compaction threshold; a summary is being
    /// written.
    CompactionStart {
        context_tokens: u64,
        threshold: u64,
    },
    CompactionEnd {
        outcome: Result<CompactionDone, String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RetryNotice {
    pub role: String,
    /// `provider/model` that failed.
    pub from: String,
    /// `provider/model` of the next attempt; differs from `from` when the
    /// chain moved on to a fallback.
    pub to: String,
    /// Retries on the model of the next attempt so far.
    pub attempt: u32,
    pub delay_ms: u64,
    pub error: String,
}

impl RetryNotice {
    pub fn is_fallback(&self) -> bool {
        self.from != self.to
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompactionDone {
    pub summary: String,
    pub tokens_before: u64,
    pub first_kept_entry_id: String,
    pub entry_id: String,
}
