//! The agent loop, ported from omp's `packages/agent/src/agent-loop.ts`:
//! model turn → tool calls → results → next turn, until the model stops and
//! no steering or follow-up is queued.
//!
//! Left out from omp: the coding-agent guards (Harmony and DSML leak
//! recovery, soft tool requirements, speculative tool execution, intent
//! tracing, the process-wide pause gate, deadlines and telemetry spans).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::future::{BoxFuture, join_all};
use moru_llm::retry::{self, Flag};
use moru_llm::{
    AssistantMessage, CacheRetention, Effort, Message, Part, Request, StopReason, ToolCall,
    ToolChoice, ToolResult,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::event::AgentEvent;
use crate::message::AgentMessage;
use crate::model::{RoleModels, TurnEvent, ensure_unique_tool_call_ids};
use crate::queue::MessageQueue;
use crate::time::now_ms;
use crate::tool::{AgentTool, Approval, ApprovalPolicy, Concurrency, PreparedCall, ToolOutput};

/// What the model sees: system prompt, conversation and tools.
#[derive(Clone, Default)]
pub struct AgentContext {
    pub system: Vec<String>,
    pub messages: Vec<AgentMessage>,
    pub tools: Vec<Arc<dyn AgentTool>>,
}

/// Request knobs that stay the same across turns.
#[derive(Clone, Debug, Default)]
pub struct RequestOptions {
    pub reasoning: Option<Effort>,
    pub disable_reasoning: bool,
    pub max_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub tool_choice: Option<ToolChoice>,
    pub session_id: Option<String>,
    pub cache_retention: CacheRetention,
}

/// Runs before every model call with the context about to be sent; the
/// agent compacts here.
pub trait BeforeModelCall: Send + Sync {
    fn before_model_call<'a>(
        &'a self,
        context: &'a mut AgentContext,
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, ()>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalRequest {
    pub tool_call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub approval: Approval,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    Allow,
    Deny { reason: Option<String> },
}

/// Decides whether a call may run: the user, a policy, or both. Without one,
/// every call runs except those whose tool denies them.
pub trait Approver: Send + Sync {
    fn approve(&self, request: ApprovalRequest) -> BoxFuture<'_, ApprovalDecision>;
}

#[derive(Clone)]
pub struct LoopConfig {
    pub models: Arc<RoleModels>,
    pub options: RequestOptions,
    pub steering: Arc<MessageQueue>,
    pub follow_up: Arc<MessageQueue>,
    pub approver: Option<Arc<dyn Approver>>,
    pub before_model_call: Option<Arc<dyn BeforeModelCall>>,
}

/// Where events go. Called in order, from the loop's task.
pub type Emit<'a> = &'a (dyn Fn(AgentEvent) + Send + Sync);

const EMPTY_ERROR_TOOL_RESULT_TEXT: &str = "Tool failed with no output.";
const ABORTED_TEXT: &str = "Request was aborted";

/// Starts a run with new prompts (omp `agentLoop`). Returns the messages the
/// run added, prompts included.
pub async fn run(
    context: &mut AgentContext,
    prompts: Vec<AgentMessage>,
    config: &LoopConfig,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Vec<AgentMessage> {
    emit(AgentEvent::AgentStart);
    context.messages.extend(prompts.iter().cloned());
    run_loop(context, prompts.clone(), prompts, config, cancel, emit).await
}

/// Continues from the context as it is (omp `agentLoopContinue`): after a
/// user message, or to run the tool calls of an assistant turn whose results
/// are missing.
pub async fn run_continue(
    context: &mut AgentContext,
    config: &LoopConfig,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Vec<AgentMessage> {
    emit(AgentEvent::AgentStart);
    run_loop(context, Vec::new(), Vec::new(), config, cancel, emit).await
}

/// The trailing assistant turn whose tool calls have no results yet.
pub fn unpaired_tool_call_tail(messages: &[AgentMessage]) -> Option<&AssistantMessage> {
    let assistant = messages.last()?.as_assistant()?;
    let runnable = matches!(
        assistant.stop_reason,
        StopReason::ToolUse | StopReason::Stop
    );
    (runnable && assistant.tool_calls().next().is_some()).then_some(assistant)
}

fn emit_inputs(messages: Vec<AgentMessage>, emit: Emit<'_>) {
    for message in messages {
        emit(AgentEvent::MessageStart {
            message: message.clone(),
        });
        emit(AgentEvent::MessageEnd { message });
    }
}

async fn run_loop(
    context: &mut AgentContext,
    mut new_messages: Vec<AgentMessage>,
    mut to_emit: Vec<AgentMessage>,
    config: &LoopConfig,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Vec<AgentMessage> {
    let mut pending = if cancel.is_cancelled() {
        Vec::new()
    } else {
        config.steering.take()
    };

    // Calls whose results were stripped (a crash, a retried tool turn) run
    // before the first model call. Steering waits: a message between the
    // calls and their results would break the provider's pairing.
    if let Some(tail) = unpaired_tool_call_tail(&context.messages).cloned() {
        emit(AgentEvent::TurnStart);
        emit_inputs(std::mem::take(&mut to_emit), emit);
        let results = execute_tool_calls(context, &tail, config, cancel, emit).await;
        context.messages.extend(results.iter().cloned());
        new_messages.extend(results.iter().cloned());
        emit(AgentEvent::TurnEnd {
            message: AgentMessage::Assistant {
                message: tail,
                timestamp: now_ms(),
            },
            tool_results: results,
        });
    }

    loop {
        let mut more_tool_calls = true;
        while more_tool_calls || !pending.is_empty() {
            let mut turn_inputs = std::mem::take(&mut to_emit);
            for message in pending.drain(..) {
                context.messages.push(message.clone());
                new_messages.push(message.clone());
                turn_inputs.push(message);
            }
            emit(AgentEvent::TurnStart);
            emit_inputs(turn_inputs, emit);

            if cancel.is_cancelled() {
                let message = aborted_before_model(context, config, emit);
                new_messages.push(message.clone());
                emit(AgentEvent::TurnEnd {
                    message,
                    tool_results: Vec::new(),
                });
                emit(AgentEvent::AgentEnd {
                    messages: new_messages.clone(),
                });
                return new_messages;
            }
            if let Some(hook) = &config.before_model_call {
                hook.before_model_call(context, cancel).await;
            }

            let message = stream_assistant_response(context, config, cancel, emit).await;
            new_messages.push(message.clone());
            let AgentMessage::Assistant {
                message: assistant, ..
            } = &message
            else {
                unreachable!("stream_assistant_response returns an assistant message")
            };
            let calls: Vec<ToolCall> = assistant.tool_calls().cloned().collect();

            if matches!(
                assistant.stop_reason,
                StopReason::Error | StopReason::Aborted
            ) {
                let reason = if assistant.stop_reason == StopReason::Aborted {
                    Synthetic::Aborted
                } else {
                    Synthetic::Error
                };
                let results: Vec<AgentMessage> = calls
                    .iter()
                    .map(|call| {
                        emit_synthetic(call, reason, assistant.error_message.as_deref(), emit)
                    })
                    .collect();
                context.messages.extend(results.iter().cloned());
                new_messages.extend(results.iter().cloned());
                emit(AgentEvent::TurnEnd {
                    message,
                    tool_results: results,
                });
                emit(AgentEvent::AgentEnd {
                    messages: new_messages.clone(),
                });
                return new_messages;
            }

            let runnable = matches!(
                assistant.stop_reason,
                StopReason::ToolUse | StopReason::Stop
            );
            more_tool_calls = runnable && !calls.is_empty();
            let mut results = Vec::new();
            if more_tool_calls {
                results = execute_tool_calls(context, assistant, config, cancel, emit).await;
            } else if !calls.is_empty() {
                // A turn cut off by its output limit leaves truncated
                // arguments: answer every call and let the model try again.
                let length = assistant.stop_reason == StopReason::Length;
                let reason = if length {
                    Synthetic::Length
                } else {
                    Synthetic::Skipped
                };
                results = calls
                    .iter()
                    .map(|call| emit_synthetic(call, reason, None, emit))
                    .collect();
                more_tool_calls = length;
            }
            context.messages.extend(results.iter().cloned());
            new_messages.extend(results.iter().cloned());
            emit(AgentEvent::TurnEnd {
                message,
                tool_results: results,
            });
            pending = if cancel.is_cancelled() {
                Vec::new()
            } else {
                config.steering.take()
            };
        }

        if cancel.is_cancelled() {
            break;
        }
        let mut late = config.steering.take();
        late.extend(config.follow_up.take());
        if late.is_empty() {
            break;
        }
        pending = late;
    }

    emit(AgentEvent::AgentEnd {
        messages: new_messages.clone(),
    });
    new_messages
}

fn aborted_before_model(
    context: &mut AgentContext,
    config: &LoopConfig,
    emit: Emit<'_>,
) -> AgentMessage {
    let model = config.models.current().client.model();
    let mut assistant = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
    assistant.stop_reason = StopReason::Aborted;
    assistant.error_message = Some(ABORTED_TEXT.into());
    assistant.error_id = Some(retry::create(Flag::ABORT));
    let message = AgentMessage::Assistant {
        message: assistant,
        timestamp: now_ms(),
    };
    context.messages.push(message.clone());
    emit(AgentEvent::MessageStart {
        message: message.clone(),
    });
    emit(AgentEvent::MessageEnd {
        message: message.clone(),
    });
    message
}

fn build_request(context: &AgentContext, options: &RequestOptions) -> Request {
    let messages: Vec<Message> = context
        .messages
        .iter()
        .filter_map(AgentMessage::to_llm)
        .collect();
    let tools = (!context.tools.is_empty()).then(|| {
        context
            .tools
            .iter()
            .map(|tool| tool.spec().to_llm())
            .collect()
    });
    Request {
        system: context.system.clone(),
        messages,
        tools,
        reasoning: options.reasoning,
        disable_reasoning: options.disable_reasoning,
        max_tokens: options.max_tokens,
        temperature: options.temperature,
        top_p: options.top_p,
        tool_choice: options.tool_choice.clone(),
        session_id: options.session_id.clone(),
        cache_retention: options.cache_retention,
        ..Request::default()
    }
}

async fn stream_assistant_response(
    context: &mut AgentContext,
    config: &LoopConfig,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> AgentMessage {
    let request = build_request(context, &config.options);
    let mut started = false;
    let mut assistant = {
        let mut on_event = |event: TurnEvent<'_>| match event {
            TurnEvent::Started(model) => {
                started = true;
                emit(AgentEvent::MessageStart {
                    message: AgentMessage::Assistant {
                        message: AssistantMessage::new(
                            model.protocol.clone(),
                            &model.provider,
                            &model.id,
                        ),
                        timestamp: now_ms(),
                    },
                });
            }
            TurnEvent::Delta(event) => emit(AgentEvent::MessageUpdate { event }),
            TurnEvent::Retry(notice) => {
                started = false;
                emit(AgentEvent::Retry(notice));
            }
        };
        config
            .models
            .run_turn(request, "turn", cancel, &mut on_event)
            .await
    };
    ensure_unique_tool_call_ids(&mut assistant);
    let message = AgentMessage::Assistant {
        message: assistant,
        timestamp: now_ms(),
    };
    context.messages.push(message.clone());
    if !started {
        emit(AgentEvent::MessageStart {
            message: message.clone(),
        });
    }
    emit(AgentEvent::MessageEnd {
        message: message.clone(),
    });
    message
}

/// Why a call got a result without running (omp `SyntheticToolResultDetails`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Synthetic {
    Aborted,
    Error,
    Skipped,
    Length,
}

/// omp `createSyntheticToolResultMessage`.
fn synthetic_result(call: &ToolCall, reason: Synthetic, error: Option<&str>) -> AgentMessage {
    let text = match reason {
        Synthetic::Aborted => "Tool execution was aborted",
        Synthetic::Length => {
            "Tool call was not executed because the assistant hit its output token limit (stop_reason: length) before the arguments could complete; the recorded arguments are truncated and unsafe to run. Do NOT retry by re-emitting the same large payload — split the work into several smaller tool calls"
        }
        Synthetic::Skipped => "Tool call was not executed because the assistant ended its turn",
        Synthetic::Error => {
            "Tool call was not executed because the provider stream ended with an error before the tool could run"
        }
    };
    let source = match reason {
        Synthetic::Aborted => "assistant_stop_aborted",
        Synthetic::Error => "assistant_stop_error",
        Synthetic::Skipped => "assistant_stop_skipped",
        Synthetic::Length => "assistant_stop_length",
    };
    let mut details = json!({ "__synthetic": true, "source": source, "executed": false });
    if let (Synthetic::Error, Some(error)) = (reason, error) {
        details["upstreamError"] = error.into();
    }
    AgentMessage::ToolResult {
        result: ToolResult {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            content: vec![Part::Text(match error {
                Some(error) => format!("{text}: {error}"),
                None => format!("{text}."),
            })],
            is_error: true,
        },
        details: Some(details),
        timestamp: now_ms(),
    }
}

/// omp `createAbortedToolResult`: the result plus the events a real call
/// would have produced.
fn emit_synthetic(
    call: &ToolCall,
    reason: Synthetic,
    error: Option<&str>,
    emit: Emit<'_>,
) -> AgentMessage {
    let message = synthetic_result(call, reason, error);
    if let AgentMessage::ToolResult {
        result, details, ..
    } = &message
    {
        emit(AgentEvent::ToolExecutionStart {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args: Value::Object(call.arguments.clone()),
        });
        emit(AgentEvent::ToolExecutionEnd {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            result: ToolOutput {
                content: result.content.clone(),
                details: details.clone(),
                is_error: true,
            },
            is_error: true,
        });
    }
    emit(AgentEvent::MessageStart {
        message: message.clone(),
    });
    emit(AgentEvent::MessageEnd {
        message: message.clone(),
    });
    message
}

/// omp `createSkippedToolResult` for queued user steering.
fn skipped_output(execution_started: bool) -> ToolOutput {
    let details = if execution_started {
        json!({ "__interrupted": true, "source": "interrupt_skipped", "execution": "started" })
    } else {
        json!({ "__synthetic": true, "source": "interrupt_skipped", "executed": false })
    };
    ToolOutput {
        details: Some(details),
        ..ToolOutput::error(
            "Skipped due to queued user message. Do not count this skipped result as completed work or verification. After the queued message is handled on the next step, retry the skipped tool if it is still needed.",
        )
    }
}

fn aborted_output() -> ToolOutput {
    ToolOutput::error(format!(
        "Tool was not executed because the run was aborted: {ABORTED_TEXT}."
    ))
}

enum Prepared {
    Ready(PreparedCall),
    Invalid(String),
    Blocked(String),
}

/// Results of one batch, flushed to the conversation in call order as the
/// calls finish (omp `flushResultMessages`).
struct ResultSlots<'e> {
    calls: Vec<ToolCall>,
    state: Mutex<SlotState>,
    emit: Emit<'e>,
}

struct SlotState {
    results: Vec<Option<AgentMessage>>,
    started: Vec<bool>,
    flushed: usize,
}

impl ResultSlots<'_> {
    fn lock(&self) -> std::sync::MutexGuard<'_, SlotState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn start(&self, index: usize) {
        self.lock().started[index] = true;
        let call = &self.calls[index];
        (self.emit)(AgentEvent::ToolExecutionStart {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args: Value::Object(call.arguments.clone()),
        });
    }

    fn has_result(&self, index: usize) -> bool {
        self.lock().results[index].is_some()
    }

    fn finish(&self, index: usize, mut output: ToolOutput) {
        if output.is_error && output.content.is_empty() {
            output
                .content
                .push(Part::Text(EMPTY_ERROR_TOOL_RESULT_TEXT.into()));
        }
        let call = &self.calls[index];
        if !self.lock().started[index] {
            self.start(index);
        }
        (self.emit)(AgentEvent::ToolExecutionEnd {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            result: output.clone(),
            is_error: output.is_error,
        });
        let message = AgentMessage::ToolResult {
            result: ToolResult {
                tool_call_id: call.id.clone(),
                tool_name: call.name.clone(),
                content: output.content,
                is_error: output.is_error,
            },
            details: output.details,
            timestamp: now_ms(),
        };
        let mut ready = Vec::new();
        {
            let mut state = self.lock();
            state.results[index] = Some(message);
            while let Some(Some(next)) = state.results.get(state.flushed) {
                ready.push(next.clone());
                state.flushed += 1;
            }
        }
        for message in ready {
            (self.emit)(AgentEvent::MessageStart {
                message: message.clone(),
            });
            (self.emit)(AgentEvent::MessageEnd { message });
        }
    }
}

/// Validates, approves and runs the tool calls of one assistant turn (omp
/// `executeToolCalls`). Shared calls run together; an exclusive call waits
/// for everything before it and holds back everything after it. Steering
/// that arrives meanwhile cancels the interruptible calls; the rest finish.
async fn execute_tool_calls(
    context: &AgentContext,
    assistant: &AssistantMessage,
    config: &LoopConfig,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Vec<AgentMessage> {
    let calls: Vec<ToolCall> = assistant.tool_calls().cloned().collect();
    let mut prepared = Vec::with_capacity(calls.len());
    for call in &calls {
        prepared.push(prepare_call(context, call, config, cancel).await);
    }

    let slots = ResultSlots {
        state: Mutex::new(SlotState {
            results: vec![None; calls.len()],
            started: vec![false; calls.len()],
            flushed: 0,
        }),
        calls,
        emit,
    };
    let interrupt = cancel.child_token();
    let interrupted = AtomicBool::new(false);

    let mut segments: Vec<Vec<(usize, Prepared)>> = Vec::new();
    let mut shared_open = false;
    for (index, call) in prepared.into_iter().enumerate() {
        let exclusive =
            matches!(&call, Prepared::Ready(ready) if ready.concurrency == Concurrency::Exclusive);
        if exclusive {
            segments.push(vec![(index, call)]);
            shared_open = false;
            continue;
        }
        if !shared_open {
            segments.push(Vec::new());
            shared_open = true;
        }
        if let Some(segment) = segments.last_mut() {
            segment.push((index, call));
        }
    }

    let batch_done = CancellationToken::new();
    let batch = async {
        for segment in segments {
            join_all(segment.into_iter().map(|(index, call)| {
                run_tool(index, call, &slots, cancel, &interrupt, &interrupted)
            }))
            .await;
        }
        batch_done.cancel();
    };
    let watch = async {
        tokio::select! {
            _ = batch_done.cancelled() => {}
            _ = config.steering.wait_pending() => {
                interrupted.store(true, Ordering::SeqCst);
                interrupt.cancel();
            }
        }
    };
    tokio::join!(batch, watch);

    for index in 0..slots.calls.len() {
        if !slots.has_result(index) {
            slots.finish(index, skipped_output(false));
        }
    }
    slots
        .state
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .results
        .into_iter()
        .flatten()
        .collect()
}

async fn prepare_call(
    context: &AgentContext,
    call: &ToolCall,
    config: &LoopConfig,
    cancel: &CancellationToken,
) -> Prepared {
    let Some(tool) = context
        .tools
        .iter()
        .find(|tool| tool.spec().name == call.name)
    else {
        return Prepared::Invalid(format!("Tool {} not found", call.name));
    };
    let ready = match tool.prepare(&call.arguments) {
        Ok(ready) => ready,
        Err(message) => return Prepared::Invalid(message),
    };
    let blocked = |reason: Option<String>| {
        Prepared::Blocked(reason.unwrap_or_else(|| "Tool execution was blocked".into()))
    };
    if ready.approval.policy == Some(ApprovalPolicy::Deny) {
        return blocked(ready.approval.reason.clone());
    }
    let Some(approver) = &config.approver else {
        return Prepared::Ready(ready);
    };
    let request = ApprovalRequest {
        tool_call_id: call.id.clone(),
        tool_name: call.name.clone(),
        arguments: Value::Object(call.arguments.clone()),
        approval: ready.approval.clone(),
    };
    let decision = tokio::select! {
        decision = approver.approve(request) => decision,
        _ = cancel.cancelled() => return Prepared::Ready(ready),
    };
    match decision {
        ApprovalDecision::Allow => Prepared::Ready(ready),
        ApprovalDecision::Deny { reason } => blocked(reason),
    }
}

async fn run_tool(
    index: usize,
    call: Prepared,
    slots: &ResultSlots<'_>,
    cancel: &CancellationToken,
    interrupt: &CancellationToken,
    interrupted: &AtomicBool,
) {
    let ready = match call {
        Prepared::Invalid(message) => {
            let details = json!({ "isError": true, "error": message });
            slots.finish(index, ToolOutput::error(message).with_details(details));
            return;
        }
        Prepared::Blocked(reason) => {
            slots.start(index);
            slots.finish(index, ToolOutput::error(reason));
            return;
        }
        Prepared::Ready(ready) => ready,
    };
    if ready.interruptible && interrupted.load(Ordering::SeqCst) {
        return; // answered as skipped once the batch settles
    }
    if cancel.is_cancelled() {
        slots.finish(index, aborted_output());
        return;
    }
    slots.start(index);
    let token = if ready.interruptible {
        interrupt.child_token()
    } else {
        cancel.child_token()
    };
    let call = &slots.calls[index];
    let (updates, mut updated) = tokio::sync::mpsc::unbounded_channel();
    let sink: crate::tool::UpdateSink = Arc::new(move |partial| {
        let _ = updates.send(partial);
    });
    let running = (ready.run)(call.id.clone(), token.clone(), sink);
    tokio::pin!(running);
    let forward = |partial: ToolOutput| {
        (slots.emit)(AgentEvent::ToolExecutionUpdate {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args: Value::Object(call.arguments.clone()),
            partial,
        });
    };
    let outcome = loop {
        tokio::select! {
            biased;
            Some(partial) = updated.recv() => forward(partial),
            outcome = &mut running => break outcome,
        }
    };
    while let Ok(partial) = updated.try_recv() {
        forward(partial);
    }
    let output = match outcome {
        Ok(output) => output,
        Err(error) => {
            // An interruptible call that gave up because steering arrived
            // reports as skipped: it may have done part of its work.
            if ready.interruptible
                && token.is_cancelled()
                && interrupted.load(Ordering::SeqCst)
                && !cancel.is_cancelled()
            {
                slots.finish(index, skipped_output(true));
                return;
            }
            ToolOutput::error(error.0)
        }
    };
    slots.finish(index, output);
}
