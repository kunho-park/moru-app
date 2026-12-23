//! The translation lane (v1's `TranslationPipeline.run`): prepared files →
//! reuse (existing translations, the previous version's, the checkpoint, the
//! memory) → the job's label rules → the name-first wave → glossary bindings
//! → the main wave → duplicate repair and the one-shot retry of unchanged
//! copies → the term desk's reconcile → validation → results.
//!
//! A lane is a deterministic executor, not an agent loop: the model only
//! ever sees v1's two calls, and, with term questions on, the term desk's
//! answer call for questions code raised. Pause closes
//! admission and lets calls in flight finish and be recorded; a provider
//! account that is out pauses the same way, with the time it says the
//! limit lifts; one that only wants fewer calls at once gets fewer;
//! cancel drops what is in flight.

mod questions;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::stream::{FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use moru_core::batching::{self, Entries};
use moru_core::entry::{EntryAction, TranslationFiller, classify_entry, translation_filler};
use moru_core::glossary::filter::{IndexedTerms, render_terms_with, rule_note};
use moru_core::glossary::{LangPair, TermOrigin, TermRule, vanilla};
use moru_core::output::RowRule;
use moru_core::placeholder::{self, ProtectedText};
use moru_core::validator::{self, IssueType, Severity, Validator};
use moru_core::world;
use moru_llm::StopReason;
use serde::{Deserialize, Serialize};

use crate::budget::{Role, RunModel};
use crate::graph::{GraphFile, SIBLING_CONTEXT_HEADER, TranslationGraph, is_name_entry};
use crate::job::{
    Checkpoint, CheckpointState, JobControl, JobOptions, Pause, PauseReason, UsageTotals,
    source_digest,
};
use crate::limiter::{AdaptiveLimiter, Permit};
use crate::model::fallback::ModelSwitch;
use crate::model::{BoxFuture, TranslationModel};
use crate::previous::Previous;
use crate::prompt::{self, Prompts, Tier};
use crate::review::{FindingCategory, Held};
use crate::rules::{self, Candidate, LabelRules};
use crate::slow::{Drive, Slow, SlowTask};
use crate::sources::{TermSource, TmMemory, covering_rule};
use crate::terms::desk::Desk;
use crate::terms::ledger::LedgerView;
use crate::terms::{TermLog, TermMessage};
use crate::throttle::{self, Dropped};
use crate::translator::{
    BatchAnswer, CallError, Pace, Refusals, Translator, WorkerEvents, classify,
};
use crate::warmup::{self, Warmup};

/// Every Nth fresh translation becomes an `entry_done` ticker event.
const ENTRY_TICKER_INTERVAL: u64 = 5;
const TICKER_TEXT_LIMIT: usize = 120;
/// Upper bound on rows examined between control checks / executor yields.
const PREP_CHUNK: usize = 128;

/// One file ready to translate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneFile {
    /// Modpack-relative; an archive member is `<archive>!/<member>`.
    pub path: String,
    /// The content handler's name, shown to the model as context.
    pub handler: String,
    pub namespace: String,
    pub source: Entries,
    /// The target-locale entries the pack already ships.
    pub existing: Entries,
}

/// How hard to push a provider that cannot keep up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportPolicy {
    /// Retries of the same batch after a transport failure.
    pub max_retries: u32,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    /// How long throttling may refuse every call before a chain moves to
    /// its next model.
    pub capacity_give_up: Duration,
    /// How long throttling may refuse every call before the job pauses; in
    /// slow mode every submission, or not reaching the provider. A rate
    /// limit only slows a run down, so this is well past any per-minute
    /// window.
    pub throttle_give_up: Duration,
    /// Starting admission for a local runtime, which serves one call at a
    /// time by default.
    pub local_start: usize,
    /// Slow mode: the first wait before asking about a submitted batch, and
    /// the longest the waits grow to.
    pub slow_poll_first: Duration,
    pub slow_poll_max: Duration,
    /// Slow mode: how long a stopped run gives the batches it cancelled to
    /// end, so what they billed is counted.
    pub slow_cancel_wait: Duration,
    /// Slow mode: how long after a submission was journaled its batch may
    /// still turn up at the provider — longer than any upload may take. A
    /// submission whose answer was lost and with no batch by then never
    /// went out.
    pub slow_lookup_window: Duration,
    /// Slow mode: how long after a submission its batch has surely ended.
    /// The providers end every batch within a day of making it; a batch
    /// the provider will not report on by then counts its whole hold as
    /// spent, and its requests go out again.
    pub slow_surely_ended: Duration,
}

impl Default for TransportPolicy {
    fn default() -> Self {
        TransportPolicy {
            max_retries: 2,
            backoff_base: Duration::from_secs(2),
            backoff_max: Duration::from_secs(60),
            capacity_give_up: Duration::from_secs(120),
            throttle_give_up: Duration::from_secs(10 * 60),
            local_start: 2,
            slow_poll_first: Duration::from_secs(60),
            slow_poll_max: Duration::from_secs(600),
            slow_cancel_wait: Duration::from_secs(30),
            slow_lookup_window: Duration::from_secs(15 * 60),
            slow_surely_ended: Duration::from_secs(25 * 60 * 60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    Passed,
    Warning,
    Failed,
    TmHit,
    /// Kept from an earlier version's translation ([`crate::previous`]).
    #[serde(rename = "previous_version")]
    Previous,
    Skipped,
    /// Never reached the model: the job paused or was cancelled first.
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryResult {
    pub file: String,
    pub key: String,
    pub source_text: String,
    pub translated_text: Option<String>,
    pub status: EntryStatus,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub total_files: usize,
    pub total_entries: usize,
    pub translated_entries: usize,
    pub failed_entries: usize,
    pub tm_hits: usize,
    /// Rows kept from an earlier version's translation.
    #[serde(default)]
    pub previous_version: usize,
    pub skipped_entries: usize,
    pub pending_entries: usize,
    /// Lines to translate in the parts the job leaves out, which its
    /// coverage counts as not translated.
    #[serde(default)]
    pub left_out_entries: usize,
    /// This run's model calls.
    pub usage: UsageTotals,
    pub duration_seconds: f64,
    pub coverage_percent: f64,
    pub quality_score: f64,
}

impl Stats {
    pub(crate) fn of(
        entries: &[EntryResult],
        files: usize,
        left_out: usize,
        usage: UsageTotals,
        started: Instant,
    ) -> Stats {
        let count = |status: EntryStatus| entries.iter().filter(|e| e.status == status).count();
        let translated = count(EntryStatus::Passed) + count(EntryStatus::Warning);
        let tm_hits = count(EntryStatus::TmHit);
        let previous = count(EntryStatus::Previous);
        let skipped = count(EntryStatus::Skipped);
        let failed = count(EntryStatus::Failed);
        let done = translated + tm_hits + previous;
        let translatable = (entries.len().saturating_sub(skipped) + left_out).max(1);
        let checked = done + failed;
        let round = |value: f64, places: i32| {
            let scale = 10f64.powi(places);
            (value * scale).round() / scale
        };
        Stats {
            total_files: files,
            total_entries: entries.len(),
            translated_entries: translated,
            failed_entries: failed,
            tm_hits,
            previous_version: previous,
            skipped_entries: skipped,
            pending_entries: count(EntryStatus::Pending),
            left_out_entries: left_out,
            usage,
            duration_seconds: round(started.elapsed().as_secs_f64(), 2),
            coverage_percent: round(100.0 * done as f64 / translatable as f64, 2),
            quality_score: if checked == 0 {
                0.0
            } else {
                round(done as f64 / checked as f64, 4)
            },
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Stop {
    Completed,
    Paused(Pause),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LaneOutcome {
    pub entries: Vec<EntryResult>,
    pub stats: Stats,
    pub stop: Stop,
}

impl LaneOutcome {
    /// An interrupted preflight has no new review/export snapshot. A prior
    /// result remains valid on disk; all paid answers stay in the journal.
    pub fn has_result(&self) -> bool {
        self.stop == Stop::Completed || !self.entries.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerStage {
    Translate,
    Missing,
    Refine,
    Unchanged,
    /// The job's label rules, settled before the first wave.
    Rules,
    /// Getting to know the pack before the first row.
    Brief,
    /// Settling the vocabulary.
    Terms,
    /// Reading the translation over.
    Review,
    /// Settling a name reviewers want called something else.
    Merge,
    /// Translating again what a check or a reviewer refused.
    Redo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerStatus {
    Success,
    Partial,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerFailure {
    Validation,
    Quota,
    /// The provider account needs a top-up.
    Credit,
    /// The key, the sign-in or the account was refused.
    AccountRefused,
    Transport,
    Output,
    /// The job's budget refused the call before it was sent.
    Budget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RequestSample {
    pub key: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplySample {
    pub key: String,
    pub translated: Option<String>,
    pub errors: Vec<String>,
}

/// What the UI hears while a lane runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum LaneEvent {
    Preparing {
        phase: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        done: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total: Option<usize>,
    },
    /// Which part of the work the run is at, and how far it is through it:
    /// scenes read for the review, rows for the rest.
    Stage {
        stage: Stage,
        done: usize,
        total: usize,
    },
    /// The run's scope: entries needing a translation, and how many were
    /// settled without the model.
    Plan {
        total: usize,
        settled: usize,
    },
    Progress {
        file: String,
        done: usize,
        total: usize,
    },
    /// One actual model call, including retries and repairs. IDs are local
    /// to a run; each start has one finish even if its future is cancelled.
    BatchStarted {
        request_id: u64,
        file: String,
        key: String,
        entries: usize,
        stage: WorkerStage,
        samples: Vec<RequestSample>,
    },
    /// Outcome of this call's parsed reply and protected-text checks, not
    /// the eventual job outcome. Samples follow the start's input order.
    BatchFinished {
        request_id: u64,
        status: WorkerStatus,
        reason: Option<WorkerFailure>,
        samples: Vec<ReplySample>,
    },
    EntryDone {
        file: String,
        key: String,
        source: String,
        translated: String,
    },
    EntryFailed {
        file: String,
        key: String,
        errors: Vec<String>,
    },
    /// The review changed a row, from `before` (`None`: it had no
    /// translation) to `after`. Told again when a name settled later changes
    /// it once more.
    Corrected {
        file: String,
        key: String,
        source: String,
        before: Option<String>,
        after: String,
        category: FindingCategory,
        /// The reviewer's words, in the target language.
        reason: Option<String>,
    },
    /// Cumulative usage of this run, after every call.
    Usage {
        usage: UsageTotals,
    },
    Paused {
        pause: Pause,
    },
    /// A question, an answer or a curation summary of the term desk.
    TermMessage {
        message: TermMessage,
    },
    /// A model chain moved to its next model for the rest of the run.
    ModelSwitched {
        #[serde(flatten)]
        switch: ModelSwitch,
    },
    /// Slow mode's batches at the provider: how many are out, and since
    /// when the oldest one went (Unix ms).
    RemoteBatches {
        batches: usize,
        since_ms: Option<u64>,
    },
    /// Whether calls wait for budget room: holds are out and the cap is
    /// near, so the run goes slower until they settle.
    BudgetWait {
        waiting: bool,
    },
    /// Slow mode: the provider throttled the last submission, or could not
    /// be reached, and the next one waits until `until_ms` (Unix ms); `None`
    /// once a submission went through or the run ended.
    SubmitWait {
        until_ms: Option<u64>,
    },
    /// The provider refused a call for sending too much at once: calls go
    /// again at `until_ms` (Unix ms), `at_once` at a time. Told again when
    /// one gets through and as the pace recovers, up to the job's ceiling.
    Throttled {
        until_ms: Option<u64>,
        at_once: usize,
    },
    /// Slow mode: a stopped run left these batches running uncancelled. A
    /// lookup adopted them by their size and time, and their results have
    /// not shown they are the job's: they may be someone else's.
    RemoteUnverified {
        batches: usize,
    },
}

/// The parts of a run, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Getting to know the pack: [`crate::brief`].
    Brief,
    /// Settling the vocabulary.
    Terms,
    Translate,
    /// Reviewers read the result scene by scene.
    Review,
    /// What checks and reviewers refused is translated again.
    Redo,
}

pub type EventSink<'a> = &'a (dyn Fn(&LaneEvent) + Send + Sync);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneConfig {
    pub pair: LangPair,
    pub options: JobOptions,
    pub transport: TransportPolicy,
    /// Keeps the job's calls on one provider cache; the job id.
    pub session: String,
}

/// Per-file state across the phases.
struct Prepared<'a> {
    rel: String,
    handler: String,
    source: &'a Entries,
    work_total: usize,
    /// Settled output: existing, identity skips, memory hits, then
    /// validated fresh translations.
    finals: IndexMap<String, String>,
    entries: Vec<EntryResult>,
    protected: HashMap<String, ProtectedText>,
    /// Keys still waiting for a model outcome, as protected text.
    to_translate: Entries,
    /// Real translations known before the waves, for the graph.
    known: Entries,
    /// Fresh restored translations.
    translated: Entries,
    /// Keys whose one unchanged-copy retry an earlier run already spent.
    retried: HashSet<String>,
    /// Rows the reconcile pass sends back with the ledger's decisions.
    recheck: Vec<String>,
    /// Warnings for rows of term questions nobody answered.
    notes: HashMap<String, Vec<String>>,
    stopped: bool,
}

/// What a batch came back with. `unsent` keys never got an answer because
/// the job stopped first; they stay pending.
#[derive(Default)]
struct BatchResult {
    translations: IndexMap<String, String>,
    failed: IndexMap<String, Vec<String>>,
    unsent: Vec<String>,
    /// The batch's first model request.
    request: Option<u64>,
}

impl BatchResult {
    fn unsent(batch: &Entries) -> BatchResult {
        BatchResult {
            unsent: batch.keys().cloned().collect(),
            ..BatchResult::default()
        }
    }

    fn merge(mut self, other: BatchResult) -> BatchResult {
        self.translations.extend(other.translations);
        self.failed.extend(other.failed);
        self.unsent.extend(other.unsent);
        self.request = self.request.or(other.request);
        self
    }
}

/// The per-batch prompt inputs, fixed when the wave starts.
struct BatchJob<'a> {
    batch: Entries,
    context: String,
    glossary: String,
    stage: WorkerStage,
    /// The file's texts, which its writer judges the answers against; `None`
    /// for calls whose answers are no rows.
    source: Option<&'a Entries>,
}

/// What the writer of `file` refuses in a model's answer once its tokens are
/// restored. A lost token is the placeholder check's to report.
pub(crate) fn answer_refusals(
    rule: RowRule,
    file: &str,
    key: &str,
    source: &str,
    answer: &str,
) -> Vec<String> {
    if !rule.applies() {
        return Vec::new();
    }
    match placeholder::protect(source).restore(answer) {
        Ok(text) => rule.refusals(file, key, source, &placeholder::repaired(source, text)),
        Err(_) => Vec::new(),
    }
}

/// What this run binds beyond the base glossary: the names the graph
/// settled and the job's label rules.
#[derive(Default)]
struct Bindings {
    names: IndexedTerms,
    labels: LabelRules,
}

/// A batch's place among the lane's calls. A throttled call gives it back
/// and takes one again.
struct Slot<'l, 'a> {
    lane: &'l Lane<'a>,
    permit: Mutex<Option<Permit<'l>>>,
}

impl<'l> Slot<'l, '_> {
    fn held(&self) -> std::sync::MutexGuard<'_, Option<Permit<'l>>> {
        self.permit.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Pace for Slot<'_, '_> {
    fn readmit(&self, retry_after_ms: Option<u64>) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let Some(permit) = self.held().take() else {
                return false;
            };
            let next = self.lane.readmit(permit, retry_after_ms).await;
            let admitted = next.is_some();
            *self.held() = next;
            admitted
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wave {
    Names,
    Main,
    Unchanged,
    /// Rows that disagree with the final ledger, sent once more.
    Reconcile,
}

pub struct Lane<'a> {
    config: &'a LaneConfig,
    /// Metered: each call holds to the job's budget and is counted once.
    model: RunModel<'a>,
    model_id: String,
    terms: &'a dyn TermSource,
    memory: Option<&'a TmMemory>,
    control: &'a JobControl,
    events: EventSink<'a>,
    checkpoint: Option<&'a Checkpoint>,
    resume: Option<&'a CheckpointState>,
    prompts: Prompts,
    style: String,
    limiter: AdaptiveLimiter,
    interruption: Mutex<Option<Pause>>,
    /// The run's meter when the lane started: the lane's own calls are
    /// what it counted since.
    meter_start: UsageTotals,
    /// The translation prompt's first call goes alone where the provider
    /// shares its cache only once it answered.
    warmup: Warmup,
    requests: AtomicU64,
    fresh: AtomicU64,
    last_preparing: Mutex<Option<(&'static str, Instant, Option<usize>)>>,
    /// The ledger and the questions of the run's term desk.
    desk: Desk,
    /// Answers term questions, metered; `None` asks the translation model.
    term_model: Option<RunModel<'a>>,
    term_log: Option<&'a TermLog>,
    next_message: Mutex<u64>,
    /// This run's calls before the lane, such as its curation.
    spent: UsageTotals,
    /// Rows decided before the run to keep an earlier version's translation.
    previous: Option<&'a Previous>,
    /// Rows a person settled in review.
    held: Option<&'a Held>,
    /// Slow mode's rounds, when the job asked for it and the model's route
    /// has a batch endpoint ([`crate::slow`]).
    slow: Option<Slow>,
    /// In slow mode every batch of a wave renders at the ledger version the
    /// wave started with: one round, one version.
    wave_ledger: Mutex<Option<Arc<LedgerView>>>,
}

impl<'a> Lane<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: &'a LaneConfig,
        model: &'a dyn TranslationModel,
        terms: &'a dyn TermSource,
        memory: Option<&'a TmMemory>,
        control: &'a JobControl,
        events: EventSink<'a>,
        checkpoint: Option<&'a Checkpoint>,
        resume: Option<&'a CheckpointState>,
    ) -> Lane<'a> {
        let model_id = model.id();
        let tier = Tier::of_model(&model_id);
        let options = &config.options;
        let start = match tier {
            Tier::Local => config.transport.local_start,
            Tier::Default => options.max_concurrent,
        };
        let meter = control.meter();
        if let Some(checkpoint) = checkpoint {
            meter.attach(checkpoint);
        }
        // Only a route with a batch endpoint goes slow, others translate as
        // usual; and only with a journal, which keeps each submission sent
        // at most once.
        let slow = (options.slow && checkpoint.is_some())
            .then(|| model.batches())
            .flatten()
            .map(|remote| Slow::new(remote, &config.transport));
        Lane {
            prompts: Prompts::new(tier, &config.pair.source, &config.pair.target),
            style: prompt::style_directives(
                &config.pair.target,
                options.speech_level,
                options.term_style,
            ),
            limiter: AdaptiveLimiter::new(
                start,
                options.max_concurrent,
                config.transport.backoff_base,
                config.transport.backoff_max,
            ),
            config,
            model: RunModel::new(model, Role::Translate, control),
            // A remote batch has no first call to warm the cache with.
            warmup: Warmup::new(slow.is_none() && warmup::needed(&model_id)),
            model_id,
            terms,
            memory,
            control,
            events,
            checkpoint,
            resume,
            interruption: Mutex::new(None),
            meter_start: meter.totals(),
            requests: AtomicU64::new(0),
            fresh: AtomicU64::new(0),
            last_preparing: Mutex::new(None),
            desk: Desk::default(),
            term_model: None,
            term_log: None,
            next_message: Mutex::new(1),
            spent: UsageTotals::default(),
            previous: None,
            held: None,
            slow,
            wave_ledger: Mutex::new(None),
        }
    }

    /// The compiled artifact the prompts come from, `None` for the seed.
    pub fn artifact(&self) -> Option<&'static str> {
        self.prompts.artifact()
    }

    /// A running job's new ceiling on provider calls at once. The next
    /// requests and the files and batches waiting for them follow it.
    pub fn set_ceiling(&self, limit: usize) {
        self.limiter.set_maximum(limit);
    }

    /// Show `spent`, this run's calls before the lane, with its own.
    pub fn with_spent(mut self, spent: UsageTotals) -> Self {
        self.spent = spent;
        self
    }

    /// Keep the rows `previous` decided while their source text is unchanged;
    /// they reach neither the model nor the memory.
    pub fn with_previous(mut self, previous: Option<&'a Previous>) -> Self {
        self.previous = previous;
        self
    }

    /// Keep the rows `held` has as the last run and review left them.
    pub fn with_held(mut self, held: Option<&'a Held>) -> Self {
        self.held = held;
        self
    }

    fn is_held(&self, file: &str, key: &str, source: &str) -> bool {
        self.held
            .is_some_and(|held| held.contains(file, key, source))
    }

    /// The lane's own calls, without what the run spent before it.
    pub fn own_usage(&self) -> UsageTotals {
        self.control.meter().totals().since(&self.meter_start)
    }

    fn emit(&self, event: LaneEvent) {
        (self.events)(&event);
    }

    fn preparing(&self, phase: &'static str, done: Option<usize>, total: Option<usize>) {
        let now = Instant::now();
        let mut last = self
            .last_preparing
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|(previous, at, last_done)| {
            phase == previous
                && now.duration_since(at) < Duration::from_millis(150)
                && !(total.is_some() && done == total)
                && !(last_done == Some(0) && done.is_some_and(|n| n > 0))
        }) {
            return;
        }
        *last = Some((phase, now, done));
        drop(last);
        self.emit(LaneEvent::Preparing { phase, done, total });
    }

    fn stopping(&self) -> bool {
        self.control.is_stopping()
    }

    /// Long synchronous indexers run on the native preparation worker.
    /// Check its cheap stop flag on every callback, throttle IPC separately.
    fn probe(&self, phase: &'static str) -> impl Fn() -> bool + '_ {
        let calls = std::cell::Cell::new(0usize);
        move || {
            let n = calls.get();
            calls.set(n.wrapping_add(1));
            if n.is_multiple_of(PREP_CHUNK) {
                self.preparing(phase, None, None);
            }
            self.stopping()
        }
    }

    fn interrupt(&self, pause: Pause) {
        let mut slot = self.interruption.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(pause);
            self.control.stop_for_provider();
        }
    }

    /// A call returned and the meter counted its attempts: show the run's
    /// totals. The first response also opens the cache warm-up.
    fn counted(&self) {
        self.warmup.open();
        let mut total = self.spent;
        total.add(&self.own_usage());
        self.emit(LaneEvent::Usage { usage: total });
        self.note_switches();
    }

    /// [`Lane::counted`] for one model call. A call the budget or the
    /// provider's account refused pauses the job here, so a repair pass that
    /// keeps its batch's paid answers still stops the run: every retry and
    /// queued batch would be refused alike.
    fn called(&self, message: &moru_llm::AssistantMessage) {
        if !matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
            if self.limiter.record_success() {
                self.emit(throttle::shown(&self.limiter));
            }
        } else if let CallError::Quota(pause) = classify(message) {
            self.interrupt(pause.without_body());
        }
        self.counted();
    }

    /// The next slot for a call the provider throttled ([`throttle`]);
    /// `None` when the run ends first.
    async fn readmit<'l>(
        &'l self,
        permit: Permit<'l>,
        retry_after_ms: Option<u64>,
    ) -> Option<Permit<'l>> {
        let next = throttle::readmit(
            &self.limiter,
            permit,
            retry_after_ms,
            &self.config.transport,
            self.control,
            self.events,
        );
        match next.await {
            Ok(permit) => Some(permit),
            Err(pause) => {
                if let Some(pause) = pause {
                    self.interrupt(pause);
                }
                None
            }
        }
    }

    /// Journal and show the moves the run's model chains made, once each.
    fn note_switches(&self) {
        let models = std::iter::once(&self.model).chain(&self.term_model);
        for model in models.map(RunModel::get) {
            for switch in model.take_switches() {
                if let Some(checkpoint) = self.checkpoint {
                    // Like a cost record: a full disk never costs the answer.
                    let _ = checkpoint.record_switch(&switch);
                }
                self.emit(LaneEvent::ModelSwitched { switch });
            }
        }
    }

    fn pair(&self) -> &LangPair {
        &self.config.pair
    }

    // --- prepare ---------------------------------------------------------------------

    async fn prepare<'f>(
        &self,
        file: &'f LaneFile,
        offset: usize,
        total: usize,
    ) -> Option<Prepared<'f>> {
        let mut prepared = Prepared {
            rel: file.path.clone(),
            handler: file.handler.clone(),
            source: &file.source,
            work_total: 0,
            finals: IndexMap::new(),
            entries: Vec::new(),
            protected: HashMap::new(),
            to_translate: Entries::new(),
            known: Entries::new(),
            translated: Entries::new(),
            retried: HashSet::new(),
            recheck: Vec::new(),
            notes: HashMap::new(),
            stopped: false,
        };
        let rule = RowRule::of(&file.path);
        // An older translation this file's writer would refuse is no
        // translation: the row goes to the model like a new one.
        let writable = |key: &str, source: &str, text: &str| {
            rule.refusals(&file.path, key, source, text).is_empty()
        };
        for start in (0..file.source.len()).step_by(PREP_CHUNK) {
            self.preparing("classify", Some(offset + start), Some(total));
            tokio::task::yield_now().await;
            if self.stopping() {
                return None;
            }
            let rows = &file.source.as_slice()[start..(start + PREP_CHUNK).min(file.source.len())];
            let mut pending = Vec::new();
            for (key, text) in rows {
                if let Some(held) = self.held.and_then(|held| held.get(&file.path, key, text)) {
                    if held.base.status != EntryStatus::Skipped {
                        prepared.work_total += 1;
                    }
                    if self.config.options.use_graph {
                        prepared.known.insert(key.clone(), held.text.clone());
                    }
                    prepared.finals.insert(key.clone(), held.text.clone());
                    prepared.entries.push(held.base.clone());
                    continue;
                }
                let output = match classify_entry(
                    &self.pair().target,
                    key,
                    text,
                    file.existing.get(key).map(String::as_str),
                ) {
                    EntryAction::Reuse(existing) => {
                        if self.config.options.use_graph {
                            prepared.known.insert(key.clone(), existing.to_owned());
                        }
                        existing
                    }
                    EntryAction::Literal(existing) => existing.unwrap_or(text),
                    EntryAction::Translate => {
                        prepared.work_total += 1;
                        if let Some(row) = self
                            .previous
                            .and_then(|previous| previous.get(&file.path, key, text))
                            .filter(|row| writable(key, text, &row.text))
                        {
                            if self.config.options.use_graph {
                                prepared.known.insert(key.clone(), row.text.clone());
                            }
                            prepared.finals.insert(key.clone(), row.text.clone());
                            prepared.entries.push(entry(
                                &prepared.rel,
                                key,
                                text,
                                Some(row.text.clone()),
                                EntryStatus::Previous,
                                Vec::new(),
                            ));
                            continue;
                        }
                        if let Some(hit) = self
                            .resume
                            .filter(|s| !s.entries.is_empty())
                            .and_then(|state| state.matches(&file.path, key, &source_digest(text)))
                        {
                            prepared
                                .protected
                                .insert(key.clone(), placeholder::protect(text));
                            prepared.translated.insert(
                                key.clone(),
                                placeholder::repair(text, &hit.text).into_owned(),
                            );
                            if self.config.options.use_graph
                                && translation_filler(&self.pair().target, text, &hit.text)
                                    .is_none()
                            {
                                prepared.known.insert(key.clone(), hit.text.clone());
                            }
                            if hit.retried {
                                prepared.retried.insert(key.clone());
                            }
                        } else {
                            pending.push((key, text));
                        }
                        continue;
                    }
                };
                prepared.finals.insert(key.clone(), output.to_owned());
                prepared.entries.push(entry(
                    &prepared.rel,
                    key,
                    text,
                    Some(output.to_owned()),
                    EntryStatus::Skipped,
                    Vec::new(),
                ));
            }
            let mut hits = self
                .memory
                .filter(|_| !pending.is_empty())
                .and_then(|memory| {
                    memory
                        .hits(
                            self.pair(),
                            pending.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                        )
                        .map_err(|e| eprintln!("translation memory lookup: {e}"))
                        .ok()
                })
                .unwrap_or_default();
            for (key, text) in pending {
                let Some(found) = hits
                    .swap_remove(key)
                    .map(|found| placeholder::repaired(text, found))
                    .filter(|found| writable(key, text, found))
                else {
                    let protected = placeholder::protect(text);
                    prepared
                        .to_translate
                        .insert(key.clone(), protected.protected.clone());
                    prepared.protected.insert(key.clone(), protected);
                    continue;
                };
                prepared.finals.insert(key.clone(), found.clone());
                if self.config.options.use_graph {
                    prepared.known.insert(key.clone(), found.clone());
                }
                prepared.entries.push(entry(
                    &prepared.rel,
                    key,
                    text,
                    Some(found),
                    EntryStatus::TmHit,
                    Vec::new(),
                ));
            }
        }

        if prepared.work_total > 0 {
            self.emit(LaneEvent::Progress {
                file: prepared.rel.clone(),
                done: prepared.work_total - prepared.to_translate.len(),
                total: prepared.work_total,
            });
        }
        Some(prepared)
    }

    // --- one batch ------------------------------------------------------------------

    /// How many files and batches may be under way at once. A slow round
    /// has no slots: every batch of a wave goes in it.
    fn admission(&self) -> usize {
        if self.slow.is_some() {
            usize::MAX
        } else {
            self.limiter.maximum()
        }
    }

    /// In slow mode, work that may still send calls, counted from now.
    fn slow_task(&self) -> Option<SlowTask<'_>> {
        self.slow.as_ref().map(Slow::task)
    }

    /// The ledger a batch renders with: in slow mode, the wave's.
    fn wave_ledger(&self) -> Arc<LedgerView> {
        self.wave_ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| self.desk.view())
    }

    /// A batch's translator; in slow mode its calls go into `task`'s rounds.
    fn translator<'t>(
        &'t self,
        task: Option<&'t SlowTask<'t>>,
        refusals: Refusals<'t>,
        on_call: &'t (dyn Fn(&moru_llm::AssistantMessage) + Send + Sync),
        slot: &'t dyn Pace,
    ) -> Translator<'t> {
        Translator {
            model: match task {
                Some(task) => task,
                None => self.model.get(),
            },
            model_id: &self.model_id,
            prompts: &self.prompts,
            source_lang: &self.config.pair.source,
            target_lang: &self.config.pair.target,
            style: &self.style,
            max_refine: self.config.options.max_refine,
            session: &self.config.session,
            refusals,
            on_call,
            // A round has no slots.
            pace: task.is_none().then_some(slot),
            together: task.is_some(),
        }
    }

    /// One guarded module call. Output failures split the batch; transport
    /// failures shrink admission and retry the same batch, since splitting
    /// would double the load that caused them. Only a batch whose own tries
    /// are spent is split for them too, so one row a server chokes on fails
    /// alone; a server out of reach pauses the run ([`throttle::dropped`]).
    fn translate_batch<'b>(
        &'b self,
        file: &'b str,
        job: &'b BatchJob<'b>,
        mut first_permit: Option<Permit<'b>>,
        task: Option<SlowTask<'b>>,
    ) -> BoxFuture<'b, BatchResult> {
        // In slow mode the batch counts as working from here: no round goes
        // out before its first call.
        let mut task = task.or_else(|| self.slow_task());
        Box::pin(async move {
            let batch = &job.batch;
            let policy = &self.config.transport;
            let rule = RowRule::of(file);
            let refusals = |key: &str, answer: &str| match job.source {
                Some(source) => answer_refusals(rule, file, key, &source[key], answer),
                None => Vec::new(),
            };
            let mut passed = self.limiter.passed();
            let (mut tries, mut unavailable) = (0, false);
            loop {
                if self.stopping() {
                    return BatchResult::unsent(batch);
                }
                let permit = match (&task, first_permit.take()) {
                    // A round has no slots.
                    (Some(_), _) => None,
                    (None, Some(permit)) => Some(permit),
                    (None, None) => tokio::select! {
                        permit = self.limiter.acquire() => Some(permit),
                        () = self.control.stopped() => return BatchResult::unsent(batch),
                    },
                };
                // Paused while waiting for a slot: nothing new starts.
                if self.stopping() {
                    return BatchResult::unsent(batch);
                }
                // Warming the provider's cache, the first call goes alone and
                // the rest wait for its answer.
                let _lead = tokio::select! {
                    lead = self.warmup.enter() => lead,
                    () = self.control.stopped() => return BatchResult::unsent(batch),
                };
                if self.stopping() {
                    return BatchResult::unsent(batch);
                }
                let first = std::sync::OnceLock::new();
                let events = WorkerEvents {
                    file,
                    ids: &self.requests,
                    sink: self.events,
                    first: &first,
                };
                let on_call = |message: &moru_llm::AssistantMessage| self.called(message);
                let slot = Slot {
                    lane: self,
                    permit: Mutex::new(permit),
                };
                let translator = self.translator(task.as_ref(), &refusals, &on_call, &slot);
                let run = translator.run_observed(
                    &job.context,
                    &job.glossary,
                    batch,
                    job.stage,
                    Some(&events),
                    || self.stopping(),
                );
                let result: Result<BatchAnswer, CallError> = tokio::select! {
                    biased;
                    () = self.control.cancelled() => Err(CallError::Aborted),
                    result = run => result,
                };
                drop(slot);
                let (rate_limited, reached) = match result {
                    Ok((translations, failed)) => {
                        // Repairs are new requests. If admission closed after
                        // a partial reply, retain usable paid rows and leave
                        // only the unfinished keys for a future run.
                        let unsent = if self.stopping() {
                            failed.keys().cloned().collect()
                        } else {
                            Vec::new()
                        };
                        return BatchResult {
                            translations,
                            failed,
                            unsent,
                            request: first.get().copied(),
                        };
                    }
                    // Paused by the call itself ([`Lane::called`]).
                    Err(CallError::Quota(_) | CallError::Aborted) => {
                        return BatchResult::unsent(batch);
                    }
                    // It waited for its turn until the run ended.
                    Err(CallError::Transport {
                        rate_limited: true, ..
                    }) if task.is_none() => return BatchResult::unsent(batch),
                    Err(CallError::Transport {
                        rate_limited,
                        reached,
                        ..
                    }) => (rate_limited, reached),
                    Err(CallError::Output(_)) => break,
                };
                let dropped = throttle::dropped(&self.limiter, &mut passed, reached, policy);
                let delay = match dropped {
                    Dropped::WithTheRest(delay) => delay,
                    Dropped::Alone(delay) => {
                        tries += 1;
                        if tries > policy.max_retries {
                            unavailable = true;
                            break;
                        }
                        delay
                    }
                    Dropped::Pause(pause) => {
                        self.interrupt(Pause {
                            // A round's requests, throttled one by one.
                            reason: if rate_limited {
                                PauseReason::RateLimit
                            } else {
                                pause.reason
                            },
                            ..pause
                        });
                        return BatchResult::unsent(batch);
                    }
                };
                // Back off without holding a slot.
                tokio::select! {
                    () = tokio::time::sleep(delay) => {}
                    () = self.control.stopped() => return BatchResult::unsent(batch),
                }
            }
            if batch.len() == 1 {
                let key = batch.keys().next().cloned().unwrap_or_default();
                let error = if unavailable {
                    "provider unavailable after retries"
                } else {
                    "no usable model answer"
                };
                return BatchResult {
                    failed: IndexMap::from([(key, vec![error.into()])]),
                    ..BatchResult::default()
                };
            }
            let middle = batch.len() / 2;
            let half = |range: std::ops::Range<usize>| BatchJob {
                batch: batch
                    .get_range(range)
                    .map(|slice| slice.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                    .unwrap_or_default(),
                context: job.context.clone(),
                glossary: job.glossary.clone(),
                stage: job.stage,
                source: job.source,
            };
            let (left, right) = (half(0..middle), half(middle..batch.len()));
            // The halves count as working before this batch stops counting.
            let halves = (
                self.translate_batch(file, &left, None, None),
                self.translate_batch(file, &right, None, None),
            );
            drop(task.take());
            let (left, right) = tokio::join!(halves.0, halves.1);
            left.merge(right)
        })
    }

    // --- waves ----------------------------------------------------------------------

    /// A batch's glossary: the saved rules its entries mention, then the
    /// run's own — name bindings, label rules and the ledger's answers —
    /// as of `ledger`.
    fn glossary_text(
        &self,
        prepared_source: &Entries,
        batch: &Entries,
        bindings: &Bindings,
        ledger: &LedgerView,
    ) -> Option<String> {
        let texts = || batch.keys().map(|key| (key, &prepared_source[key]));
        let mut base = match self.terms.index(self.pair()) {
            Some(index) => index.select_controlled(texts(), || self.stopping())?,
            None => Vec::new(),
        };
        base.retain(|rule| !ledger.supersedes(rule));
        let mut own = bindings
            .names
            .select_controlled(texts(), || self.stopping())?;
        own.extend(
            bindings.labels.terms(
                batch
                    .keys()
                    .map(|key| (key.as_str(), prepared_source[key].as_str())),
            ),
        );
        own.extend(
            ledger
                .select(texts(), || self.stopping())?
                .into_iter()
                .filter(|rule| ledger.prompts(rule)),
        );
        Some(glossary_section(base, own))
    }

    /// Translate a subset of one file's pending entries. Every key of a
    /// completed batch leaves `to_translate` with a terminal outcome, so a
    /// later wave never sends it again.
    async fn translate_wave(
        &self,
        prepared: &mut Prepared<'_>,
        wave: Wave,
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
        mut held: Option<SlowTask<'_>>,
    ) {
        let mut pending = Entries::new();
        for (i, (key, source)) in prepared.source.iter().enumerate() {
            if i % PREP_CHUNK == 0 {
                if i > 0 {
                    tokio::task::yield_now().await;
                }
                if self.stopping() {
                    return;
                }
            }
            if let Some(text) = prepared.to_translate.get(key)
                && (wave != Wave::Names || is_name_entry(key, source))
            {
                pending.insert(key.clone(), text.clone());
            }
        }
        if pending.is_empty() || self.stopping() {
            prepared.stopped |= self.stopping();
            return;
        }
        // Repeated texts within this file's wave share one call.
        let options = &self.config.options;
        let Some((mut batches, aliases)) = batching::plan_wave(
            &pending,
            options.batch_size,
            options.max_batch_chars,
            options.compact_short_batches.then_some(prepared.source),
            self.probe("batches"),
        ) else {
            return;
        };
        // The cache warm-up's lone first call should answer soon: send the
        // smallest batch first. Only the order changes, never a batch.
        if self.warmup.is_cold()
            && let Some(smallest) = (0..batches.len())
                .min_by_key(|&index| batches[index].values().map(String::len).sum::<usize>())
        {
            let first = batches.remove(smallest);
            batches.insert(0, first);
        }
        drop(pending);
        let mut by_rep: HashMap<String, Vec<String>> = HashMap::new();
        for (alias, rep) in aliases {
            if self.stopping() {
                return;
            }
            by_rep.entry(rep).or_default().push(alias);
        }
        let mut base_context = format!("file: {}; handler: {}", prepared.rel, prepared.handler);
        match wave {
            Wave::Unchanged => base_context.push_str(
                "; retry: the prior attempt copied the source unchanged; translate user-facing natural language while preserving intentional proper nouns and placeholders",
            ),
            Wave::Reconcile => base_context.push_str(
                "; retry: the prior attempt did not use a decided glossary term; use every glossary rendering verbatim",
            ),
            Wave::Names | Wave::Main => {}
        }
        let mut batches = batches.into_iter();
        let rel = prepared.rel.clone();
        let source_entries = prepared.source;
        let base = base_context.as_str();
        let rel = rel.as_str();
        let mut running = FuturesUnordered::new();
        let fresh_start = prepared.translated.len();
        loop {
            while !self.stopping() && running.len() < self.admission() {
                let Some(batch) = batches.next() else {
                    break;
                };
                let task = self.slow_task();
                running.push(async move {
                    let permit = match &task {
                        Some(_) => None,
                        None => Some(tokio::select! {
                            permit = self.limiter.acquire() => permit,
                            () = self.control.stopped() => return None,
                        }),
                    };
                    if self.stopping() {
                        return None;
                    }
                    let mut context = base.to_owned();
                    if let Some(graph) = graph {
                        let exclude = batch.keys().map(String::as_str).collect();
                        let block = graph
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .sibling_context(rel, batch.keys().map(String::as_str), &exclude);
                        if !block.is_empty() {
                            context = format!("{context}\n{SIBLING_CONTEXT_HEADER}\n{block}");
                        }
                    }
                    let ledger = self.wave_ledger();
                    let glossary = self.glossary_text(source_entries, &batch, bindings, &ledger)?;
                    let job = BatchJob {
                        batch,
                        context,
                        glossary,
                        stage: if wave == Wave::Unchanged {
                            WorkerStage::Unchanged
                        } else {
                            WorkerStage::Translate
                        },
                        source: Some(source_entries),
                    };
                    let answer = self.translate_batch(rel, &job, permit, task).await;
                    Some((job.batch, answer, ledger.version))
                });
            }
            // Its batches count for themselves now.
            drop(held.take());
            let Some(next) = running.next().await else {
                break;
            };
            let Some((batch, result, seen)) = next else {
                continue;
            };
            let mut settled: Vec<(String, String, String)> = Vec::new();
            // `(key, the model's protected answer)` of the restored rows.
            let mut answered: Vec<(String, String)> = Vec::new();
            for (rep, _) in batch {
                if result.unsent.contains(&rep) {
                    prepared.stopped = true;
                    continue;
                }
                let aliases = by_rep.remove(&rep).unwrap_or_default();
                for key in std::iter::once(&rep).chain(&aliases) {
                    prepared.to_translate.swap_remove(key);
                    let source = &source_entries[key];
                    let errors = result.failed.get(&rep).cloned().unwrap_or_default();
                    // A failed reconcile row keeps its first answer.
                    let reconcile = wave == Wave::Reconcile;
                    let Some(out) = result.translations.get(&rep) else {
                        if !reconcile {
                            let reported = if errors.is_empty() {
                                vec!["no translation returned".to_owned()]
                            } else {
                                errors
                            };
                            self.fail(prepared, key, source, None, reported);
                        }
                        continue;
                    };
                    match prepared.protected[key].restore(out) {
                        _ if reconcile && !errors.is_empty() => {}
                        Err(_) if reconcile => {}
                        Err(error) => {
                            let mut errors = errors;
                            errors.push(error.to_string());
                            self.fail(prepared, key, source, Some(out.clone()), errors);
                        }
                        Ok(restored) => {
                            // An answer that kept another rendering of a ruled
                            // head gets the job's; a copy still gets its retry.
                            let restored =
                                bindings
                                    .labels
                                    .apply(&self.pair().target, key, source, restored);
                            let restored = placeholder::repaired(source, restored);
                            prepared.translated.insert(key.clone(), restored.clone());
                            settled.push((key.clone(), source_digest(source), restored.clone()));
                            answered.push((key.clone(), out.clone()));
                            let count = self.fresh.fetch_add(1, Ordering::SeqCst) + 1;
                            if count % ENTRY_TICKER_INTERVAL == 1 {
                                self.emit(LaneEvent::EntryDone {
                                    file: prepared.rel.clone(),
                                    key: key.clone(),
                                    source: source.chars().take(TICKER_TEXT_LIMIT).collect(),
                                    translated: restored.chars().take(TICKER_TEXT_LIMIT).collect(),
                                });
                            }
                        }
                    }
                }
            }
            // Durable before it is reported: progress the user saw is
            // progress a resumed run keeps.
            if let Some(checkpoint) = self.checkpoint {
                let journaled =
                    checkpoint.record_batch(&prepared.rel, &settled, wave == Wave::Unchanged);
                // A reconcile answer the journal lacks must not be the one
                // a resumed run settles from: stop and redo it then.
                if let Err(error) = journaled
                    && wave == Wave::Reconcile
                {
                    self.journal_failed(&error);
                }
            }
            if wave != Wave::Reconcile {
                self.observe(prepared, &answered, result.request, seen);
            }
            if !matches!(wave, Wave::Unchanged | Wave::Reconcile) {
                self.emit(LaneEvent::Progress {
                    file: prepared.rel.clone(),
                    done: prepared.work_total - prepared.to_translate.len(),
                    total: prepared.work_total,
                });
            }
        }
        // Keep same-wave answers out of later prompts: all batches see the
        // same sibling context, without rendering it for the whole queue.
        if !self.stopping()
            && let Some(graph) = graph
        {
            for (i, (key, translated)) in prepared.translated.iter().skip(fresh_start).enumerate() {
                if i % PREP_CHUNK == 0 {
                    tokio::task::yield_now().await;
                    if self.stopping() {
                        break;
                    }
                }
                if translation_filler(&self.pair().target, &source_entries[key], translated)
                    .is_none()
                {
                    graph
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .record_translation(rel, key, translated);
                }
            }
        }
        prepared.stopped |= self.stopping();
    }

    fn fail(
        &self,
        prepared: &mut Prepared,
        key: &str,
        source: &str,
        out: Option<String>,
        errors: Vec<String>,
    ) {
        self.emit(LaneEvent::EntryFailed {
            file: prepared.rel.clone(),
            key: key.to_owned(),
            errors: errors.clone(),
        });
        prepared.entries.push(entry(
            &prepared.rel,
            key,
            source,
            out,
            EntryStatus::Failed,
            errors,
        ));
    }

    async fn wave(
        &self,
        prepared: &mut [Prepared<'_>],
        wave: Wave,
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
    ) {
        if !matches!(wave, Wave::Unchanged | Wave::Reconcile) {
            self.preparing("batches", None, None);
        }
        let mut files = prepared.iter_mut().filter(|file| match wave {
            Wave::Unchanged => !file.translated.is_empty(),
            Wave::Reconcile => !file.recheck.is_empty(),
            _ => !file.stopped && !file.to_translate.is_empty(),
        });
        // One slow round renders at one ledger version.
        if self.slow.is_some() {
            *self.wave_ledger.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.desk.view());
        }
        let mut active = FuturesUnordered::new();
        loop {
            while !self.stopping() && active.len() < self.admission() {
                let Some(file) = files.next() else {
                    break;
                };
                // Counted as working before it first runs.
                let held = self.slow_task();
                active.push(async move {
                    match wave {
                        Wave::Unchanged => self.retry_unchanged(file, graph, bindings, held).await,
                        Wave::Reconcile => self.recheck(file, graph, bindings, held).await,
                        _ => self.translate_wave(file, wave, graph, bindings, held).await,
                    }
                });
            }
            if active.next().await.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
        *self.wave_ledger.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Reuse the dominant real translation where another copy of the same
    /// source still has filler. Majority vote, first seen breaks ties.
    fn canonicalize_unchanged(
        &self,
        prepared: &mut [Prepared],
        graph: Option<&Mutex<TranslationGraph>>,
    ) {
        let locale = &self.pair().target;
        let canonical: HashMap<String, String> = {
            let mut unresolved = HashSet::new();
            for file in prepared.iter() {
                for (key, translated) in &file.translated {
                    if self.stopping() {
                        return;
                    }
                    let source = file.source[key].as_str();
                    if translation_filler(locale, source, translated).is_some() {
                        unresolved.insert(source);
                    }
                }
            }
            if unresolved.is_empty() {
                return;
            }
            let mut votes: HashMap<&str, IndexMap<&str, usize>> = HashMap::new();
            for file in prepared.iter() {
                for (key, translated) in file.finals.iter().chain(&file.translated) {
                    if self.stopping() {
                        return;
                    }
                    let source = file.source[key].as_str();
                    if unresolved.contains(source)
                        && translation_filler(locale, source, translated).is_none()
                    {
                        *votes
                            .entry(source)
                            .or_default()
                            .entry(translated)
                            .or_default() += 1;
                    }
                }
            }
            votes
                .into_iter()
                .filter_map(|(source, choices)| {
                    choices
                        .into_iter()
                        .min_by_key(|&(_, count)| std::cmp::Reverse(count))
                        .map(|(translated, _)| (source.to_owned(), translated.to_owned()))
                })
                .collect()
        };
        if canonical.is_empty() {
            return;
        }
        for file in prepared.iter_mut() {
            for (key, translated) in file.translated.iter_mut() {
                if self.stopping() {
                    return;
                }
                let source = &file.source[key];
                let Some(replacement) = canonical.get(source) else {
                    continue;
                };
                if translation_filler(locale, source, translated).is_none() {
                    continue;
                }
                translated.clone_from(replacement);
                if let Some(graph) = graph {
                    graph
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .record_translation(&file.rel, key, replacement);
                }
            }
        }
    }

    /// Retry blank or copied answers once, as before. Reworded English is
    /// reported if still present, but does not open a new model retry path.
    async fn retry_unchanged(
        &self,
        file: &mut Prepared<'_>,
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
        held: Option<SlowTask<'_>>,
    ) {
        // Usually the main wave drained the queue. An aborted reply can
        // leave unsent keys; stash only the retry candidates appended here.
        let pending = file.to_translate.len();
        for (key, text) in &file.translated {
            if self.stopping() {
                file.to_translate.truncate(pending);
                return;
            }
            if !file.retried.contains(key)
                && translation_filler(&self.pair().target, &file.source[key], text)
                    == Some(TranslationFiller::BlankOrCopied)
            {
                file.to_translate
                    .insert(key.clone(), file.protected[key].protected.clone());
            }
        }
        if file.to_translate.len() == pending {
            return;
        }
        let mut stashed: Entries = file
            .to_translate
            .keys()
            .skip(pending)
            .map(|key| {
                file.translated
                    .swap_remove_entry(key)
                    .expect("retry candidate")
            })
            .collect();
        self.translate_wave(file, Wave::Unchanged, graph, bindings, held)
            .await;
        stashed.retain(|key, _| !file.translated.contains_key(key));
        if stashed.is_empty() {
            return;
        }
        // A terminal failure uses up the retry; an unsent key stays eligible.
        // Either way retain the paid first answer rather than losing the row.
        if let Some(checkpoint) = self.checkpoint {
            let spent: Vec<_> = stashed
                .iter()
                .filter(|(key, _)| !file.to_translate.contains_key(*key))
                .map(|(key, text)| (key.clone(), source_digest(&file.source[key]), text.clone()))
                .collect();
            let _ = checkpoint.record_batch(&file.rel, &spent, true);
        }
        file.entries.retain(|e| !stashed.contains_key(&e.key));
        for (key, text) in stashed {
            file.to_translate.swap_remove(&key);
            file.translated.insert(key, text);
        }
    }

    // --- label rules ----------------------------------------------------------------

    /// Settle the job's label rules before the first wave: the journal's on
    /// resume, so a resumed run never decides again; else what the job's
    /// translations agree on, and the model for the heads they leave open.
    /// Rows the job already has a translation of — the pack's own, an
    /// earlier version's, the memory's — count toward a head and settle it
    /// when they agree, so a few new label rows read like the many others.
    /// `None`, with nothing kept, when the job stopped before every call
    /// returned.
    async fn label_rules(
        &self,
        prepared: &[Prepared<'_>],
        graph: &Mutex<TranslationGraph>,
    ) -> Option<LabelRules> {
        if let Some(saved) = self.resume.and_then(|state| state.label_rules(self.pair())) {
            return Some(LabelRules::new(saved.to_vec()));
        }
        // A row the person's glossary covers for its head is settled by that
        // rule: it neither counts toward a job-wide head nor votes on one.
        // Looked up only when a row has a label head: preparing a glossary
        // is for rows that need it.
        let base = std::sync::LazyLock::new(|| self.terms.index(self.pair()));
        let ruled = |key: &str, source: &str| {
            let Some((head, _)) = rules::label(source) else {
                return false;
            };
            (*base).is_some_and(|base| covering_rule(base, key, head).is_some())
        };
        let ruled = &ruled;
        let pending = prepared.iter().flat_map(|file| {
            file.to_translate
                .keys()
                .filter(move |key| !ruled(key, &file.source[*key]))
                .map(move |key| (file.rel.as_str(), key.as_str(), file.source[key].as_str()))
        });
        let settled = prepared.iter().flat_map(|file| {
            file.known
                .keys()
                .filter(move |key| !ruled(key, &file.source[*key]))
                .map(move |key| file.source[key].as_str())
        });
        let found = rules::candidates(pending, settled, || self.stopping())?;
        if found.is_empty() {
            return Some(LabelRules::default());
        }
        self.preparing("rules", None, None);
        tokio::task::yield_now().await;
        // A name the ledger or a definer entry already binds keeps that
        // binding; the glossary's names were left out above, row by row.
        let ledger = self.desk.view();
        let mut open = Vec::new();
        for candidate in found {
            if open.len() == rules::MAX_RULES {
                break;
            }
            let defined = {
                let graph = graph.lock().unwrap_or_else(|e| e.into_inner());
                candidate
                    .spellings
                    .iter()
                    .any(|spelling| graph.defines(spelling) || ledger.decides(spelling))
            };
            if defined {
                continue;
            }
            open.push(candidate);
        }
        if open.is_empty() {
            return Some(LabelRules::default());
        }
        let known = prepared.iter().flat_map(|file| {
            file.known
                .iter()
                .filter(move |(key, _)| !ruled(key, &file.source[*key]))
                .map(move |(key, text)| (file.source[key].as_str(), text.as_str()))
        });
        let targets = rules::infer(&open, known, || self.stopping())?;
        // A head only the job's own translations bring to the threshold
        // copies the rendering they agree on, or gets no rule: never a call.
        let (open, mut targets): (Vec<Candidate>, Vec<Option<String>>) = open
            .into_iter()
            .zip(targets)
            .filter(|(candidate, target)| target.is_some() || !candidate.settled_only())
            .unzip();
        if open.is_empty() {
            return Some(LabelRules::default());
        }
        let asked: Vec<&Candidate> = open
            .iter()
            .zip(&targets)
            .filter(|(_, target)| target.is_none())
            .map(|(candidate, _)| candidate)
            .collect();
        if !asked.is_empty() {
            let mut answers = self.ask_label_rules(&asked).await?.into_iter();
            for target in targets.iter_mut().filter(|target| target.is_none()) {
                *target = answers.next().flatten();
            }
        }
        let settled: Vec<rules::LabelRule> = open
            .into_iter()
            .zip(targets)
            .filter_map(|(candidate, target)| {
                Some(rules::LabelRule {
                    source: candidate.head,
                    target: target?,
                })
            })
            .collect();
        if let Some(checkpoint) = self.checkpoint {
            // A failed write costs a resumed run one more decision, never
            // this run its rules.
            let _ = checkpoint.record_label_rules(self.pair(), &settled);
        }
        Some(LabelRules::new(settled))
    }

    /// Ask for the heads the job's translations leave open, in batches of
    /// the job's size: each head's usable rendering, if any, in order.
    /// `None` when the job stopped before every head had an answer.
    async fn ask_label_rules(&self, open: &[&Candidate]) -> Option<Vec<Option<String>>> {
        // Heads are independent names: cut them in order at the job's batch
        // size and character budget, never by the numbered runs that keep
        // entries together (`Tier 1`…`Tier 9` would make one huge batch).
        let options = &self.config.options;
        let mut batches: Vec<Vec<&Candidate>> = Vec::new();
        let mut chars = 0;
        for &candidate in open {
            let size = candidate.head.chars().count();
            match batches.last_mut() {
                Some(batch)
                    if batch.len() < options.batch_size.max(1)
                        && chars + size <= options.max_batch_chars =>
                {
                    batch.push(candidate);
                    chars += size;
                }
                _ => {
                    batches.push(vec![candidate]);
                    chars = size;
                }
            }
        }
        let mut jobs = Vec::with_capacity(batches.len());
        for asked in batches {
            let batch: Entries = asked
                .iter()
                .map(|candidate| (rules::batch_key(&candidate.head), candidate.head.clone()))
                .collect();
            // The request shows under the file most of its labels come from.
            let mut files: IndexMap<&str, usize> = IndexMap::new();
            for candidate in &asked {
                *files.entry(candidate.file.as_str()).or_default() += candidate.count;
            }
            files.sort_by(|_, a, _, b| b.cmp(a));
            let file = files.first().map_or("", |(file, _)| *file);
            let ledger = self.desk.view();
            let glossary = self.glossary_text(&batch, &batch, &Bindings::default(), &ledger)?;
            let job = BatchJob {
                batch,
                context: rules::context(asked),
                glossary,
                stage: WorkerStage::Rules,
                source: None,
            };
            jobs.push((file, job));
        }
        // The limiter admits these like any wave; answers are keyed, so the
        // order they arrive in never changes the rules.
        let results = futures_util::future::join_all(
            jobs.iter()
                .map(|(file, job)| self.translate_batch(file, job, None, None)),
        )
        .await;
        let mut answers = HashMap::new();
        for result in results {
            if !result.unsent.is_empty() {
                return None;
            }
            for (key, answer) in result.translations {
                if !result.failed.contains_key(&key) {
                    answers.insert(key, answer);
                }
            }
        }
        Some(
            open.iter()
                .map(|candidate| {
                    let answer = answers.get(&rules::batch_key(&candidate.head))?;
                    rules::target(answer)
                })
                .collect(),
        )
    }

    // --- finalize -------------------------------------------------------------------

    /// A chunk's validator. The game's names hold only on the game's own
    /// keys: mod text may say `Stone` or `Diamond` its own way, and warning
    /// on that buried real problems under glossary noise. The ledger's
    /// answers hold like the run's other own rules.
    fn validator_for(
        &self,
        sources: &Entries,
        bindings: &Bindings,
        ledger: &LedgerView,
        game_text: bool,
        stop: &impl Fn() -> bool,
    ) -> Option<Validator> {
        let mut base = match self.terms.index(self.pair()) {
            Some(index) => index.select_controlled(sources, stop)?,
            None => Vec::new(),
        };
        base.retain(|rule| !ledger.supersedes(rule));
        let mut bound = bindings.names.select_controlled(sources, stop)?;
        bound.extend(
            ledger
                .select(sources, stop)?
                .into_iter()
                .filter(|rule| ledger.prompts(rule)),
        );
        let rules: Vec<validator::TermRule> = base
            .iter()
            .filter(|rule| game_text || rule.origin != TermOrigin::Vanilla)
            .chain(&bound)
            .map(|rule| {
                let mut aliases: Vec<String> = std::iter::once(rule.source.clone())
                    .chain(rule.aliases.iter().cloned())
                    .collect();
                aliases.sort();
                aliases.dedup();
                validator::TermRule {
                    target: rule.target.clone(),
                    aliases,
                }
            })
            .collect();
        Some(Validator::new((!rules.is_empty()).then(|| {
            validator::Glossary {
                term_rules: rules,
                proper_noun_rules: Vec::new(),
            }
        })))
    }

    /// Validate fresh translations, order rows like the source, remember
    /// what passed (finished runs only: a resume stores it once).
    async fn finalize(
        &self,
        file: &mut Prepared<'_>,
        bindings: &Bindings,
        store: bool,
        offset: usize,
        total: usize,
    ) -> bool {
        let stop = || self.control.is_cancelled() || (store && self.stopping());
        let game = vanilla::game(&self.pair().source);
        let game_text = |key: &str| game.as_ref().is_some_and(|game| game.defines(key));
        let ledger = self.desk.view();
        let rule = RowRule::of(&file.rel);
        // What a map can't take of rows that are fine one by one.
        let sources = file
            .source
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()));
        let conflicts: HashMap<String, String> = world::conflicts(&file.rel, sources, |key| {
            file.translated
                .get(key)
                .or_else(|| file.finals.get(key))
                .map(String::as_str)
        })
        .into_iter()
        // A name settled in review keeps its translation; the others give way.
        .filter(|(key, _)| !self.is_held(&file.rel, key, &file.source[*key]))
        .map(|(key, refusal)| (key.to_owned(), refusal.to_string()))
        .collect();
        for row in &mut file.entries {
            if let Some(conflict) = conflicts.get(&row.key) {
                row.status = EntryStatus::Failed;
                row.errors.push(conflict.clone());
                file.finals.shift_remove(&row.key);
            }
        }
        for start in (0..file.translated.len()).step_by(PREP_CHUNK) {
            self.preparing("validate", Some(offset + start), Some(total));
            tokio::task::yield_now().await;
            if stop() {
                return false;
            }
            let part =
                &file.translated.as_slice()[start..(start + PREP_CHUNK).min(file.translated.len())];
            // Each row is checked once, by the validator for its kind of text.
            let mut reported = Vec::new();
            for game_keys in [false, true] {
                let rows: Vec<_> = part
                    .iter()
                    .filter(|(key, _)| game_text(key) == game_keys)
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                let sources: Entries = rows
                    .iter()
                    .map(|(k, _)| ((*k).clone(), file.source[*k].clone()))
                    .collect();
                let translations = rows
                    .iter()
                    .map(|(k, v)| ((*k).clone(), (*v).clone()))
                    .collect();
                let Some(validator) =
                    self.validator_for(&sources, bindings, &ledger, game_keys, &stop)
                else {
                    return false;
                };
                reported.extend(validator.validate(&sources, &translations).issues);
            }
            let mut issues: HashMap<&str, Vec<String>> = HashMap::new();
            let mut errors: HashSet<&str> = HashSet::new();
            for issue in &reported {
                if issue.issue_type == IssueType::Untranslated {
                    continue; // Report this below with the locale-aware rule.
                }
                issues
                    .entry(&issue.key)
                    .or_default()
                    .push(issue.message.clone());
                if issue.severity == Severity::Error {
                    errors.insert(&issue.key);
                }
            }
            let mut rows = Vec::new();
            for (key, translated) in part {
                let source = &file.source[key];
                let mut found = rule.refusals(&file.rel, key, source, translated);
                found.extend(conflicts.get(key).cloned());
                let refused = !found.is_empty();
                found.extend(issues.remove(key.as_str()).unwrap_or_default());
                found.extend(bindings.labels.mismatch(key, source, translated));
                found.extend(file.notes.remove(key.as_str()).unwrap_or_default());
                if refused || errors.contains(key.as_str()) {
                    self.emit(LaneEvent::EntryFailed {
                        file: file.rel.clone(),
                        key: key.clone(),
                        errors: found.clone(),
                    });
                    rows.push(entry(
                        &file.rel,
                        key,
                        source,
                        Some(translated.clone()),
                        EntryStatus::Failed,
                        found,
                    ));
                    continue;
                }
                if let Some(filler) = translation_filler(&self.pair().target, source, translated) {
                    let message = match filler {
                        TranslationFiller::BlankOrCopied => {
                            "Translation appears unchanged from source"
                        }
                        TranslationFiller::EnglishProse => {
                            "Translation still appears to be in English"
                        }
                    };
                    found.push(message.to_owned());
                }
                file.finals.insert(key.clone(), translated.clone());
                let status = if found.is_empty() {
                    EntryStatus::Passed
                } else {
                    EntryStatus::Warning
                };
                rows.push(entry(
                    &file.rel,
                    key,
                    source,
                    Some(translated.clone()),
                    status,
                    found,
                ));
            }
            file.entries.extend(rows);
            if store && let Some(memory) = self.memory {
                let valid = part
                    .iter()
                    .filter(|(key, _)| file.finals.contains_key(*key));
                if let Err(error) = memory.remember(
                    self.pair(),
                    valid.map(|(key, t)| (file.source[key].as_str(), t.as_str())),
                ) {
                    eprintln!("saving translation memory: {error}");
                }
            }
        }
        for (i, key) in file.to_translate.keys().enumerate() {
            if i % PREP_CHUNK == 0 {
                tokio::task::yield_now().await;
                if stop() {
                    return false;
                }
            }
            let source = &file.source[key];
            file.entries.push(entry(
                &file.rel,
                key,
                source,
                None,
                EntryStatus::Pending,
                Vec::new(),
            ));
        }
        file.entries
            .sort_unstable_by_key(|e| file.source.get_index_of(&e.key));
        !stop()
    }

    // --- run ------------------------------------------------------------------------

    pub async fn run(&self, files: &[LaneFile]) -> LaneOutcome {
        // Calls waiting for budget room are shown while the run goes on.
        let budget = self.control.budget();
        let mut waits = budget.waits();
        let shown = async {
            while waits.changed().await.is_ok() {
                let waiting = *waits.borrow_and_update();
                self.emit(LaneEvent::BudgetWait { waiting });
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            outcome = self.run_calls(files) => outcome,
            () = shown => unreachable!("a pending future never resolves"),
        }
    }

    async fn run_calls(&self, files: &[LaneFile]) -> LaneOutcome {
        let Some(slow) = &self.slow else {
            return self.run_waves(files).await;
        };
        let interrupt = |pause| self.interrupt(pause);
        let drive = Drive {
            control: self.control,
            journal: self.checkpoint,
            events: self.events,
            interrupt: &interrupt,
            resumed: self.resume.map_or(&[][..], |state| state.remote.as_slice()),
        };
        let waves = async {
            let outcome = self.run_waves(files).await;
            slow.finish();
            outcome
        };
        tokio::join!(waves, slow.drive(&drive)).0
    }

    async fn run_waves(&self, files: &[LaneFile]) -> LaneOutcome {
        let started = Instant::now();
        let file_count = files.iter().filter(|file| !file.source.is_empty()).count();
        let rows = files.iter().map(|file| file.source.len()).sum();
        // Without a fully classified input there is no new review snapshot.
        // The durable journal, not made-up pending rows, drives the next run.
        let interrupted = || self.outcome(Vec::new(), file_count, rows, started);
        let mut prepared = Vec::with_capacity(file_count);
        let mut offset = 0;
        for file in files.iter().filter(|file| !file.source.is_empty()) {
            let Some(ready) = self.prepare(file, offset, rows).await else {
                return interrupted();
            };
            offset += file.source.len();
            prepared.push(ready);
        }
        self.preparing("classify", Some(rows), Some(rows));
        if self.stopping() {
            return interrupted();
        }

        let total: usize = prepared.iter().map(|p| p.work_total).sum();
        let settled: usize = prepared
            .iter()
            .map(|p| p.work_total - p.to_translate.len())
            .sum();
        if let Some(checkpoint) = self.checkpoint {
            let _ = checkpoint.record_plan(total, settled);
        }
        self.emit(LaneEvent::Plan { total, settled });

        let graph = if total > 0 && self.config.options.use_graph {
            self.preparing("graph", None, None);
            tokio::task::yield_now().await;
            let input = prepared.iter().map(|p| GraphFile {
                file: &p.rel,
                source: p.source,
                known: &p.known,
            });
            let Some(graph) = TranslationGraph::build_controlled(input, self.probe("graph")) else {
                return interrupted();
            };
            Some(Mutex::new(graph))
        } else {
            None
        };
        // The journal's ledger, and with questions on, what they watch.
        if self.prepare_terms(&prepared).is_none() {
            return interrupted();
        }
        let mut bindings = Bindings::default();
        if let Some(graph) = &graph {
            let Some(labels) = self.label_rules(&prepared, graph).await else {
                return interrupted();
            };
            self.desk.note_label_rules(labels.rules());
            self.desk
                .forget(labels.rules().iter().map(|rule| rule.source.as_str()));
            let labels = if labels.rules().is_empty() {
                labels
            } else {
                labels.with_glossary(self.terms.index(self.pair()))
            };
            bindings.labels = labels;
            self.with_desk(self.wave(&mut prepared, Wave::Names, Some(graph), &bindings))
                .await;
            self.answer_open().await;
            if !self.stopping() {
                self.preparing("graph", None, None);
                tokio::task::yield_now().await;
                let texts = prepared.iter().flat_map(|p| p.source.iter());
                // Rules kept out of prompts (the game's interface strings)
                // still keep generic words from binding as the pack's names.
                let mut known = match self.terms.known(self.pair()) {
                    Some(index) => {
                        let Some(known) = index.known_for_bindings(texts, self.probe("graph"))
                        else {
                            return interrupted();
                        };
                        known
                    }
                    None => HashSet::new(),
                };
                // A term the ledger decided binds as decided, not as named.
                known.extend(self.desk.view().surfaces().cloned());
                let rules = graph
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .bindings_controlled(&known, self.probe("graph"));
                let Some(rules) = rules else {
                    return interrupted();
                };
                let Some(index) = IndexedTerms::new_controlled(rules, self.probe("graph")) else {
                    return interrupted();
                };
                bindings.names = index;
            }
        }
        if !self.stopping() {
            let before = self.requests.load(Ordering::Relaxed);
            self.with_desk(self.wave(&mut prepared, Wave::Main, graph.as_ref(), &bindings))
                .await;
            self.answer_open().await;
            if self.stopping() && self.requests.load(Ordering::Relaxed) == before {
                return interrupted();
            }
        }

        if !self.stopping() {
            self.canonicalize_unchanged(&mut prepared, graph.as_ref());
            if self.stopping() {
                return interrupted();
            }
            self.wave(&mut prepared, Wave::Unchanged, graph.as_ref(), &bindings)
                .await;
            if !self.stopping() {
                self.canonicalize_unchanged(&mut prepared, graph.as_ref());
                if self.stopping() {
                    return interrupted();
                }
            }
        }
        if !self.stopping() {
            self.sweep();
            self.answer_open().await;
        }
        if !self.stopping() {
            self.reconcile(&mut prepared, graph.as_ref(), &bindings)
                .await;
        }
        self.leave_notes(&mut prepared);

        let store = !self.stopping();
        if !store && (self.control.is_cancelled() || self.fresh.load(Ordering::Relaxed) == 0) {
            return interrupted();
        }
        self.preparing("validate", Some(0), Some(rows));
        let mut entries = Vec::new();
        for file in &mut prepared {
            if !self
                .finalize(file, &bindings, store, entries.len(), rows)
                .await
            {
                return interrupted();
            }
            entries.append(&mut file.entries);
        }
        self.preparing("validate", Some(rows), Some(rows));
        self.outcome(entries, file_count, rows, started)
    }

    fn outcome(
        &self,
        entries: Vec<EntryResult>,
        files: usize,
        rows: usize,
        started: Instant,
    ) -> LaneOutcome {
        let stop = if self.control.is_cancelled() {
            Stop::Cancelled
        } else if let Some(pause) = self
            .interruption
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            Stop::Paused(pause)
        } else if self.control.is_paused() {
            Stop::Paused(Pause {
                reason: PauseReason::User,
                resume_at_ms: None,
                detail: String::new(),
            })
        } else {
            Stop::Completed
        };
        if let Stop::Paused(pause) = &stop {
            self.emit(LaneEvent::Paused {
                pause: pause.clone(),
            });
        }
        let mut usage = self.spent;
        usage.add(&self.own_usage());
        let left_out = self.config.options.left_out.lines;
        let mut stats = Stats::of(&entries, files, left_out, usage, started);
        stats.total_entries = rows;
        LaneOutcome {
            stats,
            entries,
            stop,
        }
    }
}

/// A batch's glossary section: saved rules credited by origin, then this
/// run's own bindings and label rules, uncredited as v1 left its bindings.
/// A run's own rules never share a surface with saved ones.
pub(crate) fn glossary_section(saved: Vec<TermRule>, own: Vec<TermRule>) -> String {
    let saved_count = saved.len();
    let mut rules = saved;
    rules.extend(own);
    let index = std::cell::Cell::new(0usize);
    render_terms_with(&rules, |rule| {
        if index.replace(index.get() + 1) < saved_count {
            rule_note(rule)
        } else {
            String::new()
        }
    })
}

fn entry(
    file: &str,
    key: &str,
    source: &str,
    translated: Option<String>,
    status: EntryStatus,
    errors: Vec<String>,
) -> EntryResult {
    EntryResult {
        file: file.to_owned(),
        key: key.to_owned(),
        source_text: source.to_owned(),
        translated_text: translated,
        status,
        errors,
    }
}
