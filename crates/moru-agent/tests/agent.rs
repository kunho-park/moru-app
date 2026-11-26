//! The agent loop against a scripted model: no network, no credentials.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moru_agent::scripted::{ScriptedClient, ScriptedToolCall, ScriptedTurn};
use moru_agent::{
    Agent, AgentEvent, AgentMessage, CompactionSettings, Concurrency, EntryKind, ModelClient,
    ModelSlot, RetryPolicy, RoleModels, Session, Threshold, ToolError, ToolOutput, TypedTool,
    UpdateSink, typed,
};
use moru_llm::{Block, Message, Part, StopReason, UserContent};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

// ---- tools ------------------------------------------------------------------

#[derive(Deserialize, JsonSchema)]
struct AddParams {
    a: i64,
    b: i64,
}

struct Add;

impl TypedTool for Add {
    type Params = AddParams;

    fn name(&self) -> &str {
        "add"
    }

    fn description(&self) -> &str {
        "Adds two integers."
    }

    async fn execute(
        &self,
        _id: String,
        params: AddParams,
        _cancel: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        on_update(ToolOutput::text("adding…"));
        Ok(ToolOutput::text((params.a + params.b).to_string()))
    }
}

#[derive(Default)]
struct Tracker {
    active: AtomicUsize,
    log: Mutex<Vec<String>>,
}

impl Tracker {
    fn note(&self, line: String) {
        self.log.lock().unwrap().push(line);
    }

    fn position(&self, line: &str) -> usize {
        let log = self.log.lock().unwrap();
        log.iter()
            .position(|entry| entry == line)
            .unwrap_or_else(|| panic!("`{line}` not in {log:?}"))
    }
}

#[derive(Deserialize, JsonSchema)]
struct ProbeParams {
    label: String,
}

/// Logs when each call starts and ends, and how many ran at once.
struct Probe {
    name: &'static str,
    exclusive: bool,
    tracker: Arc<Tracker>,
}

impl TypedTool for Probe {
    type Params = ProbeParams;

    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "Takes a moment."
    }

    fn concurrency(&self, _params: &ProbeParams) -> Concurrency {
        if self.exclusive {
            Concurrency::Exclusive
        } else {
            Concurrency::Shared
        }
    }

    async fn execute(
        &self,
        _id: String,
        params: ProbeParams,
        _cancel: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        let running = self.tracker.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.tracker
            .note(format!("{} start ({running} running)", params.label));
        tokio::time::sleep(Duration::from_millis(60)).await;
        self.tracker.active.fetch_sub(1, Ordering::SeqCst);
        self.tracker.note(format!("{} end", params.label));
        Ok(ToolOutput::text(params.label))
    }
}

#[derive(Deserialize, JsonSchema)]
struct WaitParams {
    ms: u64,
}

/// Waits, and gives up when its cancel signal fires.
struct Wait {
    name: &'static str,
    interruptible: bool,
}

impl TypedTool for Wait {
    type Params = WaitParams;

    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "Waits for a while."
    }

    fn interruptible(&self, _params: &WaitParams) -> bool {
        self.interruptible
    }

    async fn execute(
        &self,
        _id: String,
        params: WaitParams,
        cancel: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(params.ms)) => {
                Ok(ToolOutput::text(format!("{} done", self.name)))
            }
            _ = cancel.cancelled() => Err(ToolError::from("cancelled")),
        }
    }
}

// ---- helpers ----------------------------------------------------------------

fn client(provider: &str, window: Option<u64>, turns: Vec<ScriptedTurn>) -> Arc<ScriptedClient> {
    Arc::new(ScriptedClient::new(
        ScriptedClient::model(provider, "m1", window),
        turns,
    ))
}

fn role(client: &Arc<ScriptedClient>) -> Arc<RoleModels> {
    Arc::new(RoleModels::new(
        "default",
        ModelSlot::new(client.clone() as Arc<dyn ModelClient>),
    ))
}

fn drain(events: &mut UnboundedReceiver<AgentEvent>) -> Vec<AgentEvent> {
    let mut all = Vec::new();
    while let Ok(event) = events.try_recv() {
        all.push(event);
    }
    all
}

fn tool_result(message: &AgentMessage) -> (&str, String, bool) {
    match message {
        AgentMessage::ToolResult { result, .. } => (
            result.tool_name.as_str(),
            result
                .content
                .iter()
                .map(|part| match part {
                    Part::Text(text) => text.as_str(),
                    Part::Image { .. } => "",
                })
                .collect(),
            result.is_error,
        ),
        other => panic!("not a tool result: {other:?}"),
    }
}

fn message_text(message: &Message) -> String {
    let parts = |parts: &[Part]| -> String {
        parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.as_str(),
                Part::Image { .. } => "",
            })
            .collect()
    };
    match message {
        Message::User(UserContent::Text(text)) => text.clone(),
        Message::User(UserContent::Parts(list)) => parts(list),
        Message::Assistant(assistant) => assistant.text(),
        Message::ToolResult(result) => parts(&result.content),
    }
}

fn assistant(message: &AgentMessage) -> &moru_llm::AssistantMessage {
    message.as_assistant().expect("an assistant message")
}

// ---- tests ------------------------------------------------------------------

#[tokio::test]
async fn tool_turns_run_until_the_model_answers() {
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn::tool_calls([
                ScriptedToolCall::new("add", json!({ "a": 1, "b": 2 })),
                ScriptedToolCall::new("add", json!({ "a": "one" })),
                ScriptedToolCall::new("subtract", json!({})),
            ]),
            ScriptedTurn::text("1 + 2 = 3"),
        ],
    );
    let mut agent = Agent::builder(role(&model))
        .system("You add numbers.")
        .tool(typed(Add))
        .build();
    let mut events = agent.subscribe();
    let added = agent.prompt("What is 1 + 2?").await.unwrap();

    let roles: Vec<&str> = added.iter().map(AgentMessage::role).collect();
    assert_eq!(
        roles,
        [
            "user",
            "assistant",
            "toolResult",
            "toolResult",
            "toolResult",
            "assistant"
        ]
    );
    assert_eq!(tool_result(&added[2]), ("add", "3".into(), false));
    let (_, invalid, is_error) = tool_result(&added[3]);
    assert!(is_error);
    assert!(
        invalid.starts_with("Validation failed for tool \"add\":\n"),
        "{invalid}"
    );
    assert!(invalid.contains("\"a\": \"one\""), "{invalid}");
    assert_eq!(
        tool_result(&added[4]),
        ("subtract", "Tool subtract not found".into(), true)
    );
    assert_eq!(assistant(&added[5]).text(), "1 + 2 = 3");

    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    let tools = requests[0].tools.as_ref().unwrap();
    assert_eq!(tools[0].name, "add");
    assert_eq!(tools[0].parameters["required"], json!(["a", "b"]));
    assert_eq!(requests[0].system, ["You add numbers."]);
    // The second turn sees the call and all three results, errors included.
    assert_eq!(requests[1].messages.len(), 5);
    assert_eq!(message_text(&requests[1].messages[2]), "3");
    assert!(message_text(&requests[1].messages[3]).starts_with("Validation failed"));

    let events = drain(&mut events);
    assert_eq!(events.first(), Some(&AgentEvent::AgentStart));
    assert!(
        matches!(events.last(), Some(AgentEvent::AgentEnd { messages }) if messages.len() == 6)
    );
    let turns = events
        .iter()
        .filter(|event| matches!(event, AgentEvent::TurnStart))
        .count();
    assert_eq!(turns, 2);
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::ToolExecutionUpdate { partial, .. } if partial.text_content() == "adding…"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::MessageUpdate {
            event: moru_llm::Event::TextDelta { .. }
        }
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_calls_overlap_and_an_exclusive_call_runs_alone() {
    let tracker = Arc::new(Tracker::default());
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn::tool_calls([
                ScriptedToolCall::new("probe", json!({ "label": "A" })),
                ScriptedToolCall::new("probe", json!({ "label": "B" })),
                ScriptedToolCall::new("lock", json!({ "label": "X" })),
                ScriptedToolCall::new("probe", json!({ "label": "C" })),
            ]),
            ScriptedTurn::text("done"),
        ],
    );
    let mut agent = Agent::builder(role(&model))
        .tool(typed(Probe {
            name: "probe",
            exclusive: false,
            tracker: tracker.clone(),
        }))
        .tool(typed(Probe {
            name: "lock",
            exclusive: true,
            tracker: tracker.clone(),
        }))
        .build();
    let added = agent.prompt("go").await.unwrap();

    // A and B start together; X waits for both and runs alone; C waits for X.
    let a_end = tracker.position("A end");
    let b_end = tracker.position("B end");
    assert!(tracker.position("B start (2 running)") < a_end);
    let x_start = tracker.position("X start (1 running)");
    assert!(x_start > a_end && x_start > b_end);
    assert!(tracker.position("C start (1 running)") > tracker.position("X end"));

    // Results keep the order of the calls.
    let labels: Vec<String> = added[2..6]
        .iter()
        .map(|message| tool_result(message).1)
        .collect();
    assert_eq!(labels, ["A", "B", "X", "C"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn steering_stops_interruptible_calls_and_lands_before_the_next_turn() {
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn::tool_calls([
                ScriptedToolCall::new("wait", json!({ "ms": 10_000 })),
                ScriptedToolCall::new("work", json!({ "ms": 150 })),
            ]),
            ScriptedTurn::text("Stopped waiting."),
        ],
    );
    let mut agent = Agent::builder(role(&model))
        .tool(typed(Wait {
            name: "wait",
            interruptible: true,
        }))
        .tool(typed(Wait {
            name: "work",
            interruptible: false,
        }))
        .build();
    let handle = agent.handle();
    let mut events = agent.subscribe();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let AgentEvent::ToolExecutionStart { tool_name, .. } = event
                && tool_name == "wait"
            {
                handle.steer("Never mind, don't wait.");
            }
        }
    });

    let started = Instant::now();
    let added = agent.prompt("Wait ten seconds, then work.").await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));

    let roles: Vec<&str> = added.iter().map(AgentMessage::role).collect();
    assert_eq!(
        roles,
        [
            "user",
            "assistant",
            "toolResult",
            "toolResult",
            "user",
            "assistant"
        ]
    );
    let (_, skipped, _) = tool_result(&added[2]);
    assert!(
        skipped.starts_with("Skipped due to queued user message."),
        "{skipped}"
    );
    let AgentMessage::ToolResult { details, .. } = &added[2] else {
        unreachable!()
    };
    assert_eq!(details.as_ref().unwrap()["execution"], "started");
    // The call that is not interruptible finished.
    assert_eq!(tool_result(&added[3]), ("work", "work done".into(), false));

    let requests = model.requests();
    let last = requests[1].messages.last().unwrap();
    assert_eq!(message_text(last), "Never mind, don't wait.");
    assert_eq!(assistant(&added[5]).text(), "Stopped waiting.");
}

#[tokio::test(flavor = "multi_thread")]
async fn aborting_cancels_running_tools_and_ends_the_run() {
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn::tool_calls([ScriptedToolCall::new("hang", json!({ "ms": 30_000 }))]),
            ScriptedTurn::text("never sent"),
        ],
    );
    let mut agent = Agent::builder(role(&model))
        .tool(typed(Wait {
            name: "hang",
            interruptible: false,
        }))
        .build();
    let handle = agent.handle();
    let mut events = agent.subscribe();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if matches!(event, AgentEvent::ToolExecutionStart { .. }) {
                handle.abort();
            }
        }
    });

    let started = Instant::now();
    let added = agent.prompt("Hang.").await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(tool_result(&added[2]), ("hang", "cancelled".into(), true));
    let last = assistant(added.last().unwrap());
    assert_eq!(last.stop_reason, StopReason::Aborted);
    assert_eq!(last.error_message.as_deref(), Some("Request was aborted"));
    assert_eq!(model.requests().len(), 1);
    assert_eq!(model.remaining(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn aborting_a_stream_keeps_what_arrived() {
    let model = client(
        "scripted",
        None,
        vec![ScriptedTurn::text("다이아몬드 검").with_delay(30_000)],
    );
    let mut agent = Agent::builder(role(&model)).build();
    let handle = agent.handle();
    let mut events = agent.subscribe();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let AgentEvent::MessageUpdate {
                event: moru_llm::Event::TextEnd { .. },
            } = event
            {
                handle.abort();
            }
        }
    });

    let started = Instant::now();
    let added = agent.prompt("Translate: Diamond Sword").await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    let last = assistant(added.last().unwrap());
    assert_eq!(last.stop_reason, StopReason::Aborted);
    assert_eq!(last.text(), "다이아몬드 검");
    // The partial turn is saved, so a resumed session keeps it.
    assert_eq!(agent.session().context().messages, agent.messages());
}

#[tokio::test]
async fn compaction_fires_at_the_threshold_and_a_resumed_session_starts_from_the_summary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    // A 4,000-token window: the automatic threshold is 2,000 tokens.
    let long_question = format!("Translate these quest lines: {}", "word ".repeat(400));
    let long_answer = "번역 ".repeat(700);
    let summary = "## Goal\n- Translate the quest book\n\n## Next Steps\n1. Check the sum";
    let model = client(
        "scripted",
        Some(4_000),
        vec![
            ScriptedTurn::text(long_answer.clone()).with_usage(500, 1_200),
            ScriptedTurn::tool_calls([ScriptedToolCall::new("add", json!({ "a": 2, "b": 3 }))])
                .with_usage(2_100, 20),
            ScriptedTurn::text(summary),
            ScriptedTurn::text("The sum is 5.").with_usage(300, 10),
        ],
    );
    let mut agent = Agent::builder(role(&model))
        .tool(typed(Add))
        .session(Session::create(&path, "/pack").unwrap())
        .build();
    let mut events = agent.subscribe();

    agent.prompt(long_question.as_str()).await.unwrap();
    assert!(
        !drain(&mut events)
            .iter()
            .any(|event| matches!(event, AgentEvent::CompactionStart { .. })),
        "1,700 tokens is under the threshold"
    );

    agent.prompt("Now add 2 and 3.").await.unwrap();
    let events = drain(&mut events);
    let (context_tokens, threshold) = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::CompactionStart {
                context_tokens,
                threshold,
            } => Some((*context_tokens, *threshold)),
            _ => None,
        })
        .expect("compaction started");
    assert_eq!(threshold, 2_000);
    assert!(context_tokens > 2_000, "{context_tokens}");
    let done = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::CompactionEnd { outcome } => Some(outcome.clone().unwrap()),
            _ => None,
        })
        .expect("compaction ended");
    assert_eq!(done.summary, summary);
    assert_eq!(done.tokens_before, 2_120);

    let requests = model.requests();
    assert_eq!(requests.len(), 4);
    // The summarizer got omp's system prompt and the old history as a transcript.
    let summarizing = &requests[2];
    assert!(summarizing.system[0].starts_with("Summarize user–AI coding-assistant conversations"));
    let prompt = message_text(&summarizing.messages[0]);
    assert!(prompt.starts_with("<conversation>\n[User]: Translate these quest lines:"));
    assert!(prompt.contains("\n\n[Assistant]: 번역 번역"));
    assert!(
        !prompt.contains("Now add 2 and 3."),
        "the kept tail is not summarized"
    );
    assert!(
        prompt.ends_with(
            "include repository state changes (branch, uncommitted changes) if mentioned."
        )
    );
    // The next turn starts from the summary and the kept tail.
    let after = &requests[3].messages;
    assert_eq!(after.len(), 4);
    let lead = message_text(&after[0]);
    assert!(
        lead.starts_with("Prior model work/tool state available."),
        "{lead}"
    );
    assert!(lead.contains(summary));
    assert_eq!(message_text(&after[1]), "Now add 2 and 3.");
    assert_eq!(message_text(&after[3]), "5");

    {
        let session = agent.session();
        let kinds: Vec<&str> = session
            .entries()
            .iter()
            .map(|entry| entry.kind.entry_type())
            .collect();
        assert_eq!(
            kinds,
            [
                "message",
                "message",
                "message",
                "message",
                "message",
                "model_usage",
                "compaction",
                "message"
            ]
        );
    }
    assert_eq!(agent.ledger().by_role()["default"].calls, 4);
    let compaction_calls = agent
        .ledger()
        .records()
        .iter()
        .filter(|record| record.purpose == "compaction")
        .count();
    assert_eq!(compaction_calls, 1);
    drop(agent);

    // Resume from the file: the conversation starts with the summary.
    let session = Session::open(&path).unwrap();
    let context = session.context();
    assert!(matches!(
        &context.messages[0],
        AgentMessage::CompactionSummary { summary: text, tokens_before: 2_120, .. } if text == summary
    ));
    assert_eq!(context.messages.len(), 5);
    assert_eq!(context.usage_floor, 4);

    let resumed_model = client("scripted", Some(4_000), vec![ScriptedTurn::text("Yes, 5.")]);
    let mut resumed = Agent::builder(role(&resumed_model))
        .tool(typed(Add))
        .session(session)
        .build();
    resumed.prompt("Still 5?").await.unwrap();
    let request = &resumed_model.requests()[0];
    assert_eq!(request.messages.len(), 6);
    assert!(message_text(&request.messages[0]).contains(summary));
    assert_eq!(resumed_model.remaining(), 0, "no second compaction");
}

#[tokio::test]
async fn a_model_with_no_known_window_compacts_at_the_roles_own_count() {
    let long_question = format!("Translate these quest lines: {}", "word ".repeat(400));
    let long_answer = "번역 ".repeat(700);
    let summary = "## Goal\n- Translate the quest book";
    let add = || {
        ScriptedTurn::tool_calls([ScriptedToolCall::new("add", json!({ "a": 2, "b": 3 }))])
            .with_usage(2_100, 20)
    };
    // A local or plan model: the catalog knows no window.
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn::text(long_answer.clone()).with_usage(500, 1_200),
            add(),
            ScriptedTurn::text(summary),
            ScriptedTurn::text("The sum is 5.").with_usage(300, 10),
        ],
    );
    let mut agent = Agent::builder(role(&model))
        .tool(typed(Add))
        .compaction(Some(CompactionSettings {
            threshold: Threshold::Tokens(2_000),
            ..CompactionSettings::default()
        }))
        .build();
    let mut events = agent.subscribe();
    agent.prompt(long_question.as_str()).await.unwrap();
    agent.prompt("Now add 2 and 3.").await.unwrap();
    let events = drain(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::CompactionStart {
            threshold: 2_000,
            ..
        }
    )));
    let done = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::CompactionEnd { outcome } => Some(outcome.clone().unwrap()),
            _ => None,
        })
        .expect("compaction ended");
    assert_eq!(done.summary, summary);
    assert_eq!(model.remaining(), 0);

    // The automatic point is a share of the window: without one, never.
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn::text(long_answer).with_usage(500, 1_200),
            add(),
            ScriptedTurn::text("The sum is 5.").with_usage(300, 10),
        ],
    );
    let mut agent = Agent::builder(role(&model)).tool(typed(Add)).build();
    let mut events = agent.subscribe();
    agent.prompt(long_question.as_str()).await.unwrap();
    agent.prompt("Now add 2 and 3.").await.unwrap();
    assert!(
        !drain(&mut events)
            .iter()
            .any(|event| matches!(event, AgentEvent::CompactionStart { .. }))
    );
    assert_eq!(model.remaining(), 0);
}

#[tokio::test]
async fn a_rate_limited_model_falls_back_and_cost_is_kept_per_role() {
    let primary = client(
        "primary",
        None,
        vec![ScriptedTurn::error(
            Some(429),
            "Rate limit exceeded. Please slow down.",
        )],
    );
    let mut backup_model = ScriptedClient::model("backup", "m1", None);
    backup_model.cost.rates.input = 1.0;
    backup_model.cost.rates.output = 2.0;
    let backup = Arc::new(ScriptedClient::new(
        backup_model,
        [ScriptedTurn::text("from the backup").with_usage(1_000, 500)],
    ));
    let models = RoleModels::new(
        "default",
        ModelSlot::new(primary.clone() as Arc<dyn ModelClient>),
    )
    .with_fallbacks([ModelSlot::new(backup.clone() as Arc<dyn ModelClient>)]);
    let mut agent = Agent::builder(Arc::new(models)).build();
    let mut events = agent.subscribe();

    let added = agent.prompt("hi").await.unwrap();
    let answer = assistant(added.last().unwrap());
    assert_eq!(answer.provider, "backup");
    assert_eq!(answer.text(), "from the backup");

    let retry = drain(&mut events)
        .into_iter()
        .find_map(|event| match event {
            AgentEvent::Retry(notice) => Some(notice),
            _ => None,
        })
        .expect("a retry notice");
    assert!(retry.is_fallback());
    assert_eq!(
        (retry.from.as_str(), retry.to.as_str()),
        ("primary/m1", "backup/m1")
    );
    assert!(retry.error.contains("Rate limit exceeded"));

    {
        let session = agent.session();
        let change = session
            .entries()
            .iter()
            .find_map(|entry| match &entry.kind {
                EntryKind::ModelChange {
                    model, fallback, ..
                } => Some((model.clone(), fallback.clone())),
                _ => None,
            })
            .expect("a model_change entry");
        assert_eq!(change.0, "backup/m1");
        assert_eq!(change.1.unwrap().from, "primary/m1");
        // The failed attempt is not part of the conversation.
        assert_eq!(session.context().messages.len(), 2);
    }

    let costs = agent.ledger().by_role();
    let default = &costs["default"];
    assert_eq!(default.calls, 2);
    assert_eq!((default.input, default.output), (1_000, 500));
    assert!(
        (default.cost.total - 0.002).abs() < 1e-12,
        "{}",
        default.cost.total
    );

    // The primary is cooling down: the next turn goes straight to the backup.
    backup.push(ScriptedTurn::text("again"));
    agent.prompt("once more").await.unwrap();
    assert_eq!(primary.requests().len(), 1);
    assert_eq!(backup.requests().len(), 2);
}

#[tokio::test]
async fn a_transient_failure_is_retried_on_the_same_model() {
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn::error(Some(500), "Internal server error"),
            ScriptedTurn::text("recovered"),
        ],
    );
    let models = RoleModels::new(
        "default",
        ModelSlot::new(model.clone() as Arc<dyn ModelClient>),
    )
    .with_retry(RetryPolicy {
        base_delay_ms: 1,
        ..RetryPolicy::default()
    });
    let mut agent = Agent::builder(Arc::new(models)).build();
    let mut events = agent.subscribe();
    let added = agent.prompt("hi").await.unwrap();
    assert_eq!(assistant(added.last().unwrap()).text(), "recovered");
    let retry = drain(&mut events)
        .into_iter()
        .find_map(|event| match event {
            AgentEvent::Retry(notice) => Some(notice),
            _ => None,
        })
        .unwrap();
    assert!(!retry.is_fallback());
    assert_eq!(retry.attempt, 1);
}

#[tokio::test]
async fn a_session_file_reads_back_equal_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let model = client(
        "scripted",
        None,
        vec![
            ScriptedTurn {
                thinking: Some("Add them.".into()),
                ..ScriptedTurn::tool_calls([ScriptedToolCall::new(
                    "add",
                    json!({ "a": 2, "b": 3 }),
                )])
            }
            .with_usage(40, 12),
            ScriptedTurn::text("2 + 3 = 5").with_usage(60, 8),
        ],
    );
    let mut agent = Agent::builder(role(&model))
        .tool(typed(Add))
        .session(Session::create(&path, "/pack").unwrap())
        .build();
    agent.prompt("2 + 3?").await.unwrap();

    let written = std::fs::read_to_string(&path).unwrap();
    let reopened = Session::open(&path).unwrap();
    assert_eq!(reopened.to_jsonl(), written);
    {
        let live = agent.session();
        assert_eq!(reopened.header(), live.header());
        assert_eq!(reopened.entries(), live.entries());
        assert_eq!(reopened.leaf_id(), live.leaf_id());
    }
    assert_eq!(reopened.context().messages, agent.messages());
    assert!(matches!(
        &assistant(&agent.messages()[1]).content[0],
        Block::Thinking { thinking, .. } if thinking == "Add them."
    ));
    let history: Vec<Message> = agent
        .messages()
        .iter()
        .filter_map(AgentMessage::to_llm)
        .collect();
    drop(agent);

    let resumed_model = client("scripted", None, vec![ScriptedTurn::text("Yes.")]);
    let mut resumed = Agent::builder(role(&resumed_model))
        .tool(typed(Add))
        .session(reopened)
        .build();
    resumed.prompt("Sure?").await.unwrap();
    let sent = &resumed_model.requests()[0].messages;
    assert_eq!(&sent[..history.len()], &history[..]);
    assert_eq!(message_text(sent.last().unwrap()), "Sure?");

    let again = Session::open(&path).unwrap();
    assert_eq!(again.context().messages, resumed.messages());
    assert_eq!(again.context().messages.len(), 6);
}
