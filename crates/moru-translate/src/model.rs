//! The model a lane calls: a moru-llm client in production, a scripted one
//! in tests and `moru translate --mock`, or a role's chain of them
//! ([`fallback`]).

pub mod fallback;
pub mod probe;

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moru_llm::retry::{self, ErrorFacts};
use moru_llm::{
    AssistantMessage, Block, Message, Part, Protocol, Request, StopReason, Usage, UserContent,
};
use serde::Deserialize;

use crate::prompt::{self, Messages};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One assistant turn per request; errors come back as an error turn, as
/// moru-llm returns them.
pub trait TranslationModel: Send + Sync {
    /// `provider/model`.
    fn id(&self) -> String;
    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage>;
    /// The models a chain moved to since the last call, oldest first; a
    /// single model never moves.
    fn take_switches(&self) -> Vec<fallback::ModelSwitch> {
        Vec::new()
    }
    /// The most one call with `request` can cost, in US dollars. Local,
    /// free and subscription routes cost nothing.
    fn ceiling_usd(&self, _request: &Request) -> f64 {
        0.0
    }
    /// Whether every provider attempt is already counted against the job's
    /// budget and journaled ([`crate::budget::Metered`]); a run meters any
    /// other model itself.
    fn metered(&self) -> bool {
        false
    }
    /// The batch endpoint slow mode sends this model's lane calls to
    /// ([`crate::slow`]); `None` for a route without one. A chain answers
    /// with its first model's: a batch never moves to another model.
    fn batches(&self) -> Option<Arc<dyn crate::slow::RemoteBatches>> {
        None
    }
    /// Whether it can be asked about a picture ([`crate::pictures`]).
    fn sees(&self) -> bool {
        false
    }
}

impl TranslationModel for moru_llm::Client {
    fn id(&self) -> String {
        format!("{}/{}", self.model().provider, self.model().id)
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(moru_llm::Client::complete(self, request))
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        moru_llm::Client::ceiling_usd(self, request)
    }

    fn batches(&self) -> Option<Arc<dyn crate::slow::RemoteBatches>> {
        moru_llm::batch::BatchClient::for_client(self)
            .map(|client| Arc::new(client) as Arc<dyn crate::slow::RemoteBatches>)
    }

    fn sees(&self) -> bool {
        self.model().accepts_images()
    }
}

/// A borrowed model, so a run can meter a model it does not own.
impl<T: TranslationModel + ?Sized> TranslationModel for &T {
    fn id(&self) -> String {
        (**self).id()
    }

    fn sees(&self) -> bool {
        (**self).sees()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        (**self).complete(request)
    }

    fn take_switches(&self) -> Vec<fallback::ModelSwitch> {
        (**self).take_switches()
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        (**self).ceiling_usd(request)
    }

    fn metered(&self) -> bool {
        (**self).metered()
    }

    fn batches(&self) -> Option<Arc<dyn crate::slow::RemoteBatches>> {
        (**self).batches()
    }
}

const TEMPERATURE: f64 = 0.3;
const MAX_TOKENS: u64 = 8192;
/// Ollama's own window is 4096 tokens below 24 GiB and it truncates an
/// oversized prompt silently.
const OLLAMA_NUM_CTX: u64 = 32768;
/// A runner idle for Ollama's default 5 minutes is unloaded, and pack runs
/// have longer gaps between calls.
const OLLAMA_KEEP_ALIVE: &str = "30m";

/// The request for one call. `session` keeps a job's calls on one prompt
/// cache where the provider keys caches by conversation.
pub fn request(model_id: &str, messages: &Messages, session: &str) -> Request {
    let mut request = Request {
        system: vec![messages.system.clone()],
        messages: vec![Message::User(UserContent::Text(messages.user.clone()))],
        max_tokens: Some(MAX_TOKENS),
        session_id: Some(session.to_owned()),
        ..Request::default()
    };
    fit(&mut request, model_id);
    request
}

/// `request`, built for another model, as `model_id` takes it: a chain
/// sends the same call to the model that took over.
pub fn retarget(request: &Request, model_id: &str) -> Request {
    let mut request = request.clone();
    fit(&mut request, model_id);
    request
}

/// The fields of a request that depend on the model it goes to.
fn fit(request: &mut Request, model_id: &str) {
    let (provider, name) = model_id.split_once('/').unwrap_or(("", model_id));
    let ollama = provider.starts_with("ollama");
    // GPT-5 models accept only their default temperature.
    request.temperature = (!name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase()
        .starts_with("gpt-5"))
    .then_some(TEMPERATURE);
    // Thinking models burn the whole budget on reasoning and return no text
    // when left on locally.
    request.disable_reasoning_by_default = ollama;
    request.num_ctx = ollama.then_some(OLLAMA_NUM_CTX);
    request.keep_alive = ollama.then(|| OLLAMA_KEEP_ALIVE.to_owned());
}

/// The system and user text of a request the lane built.
pub fn messages_of(request: &Request) -> Messages {
    let user = request
        .messages
        .iter()
        .find_map(|message| match message {
            Message::User(UserContent::Text(text)) => Some(text.clone()),
            Message::User(UserContent::Parts(parts)) => parts.iter().find_map(|part| match part {
                Part::Text(text) => Some(text.clone()),
                Part::Image { .. } => None,
            }),
            _ => None,
        })
        .unwrap_or_default();
    Messages {
        system: request.system.join("\n"),
        user,
    }
}

// --- scripted model -----------------------------------------------------------------

/// What a scripted call answers.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub outcome: Outcome,
    pub delay: Duration,
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Text(String),
    Error {
        status: Option<u16>,
        message: String,
    },
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Reply {
        Reply {
            outcome: Outcome::Text(text.into()),
            delay: Duration::ZERO,
            usage: Usage::default(),
        }
    }

    pub fn error(status: Option<u16>, message: impl Into<String>) -> Reply {
        Reply {
            outcome: Outcome::Error {
                status,
                message: message.into(),
            },
            delay: Duration::ZERO,
            usage: Usage::default(),
        }
    }

    pub fn after(mut self, delay: Duration) -> Reply {
        self.delay = delay;
        self
    }

    pub fn costing(mut self, input: u64, output: u64, dollars: f64) -> Reply {
        self.usage.input = input;
        self.usage.output = output;
        self.usage.total_tokens = input + output;
        self.usage.cost.total = dollars;
        self
    }
}

type Responder = dyn Fn(&Messages) -> Reply + Send + Sync;

/// A model whose answers a test or a script decides. Every request is
/// recorded, so tests can count what reached the "provider".
pub struct ScriptedModel {
    id: String,
    respond: Box<Responder>,
    requests: Mutex<Vec<Request>>,
    /// What every call reserves from a job's budget.
    ceiling: f64,
    sees: bool,
}

impl ScriptedModel {
    pub fn new(
        id: impl Into<String>,
        respond: impl Fn(&Messages) -> Reply + Send + Sync + 'static,
    ) -> Self {
        ScriptedModel {
            id: id.into(),
            respond: Box::new(respond),
            requests: Mutex::new(Vec::new()),
            ceiling: 0.0,
            sees: false,
        }
    }

    /// One that can be asked about pictures.
    pub fn seeing(mut self) -> Self {
        self.sees = true;
        self
    }

    /// Price every call like a paid route whose calls cost at most `usd`.
    pub fn with_ceiling(mut self, usd: f64) -> Self {
        self.ceiling = usd;
        self
    }

    /// A model that follows a `--mock` script (see [`MockScript`]).
    pub fn from_script(id: impl Into<String>, script: MockScript) -> Self {
        let turns = Mutex::new(script.turns.into_iter().collect::<VecDeque<_>>());
        let then = script.then;
        ScriptedModel::new(id, move |messages| {
            let mut turns = turns.lock().unwrap_or_else(|e| e.into_inner());
            let index = turns.iter().position(|turn| {
                turn.matches
                    .as_ref()
                    .is_none_or(|needle| messages.user.contains(needle.as_str()))
            });
            match index.and_then(|index| turns.remove(index)) {
                Some(turn) => turn.reply(messages),
                None => match then {
                    Then::Echo => echo(messages),
                    Then::Fail => Reply::error(None, "the mock script has no turn left"),
                },
            }
        })
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl TranslationModel for ScriptedModel {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn ceiling_usd(&self, _request: &Request) -> f64 {
        self.ceiling
    }

    fn sees(&self) -> bool {
        self.sees
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(request.clone());
        let reply = (self.respond)(&messages_of(request));
        let (provider, model) = self.id.split_once('/').unwrap_or(("scripted", &self.id));
        let mut message = AssistantMessage::new(Protocol::OpenAiCompletions, provider, model);
        Box::pin(async move {
            if !reply.delay.is_zero() {
                tokio::time::sleep(reply.delay).await;
            }
            message.usage = reply.usage;
            match reply.outcome {
                Outcome::Text(text) => message.content.push(Block::Text {
                    text,
                    signature: None,
                }),
                Outcome::Error {
                    status,
                    message: text,
                } => {
                    let facts = ErrorFacts {
                        api: Some("openai-completions"),
                        provider: Some(&message.provider),
                        model: Some(&message.model),
                        message: Some(&text),
                        status,
                    };
                    message.error_id = Some(retry::classify_message(&facts, None));
                    message.stop_reason = StopReason::Error;
                    message.error_message = Some(text);
                    message.error_status = status;
                }
            }
            message
        })
    }
}

/// `moru translate --mock <script>`: scripted turns, then a fallback.
///
/// ```json
/// {"turns": [{"match": "gui.done", "error": {"status": 429, "message": "Too many requests"}}],
///  "then": "echo"}
/// ```
///
/// Each request takes the first unused turn whose `match` (if any) occurs in
/// its user message. A turn answers `text`, an `error`, or `echo` (every row
/// back as `<target>: <source>`), after `delay_ms`. With no turn left
/// the model echoes (`"then": "echo"`, the default) or fails (`"fail"`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockScript {
    #[serde(default)]
    pub turns: Vec<MockTurn>,
    #[serde(default)]
    pub then: Then,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Then {
    #[default]
    Echo,
    Fail,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockTurn {
    #[serde(default, rename = "match")]
    pub matches: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub echo: bool,
    #[serde(default)]
    pub error: Option<MockError>,
    #[serde(default)]
    pub delay_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockError {
    #[serde(default)]
    pub status: Option<u16>,
    pub message: String,
}

impl MockTurn {
    fn reply(self, messages: &Messages) -> Reply {
        let reply = match (self.error, self.text) {
            (Some(error), _) => Reply::error(error.status, error.message),
            (None, Some(text)) if !self.echo => Reply::text(text),
            _ => echo(messages),
        };
        reply.after(Duration::from_millis(self.delay_ms))
    }
}

/// Every row back as `<target>: <source>`: a stand-in translation that
/// keeps every placeholder.
pub fn echo(messages: &Messages) -> Reply {
    let target = prompt::target_of(messages).unwrap_or_default();
    let rows = prompt::asked(&messages.user).into_iter().map(|row| {
        let text = format!("{target}: {}", row.text);
        (row.id, text)
    });
    Reply::text(prompt::answer(rows))
}

/// One connected model for several roles of a job.
impl<T: TranslationModel + ?Sized> TranslationModel for Arc<T> {
    fn id(&self) -> String {
        (**self).id()
    }

    fn sees(&self) -> bool {
        (**self).sees()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        (**self).complete(request)
    }

    fn take_switches(&self) -> Vec<fallback::ModelSwitch> {
        (**self).take_switches()
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        (**self).ceiling_usd(request)
    }

    fn metered(&self) -> bool {
        (**self).metered()
    }

    fn batches(&self) -> Option<Arc<dyn crate::slow::RemoteBatches>> {
        (**self).batches()
    }
}
