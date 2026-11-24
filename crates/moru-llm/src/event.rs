//! Stream events, the same sequence omp's `AssistantMessageEventStream`
//! emits (`packages/ai/src/types.ts` `AssistantMessageEvent`).
//!
//! omp attaches the growing message to every event; here only the terminal
//! events carry it, and consumers that want a live view fold the deltas.

use crate::types::{AssistantMessage, StopReason, ToolCall};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Start,
    TextStart {
        index: usize,
    },
    TextDelta {
        index: usize,
        delta: String,
    },
    TextEnd {
        index: usize,
        content: String,
    },
    ThinkingStart {
        index: usize,
    },
    ThinkingDelta {
        index: usize,
        delta: String,
    },
    ThinkingEnd {
        index: usize,
        content: String,
    },
    ToolCallStart {
        index: usize,
    },
    /// Raw argument JSON as it streams; concatenating the deltas of one call
    /// gives its final argument text.
    ToolCallDelta {
        index: usize,
        delta: String,
    },
    ToolCallEnd {
        index: usize,
        tool_call: ToolCall,
    },
    Done {
        reason: DoneReason,
        message: AssistantMessage,
    },
    Error {
        reason: ErrorReason,
        message: AssistantMessage,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoneReason {
    Stop,
    Length,
    ToolUse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorReason {
    Aborted,
    Error,
}

impl DoneReason {
    pub(crate) fn from_stop(reason: StopReason) -> Self {
        match reason {
            StopReason::Length => DoneReason::Length,
            StopReason::ToolUse => DoneReason::ToolUse,
            _ => DoneReason::Stop,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DoneReason::Stop => "stop",
            DoneReason::Length => "length",
            DoneReason::ToolUse => "toolUse",
        }
    }
}

impl ErrorReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorReason::Aborted => "aborted",
            ErrorReason::Error => "error",
        }
    }
}

impl Event {
    /// The finished message, on `Done` and `Error`.
    pub fn message(&self) -> Option<&AssistantMessage> {
        match self {
            Event::Done { message, .. } | Event::Error { message, .. } => Some(message),
            _ => None,
        }
    }
}
