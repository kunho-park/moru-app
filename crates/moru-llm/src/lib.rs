//! moru's model layer: the provider and model catalog, the streaming wire
//! protocols, turn cost and error classification, and the credentials behind
//! them (API keys and subscription logins, [`auth`]; the person's own Claude
//! Code, [`claude_code`]).
//!
//! Ported from oh-my-pi (MIT, Stencil Labs, Inc. and contributors; see
//! `THIRD_PARTY_NOTICES`), whose provider layer is mostly data: `data/` holds
//! its catalog unchanged and the modules here interpret it.
//!
//! ```no_run
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! use moru_llm::{Event, Request, UserContent, Message};
//!
//! let client = moru_llm::client("deepseek", "deepseek-v4-pro").build()?;
//! let request = Request {
//!     messages: vec![Message::User(UserContent::from("Translate: Diamond Sword"))],
//!     ..Request::default()
//! };
//! let mut stream = client.stream(&request);
//! while let Some(event) = stream.next().await {
//!     if let Event::TextDelta { delta, .. } = event {
//!         print!("{delta}");
//!     }
//! }
//! # Ok(())
//! # }
//! ```

pub mod auth;
pub mod batch;
pub mod catalog;
pub mod claude_code;
pub mod client;
pub mod cost;
pub mod event;
pub mod http;
pub mod json;
pub mod plan;
pub mod registry;
pub mod retry;
pub mod types;
pub mod wire;

pub use auth::AuthStore;
pub use catalog::{Model, Protocol, catalog};
pub use client::{Client, EventStream};
pub use event::{DoneReason, ErrorReason, Event};
pub use registry::{ClientBuilder, RegistryError, client};
pub use types::{
    AssistantMessage, Block, CacheRetention, Effort, Message, Part, Request, StopReason, Tool,
    ToolCall, ToolChoice, ToolResult, Usage, UserContent,
};
