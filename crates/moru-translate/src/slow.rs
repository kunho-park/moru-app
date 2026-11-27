//! Slow mode (HARNESS §5-8): the lane's calls go to the provider's batch
//! endpoint ([`moru_llm::batch`]) at the batch price and come back within a
//! day, instead of one streaming call each.
//!
//! **Rounds.** A round is every call the lane's batches make before they all
//! wait: the first translate call of each batch of a wave, then each repair
//! pass. The lane renders them exactly as it renders streaming calls, at the
//! wave's one ledger version, and the next wave waits for this one, since
//! its prompts use what this one decided. Answers go back to the waiting
//! batches and through the same validation, repair and journal as streaming
//! answers; what failed goes out in the next round, within the lane's own
//! retry limits. Curation and the term desk keep their streaming calls.
//!
//! **Submissions.** Once every batch waits, the round goes out as one or more
//! submissions, one at a time. Each carries the queued requests, in order,
//! that one batch may hold ([`BatchLimits`]: requests, bytes, and where the
//! provider caps what it queues, input tokens counted with the batches
//! already out) and that the job's budget has room for
//! ([`crate::budget::Budget::reserve_some`]); the rest follow as room frees.
//! Queued requests share their system prompt.
//!
//! **At most once.** Just before a submission goes out, the provider lists
//! its newest batch; the submission is journaled (`remote`: a fresh name,
//! the custom ids, the hold, when, that newest batch) before it goes out,
//! and is sent under that name as its tag; the provider's batch id follows
//! (`remote_id`). One whose answer was lost — a dropped connection, a
//! deadline, a server error, a crash — keeps its hold and is never sent
//! again blindly: the job pauses, and a resumed run looks its batch up among
//! the batches listed before that newest one, never by the PC's clock
//! (OpenAI by tag, Anthropic by request count), and adopts it, or, when none
//! turns up within [`crate::TransportPolicy::slow_lookup_window`] of the
//! submission, ends it as never sent and sends its requests again. A batch
//! adopted that way whose results hold none of the submission's requests
//! was someone else's: the submission is looked up again, never with it,
//! and the batch is left for whoever owns it.
//!
//! **Refusals.** A provider that refuses a submission outright pauses the
//! job with its reason, as [`PauseReason::Quota`] when it says what a
//! streaming call out of credit says. Throttling, or a provider that cannot
//! be reached, sends it again after a wait that doubles up to
//! `slow_poll_max`, shown as [`LaneEvent::SubmitWait`]; once that has gone
//! on for [`crate::TransportPolicy::capacity_give_up`], the job pauses
//! resumably with when to try again.
//!
//! **Collection.** A batch is asked about after `slow_poll_first`, the waits
//! growing ×1.5 to `slow_poll_max`, until the provider says it ended — a
//! cancelled one too. Its results are kept in the job folder, synced, before
//! its `remote_end` is journaled with what it cost, in one record: a crash
//! can neither lose them nor count them twice. Answers nobody waits for yet
//! stay kept, and a resumed run answers those requests from them. Kept
//! results are forgotten once the lane has used every answer in them, and
//! when the job completes. A batch the provider will not report on keeps its
//! hold as 「과금 여부 미상」 and pauses the job, nothing in it going out
//! again, until it has surely ended
//! ([`crate::TransportPolicy::slow_surely_ended`] after its submission):
//! then its whole hold counts as spent (`remote_end: lost`) and its
//! requests go out again.
//!
//! **Stopping.** Pause stops new submissions at once: a submission under way
//! settles, questions to the provider are dropped, and the batches out stay
//! open in the journal for the next run — they keep running at the provider
//! and may be billed. Stop also cancels them and gives them
//! `slow_cancel_wait` to end, so what they billed is counted; a cancel that
//! failed, or a batch still ending, stays open for a later run or the job's
//! deletion.
//!
//! A pause while a repair round is out pays for that round and wastes it:
//! its answers are kept and collected, but a resumed lane starts those rows
//! from their first call again, because the journal keeps only rows that
//! passed, never the failed answer a repair request is built from, so no
//! later request asks for the kept repair answers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use moru_llm::batch::{
    BatchClient, BatchError, BatchLimits, BatchResult, BatchState, BatchStatus, DIGEST_CHARS,
    Lookup, Newest, split_custom_id,
};
use moru_llm::retry::{self, ErrorFacts, Flag};
use moru_llm::{AssistantMessage, Protocol, Request, StopReason};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;
use uuid::Uuid;

use crate::budget::Reservation;
use crate::job::{
    Checkpoint, JobControl, Pause, PauseReason, RemoteEnd, RemoteRecord, UsageTotals, now_ms,
};
use crate::lane::{EventSink, LaneEvent, TransportPolicy};
use crate::model::{BoxFuture, TranslationModel};
use crate::translator::{CallError, classify};

/// The protocol of a turn the driver made for a call no provider answered.
const NO_ANSWER: &str = "moru-batch";
/// How much of a provider's reason a pause keeps.
const DETAIL_CHARS: usize = 500;
/// The longest wait between two questions about a cancelled batch.
const ENDING_POLL: Duration = Duration::from_secs(5);

/// One request as a batch carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The id it goes out under: the same request, the same id.
    pub custom_id: String,
    /// What it adds to an upload.
    pub bytes: usize,
    /// Input tokens it may queue at the provider, estimated.
    pub input_tokens: u64,
}

/// A model's batch endpoint: requests sent together, answered within a day
/// at the batch price.
pub trait RemoteBatches: Send + Sync {
    /// `provider/model` the requests go to.
    fn model(&self) -> String;
    /// The most `request` can cost as a batch item, in US dollars.
    fn ceiling_usd(&self, request: &Request) -> f64;
    /// How `request` goes out; the error turn its call ends with when it
    /// cannot be built.
    fn item(&self, request: &Request) -> Result<Item, Box<AssistantMessage>>;
    /// The most one batch carries.
    fn limits(&self) -> BatchLimits;
    /// Send `requests` as one batch, tagged `tag`.
    fn submit<'a>(
        &'a self,
        requests: &'a [Request],
        tag: &'a str,
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>>;
    /// The newest batch the provider lists, and its clock then: what a
    /// submission makes right after is listed before it ([`Lookup::after`]).
    fn newest(&self) -> BoxFuture<'_, Result<Newest, BatchError>>;
    /// The batch a submission whose answer was lost made, if the provider
    /// lists one.
    fn find<'a>(
        &'a self,
        lookup: &'a Lookup<'a>,
    ) -> BoxFuture<'a, Result<Option<BatchStatus>, BatchError>>;
    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>>;
    /// An ended batch's results as the provider sent them: what the job
    /// keeps until they are used.
    fn results<'a>(&'a self, status: &'a BatchStatus) -> BoxFuture<'a, Result<String, BatchError>>;
    /// The outcome of each request in kept results, in any order.
    fn decode(&self, raw: &str) -> Vec<BatchResult>;
    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>>;
}

impl RemoteBatches for BatchClient {
    fn model(&self) -> String {
        let model = BatchClient::model(self);
        format!("{}/{}", model.provider, model.id)
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        BatchClient::ceiling_usd(self, request)
    }

    fn item(&self, request: &Request) -> Result<Item, Box<AssistantMessage>> {
        self.render(request).map(|rendered| Item {
            bytes: rendered.bytes(),
            input_tokens: rendered.input_tokens(),
            custom_id: rendered.custom_id,
        })
    }

    fn limits(&self) -> BatchLimits {
        BatchClient::limits(self)
    }

    fn submit<'a>(
        &'a self,
        requests: &'a [Request],
        tag: &'a str,
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(BatchClient::submit(self, requests, tag))
    }

    fn newest(&self) -> BoxFuture<'_, Result<Newest, BatchError>> {
        Box::pin(BatchClient::newest(self))
    }

    fn find<'a>(
        &'a self,
        lookup: &'a Lookup<'a>,
    ) -> BoxFuture<'a, Result<Option<BatchStatus>, BatchError>> {
        Box::pin(BatchClient::find(self, lookup))
    }

    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(BatchClient::status(self, id))
    }

    fn results<'a>(&'a self, status: &'a BatchStatus) -> BoxFuture<'a, Result<String, BatchError>> {
        Box::pin(BatchClient::results(self, status))
    }

    fn decode(&self, raw: &str) -> Vec<BatchResult> {
        BatchClient::decode(self, raw)
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(BatchClient::cancel(self, id))
    }
}

/// What the driver needs from the run it serves.
pub(crate) struct Drive<'d> {
    pub control: &'d JobControl,
    pub journal: Option<&'d Checkpoint>,
    pub events: EventSink<'d>,
    /// Stop the run resumably: the budget, the journal or the provider
    /// stopped a submission.
    pub interrupt: &'d (dyn Fn(Pause) + Send + Sync),
    /// Submissions a resumed run's journal still has open.
    pub resumed: &'d [RemoteRecord],
}

struct Call {
    task: u64,
    reply: oneshot::Sender<AssistantMessage>,
}

/// A request waiting for a submission.
struct Queued {
    /// The request without its system prompt, which `system` shares with
    /// the other requests of its kind.
    request: Request,
    system: Arc<Vec<String>>,
    item: Item,
    ceiling: f64,
    tickets: Vec<u64>,
}

impl Queued {
    /// The request as it goes out.
    fn request(&self) -> Request {
        Request {
            system: self.system.as_ref().clone(),
            ..self.request.clone()
        }
    }
}

/// A request in a submission: the calls waiting on it.
#[derive(Default)]
struct Out {
    tickets: Vec<u64>,
    /// A waiting call's request, kept until its batch is collected: it goes
    /// out again if the provider turns out to have no such batch, or one it
    /// will never report on.
    parked: Option<Queued>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The answer to its submission was lost: look its batch up.
    Unconfirmed,
    /// At the provider.
    Running,
}

/// A submission at the provider, or maybe there.
struct Remote {
    record: RemoteRecord,
    hold: Reservation,
    phase: Phase,
    next_poll: Instant,
    interval: Duration,
    /// A question about it is out, or this run may not ask about it.
    busy: bool,
}

struct SubmitWait {
    wake: Instant,
    deadline: Instant,
    resume_at_ms: Option<u64>,
    message: String,
}

#[derive(Default)]
struct State {
    next_id: u64,
    /// Live lane tasks and how many of their calls wait for an answer: one
    /// waiting for none is still working.
    tasks: HashMap<u64, usize>,
    calls: HashMap<u64, Call>,
    /// Requests waiting to go out, in order, by custom id.
    queued: IndexMap<String, Queued>,
    /// Requests in a submission, by custom id.
    out: HashMap<String, Out>,
    /// Collected answers nobody asked for yet, by custom id, with the kept
    /// results each came from.
    ready: HashMap<String, (AssistantMessage, String)>,
    /// Kept results with answers not yet used: the custom ids left in each.
    kept: HashMap<String, HashSet<String>>,
    /// Kept results whose every answer was used, forgotten once the lane has
    /// journaled what it made of them.
    used: Vec<String>,
    batches: Vec<Remote>,
    /// Holds of open submissions to another model, which this run cannot
    /// ask about.
    foreign: Vec<Reservation>,
    /// Every batch id the job is known to have: a lookup never adopts one.
    known: HashSet<String>,
    /// System prompts queued requests share.
    systems: Vec<Arc<Vec<String>>>,
    /// A submission is being admitted or sent.
    sending: bool,
    /// Wake at the next permitted retry or the pause deadline, whichever comes first.
    submit_wait: Option<SubmitWait>,
    /// The wait after the next one.
    backoff: Duration,
    /// Since when submissions have kept failing that way.
    throttled_since: Option<Instant>,
    /// The run panel shows that the next submission waits.
    wait_shown: bool,
    /// Admission closed: nothing new goes out.
    closed: bool,
    /// The lane returned.
    finished: bool,
    /// What the run panel last heard.
    shown: Option<(usize, Option<u64>)>,
}

impl State {
    fn deliver(&mut self, ticket: u64, answer: AssistantMessage) {
        if let Some(call) = self.calls.remove(&ticket) {
            if let Some(waiting) = self.tasks.get_mut(&call.task) {
                *waiting = waiting.saturating_sub(1);
            }
            let _ = call.reply.send(answer);
        }
    }

    /// Nothing new goes out: every waiting call ends as never sent.
    fn close(&mut self, model: &str) {
        self.closed = true;
        let mut tickets: Vec<u64> = std::mem::take(&mut self.queued)
            .into_values()
            .flat_map(|queued| queued.tickets)
            .collect();
        for out in self.out.values_mut() {
            out.parked = None;
            tickets.append(&mut out.tickets);
        }
        for ticket in tickets {
            self.deliver(ticket, unsent(model));
        }
    }

    /// A collected answer nobody had asked for, now asked for.
    fn take_ready(&mut self, custom_id: &str) -> Option<AssistantMessage> {
        let (answer, key) = self.ready.remove(custom_id)?;
        if let Some(left) = self.kept.get_mut(&key) {
            left.remove(custom_id);
            if left.is_empty() {
                self.kept.remove(&key);
                self.used.push(key);
            }
        }
        Some(answer)
    }

    /// The shared copy of `system`.
    fn system(&mut self, system: Vec<String>) -> Arc<Vec<String>> {
        self.systems.retain(|shared| Arc::strong_count(shared) > 1);
        if let Some(shared) = self.systems.iter().find(|shared| ***shared == system) {
            return shared.clone();
        }
        let shared = Arc::new(system);
        self.systems.push(shared.clone());
        shared
    }

    fn batch(&mut self, key: &str) -> Option<usize> {
        self.batches
            .iter()
            .position(|remote| remote.record.key() == key)
    }
}

/// The rounds of one lane run.
pub(crate) struct Slow {
    remote: Arc<dyn RemoteBatches>,
    model: String,
    limits: BatchLimits,
    poll_first: Duration,
    poll_max: Duration,
    cancel_wait: Duration,
    lookup_window: Duration,
    /// How long submissions may keep being throttled, or keep failing to
    /// reach the provider, before the job pauses.
    give_up: Duration,
    /// How long after its submission a batch has surely ended.
    surely_ended: Duration,
    state: Mutex<State>,
    changed: Notify,
    /// Turns of the driver's loop.
    #[cfg(test)]
    turns: std::sync::atomic::AtomicUsize,
}

/// One lane batch's handle on the rounds: it counts as working from its
/// creation until each call it makes waits for an answer, so a round goes
/// out only once every batch has sent what it will.
pub(crate) struct SlowTask<'s> {
    slow: &'s Slow,
    id: u64,
}

impl Drop for SlowTask<'_> {
    fn drop(&mut self) {
        self.slow.lock().tasks.remove(&self.id);
        self.slow.changed.notify_one();
    }
}

impl TranslationModel for SlowTask<'_> {
    fn id(&self) -> String {
        self.slow.model.clone()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(self.slow.call(self.id, request))
    }

    /// The driver counts each answer once, when its batch is collected.
    fn metered(&self) -> bool {
        true
    }
}

/// A call waiting for its answer; dropped first, it stops waiting.
struct Waiting<'s> {
    slow: &'s Slow,
    ticket: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = self.slow.lock();
        if let Some(call) = state.calls.remove(&self.ticket)
            && let Some(waiting) = state.tasks.get_mut(&call.task)
        {
            *waiting = waiting.saturating_sub(1);
        }
        drop(state);
        self.slow.changed.notify_one();
    }
}

/// The next submission's requests and what each may cost.
type Chunk = Vec<(String, f64)>;

/// What admitting a chunk came to.
enum Admission {
    /// The budget holds `hold` for its first `count` requests, and `newest`
    /// is the provider's newest batch just then.
    Room {
        chunk: Chunk,
        count: usize,
        hold: Reservation,
        newest: Newest,
    },
    /// The budget has no room for its first request.
    OverBudget,
    /// The provider would not list its batches: nothing went out.
    Unlisted(BatchError),
}

/// A submission journaled and about to go out.
struct Submission {
    record: RemoteRecord,
    hold: Reservation,
    queued: Vec<(String, Queued)>,
}

/// A submission and what the provider said to it.
struct Sent {
    submission: Submission,
    result: Result<BatchStatus, BatchError>,
}

/// A question for the provider about one submission.
enum Ask {
    Status(String),
    /// Look up the batch of a submission whose answer was lost, never one of
    /// these ids: the job's batches and the ones rejected for it.
    Find(Box<RemoteRecord>, Vec<String>),
}

enum Asked {
    Running,
    /// The batch ended: its status and raw results (none when it failed as
    /// a whole).
    Ended(BatchStatus, String),
    Found(Option<BatchStatus>),
    Failed(BatchError),
}

impl Slow {
    pub(crate) fn new(remote: Arc<dyn RemoteBatches>, policy: &TransportPolicy) -> Slow {
        let poll_first = policy.slow_poll_first;
        Slow {
            model: remote.model(),
            limits: remote.limits(),
            remote,
            poll_first,
            poll_max: policy.slow_poll_max.max(poll_first),
            cancel_wait: policy.slow_cancel_wait,
            lookup_window: policy.slow_lookup_window,
            give_up: policy.capacity_give_up,
            surely_ended: policy.slow_surely_ended,
            state: Mutex::new(State {
                backoff: poll_first,
                ..State::default()
            }),
            changed: Notify::new(),
            #[cfg(test)]
            turns: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn task(&self) -> SlowTask<'_> {
        let mut state = self.lock();
        state.next_id += 1;
        let id = state.next_id;
        state.tasks.insert(id, 0);
        SlowTask { slow: self, id }
    }

    /// The lane returned: what is still out is nobody's.
    pub(crate) fn finish(&self) {
        self.lock().finished = true;
        self.changed.notify_one();
    }

    async fn call(&self, task: u64, request: &Request) -> AssistantMessage {
        let item = match self.remote.item(request) {
            Ok(item) => item,
            Err(turn) => return *turn,
        };
        let ceiling = self.remote.ceiling_usd(request);
        let (reply, answer) = oneshot::channel();
        let ticket = {
            let mut state = self.lock();
            if let Some(answer) = state.take_ready(&item.custom_id) {
                return answer;
            }
            if state.closed {
                return unsent(&self.model);
            }
            state.next_id += 1;
            let ticket = state.next_id;
            state.calls.insert(ticket, Call { task, reply });
            if let Some(waiting) = state.tasks.get_mut(&task) {
                *waiting += 1;
            }
            let custom_id = item.custom_id.clone();
            match state.out.get(&custom_id).map(|out| out.parked.is_none()) {
                // Out already: wait for its answer, keeping the request in
                // case it has to go out again.
                Some(park) => {
                    let parked = park.then(|| queued(&mut state, request, item, ceiling));
                    let out = state.out.get_mut(&custom_id).expect("found above");
                    out.tickets.push(ticket);
                    if parked.is_some() {
                        out.parked = parked;
                    }
                }
                None => match state.queued.get_mut(&custom_id) {
                    Some(queued) => queued.tickets.push(ticket),
                    None => {
                        let mut entry = queued(&mut state, request, item, ceiling);
                        entry.tickets.push(ticket);
                        state.queued.insert(custom_id, entry);
                    }
                },
            }
            ticket
        };
        self.changed.notify_one();
        let waiting = Waiting { slow: self, ticket };
        let answer = answer.await.unwrap_or_else(|_| unsent(&self.model));
        drop(waiting);
        answer
    }

    /// The next submission, once every task waits: queued requests, in
    /// order, as many as one batch holds.
    fn next_chunk(&self, run: &Drive<'_>) -> Option<Chunk> {
        let mut guard = self.lock();
        let state = &mut *guard;
        let now = Instant::now();
        if let Some(wait) = state.submit_wait.take_if(|wait| wait.wake <= now)
            && now >= wait.deadline
        {
            drop(guard);
            (run.interrupt)(Pause {
                reason: if wait.resume_at_ms.is_some() {
                    PauseReason::RateLimit
                } else {
                    PauseReason::Unreachable
                },
                resume_at_ms: wait.resume_at_ms,
                detail: detail(&wait.message),
            });
            return None;
        }
        if state.closed
            || state.sending
            || state.submit_wait.is_some()
            || state.tasks.values().any(|&waiting| waiting == 0)
        {
            return None;
        }
        // A request nobody waits for any more never goes out.
        state.queued.retain(|_, queued| {
            queued
                .tickets
                .retain(|ticket| state.calls.contains_key(ticket));
            !queued.tickets.is_empty()
        });
        let limits = self.limits;
        let queued_tokens: u64 = state
            .batches
            .iter()
            .map(|remote| remote.record.input_tokens)
            .sum();
        let mut chunk = Vec::new();
        let (mut bytes, mut tokens) = (0usize, 0u64);
        for (custom_id, queued) in &state.queued {
            let queue_full = limits
                .input_tokens
                .is_some_and(|cap| queued_tokens + tokens + queued.item.input_tokens > cap);
            let full = chunk.len() >= limits.requests.max(1)
                || bytes + queued.item.bytes > limits.bytes
                || queue_full;
            if full {
                // One request alone goes whatever its size, unless the
                // provider's queue first has to make room for it.
                if chunk.is_empty() && !(queue_full && queued_tokens > 0) {
                    chunk.push((custom_id.clone(), queued.ceiling));
                }
                break;
            }
            chunk.push((custom_id.clone(), queued.ceiling));
            bytes += queued.item.bytes;
            tokens += queued.item.input_tokens;
        }
        if chunk.is_empty() {
            return None;
        }
        state.sending = true;
        Some(chunk)
    }

    /// Hold room in the job's budget for as many of `chunk`'s requests, in
    /// order, as fit; then ask the provider for its newest batch, which the
    /// submission's own batch will be listed before. The listing comes last
    /// so that it is the provider's state just before the submission.
    async fn admit(&self, chunk: Chunk, run: &Drive<'_>) -> Admission {
        let ceilings: Vec<f64> = chunk.iter().map(|(_, ceiling)| *ceiling).collect();
        let Ok((count, hold)) = run.control.budget().reserve_some(&ceilings).await else {
            return Admission::OverBudget;
        };
        match self.remote.newest().await {
            Ok(newest) => Admission::Room {
                chunk,
                count,
                hold,
                newest,
            },
            Err(error) => Admission::Unlisted(error),
        }
    }

    /// Journal the admitted part of a chunk as a submission, before it goes
    /// out.
    fn admitted(&self, admission: Admission, run: &Drive<'_>) -> Option<Submission> {
        let (chunk, count, hold, newest) = match admission {
            Admission::Room {
                chunk,
                count,
                hold,
                newest,
            } => (chunk, count, hold, newest),
            Admission::OverBudget => {
                self.lock().sending = false;
                (run.interrupt)(Pause {
                    reason: PauseReason::Budget,
                    resume_at_ms: None,
                    detail: String::new(),
                });
                return None;
            }
            Admission::Unlisted(error) => {
                // Nothing went out: the requests stay queued.
                self.lock().sending = false;
                self.refused(error, run);
                return None;
            }
        };
        let mut guard = self.lock();
        let state = &mut *guard;
        if state.closed {
            state.sending = false;
            return None;
        }
        let admitted: HashMap<String, f64> = chunk.into_iter().take(count).collect();
        let mut taken = Vec::new();
        let mut reserved = 0.0;
        let mut tokens = 0;
        for (custom_id, mut entry) in std::mem::take(&mut state.queued) {
            let Some(ceiling) = admitted.get(&custom_id) else {
                state.queued.insert(custom_id, entry);
                continue;
            };
            entry
                .tickets
                .retain(|ticket| state.calls.contains_key(ticket));
            if entry.tickets.is_empty() {
                continue;
            }
            reserved += ceiling;
            tokens += entry.item.input_tokens;
            state.out.insert(
                custom_id.clone(),
                Out {
                    tickets: std::mem::take(&mut entry.tickets),
                    ..Out::default()
                },
            );
            taken.push((custom_id, entry));
        }
        if taken.is_empty() {
            state.sending = false;
            return None;
        }
        let record = RemoteRecord {
            intent: Uuid::new_v4().simple().to_string(),
            id: None,
            found: false,
            rejected: Vec::new(),
            provider: self
                .model
                .split_once('/')
                .map_or("", |(provider, _)| provider)
                .to_owned(),
            model: self.model.clone(),
            custom_ids: taken
                .iter()
                .map(|(custom_id, _)| custom_id.clone())
                .collect(),
            reserved_usd: reserved,
            input_tokens: tokens,
            submitted_ms: now_ms(),
            after: newest.id,
            listed_ms: newest.at_ms,
            namespaced: true,
        };
        drop(guard);
        // Journaled before it goes out: an answer lost on the way is looked
        // up, never sent again blindly.
        if let Some(journal) = run.journal
            && let Err(error) = journal.record_remote(&record)
        {
            let mut state = self.lock();
            state.sending = false;
            requeue(&mut state, taken);
            drop(state);
            (run.interrupt)(journal_pause(&error));
            return None;
        }
        Some(Submission {
            record,
            hold,
            queued: taken,
        })
    }

    async fn send(&self, submission: Submission) -> Sent {
        let requests: Vec<Request> = submission
            .queued
            .iter()
            .map(|(_, queued)| queued.request())
            .collect();
        let result = self
            .remote
            .submit(&requests, &submission.record.intent)
            .await;
        Sent { submission, result }
    }

    fn sent(&self, Sent { submission, result }: Sent, run: &Drive<'_>) {
        let Submission {
            mut record,
            hold,
            queued,
        } = submission;
        let key = record.key().to_owned();
        match result {
            Ok(status) => {
                // Without its id, a resumed run still finds the batch.
                if let Some(journal) = run.journal
                    && let Err(error) = journal.record_remote_id(&key, &status.id)
                {
                    (run.interrupt)(journal_pause(&error));
                }
                let mut state = self.lock();
                state.sending = false;
                state.backoff = self.poll_first;
                state.throttled_since = None;
                let waited = std::mem::take(&mut state.wait_shown);
                state.known.insert(status.id.clone());
                park(&mut state, queued);
                record.id = Some(status.id);
                state.batches.push(Remote {
                    record,
                    hold,
                    phase: Phase::Running,
                    next_poll: Instant::now() + self.poll_first,
                    interval: self.poll_first,
                    busy: false,
                });
                drop(state);
                if waited {
                    (run.events)(&LaneEvent::SubmitWait { until_ms: None });
                }
            }
            Err(error) if error.uncertain => {
                // It may exist and be billed: its hold stays, and nothing in
                // it goes out again until a resumed run has looked it up.
                let mut state = self.lock();
                state.sending = false;
                park(&mut state, queued);
                state.batches.push(Remote {
                    record,
                    hold,
                    phase: Phase::Unconfirmed,
                    next_poll: Instant::now() + self.lookup_window,
                    interval: self.poll_first,
                    busy: true,
                });
                drop(state);
                (run.interrupt)(Pause {
                    reason: PauseReason::BatchUnknown,
                    resume_at_ms: None,
                    detail: detail(&error.message),
                });
            }
            Err(error) => {
                // The provider made no batch: nothing in it ran.
                if let Some(journal) = run.journal
                    && let Err(journal_error) =
                        journal.record_remote_end(&key, RemoteEnd::Unsent, None)
                {
                    (run.interrupt)(journal_pause(&journal_error));
                }
                drop(hold);
                let mut state = self.lock();
                state.sending = false;
                requeue(&mut state, queued);
                drop(state);
                self.refused(error, run);
            }
        }
        self.announce(run);
    }

    /// The provider made no batch for a submission, or would not list its
    /// batches before one: its requests wait in the queue. Out of credit,
    /// the job pauses as a streaming call's would; refused outright, with
    /// the provider's reason. Throttled or out of reach, the next submission
    /// waits, each wait twice the last up to `poll_max`, and the job pauses
    /// once that has gone on for `give_up`.
    fn refused(&self, error: BatchError, run: &Drive<'_>) {
        let out_of_credit = self.out_of_credit(error.status, &error.message);
        if out_of_credit.is_some() || !error.transient {
            (run.interrupt)(out_of_credit.unwrap_or_else(|| refused_outright(&error.message)));
            return;
        }
        let now = Instant::now();
        let mut state = self.lock();
        let wait = state
            .backoff
            .max(Duration::from_millis(error.retry_after_ms.unwrap_or(0)));
        let wall = now_ms();
        let deadline = *state.throttled_since.get_or_insert(now) + self.give_up;
        let delay = wait.min(deadline.saturating_duration_since(now));
        state.submit_wait = Some(SubmitWait {
            wake: now + delay,
            deadline,
            // Pausing sooner does not shorten the provider's Retry-After.
            resume_at_ms: error.status.map(|_| wall.saturating_add(millis(wait))),
            message: error.message,
        });
        state.backoff = (state.backoff * 2).min(self.poll_max);
        state.wait_shown = true;
        drop(state);
        (run.events)(&LaneEvent::SubmitWait {
            until_ms: Some(wall.saturating_add(millis(delay))),
        });
    }

    /// The pause for a provider that refused a submission as a whole: out
    /// of credit or quota when it says so, as a streaming call would hear
    /// it, else 「배치 거절」 with its reason.
    fn refusal(&self, status: Option<u16>, message: &str) -> Pause {
        self.out_of_credit(status, message)
            .unwrap_or_else(|| refused_outright(message))
    }

    /// The quota pause a streaming call would make of this answer, if any.
    fn out_of_credit(&self, status: Option<u16>, message: &str) -> Option<Pause> {
        match classify(&error_turn(&self.model, message.to_owned(), status, false)) {
            CallError::Quota(pause) => Some(Pause {
                reason: PauseReason::Quota,
                resume_at_ms: pause.resume_at_ms,
                detail: detail(message),
            }),
            _ => None,
        }
    }

    /// Submissions a resumed run's journal has open: held again whether or
    /// not they fit, and asked about at once; results collected before a
    /// crash could journal them are counted now; and kept answers no run
    /// used yet answer their requests. Kept results that cannot be read
    /// pause the job: going on would buy their answers again.
    fn restore(&self, run: &Drive<'_>) {
        let budget = run.control.budget();
        let kept = match run.journal.map(Checkpoint::kept_results).transpose() {
            Ok(kept) => kept.unwrap_or_default(),
            Err(error) => {
                (run.interrupt)(journal_pause(&error));
                return;
            }
        };
        let mut kept: HashMap<String, String> = kept.into_iter().collect();
        let mut lookups = false;
        for record in run.resumed {
            let hold = budget.hold(record.reserved_usd);
            if record.model != self.model {
                // Another model's: this run cannot ask about it, and it stays
                // held.
                self.lock().foreign.push(hold);
                continue;
            }
            // Ids from builds before submissions named them carry a digest a
            // character longer: the same request, by its first characters.
            let mut record = record.clone();
            for custom_id in &mut record.custom_ids {
                custom_id.truncate(DIGEST_CHARS);
            }
            let remote = Remote {
                hold,
                record: record.clone(),
                phase: if record.id.is_some() {
                    Phase::Running
                } else {
                    Phase::Unconfirmed
                },
                next_poll: Instant::now(),
                interval: self.poll_first,
                busy: false,
            };
            if let Some(raw) = kept.remove(record.key()) {
                // Kept before a crash could journal it collected.
                self.collect(remote, &raw, false, run);
                continue;
            }
            let mut state = self.lock();
            match &record.id {
                Some(id) => {
                    state.known.insert(id.clone());
                }
                None => lookups = true,
            }
            for custom_id in &record.custom_ids {
                state.out.entry(custom_id.clone()).or_default();
            }
            state.batches.push(remote);
        }
        if lookups && let Some(journal) = run.journal {
            let ids = journal.remote_batch_ids().unwrap_or_default();
            self.lock().known.extend(ids);
        }
        for (key, raw) in kept {
            self.keep_answers(&key, &raw);
        }
        self.early_calls();
    }

    /// Answers in results an earlier run kept: ready for the requests that
    /// ask for them.
    fn keep_answers(&self, key: &str, raw: &str) {
        let results = self.remote.decode(raw);
        let mut state = self.lock();
        let mut left = HashSet::new();
        for result in results {
            let digest = split_custom_id(&result.custom_id).1.to_owned();
            if failed(&result.message) || state.ready.contains_key(&digest) {
                continue;
            }
            left.insert(digest.clone());
            state.ready.insert(digest, (result.message, key.to_owned()));
        }
        if left.is_empty() {
            state.used.push(key.to_owned());
        } else {
            state.kept.insert(key.to_owned(), left);
        }
    }

    /// Calls the lane made before the journal was restored: answered from
    /// kept results, or waiting on the open submission that carries them,
    /// never sent again.
    fn early_calls(&self) {
        let mut guard = self.lock();
        let state = &mut *guard;
        let early: Vec<String> = state
            .queued
            .keys()
            .filter(|custom_id| {
                state.ready.contains_key(*custom_id) || state.out.contains_key(*custom_id)
            })
            .cloned()
            .collect();
        for custom_id in early {
            let Some(mut entry) = state.queued.shift_remove(&custom_id) else {
                continue;
            };
            let tickets = std::mem::take(&mut entry.tickets);
            if let Some(answer) = state.take_ready(&custom_id) {
                for ticket in tickets {
                    state.deliver(ticket, answer.clone());
                }
            } else if let Some(out) = state.out.get_mut(&custom_id) {
                out.tickets.extend(tickets);
                out.parked.get_or_insert(entry);
            }
        }
    }

    /// Questions due for the provider, each marked as asked.
    fn due(&self) -> Vec<(String, Ask)> {
        let now = Instant::now();
        let mut guard = self.lock();
        let state = &mut *guard;
        let mut asks = Vec::new();
        // One lookup at a time, oldest first: a batch one adopts is known to
        // the next.
        let mut finding = state
            .batches
            .iter()
            .any(|remote| remote.busy && remote.phase == Phase::Unconfirmed);
        for remote in &mut state.batches {
            if remote.busy || remote.next_poll > now {
                continue;
            }
            let ask = match (&remote.phase, &remote.record.id) {
                (Phase::Running, Some(id)) => Ask::Status(id.clone()),
                _ if finding => continue,
                _ => {
                    finding = true;
                    let passed_over = state
                        .known
                        .iter()
                        .chain(&remote.record.rejected)
                        .cloned()
                        .collect();
                    Ask::Find(Box::new(remote.record.clone()), passed_over)
                }
            };
            remote.busy = true;
            asks.push((remote.record.key().to_owned(), ask));
        }
        asks
    }

    /// Wake for a due poll or a pending submission wait. `next_chunk` consumes
    /// an elapsed wait before another submission, even when it must pause.
    fn next_wake(&self) -> Option<Instant> {
        // A wait can expire between admission and arming the timer.
        let state = self.lock();
        let finding = state
            .batches
            .iter()
            .any(|remote| remote.busy && remote.phase == Phase::Unconfirmed);
        state
            .batches
            .iter()
            .filter(|remote| !remote.busy && !(finding && remote.phase == Phase::Unconfirmed))
            .map(|remote| remote.next_poll)
            .chain(
                state
                    .submit_wait
                    .as_ref()
                    .filter(|_| !state.queued.is_empty())
                    .map(|wait| wait.wake),
            )
            .min()
    }

    async fn ask(&self, key: String, ask: Ask) -> (String, Asked) {
        let asked = match ask {
            Ask::Status(id) => self.check(&id).await,
            Ask::Find(record, passed_over) => {
                let lookup = Lookup {
                    tag: &record.intent,
                    requests: record.custom_ids.len() as u64,
                    after: record.after.as_deref(),
                    // Its batch is made soon after the listing, by the
                    // provider's clock: an upload takes less than the window.
                    created_by_ms: record
                        .listed_ms
                        .map(|at| at.saturating_add(millis(self.lookup_window))),
                    known: &passed_over,
                };
                match self.remote.find(&lookup).await {
                    Ok(found) => Asked::Found(found),
                    Err(error) => Asked::Failed(error),
                }
            }
        };
        (key, asked)
    }

    /// Where batch `id` is; its results once it ended.
    async fn check(&self, id: &str) -> Asked {
        match self.remote.status(id).await {
            Ok(status) if status.state != BatchState::Ended => Asked::Running,
            Ok(status) if status.failure.is_some() => Asked::Ended(status, String::new()),
            Ok(status) => match self.remote.results(&status).await {
                Ok(raw) => Asked::Ended(status, raw),
                Err(error) => Asked::Failed(error),
            },
            Err(error) => Asked::Failed(error),
        }
    }

    fn answered(&self, (key, asked): (String, Asked), run: &Drive<'_>) {
        let mut state = self.lock();
        let Some(index) = state.batch(&key) else {
            return;
        };
        match asked {
            Asked::Running => self.reschedule(&mut state.batches[index], None),
            Asked::Failed(error) if error.transient => {
                self.reschedule(&mut state.batches[index], error.retry_after_ms);
            }
            Asked::Failed(error) => {
                // The provider will not say what became of it. Until it has
                // surely ended, its hold stays as 「과금 여부 미상」 and
                // nothing in it goes out again; then its whole hold counts as
                // spent, and its requests go out again.
                let ended_ms = state.batches[index]
                    .record
                    .submitted_ms
                    .saturating_add(millis(self.surely_ended));
                if now_ms() >= ended_ms {
                    let remote = state.batches.remove(index);
                    drop(state);
                    self.lost(remote, run);
                    self.announce(run);
                } else {
                    drop(state);
                    (run.interrupt)(Pause {
                        reason: PauseReason::BatchUnknown,
                        resume_at_ms: Some(ended_ms),
                        detail: detail(&error.message),
                    });
                }
            }
            Asked::Ended(status, raw) => {
                let remote = state.batches.remove(index);
                drop(state);
                match &status.failure {
                    // Refused as a whole when the provider checked it: nothing
                    // in it ran.
                    Some(failure) => {
                        self.never_ran(remote, Some(self.refusal(None, failure)), run);
                    }
                    None => self.collect(remote, &raw, true, run),
                }
                self.announce(run);
            }
            Asked::Found(Some(status)) => {
                // OpenAI's tag proves the batch is this submission's. One
                // Anthropic lists by its size and time stays unverified until
                // its results name this submission ([`Slow::collect`]).
                let remote = &mut state.batches[index];
                let verified = status.tag.as_deref() == Some(remote.record.intent.as_str());
                remote.record.id = Some(status.id.clone());
                remote.record.found = !verified;
                remote.phase = Phase::Running;
                remote.busy = false;
                remote.next_poll = Instant::now();
                remote.interval = self.poll_first;
                state.known.insert(status.id.clone());
                drop(state);
                if let Some(journal) = run.journal {
                    let journaled = if verified {
                        journal.record_remote_id(&key, &status.id)
                    } else {
                        journal.record_remote_found(&key, &status.id)
                    };
                    if let Err(error) = journaled {
                        (run.interrupt)(journal_pause(&error));
                    }
                }
                self.changed.notify_one();
            }
            Asked::Found(None) => {
                let end = state.batches[index]
                    .record
                    .submitted_ms
                    .saturating_add(millis(self.lookup_window));
                let now = now_ms();
                if now < end {
                    // Its batch may yet turn up.
                    let remote = &mut state.batches[index];
                    remote.busy = false;
                    remote.next_poll =
                        Instant::now() + Duration::from_millis(end - now).min(self.poll_max);
                } else {
                    let remote = state.batches.remove(index);
                    drop(state);
                    self.never_ran(remote, None, run);
                    self.announce(run);
                }
            }
        }
    }

    fn reschedule(&self, remote: &mut Remote, retry_after_ms: Option<u64>) {
        remote.busy = false;
        let wait = remote
            .interval
            .max(Duration::from_millis(retry_after_ms.unwrap_or(0)));
        remote.next_poll = Instant::now() + wait;
        remote.interval = remote.interval.mul_f64(1.5).min(self.poll_max);
    }

    /// A submission nothing in ran: the provider refused it, `refused` says
    /// why and the job pauses; or the provider has no batch for it, and its
    /// requests go out again.
    fn never_ran(&self, remote: Remote, refused: Option<Pause>, run: &Drive<'_>) {
        let Remote { record, hold, .. } = remote;
        if let Some(journal) = run.journal
            && let Err(error) = journal.record_remote_end(record.key(), RemoteEnd::Unsent, None)
        {
            // Still open in the journal: a resumed run asks again.
            (run.interrupt)(journal_pause(&error));
            return;
        }
        drop(hold);
        if let Some(pause) = refused {
            (run.interrupt)(pause);
            return;
        }
        self.send_again(&record);
    }

    /// A batch the provider will not report on has surely ended: its whole
    /// hold counts as spent (`remote_end: lost`), the most it can have
    /// cost, and its requests go out again.
    fn lost(&self, remote: Remote, run: &Drive<'_>) {
        let Remote { record, hold, .. } = remote;
        let usage = UsageTotals {
            cost: record.reserved_usd,
            ..UsageTotals::default()
        };
        if let Some(journal) = run.journal
            && let Err(error) =
                journal.record_remote_end(record.key(), RemoteEnd::Lost, Some(&usage))
        {
            // Still open in the journal: a resumed run asks again.
            (run.interrupt)(journal_pause(&error));
            return;
        }
        run.control.meter().count(&usage);
        run.control.budget().settle(hold, usage.cost);
        self.send_again(&record);
    }

    /// The requests of a submission that answered nothing go out again,
    /// with the calls that wait on them. A request no call waits for stays
    /// unsent until a later call asks for it.
    fn send_again(&self, record: &RemoteRecord) {
        let mut state = self.lock();
        let mut again = Vec::new();
        for custom_id in &record.custom_ids {
            let Some(out) = state.out.remove(custom_id) else {
                continue;
            };
            match out.parked {
                Some(mut parked) => {
                    parked.tickets = out.tickets;
                    again.push((custom_id.clone(), parked));
                }
                None => {
                    for ticket in out.tickets {
                        state.deliver(ticket, unsent(&self.model));
                    }
                }
            }
        }
        requeue(&mut state, again);
        drop(state);
        self.changed.notify_one();
    }

    /// A batch a lookup adopted whose results hold none of the submission's
    /// requests: someone else's. It is left alone — neither kept nor
    /// counted — and the submission is looked up again, never with it.
    fn reject(&self, mut remote: Remote, run: &Drive<'_>) {
        let key = remote.record.key().to_owned();
        let Some(id) = remote.record.id.take() else {
            return;
        };
        if let Some(journal) = run.journal {
            if let Err(error) = journal.record_remote_rejected(&key, &id) {
                (run.interrupt)(journal_pause(&error));
            }
            // Kept by a run before it could tell: they answer nothing here.
            let _ = journal.drop_results(&key);
        }
        remote.record.found = false;
        remote.record.rejected.push(id.clone());
        remote.phase = Phase::Unconfirmed;
        remote.busy = false;
        remote.next_poll = Instant::now();
        remote.interval = self.poll_first;
        let mut state = self.lock();
        state.known.remove(&id);
        for custom_id in &remote.record.custom_ids {
            state.out.entry(custom_id.clone()).or_default();
        }
        state.batches.push(remote);
        drop(state);
        self.changed.notify_one();
    }

    /// The batch ended: keep its results, journal it collected with what it
    /// cost, count that, release its hold at that, and hand its answers to
    /// whoever waits. The rest are ready for later calls. A result is this
    /// submission's only when its id names the submission
    /// (`<submission>-<digest>`; ids from builds before that are one of its
    /// digests). An unverified batch — one a lookup adopted by its size and
    /// time — is given back ([`Slow::reject`]) unless every result is.
    fn collect(&self, remote: Remote, raw: &str, keep: bool, run: &Drive<'_>) {
        let results = self.remote.decode(raw);
        let owners: Vec<Option<String>> = {
            let record = &remote.record;
            results
                .iter()
                .map(|result| {
                    let (submission, digest) = split_custom_id(&result.custom_id);
                    let named = if record.namespaced {
                        submission == Some(record.intent.as_str())
                    } else {
                        submission.is_none()
                    };
                    (named && record.custom_ids.iter().any(|ours| ours == digest))
                        .then(|| digest.to_owned())
                })
                .collect()
        };
        let unproven =
            remote.record.found && (results.is_empty() || owners.iter().any(Option::is_none));
        if unproven {
            self.reject(remote, run);
            return;
        }
        let Remote { record, hold, .. } = remote;
        let key = record.key().to_owned();
        if keep
            && let Some(journal) = run.journal
            && let Err(error) = journal.keep_results(&key, raw)
        {
            // Neither kept nor counted: it stays open, and a resumed run
            // collects it again.
            (run.interrupt)(journal_pause(&error));
            return;
        }
        let mut answers: HashMap<String, AssistantMessage> = HashMap::new();
        let mut usage = UsageTotals::default();
        for (result, digest) in results.into_iter().zip(owners) {
            // Another submission's results are never this one's to count.
            let Some(digest) = digest else {
                continue;
            };
            if answers.contains_key(&digest) {
                continue;
            }
            usage.add(&UsageTotals::of_call(&result.message.usage));
            answers.insert(digest, result.message);
        }
        if let Some(journal) = run.journal
            && let Err(error) = journal.record_remote_end(&key, RemoteEnd::Collected, Some(&usage))
        {
            // Counted in this run; the kept results let a resumed run journal
            // it.
            (run.interrupt)(journal_pause(&error));
        }
        run.control.meter().count(&usage);
        run.control.budget().settle(hold, usage.cost);
        let mut guard = self.lock();
        let state = &mut *guard;
        let mut left = HashSet::new();
        for custom_id in &record.custom_ids {
            let mut tickets = state
                .out
                .remove(custom_id)
                .map(|out| out.tickets)
                .unwrap_or_default();
            tickets.retain(|ticket| state.calls.contains_key(ticket));
            match answers.remove(custom_id) {
                Some(answer) if tickets.is_empty() => {
                    if !failed(&answer) && !state.ready.contains_key(custom_id) {
                        left.insert(custom_id.clone());
                        state.ready.insert(custom_id.clone(), (answer, key.clone()));
                    }
                }
                Some(answer) => {
                    for ticket in tickets {
                        state.deliver(ticket, answer.clone());
                    }
                }
                None => {
                    let missing = error_turn(
                        &self.model,
                        "The batch ended without an outcome for this request.".into(),
                        None,
                        true,
                    );
                    for ticket in tickets {
                        state.deliver(ticket, missing.clone());
                    }
                }
            }
        }
        if left.is_empty() {
            state.used.push(key);
        } else {
            state.kept.insert(key, left);
        }
    }

    /// Cancel every batch at the provider, then give them `cancel_wait` to
    /// end so what they billed is counted. A cancel that failed, or a batch
    /// still ending, stays open for a later run or the job's deletion; a
    /// submission whose fate is unknown is left for them to look up. An
    /// unverified batch may be someone else's: it is never cancelled, and
    /// the run panel hears how many were left running.
    async fn cancel_out(&self, run: &Drive<'_>) {
        let (out, unverified) = {
            let state = self.lock();
            let out: Vec<(String, String)> = state
                .batches
                .iter()
                .filter(|remote| remote.phase == Phase::Running && !remote.record.found)
                .filter_map(|remote| {
                    Some((remote.record.key().to_owned(), remote.record.id.clone()?))
                })
                .collect();
            let unverified = state
                .batches
                .iter()
                .filter(|remote| remote.record.found)
                .count();
            (out, unverified)
        };
        if unverified > 0 {
            (run.events)(&LaneEvent::RemoteUnverified {
                batches: unverified,
            });
        }
        if out.is_empty() {
            return;
        }
        let ending = async {
            // A cancel that failed is checked like the rest: the batch may
            // have ended already.
            join_all(out.iter().map(|(_, id)| self.remote.cancel(id))).await;
            let mut left = out;
            let pause = self.poll_first.min(ENDING_POLL);
            loop {
                let checks = join_all(left.iter().map(|(key, id)| async move {
                    (key.clone(), id.clone(), self.check(id).await)
                }))
                .await;
                left.clear();
                for (key, id, asked) in checks {
                    let Asked::Ended(status, raw) = asked else {
                        left.push((key, id));
                        continue;
                    };
                    let remote = {
                        let mut state = self.lock();
                        let Some(index) = state.batch(&key) else {
                            continue;
                        };
                        state.batches.remove(index)
                    };
                    match status.failure {
                        Some(_) => self.never_ran(remote, None, run),
                        None => self.collect(remote, &raw, true, run),
                    }
                }
                if left.is_empty() {
                    return;
                }
                tokio::time::sleep(pause).await;
            }
        };
        let _ = tokio::time::timeout(self.cancel_wait, ending).await;
    }

    /// The run stopped: once the lane has journaled what it was answered,
    /// forget the kept results it used; what is still out stays open.
    async fn wind_down(&self, run: &Drive<'_>) {
        loop {
            let notified = self.changed.notified();
            if self.lock().finished {
                break;
            }
            notified.await;
        }
        let used = std::mem::take(&mut self.lock().used);
        if let Some(journal) = run.journal {
            for key in used {
                let _ = journal.drop_results(&key);
            }
        }
        self.lock().batches.clear();
        self.announce(run);
        self.end_wait(run);
    }

    /// The run panel stops showing a wait for the next submission.
    fn end_wait(&self, run: &Drive<'_>) {
        let mut state = self.lock();
        state.submit_wait = None;
        if std::mem::take(&mut state.wait_shown) {
            drop(state);
            (run.events)(&LaneEvent::SubmitWait { until_ms: None });
        }
    }

    /// Show how many batches are out and since when, when that changed.
    fn announce(&self, run: &Drive<'_>) {
        let shown = {
            let mut state = self.lock();
            let now = (
                state.batches.len(),
                state
                    .batches
                    .iter()
                    .map(|remote| remote.record.submitted_ms)
                    .min(),
            );
            if state.shown == Some(now) {
                return;
            }
            state.shown = Some(now);
            now
        };
        (run.events)(&LaneEvent::RemoteBatches {
            batches: shown.0,
            since_ms: shown.1,
        });
    }

    /// Send rounds and collect batches until the lane returns.
    pub(crate) async fn drive(&self, run: &Drive<'_>) {
        self.restore(run);
        self.announce(run);
        let mut admissions = FuturesUnordered::new();
        let mut submissions = FuturesUnordered::new();
        let mut asks = FuturesUnordered::new();
        loop {
            #[cfg(test)]
            self.turns
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if run.control.is_stopping() {
                self.lock().close(&self.model);
                // Never wait on a question to the provider. A submission
                // under way may have made a batch: let it settle.
                asks.clear();
                admissions.clear();
                while let Some(sent) = submissions.next().await {
                    self.sent(sent, run);
                }
                if run.control.is_cancelled() {
                    self.cancel_out(run).await;
                }
                self.wind_down(run).await;
                return;
            }
            if self.lock().finished {
                // The lane is done: a submission under way settles, and what
                // is still out is nobody's.
                admissions.clear();
                while let Some(sent) = submissions.next().await {
                    self.sent(sent, run);
                }
                asks.clear();
                self.cancel_out(run).await;
                if let Some(journal) = run.journal {
                    let _ = journal.drop_all_results();
                }
                self.lock().batches.clear();
                self.announce(run);
                self.end_wait(run);
                return;
            }
            if admissions.is_empty()
                && submissions.is_empty()
                && let Some(chunk) = self.next_chunk(run)
            {
                admissions.push(self.admit(chunk, run));
            }
            for (key, ask) in self.due() {
                asks.push(self.ask(key, ask));
            }
            let wake = self.next_wake();
            tokio::select! {
                Some(admitted) = admissions.next() => {
                    if let Some(submission) = self.admitted(admitted, run) {
                        submissions.push(self.send(submission));
                    }
                }
                Some(sent) = submissions.next() => self.sent(sent, run),
                Some(asked) = asks.next() => self.answered(asked, run),
                () = self.changed.notified() => {}
                () = tokio::time::sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {}
                () = run.control.stopped() => {}
            }
        }
    }
}

/// `request` waiting for a submission, its system prompt shared.
fn queued(state: &mut State, request: &Request, item: Item, ceiling: f64) -> Queued {
    let mut request = request.clone();
    let system = state.system(std::mem::take(&mut request.system));
    Queued {
        request,
        system,
        item,
        ceiling,
        tickets: Vec::new(),
    }
}

/// Requests a submission did not send go back to the front of the queue,
/// with the calls that wait on them.
fn requeue(state: &mut State, entries: Vec<(String, Queued)>) {
    let mut queue = IndexMap::with_capacity(entries.len() + state.queued.len());
    for (custom_id, mut entry) in entries {
        if let Some(out) = state.out.remove(&custom_id) {
            entry.tickets.extend(out.tickets);
        }
        queue.insert(custom_id, entry);
    }
    queue.extend(std::mem::take(&mut state.queued));
    state.queued = queue;
}

/// The requests of a submission that may have reached the provider stay
/// with the calls waiting on them, in case they have to go out again.
fn park(state: &mut State, entries: Vec<(String, Queued)>) {
    for (custom_id, entry) in entries {
        if let Some(out) = state.out.get_mut(&custom_id) {
            out.parked = Some(entry);
        }
    }
}

/// Whether `turn` is an answer no later call should be given.
fn failed(turn: &AssistantMessage) -> bool {
    matches!(turn.stop_reason, StopReason::Error | StopReason::Aborted)
}

fn detail(message: &str) -> String {
    message.chars().take(DETAIL_CHARS).collect()
}

/// The pause for a submission the provider refused as a whole, with its
/// reason.
fn refused_outright(message: &str) -> Pause {
    Pause {
        reason: PauseReason::BatchRefused,
        resume_at_ms: None,
        detail: detail(message),
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn journal_pause(error: &std::io::Error) -> Pause {
    Pause {
        reason: PauseReason::Journal,
        resume_at_ms: None,
        detail: error.to_string(),
    }
}

/// A call no provider answered: never sent.
fn unsent(model: &str) -> AssistantMessage {
    let (provider, name) = model.split_once('/').unwrap_or(("", model));
    let mut turn = AssistantMessage::new(Protocol::Other(NO_ANSWER.to_owned()), provider, name);
    turn.stop_reason = StopReason::Aborted;
    turn
}

/// The error turn of a call its batch gave no outcome.
fn error_turn(
    model: &str,
    message: String,
    status: Option<u16>,
    transient: bool,
) -> AssistantMessage {
    let (provider, name) = model.split_once('/').unwrap_or(("", model));
    let mut turn = AssistantMessage::new(Protocol::Other(NO_ANSWER.to_owned()), provider, name);
    let facts = ErrorFacts {
        api: None,
        provider: Some(provider),
        model: Some(name),
        message: Some(&message),
        status,
    };
    let id = match status {
        Some(status) if !transient => retry::classify_http(status, None, &facts),
        _ => retry::classify_message(&facts, transient.then(|| retry::create(Flag::TRANSIENT))),
    };
    turn.stop_reason = StopReason::Error;
    turn.error_id = Some(id);
    turn.error_message = Some(message);
    turn.error_status = status;
    turn
}

#[cfg(test)]
mod tests;
