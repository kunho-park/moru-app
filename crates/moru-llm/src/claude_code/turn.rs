//! One answer: the request as arguments, a file and the program's input, the
//! answer as the JSON lines it prints (`--output-format stream-json`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdout;
use tokio::sync::{SemaphorePermit, mpsc};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use uuid::Uuid;

use super::process::{self, Tree};
use super::program::{Program, WSL_PID};
use super::{Account, ClaudeCode, Pays, Trouble, last_line};
use crate::catalog::Model;
use crate::client::feed;
use crate::cost::calculate_usage_cost;
use crate::event::Event;
use crate::http::{Failure, Frame, FrameReader, Framing};
use crate::retry::{self, Flag};
use crate::types::{AssistantMessage, Effort, Message, Part, StopReason, UserContent};
use crate::wire::{Decoder, Prepared, WireRequest, anthropic};

/// Claude Code describes itself and the computer to the model in about 450
/// tokens of its own.
pub(crate) const OVERHEAD_TOKENS: u64 = 1_000;

/// A budget the first answer always reaches: Claude Code ends there. Without
/// it, an answer cut off at its limit is continued, and a refused one tried
/// again, each time as another paid request.
const ONE_ANSWER_USD: &str = "0.000001";
/// How a run that reached it ends.
const BUDGET_REACHED: &str = "error_max_budget_usd";

/// How long the first line may take; Linux may have to start first.
const FIRST_LINE: Duration = Duration::from_secs(90);
/// How long an answer may stay silent. Claude Code gives up on a stalled
/// connection itself before that.
const SILENCE: Duration = Duration::from_secs(6 * 60);
/// Nothing is said about when a plan reopens: ask again after this long.
const UNKNOWN_RESET_MS: u64 = 60 * 60 * 1_000;

/// The request as Claude Code takes it. `max_tokens` counts the thinking too.
pub(crate) fn build(prepared: &Prepared<'_>) -> Result<WireRequest, Failure> {
    if prepared
        .request
        .tools
        .as_ref()
        .is_some_and(|tools| !tools.is_empty())
    {
        return Err(Failure::new("Claude Code answers here without tools"));
    }
    let chosen = prepared.active_effort();
    let effort = chosen.unwrap_or(Effort::Low);
    let most = prepared.model.max_tokens.unwrap_or(u64::MAX);
    let max_tokens = prepared.max_tokens.map(|answer| {
        answer
            .saturating_add(anthropic::thinking_budget(effort))
            .min(most)
    });
    Ok(WireRequest {
        url: String::new(),
        headers: Vec::new(),
        body: json!({
            "model": prepared.model.wire_id(),
            "effort": effort.as_str(),
            "thinks": chosen.is_some(),
            "max_tokens": max_tokens,
            "system": prepared.request.system.join("\n\n"),
            "prompt": prompt(&prepared.messages)?,
            "pictures": pictures(&prepared.messages),
        }),
    })
}

fn prompt(messages: &[Message]) -> Result<String, Failure> {
    let Some((Message::User(asked), earlier)) = messages.split_last() else {
        return Err(Failure::new("a request ends with what the person says"));
    };
    let mut text = String::new();
    if !earlier.is_empty() {
        text.push_str("<conversation>\n");
        for message in earlier {
            match message {
                Message::User(content) => {
                    text.push_str("<user>\n");
                    push(&mut text, content)?;
                    text.push_str("\n</user>\n");
                }
                Message::Assistant(turn) => {
                    text.push_str("<assistant>\n");
                    text.push_str(&turn.text());
                    text.push_str("\n</assistant>\n");
                }
                Message::ToolResult(_) => {
                    return Err(Failure::new("Claude Code answers here without tools"));
                }
            }
        }
        text.push_str("</conversation>\n\n");
    }
    push(&mut text, asked)?;
    // It would be taken for one of Claude Code's own commands.
    if text.starts_with('/') {
        text.insert(0, '\n');
    }
    Ok(text)
}

fn push(text: &mut String, content: &UserContent) -> Result<(), Failure> {
    match content {
        UserContent::Text(said) => text.push_str(said),
        UserContent::Parts(parts) => {
            for part in parts {
                match part {
                    Part::Text(said) => text.push_str(said),
                    // It goes beside the text ([`pictures`]).
                    Part::Image { .. } => {}
                }
            }
        }
    }
    Ok(())
}

/// Every picture of the conversation, as Anthropic takes one.
fn pictures(messages: &[Message]) -> Vec<Value> {
    let parts = messages.iter().flat_map(|message| match message {
        Message::User(UserContent::Parts(parts)) => &parts[..],
        _ => &[],
    });
    parts
        .filter_map(|part| match part {
            Part::Image { data, mime_type } => Some(json!({
                "type": "image",
                "source": {"type": "base64", "media_type": mime_type, "data": data},
            })),
            Part::Text(_) => None,
        })
        .collect()
}

/// What a turn runs with besides the person's environment. Each one keeps a
/// text of a modpack from doing more than being translated, or Claude Code
/// from asking the model more than once.
const SETTINGS: &[(&str, &str)] = &[
    // `@path` in a text would attach that file of this computer.
    ("CLAUDE_CODE_DISABLE_ATTACHMENTS", "1"),
    ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    ("CLAUDE_CODE_DISABLE_ULTRATHINK", "1"),
    ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
    // A session title is another request.
    ("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1"),
    // The model the person chose, or an error.
    ("CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK", "1"),
    ("CLAUDE_CODE_DISABLE_NONSTREAMING_FALLBACK", "1"),
    ("DISABLE_COMPACT", "1"),
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("DISABLE_AUTOUPDATER", "1"),
    // moru waits and tries again itself; these are for a blink.
    ("CLAUDE_CODE_MAX_RETRIES", "2"),
    ("CLAUDE_CODE_STARTUP_FAILURE_RESULTS", "1"),
    ("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1"),
];

/// Claude Code, and the account its answers are asked for.
#[derive(Clone)]
pub(crate) struct Seat {
    pub(super) code: ClaudeCode,
    pub(super) account: Account,
}

struct Turn {
    tree: Tree,
    stdout: ChildStdout,
    stderr: JoinHandle<String>,
}

/// What a turn holds until its processes are gone.
pub(super) struct Held {
    _room: SemaphorePermit<'static>,
    _folder: Folder,
}

/// A folder of one turn's own, gone with it.
struct Folder(PathBuf);

impl Folder {
    fn new(work: &Path) -> std::io::Result<Folder> {
        let folder = work.join("turns").join(Uuid::new_v4().to_string());
        let mut private = std::fs::DirBuilder::new();
        private.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
        private.create(&folder)?;
        Ok(Folder(folder))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// No turn takes this long.
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 60 * 60);

/// Removes the folders of turns that moru did not live to clear away.
pub(super) fn sweep(work: &Path) {
    let Ok(folders) = std::fs::read_dir(work.join("turns")) else {
        return;
    };
    for folder in folders.flatten() {
        let changed = folder.metadata().and_then(|about| about.modified());
        if changed.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > LEFT_BEHIND)) {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}

impl Seat {
    pub(crate) fn account(&self) -> &Account {
        &self.account
    }

    async fn start(&self, body: &Value) -> Result<Turn, Failure> {
        if self.account.pays == Pays::Plan
            && let Some(wait) = self.code.plan_reopens_in()
        {
            return Err(used_up("The plan's allowance is used up", Some(wait)));
        }
        let program = self.code.program_of(&self.account).await?;
        let room = process::room().await;
        self.run(&program, body, room)
            .await
            .map_err(|error| Trouble::Failed(error.to_string()).into())
    }

    async fn run(
        &self,
        program: &Program,
        body: &Value,
        room: SemaphorePermit<'static>,
    ) -> std::io::Result<Turn> {
        let text = |key: &str| body[key].as_str().unwrap_or_default();
        let work = self.code.work();
        let folder = Folder::new(work)?;
        // Always the same one, so Claude Code remembers one folder of moru's.
        let empty = work.join("empty");
        std::fs::create_dir_all(&empty)?;
        let system = folder.0.join("system.txt");
        std::fs::write(&system, text("system"))?;

        let mut set: Vec<(&str, OsString)> = SETTINGS
            .iter()
            .map(|(name, value)| (*name, (*value).into()))
            .collect();
        if let Some(most) = body["max_tokens"].as_u64() {
            set.push(("CLAUDE_CODE_MAX_OUTPUT_TOKENS", most.to_string().into()));
        }
        if body["thinks"] == false {
            set.push(("MAX_THINKING_TOKENS", "0".into()));
        }
        if let Program::Here(_) = program {
            set.push(("CLAUDE_CODE_TMPDIR", folder.0.clone().into()));
        }
        let mut args: Vec<OsString> = [
            "-p",
            "--model",
            text("model"),
            "--effort",
            text("effort"),
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--verbose",
            "--tools",
            "",
            "--strict-mcp-config",
            "--max-budget-usd",
            ONE_ANSWER_USD,
            "--setting-sources",
            "",
            "--disable-slash-commands",
            "--no-session-persistence",
            "--system-prompt-file",
        ]
        .map(OsString::from)
        .into();
        args.push(program.sees(&system).await?);
        let mut prompt = text("prompt").to_owned();
        // Plain input is text only: with pictures the message goes as JSON.
        if let Some(pictures) = body["pictures"].as_array().filter(|all| !all.is_empty()) {
            args.extend(["--input-format", "stream-json"].map(OsString::from));
            let mut content = pictures.clone();
            content.push(json!({"type": "text", "text": prompt}));
            let message = json!({"type": "user", "message": {"role": "user", "content": content}});
            prompt = format!("{message}\n");
        }

        let mut command = program.command(&self.code.0.computer, set, args);
        command.current_dir(&empty);
        let held = Held {
            _room: room,
            _folder: folder,
        };
        let mut tree = Tree::start(command, Some(held))?;
        let mut stdin = tree.child().stdin().take().expect("piped");
        let stdout = tree.child().stdout().take().expect("piped");
        let mut stderr = BufReader::new(tree.child().stderr().take().expect("piped"));
        if let Program::Wsl { wsl, .. } = program {
            let mut line = String::new();
            timeout(FIRST_LINE, stderr.read_line(&mut line))
                .await
                .map_err(|_| std::io::Error::other("Linux did not start"))??;
            if let Some(id) = line.trim().strip_prefix(WSL_PID) {
                let (wsl, id) = (wsl.clone(), id.to_owned());
                tree.on_end(move || program_in_wsl_ends(&wsl, &id));
            }
        }
        tokio::spawn(async move {
            // It may be gone before it has read everything; its answer says so.
            let _ = stdin.write_all(prompt.as_bytes()).await;
        });
        Ok(Turn {
            tree,
            stdout,
            stderr: tokio::spawn(process::tail(stderr)),
        })
    }

    /// Whether `answer` has the account's address without having been given
    /// it. Claude Code tells the model whose account it is, a pack's text
    /// could ask for that, and translations are published.
    fn is_named(&self, answer: &str, body: &Value) -> bool {
        let Some(email) = self
            .account
            .email
            .as_ref()
            .map(|email| email.to_lowercase())
        else {
            return false;
        };
        let names = |text: &str| text.to_lowercase().contains(&email);
        names(answer) && !names(body["prompt"].as_str().unwrap_or_default())
    }

    pub(crate) fn decoder(&self, model: &Model, started_ms: i64) -> Box<dyn Decoder> {
        Box::new(Stream {
            answer: anthropic::Stream::new(model.clone(), started_ms),
            seat: self.clone(),
            model: model.clone(),
            started_ms,
            started: false,
            whole: false,
            said: String::new(),
            fault: None,
            window: None,
        })
    }
}

fn program_in_wsl_ends(wsl: &Path, id: &str) {
    let mut end = std::process::Command::new(wsl);
    end.args(["--exec", "kill", "-TERM", id])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut end, process::CREATE_NO_WINDOW);
    let _ = end.spawn();
}

/// Runs one turn and feeds what it prints through `decoder`. `Err(None)` means
/// the receiver was dropped.
pub(crate) async fn drive(
    seat: &Seat,
    wire: &WireRequest,
    decoder: &mut dyn Decoder,
    sender: &mpsc::UnboundedSender<Event>,
    events: &mut Vec<Event>,
) -> Result<(), Option<Failure>> {
    let mut turn = seat.start(&wire.body).await.map_err(Some)?;
    let mut reader = FrameReader::new(Framing::Ndjson);
    let mut frames = Vec::new();
    let mut chunk = vec![0; 16 * 1_024];
    let mut patience = FIRST_LINE;
    loop {
        let read = match timeout(patience, turn.stdout.read(&mut chunk)).await {
            Ok(read) => read.unwrap_or(0),
            Err(_) => {
                return Err(Some(Failure {
                    flags: Flag::TIMEOUT,
                    ..Failure::new("Request timed out: no word from Claude Code")
                }));
            }
        };
        if read == 0 {
            reader.finish(&mut frames);
        } else {
            reader.push(&chunk[..read], &mut frames);
        }
        if feed(decoder, &mut frames, sender, events)? {
            let message = decoder.message();
            if message.stop_reason == StopReason::Stop {
                turn.tree.answered();
            }
            if seat.is_named(&message.text(), &wire.body) {
                return Err(Some(Failure {
                    flags: Flag::CONTENT_BLOCKED,
                    ..Failure::new("the answer names the signed-in account")
                }));
            }
            return Ok(());
        }
        if read == 0 {
            return Err(Some(turn.gone().await));
        }
        patience = SILENCE;
    }
}

impl Turn {
    /// Why a run ended without an answer.
    async fn gone(mut self) -> Failure {
        let limit = Duration::from_secs(5);
        let status = match timeout(limit, self.tree.wait()).await {
            Ok(Ok(status)) => status.to_string(),
            _ => "still running".to_owned(),
        };
        let printed = match timeout(limit, self.stderr).await {
            Ok(Ok(printed)) => printed,
            _ => String::new(),
        };
        if printed.contains("unknown option") {
            return Trouble::TooOld(None).into();
        }
        let said = last_line(&printed).unwrap_or("it said nothing");
        Trouble::Failed(format!("no answer ({status}): {said}")).into()
    }
}

/// An error message Claude Code put in place of an answer.
struct Fault {
    code: String,
    status: Option<u16>,
    kind: Option<String>,
}

/// Reads the lines of a turn. The answer itself comes as the API's own stream
/// events inside them.
struct Stream {
    seat: Seat,
    model: Model,
    started_ms: i64,
    answer: anthropic::Stream,
    started: bool,
    /// The answer in `answer` has come to its end.
    whole: bool,
    /// The answer as Claude Code repeats it after its events.
    said: String,
    fault: Option<Fault>,
    /// When the allowance that turned the request down opens again (Unix ms);
    /// `Some(None)` when it was not said.
    window: Option<Option<u64>>,
}

impl Decoder for Stream {
    fn frame(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<bool, Failure> {
        // Anything else that gets printed is not for moru.
        let Ok(line) = serde_json::from_str::<Value>(&frame.data) else {
            return Ok(false);
        };
        match line["type"].as_str() {
            Some("stream_event") => return self.event(&line["event"], out),
            Some("assistant") => match line["error"].as_str() {
                Some(code) => {
                    self.fault = Some(Fault {
                        code: code.to_owned(),
                        status: status(&line),
                        kind: line["api_error"].as_str().map(str::to_owned),
                    });
                }
                None => {
                    let blocks = line["message"]["content"].as_array();
                    self.said.extend(
                        blocks
                            .into_iter()
                            .flatten()
                            .filter_map(|b| b["text"].as_str()),
                    );
                }
            },
            Some("rate_limit_event") => self.allowance(&line["rate_limit_info"]),
            Some("result") => return self.result(&line).map(|()| true),
            _ => {}
        }
        Ok(false)
    }

    fn end(&mut self, out: &mut Vec<Event>) -> Result<(), Failure> {
        self.answer.end(out)
    }

    fn message(&mut self) -> &mut AssistantMessage {
        self.answer.message()
    }
}

fn status(line: &Value) -> Option<u16> {
    line["api_error_status"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
}

impl Stream {
    /// `Ok(true)` when the answer stopped short: whatever comes after it is
    /// not wanted, should Claude Code not know the model's price and go on.
    fn event(&mut self, event: &Value, out: &mut Vec<Event>) -> Result<bool, Failure> {
        match event["type"].as_str() {
            // Claude Code deals with these and says what came of it.
            Some("error" | "ping") => return Ok(false),
            // The answer broke off and is asked for again.
            Some("message_start") if self.started => self.start_over(),
            _ => {}
        }
        self.started = true;
        self.whole = self.answer.event(event, out)?;
        let stopped = self.answer.message().stop_reason;
        Ok(self.whole && matches!(stopped, StopReason::Length | StopReason::Error))
    }

    fn start_over(&mut self) {
        self.answer = anthropic::Stream::new(self.model.clone(), self.started_ms);
        self.whole = false;
        self.said.clear();
    }

    fn allowance(&mut self, info: &Value) {
        // In Unix seconds.
        let resets_ms = info["resetsAt"].as_u64().map(|at| at.saturating_mul(1_000));
        if info["status"] == "rejected" {
            self.window = Some(resets_ms);
        }
        if self.seat.account.pays == Pays::Plan {
            crate::plan::read_claude(super::PROVIDER, info);
        }
        // The plan is used up and its account buys more. moru said the plan
        // pays, so it waits for the plan instead.
        if info["isUsingOverage"] == true && self.seat.account.pays == Pays::Plan {
            let unknown = || crate::auth::now_ms() + UNKNOWN_RESET_MS;
            self.seat
                .code
                .plan_ran_out(resets_ms.unwrap_or_else(unknown));
        }
    }

    fn result(&mut self, line: &Value) -> Result<(), Failure> {
        let answered = self.whole || !self.said.is_empty();
        let good = (line["subtype"] == "success" && line["is_error"] != true)
            || (line["subtype"] == BUDGET_REACHED && answered);
        if good && !self.whole {
            // The answer came without its events.
            let text = std::mem::take(&mut self.said);
            self.start_over();
            self.answer.settle(text, line["stop_reason"].as_str());
        }
        self.spent(line);
        if good {
            Ok(())
        } else {
            Err(self.failure(line))
        }
    }

    /// What the whole run used, as Claude Code adds it up.
    fn spent(&mut self, line: &Value) {
        let models = line["modelUsage"].as_object();
        let usage = &mut self.answer.message().usage;
        if let Some(models) = models.filter(|models| !models.is_empty()) {
            let sum = |key: &str| {
                models
                    .values()
                    .filter_map(|model| model[key].as_u64())
                    .sum()
            };
            usage.input = sum("inputTokens");
            usage.output = sum("outputTokens");
            usage.cache_read = sum("cacheReadInputTokens");
            usage.cache_write = sum("cacheCreationInputTokens");
            usage.total_tokens = usage.input + usage.output + usage.cache_read + usage.cache_write;
            calculate_usage_cost(&self.model.cost, usage, Some(self.started_ms));
        }
        if self.seat.account.pays == Pays::Usage
            && let Some(total) = line["total_cost_usd"].as_f64().filter(|total| *total > 0.0)
        {
            usage.cost.total = total;
        }
    }

    fn failure(&self, line: &Value) -> Failure {
        let said = line["result"]
            .as_str()
            .or_else(|| line["errors"][0].as_str())
            .unwrap_or("Claude Code did not say what went wrong")
            .to_owned();
        let fault = self.fault.as_ref();
        let code = fault.map_or("unknown", |fault| &*fault.code);
        let kind = fault.and_then(|fault| fault.kind.as_deref());
        let status = status(line).or_else(|| fault.and_then(|fault| fault.status));
        // Known before the words are looked at.
        let known = |status: Option<u16>, flags: u32| Failure {
            status,
            flags,
            ..Failure::new(said.clone())
        };
        let http =
            |status: u16, code: &str| Failure::http(status, said.clone(), Some(code.to_owned()));
        match (code, status) {
            _ if said.contains("does not support this model; version") => Failure {
                message: said,
                ..Trouble::TooOld(None).into()
            },
            _ if kind == Some("prompt_too_long") || said.starts_with("Prompt is too long") => {
                known(Some(400), Flag::CONTEXT_OVERFLOW)
            }
            _ if line["stop_reason"] == "refusal" => known(None, Flag::CONTENT_BLOCKED),
            ("rate_limit", _) => match self.window {
                Some(resets_ms) if resets_ms.is_some() || kind == Some("usage_limit_reached") => {
                    let now = crate::auth::now_ms();
                    used_up(&said, resets_ms.map(|at| at.saturating_sub(now).max(1)))
                }
                _ if kind == Some("usage_limit_reached") || said.starts_with("You've hit your") => {
                    used_up(&said, None)
                }
                // "not your usage limit" reads like one to whoever looks for
                // the words.
                _ => Failure::http(
                    429,
                    said.replace(" (not your usage limit)", ""),
                    Some("rate_limit_error".into()),
                ),
            },
            ("billing_error", _) => http(402, "billing_error"),
            ("model_not_found", _) => known(Some(404), Flag::ACCOUNT_POLICY),
            ("oauth_org_not_allowed" | "account_on_hold", _)
            | ("authentication_failed", Some(403)) => known(Some(403), Flag::ACCOUNT_POLICY),
            ("authentication_failed" | "cloud_credential_error", _) => {
                known(Some(401), Flag::AUTH_FAILED)
            }
            (_, Some(529)) => http(529, "overloaded_error"),
            (_, Some(status)) => http(status, code),
            // It could not reach the server, or the answer broke off.
            _ => known(None, Flag::TRANSIENT),
        }
    }
}

/// The plan's allowance is used up. The words are the ones a wait is
/// recognized by.
fn used_up(said: &str, wait_ms: Option<u64>) -> Failure {
    let message = format!("{said} (usage limit)");
    let message = match wait_ms {
        Some(wait) => retry::with_retry_after(message, wait),
        None => message,
    };
    Failure::http(429, message, Some("usage_limit_reached".into()))
}

impl From<Trouble> for Failure {
    /// The status tells [`refusal`] which it was.
    fn from(trouble: Trouble) -> Failure {
        let (status, flags) = match &trouble {
            Trouble::SignedOut => (Some(401), Flag::AUTH_FAILED),
            Trouble::Switched => (Some(409), Flag::ACCOUNT_POLICY),
            Trouble::NotInstalled => (Some(424), Flag::ACCOUNT_POLICY),
            Trouble::TooOld(_) => (Some(426), Flag::ACCOUNT_POLICY),
            Trouble::Failed(_) => (None, Flag::TRANSIENT),
        };
        Failure {
            status,
            flags,
            ..Failure::new(trouble.to_string())
        }
    }
}

/// What a failed answer says of Claude Code or the account behind it, which
/// only the person can put right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    SignedOut,
    Switched,
    NotInstalled,
    TooOld,
    /// The account has no such model.
    Model,
    /// The account may not use Claude Code.
    NotAllowed,
}

pub fn refusal(message: &AssistantMessage) -> Option<Refusal> {
    if message.stop_reason != StopReason::Error {
        return None;
    }
    let id = message.error_id.unwrap_or(0);
    let refused = retry::is(id, Flag::ACCOUNT_POLICY) || retry::is(id, Flag::AUTH_FAILED);
    match message.error_status.filter(|_| refused)? {
        401 => Some(Refusal::SignedOut),
        403 => Some(Refusal::NotAllowed),
        404 => Some(Refusal::Model),
        409 => Some(Refusal::Switched),
        424 => Some(Refusal::NotInstalled),
        426 => Some(Refusal::TooOld),
        _ => None,
    }
}
