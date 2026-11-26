//! Slow mode (HARNESS §5-8): the lane's calls go to the provider's batch
//! endpoint ([`moru_llm::batch`]) at the batch price and come back within a
//! day, instead of one streaming call each.
//!
//! A round is every call the lane's batches make before they all wait: the
//! first translate call of each batch of a wave, then each repair pass. The
//! lane renders them exactly as it renders streaming calls, at the wave's one
//! ledger version, and the driver sends them as one remote batch once no
//! batch has anything else to do. Answers go back to the waiting batches and
//! through the same validation, repair and journal as streaming answers;
//! what failed goes out in the next round, within the lane's own retry
//! limits. Curation and the term desk keep their streaming calls.
//!
//! Each submission first holds back its ceiling from the job's budget, and is
//! journaled (`remote`: the batch id, provider, custom ids, the hold, when it
//! went) before anyone waits on it. A request's custom id is a digest of what
//! it sends, so a resumed run polls the journaled batches again and answers
//! the same requests with their results. Pausing stops new submissions: what
//! is out keeps running, may be billed, and is still collected before the
//! run stops. Cancelling cancels what is out.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use moru_llm::batch::{BatchClient, BatchError, BatchResult, BatchState, BatchStatus};
use moru_llm::retry::{self, ErrorFacts, Flag};
use moru_llm::{AssistantMessage, Protocol, Request, StopReason};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;

use crate::budget::{Attempt, OverBudget, Reservation};
use crate::job::{
    Checkpoint, JobControl, Pause, PauseReason, RemoteEnd, RemoteRecord, UsageTotals, now_ms,
};
use crate::lane::{EventSink, LaneEvent};
use crate::model::{BoxFuture, TranslationModel};

/// The protocol of a turn the driver made for a call no provider answered.
const NO_ANSWER: &str = "moru-batch";
/// How long a cancelled run waits on the provider before it gives up.
const CANCEL_WAIT: Duration = Duration::from_secs(30);

/// A model's batch endpoint: requests sent together, answered within a day
/// at the batch price.
pub trait RemoteBatches: Send + Sync {
    /// `provider/model` the requests go to.
    fn model(&self) -> String;
    /// The most `request` can cost as a batch item, in US dollars.
    fn ceiling_usd(&self, request: &Request) -> f64;
    /// The id `request` goes out under: the same request, the same id. The
    /// error turn its call ends with when it cannot be built.
    fn custom_id(&self, request: &Request) -> Result<String, Box<AssistantMessage>>;
    fn submit<'a>(
        &'a self,
        requests: &'a [Request],
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>>;
    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>>;
    /// The outcomes of an ended batch, in any order.
    fn results<'a>(
        &'a self,
        status: &'a BatchStatus,
    ) -> BoxFuture<'a, Result<Vec<BatchResult>, BatchError>>;
    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>>;
}

impl RemoteBatches for BatchClient {
    fn model(&self) -> String {
        format!(
            "{}/{}",
            BatchClient::model(self).provider,
            BatchClient::model(self).id
        )
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        BatchClient::ceiling_usd(self, request)
    }

    fn custom_id(&self, request: &Request) -> Result<String, Box<AssistantMessage>> {
        self.render(request).map(|rendered| rendered.custom_id)
    }

    fn submit<'a>(
        &'a self,
        requests: &'a [Request],
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        // Only requests whose custom id was found are submitted, and those
        // render the same way again.
        let rendered: Vec<_> = requests
            .iter()
            .filter_map(|request| self.render(request).ok())
            .collect();
        Box::pin(async move { BatchClient::submit(self, &rendered).await })
    }

    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(BatchClient::status(self, id))
    }

    fn results<'a>(
        &'a self,
        status: &'a BatchStatus,
    ) -> BoxFuture<'a, Result<Vec<BatchResult>, BatchError>> {
        Box::pin(BatchClient::results(self, status))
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
    /// Stop the run resumably: the budget refused a round, or the journal
    /// could not keep one.
    pub interrupt: &'d (dyn Fn(Pause) + Send + Sync),
    /// Batches a resumed run's journal still has out.
    pub resumed: &'d [RemoteRecord],
}

struct Call {
    task: u64,
    reply: oneshot::Sender<AssistantMessage>,
}

/// A batch at the provider.
struct Remote {
    record: RemoteRecord,
    hold: Reservation,
    next_poll: Instant,
    interval: Duration,
    /// A status call is out for it.
    polling: bool,
}

#[derive(Default)]
struct State {
    next_id: u64,
    /// Live lane tasks and how many of their calls wait for an answer: one
    /// waiting for none is still working.
    tasks: HashMap<u64, usize>,
    calls: HashMap<u64, Call>,
    /// The next round: requests by custom id, with the calls waiting on each.
    queued: IndexMap<String, (Request, Vec<u64>)>,
    /// Requests out, by custom id, with the calls waiting on each.
    out: HashMap<String, Vec<u64>>,
    /// Answers nobody has asked for yet: what a resumed run's batches
    /// brought back before its lane got to them.
    ready: HashMap<String, AssistantMessage>,
    batches: Vec<Remote>,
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

    /// Calls queued for a round that never goes out end as never sent.
    fn drop_queue(&mut self, model: &str) {
        for (_, (_, tickets)) in std::mem::take(&mut self.queued) {
            for ticket in tickets {
                self.deliver(ticket, unsent(model));
            }
        }
    }

    /// Calls whose requests went in `custom_ids` end with `answer`.
    fn answer_all(&mut self, custom_ids: &[String], answer: &AssistantMessage) {
        for custom_id in custom_ids {
            for ticket in self.out.remove(custom_id).unwrap_or_default() {
                self.deliver(ticket, answer.clone());
            }
        }
    }
}

/// The rounds of one lane run.
pub(crate) struct Slow {
    remote: Arc<dyn RemoteBatches>,
    model: String,
    poll_first: Duration,
    poll_max: Duration,
    state: Mutex<State>,
    changed: Notify,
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

enum Submitted {
    /// Nothing went out: the run stopped, or the budget had no room.
    Unsent(Vec<String>, Option<OverBudget>),
    Sent {
        custom_ids: Vec<String>,
        hold: Reservation,
        sent: Result<BatchStatus, BatchError>,
        at_ms: u64,
    },
}

enum Polled {
    Running,
    Ended(BatchStatus, Vec<BatchResult>),
}

impl Slow {
    /// `poll_first` is the first wait after a submission; later waits grow
    /// to `poll_max`.
    pub(crate) fn new(
        remote: Arc<dyn RemoteBatches>,
        poll_first: Duration,
        poll_max: Duration,
    ) -> Slow {
        Slow {
            model: remote.model(),
            remote,
            poll_first,
            poll_max: poll_max.max(poll_first),
            state: Mutex::default(),
            changed: Notify::new(),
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
        let custom_id = match self.remote.custom_id(request) {
            Ok(custom_id) => custom_id,
            Err(turn) => return *turn,
        };
        let (reply, answer) = oneshot::channel();
        let ticket = {
            let mut state = self.lock();
            if let Some(answer) = state.ready.remove(&custom_id) {
                return answer;
            }
            let sent = state.out.contains_key(&custom_id);
            if state.closed && !sent {
                return unsent(&self.model);
            }
            state.next_id += 1;
            let ticket = state.next_id;
            state.calls.insert(ticket, Call { task, reply });
            if let Some(waiting) = state.tasks.get_mut(&task) {
                *waiting += 1;
            }
            match state.out.get_mut(&custom_id) {
                Some(tickets) => tickets.push(ticket),
                None => {
                    state
                        .queued
                        .entry(custom_id)
                        .or_insert_with(|| (request.clone(), Vec::new()))
                        .1
                        .push(ticket);
                }
            }
            ticket
        };
        self.changed.notify_one();
        let waiting = Waiting { slow: self, ticket };
        let answer = answer.await.unwrap_or_else(|_| unsent(&self.model));
        drop(waiting);
        answer
    }

    /// The next round, once every task waits: the queued requests, now out.
    fn take_round(&self) -> Option<Vec<(String, Request)>> {
        let mut state = self.lock();
        if state.closed
            || state.queued.is_empty()
            || state.tasks.values().any(|&waiting| waiting == 0)
        {
            return None;
        }
        let mut round = Vec::new();
        for (custom_id, (request, tickets)) in std::mem::take(&mut state.queued) {
            let live: Vec<u64> = tickets
                .into_iter()
                .filter(|ticket| state.calls.contains_key(ticket))
                .collect();
            if live.is_empty() {
                continue;
            }
            state.out.insert(custom_id.clone(), live);
            round.push((custom_id, request));
        }
        (!round.is_empty()).then_some(round)
    }

    /// Batches a resumed run's journal has out: polled again at once, their
    /// holds taken again whether or not they fit.
    fn restore(&self, run: &Drive<'_>) {
        let budget = run.control.budget();
        let mut state = self.lock();
        for record in run.resumed {
            if record.model != self.model {
                // Another model's batch: this run cannot ask about it.
                if let Some(journal) = run.journal {
                    let _ = journal.record_remote_end(&record.id, RemoteEnd::Lost);
                }
                continue;
            }
            for custom_id in &record.custom_ids {
                state.out.entry(custom_id.clone()).or_default();
            }
            state.batches.push(Remote {
                hold: budget.hold(record.reserved_usd),
                record: record.clone(),
                next_poll: Instant::now(),
                interval: self.poll_first,
                polling: false,
            });
        }
    }

    /// Batches due for a status call, marked as being asked about.
    fn due(&self) -> Vec<String> {
        let now = Instant::now();
        let mut state = self.lock();
        state
            .batches
            .iter_mut()
            .filter(|remote| !remote.polling && remote.next_poll <= now)
            .map(|remote| {
                remote.polling = true;
                remote.record.id.clone()
            })
            .collect()
    }

    fn next_poll(&self) -> Option<Instant> {
        self.lock()
            .batches
            .iter()
            .filter(|remote| !remote.polling)
            .map(|remote| remote.next_poll)
            .min()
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

    async fn submit(&self, round: Vec<(String, Request)>, run: &Drive<'_>) -> Submitted {
        let custom_ids: Vec<String> = round.iter().map(|(id, _)| id.clone()).collect();
        let ceiling: f64 = round
            .iter()
            .map(|(_, request)| self.remote.ceiling_usd(request))
            .sum();
        let budget = run.control.budget();
        let reserved = tokio::select! {
            biased;
            reserved = budget.reserve(ceiling) => reserved,
            () = run.control.stopped() => return Submitted::Unsent(custom_ids, None),
        };
        let hold = match reserved {
            Ok(hold) => hold,
            Err(over) => return Submitted::Unsent(custom_ids, Some(over)),
        };
        let requests: Vec<Request> = round.into_iter().map(|(_, request)| request).collect();
        let sent = self.remote.submit(&requests).await;
        Submitted::Sent {
            custom_ids,
            hold,
            sent,
            at_ms: now_ms(),
        }
    }

    fn submitted(&self, submitted: Submitted, run: &Drive<'_>) {
        match submitted {
            Submitted::Unsent(custom_ids, over) => {
                if over.is_some() {
                    (run.interrupt)(Pause {
                        reason: PauseReason::Budget,
                        resume_at_ms: None,
                        detail: String::new(),
                    });
                }
                self.lock().answer_all(&custom_ids, &unsent(&self.model));
            }
            Submitted::Sent {
                custom_ids,
                sent: Err(error),
                ..
            } => {
                let answer = error_turn(&self.model, error.message, error.status, error.transient);
                self.lock().answer_all(&custom_ids, &answer);
            }
            Submitted::Sent {
                custom_ids,
                hold,
                sent: Ok(status),
                at_ms,
            } => {
                let record = RemoteRecord {
                    id: status.id,
                    provider: self
                        .model
                        .split_once('/')
                        .map_or("", |(provider, _)| provider)
                        .to_owned(),
                    model: self.model.clone(),
                    custom_ids,
                    reserved_usd: hold.usd(),
                    submitted_ms: at_ms,
                };
                // Kept before anyone waits on it; a journal that cannot keep
                // it stops the run once this batch is collected.
                if let Some(journal) = run.journal
                    && let Err(error) = journal.record_remote(&record)
                {
                    (run.interrupt)(Pause {
                        reason: PauseReason::Journal,
                        resume_at_ms: None,
                        detail: error.to_string(),
                    });
                }
                self.lock().batches.push(Remote {
                    record,
                    hold,
                    next_poll: Instant::now() + self.poll_first,
                    interval: self.poll_first,
                    polling: false,
                });
                self.announce(run);
            }
        }
    }

    async fn poll(&self, id: String) -> (String, Result<Polled, BatchError>) {
        let status = match self.remote.status(&id).await {
            Ok(status) => status,
            Err(error) => return (id, Err(error)),
        };
        if status.state != BatchState::Ended {
            return (id, Ok(Polled::Running));
        }
        match self.remote.results(&status).await {
            Ok(results) => (id, Ok(Polled::Ended(status, results))),
            Err(error) => (id, Err(error)),
        }
    }

    fn polled(&self, (id, polled): (String, Result<Polled, BatchError>), run: &Drive<'_>) {
        let mut state = self.lock();
        let Some(index) = state
            .batches
            .iter()
            .position(|remote| remote.record.id == id)
        else {
            return;
        };
        match polled {
            Ok(Polled::Running) => {
                let remote = &mut state.batches[index];
                remote.polling = false;
                remote.next_poll = Instant::now() + remote.interval;
                remote.interval = remote.interval.mul_f64(1.5).min(self.poll_max);
            }
            Err(error) if error.transient => {
                let remote = &mut state.batches[index];
                remote.polling = false;
                let wait = remote
                    .interval
                    .max(Duration::from_millis(error.retry_after_ms.unwrap_or(0)));
                remote.next_poll = Instant::now() + wait;
                remote.interval = remote.interval.mul_f64(1.5).min(self.poll_max);
            }
            Ok(Polled::Ended(status, results)) => {
                let remote = state.batches.remove(index);
                drop(state);
                self.collect(remote, &status, results, run);
                self.announce(run);
            }
            Err(error) => {
                // The provider will not say what became of it: its calls
                // end with the reason, and its hold is released uncounted.
                let remote = state.batches.remove(index);
                let answer = error_turn(&self.model, error.message, error.status, false);
                state.answer_all(&remote.record.custom_ids, &answer);
                drop(state);
                if let Some(journal) = run.journal {
                    let _ = journal.record_remote_end(&remote.record.id, RemoteEnd::Lost);
                }
                self.announce(run);
            }
        }
    }

    /// Count every answer once, release the batch's hold at what it cost,
    /// journal it collected, then hand the answers to whoever waits.
    fn collect(
        &self,
        remote: Remote,
        status: &BatchStatus,
        results: Vec<BatchResult>,
        run: &Drive<'_>,
    ) {
        let mut answers: HashMap<String, AssistantMessage> = results
            .into_iter()
            .map(|result| (result.custom_id, result.message))
            .collect();
        let meter = run.control.meter();
        let mut cost = 0.0;
        let mut collected = Vec::with_capacity(remote.record.custom_ids.len());
        for custom_id in &remote.record.custom_ids {
            let answer = answers
                .remove(custom_id)
                .unwrap_or_else(|| match &status.failure {
                    Some(failure) => error_turn(&self.model, failure.clone(), None, false),
                    None => error_turn(
                        &self.model,
                        "The batch ended without an outcome for this request.".into(),
                        None,
                        true,
                    ),
                });
            let outcome = match answer.stop_reason {
                StopReason::Error | StopReason::Aborted => crate::budget::Outcome::Failed,
                _ => crate::budget::Outcome::Answered,
            };
            meter.record(&Attempt {
                model: self.model.clone(),
                usage: UsageTotals::of_call(&answer.usage),
                outcome,
            });
            cost += answer.usage.cost.total;
            collected.push((custom_id, answer));
        }
        run.control.budget().settle(remote.hold, cost);
        if let Some(journal) = run.journal {
            // The usage records above keep what it cost either way.
            let _ = journal.record_remote_end(&remote.record.id, RemoteEnd::Collected);
        }
        let mut state = self.lock();
        for (custom_id, answer) in collected {
            let tickets = state.out.remove(custom_id).unwrap_or_default();
            if tickets
                .iter()
                .any(|ticket| state.calls.contains_key(ticket))
            {
                for ticket in tickets {
                    state.deliver(ticket, answer.clone());
                }
            } else {
                state.ready.insert(custom_id.clone(), answer);
            }
        }
    }

    /// Stop what is out: the run was cancelled, or nobody waits for it.
    async fn cancel_out(&self, run: &Drive<'_>) {
        let batches = std::mem::take(&mut self.lock().batches);
        if batches.is_empty() {
            return;
        }
        let cancels = batches.iter().map(|remote| async {
            let _ = tokio::time::timeout(CANCEL_WAIT, self.remote.cancel(&remote.record.id)).await;
        });
        futures_util::future::join_all(cancels).await;
        if let Some(journal) = run.journal {
            for remote in &batches {
                let _ = journal.record_remote_end(&remote.record.id, RemoteEnd::Cancelled);
            }
        }
        let mut state = self.lock();
        for remote in batches {
            state.answer_all(&remote.record.custom_ids, &unsent(&self.model));
        }
    }

    /// Send rounds and collect batches until the lane returns.
    pub(crate) async fn drive(&self, run: &Drive<'_>) {
        self.restore(run);
        self.announce(run);
        let mut submissions = FuturesUnordered::new();
        let mut polls = FuturesUnordered::new();
        loop {
            if run.control.is_cancelled() {
                // A submission under way may still create a batch: let it
                // land, so it is cancelled with the rest.
                let _ = tokio::time::timeout(CANCEL_WAIT, async {
                    while let Some(submitted) = submissions.next().await {
                        self.submitted(submitted, run);
                    }
                })
                .await;
                self.cancel_out(run).await;
                self.announce(run);
                return;
            }
            if run.control.is_stopping() {
                let mut state = self.lock();
                state.closed = true;
                state.drop_queue(&self.model);
            }
            if let Some(round) = self.take_round() {
                submissions.push(self.submit(round, run));
            }
            for id in self.due() {
                polls.push(self.poll(id));
            }
            let (finished, closed) = {
                let state = self.lock();
                (state.finished, state.closed)
            };
            if finished && submissions.is_empty() && polls.is_empty() {
                if closed {
                    // Paused with batches nobody here waits for: they stay
                    // journaled, and the next run collects them.
                    self.lock().batches.clear();
                } else {
                    self.cancel_out(run).await;
                }
                self.announce(run);
                return;
            }
            let wake = self.next_poll();
            tokio::select! {
                Some(submitted) = submissions.next() => self.submitted(submitted, run),
                Some(polled) = polls.next() => self.polled(polled, run),
                () = self.changed.notified() => {}
                () = tokio::time::sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {}
                () = run.control.stopped(), if !closed => {}
                () = run.control.cancelled() => {}
            }
        }
    }
}

/// A call no provider answered: never sent.
fn unsent(model: &str) -> AssistantMessage {
    let (provider, name) = model.split_once('/').unwrap_or(("", model));
    let mut turn = AssistantMessage::new(Protocol::Other(NO_ANSWER.to_owned()), provider, name);
    turn.stop_reason = StopReason::Aborted;
    turn
}

/// The error turn of a call whose batch failed as a whole.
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
