//! Tool calls waiting for the window, the turns it may stop, and how its
//! answers reach the model.

use std::collections::HashMap;
use std::sync::Mutex;

use moru_agent::{AgentHandle, CancellationToken, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::lock;

/// The longest answer the model reads; the window keeps lists short.
const MAX_RESULT_BYTES: usize = 32 * 1024;
const GONE: &str = "This tool call is no longer waiting.";

/// What the window answers for one tool call.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolReply {
    status: Status,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Done,
    /// The person said no in a native dialog, or closed it.
    Declined,
    Failed,
}

impl ToolReply {
    pub(super) fn is_done(&self) -> bool {
        self.status == Status::Done
    }
}

#[derive(Default)]
pub(crate) struct Chats {
    calls: Mutex<HashMap<Uuid, oneshot::Sender<ToolReply>>>,
    turns: Mutex<HashMap<Uuid, Turn>>,
}

/// A turn the window may stop. Without a handle it was stopped before it ran.
struct Turn {
    handle: Option<AgentHandle>,
    /// Watched by every model call of the turn, so a stop closes the request
    /// in flight and one that lands before the run begins still ends it.
    stopped: CancellationToken,
}

/// One call waiting for its answer. Dropping it stops the wait, so a late
/// answer is turned away.
pub(super) struct Waiting<'a> {
    chats: &'a Chats,
    id: Uuid,
    answer: Option<oneshot::Receiver<ToolReply>>,
}

/// A running turn the window can stop; dropping it forgets the turn.
pub(super) struct Running<'a> {
    chats: &'a Chats,
    turn: Uuid,
}

impl Chats {
    pub(super) fn wait(&self) -> Waiting<'_> {
        let id = Uuid::new_v4();
        let (sender, answer) = oneshot::channel();
        lock(&self.calls).insert(id, sender);
        Waiting {
            chats: self,
            id,
            answer: Some(answer),
        }
    }

    pub(super) fn answer(&self, call: Uuid, reply: ToolReply) -> Result<(), String> {
        let sender = lock(&self.calls).remove(&call).ok_or(GONE)?;
        sender.send(reply).map_err(|_| GONE.to_owned())
    }

    /// Whether the window stopped this turn before it began.
    pub(super) fn stopped(&self, turn: Uuid) -> bool {
        lock(&self.turns)
            .get(&turn)
            .is_some_and(|turn| turn.handle.is_none())
    }

    /// `None` when the window already stopped the turn.
    pub(super) fn running(
        &self,
        turn: Uuid,
        handle: AgentHandle,
        stopped: CancellationToken,
    ) -> Option<Running<'_>> {
        let mut turns = lock(&self.turns);
        if turns.get(&turn).is_some_and(|turn| turn.handle.is_none()) {
            turns.remove(&turn);
            return None;
        }
        let handle = Some(handle);
        turns.insert(turn, Turn { handle, stopped });
        Some(Running { chats: self, turn })
    }

    /// Stop a turn: its model request and the calls it waits on end now.
    pub(super) fn stop(&self, turn: Uuid) {
        let mut turns = lock(&self.turns);
        match turns.get(&turn) {
            Some(Turn {
                handle: Some(handle),
                stopped,
            }) => {
                stopped.cancel();
                handle.abort();
            }
            Some(_) => {}
            None => {
                // Stopped before the chat got this far. Few are ever pending.
                if turns.len() >= 64 {
                    turns.retain(|_, turn| turn.handle.is_some());
                }
                let stopped = CancellationToken::new();
                stopped.cancel();
                turns.insert(
                    turn,
                    Turn {
                        handle: None,
                        stopped,
                    },
                );
            }
        }
    }
}

impl Waiting<'_> {
    pub(super) fn id(&self) -> Uuid {
        self.id
    }

    /// The window's answer; `None` when it stopped answering.
    pub(super) async fn answer(&mut self) -> Option<ToolReply> {
        self.answer.take()?.await.ok()
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        lock(&self.chats.calls).remove(&self.id);
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        lock(&self.chats.turns).remove(&self.turn);
    }
}

/// JSON with `<`, `>` and `&` escaped: text from packs and models stays a
/// quoted value and cannot pose as markup around it.
pub(super) fn data(value: &Value) -> String {
    let text = value.to_string();
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            c => out.push(c),
        }
    }
    out
}

/// What the model reads for a forwarded call: the window's answer, or why
/// there is none. Marked so the conversation shows the window's own card.
pub(super) fn output(reply: Result<ToolReply, &str>) -> ToolOutput {
    let (value, is_error) = match reply {
        Ok(ToolReply {
            status: Status::Done,
            result,
            ..
        }) => (json!({"status": "done", "result": result}), false),
        Ok(ToolReply {
            status: Status::Declined,
            result,
            ..
        }) => {
            let mut value = json!({"status": "declined"});
            if !result.is_null() {
                value["result"] = result;
            }
            (value, false)
        }
        Ok(ToolReply {
            status: Status::Failed,
            error,
            ..
        }) => (
            json!({"status": "failed", "error": error.unwrap_or_else(|| "The app could not do this.".into())}),
            true,
        ),
        Err(reason) => (json!({"status": "failed", "error": reason}), true),
    };
    let mut text = data(&value);
    let mut is_error = is_error;
    if text.len() > MAX_RESULT_BYTES {
        text = data(&json!({"status": "failed", "error": "The result was too large to read."}));
        is_error = true;
    }
    ToolOutput {
        is_error,
        ..ToolOutput::text(text).with_details(json!({"forwarded": true}))
    }
}

/// Whether the window ran this call and shows its own card for it.
pub(super) fn forwarded(output: &ToolOutput) -> bool {
    output
        .details
        .as_ref()
        .is_some_and(|details| details["forwarded"] == true)
}

/// What a forwarded call sends the window while the model waits.
pub(super) fn request(call: Uuid, args: Value) -> ToolOutput {
    ToolOutput::default().with_details(json!({"call": call, "args": args}))
}

/// The call and arguments of a [`request`].
pub(super) fn requested(details: Option<Value>) -> Option<(Uuid, Value)> {
    let mut details = details?;
    let call = serde_json::from_value(details.get_mut("call")?.take()).ok()?;
    Some((call, details.get_mut("args")?.take()))
}

#[cfg(test)]
pub(super) fn reply(value: Value) -> ToolReply {
    serde_json::from_value(value).unwrap()
}
