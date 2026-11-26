//! Batch endpoints for work that can wait: Anthropic's Message Batches and
//! OpenAI's Batch API, behind an API key on the provider's own route. Each
//! request goes out as the JSON its streaming call sends, without the
//! streaming fields; each result comes back as the [`AssistantMessage`]
//! that call would have produced, priced at the batch rate card
//! ([`batch_cost`]).
//!
//! A batch runs on its own: [`BatchClient::submit`] returns at once,
//! [`BatchClient::status`] says when every request has an outcome (within
//! 24 hours; what has not run by then expires), [`BatchClient::results`]
//! gives each `custom_id` its turn, in any order, and
//! [`BatchClient::cancel`] stops what has not run yet.

mod anthropic;
mod openai;

use std::collections::HashSet;
use std::fmt;

use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::catalog::{Model, ModelCost, Protocol, TokenCost, catalog};
use crate::client::{Client, fail, transport_failure};
use crate::http::{Failure, Frame};
use crate::retry;
use crate::types::{AssistantMessage, Request, StopReason};
use crate::wire::{self, Decoder};

/// Statuses below 500 that mean "the same call may work later".
const TRANSIENT_STATUS: [u16; 4] = [408, 409, 425, 429];

/// Streaming-call headers a batch call does not send.
const STREAM_ONLY_HEADERS: [&str; 4] = [
    "accept",
    "content-type",
    "session_id",
    "x-client-request-id",
];

/// The batch endpoint behind a client's route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Anthropic Message Batches: `POST /v1/messages/batches`.
    Anthropic,
    /// OpenAI Batch API: a JSONL file uploaded to `/files`, then `POST /batches`.
    OpenAi,
}

impl Route {
    /// `model`'s batch endpoint: the provider's own Messages or Responses
    /// route. Aggregators, subscriptions and local runners have none.
    pub fn of(model: &Model) -> Option<Route> {
        match (model.provider.as_str(), &model.protocol) {
            ("anthropic", Protocol::AnthropicMessages) => Some(Route::Anthropic),
            ("openai", Protocol::OpenAiResponses) => Some(Route::OpenAi),
            _ => None,
        }
    }
}

/// The rate card a batch is billed at: the catalog's batch row for the
/// model when it lists one, else the providers' published half price.
pub fn batch_cost(model: &Model) -> ModelCost {
    let listed = [format!("{}-batch", model.id), format!("{}:batch", model.id)]
        .iter()
        .find_map(|id| catalog().model(&model.provider, id));
    match listed {
        Some(row) => row.cost.clone(),
        None => scaled(&model.cost, 0.5),
    }
}

fn scaled(cost: &ModelCost, factor: f64) -> ModelCost {
    let scale = |rates: TokenCost| TokenCost {
        input: rates.input * factor,
        output: rates.output * factor,
        cache_read: rates.cache_read * factor,
        cache_write: rates.cache_write * factor,
    };
    let mut out = cost.clone();
    out.rates = scale(cost.rates);
    if let Some(tier) = &mut out.long_context {
        tier.rates = scale(tier.rates);
    }
    if let Some(schedule) = &mut out.time_based {
        for card in schedule.effective_rates.iter_mut().flatten() {
            card.rates = scale(card.rates);
            if let Some(tier) = &mut card.long_context {
                tier.rates = scale(tier.rates);
            }
        }
    }
    out
}

/// Where a batch is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchState {
    Running,
    /// Cancelled; requests already running still finish.
    Canceling,
    /// Every request has an outcome: results can be read.
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchStatus {
    pub id: String,
    pub state: BatchState,
    /// Requests with an outcome so far, of `total`.
    pub done: u64,
    pub total: u64,
    /// Why the whole batch failed (OpenAI rejects an input file it cannot
    /// use): every request ends with this error.
    pub failure: Option<String>,
    /// OpenAI's result files.
    output_file: Option<String>,
    error_file: Option<String>,
}

impl BatchStatus {
    pub fn new(id: impl Into<String>, state: BatchState) -> BatchStatus {
        BatchStatus {
            id: id.into(),
            state,
            done: 0,
            total: 0,
            failure: None,
            output_file: None,
            error_file: None,
        }
    }
}

/// One request's outcome: the turn its streaming call would have ended
/// with, an error turn when it failed, expired or was cancelled.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchResult {
    pub custom_id: String,
    pub message: AssistantMessage,
}

/// A batch call that failed as a whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchError {
    pub message: String,
    pub status: Option<u16>,
    /// A dropped connection, a timeout, throttling or a server error: the
    /// same call may work later.
    pub transient: bool,
    /// How long the provider asked to wait.
    pub retry_after_ms: Option<u64>,
}

impl BatchError {
    fn new(message: impl Into<String>) -> BatchError {
        BatchError {
            message: message.into(),
            status: None,
            transient: false,
            retry_after_ms: None,
        }
    }

    fn transport(error: &reqwest::Error) -> BatchError {
        BatchError {
            transient: true,
            ..BatchError::new(transport_failure(error).message)
        }
    }
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BatchError {}

/// One request rendered for a batch.
#[derive(Clone)]
pub struct BatchRequest {
    /// A digest of the body: the same request always gets the same id, so
    /// a resumed job recognizes the answer to a request it already sent.
    pub custom_id: String,
    body: Value,
    headers: Vec<(String, String)>,
    /// Where the streaming call goes, such as `/v1/responses`.
    path: String,
}

impl BatchRequest {
    /// What the batch item carries: the streaming call's body without
    /// `stream` and `stream_options`.
    pub fn body(&self) -> &Value {
        &self.body
    }
}

// The headers carry the API key.
impl fmt::Debug for BatchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BatchRequest")
            .field("custom_id", &self.custom_id)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// One API key's batch endpoint for one model.
#[derive(Clone)]
pub struct BatchClient {
    client: Client,
    route: Route,
    key: String,
    /// The model at the batch rate card: results are priced with it.
    priced: Model,
}

impl BatchClient {
    /// `None` unless `client` holds a fixed API key on a [`Route`]: a login
    /// bills a subscription, which has no batch endpoint.
    pub fn for_client(client: &Client) -> Option<BatchClient> {
        let route = Route::of(client.model())?;
        let key = client
            .fixed_key()
            .filter(|key| !key.is_empty() && !crate::auth::claude::is_oauth_token(key))?;
        let mut priced = client.model().clone();
        priced.cost = batch_cost(client.model());
        Some(BatchClient {
            client: client.clone(),
            route,
            key: key.to_owned(),
            priced,
        })
    }

    pub fn route(&self) -> Route {
        self.route
    }

    pub fn model(&self) -> &Model {
        self.client.model()
    }

    /// The rate card results are priced with.
    pub fn cost(&self) -> &ModelCost {
        &self.priced.cost
    }

    /// The most `request` can cost as a batch item, in US dollars.
    pub fn ceiling_usd(&self, request: &Request) -> f64 {
        self.client.ceiling_usd_at(request, &self.priced.cost)
    }

    /// `request` as a batch item: the body its streaming call would send,
    /// without the streaming fields. A request that cannot be built ends
    /// with the error turn its streaming call would end with.
    pub fn render(&self, request: &Request) -> Result<BatchRequest, Box<AssistantMessage>> {
        let wire = self
            .client
            .wire_request(request)
            .map_err(|failure| Box::new(self.error_turn(failure)))?;
        let mut body = wire.body;
        if let Value::Object(params) = &mut body {
            params.remove("stream");
            params.remove("stream_options");
        }
        let headers = wire
            .headers
            .into_iter()
            .filter(|(name, _)| {
                !STREAM_ONLY_HEADERS
                    .iter()
                    .any(|skip| name.eq_ignore_ascii_case(skip))
            })
            .collect();
        Ok(BatchRequest {
            custom_id: digest(&body),
            path: url_path(&wire.url).to_owned(),
            body,
            headers,
        })
    }

    /// Send `requests` as one batch. A repeated id goes out once: the same
    /// id is the same request.
    pub async fn submit(&self, requests: &[BatchRequest]) -> Result<BatchStatus, BatchError> {
        let Some(first) = requests.first() else {
            return Err(BatchError::new("A batch needs at least one request."));
        };
        let mut seen = HashSet::new();
        let unique: Vec<&BatchRequest> = requests
            .iter()
            .filter(|request| seen.insert(request.custom_id.as_str()))
            .collect();
        match self.route {
            Route::Anthropic => anthropic::submit(self, &first.headers, &unique).await,
            Route::OpenAi => openai::submit(self, &first.headers, &first.path, &unique).await,
        }
    }

    pub async fn status(&self, id: &str) -> Result<BatchStatus, BatchError> {
        let id = checked_id(id)?;
        match self.route {
            Route::Anthropic => anthropic::status(self, id).await,
            Route::OpenAi => openai::status(self, id).await,
        }
    }

    /// The outcomes of an ended batch. A request the provider reports no
    /// outcome for is missing from the list.
    pub async fn results(&self, status: &BatchStatus) -> Result<Vec<BatchResult>, BatchError> {
        let id = checked_id(&status.id)?;
        match self.route {
            Route::Anthropic => anthropic::results(self, id).await,
            Route::OpenAi => openai::results(self, status).await,
        }
    }

    /// Stop what has not run. Requests already running still finish and
    /// are billed.
    pub async fn cancel(&self, id: &str) -> Result<BatchStatus, BatchError> {
        let id = checked_id(id)?;
        match self.route {
            Route::Anthropic => anthropic::cancel(self, id).await,
            Route::OpenAi => openai::cancel(self, id).await,
        }
    }

    fn base(&self) -> &str {
        wire::trim_base(&self.client.model().base_url)
    }

    /// What every batch call sends: the key and the model's own headers.
    fn auth_headers(&self) -> Vec<(String, String)> {
        let mut headers: Vec<(String, String)> = match self.route {
            Route::Anthropic => vec![
                ("x-api-key".into(), self.key.clone()),
                (
                    "anthropic-version".into(),
                    wire::anthropic::API_VERSION.into(),
                ),
            ],
            Route::OpenAi => vec![("authorization".into(), format!("Bearer {}", self.key))],
        };
        for (name, value) in &self.client.model().headers {
            if !headers
                .iter()
                .any(|(existing, _)| existing.eq_ignore_ascii_case(name))
            {
                headers.push((name.clone(), value.clone()));
            }
        }
        headers
    }

    async fn call(
        &self,
        method: Method,
        url: &str,
        headers: &[(String, String)],
        body: Option<(&str, Vec<u8>)>,
    ) -> Result<String, BatchError> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                map.insert(name, value);
            }
        }
        let mut builder = self.client.http().request(method, url).headers(map);
        if let Some((content_type, bytes)) = body {
            builder = builder.header("content-type", content_type).body(bytes);
        }
        let response = builder
            .send()
            .await
            .map_err(|error| BatchError::transport(&error))?;
        let status = response.status().as_u16();
        let response_headers = response.headers().clone();
        let text = response
            .text()
            .await
            .map_err(|error| BatchError::transport(&error))?;
        if !(200..300).contains(&status) {
            let failure = wire::http_failure(
                &self.client.model().protocol,
                status,
                &response_headers,
                &text,
                url,
            );
            return Err(BatchError {
                message: failure.message,
                status: Some(status),
                transient: status >= 500 || TRANSIENT_STATUS.contains(&status),
                retry_after_ms: retry::retry_after_ms_from_headers(&response_headers),
            });
        }
        Ok(text)
    }

    /// The error turn a streaming call ends with for `failure`.
    fn error_turn(&self, failure: Failure) -> AssistantMessage {
        let model = self.client.model();
        let mut message = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
        message.error_id =
            Some(failure.classify(model.protocol.as_str(), &model.provider, &model.id));
        message.stop_reason = StopReason::Error;
        message.error_message = Some(failure.message);
        message.error_status = failure.status;
        message
    }

    /// An HTTP error body a request ended with, worded as its streaming
    /// call words it.
    fn http_error_turn(&self, status: u16, body: &Value) -> AssistantMessage {
        let failure = wire::http_failure(
            &self.client.model().protocol,
            status,
            &HeaderMap::new(),
            &body.to_string(),
            "",
        );
        self.error_turn(failure)
    }

    /// A request that never ran (expired or cancelled): sent again later, it
    /// may run.
    fn unrun_turn(&self, message: String) -> AssistantMessage {
        self.error_turn(Failure {
            flags: retry::Flag::TRANSIENT,
            ..Failure::new(message)
        })
    }
}

/// Feed a whole response through the protocol's stream decoder, as frames
/// of the stream that would have carried it: the same blocks, stop reason,
/// usage and cost as the streaming call.
fn replay(mut decoder: Box<dyn Decoder>, frames: Vec<Frame>) -> AssistantMessage {
    let mut events = Vec::new();
    let mut outcome = Ok(());
    for frame in &frames {
        match decoder.frame(frame, &mut events) {
            Ok(false) => events.clear(),
            Ok(true) => break,
            Err(failure) => {
                outcome = Err(failure);
                break;
            }
        }
    }
    if outcome.is_ok() {
        outcome = decoder.end(&mut events);
    }
    if let Err(failure) = outcome {
        fail(decoder.as_mut(), failure, &mut events);
    }
    decoder.message().clone()
}

fn digest(body: &Value) -> String {
    Sha256::digest(body.to_string().as_bytes())
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The scheme-and-host-less part of a URL.
fn url_path(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.find('/').map_or("/", |index| &rest[index..])
}

/// A batch id as it goes into a path: the providers' ids are word
/// characters, and anything else would address another endpoint.
fn checked_id(id: &str) -> Result<&str, BatchError> {
    if !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        Ok(id)
    } else {
        Err(BatchError::new(format!("Not a batch id: {id:?}")))
    }
}

/// A provider answer that should have been JSON.
fn parse(text: &str, what: &str) -> Result<Value, BatchError> {
    serde_json::from_str(text).map_err(|_| {
        BatchError::new(format!(
            "The provider answered with something other than {what}."
        ))
    })
}
