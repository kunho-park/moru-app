//! The stateful agent around the loop (omp `packages/agent/src/agent.ts`):
//! owns the conversation, the session it is saved in, the steering and
//! follow-up queues, and compacts before a model call when the context has
//! grown past the role's threshold.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::future::BoxFuture;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent_loop::{
    self, AgentContext, Approver, BeforeModelCall, LoopConfig, RequestOptions,
    unpaired_tool_call_tail,
};
use crate::compaction::{self, CompactionSettings};
use crate::cost::CostLedger;
use crate::event::{AgentEvent, CompactionDone};
use crate::message::AgentMessage;
use crate::model::RoleModels;
use crate::queue::{DeliveryMode, MessageQueue};
use crate::session::{EntryKind, FallbackCause, Session};
use crate::tool::AgentTool;

#[derive(Debug)]
pub enum AgentError {
    /// The session file could not be written; the run went on in memory.
    Session(io::Error),
    /// `continue_run` needs a user message, or tool calls without results, at
    /// the end of the conversation.
    NothingToContinue,
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::Session(error) => write!(f, "writing the session: {error}"),
            AgentError::NothingToContinue => {
                f.write_str("nothing to continue: the conversation ends with the model's answer")
            }
        }
    }
}

impl std::error::Error for AgentError {}

/// Steers, queues follow-ups and aborts a running agent from anywhere.
#[derive(Clone)]
pub struct AgentHandle {
    steering: Arc<MessageQueue>,
    follow_up: Arc<MessageQueue>,
    cancel: Arc<Mutex<CancellationToken>>,
}

impl AgentHandle {
    /// Delivered at the next turn boundary; interruptible tool calls stop
    /// for it, the others finish first.
    pub fn steer(&self, message: impl Into<AgentMessage>) {
        self.steering.push(message.into());
    }

    /// Delivered once the agent would otherwise stop.
    pub fn follow_up(&self, message: impl Into<AgentMessage>) {
        self.follow_up.push(message.into());
    }

    /// Cancels the running turn: the stream stops, running tools get their
    /// cancel signal, and the run ends with an aborted message.
    pub fn abort(&self) {
        lock(&self.cancel).cancel();
    }

    fn begin_run(&self) -> CancellationToken {
        let token = CancellationToken::new();
        *lock(&self.cancel) = token.clone();
        token
    }
}

struct Shared {
    session: Mutex<Session>,
    subscribers: Mutex<Vec<mpsc::UnboundedSender<AgentEvent>>>,
    persist_error: Mutex<Option<io::Error>>,
}

impl Shared {
    fn emit(&self, event: AgentEvent) {
        self.persist(&event);
        self.broadcast(event);
    }

    fn persist(&self, event: &AgentEvent) {
        let written = match event {
            AgentEvent::MessageEnd { message } => lock(&self.session).append_message(message),
            AgentEvent::Retry(notice) if notice.is_fallback() => {
                lock(&self.session).append(EntryKind::ModelChange {
                    model: notice.to.clone(),
                    role: Some(notice.role.clone()),
                    fallback: Some(FallbackCause {
                        from: notice.from.clone(),
                        trigger: "request-error".into(),
                        reason: Some(notice.error.clone()),
                    }),
                })
            }
            _ => return,
        };
        if let Err(error) = written {
            lock(&self.persist_error).get_or_insert(error);
        }
    }

    fn broadcast(&self, event: AgentEvent) {
        let mut subscribers = lock(&self.subscribers);
        subscribers.retain(|subscriber| subscriber.send(event.clone()).is_ok());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Compacts before a model call once the context passes the threshold.
struct Compactor {
    shared: Arc<Shared>,
    settings: CompactionSettings,
    /// Whose window decides the threshold.
    main: Arc<RoleModels>,
    /// Who writes the summary.
    summarizer: Arc<RoleModels>,
    max_output: Option<u64>,
    usage_floor: Mutex<usize>,
}

impl BeforeModelCall for Compactor {
    fn before_model_call<'a>(
        &'a self,
        context: &'a mut AgentContext,
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, ()> {
        Box::pin(self.compact_if_needed(context, cancel))
    }
}

impl Compactor {
    async fn compact_if_needed(&self, context: &mut AgentContext, cancel: &CancellationToken) {
        // A model with no known window still compacts at the role's own count.
        let window = self.main.current().client.model().context_window;
        let Some(threshold) = compaction::threshold_tokens(window, &self.settings, self.max_output)
        else {
            return;
        };
        let floor = *lock(&self.usage_floor);
        let tokens = compaction::context_tokens(context, floor);
        if !compaction::should_compact(tokens, window, &self.settings, self.max_output) {
            return;
        }
        self.shared.broadcast(AgentEvent::CompactionStart {
            context_tokens: tokens,
            threshold,
        });
        let preparation = {
            let session = lock(&self.shared.session);
            compaction::prepare(&session.path(), &self.settings, window, self.max_output)
        };
        let Some(preparation) = preparation else {
            self.shared.broadcast(AgentEvent::CompactionEnd {
                outcome: Err(
                    "nothing to compact: the recent history alone is over the threshold".into(),
                ),
            });
            return;
        };
        let records_before = self.summarizer.ledger().records().len();
        let summary = compaction::summarize(
            &self.summarizer,
            &preparation,
            &self.settings,
            window,
            cancel,
        )
        .await;
        let outcome =
            summary.and_then(|summary| self.commit(context, &preparation, summary, records_before));
        self.shared.broadcast(AgentEvent::CompactionEnd { outcome });
    }

    /// Records the summary calls and the compaction entry, then rebuilds the
    /// context from the session.
    fn commit(
        &self,
        context: &mut AgentContext,
        preparation: &compaction::Preparation,
        summary: String,
        records_before: usize,
    ) -> Result<CompactionDone, String> {
        let mut session = lock(&self.shared.session);
        for record in self
            .summarizer
            .ledger()
            .records()
            .into_iter()
            .skip(records_before)
        {
            if record.purpose != "compaction" {
                continue;
            }
            let api = self
                .summarizer
                .chain()
                .iter()
                .map(|slot| slot.client.model())
                .find(|model| model.provider == record.provider && model.id == record.model)
                .map(|model| model.protocol.as_str().to_owned())
                .unwrap_or_default();
            session
                .append(EntryKind::ModelUsage {
                    purpose: record.purpose,
                    role: Some(record.role),
                    api,
                    provider: record.provider,
                    model: record.model,
                    usage: record.usage,
                    stop_reason: record.stop_reason,
                })
                .map_err(|error| format!("writing the session: {error}"))?;
        }
        let entry_id = session
            .append(EntryKind::Compaction {
                summary: summary.clone(),
                first_kept_entry_id: preparation.first_kept_entry_id.clone(),
                tokens_before: preparation.tokens_before,
            })
            .map_err(|error| format!("writing the session: {error}"))?;
        let rebuilt = session.context();
        drop(session);
        context.messages = rebuilt.messages;
        *lock(&self.usage_floor) = rebuilt.usage_floor;
        Ok(CompactionDone {
            summary,
            tokens_before: preparation.tokens_before,
            first_kept_entry_id: preparation.first_kept_entry_id.clone(),
            entry_id,
        })
    }
}

pub struct AgentBuilder {
    models: Arc<RoleModels>,
    system: Vec<String>,
    tools: Vec<Arc<dyn AgentTool>>,
    options: RequestOptions,
    session: Option<Session>,
    compaction: Option<CompactionSettings>,
    summarizer: Option<Arc<RoleModels>>,
    approver: Option<Arc<dyn Approver>>,
    steering_mode: DeliveryMode,
    follow_up_mode: DeliveryMode,
}

impl AgentBuilder {
    pub fn system(mut self, block: impl Into<String>) -> Self {
        self.system.push(block.into());
        self
    }

    pub fn tool(mut self, tool: Arc<dyn AgentTool>) -> Self {
        self.tools.push(tool);
        self
    }

    pub fn tools(mut self, tools: impl IntoIterator<Item = Arc<dyn AgentTool>>) -> Self {
        self.tools.extend(tools);
        self
    }

    pub fn options(mut self, options: RequestOptions) -> Self {
        self.options = options;
        self
    }

    /// Saves into (and resumes from) this session; an in-memory one otherwise.
    pub fn session(mut self, session: Session) -> Self {
        self.session = Some(session);
        self
    }

    /// `None` turns compaction off.
    pub fn compaction(mut self, settings: Option<CompactionSettings>) -> Self {
        self.compaction = settings;
        self
    }

    /// Who writes compaction summaries; the agent's own models by default.
    pub fn summarizer(mut self, models: Arc<RoleModels>) -> Self {
        self.summarizer = Some(models);
        self
    }

    pub fn approver(mut self, approver: Arc<dyn Approver>) -> Self {
        self.approver = Some(approver);
        self
    }

    pub fn steering_mode(mut self, mode: DeliveryMode) -> Self {
        self.steering_mode = mode;
        self
    }

    pub fn follow_up_mode(mut self, mode: DeliveryMode) -> Self {
        self.follow_up_mode = mode;
        self
    }

    pub fn build(self) -> Agent {
        let session = self.session.unwrap_or_else(|| Session::in_memory(""));
        let restored = session.context();
        let shared = Arc::new(Shared {
            session: Mutex::new(session),
            subscribers: Mutex::new(Vec::new()),
            persist_error: Mutex::new(None),
        });
        let compactor = self.compaction.map(|settings| {
            Arc::new(Compactor {
                shared: shared.clone(),
                settings,
                summarizer: self.summarizer.unwrap_or_else(|| self.models.clone()),
                main: self.models.clone(),
                max_output: self.options.max_tokens,
                usage_floor: Mutex::new(restored.usage_floor),
            })
        });
        Agent {
            context: AgentContext {
                system: self.system,
                messages: restored.messages,
                tools: self.tools,
            },
            models: self.models,
            options: self.options,
            approver: self.approver,
            compactor,
            handle: AgentHandle {
                steering: Arc::new(MessageQueue::new(self.steering_mode)),
                follow_up: Arc::new(MessageQueue::new(self.follow_up_mode)),
                cancel: Arc::new(Mutex::new(CancellationToken::new())),
            },
            shared,
        }
    }
}

pub struct Agent {
    context: AgentContext,
    models: Arc<RoleModels>,
    options: RequestOptions,
    approver: Option<Arc<dyn Approver>>,
    compactor: Option<Arc<Compactor>>,
    handle: AgentHandle,
    shared: Arc<Shared>,
}

impl Agent {
    pub fn builder(models: Arc<RoleModels>) -> AgentBuilder {
        AgentBuilder {
            models,
            system: Vec::new(),
            tools: Vec::new(),
            options: RequestOptions::default(),
            session: None,
            compaction: Some(CompactionSettings::default()),
            summarizer: None,
            approver: None,
            steering_mode: DeliveryMode::default(),
            follow_up_mode: DeliveryMode::default(),
        }
    }

    pub fn handle(&self) -> AgentHandle {
        self.handle.clone()
    }

    /// Every event from now on, in order.
    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<AgentEvent> {
        let (sender, receiver) = mpsc::unbounded_channel();
        lock(&self.shared.subscribers).push(sender);
        receiver
    }

    /// The conversation as the next model call will see it.
    pub fn messages(&self) -> &[AgentMessage] {
        &self.context.messages
    }

    pub fn context(&self) -> &AgentContext {
        &self.context
    }

    pub fn session(&self) -> MutexGuard<'_, Session> {
        lock(&self.shared.session)
    }

    pub fn models(&self) -> &Arc<RoleModels> {
        &self.models
    }

    pub fn ledger(&self) -> &Arc<CostLedger> {
        self.models.ledger()
    }

    /// Sends a message and runs until the agent stops. Returns the messages
    /// the run added.
    pub async fn prompt(
        &mut self,
        message: impl Into<AgentMessage>,
    ) -> Result<Vec<AgentMessage>, AgentError> {
        let cancel = self.handle.begin_run();
        let config = self.loop_config();
        let shared = self.shared.clone();
        let emit = move |event: AgentEvent| shared.emit(event);
        let added = agent_loop::run(
            &mut self.context,
            vec![message.into()],
            &config,
            &cancel,
            &emit,
        )
        .await;
        self.finish(added)
    }

    /// Runs from the conversation as it is: after a resumed session that
    /// ended on a user message, or on tool calls that never got results.
    pub async fn continue_run(&mut self) -> Result<Vec<AgentMessage>, AgentError> {
        let resumable = match self.context.messages.last() {
            Some(AgentMessage::User { .. } | AgentMessage::ToolResult { .. }) => true,
            Some(AgentMessage::Assistant { .. }) => {
                unpaired_tool_call_tail(&self.context.messages).is_some()
            }
            _ => false,
        };
        if !resumable {
            return Err(AgentError::NothingToContinue);
        }
        let cancel = self.handle.begin_run();
        let config = self.loop_config();
        let shared = self.shared.clone();
        let emit = move |event: AgentEvent| shared.emit(event);
        let added = agent_loop::run_continue(&mut self.context, &config, &cancel, &emit).await;
        self.finish(added)
    }

    fn loop_config(&self) -> LoopConfig {
        LoopConfig {
            models: self.models.clone(),
            options: self.options.clone(),
            steering: self.handle.steering.clone(),
            follow_up: self.handle.follow_up.clone(),
            approver: self.approver.clone(),
            before_model_call: self
                .compactor
                .clone()
                .map(|compactor| compactor as Arc<dyn BeforeModelCall>),
        }
    }

    fn finish(&self, added: Vec<AgentMessage>) -> Result<Vec<AgentMessage>, AgentError> {
        match lock(&self.shared.persist_error).take() {
            Some(error) => Err(AgentError::Session(error)),
            None => Ok(added),
        }
    }
}
