//! The translation lane: prepared files → reuse (existing translations, the
//! previous version's, the checkpoint, the memory) → the job's label rules →
//! rows that are a decided name → a wave for the names others mention →
//! their bindings → the main wave, scene by scene over the whole job →
//! duplicate repair and one more try for copies → the term desk's reconcile
//! → checks → results.
//!
//! A lane is a deterministic executor, not an agent loop: the model only
//! ever sees calls that ask for rows or put them right, and, with term
//! questions on, the term desk's questions code raised. Pause closes
//! admission and lets calls in flight finish and be recorded; a provider
//! account that is out pauses the same way, with the time it says the
//! limit lifts; one that only wants fewer calls at once gets fewer;
//! cancel drops what is in flight.

mod questions;
mod waves;

pub(crate) use waves::{cut, note_of};

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::entry::{EntryAction, TranslationFiller, classify_entry, translation_filler};
use moru_core::glossary::LangPair;
use moru_core::glossary::filter::IndexedTerms;
use moru_core::glossary::one_word::confined;
use moru_core::output::RowRule;
use moru_core::placeholder::{self, ProtectedText};
use moru_core::quality;
use moru_core::scene::Scene;
use moru_core::validator::{IssueType, Severity, Validator};
use moru_core::world;
use moru_llm::StopReason;
use serde::{Deserialize, Serialize};

use crate::brief::Brief;
use crate::budget::{Role, RunModel};
use crate::context::{self, QuestOrder};
use crate::graph::{GraphFile, TranslationGraph};
use crate::job::{
    Checkpoint, CheckpointState, JobControl, JobOptions, Pause, PauseReason, UsageTotals,
    source_digest,
};
use crate::limiter::{AdaptiveLimiter, Permit};
use crate::model::fallback::ModelSwitch;
use crate::model::{BoxFuture, TranslationModel};
use crate::previous::Previous;
use crate::prompt::{self, Ask, Line, Passage, Prompts, Row, Tier};
use crate::review::{FindingCategory, Held};
use crate::rules::{self, Candidate, LabelRules};
use crate::slow::{Drive, Slow, SlowTask};
use crate::sources::{TermSource, TmMemory, covering_rule};
use crate::terms::desk::Desk;
use crate::terms::ledger::LedgerView;
use crate::terms::propose::namespace;
use crate::terms::{TermLog, TermMessage};
use crate::texts::{self, Lines, Texts};
use crate::throttle::{self, Dropped};
use crate::translator::{
    BatchAnswer, CallError, Check, OnKept, Pace, Translator, WorkerEvents, classify,
};
use crate::warmup::{self, Warmup};
use waves::{At, BatchJob, BatchResult, Layout};

/// Every Nth fresh translation becomes an `entry_done` ticker event.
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
    /// Reading a picture; the call's key is how its rows begin.
    Pictures,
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
    /// What everyone who works on the job goes by from here on: written just
    /// now, or by an earlier run of it.
    Brief {
        #[serde(flatten)]
        brief: Brief,
    },
    /// What a thing is called from here on: decided, or decided anew.
    Named {
        /// As the pack spells it.
        source: String,
        target: String,
        /// What it was called so far, if that was another name.
        before: Option<String>,
        /// Why, in a few words of the target language.
        why: Option<String>,
        /// Rows that mention it.
        rows: usize,
    },
    /// A row whose translation passed the checks. A whole run tells them one
    /// after another, the first at once and then at a steady pace; what
    /// comes in faster is left out.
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
    /// Reading what is drawn into pictures: [`crate::pictures`].
    Pictures,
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
    rel: &'a str,
    rule: RowRule,
    /// A text of several lines is one row, under its first one's key.
    source: &'a Entries,
    /// The rows as the file has them.
    rows: &'a Entries,
    lines: Option<&'a Lines>,
    /// Rows of the file with work in them.
    work_total: usize,
    /// Settled output: existing, identity skips, memory hits, then
    /// validated fresh translations.
    finals: IndexMap<String, String>,
    entries: Vec<EntryResult>,
    /// Rows of the file that stay as an earlier run left them.
    kept: Vec<EntryResult>,
    protected: HashMap<String, ProtectedText>,
    /// Keys still waiting for a model outcome, as protected text.
    to_translate: Entries,
    /// Real translations known before the waves, for the graph.
    known: Entries,
    /// Fresh restored translations.
    translated: Entries,
    /// Keys whose one unchanged-copy retry an earlier run already spent.
    retried: HashSet<String>,
    /// Warnings for rows of term questions nobody answered.
    notes: HashMap<String, Vec<String>>,
}

impl<'a> Prepared<'a> {
    fn row<'k>(&self, key: &'k str) -> texts::Row<'k>
    where
        'a: 'k,
    {
        texts::Row {
            file: self.rel,
            rule: self.rule,
            key,
            source: &self.source[key],
            lines: texts::keys(self.lines, key),
        }
    }

    /// How many of the file's rows are done.
    fn done(&self) -> usize {
        let left: usize = match self.lines {
            None => self.to_translate.len(),
            Some(_) => {
                let keys = self.to_translate.keys();
                keys.map(|key| self.row(key).count()).sum()
            }
        };
        self.work_total - left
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// The job's rows as scenes; those of rows it misses are made here.
    scenes: &'a [Scene],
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
            prompts: Prompts::new(tier, &config.pair.source, &config.pair.target).with_style(
                &prompt::style_directives(
                    &config.pair.target,
                    options.speech_level,
                    options.term_style,
                ),
            ),
            scenes: &[],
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

    /// What everyone who translates the job knows of it.
    pub fn with_brief(mut self, brief: Option<&Brief>) -> Self {
        if let Some(brief) = brief {
            self.prompts = self.prompts.with_brief(&brief.text());
        }
        self
    }

    /// The job's rows as scenes ([`context::scenes`]).
    pub fn with_scenes(mut self, scenes: &'a [Scene]) -> Self {
        self.scenes = scenes;
        self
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
        (file, rows): (&'f LaneFile, &'f LaneFile),
        lines: Option<&'f Lines>,
        offset: usize,
        total: usize,
    ) -> Option<Prepared<'f>> {
        let mut prepared = Prepared {
            rel: &file.path,
            rule: RowRule::of(&file.path),
            source: &file.source,
            rows: &rows.source,
            lines,
            work_total: 0,
            finals: IndexMap::new(),
            entries: Vec::new(),
            kept: Vec::new(),
            protected: HashMap::new(),
            to_translate: Entries::new(),
            known: Entries::new(),
            translated: Entries::new(),
            retried: HashSet::new(),
            notes: HashMap::new(),
        };
        // An older translation this file's writer would refuse is no
        // translation: the row goes to the model like a new one.
        let writable = |row: texts::Row<'_>, text: &str| row.refusals(text).is_empty();
        let use_graph = self.config.options.use_graph;
        for start in (0..file.source.len()).step_by(PREP_CHUNK) {
            self.preparing("classify", Some(offset + start), Some(total));
            tokio::task::yield_now().await;
            if self.stopping() {
                return None;
            }
            let rows = &file.source.as_slice()[start..(start + PREP_CHUNK).min(file.source.len())];
            let mut pending = Vec::new();
            for (key, text) in rows {
                let row = prepared.row(key);
                let held = self.held.and_then(|held| {
                    row.whole(|key, source| Some(&held.get(&file.path, key, source)?.text))
                });
                if let (Some(said), Some(held)) = (held, self.held) {
                    // The review was written over these.
                    for (key, source) in row.rows() {
                        if let Some(row) = held.get(&file.path, key, source) {
                            let worked = row.base.status != EntryStatus::Skipped;
                            prepared.work_total += usize::from(worked);
                            prepared.kept.push(row.base.clone());
                        }
                    }
                    if use_graph {
                        prepared.known.insert(key.clone(), said.clone());
                    }
                    prepared.finals.insert(key.clone(), said);
                    continue;
                }
                let output = match classify_entry(
                    &self.pair().target,
                    key,
                    text,
                    file.existing.get(key).map(String::as_str),
                ) {
                    EntryAction::Reuse(existing) => {
                        if use_graph {
                            prepared.known.insert(key.clone(), existing.to_owned());
                        }
                        existing
                    }
                    EntryAction::Literal(existing) => existing.unwrap_or(text),
                    EntryAction::Translate => {
                        prepared.work_total += row.count();
                        let previous = self.previous.and_then(|previous| previous.text(row));
                        if let Some(said) = previous.filter(|said| writable(row, said)) {
                            if use_graph {
                                prepared.known.insert(key.clone(), said.clone());
                            }
                            prepared.finals.insert(key.clone(), said.clone());
                            prepared.entries.push(entry(
                                prepared.rel,
                                key,
                                text,
                                Some(said),
                                EntryStatus::Previous,
                                Vec::new(),
                            ));
                            continue;
                        }
                        let mut retried = false;
                        let journaled = self
                            .resume
                            .filter(|state| !state.entries.is_empty())
                            .and_then(|state| {
                                row.whole(|key, source| {
                                    let digest = source_digest(source);
                                    let hit = state.matches(&file.path, key, &digest)?;
                                    retried |= hit.retried;
                                    Some(placeholder::repair(source, &hit.text))
                                })
                            })
                            // A single row is judged with the fresh ones.
                            .filter(|said| row.count() < 2 || writable(row, said));
                        let Some(said) = journaled else {
                            pending.push((key, text));
                            continue;
                        };
                        prepared.protected.insert(key.clone(), row.shield());
                        if use_graph
                            && translation_filler(&self.pair().target, text, &said).is_none()
                        {
                            prepared.known.insert(key.clone(), said.clone());
                        }
                        prepared.translated.insert(key.clone(), said);
                        if retried {
                            prepared.retried.insert(key.clone());
                        }
                        continue;
                    }
                };
                prepared.finals.insert(key.clone(), output.to_owned());
                prepared.entries.push(entry(
                    prepared.rel,
                    key,
                    text,
                    Some(output.to_owned()),
                    EntryStatus::Skipped,
                    Vec::new(),
                ));
            }
            let mut hits = self.remembered(&pending);
            // An earlier version remembered the lines of a text one by one.
            let several = pending.iter().map(|(key, _)| prepared.row(key));
            let several = several.filter(|row| row.count() > 1 && !hits.contains_key(row.key));
            let line_hits =
                self.remembered(&several.flat_map(texts::Row::rows).collect::<Vec<_>>());
            for (key, text) in pending {
                let row = prepared.row(key);
                let found = hits
                    .swap_remove(key)
                    .or_else(|| row.whole(|key, _| line_hits.get(key)));
                let Some(found) = found
                    .map(|found| placeholder::repaired(text, found))
                    .filter(|found| writable(row, found))
                else {
                    let protected = row.shield();
                    prepared
                        .to_translate
                        .insert(key.clone(), protected.protected.clone());
                    prepared.protected.insert(key.clone(), protected);
                    continue;
                };
                prepared.finals.insert(key.clone(), found.clone());
                if use_graph {
                    prepared.known.insert(key.clone(), found.clone());
                }
                prepared.entries.push(entry(
                    prepared.rel,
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
                file: prepared.rel.to_owned(),
                done: prepared.done(),
                total: prepared.work_total,
            });
        }
        Some(prepared)
    }

    /// What the memory has of `rows` (`key, source`), by key.
    fn remembered<K: AsRef<str>, V: AsRef<str>>(
        &self,
        rows: &[(K, V)],
    ) -> IndexMap<String, String> {
        let Some(memory) = self.memory.filter(|_| !rows.is_empty()) else {
            return IndexMap::new();
        };
        let rows = rows.iter().map(|(key, text)| (key.as_ref(), text.as_ref()));
        memory
            .hits(self.pair(), rows)
            .map_err(|error| moru_core::warn!("translation memory lookup: {error}"))
            .unwrap_or_default()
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
        check: Check<'t>,
        on_call: &'t (dyn Fn(&moru_llm::AssistantMessage) + Send + Sync),
        on_kept: &'t OnKept<'t>,
        slot: &'t dyn Pace,
    ) -> Translator<'t> {
        Translator {
            model: match task {
                Some(task) => task,
                None => self.model.get(),
            },
            model_id: &self.model_id,
            prompts: &self.prompts,
            max_refine: self.config.options.max_refine,
            session: &self.config.session,
            check,
            on_call,
            on_kept,
            // A round has no slots.
            pace: task.is_none().then_some(slot),
        }
    }

    /// One guarded call and its repairs. Output failures split the batch;
    /// transport failures shrink admission and retry the same batch, since
    /// splitting would double the load that caused them. Only a batch whose
    /// own tries are spent is split for them too, so one row a server chokes
    /// on fails alone; a server out of reach pauses the run
    /// ([`throttle::dropped`]).
    fn translate_batch<'b>(
        &'b self,
        job: &'b BatchJob<'b>,
        bindings: &'b Bindings,
        mut first_permit: Option<Permit<'b>>,
        task: Option<SlowTask<'b>>,
    ) -> BoxFuture<'b, BatchResult> {
        // In slow mode the batch counts as working from here: no round goes
        // out before its first call.
        let mut task = task.or_else(|| self.slow_task());
        Box::pin(async move {
            let policy = &self.config.transport;
            let check = |id: &str, now: &IndexMap<String, String>| {
                job.judge(self.pair(), &bindings.labels, id, now)
            };
            let mut passed = self.limiter.passed();
            let (mut tries, mut unavailable) = (0, false);
            loop {
                if self.stopping() {
                    return BatchResult::unsent(job);
                }
                let permit = match (&task, first_permit.take()) {
                    // A round has no slots.
                    (Some(_), _) => None,
                    (None, Some(permit)) => Some(permit),
                    (None, None) => tokio::select! {
                        permit = self.limiter.acquire() => Some(permit),
                        () = self.control.stopped() => return BatchResult::unsent(job),
                    },
                };
                // Paused while waiting for a slot: nothing new starts.
                if self.stopping() {
                    return BatchResult::unsent(job);
                }
                // Warming the provider's cache, the first call goes alone and
                // the rest wait for its answer.
                let _lead = tokio::select! {
                    lead = self.warmup.enter() => lead,
                    () = self.control.stopped() => return BatchResult::unsent(job),
                };
                if self.stopping() {
                    return BatchResult::unsent(job);
                }
                let first = std::sync::OnceLock::new();
                let events = WorkerEvents {
                    file: &job.file,
                    ids: &self.requests,
                    sink: self.events,
                    first: &first,
                };
                let on_call = |message: &moru_llm::AssistantMessage| self.called(message);
                let kept = Mutex::new(BatchResult::default());
                let on_kept = |answers: &[(&str, &str)]| {
                    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                    *kept = self.keep(job, &bindings.labels, answers);
                };
                let slot = Slot {
                    lane: self,
                    permit: Mutex::new(permit),
                };
                let translator = self.translator(task.as_ref(), &check, &on_call, &on_kept, &slot);
                let run =
                    translator.run_observed(&job.ask, job.stage, Some(&events), || self.stopping());
                let result: Result<BatchAnswer, CallError> = tokio::select! {
                    biased;
                    () = self.control.cancelled() => Err(CallError::Aborted),
                    result = run => result,
                };
                drop(slot);
                let kept = kept.into_inner().unwrap_or_else(|e| e.into_inner());
                let (rate_limited, reached) = match result {
                    Ok(answer) => {
                        // Repairs are new requests. If admission closed after
                        // a partial reply, retain usable paid rows and leave
                        // only the unfinished ones for a future run.
                        let unsent = if self.stopping() {
                            answer.failed.keys().cloned().collect()
                        } else {
                            Vec::new()
                        };
                        return BatchResult {
                            translations: answer.translations,
                            failed: answer.failed,
                            retried: answer.retried,
                            journaled: kept.journaled,
                            unsent,
                            request: first.get().copied(),
                        };
                    }
                    // Paused by the call itself ([`Lane::called`]).
                    Err(CallError::Quota(_) | CallError::Aborted) => {
                        return BatchResult::unsent(job);
                    }
                    // It waited for its turn until the run ended.
                    Err(CallError::Transport {
                        rate_limited: true, ..
                    }) if task.is_none() => return BatchResult::unsent(job),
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
                        return BatchResult::unsent(job);
                    }
                };
                // Back off without holding a slot.
                tokio::select! {
                    () = tokio::time::sleep(delay) => {}
                    () = self.control.stopped() => return BatchResult::unsent(job),
                }
                // The repair failed, not the call before it.
                if !kept.translations.is_empty() {
                    let rest = job.rest(&kept);
                    let rest = self.translate_batch(&rest, bindings, None, task).await;
                    return kept.merge(rest);
                }
            }
            let ids: Vec<String> = job.ids().collect();
            if ids.len() == 1 && !unavailable && job.ask.has_context() {
                let alone = job.part(&ids);
                return self.translate_batch(&alone, bindings, None, task).await;
            }
            if ids.len() == 1 {
                return BatchResult::refused(
                    job,
                    if unavailable {
                        "provider unavailable after retries"
                    } else {
                        "no usable model answer"
                    },
                );
            }
            let (left, right) = ids.split_at(ids.len() / 2);
            let (left, right) = (job.part(left), job.part(right));
            // The halves count as working before this batch stops counting.
            let halves = (
                self.translate_batch(&left, bindings, None, None),
                self.translate_batch(&right, bindings, None, None),
            );
            drop(task.take());
            let (left, right) = tokio::join!(halves.0, halves.1);
            left.merge(right)
        })
    }

    // --- rows -----------------------------------------------------------------------

    fn fail(
        &self,
        prepared: &mut Prepared<'_>,
        key: &str,
        source: &str,
        out: Option<String>,
        errors: Vec<String>,
    ) {
        self.emit(LaneEvent::EntryFailed {
            file: prepared.rel.to_owned(),
            key: key.to_owned(),
            errors: errors.clone(),
        });
        prepared.entries.push(entry(
            prepared.rel,
            key,
            source,
            out,
            EntryStatus::Failed,
            errors,
        ));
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
                        .record_translation(file.rel, key, replacement);
                }
            }
        }
    }

    /// Whether nothing in `source` needs a translation.
    fn stays(&self, key: &str, source: &str, bindings: &Bindings) -> bool {
        let ledger = self.desk.view();
        let terms = self.rules_for(&[(key, source)], bindings, &ledger, || false);
        quality::stays(source, &terms.unwrap_or_default())
    }

    /// One more try for answers that are blank or the source again and never
    /// had theirs, such as a resumed run's. Reworded English is reported if
    /// still present, but gets no try of its own.
    async fn retry_unchanged(
        &self,
        prepared: &mut [Prepared<'_>],
        layout: &Layout<'_>,
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
    ) {
        let mut again = HashSet::new();
        let mut stashed: Vec<(usize, String, String)> = Vec::new();
        for (index, file) in prepared.iter_mut().enumerate() {
            let copies: Vec<String> = file
                .translated
                .iter()
                .filter(|(key, text)| {
                    !file.retried.contains(*key)
                        && translation_filler(&self.pair().target, &file.source[*key], text)
                            == Some(TranslationFiller::BlankOrCopied)
                        && !self.stays(key, &file.source[*key], bindings)
                })
                .map(|(key, _)| key.clone())
                .collect();
            if self.stopping() {
                return;
            }
            for key in copies {
                let Some(row) = file.source.get_index_of(&key) else {
                    continue;
                };
                let Some(text) = file.translated.swap_remove(&key) else {
                    continue;
                };
                file.to_translate
                    .insert(key.clone(), file.protected[&key].protected.clone());
                again.insert(At { file: index, row });
                stashed.push((index, key, text));
            }
        }
        if again.is_empty() {
            return;
        }
        self.wave(
            prepared,
            Wave::Unchanged,
            Some(&again),
            layout,
            graph,
            bindings,
        )
        .await;
        // A terminal failure uses up the retry; an unsent key stays eligible.
        // Either way retain the paid first answer rather than losing the row.
        for (index, key, text) in stashed {
            let file = &mut prepared[index];
            if file.translated.contains_key(&key) {
                continue;
            }
            if file.to_translate.swap_remove(&key).is_none()
                && let Some(checkpoint) = self.checkpoint
            {
                let _ = checkpoint.record_batch(file.rel, &file.row(&key).journaled(&text), true);
            }
            file.entries.retain(|entry| entry.key != key);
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
                .map(move |key| (file.rel, key.as_str(), file.source[key].as_str()))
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
        for asked in &batches {
            // The request shows under the file most of its labels come from.
            let mut files: IndexMap<&str, usize> = IndexMap::new();
            for candidate in asked {
                *files.entry(candidate.file.as_str()).or_default() += candidate.count;
            }
            files.sort_by(|_, a, _, b| b.cmp(a));
            let texts: Vec<(&str, &str)> = asked
                .iter()
                .map(|candidate| (candidate.key.as_str(), candidate.head.as_str()))
                .collect();
            let none = Bindings::default();
            let (names, _) = self.names_for(&texts, &none, &self.desk.view())?;
            let mut job = BatchJob::new(None, WorkerStage::Rules);
            job.file = files
                .first()
                .map_or(String::new(), |(file, _)| (*file).to_owned());
            job.ask = Ask {
                names,
                passages: vec![Passage {
                    heading: rules::HEADING.to_owned(),
                    lines: asked
                        .iter()
                        .enumerate()
                        .map(|(index, candidate)| {
                            Line::Row(Row {
                                id: (index + 1).to_string(),
                                key: candidate.key.clone(),
                                note: rules::example(candidate),
                                text: candidate.head.clone(),
                            })
                        })
                        .collect(),
                }],
            };
            jobs.push(job);
        }
        // The limiter admits these like any wave; answers are numbered, so
        // the order they arrive in never changes the rules.
        let none = Bindings::default();
        let results = futures_util::future::join_all(
            jobs.iter()
                .map(|job| self.translate_batch(job, &none, None, None)),
        )
        .await;
        let mut answers: HashMap<&str, String> = HashMap::new();
        for (result, asked) in results.into_iter().zip(&batches) {
            if !result.unsent.is_empty() {
                return None;
            }
            for (index, candidate) in asked.iter().enumerate() {
                let id = (index + 1).to_string();
                if !result.failed.contains_key(&id)
                    && let Some(answer) = result.translations.get(&id)
                {
                    answers.insert(&candidate.head, answer.clone());
                }
            }
        }
        Some(
            open.iter()
                .map(|candidate| {
                    let answer = answers.get(candidate.head.as_str())?;
                    rules::target(answer)
                })
                .collect(),
        )
    }

    // --- finalize -------------------------------------------------------------------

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
        let ledger = self.desk.view();
        let validator = Validator::default();
        // What a map can't take of rows that are fine one by one.
        let sources = file
            .source
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()));
        let conflicts: HashMap<String, String> = world::conflicts(file.rel, sources, |key| {
            file.translated
                .get(key)
                .or_else(|| file.finals.get(key))
                .map(String::as_str)
        })
        .into_iter()
        // A name settled in review keeps its translation; the others give way.
        .filter(|(key, _)| !self.is_held(file.rel, key, &file.source[*key]))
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
            // Lines that are not those of their source are refused below.
            let (sources, translations): (Entries, Entries) = part
                .iter()
                .filter_map(|(key, text)| {
                    let (source, text) = file.row(key).beside(text).ok()?;
                    let (source, text) = (source.into_owned(), text.into_owned());
                    Some(((key.clone(), source), (key.clone(), text)))
                })
                .unzip();
            let reported = validator.validate(&sources, &translations).issues;
            let mut issues: HashMap<&str, Vec<String>> = HashMap::new();
            let mut errors: HashSet<&str> = HashSet::new();
            for issue in &reported {
                // The rules below know the languages.
                if matches!(
                    issue.issue_type,
                    IssueType::Untranslated | IssueType::LengthRatio
                ) {
                    continue;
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
                let mut found = file.row(key).refusals(translated);
                found.extend(conflicts.get(key).cloned());
                let refused = !found.is_empty();
                found.extend(issues.remove(key.as_str()).unwrap_or_default());
                found.extend(bindings.labels.mismatch(key, source, translated));
                found.extend(file.notes.remove(key.as_str()).unwrap_or_default());
                if refused || errors.contains(key.as_str()) {
                    self.emit(LaneEvent::EntryFailed {
                        file: file.rel.to_owned(),
                        key: key.clone(),
                        errors: found.clone(),
                    });
                    rows.push(entry(
                        file.rel,
                        key,
                        source,
                        Some(translated.clone()),
                        EntryStatus::Failed,
                        found,
                    ));
                    continue;
                }
                match translation_filler(&self.pair().target, source, translated) {
                    Some(TranslationFiller::BlankOrCopied) if self.stays(key, source, bindings) => {
                    }
                    Some(TranslationFiller::BlankOrCopied) => {
                        found.push("Translation appears unchanged from source".to_owned());
                    }
                    Some(TranslationFiller::EnglishProse) => {
                        found.push("Translation still appears to be in English".to_owned());
                    }
                    None => {
                        let Some(terms) = self.rules_for(&[(key, source)], bindings, &ledger, stop)
                        else {
                            return false;
                        };
                        for flaw in file.row(key).flaws(self.pair(), translated, &terms) {
                            let flaw = flaw.to_string();
                            if !found.contains(&flaw) {
                                found.push(flaw);
                            }
                        }
                    }
                }
                file.finals.insert(key.clone(), translated.clone());
                let status = if found.is_empty() {
                    EntryStatus::Passed
                } else {
                    EntryStatus::Warning
                };
                rows.push(entry(
                    file.rel,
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
                    valid.map(|(key, t)| (key.as_str(), file.source[key].as_str(), t.as_str())),
                ) {
                    moru_core::warn!("saving translation memory: {error}");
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
                file.rel,
                key,
                source,
                None,
                EntryStatus::Pending,
                Vec::new(),
            ));
        }
        let entries = std::mem::take(&mut file.entries).into_iter();
        let mut entries: Vec<EntryResult> = entries
            .flat_map(|entry| {
                let keys = texts::keys(file.lines, &entry.key);
                texts::into_rows(entry, keys)
            })
            .collect();
        entries.append(&mut file.kept);
        entries.sort_unstable_by_key(|entry| file.rows.get_index_of(&entry.key));
        file.entries = entries;
        !stop()
    }

    // --- run ------------------------------------------------------------------------

    pub async fn run(&self, files: &[LaneFile]) -> LaneOutcome {
        let texts = Texts::of(files, &self.pair().target, |file, key, source| {
            self.is_held(file, key, source)
        });
        self.run_texts(&texts).await
    }

    pub(crate) async fn run_texts(&self, texts: &Texts<'_>) -> LaneOutcome {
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
            outcome = self.run_calls(texts) => outcome,
            () = shown => unreachable!("a pending future never resolves"),
        }
    }

    async fn run_calls(&self, texts: &Texts<'_>) -> LaneOutcome {
        let Some(slow) = &self.slow else {
            return self.run_waves(texts).await;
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
            let outcome = self.run_waves(texts).await;
            slow.finish();
            outcome
        };
        tokio::join!(waves, slow.drive(&drive)).0
    }

    async fn run_waves(&self, texts: &Texts<'_>) -> LaneOutcome {
        let started = Instant::now();
        let files = || {
            let files = texts.files.iter().zip(texts.rows);
            files.filter(|(file, _)| !file.source.is_empty())
        };
        let file_count = files().count();
        let rows = files().map(|(_, file)| file.source.len()).sum();
        // Without a fully classified input there is no new review snapshot.
        // The durable journal, not made-up pending rows, drives the next run.
        let interrupted = || self.outcome(Vec::new(), file_count, rows, started);
        let mut prepared = Vec::with_capacity(file_count);
        let mut offset = 0;
        for file in files() {
            let lines = texts.lines(&file.0.path);
            let Some(ready) = self.prepare(file, lines, offset, rows).await else {
                return interrupted();
            };
            offset += file.1.source.len();
            prepared.push(ready);
        }
        self.preparing("classify", Some(rows), Some(rows));
        if self.stopping() {
            return interrupted();
        }

        let total: usize = prepared.iter().map(|p| p.work_total).sum();
        let settled: usize = prepared.iter().map(Prepared::done).sum();
        if let Some(checkpoint) = self.checkpoint {
            let _ = checkpoint.record_plan(total, settled);
        }
        self.emit(LaneEvent::Plan { total, settled });

        let graph = if total > 0 && self.config.options.use_graph {
            self.preparing("graph", None, None);
            tokio::task::yield_now().await;
            let input = prepared.iter().map(|p| GraphFile {
                file: p.rel,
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
        let scenes = context::scenes(&texts.files, self.scenes, &QuestOrder::default());
        let layout = Layout::of(&prepared, &scenes);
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
            if !self
                .fill_decided(&mut prepared, Some(graph), &bindings)
                .await
            {
                return interrupted();
            }
            self.with_desk(self.wave(
                &mut prepared,
                Wave::Names,
                None,
                &layout,
                Some(graph),
                &bindings,
            ))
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
                // A map is one work, and a name in it holds in all of it.
                let map = self.config.options.map;
                let home = |file: &str| match namespace(file) {
                    Some(namespace) if !map => namespace.to_owned(),
                    _ => String::new(),
                };
                let names: Option<Vec<_>> = graph
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .bindings_controlled(&known, self.probe("graph"))
                    .map(|names| {
                        let homes = |files: Vec<&str>| files.into_iter().map(home).collect();
                        let names = names.into_iter();
                        names.map(|(rule, files)| (rule, homes(files))).collect()
                    });
                let texts = prepared.iter().flat_map(|p| {
                    let user = namespace(p.rel).unwrap_or(p.rel);
                    p.source.values().map(move |text| (user, text.as_str()))
                });
                let rules = names.and_then(|names| confined(names, texts, self.probe("graph")));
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
            self.with_desk(self.wave(
                &mut prepared,
                Wave::Main,
                None,
                &layout,
                graph.as_ref(),
                &bindings,
            ))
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
            self.retry_unchanged(&mut prepared, &layout, graph.as_ref(), &bindings)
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
            self.reconcile(&mut prepared, &layout, graph.as_ref(), &bindings)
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
