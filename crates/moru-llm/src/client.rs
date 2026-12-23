//! A model client: builds the protocol request, streams the response and
//! turns it into [`Event`]s.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_util::{Stream, StreamExt};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio::sync::mpsc;

use crate::auth::{CredentialSource, ResolvedCredential};
use crate::catalog::{Model, Protocol};
use crate::claude_code::{self, Seat};
use crate::cost::now_ms;
use crate::event::{DoneReason, ErrorReason, Event};
use crate::http::{Failure, Frame, FrameReader};
use crate::types::{AssistantMessage, Effort, Request, StopReason};
use crate::wire::{self, Decoder, EffortPolicy, Prepared, WireRequest};

/// Talks to one model with one credential.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    model: Model,
    api_key: Option<String>,
    effort_policy: EffortPolicy,
    /// A login looked up (and refreshed) before every request.
    source: Option<Arc<dyn CredentialSource>>,
    /// The person's Claude Code, which answers in place of a server.
    seat: Option<Seat>,
}

impl Client {
    pub fn new(model: Model, api_key: Option<String>) -> Self {
        Self::with_http_client(model, api_key, reqwest::Client::new())
    }

    /// Lets an embedding app constrain redirects, proxies and request timeouts.
    pub fn with_http_client(model: Model, api_key: Option<String>, http: reqwest::Client) -> Self {
        Client {
            http,
            model,
            api_key,
            effort_policy: EffortPolicy::ProtocolDefault,
            source: None,
            seat: None,
        }
    }

    pub(crate) fn for_claude_code(model: Model, seat: Seat) -> Self {
        Client {
            seat: Some(seat),
            ..Client::new(model, None)
        }
    }

    /// A client whose token comes from `source` right before each request,
    /// so an expiring login is refreshed first.
    pub fn with_credential_source(model: Model, source: Arc<dyn CredentialSource>) -> Self {
        Client {
            source: Some(source),
            ..Client::new(model, None)
        }
    }

    /// Fall back to this model's verified preference when the caller did not
    /// explicitly choose an effort or disable reasoning.
    pub fn with_default_effort(mut self, effort: Option<Effort>) -> Self {
        self.effort_policy = EffortPolicy::Verified(effort);
        self
    }

    pub fn model(&self) -> &Model {
        &self.model
    }

    /// The Claude Code account behind the answers, when they come from there.
    pub fn claude_code(&self) -> Option<&claude_code::Account> {
        self.seat.as_ref().map(Seat::account)
    }

    /// The fixed API key, when no login supplies the token.
    pub(crate) fn fixed_key(&self) -> Option<&str> {
        self.api_key.as_deref().filter(|_| self.source.is_none())
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// The HTTP request [`Client::stream`] would send (with the fixed key; a
    /// login's token is only looked up when streaming).
    pub fn wire_request(&self, request: &Request) -> Result<WireRequest, Failure> {
        wire::build(&Prepared::new(
            &self.model,
            request,
            self.api_key.clone(),
            self.effort_policy,
        ))
    }

    /// The most one call with `request` can cost, in US dollars: what a job
    /// holds back from its budget while the call is out. A login bills the
    /// subscription's quota, not money, so it reserves nothing.
    pub fn ceiling_usd(&self, request: &Request) -> f64 {
        if self.source.is_some() {
            return 0.0;
        }
        self.ceiling_usd_at(request, &self.model.cost)
    }

    /// [`Client::ceiling_usd`] at another rate card, such as a batch
    /// discount's: the prompt's token bound and the output cap the built
    /// request carries (the model's own when it sends none).
    pub fn ceiling_usd_at(&self, request: &Request, cost: &crate::catalog::ModelCost) -> f64 {
        let Ok(wire) = self.wire_request(request) else {
            // A request that cannot be built is never sent.
            return 0.0;
        };
        let output = output_of(&wire, &self.model, request);
        let own = match &self.seat {
            Some(_) => claude_code::OVERHEAD_TOKENS,
            None => 0,
        };
        crate::cost::ceiling_usd(
            cost,
            crate::cost::prompt_token_bound(request) + own,
            output,
            request.cache_retention == crate::types::CacheRetention::Long,
            Some(now_ms()),
        )
    }

    /// Streams one assistant turn. The stream always starts with
    /// [`Event::Start`] and ends with `Done` or `Error`; dropping it cancels
    /// the request.
    pub fn stream(&self, request: &Request) -> EventStream {
        let (sender, receiver) = mpsc::unbounded_channel();
        match &self.source {
            None => {
                let credential = ResolvedCredential {
                    token: self.api_key.clone().unwrap_or_default(),
                    ..ResolvedCredential::default()
                };
                self.start(request, credential, sender);
            }
            Some(source) => {
                let source = source.clone();
                let client = self.clone();
                let request = request.clone();
                tokio::spawn(async move {
                    match source.credential().await {
                        Ok(credential) => client.start(&request, credential, sender),
                        Err(error) => {
                            let prepared =
                                Prepared::new(&client.model, &request, None, client.effort_policy);
                            let mut decoder = wire::decoder(&prepared, now_ms());
                            let _ = sender.send(Event::Start);
                            let failure = Failure::new(error.to_string());
                            let _ = sender.send(fail(decoder.as_mut(), failure, &mut Vec::new()));
                        }
                    }
                });
            }
        }
        EventStream { receiver }
    }

    /// [`Client::stream`] with a credential the caller looked up itself, in
    /// place of the client's own.
    pub fn stream_as(&self, request: &Request, credential: ResolvedCredential) -> EventStream {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.start(request, credential, sender);
        EventStream { receiver }
    }

    fn start(
        &self,
        request: &Request,
        credential: ResolvedCredential,
        sender: mpsc::UnboundedSender<Event>,
    ) {
        let key = Some(credential.token).filter(|token| !token.is_empty());
        let mut prepared = Prepared::new(&self.model, request, key, self.effort_policy);
        prepared.account_id = credential.account_id;
        let started_ms = now_ms();
        let mut decoder = match &self.seat {
            Some(seat) => seat.decoder(&self.model, started_ms),
            None => wire::decoder(&prepared, started_ms),
        };
        match wire::build(&prepared) {
            Ok(wire) => {
                let job = Job {
                    http: self.http.clone(),
                    protocol: self.model.protocol.clone(),
                    seat: self.seat.clone(),
                    wire,
                    sender,
                };
                tokio::spawn(job.run(decoder));
            }
            Err(failure) => {
                let _ = sender.send(Event::Start);
                let _ = sender.send(fail(decoder.as_mut(), failure, &mut Vec::new()));
            }
        }
    }

    /// Runs a turn to the end and returns the finished message (an error turn
    /// carries `stop_reason` `error` and the message).
    pub async fn complete(&self, request: &Request) -> AssistantMessage {
        let mut stream = self.stream(request);
        let mut last = None;
        while let Some(event) = stream.next().await {
            if let Event::Done { message, .. } | Event::Error { message, .. } = event {
                last = Some(message);
            }
        }
        last.unwrap_or_else(|| {
            let mut message = AssistantMessage::new(
                self.model.protocol.clone(),
                &self.model.provider,
                &self.model.id,
            );
            message.stop_reason = StopReason::Aborted;
            message
        })
    }
}

/// The output tokens one call with `request` lets `model` bill, thinking
/// included, as a client with the default reasoning level `effort`
/// ([`Client::with_default_effort`]) builds it: what [`Client::ceiling_usd`]
/// holds for the answer. `None` when the request cannot be built at that
/// level, so such a call never goes out.
pub fn output_tokens(model: &Model, effort: Option<Effort>, request: &Request) -> Option<u64> {
    let wire = build_at(model, effort, request)?;
    Some(output_of(&wire, model, request))
}

/// The thinking the reasoning level `effort` adds to one call with
/// `request`: the room its request makes on top of the answer's cap — the
/// level's budget where the protocol raises the cap for thinking
/// (Anthropic, Google), none where thinking stays inside it (OpenAI). Zero
/// when either request cannot be built.
pub fn thinking_tokens(model: &Model, effort: Effort, request: &Request) -> u64 {
    let sent = |effort| build_at(model, effort, request)?.sent_cap();
    match (sent(Some(effort)), sent(None)) {
        (Some(thinking), Some(answer)) => thinking.saturating_sub(answer),
        _ => 0,
    }
}

/// `request` as a client with the default reasoning level `effort` builds
/// it for `model`, without a credential.
fn build_at(model: &Model, effort: Option<Effort>, request: &Request) -> Option<WireRequest> {
    let prepared = Prepared::new(model, request, None, EffortPolicy::Verified(effort));
    wire::build(&prepared).ok()
}

/// The output tokens `wire`, built for `model` from `request`, lets it bill:
/// the cap it carries, in whichever field its protocol uses, or the model's
/// own where it sends none, since the provider then stops there.
fn output_of(wire: &WireRequest, model: &Model, request: &Request) -> u64 {
    wire.output_cap()
        .or(model.max_tokens)
        .or(request.max_tokens)
        .unwrap_or(0)
}

/// The events of one turn.
pub struct EventStream {
    receiver: mpsc::UnboundedReceiver<Event>,
}

impl EventStream {
    pub async fn next(&mut self) -> Option<Event> {
        self.receiver.recv().await
    }
}

impl Stream for EventStream {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        self.receiver.poll_recv(cx)
    }
}

struct Job {
    http: reqwest::Client,
    protocol: Protocol,
    seat: Option<Seat>,
    wire: WireRequest,
    sender: mpsc::UnboundedSender<Event>,
}

impl Job {
    async fn run(self, mut decoder: Box<dyn Decoder>) {
        let Job {
            http,
            protocol,
            seat,
            wire,
            sender,
        } = self;
        let early_start = wire::starts_before_response(&protocol);
        if early_start && sender.send(Event::Start).is_err() {
            return;
        }
        let mut events = Vec::new();
        let answer = async {
            match &seat {
                Some(seat) => {
                    claude_code::drive(seat, &wire, decoder.as_mut(), &sender, &mut events).await
                }
                None => {
                    drive(
                        &http,
                        &protocol,
                        &wire,
                        decoder.as_mut(),
                        &sender,
                        &mut events,
                    )
                    .await
                }
            }
        };
        // A dropped stream ends the request at once, also while the provider
        // has not answered: dropping `drive` closes the connection.
        let outcome = tokio::select! {
            biased;
            () = sender.closed() => return,
            outcome = answer => outcome,
        };
        let last = match outcome {
            Ok(()) => match decoder.end(&mut events) {
                Ok(()) => {
                    let message = decoder.message().clone();
                    Event::Done {
                        reason: DoneReason::from_stop(message.stop_reason),
                        message,
                    }
                }
                Err(failure) => fail(decoder.as_mut(), failure, &mut events),
            },
            Err(Some(failure)) => fail(decoder.as_mut(), failure, &mut events),
            // The consumer went away.
            Err(None) => return,
        };
        for event in events.drain(..).chain(std::iter::once(last)) {
            if sender.send(event).is_err() {
                return;
            }
        }
    }
}

/// Sends the request and feeds the body through the decoder. `Err(None)`
/// means the receiver was dropped.
async fn drive(
    http: &reqwest::Client,
    protocol: &Protocol,
    wire: &WireRequest,
    decoder: &mut dyn Decoder,
    sender: &mpsc::UnboundedSender<Event>,
    events: &mut Vec<Event>,
) -> Result<(), Option<Failure>> {
    let mut headers = HeaderMap::new();
    for (name, value) in &wire.headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    }
    let response = http
        .post(&wire.url)
        .headers(headers)
        .body(wire.body.to_string())
        .send()
        .await
        .map_err(|error| Some(transport_failure(&error)))?;
    let status = response.status();
    if !status.is_success() {
        let headers = response.headers().clone();
        let body = response.text().await.unwrap_or_default();
        return Err(Some(wire::http_failure(
            protocol,
            status.as_u16(),
            &headers,
            &body,
            &wire.url,
        )));
    }
    crate::plan::read_headers(&decoder.message().provider, response.headers());
    if !wire::starts_before_response(protocol) {
        sender.send(Event::Start).map_err(|_| None)?;
    }
    let mut reader = FrameReader::new(wire::framing(protocol));
    let mut frames: Vec<Frame> = Vec::new();
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|error| Some(transport_failure(&error)))?;
        reader.push(&chunk, &mut frames);
        if feed(decoder, &mut frames, sender, events)? {
            return Ok(());
        }
    }
    reader.finish(&mut frames);
    feed(decoder, &mut frames, sender, events)?;
    Ok(())
}

/// Decodes buffered frames and forwards their events. `Ok(true)` once the
/// protocol's terminal event arrived.
pub(crate) fn feed(
    decoder: &mut dyn Decoder,
    frames: &mut Vec<Frame>,
    sender: &mpsc::UnboundedSender<Event>,
    events: &mut Vec<Event>,
) -> Result<bool, Option<Failure>> {
    for frame in frames.drain(..) {
        let terminal = decoder.frame(&frame, events).map_err(Some)?;
        for event in events.drain(..) {
            sender.send(event).map_err(|_| None)?;
        }
        if terminal {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn transport_failure(error: &reqwest::Error) -> Failure {
    let mut message = if error.is_timeout() {
        "Request timed out".to_owned()
    } else if error.is_connect() {
        "Connection error.".to_owned()
    } else {
        format!("Network error: {error}")
    };
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message = format!("{message} ({cause})");
        source = cause.source();
    }
    Failure::new(message)
}

/// Settles a failed turn: closes what the protocol closes, records the error
/// on the message and returns the terminal `Error` event.
pub(crate) fn fail(decoder: &mut dyn Decoder, failure: Failure, events: &mut Vec<Event>) -> Event {
    decoder.close_on_failure(events);
    let message = decoder.message();
    let id = failure.classify(message.protocol.as_str(), &message.provider, &message.model);
    message.stop_reason = if failure.aborted {
        StopReason::Aborted
    } else {
        StopReason::Error
    };
    message.error_message = Some(failure.message);
    message.error_status = failure.status;
    message.error_id = Some(id);
    Event::Error {
        reason: if failure.aborted {
            ErrorReason::Aborted
        } else {
            ErrorReason::Error
        },
        message: message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::catalog;
    use crate::types::{Message, UserContent};

    /// A call asking for 8,192 answer tokens, as a translation batch does.
    fn call() -> Request {
        Request {
            messages: vec![Message::User(UserContent::Text("Translate.".into()))],
            max_tokens: Some(8_192),
            ..Request::default()
        }
    }

    fn model(provider: &str, id: &str) -> &'static Model {
        catalog().model(provider, id).unwrap()
    }

    #[test]
    fn anthropic_adds_the_levels_thinking_budget() {
        let haiku = model("anthropic", "claude-haiku-4-5");
        assert_eq!(output_tokens(haiku, None, &call()), Some(8_192));
        assert_eq!(
            output_tokens(haiku, Some(Effort::Low), &call()),
            Some(12_288)
        );
        assert_eq!(
            output_tokens(haiku, Some(Effort::XHigh), &call()),
            Some(40_960)
        );
        assert_eq!(thinking_tokens(haiku, Effort::Low, &call()), 4_096);
        assert_eq!(thinking_tokens(haiku, Effort::XHigh, &call()), 32_768);
        // Adaptive thinking leaves the same room.
        let adaptive = model("anthropic", "claude-haiku-5-5");
        assert_eq!(
            output_tokens(adaptive, Some(Effort::Medium), &call()),
            Some(16_384)
        );
        assert_eq!(thinking_tokens(adaptive, Effort::Medium, &call()), 8_192);
        // A level the model lacks is never sent.
        assert_eq!(output_tokens(haiku, Some(Effort::Max), &call()), None);
        assert_eq!(thinking_tokens(haiku, Effort::Max, &call()), 0);
    }

    #[test]
    fn google_adds_the_levels_headroom() {
        // A budget: the hold counts it again on top of the raised cap, in
        // case the provider bills it beside the answer.
        let flash = model("google", "gemini-2.5-flash");
        assert_eq!(thinking_tokens(flash, Effort::High, &call()), 24_576);
        assert_eq!(
            output_tokens(flash, Some(Effort::High), &call()),
            Some(8_192 + 2 * 24_576)
        );
        // A level: its headroom over the lowest, which the model always
        // thinks at.
        let leveled = model("google", "gemini-3-flash-preview");
        assert_eq!(
            output_tokens(leveled, Some(Effort::High), &call()),
            Some(24_576)
        );
        assert_eq!(output_tokens(leveled, None, &call()), Some(9_216));
        assert_eq!(thinking_tokens(leveled, Effort::High, &call()), 15_360);
    }

    #[test]
    fn openai_keeps_thinking_inside_the_answers_cap() {
        let mini = model("openai", "gpt-5-mini");
        assert_eq!(output_tokens(mini, None, &call()), Some(8_192));
        assert_eq!(
            output_tokens(mini, Some(Effort::High), &call()),
            Some(8_192)
        );
        assert_eq!(thinking_tokens(mini, Effort::High, &call()), 0);
    }

    #[test]
    fn the_hold_counts_the_same_output() {
        let haiku = model("anthropic", "claude-haiku-4-5");
        let client = Client::new(haiku.clone(), Some("key".into()))
            .with_default_effort(Some(Effort::Medium));
        let output = output_tokens(haiku, Some(Effort::Medium), &call()).unwrap();
        let held = crate::cost::ceiling_usd(
            &haiku.cost,
            crate::cost::prompt_token_bound(&call()),
            output,
            false,
            None,
        );
        assert_eq!(client.ceiling_usd(&call()), held);
    }
}
