//! moru's agent loop: model turns, tool calls with shared and exclusive
//! concurrency, steering and follow-up queues, cancellation, sessions in
//! omp's JSONL tree format, compaction and per-role fallback chains.
//!
//! Ported from oh-my-pi (MIT, Stencil Labs, Inc. and contributors; see
//! `THIRD_PARTY_NOTICES`): `packages/agent` (the loop, `AgentTool`, the
//! compaction trigger and its prompts, copied unchanged into `prompts/`) and
//! the session and fallback parts of `packages/coding-agent`.
//!
//! ```no_run
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! use std::sync::Arc;
//! use moru_agent::{Agent, ModelSlot, RoleModels, Session};
//!
//! let client = moru_llm::client("deepseek", "deepseek-v4-pro").build()?;
//! let models = RoleModels::new("default", ModelSlot::new(Arc::new(client)));
//! let mut agent = Agent::builder(Arc::new(models))
//!     .system("You translate Minecraft modpacks into Korean.")
//!     .session(Session::create("session.jsonl", "/path/to/pack")?)
//!     .build();
//! agent.prompt("What does `Diamond Sword` become?").await?;
//! # Ok(())
//! # }
//! ```

pub mod agent;
pub mod agent_loop;
pub mod compaction;
pub mod cost;
pub mod event;
pub mod message;
pub mod model;
pub mod queue;
pub mod scripted;
pub mod session;
pub mod time;
pub mod tool;

pub use agent::{Agent, AgentBuilder, AgentError, AgentHandle};
pub use agent_loop::{
    AgentContext, ApprovalDecision, ApprovalRequest, Approver, LoopConfig, RequestOptions,
};
pub use compaction::{CompactionSettings, Threshold};
pub use cost::{CostLedger, RoleCost, UsageRecord};
pub use event::{AgentEvent, CompactionDone, RetryNotice};
pub use message::AgentMessage;
pub use model::{FailureKind, ModelClient, ModelSlot, RetryPolicy, RoleModels};
pub use queue::{DeliveryMode, MessageQueue};
pub use session::{EntryKind, Session, SessionEntry};
/// The cancel signal tools receive.
pub use tokio_util::sync::CancellationToken;
pub use tool::{
    AgentTool, Approval, ApprovalPolicy, Concurrency, Tier, ToolError, ToolOutput, TypedTool,
    UpdateSink, typed,
};
