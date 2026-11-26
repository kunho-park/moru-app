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
//! downloads the outcomes as the provider wrote them,
//! [`BatchClient::decode`] gives each `custom_id` its turn, in any order,
//! and [`BatchClient::cancel`] stops what has not run yet. Every call has a
//! deadline of its own ([`Deadlines`]). A submit whose answer was lost may
//! still have created its batch ([`BatchError::uncertain`]):
//! [`BatchClient::find`] looks for it before the requests go out again,
//! among the batches listed before the newest one the provider listed just
//! before the submit ([`BatchClient::newest`]), so no clock is compared with
//! the provider's.

mod anthropic;
mod openai;

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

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

/// The most pages [`BatchClient::find`] lists.
const FIND_PAGES: usize = 10;

/// Batches per listed page.
const PAGE_SIZE: usize = 100;

const MIB: usize = 1024 * 1024;

/// The most characters a provider takes in a `custom_id`
/// (Anthropic: `^[a-zA-Z0-9_-]{1,64}$`).
pub const CUSTOM_ID_MAX: usize = 64;

/// Hex characters of a request's replay digest ([`BatchRequest::custom_id`]):
/// 124 bits, so a 32-character submission id fits before it in a provider
/// `custom_id` ([`custom_id`]).
pub const DIGEST_CHARS: usize = 31;

/// The provider `custom_id` of the request with replay digest `digest` in
/// the submission named `submission`: `<submission>-<digest>`. Only the
/// submission that sent it can name it, so two jobs with the same requests
/// never take each other's results. `None` when it would not fit the
/// providers' `^[a-zA-Z0-9_-]{1,64}$`.
pub fn custom_id(submission: &str, digest: &str) -> Option<String> {
    let id = format!("{submission}-{digest}");
    let fits = !submission.is_empty()
        && !digest.contains('-')
        && id.len() <= CUSTOM_ID_MAX
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    fits.then_some(id)
}

/// The submission a provider `custom_id` names, if any, and the replay
/// digest it carries: `<submission>-<digest>`. Ids from builds before
/// submissions named them are a bare digest a character longer, read as
/// its first [`DIGEST_CHARS`].
pub fn split_custom_id(id: &str) -> (Option<&str>, &str) {
    match id.rsplit_once('-') {
        Some((submission, digest)) => (Some(submission), digest),
        None => (None, id.get(..DIGEST_CHARS).unwrap_or(id)),
    }
}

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
    /// When the provider created the batch, in Unix ms, if it says.
    pub created_ms: Option<u64>,
    /// The tag the batch was submitted with, if the provider keeps one
    /// (OpenAI's metadata).
    pub tag: Option<String>,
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
            created_ms: None,
            tag: None,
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
    /// The call that creates a batch went out and nothing says it failed to
    /// take effect: no answer in time, a connection lost after it opened, a
    /// server error, or an answer that is not a batch. The batch may exist:
    /// [`BatchClient::find`] it before the requests go out again.
    pub uncertain: bool,
}

impl BatchError {
    fn new(message: impl Into<String>) -> BatchError {
        BatchError {
            message: message.into(),
            status: None,
            transient: false,
            retry_after_ms: None,
            uncertain: false,
        }
    }

    /// A call that got no answer within `deadline` or lost its connection.
    /// Only a request that could not be built or a connection that never
    /// opened says nothing was sent, so a call that `creates` a batch is
    /// uncertain otherwise.
    fn transport(error: &reqwest::Error, deadline: Duration, creates: bool) -> BatchError {
        let unsent = error.is_builder() || error.is_connect();
        let message = if error.is_timeout() && !unsent {
            format!(
                "The provider did not answer in time ({:.1} s).",
                deadline.as_secs_f64()
            )
        } else {
            transport_failure(error).message
        };
        BatchError {
            transient: true,
            uncertain: creates && !unsent,
            ..BatchError::new(message)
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
    /// The request's replay digest ([`DIGEST_CHARS`] hex of the body): the
    /// same request always gets the same digest, so a resumed job recognizes
    /// the answer to a request it already sent. It goes out under
    /// [`custom_id`].
    pub custom_id: String,
    /// The body as the JSON text that goes into the upload.
    body: String,
    headers: Vec<(String, String)>,
    /// Where the streaming call goes, such as `/v1/responses`.
    path: String,
    /// The item's length in the upload, separator included.
    bytes: usize,
}

impl BatchRequest {
    /// What the batch item carries: the streaming call's body without
    /// `stream` and `stream_options`.
    pub fn body(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    /// The item's length in its route's upload, the separator after it
    /// included: what it adds toward [`BatchLimits::bytes`].
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The input tokens the item may queue, estimated at one per two bytes
    /// of its body, rounded up. Tokenizers average more bytes than that per
    /// token, so the estimate errs high.
    pub fn input_tokens(&self) -> u64 {
        (self.body.len() as u64).div_ceil(2)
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

/// How much one batch may carry ([`BatchClient::limits`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatchLimits {
    /// Requests in one batch.
    pub requests: usize,
    /// Upload bytes: the items' [`BatchRequest::bytes`] together.
    pub bytes: usize,
    /// Input tokens one batch may queue, as the items'
    /// [`BatchRequest::input_tokens`] together, when the provider caps them.
    pub input_tokens: Option<u64>,
}

/// How long each call may take, from connecting to the end of the answer.
/// A deadline that runs out fails the call as transient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadlines {
    /// A status, a cancel, each page of a listing, and OpenAI's batch
    /// creation.
    pub call: Duration,
    /// Each results download.
    pub download: Duration,
    /// Each upload (Anthropic's batch creation, OpenAI's input file), plus
    /// a second for every `upload_bytes_per_s` bytes it carries.
    pub upload: Duration,
    /// The uplink speed an upload's bytes are given time at; `0` gives them
    /// none.
    pub upload_bytes_per_s: u64,
}

impl Default for Deadlines {
    /// 30 s a call, 120 s a download, and 60 s an upload plus its bytes at
    /// 128 KiB/s.
    fn default() -> Deadlines {
        Deadlines {
            call: Duration::from_secs(30),
            download: Duration::from_secs(120),
            upload: Duration::from_secs(60),
            upload_bytes_per_s: 128 * 1024,
        }
    }
}

impl Deadlines {
    /// The deadline for uploading `bytes`.
    fn upload_for(&self, bytes: usize) -> Duration {
        let millis = (bytes as u64)
            .saturating_mul(1000)
            .checked_div(self.upload_bytes_per_s)
            .unwrap_or(0);
        self.upload.saturating_add(Duration::from_millis(millis))
    }
}

/// The newest batch a provider listed, and the provider's clock then
/// ([`BatchClient::newest`]): a submit made right after creates a batch
/// listed before it, close to that time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Newest {
    /// `None` when the provider lists no batch.
    pub id: Option<String>,
    /// The provider's time of the listing (its `Date` header), in Unix ms,
    /// if it said.
    pub at_ms: Option<u64>,
}

/// What [`BatchClient::find`] looks for: the batch a submit may have
/// created when its answer was lost.
#[derive(Clone, Copy, Debug)]
pub struct Lookup<'a> {
    /// The tag the submit sent; OpenAI keeps it on the batch.
    pub tag: &'a str,
    /// The items the submit carried (its requests that render, each id
    /// once): Anthropic keeps no tag, so its batch is told by its size.
    pub requests: u64,
    /// The newest batch the provider listed just before the submit
    /// ([`Newest::id`]): the submit's batch, if it made one, is listed
    /// before it. `None` when the provider listed none.
    pub after: Option<&'a str>,
    /// On the provider's clock, in Unix ms: a batch it says it created
    /// later is not the submit's (Anthropic, which keeps no tag).
    pub created_by_ms: Option<u64>,
    /// Batches accounted for already: never found.
    pub known: &'a [String],
}

/// One API key's batch endpoint for one model.
#[derive(Clone)]
pub struct BatchClient {
    client: Client,
    /// What the batch calls go over: the client's own transport unless
    /// [`BatchClient::with_http`] gave another.
    http: reqwest::Client,
    route: Route,
    key: String,
    /// The model at the batch rate card: results are priced with it.
    priced: Model,
    deadlines: Deadlines,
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
            http: client.http().clone(),
            route,
            key: key.to_owned(),
            priced,
            deadlines: Deadlines::default(),
        })
    }

    /// The same endpoint with `deadlines` instead of [`Deadlines::default`].
    pub fn with_deadlines(mut self, deadlines: Deadlines) -> BatchClient {
        self.deadlines = deadlines;
        self
    }

    /// The same endpoint over `http`. Every batch call carries its own
    /// deadline ([`Deadlines`]), so `http` needs no timeout of its own; a
    /// read timeout runs from sending until the answer begins, and would cut
    /// an upload short that its deadline still allows.
    pub fn with_http(mut self, http: reqwest::Client) -> BatchClient {
        self.http = http;
        self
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

    /// How much one batch may carry, under what each provider documents:
    /// Anthropic takes 100,000 requests or 256 MB per batch, OpenAI 50,000
    /// requests in an input file of up to 200 MB, and OpenAI's lowest usage
    /// tier queues 3,000,000 input tokens per model for its dearer models.
    /// Uploads stop at 32 MiB because one must finish inside its deadline
    /// on a slow uplink: 32 MiB at the default 128 KiB/s is 256 s on top of
    /// the upload's minute ([`Deadlines`]).
    pub fn limits(&self) -> BatchLimits {
        match self.route {
            Route::Anthropic => BatchLimits {
                requests: 10_000,
                bytes: 32 * MIB,
                input_tokens: None,
            },
            Route::OpenAi => BatchLimits {
                requests: 10_000,
                bytes: 32 * MIB,
                input_tokens: Some(2_500_000),
            },
        }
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
        let body = body.to_string();
        let custom_id = digest(&body);
        let path = url_path(&wire.url).to_owned();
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
            bytes: self.item_len(&path, body.len()),
            custom_id,
            body,
            headers,
            path,
        })
    }

    /// Send `requests` as one batch, each rendered as it goes into the
    /// upload: one that cannot be built is left out, and a repeated one goes
    /// once (the same digest is the same request). Each goes out under
    /// [`custom_id`] with `tag`, the submission's id; OpenAI also keeps `tag`
    /// on the batch for [`BatchClient::find`]. A `tag` that cannot name a
    /// `custom_id` sends nothing.
    pub async fn submit(&self, requests: &[Request], tag: &str) -> Result<BatchStatus, BatchError> {
        if custom_id(tag, &"0".repeat(DIGEST_CHARS)).is_none() {
            return Err(BatchError::new(format!("Not a submission id: {tag:?}")));
        }
        match self.route {
            Route::Anthropic => anthropic::submit(self, requests, tag).await,
            Route::OpenAi => openai::submit(self, requests, tag).await,
        }
    }

    /// The newest batch the provider lists, and its clock then: a submit
    /// made after this answer creates a batch listed before it, which is how
    /// [`BatchClient::find`] tells newer batches without the PC's clock.
    pub async fn newest(&self) -> Result<Newest, BatchError> {
        let (text, headers) = self
            .call_headers(
                Method::GET,
                &self.list_url(None, 1),
                &self.auth_headers(),
                None,
                self.deadlines.call,
                false,
            )
            .await?;
        let page = parse(&text, "a list of batches")?;
        Ok(Newest {
            id: page["data"]
                .as_array()
                .and_then(|data| data.first())
                .and_then(|batch| batch["id"].as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            at_ms: headers
                .get("date")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| httpdate::parse_http_date(value).ok())
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|since| u64::try_from(since.as_millis()).ok()),
        })
    }

    /// The batch a submit may have created when its answer was lost
    /// ([`BatchError::uncertain`]): one listed (newest first) before
    /// `lookup.after`, or anywhere when the provider listed none before the
    /// submit. On OpenAI it is the batch tagged `lookup.tag`. Anthropic
    /// keeps no tag, so there it is the oldest such batch of
    /// `lookup.requests` requests created by `lookup.created_by_ms`, by the
    /// provider's clock: the submit went out right after `lookup.after` was
    /// listed. Ids in `lookup.known` are passed over.
    ///
    /// A listing that cannot tell fails without a retry, since asking again
    /// would not tell either: one that ends without reaching `lookup.after`
    /// (the provider deleted it), or that reaches past ten pages of a
    /// hundred before it.
    pub async fn find(&self, lookup: &Lookup<'_>) -> Result<Option<BatchStatus>, BatchError> {
        let mut found: Option<BatchStatus> = None;
        let mut page_after: Option<String> = None;
        for _ in 0..FIND_PAGES {
            let url = self.list_url(page_after.as_deref(), PAGE_SIZE);
            let text = self.plain(Method::GET, &url, self.deadlines.call).await?;
            let page = parse(&text, "a list of batches")?;
            for batch in page["data"].as_array().into_iter().flatten() {
                let parsed = match self.route {
                    Route::Anthropic => anthropic::batch_of(batch),
                    Route::OpenAi => openai::batch_of(batch),
                };
                let Ok(batch) = parsed else {
                    continue;
                };
                if lookup.after == Some(batch.id.as_str()) {
                    // Everything from here on is older than the submit.
                    return Ok(found);
                }
                if lookup.known.contains(&batch.id) {
                    continue;
                }
                match self.route {
                    Route::OpenAi if batch.tag.as_deref() == Some(lookup.tag) => {
                        return Ok(Some(batch));
                    }
                    // Newest first: the last match is the oldest. One with no
                    // readable creation time is told by its place alone.
                    Route::Anthropic
                        if batch.total == lookup.requests
                            && batch
                                .created_ms
                                .zip(lookup.created_by_ms)
                                .is_none_or(|(at, by)| at <= by) =>
                    {
                        found = Some(batch);
                    }
                    _ => {}
                }
            }
            let last = page["last_id"]
                .as_str()
                .or_else(|| page["data"].as_array()?.last()?["id"].as_str());
            match last {
                Some(last) if page["has_more"].as_bool() == Some(true) => {
                    page_after = Some(checked_id(last)?.to_owned());
                }
                // The whole listing is newer than a submit before which the
                // provider listed nothing.
                _ if lookup.after.is_none() => return Ok(found),
                _ => {
                    return Err(BatchError::new(
                        "The provider no longer lists the batch that was newest when this \
                         submission went out, so its batch cannot be told from older ones.",
                    ));
                }
            }
        }
        Err(BatchError::new(format!(
            "The provider lists more than {} batches made since this submission went out, \
             more than a lookup reads.",
            FIND_PAGES * PAGE_SIZE
        )))
    }

    /// A page of `limit` batches, newest first, after the batch `after`.
    fn list_url(&self, after: Option<&str>, limit: usize) -> String {
        match self.route {
            Route::Anthropic => anthropic::list_url(self, after, limit),
            Route::OpenAi => openai::list_url(self, after, limit),
        }
    }

    pub async fn status(&self, id: &str) -> Result<BatchStatus, BatchError> {
        let id = checked_id(id)?;
        match self.route {
            Route::Anthropic => anthropic::status(self, id).await,
            Route::OpenAi => openai::status(self, id).await,
        }
    }

    /// The outcomes of an ended batch as the provider wrote them, one JSON
    /// line each, to keep before [`BatchClient::decode`] reads them.
    pub async fn results(&self, status: &BatchStatus) -> Result<String, BatchError> {
        let id = checked_id(&status.id)?;
        match self.route {
            Route::Anthropic => anthropic::results(self, id).await,
            Route::OpenAi => openai::results(self, status).await,
        }
    }

    /// Each line of [`BatchClient::results`] as the turn its request's
    /// streaming call would have ended with. A line that cannot be read is
    /// skipped, so a request the provider reports no outcome for is missing
    /// from the list.
    pub fn decode(&self, raw: &str) -> Vec<BatchResult> {
        raw.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|line| match self.route {
                Route::Anthropic => anthropic::result(self, &line),
                Route::OpenAi => openai::result(self, &line),
            })
            .collect()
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

    /// `requests` as items, each rendered when it is taken: one that cannot
    /// be built is left out, a repeated one comes once.
    fn items<'a>(&'a self, requests: &'a [Request]) -> impl Iterator<Item = BatchRequest> + 'a {
        let mut seen = HashSet::new();
        requests
            .iter()
            .filter_map(|request| self.render(request).ok())
            .filter(move |item| seen.insert(item.custom_id.clone()))
    }

    /// How long an item with `body` bytes of body is in this route's
    /// upload, the separator after it included, under the longest
    /// `custom_id` a submission gives it.
    fn item_len(&self, path: &str, body: usize) -> usize {
        let id = "0".repeat(CUSTOM_ID_MAX);
        let mut frame = String::new();
        match self.route {
            Route::Anthropic => anthropic::push_item(&mut frame, &id, ""),
            Route::OpenAi => openai::push_item(&mut frame, &id, path, ""),
        }
        frame.len() + body + 1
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

    /// A call that sends only the key and creates nothing: a status, a
    /// cancel, a listing, a download.
    async fn plain(
        &self,
        method: Method,
        url: &str,
        deadline: Duration,
    ) -> Result<String, BatchError> {
        self.call(method, url, &self.auth_headers(), None, deadline, false)
            .await
    }

    /// One call, given `deadline` to answer in full. A failed call that
    /// `creates` a batch is uncertain unless the provider refused it or the
    /// connection never opened.
    async fn call(
        &self,
        method: Method,
        url: &str,
        headers: &[(String, String)],
        body: Option<(&str, Vec<u8>)>,
        deadline: Duration,
        creates: bool,
    ) -> Result<String, BatchError> {
        self.call_headers(method, url, headers, body, deadline, creates)
            .await
            .map(|(text, _)| text)
    }

    /// [`BatchClient::call`], with the answer's headers.
    async fn call_headers(
        &self,
        method: Method,
        url: &str,
        headers: &[(String, String)],
        body: Option<(&str, Vec<u8>)>,
        deadline: Duration,
        creates: bool,
    ) -> Result<(String, HeaderMap), BatchError> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                map.insert(name, value);
            }
        }
        let mut builder = self
            .http
            .request(method, url)
            .headers(map)
            .timeout(deadline);
        if let Some((content_type, bytes)) = body {
            builder = builder.header("content-type", content_type).body(bytes);
        }
        let response = builder
            .send()
            .await
            .map_err(|error| BatchError::transport(&error, deadline, creates))?;
        let status = response.status().as_u16();
        let response_headers = response.headers().clone();
        // Taken, or failed on the provider's side: the batch may exist even
        // when the answer is lost. Only Anthropic's "overloaded" says the
        // request was turned away before anything was made; a 503 may come
        // from a proxy after it passed the request on.
        let may_exist = (200..300).contains(&status) || (status >= 500 && status != 529);
        let text = response
            .text()
            .await
            .map_err(|error| BatchError::transport(&error, deadline, creates && may_exist))?;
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
                uncertain: creates && may_exist,
            });
        }
        Ok((text, response_headers))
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

/// A request's replay digest: the same body, the same digest.
fn digest(body: &str) -> String {
    let mut hex: String = Sha256::digest(body.as_bytes())
        .iter()
        .take(DIGEST_CHARS.div_ceil(2))
        .map(|byte| format!("{byte:02x}"))
        .collect();
    hex.truncate(DIGEST_CHARS);
    hex
}

/// `text` as a JSON string.
fn push_json_str(out: &mut String, text: &str) {
    out.push_str(&Value::from(text).to_string());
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

/// A submit with nothing to send.
fn no_requests() -> BatchError {
    BatchError::new("A batch needs at least one request.")
}

/// What the call that creates a batch answered. An answer that cannot be
/// read as a batch may still come from one that exists.
fn created(status: Result<BatchStatus, BatchError>) -> Result<BatchStatus, BatchError> {
    status.map_err(|error| BatchError {
        uncertain: true,
        ..error
    })
}
