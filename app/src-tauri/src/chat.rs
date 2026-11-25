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

use crate::models::{ApprovedClient, is_local_provider, rated};
use crate::prompts::{Lang, price};
use crate::{Settings, Workbench, blocking, detail};

const MAX_CHAT_CALLS: u8 = 6;
const OVER_BUDGET: &str =
    "The chat message reached its model call limit. No additional call was sent.";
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
    Text {
        text: String,
    },
    Action {
        action: Action,
    },
    /// Paid models the person just allowed for chat, kept in settings.
    Allowed {
        models: Vec<String>,
    },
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

/// Hard bound on all model turns of one chat message, including a compaction
/// call or repeated action proposals. A refused call never reaches HTTP.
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
        message.error_message = Some(OVER_BUDGET.into());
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
            return Err("chat-length: Enter a chat message shorter than 32 KiB.".into());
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
        let summary_id = Some(settings.summarize_model.as_str())
            .filter(|summary| !summary.is_empty() && *summary != settings.lead_model);
        // Resolving reads no credential; a paid model is allowed before connecting.
        let lead = self
            .resolve_model(&settings.lead_model)
            .map_err(connect_error)?;
        let summary = summary_id
            .map(|summary| self.resolve_model(summary).map(|model| (summary, model)))
            .transpose()
            .map_err(connect_error)?;
        let mut chosen = vec![(settings.lead_model.as_str(), &lead)];
        chosen.extend(summary.as_ref().map(|(id, model)| (*id, model)));
        let allowed = self.allow_chat(&settings, &chosen).await?;
        if !allowed.is_empty() {
            emit(ChatEvent::Allowed { models: allowed });
        }
        let lead = self.connect_model(lead).await.map_err(connect_error)?;
        if lead.facts().supports_tools == Some(false)
            || lead
                .facts()
                .context_window
                .is_some_and(|window| window < 65_536)
        {
            return Err("chat-model: Choose a chat model that supports tools and a context window of at least 64K tokens.".into());
        }
        let summary = match summary {
            Some((_, model)) => Some(self.connect_model(model).await.map_err(connect_error)?),
            None => None,
        };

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
            .system("You are moru, a Minecraft modpack translation workbench. Answer briefly in the person's language. You do not have filesystem access or permission to run jobs. For a requested workbench operation, suggest at most one workbench_action and wait for the person. Never claim the suggested action has run; the person runs it. Review, export and publication require the person's confirmation.")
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
            .map_err(|_| "chat-timeout: Chat timed out. The provider may still charge for calls it started.")?
            .map_err(detail)?;
        let Some(message) = added.iter().rev().find_map(AgentMessage::as_assistant) else {
            return Err("chat-empty: The chat model did not produce a reply.".into());
        };
        if matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
            return Err(match message.error_message.as_deref() {
                Some(OVER_BUDGET) => format!("chat-limit: {OVER_BUDGET}"),
                Some(error) => format!("chat-stopped: {error}"),
                None => "chat-stopped: The chat model stopped before completing its reply.".into(),
            });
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

impl Workbench {
    /// A paid chat model asks once; the answer stays in settings until the
    /// person revokes it there. Local models never ask. Returns the models
    /// allowed by this call.
    async fn allow_chat(
        &self,
        settings: &Settings,
        chosen: &[(&str, &Model)],
    ) -> Result<Vec<String>, String> {
        let asking: Vec<_> = chosen
            .iter()
            .filter(|(id, model)| {
                !is_local_provider(&model.provider) && !settings.approved_chat_models.contains(*id)
            })
            .collect();
        if asking.is_empty() {
            return Ok(Vec::new());
        }
        let lang = Lang::of(&settings.ui_locale);
        let models: Vec<_> = asking.iter().map(|(_, model)| *model).collect();
        let (title, message) = consent(lang, &models);
        self.approve(title, message).await?;
        let ids: Vec<String> = asking.iter().map(|(id, _)| (*id).to_owned()).collect();
        let this = self.clone();
        let allowed = ids.clone();
        blocking(move || {
            this.change_settings(|current| current.approved_chat_models.extend(allowed))
        })
        .await?;
        Ok(ids)
    }
}

fn consent(lang: Lang, models: &[&Model]) -> (&'static str, String) {
    let title = lang.pick(["대화 모델", "Chat model", "チャットモデル", "对话模型"]);
    let names = models
        .iter()
        .map(|model| model.name.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    let question = match lang {
        Lang::Ko => format!("{names} 모델로 대화할까요?"),
        Lang::En => format!("Chat with {names}?"),
        Lang::Ja => format!("{names} でチャットしますか？"),
        Lang::Zh => format!("使用 {names} 对话吗？"),
    };
    let calls = match lang {
        Lang::Ko => format!("메시지당 최대 {MAX_CHAT_CALLS}회 호출"),
        Lang::En => format!("Up to {MAX_CHAT_CALLS} calls per message"),
        Lang::Ja => format!("1 メッセージあたり最大 {MAX_CHAT_CALLS} 回"),
        Lang::Zh => format!("每条消息最多调用 {MAX_CHAT_CALLS} 次"),
    };
    let mut lines = vec![question];
    lines.extend(
        models
            .iter()
            .map(|model| format!("{}/{} · {}", model.provider, model.id, price(lang, model))),
    );
    lines.push(calls);
    (title, lines.join("\n"))
}

fn connect_error(error: String) -> String {
    format!("chat-connect: {error}")
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use moru_llm::Protocol;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use url::Url;

    use super::*;
    use crate::{Environment, FolderPurpose, Shell, ToolPickKind};

    /// Records every native prompt; `None` fails the test if one appears.
    struct Prompts {
        answer: Option<bool>,
        seen: Mutex<Vec<(String, String)>>,
    }

    impl Prompts {
        fn new(answer: Option<bool>) -> Arc<Self> {
            Arc::new(Self {
                answer,
                seen: Mutex::new(Vec::new()),
            })
        }

        fn count(&self) -> usize {
            self.seen.lock().unwrap().len()
        }
    }

    impl Shell for Prompts {
        fn pick_folder(&self, _: FolderPurpose) -> Result<Option<PathBuf>, String> {
            unreachable!()
        }
        fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
            unreachable!()
        }
        fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
            let answer = self.answer.expect("no prompt expected");
            self.seen
                .lock()
                .unwrap()
                .push((title.to_owned(), message.to_owned()));
            Ok(answer)
        }
        fn open_browser(&self, _: &Url) -> Result<(), String> {
            unreachable!()
        }
    }

    fn workbench(root: &Path, shell: Arc<Prompts>, model_origin: Option<Url>) -> Workbench {
        Workbench::new(
            root.join("data"),
            Environment::Portable {
                fixture: root.to_path_buf(),
                model_origin,
                web_origin: None,
            },
            shell,
        )
        .unwrap()
    }

    fn paid() -> Model {
        let mut model = Model::unlisted("anthropic", "fixture", Protocol::AnthropicMessages, "");
        model.name = "Fixture Sonnet".into();
        model.cost.rates.input = 3.0;
        model.cost.rates.output = 15.0;
        model
    }

    #[tokio::test]
    async fn a_paid_chat_model_asks_once_and_stays_allowed_after_restart() {
        let temp = tempfile::tempdir().unwrap();
        let shell = Prompts::new(Some(true));
        let wb = workbench(temp.path(), shell.clone(), None);
        let settings = wb
            .save_settings(Settings {
                ui_locale: "en".into(),
                ..Settings::default()
            })
            .await
            .unwrap();
        let model = paid();
        let chosen = [("anthropic/fixture", &model)];
        assert_eq!(
            wb.allow_chat(&settings, &chosen).await.unwrap(),
            ["anthropic/fixture"]
        );
        let (title, message) = shell.seen.lock().unwrap()[0].clone();
        assert_eq!(title, "Chat model");
        assert_eq!(
            message,
            "Chat with Fixture Sonnet?\nanthropic/fixture · $3 in · $15 out per 1M tokens\nUp to 6 calls per message"
        );
        let settings = wb.settings();
        assert!(wb.allow_chat(&settings, &chosen).await.unwrap().is_empty());
        assert_eq!(shell.count(), 1);

        drop(wb);
        let restarted = workbench(temp.path(), Prompts::new(None), None);
        let settings = restarted.settings();
        assert!(settings.approved_chat_models.contains("anthropic/fixture"));
        assert!(
            restarted
                .allow_chat(&settings, &chosen)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_local_chat_model_never_asks() {
        let temp = tempfile::tempdir().unwrap();
        let wb = workbench(temp.path(), Prompts::new(None), None);
        let local = Model::unlisted("ollama", "fixture", Protocol::OllamaChat, "");
        let settings = wb.settings();
        assert!(
            wb.allow_chat(&settings, &[("ollama/fixture", &local)])
                .await
                .unwrap()
                .is_empty()
        );
        assert!(wb.settings().approved_chat_models.is_empty());
    }

    #[tokio::test]
    async fn declining_remembers_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let shell = Prompts::new(Some(false));
        let wb = workbench(temp.path(), shell.clone(), None);
        let model = paid();
        let settings = wb.settings();
        assert_eq!(
            wb.allow_chat(&settings, &[("anthropic/fixture", &model)])
                .await
                .unwrap_err(),
            "Cancelled by the user."
        );
        assert!(wb.settings().approved_chat_models.is_empty());
        let (_, message) = shell.seen.lock().unwrap()[0].clone();
        assert!(message.starts_with("Fixture Sonnet 모델로 대화할까요?\n"));
    }

    #[tokio::test]
    async fn settings_revoke_an_allowed_model_but_never_add_one() {
        let temp = tempfile::tempdir().unwrap();
        let shell = Prompts::new(Some(true));
        let wb = workbench(temp.path(), shell.clone(), None);
        let model = paid();
        let chosen = [("anthropic/fixture", &model)];
        wb.allow_chat(&wb.settings(), &chosen).await.unwrap();

        let mut forged = wb.settings();
        forged.approved_chat_models.insert("openai/forged".into());
        let saved = wb.save_settings(forged).await.unwrap();
        assert_eq!(
            saved.approved_chat_models.iter().collect::<Vec<_>>(),
            ["anthropic/fixture"]
        );

        let mut revoked = wb.settings();
        revoked.approved_chat_models.clear();
        assert!(
            wb.save_settings(revoked)
                .await
                .unwrap()
                .approved_chat_models
                .is_empty()
        );
        assert_eq!(
            wb.allow_chat(&wb.settings(), &chosen).await.unwrap(),
            ["anthropic/fixture"]
        );
        assert_eq!(shell.count(), 2);
    }

    #[tokio::test]
    async fn chatting_with_a_local_model_sends_without_a_prompt() {
        let temp = tempfile::tempdir().unwrap();
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
        let wb = workbench(temp.path(), Prompts::new(None), Some(origin));
        wb.save_settings(Settings {
            lead_model: "ollama/fixture".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
        let serve = tokio::spawn(async move {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut chunk).await.unwrap();
                assert_ne!(read, 0);
                request.extend_from_slice(&chunk[..read]);
            }
            let head = String::from_utf8_lossy(&request).into_owned();
            assert!(head.starts_with("POST /api/chat "), "{head}");
            let length: usize = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap();
            let start = head.find("\r\n\r\n").unwrap() + 4;
            while request.len() < start + length {
                let read = socket.read(&mut chunk).await.unwrap();
                assert_ne!(read, 0);
                request.extend_from_slice(&chunk[..read]);
            }
            let reply = concat!(
                "{\"model\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":\"hello\"},\"done\":false}\n",
                "{\"model\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"done_reason\":\"stop\",\"prompt_eval_count\":3,\"eval_count\":1}\n",
            );
            socket
                .write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes())
                .await
                .unwrap();
        });
        let text = Arc::new(Mutex::new(String::new()));
        let sink = text.clone();
        let result = wb
            .chat("hi".into(), None, move |event| {
                if let ChatEvent::Text { text } = event {
                    sink.lock().unwrap().push_str(&text);
                }
            })
            .await
            .unwrap();
        serve.await.unwrap();
        assert_eq!(*text.lock().unwrap(), "hello");
        assert_eq!(result.usage.len(), 1);
        assert!(wb.settings().approved_chat_models.is_empty());
    }
}
