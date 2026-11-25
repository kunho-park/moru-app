use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use moru_agent::model::EventBoxStream;
use moru_agent::{
    Agent, AgentEvent, AgentMessage, Approval, CancellationToken, CompactionSettings, CostLedger,
    ModelClient, ModelSlot, RequestOptions, RetryPolicy, RoleModels, Session, Tier, ToolError,
    ToolOutput, TypedTool, UpdateSink, typed,
};
use moru_llm::{AssistantMessage, ErrorReason, Event, Model, Request, StopReason};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::{ApprovedClient, rated};
use crate::{Workbench, blocking, detail};

const MAX_CHAT_CALLS: u8 = 6;
pub(crate) const ACTION_TOOL: &str = "workbench_action";

#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ChooseFolder,
    Scan,
    Start,
    Pause,
    Resume,
    Review,
    Export,
    Publish,
    Pictures,
    World,
    Toolbox,
    Settings,
    Account,
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ChatEvent {
    Text { text: String },
    Action { action: Action },
}

#[derive(Serialize)]
pub struct ChatResult {
    id: String,
    usage: Vec<ChatUsage>,
}

#[derive(Serialize)]
struct ChatUsage {
    role: String,
    calls: u32,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cost: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ActionArgs {
    action: Action,
}

struct WorkbenchAction;

impl TypedTool for WorkbenchAction {
    type Params = ActionArgs;

    fn name(&self) -> &str {
        ACTION_TOOL
    }

    fn description(&self) -> &str {
        "Suggest one workbench action. choose_folder shows installed launcher modpacks and a manual picker. You cannot see the person's files or start a job."
    }

    fn approval(&self, _params: &Self::Params) -> Approval {
        Approval::tier(Tier::Read)
    }

    async fn execute(
        &self,
        _id: String,
        params: ActionArgs,
        _cancel: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        Ok(
            ToolOutput::text("Action suggested. The person decides whether to proceed.")
                .with_details(
                    serde_json::to_value(params.action)
                        .map_err(|error| ToolError(detail(error)))?,
                ),
        )
    }
}

/// Hard bound on all model turns covered by one confirmation, including a
/// compaction call or repeated action proposals. A refused call never reaches HTTP.
struct BudgetedModel {
    client: ApprovedClient,
    remaining: Arc<AtomicU8>,
}

impl ModelClient for BudgetedModel {
    fn model(&self) -> &Model {
        self.client.facts()
    }

    fn stream(&self, request: &Request) -> EventBoxStream {
        if self
            .remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok()
        {
            return self.client.stream(request);
        }
        let model = self.model();
        let mut message = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
        message.stop_reason = StopReason::Error;
        message.error_message = Some(
            "The chat message reached its approved model call limit. No additional call was sent."
                .into(),
        );
        Box::pin(futures_util::stream::iter([
            Event::Start,
            Event::Error {
                reason: ErrorReason::Error,
                message,
            },
        ]))
    }
}

impl Workbench {
    pub async fn chat(
        &self,
        text: String,
        id: Option<String>,
        emit: impl Fn(ChatEvent) + Send + 'static,
    ) -> Result<ChatResult, String> {
        if text.trim().is_empty() || text.len() > 32 * 1024 {
            return Err("Enter a chat message shorter than 32 KiB.".into());
        }
        let existing = id.is_some();
        let id = match id {
            Some(id) => Uuid::parse_str(&id).map_err(|_| "Invalid conversation ID.")?,
            None => Uuid::new_v4(),
        }
        .simple()
        .to_string();
        let _lease = self.lease(&format!("$chat:{id}"), None)?;
        let settings = self.settings();
        let lead = self.load_model(&settings.lead_model).await?;
        if lead.facts().supports_tools == Some(false)
            || lead
                .facts()
                .context_window
                .is_some_and(|window| window < 65_536)
        {
            return Err("Choose a chat model that supports tools and a context window of at least 64K tokens.".into());
        }
        let summary = if settings.summarize_model.is_empty()
            || settings.summarize_model == settings.lead_model
        {
            None
        } else {
            Some(self.load_model(&settings.summarize_model).await?)
        };
        let summary_note = summary
            .as_ref()
            .map(|model| format!("\n요약: {}", model.charge_note()))
            .unwrap_or_default();
        self.approve("대화 모델 호출", format!("이 메시지와 현재 대화 내용을 모델에 보내요. 작업 파일은 보내지 않아요. 최대 {MAX_CHAT_CALLS}회 호출해요.\n{}{}", lead.charge_note(), summary_note)).await?;

        let path = self.0.data.join("sessions").join(format!("{id}.jsonl"));
        let session = blocking(move || {
            if existing {
                if !fs::symlink_metadata(&path)
                    .map_err(detail)?
                    .file_type()
                    .is_file()
                {
                    return Err("The conversation is not a saved app session.".into());
                }
                Session::open(path).map_err(detail)
            } else {
                fs::create_dir_all(path.parent().ok_or("Missing session directory.")?)
                    .map_err(detail)?;
                Session::create(path, "").map_err(detail)
            }
        })
        .await?;

        let lead_rated = rated(lead.facts());
        let summary_rated = summary
            .as_ref()
            .map_or(lead_rated, |model| rated(model.facts()));
        let ledger = Arc::new(CostLedger::new());
        let remaining = Arc::new(AtomicU8::new(MAX_CHAT_CALLS));
        let role = |name, client| {
            Arc::new(
                RoleModels::new(
                    name,
                    ModelSlot::new(Arc::new(BudgetedModel {
                        client,
                        remaining: remaining.clone(),
                    })),
                )
                .with_retry(RetryPolicy {
                    max_retries: 0,
                    ..Default::default()
                })
                .with_ledger(ledger.clone()),
            )
        };
        let lead = role("lead", lead);
        let summary = summary
            .map(|model| role("summarize", model))
            .unwrap_or_else(|| lead.clone());
        let mut agent = Agent::builder(lead)
            .system("You are moru, a Minecraft modpack translation workbench. Answer briefly in the person's language. You do not have filesystem access or permission to run jobs. For a requested workbench operation, suggest at most one workbench_action and wait for the person. Never claim the suggested action has run. Review, export, publication, and each model call require the person's confirmation where indicated.")
            .options(RequestOptions { max_tokens: Some(2048), session_id: Some(id.clone()), ..Default::default() })
            .tool(typed(WorkbenchAction))
            .session(session)
            .compaction(Some(CompactionSettings::default()))
            .summarizer(summary)
            .build();
        let mut events = agent.subscribe();
        let relay = tokio::spawn(async move {
            let mut suggested = false;
            while let Some(event) = events.recv().await {
                match event {
                    AgentEvent::MessageUpdate {
                        event: Event::TextDelta { delta, .. },
                    } if !delta.is_empty() => emit(ChatEvent::Text { text: delta }),
                    AgentEvent::ToolExecutionEnd {
                        tool_name,
                        result,
                        is_error: false,
                        ..
                    } if tool_name == ACTION_TOOL && !suggested => {
                        if let Some(action) = result
                            .details
                            .and_then(|details| serde_json::from_value(details).ok())
                        {
                            suggested = true;
                            emit(ChatEvent::Action { action });
                        }
                    }
                    _ => {}
                }
            }
        });
        let result = tokio::time::timeout(
            Duration::from_secs(180),
            agent.prompt(AgentMessage::user(text)),
        )
        .await;
        drop(agent);
        relay.await.map_err(detail)?;
        let added = result
            .map_err(|_| "Chat timed out. The provider may still charge for calls it started.")?
            .map_err(detail)?;
        if let Some(message) = added.iter().rev().find_map(AgentMessage::as_assistant) {
            if matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
                return Err(message.error_message.clone().unwrap_or_else(|| {
                    "The chat model stopped before completing its reply.".into()
                }));
            }
        } else {
            return Err("The chat model did not produce a reply.".into());
        }
        let usage = ledger
            .by_role()
            .into_iter()
            .map(|(role, usage)| ChatUsage {
                calls: usage.calls,
                input: usage.input,
                output: usage.output,
                cache_read: usage.cache_read,
                cache_write: usage.cache_write,
                cost: (if role == "summarize" {
                    summary_rated
                } else {
                    lead_rated
                })
                .then_some(usage.cost.total),
                role,
            })
            .collect();
        Ok(ChatResult { id, usage })
    }
}
