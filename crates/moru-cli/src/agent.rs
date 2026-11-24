//! `moru agent`: drives the agent loop from a script of model turns, without
//! a provider — for trying the loop, its events and sessions locally.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Subcommand;
use moru_agent::scripted::{ScriptedClient, ScriptedTurn};
use moru_agent::{
    Agent, AgentEvent, Approval, CancellationToken, CompactionSettings, Concurrency, ModelClient,
    ModelSlot, RoleModels, Session, Threshold, Tier, ToolError, ToolOutput, TypedTool, UpdateSink,
    typed,
};
use moru_llm::catalog::ModelCost;
use moru_llm::{Event, Model, StopReason, catalog};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Subcommand)]
pub enum AgentCommand {
    /// Run the agent loop against scripted model turns. Talks to no provider.
    ///
    /// The script is JSON: `{"prompt", "turns": [...], "model"?, "system"?,
    /// "fallbacks"?: [{"model", "turns"}], "followUps"?, "compactionThreshold"?}`.
    /// A turn is `{"text"?, "thinking"?, "toolCalls"?: [{"name", "arguments"}],
    /// "usage"?: {"input", "output"}, "error"?: {"status", "message"},
    /// "delayMs"?}`. Tools: `echo {text}`, `wait {ms}` (interruptible) and
    /// `note {text}` (exclusive).
    Run {
        #[arg(long)]
        script: PathBuf,
        /// Session file to write; an existing one is resumed.
        #[arg(long)]
        session: Option<PathBuf>,
    },
}

pub fn run(command: AgentCommand) -> Result<ExitCode, String> {
    match command {
        AgentCommand::Run { script, session } => run_script(&script, session.as_deref()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Script {
    prompt: String,
    #[serde(default)]
    system: Option<String>,
    #[serde(default)]
    model: Option<ModelSpec>,
    turns: Vec<ScriptedTurn>,
    #[serde(default)]
    fallbacks: Vec<FallbackSpec>,
    #[serde(default)]
    follow_ups: Vec<String>,
    /// A fixed compaction threshold in tokens; the automatic one otherwise.
    #[serde(default)]
    compaction_threshold: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelSpec {
    provider: String,
    id: String,
    #[serde(default)]
    context_window: Option<u64>,
    #[serde(default)]
    cost: Option<ModelCost>,
}

#[derive(Deserialize)]
struct FallbackSpec {
    model: ModelSpec,
    turns: Vec<ScriptedTurn>,
}

/// A catalog model when the script names one (for its window and prices),
/// a bare scripted model otherwise.
fn model(spec: Option<&ModelSpec>) -> Model {
    let Some(spec) = spec else {
        return ScriptedClient::model("scripted", "script", Some(200_000));
    };
    let mut model = catalog()
        .model(&spec.provider, &spec.id)
        .cloned()
        .unwrap_or_else(|| ScriptedClient::model(&spec.provider, &spec.id, None));
    if spec.context_window.is_some() {
        model.context_window = spec.context_window;
    }
    if let Some(cost) = &spec.cost {
        model.cost = cost.clone();
    }
    model
}

fn slot(model: Model, turns: Vec<ScriptedTurn>) -> ModelSlot {
    ModelSlot::new(Arc::new(ScriptedClient::new(model, turns)) as Arc<dyn ModelClient>)
}

fn run_script(script_path: &Path, session_path: Option<&Path>) -> Result<ExitCode, String> {
    let text = std::fs::read_to_string(script_path)
        .map_err(|error| format!("reading {}: {error}", script_path.display()))?;
    let script: Script = serde_json::from_str(&text)
        .map_err(|error| format!("reading {}: {error}", script_path.display()))?;
    let cwd = std::env::current_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    let session = match session_path {
        Some(path) if path.exists() => Session::open(path).map_err(|error| error.to_string())?,
        Some(path) => Session::create(path, cwd)
            .map_err(|error| format!("creating {}: {error}", path.display()))?,
        None => Session::in_memory(cwd),
    };

    let models = RoleModels::new("default", slot(model(script.model.as_ref()), script.turns))
        .with_fallbacks(
            script
                .fallbacks
                .into_iter()
                .map(|fallback| slot(model(Some(&fallback.model)), fallback.turns)),
        );
    let compaction = CompactionSettings {
        threshold: script
            .compaction_threshold
            .map_or(Threshold::Auto, Threshold::Tokens),
        ..CompactionSettings::default()
    };
    let notes = Arc::new(Mutex::new(Vec::new()));
    let mut builder = Agent::builder(Arc::new(models))
        .tool(typed(Echo))
        .tool(typed(Wait))
        .tool(typed(Note { notes }))
        .session(session)
        .compaction(Some(compaction));
    if let Some(system) = script.system {
        builder = builder.system(system);
    }
    let mut agent = builder.build();
    let handle = agent.handle();
    for follow_up in script.follow_ups {
        handle.follow_up(follow_up);
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("starting the async runtime: {error}"))?;
    runtime.block_on(async move {
        let mut events = agent.subscribe();
        let printer = tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                print_event(&event);
            }
        });
        let outcome = agent.prompt(script.prompt).await;
        let ledger = agent.ledger().clone();
        let failed = agent
            .messages()
            .last()
            .and_then(|message| message.as_assistant())
            .is_some_and(|last| {
                matches!(last.stop_reason, StopReason::Error | StopReason::Aborted)
            });
        drop(agent);
        let _ = printer.await;
        outcome.map_err(|error| error.to_string())?;
        let mut stderr = std::io::stderr();
        for (role, cost) in ledger.by_role() {
            let _ = writeln!(
                stderr,
                "[cost] {role}: {} calls, {} in + {} cached, {} out, ${:.6}",
                cost.calls, cost.input, cost.cache_read, cost.output, cost.cost.total
            );
        }
        Ok(if failed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        })
    })
}

fn print_event(event: &AgentEvent) {
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    match event {
        AgentEvent::MessageUpdate { event } => match event {
            Event::TextDelta { delta, .. } => {
                let _ = write!(stdout, "{delta}");
                let _ = stdout.flush();
            }
            Event::TextEnd { .. } => {
                let _ = writeln!(stdout);
            }
            Event::ThinkingDelta { delta, .. } => {
                let _ = write!(stderr, "{delta}");
            }
            Event::ThinkingEnd { .. } => {
                let _ = writeln!(stderr);
            }
            _ => {}
        },
        AgentEvent::MessageEnd { message } => {
            if let Some(error) = message
                .as_assistant()
                .filter(|assistant| {
                    matches!(
                        assistant.stop_reason,
                        StopReason::Error | StopReason::Aborted
                    )
                })
                .and_then(|assistant| assistant.error_message.as_deref())
            {
                let _ = writeln!(stderr, "[error] {error}");
            }
        }
        AgentEvent::ToolExecutionStart {
            tool_name, args, ..
        } => {
            let _ = writeln!(stderr, "[tool] {tool_name} {args}");
        }
        AgentEvent::ToolExecutionEnd {
            tool_name,
            result,
            is_error,
            ..
        } => {
            let status = if *is_error { "failed" } else { "done" };
            let _ = writeln!(
                stderr,
                "[tool] {tool_name} {status}: {}",
                result.text_content()
            );
        }
        AgentEvent::Retry(notice) => {
            let _ = writeln!(
                stderr,
                "[retry] {} → {} in {} ms: {}",
                notice.from, notice.to, notice.delay_ms, notice.error
            );
        }
        AgentEvent::CompactionStart {
            context_tokens,
            threshold,
        } => {
            let _ = writeln!(
                stderr,
                "[compaction] {context_tokens} tokens is over {threshold}, summarizing"
            );
        }
        AgentEvent::CompactionEnd { outcome } => match outcome {
            Ok(done) => {
                let _ = writeln!(
                    stderr,
                    "[compaction] kept history from entry {}",
                    done.first_kept_entry_id
                );
            }
            Err(error) => {
                let _ = writeln!(stderr, "[compaction] skipped: {error}");
            }
        },
        _ => {}
    }
}

#[derive(Deserialize, JsonSchema)]
struct EchoParams {
    /// Text to send back.
    text: String,
}

struct Echo;

impl TypedTool for Echo {
    type Params = EchoParams;

    fn name(&self) -> &str {
        "echo"
    }

    fn description(&self) -> &str {
        "Returns the text it is given."
    }

    fn approval(&self, _params: &EchoParams) -> Approval {
        Approval::tier(Tier::Read)
    }

    async fn execute(
        &self,
        _id: String,
        params: EchoParams,
        _cancel: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(params.text))
    }
}

#[derive(Deserialize, JsonSchema)]
struct WaitParams {
    /// Milliseconds to wait.
    ms: u64,
}

struct Wait;

impl TypedTool for Wait {
    type Params = WaitParams;

    fn name(&self) -> &str {
        "wait"
    }

    fn description(&self) -> &str {
        "Waits; a steering message cuts it short."
    }

    fn approval(&self, _params: &WaitParams) -> Approval {
        Approval::tier(Tier::Read)
    }

    fn interruptible(&self, _params: &WaitParams) -> bool {
        true
    }

    async fn execute(
        &self,
        _id: String,
        params: WaitParams,
        cancel: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        on_update(ToolOutput::text(format!("waiting {} ms", params.ms)));
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(params.ms)) => {
                Ok(ToolOutput::text(format!("waited {} ms", params.ms)))
            }
            _ = cancel.cancelled() => Err(ToolError::from("cancelled")),
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct NoteParams {
    /// Text to remember.
    text: String,
}

struct Note {
    notes: Arc<Mutex<Vec<String>>>,
}

impl TypedTool for Note {
    type Params = NoteParams;

    fn name(&self) -> &str {
        "note"
    }

    fn description(&self) -> &str {
        "Remembers a line; runs alone."
    }

    fn concurrency(&self, _params: &NoteParams) -> Concurrency {
        Concurrency::Exclusive
    }

    fn approval(&self, _params: &NoteParams) -> Approval {
        Approval::tier(Tier::Write)
    }

    async fn execute(
        &self,
        _id: String,
        params: NoteParams,
        _cancel: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        let mut notes = self
            .notes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        notes.push(params.text);
        Ok(ToolOutput::text(format!("{} notes", notes.len())))
    }
}
