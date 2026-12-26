//! The durable job record: `job.json` says what the job is and where it
//! stands, `checkpoint.jsonl` holds every batch it already paid for (v1's
//! `pipeline/checkpoint.py`, record for record).
//!
//! Each checkpoint record is one `write` plus `fsync`. A crash can tear only
//! the record being written, and replay skips a malformed line, so an
//! interruption of any kind loses at most the batches still in flight.
//!
//! Records, in order: `begin` (a fresh run replaces the file, a resume
//! appends another), `curated` (one chunk of a glossary curation that has
//! not finished: the candidates it sent and the rules it kept), `ledger`
//! (term decisions: curation's version 1, then each answer call's), `plan`
//! (entries needing a translation and how many were settled without the
//! model), `rules` (the label rules the job settled for its language pair,
//! once), `batch` (`[key, source digest, text]` rows of one file; `retried`
//! marks the one-shot unchanged-copy retry), `usage` (one model call's
//! tokens and cost, and whose work it was), `remote`, `remote_id` and
//! `remote_end` (slow mode, [`crate::slow`]: a submission to the provider's
//! batch endpoint journaled before it goes out, the batch id the provider
//! gave it, and how it ended — one without an end may be out and billed; a
//! collected one carries what it cost), `pass`, `read`, `read_end`,
//! `redone`, `settled` and `pass_end` (the review, [`crate::finish`]) and
//! `end` (the run stopped).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use indexmap::IndexMap;
use moru_core::glossary::{LangPair, TermRule, store::RunGlossary};
use moru_core::scanner::Scanner;
use moru_core::world::MapSource;
use moru_llm::Effort;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::budget::{Attempt, Budget, Meter, Role};
use crate::finish::ReviewDepth;
use crate::finish::pass::{Pass, PassRecord};
use crate::prompt::{Rendering, SpeechLevel, TermStyle, style_directives};
use crate::rules::{LabelRule, LabelRules};
use crate::scope::{LeftOut, Scope};
use crate::terms::{Ledger, LedgerEntry};

pub const CHECKPOINT_VERSION: u64 = 1;
/// The shape of a `rules` record; another version is settled again.
pub const LABEL_RULES_VERSION: u64 = 1;
pub const JOB_FILE: &str = "job.json";
pub const CHECKPOINT_FILE: &str = "checkpoint.jsonl";
pub const RESULT_FILE: &str = "result.json";
pub const BUDGET_FILE: &str = "budget.json";

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The digest kept with every checkpointed translation: it detects a
/// changed source string, so short is enough.
pub fn source_digest(source: &str) -> String {
    hex(&Sha256::digest(source.as_bytes()))[..16].to_owned()
}

/// What a checkpoint's translations are valid for: the same pack and the
/// same language pair.
pub fn identity(modpack: &Path, source: &str, target: &str) -> String {
    let resolved = fs::canonicalize(modpack).unwrap_or_else(|_| modpack.to_path_buf());
    let raw = format!(
        "{}\x1f{}\x1f{}",
        resolved.to_string_lossy(),
        source.to_lowercase(),
        target.to_lowercase()
    );
    hex(&Sha256::digest(raw.as_bytes()))[..32].to_owned()
}

// --- job record ---------------------------------------------------------------------

/// `Running` also stands for a run whose process died: its checkpoint
/// resumes like a pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Running,
    Paused,
    Completed,
    Cancelled,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Running => "running",
            JobState::Paused => "paused",
            JobState::Completed => "completed",
            JobState::Cancelled => "cancelled",
        }
    }
}

/// Why a job stopped early but resumably.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// The user asked.
    User,
    /// A plan's or a quota's window is used up: a day's, a month's, a
    /// subscription's five hours. It reopens by itself.
    Quota,
    /// The provider account needs a top-up, or a plan that serves the
    /// model: no time clears it.
    Credit,
    /// The key, the sign-in or the account behind the model was refused:
    /// the person has to put it right.
    AccountRefused,
    /// Throttled with nothing getting through for longer than a per-minute
    /// window lasts.
    RateLimit,
    /// The job's journal could not be written: what was decided stays
    /// unannounced until a resumed run records it.
    Journal,
    /// The next call would pass the job's budget with nothing else out
    /// ([`crate::budget`]). Resuming asks for a new cap.
    Budget,
    /// The provider refused a slow-mode batch as a whole ([`crate::slow`]):
    /// nothing in it ran. The detail is the provider's reason.
    BatchRefused,
    /// A slow-mode batch's fate is unknown: its submission's answer was
    /// lost, or the provider would not report on it. Its hold stays and
    /// nothing in it is sent again until a resumed run finds out, or until
    /// the batch has surely ended (`resume_at_ms`): then its hold counts as
    /// spent and its requests go out again.
    BatchUnknown,
    /// Slow mode could not reach the provider to submit — no connection,
    /// an upload cut short — for longer than a per-minute window lasts.
    Unreachable,
}

impl PauseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            PauseReason::User => "user",
            PauseReason::Quota => "quota",
            PauseReason::Credit => "credit",
            PauseReason::AccountRefused => "account_refused",
            PauseReason::RateLimit => "rate_limit",
            PauseReason::Journal => "journal",
            PauseReason::Budget => "budget",
            PauseReason::BatchRefused => "batch_refused",
            PauseReason::BatchUnknown => "batch_unknown",
            PauseReason::Unreachable => "unreachable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pause {
    pub reason: PauseReason,
    /// When the provider says the limit lifts (Unix ms), if it says.
    pub resume_at_ms: Option<u64>,
    /// The provider's error, for logs.
    #[serde(default)]
    pub detail: String,
}

/// A pause as `job.json` keeps it. An older moru on the same machine reads
/// every job to list them and gives up on a reason it doesn't know, so the
/// file names the nearest one 2.0 has and the exact one beside it.
mod kept_pause {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{Pause, PauseReason};

    #[derive(Serialize, Deserialize)]
    struct Kept {
        reason: PauseReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exact: Option<serde_json::Value>,
        resume_at_ms: Option<u64>,
        #[serde(default)]
        detail: String,
    }

    pub fn serialize<S: Serializer>(pause: &Option<Pause>, out: S) -> Result<S::Ok, S::Error> {
        pause
            .as_ref()
            .map(|pause| {
                let reason = match pause.reason {
                    PauseReason::Credit | PauseReason::AccountRefused => PauseReason::Quota,
                    reason => reason,
                };
                Kept {
                    reason,
                    exact: (reason != pause.reason).then(|| pause.reason.as_str().into()),
                    resume_at_ms: pause.resume_at_ms,
                    detail: pause.detail.clone(),
                }
            })
            .serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Pause>, D::Error> {
        let kept = Option::<Kept>::deserialize(input)?;
        Ok(kept.map(|kept| Pause {
            reason: kept
                .exact
                .and_then(|exact| serde_json::from_value(exact).ok())
                .unwrap_or(kept.reason),
            resume_at_ms: kept.resume_at_ms,
            detail: kept.detail,
        }))
    }
}

impl Pause {
    /// The pause as a streaming run keeps it: a provider's error body is no
    /// part of a public job. Only moru's own code for a sign-in that was
    /// refused stays (`signin-expired`), for the window to word.
    pub(crate) fn without_body(mut self) -> Pause {
        static SIGN_IN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\bsignin-[a-z]+(?:-[a-z]+)*\b").expect("a valid pattern")
        });
        self.detail = Some(self.reason)
            .filter(|reason| *reason == PauseReason::AccountRefused)
            .and_then(|_| SIGN_IN.find(&self.detail))
            .map(|code| code.as_str().to_owned())
            .unwrap_or_default();
        self
    }
}

/// Translation settings are fixed for the life of a job, except how many
/// calls it makes at once: a running job may change that, and the record
/// keeps the last value for resume. Its separate sharing permission may
/// only be withdrawn when the job resumes. A finished job may be given a
/// review it never had, with that review's models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobOptions {
    /// Missing in jobs created before desktop 0.1.3; absence is not consent.
    #[serde(default)]
    pub auto_publish: bool,
    #[serde(default)]
    pub speech_level: SpeechLevel,
    #[serde(default)]
    pub term_style: TermStyle,
    /// Release from the launcher or `--minecraft-version`. Without one the glossary uses the latest release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_version: Option<String>,
    #[serde(default)]
    pub no_tm: bool,
    /// Freeze the selected provider/model's reasoning level on first approval.
    /// Older records keep the model's original request defaults on resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<Effort>,
    #[serde(default)]
    pub compact_short_batches: bool,
    pub batch_size: usize,
    pub max_batch_chars: usize,
    /// Provider calls at once; the limiter shrinks it under overload.
    /// [`JobControl::set_concurrency`] moves it while the job runs.
    pub max_concurrent: usize,
    /// Repair passes for entries the deterministic checks reject.
    pub max_refine: usize,
    /// Name-first wave, name bindings and sibling context.
    pub use_graph: bool,
    /// Curate mined term candidates into the glossary before translating
    /// (v1's `extract_glossary`). Jobs before desktop 0.1.8 never did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub curate_terms: bool,
    /// Raise term questions while translating and let the term model
    /// answer them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub term_questions: bool,
    /// Keep an earlier version's translation of rows whose source text has
    /// not changed ([`crate::previous`]). Jobs before desktop 0.1.8 never did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reuse_previous: bool,
    /// The term model, `provider/model`, when it is not the translation
    /// model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms_model: Option<String>,
    /// The term model's reasoning level, frozen like the translation
    /// model's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms_effort: Option<Effort>,
    /// Where the translation model's calls go when its route fails
    /// ([`crate::model::fallback`]), in order, frozen with the job.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<Fallback>,
    /// The term model's own, when it is not the translation model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms_fallbacks: Vec<Fallback>,
    /// Who reads what is drawn into pictures, `provider/model`, when it is
    /// not the term model, with its reasoning level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pictures_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pictures_effort: Option<Effort>,
    /// Slow mode ([`crate::slow`]): the lane's calls go to the provider's
    /// batch endpoint at the batch price. A route without one translates
    /// as usual.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slow: bool,
    /// What the person left out ([`crate::scope`]), changed between runs;
    /// `None` in jobs from before there was a choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// What the last scan found in it, kept with every run.
    #[serde(default, skip_serializing_if = "LeftOut::is_empty")]
    pub left_out: LeftOut,
    /// The source is a Minecraft map, not a modpack: its translation is a
    /// copy of the map, and moru.gg gets the translated lines alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub map: bool,
    /// The resource pack a person chose for the map, a zip or a folder,
    /// instead of the one it has itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_pack: Option<String>,
    /// How much of the result reviewers read again before the job is done
    /// ([`crate::finish`]). Jobs before desktop 2.1 never did.
    #[serde(default, skip_serializing_if = "ReviewDepth::is_off")]
    pub review: ReviewDepth,
    /// The reviewers' model, `provider/model`, when it is not the
    /// translation model, with its reasoning level and its fallbacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_effort: Option<Effort>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_fallbacks: Vec<Fallback>,
    /// The same for the model that settles what reviewers disagree on, when
    /// it is not the reviewers'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_effort: Option<Effort>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merge_fallbacks: Vec<Fallback>,
    /// The finished translation goes into the instance the job came from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apply: bool,
}

/// A model a job may move to, with the reasoning level it was approved at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fallback {
    /// `provider/model`.
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

impl Default for JobOptions {
    fn default() -> Self {
        JobOptions {
            auto_publish: false,
            speech_level: SpeechLevel::Auto,
            term_style: TermStyle::Auto,
            minecraft_version: None,
            no_tm: false,
            reasoning_effort: None,
            compact_short_batches: false,
            batch_size: moru_core::batching::DEFAULT_BATCH_SIZE,
            max_batch_chars: moru_core::batching::DEFAULT_MAX_BATCH_CHARS,
            max_concurrent: 15,
            max_refine: 2,
            use_graph: true,
            curate_terms: false,
            term_questions: false,
            reuse_previous: false,
            terms_model: None,
            terms_effort: None,
            fallbacks: Vec::new(),
            terms_fallbacks: Vec::new(),
            pictures_model: None,
            pictures_effort: None,
            slow: false,
            scope: None,
            left_out: LeftOut::default(),
            map: false,
            map_pack: None,
            review: ReviewDepth::Off,
            review_model: None,
            review_effort: None,
            review_fallbacks: Vec::new(),
            merge_model: None,
            merge_effort: None,
            merge_fallbacks: Vec::new(),
            apply: false,
        }
    }
}

/// Tokens and money spent by a job's model calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    pub calls: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// US dollars.
    pub cost: f64,
}

impl UsageTotals {
    pub fn add(&mut self, other: &UsageTotals) {
        self.calls += other.calls;
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.cost += other.cost;
    }

    pub fn of_call(usage: &moru_llm::Usage) -> UsageTotals {
        UsageTotals {
            calls: 1,
            input: usage.input,
            output: usage.output,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            cost: usage.cost.total,
        }
    }

    /// What these totals added since `earlier`, a total they grew from.
    pub fn since(&self, earlier: &UsageTotals) -> UsageTotals {
        UsageTotals {
            calls: self.calls.saturating_sub(earlier.calls),
            input: self.input.saturating_sub(earlier.input),
            output: self.output.saturating_sub(earlier.output),
            cache_read: self.cache_read.saturating_sub(earlier.cache_read),
            cache_write: self.cache_write.saturating_sub(earlier.cache_write),
            cost: (self.cost - earlier.cost).max(0.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub modpack: String,
    pub source: String,
    pub target: String,
    /// `provider/model`.
    pub model: String,
    pub options: JobOptions,
    pub state: JobState,
    #[serde(default, with = "kept_pause")]
    pub pause: Option<Pause>,
    /// Every run of the job so far.
    #[serde(default)]
    pub usage: UsageTotals,
    pub created_ms: u64,
    pub updated_ms: u64,
}

impl JobRecord {
    /// The job's map as it is to be read, with the pack that was chosen for it.
    pub fn map_source(&self) -> MapSource<'_> {
        MapSource {
            save: Path::new(&self.modpack),
            pack: self.options.map_pack.as_deref().map(Path::new),
        }
    }

    /// What reads the job's modpack or map again.
    pub fn scanner(&self) -> Scanner {
        Scanner::new(&self.source, &self.target, &[]).with_map_pack(self.map_source().pack)
    }

    /// Who is to read its pictures, `provider/model`.
    pub fn pictures_reader(&self) -> &str {
        let JobOptions {
            pictures_model,
            terms_model,
            ..
        } = &self.options;
        let reader = pictures_model.as_ref().or(terms_model.as_ref());
        reader.unwrap_or(&self.model)
    }

    /// What the person set for every line of it.
    pub fn style(&self) -> String {
        let options = &self.options;
        style_directives(&self.target, options.speech_level, options.term_style)
    }

    /// A run of the job is under way.
    pub(crate) fn begun(&mut self) {
        self.state = JobState::Running;
        self.pause = None;
        self.updated_ms = now_ms();
    }

    /// How a run left the job. One that only tried ([`JobControl::is_trying`])
    /// leaves it paused as it was; just what the provider says anew about the
    /// account counts, and a time that proved wrong goes.
    pub(crate) fn ended(&mut self, state: JobState, pause: Option<Pause>, tried: bool) {
        if !tried {
            self.state = state;
            self.pause = pause;
            self.updated_ms = now_ms();
            return;
        }
        let nothing_new = |pause: &Pause| {
            matches!(
                pause.reason,
                PauseReason::User | PauseReason::RateLimit | PauseReason::Unreachable
            )
        };
        if let Some(news) = pause.filter(|pause| !nothing_new(pause)) {
            self.pause = Some(news);
        } else if let Some(pause) = &mut self.pause {
            pause.resume_at_ms = pause.resume_at_ms.filter(|at| *at > now_ms());
        }
    }
}

/// A job's directory: `<root>/<id>/`.
#[derive(Debug)]
pub struct JobDir {
    pub dir: PathBuf,
    pub record: JobRecord,
    pub checkpoint: Checkpoint,
}

#[derive(Debug)]
pub enum JobError {
    Io(PathBuf, io::Error),
    Corrupt(PathBuf, String),
    /// The job belongs to another pack or language pair.
    Mismatch(String),
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobError::Io(path, error) => write!(f, "{}: {error}", path.display()),
            JobError::Corrupt(path, message) => write!(f, "{}: {message}", path.display()),
            JobError::Mismatch(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for JobError {}

fn safe_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('-');
    if cleaned.is_empty() {
        "job".to_owned()
    } else {
        cleaned.chars().take(120).collect()
    }
}

#[derive(Serialize, Deserialize)]
struct SavedGlossary<V, R> {
    vanilla_version: V,
    rules: R,
}

impl JobDir {
    /// Another handle on the same job: its folder, its journal and a copy of
    /// its record as it is now.
    pub(crate) fn handle(&self) -> JobDir {
        JobDir {
            dir: self.dir.clone(),
            record: self.record.clone(),
            checkpoint: self.checkpoint.clone(),
        }
    }

    /// A new job: a fresh id, `job.json` written, no checkpoint yet.
    pub fn create(root: &Path, mut record: JobRecord) -> Result<JobDir, JobError> {
        if record.id.is_empty() {
            record.id = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
        }
        let dir = root.join(safe_id(&record.id));
        fs::create_dir_all(&dir).map_err(|e| JobError::Io(dir.clone(), e))?;
        let job = JobDir {
            checkpoint: Checkpoint::new(dir.join(CHECKPOINT_FILE)),
            dir,
            record,
        };
        job.save()?;
        Ok(job)
    }

    pub fn open(root: &Path, id: &str) -> Result<JobDir, JobError> {
        let dir = root.join(safe_id(id));
        let path = dir.join(JOB_FILE);
        let text = fs::read_to_string(&path).map_err(|e| JobError::Io(path.clone(), e))?;
        let record: JobRecord = serde_json::from_str(&text)
            .map_err(|e| JobError::Corrupt(path.clone(), e.to_string()))?;
        Ok(JobDir {
            checkpoint: Checkpoint::new(dir.join(CHECKPOINT_FILE)),
            dir,
            record,
        })
    }

    /// Keep a paused job's terminology, even if the user changes their glossary
    /// or Mojang publishes another release before it resumes.
    pub fn load_glossary(&self, pair: &LangPair) -> Result<Option<RunGlossary>, JobError> {
        self.load_glossary_controlled(pair, &|| false)
    }

    pub fn load_glossary_controlled(
        &self,
        pair: &LangPair,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<RunGlossary>, JobError> {
        if stop() {
            return Ok(None);
        }
        let path = self.dir.join("glossary.json");
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(JobError::Io(path, error)),
        };
        let saved: SavedGlossary<Option<String>, Vec<TermRule>> =
            match moru_core::glossary::store::read_document(file, stop) {
                Ok(saved) => saved,
                Err(_) if stop() => return Ok(None),
                Err(e) => return Err(JobError::Corrupt(path, e.to_string())),
            };
        Ok(Some(RunGlossary::new(pair.clone(), saved.rules)))
    }

    /// The label rules the job's runs settled; none before a run did.
    pub fn label_rules(&self) -> Result<LabelRules, JobError> {
        let pair = LangPair::new(&self.record.source, &self.record.target);
        let rules = self
            .checkpoint
            .label_rules(&pair)
            .map_err(|error| JobError::Io(self.checkpoint.path().to_owned(), error))?;
        Ok(LabelRules::new(rules.unwrap_or_default()))
    }

    /// The job's term decisions: what its runs curated and answered, with
    /// its label rules shown among them. Empty before a run decided any.
    pub fn ledger(&self) -> Result<Ledger, JobError> {
        let pair = LangPair::new(&self.record.source, &self.record.target);
        let io = |error| JobError::Io(self.checkpoint.path().to_owned(), error);
        let mut ledger = self.checkpoint.terms(&pair).map_err(io)?.ledger;
        if let Some(rules) = self.checkpoint.label_rules(&pair).map_err(io)? {
            ledger.note_label_rules(&rules);
        }
        Ok(ledger)
    }

    pub fn save_glossary(
        &self,
        rules: &[TermRule],
        vanilla_version: Option<&str>,
    ) -> Result<(), JobError> {
        self.save_glossary_controlled(rules, vanilla_version, &|| false)
            .map(|_| ())
    }

    pub fn save_glossary_controlled(
        &self,
        rules: &[TermRule],
        vanilla_version: Option<&str>,
        stop: &dyn Fn() -> bool,
    ) -> Result<bool, JobError> {
        if stop() {
            return Ok(false);
        }
        let path = self.dir.join("glossary.json");
        let tmp = path.with_extension("tmp");
        let write = || -> io::Result<bool> {
            let file = File::create(&tmp)?;
            let mut out = io::BufWriter::new(GlossaryIo { file, stop });
            serde_json::to_writer(
                &mut out,
                &SavedGlossary {
                    vanilla_version,
                    rules,
                },
            )?;
            out.flush()?;
            out.get_ref().file.sync_all()?;
            drop(out);
            if stop() {
                return Ok(false);
            }
            fs::rename(&tmp, &path)?;
            Ok(true)
        };
        let result = write();
        if !matches!(result, Ok(true)) {
            let _ = fs::remove_file(&tmp);
            if stop() {
                return Ok(false);
            }
        }
        result.map_err(|e| JobError::Io(path, e))
    }

    /// Atomically rewrite `job.json`.
    pub fn save(&self) -> Result<(), JobError> {
        write_record(&self.dir, &self.record)
    }

    pub fn write_result(&self, value: &(impl Serialize + ?Sized)) -> Result<(), JobError> {
        let path = self.dir.join(RESULT_FILE);
        let text = serde_json::to_vec_pretty(value).expect("a result serializes");
        write_atomic(&path, &text).map_err(|e| JobError::Io(path, e))
    }

    /// Keep the cap a paid approval set, or none for a run without one.
    pub fn save_budget(&self, budget: Option<&JobBudget>) -> Result<(), JobError> {
        let path = self.dir.join(BUDGET_FILE);
        let written = match budget {
            Some(budget) => write_atomic(
                &path,
                &serde_json::to_vec(budget).expect("a budget serializes"),
            ),
            None => match fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
        };
        written.map_err(|e| JobError::Io(path, e))
    }

    /// The cap the last paid approval set; none without one or unreadable.
    pub fn budget(&self) -> Option<JobBudget> {
        let bytes = fs::read(self.dir.join(BUDGET_FILE)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// A paid job's cap as its last approval set it and, once the budget paused
/// it, what is left: kept beside the record for the run panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct JobBudget {
    /// US dollars for calls with known prices, earlier runs included.
    pub cap_usd: f64,
    /// The approved run also had an API route whose charges cannot be counted here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub priced_only: bool,
    /// The budget paused the job: resuming needs a new cap.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reached: bool,
    /// Lines still to translate when the budget paused the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_rows: Option<usize>,
    /// What those lines may cost: expected and conservative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_usd: Option<(f64, f64)>,
    /// The largest call the budget refused: the next cap covers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_usd: Option<f64>,
}

/// [`JobDir::save`] for a caller that holds the record and the directory
/// apart, such as a run whose checkpoint the lane is still writing.
pub fn write_record(dir: &Path, record: &JobRecord) -> Result<(), JobError> {
    let path = dir.join(JOB_FILE);
    let text = serde_json::to_string_pretty(record).expect("a job record serializes");
    write_atomic(&path, text.as_bytes()).map_err(|e| JobError::Io(path, e))
}

/// One `usage` record's call.
fn usage_of(record: &Map<String, Value>) -> UsageTotals {
    let count = |name: &str| record.get(name).and_then(Value::as_u64).unwrap_or(0);
    UsageTotals {
        calls: 1,
        input: count("input"),
        output: count("output"),
        cache_read: count("cache_read"),
        cache_write: count("cache_write"),
        cost: record.get("cost").and_then(Value::as_f64).unwrap_or(0.0),
    }
}

/// Replay one `remote`, `remote_id` or `remote_end` record into the
/// submissions still open, counting what a collected one cost once: only
/// the end that closes an open submission counts.
fn remote_line(
    open: &mut Vec<RemoteRecord>,
    usage: &mut UsageTotals,
    mut record: Map<String, Value>,
) {
    match record.remove("t").as_ref().and_then(Value::as_str) {
        Some("remote") => {
            if let Ok(remote) = serde_json::from_value::<RemoteRecord>(Value::Object(record)) {
                open.retain(|out| out.key() != remote.key());
                open.push(remote);
            }
        }
        Some("remote_id") => {
            let Some(key) = record.get("intent").and_then(Value::as_str) else {
                return;
            };
            let Some(remote) = open.iter_mut().find(|out| out.key() == key) else {
                return;
            };
            if let Some(rejected) = record.get("rejected").and_then(Value::as_str) {
                if remote.id.as_deref() == Some(rejected) {
                    remote.id = None;
                    remote.found = false;
                }
                remote.rejected.push(rejected.to_owned());
            } else if let Some(id) = record.get("id").and_then(Value::as_str) {
                remote.id = Some(id.to_owned());
                remote.found = record.get("found").and_then(Value::as_bool) == Some(true);
            }
        }
        Some("remote_end") => {
            let Some(key) = record.get("id").and_then(Value::as_str) else {
                return;
            };
            let Some(index) = open.iter().position(|out| out.key() == key) else {
                return;
            };
            open.remove(index);
            if let Some(spent) = record
                .get("usage")
                .and_then(|spent| serde_json::from_value::<UsageTotals>(spent.clone()).ok())
            {
                usage.add(&spent);
            }
        }
        _ => {}
    }
}

/// Serde runs synchronously. Put cancellation below the buffer so even a
/// multi-megabyte saved glossary yields between chunks, not per JSON byte.
struct GlossaryIo<'a> {
    file: File,
    stop: &'a dyn Fn() -> bool,
}

impl GlossaryIo<'_> {
    fn check(&self) -> io::Result<()> {
        if (self.stop)() {
            Err(io::Error::other("glossary preparation stopped"))
        } else {
            Ok(())
        }
    }
}

impl Write for GlossaryIo<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        self.file.flush()
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

// --- control ----------------------------------------------------------------------

/// Pause and cancel for a running job. Pause closes admission and lets the
/// calls in flight finish and be recorded; cancel drops them. The job's
/// ceiling on calls at once can be moved at any time. The run's budget and
/// meter ride along, so every call it makes is held to one cap and counted
/// once.
#[derive(Debug, Clone, Default)]
pub struct JobControl {
    inner: std::sync::Arc<ControlInner>,
}

#[derive(Debug)]
struct ControlInner {
    flags: AtomicU8,
    cancel: CancellationToken,
    stopped: CancellationToken,
    /// Calls at once asked for during this run; `None` keeps the job's own.
    concurrency: watch::Sender<Option<usize>>,
    /// No cap until a paid approval sets one.
    budget: Mutex<Budget>,
    meter: Meter,
    /// Where a run nobody asked for stands ([`JobControl::unattended`]): one
    /// value, so of getting through and giving way only one can happen.
    attempt: AtomicU8,
    /// The provider let a call of it through.
    through: CancellationToken,
}

impl Default for ControlInner {
    fn default() -> Self {
        let stopped = CancellationToken::new();
        ControlInner {
            flags: AtomicU8::default(),
            cancel: CancellationToken::new(),
            meter: Meter::new(stopped.clone()),
            stopped,
            concurrency: watch::Sender::default(),
            budget: Mutex::default(),
            attempt: AtomicU8::new(JobControl::ASKED_FOR),
            through: CancellationToken::new(),
        }
    }
}

impl JobControl {
    const PAUSE: u8 = 1;
    const CANCEL: u8 = 2;
    const PROVIDER_STOP: u8 = 4;

    const ASKED_FOR: u8 = 0;
    const TRYING: u8 = 1;
    const THROUGH: u8 = 2;
    const GAVE_WAY: u8 = 3;

    pub fn new() -> Self {
        JobControl::default()
    }

    /// The control of a run that goes on by itself. Until a call gets
    /// through ([`JobControl::let_through`]) it only tries: its job stays
    /// paused on disk as it was, and so it is left when nothing does.
    pub fn unattended() -> Self {
        JobControl {
            inner: Arc::new(ControlInner {
                attempt: AtomicU8::new(Self::TRYING),
                ..ControlInner::default()
            }),
        }
    }

    /// An unattended run nothing of which has got through, over or not.
    pub fn is_trying(&self) -> bool {
        matches!(
            self.inner.attempt.load(Ordering::Acquire),
            Self::TRYING | Self::GAVE_WAY
        )
    }

    fn attempted(&self, end: u8) -> bool {
        self.inner
            .attempt
            .compare_exchange(Self::TRYING, end, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// The provider takes calls again: the run is like any other from here,
    /// unless it gave way first.
    pub fn let_through(&self) {
        if self.attempted(Self::THROUGH) {
            self.inner.through.cancel();
        }
    }

    /// The person wants the job, or to run something else: a try stops and
    /// leaves its job as it was. `false` when it got through before that and
    /// is a run like any other, or always was one: only [`JobControl::pause`]
    /// and [`JobControl::cancel`] stop those.
    pub fn give_way(&self) -> bool {
        let gave_way = self.attempted(Self::GAVE_WAY)
            || self.inner.attempt.load(Ordering::Acquire) == Self::GAVE_WAY;
        if gave_way {
            self.cancel();
        }
        gave_way
    }

    pub fn pause(&self) {
        self.inner.flags.fetch_or(Self::PAUSE, Ordering::Release);
        self.inner.stopped.cancel();
    }

    pub fn cancel(&self) {
        self.inner.flags.fetch_or(Self::CANCEL, Ordering::Release);
        self.inner.cancel.cancel();
        self.inner.stopped.cancel();
    }

    pub(crate) fn stop_for_provider(&self) {
        self.inner
            .flags
            .fetch_or(Self::PROVIDER_STOP, Ordering::Release);
        self.inner.stopped.cancel();
    }

    pub fn is_paused(&self) -> bool {
        self.inner.flags.load(Ordering::Acquire) & Self::PAUSE != 0
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.flags.load(Ordering::Acquire) & Self::CANCEL != 0
    }

    pub fn is_stopping(&self) -> bool {
        self.inner.flags.load(Ordering::Acquire) != 0
    }

    /// User closed admission. Unlike `cancelled`, this also wakes preflight
    /// and queued/backoff work for a graceful pause.
    pub fn stopped(&self) -> tokio_util::sync::WaitForCancellationFuture<'_> {
        self.inner.stopped.cancelled()
    }

    pub fn cancelled(&self) -> tokio_util::sync::WaitForCancellationFuture<'_> {
        self.inner.cancel.cancelled()
    }

    /// Returns once [`JobControl::let_through`] was called.
    pub(crate) fn through(&self) -> tokio_util::sync::WaitForCancellationFuture<'_> {
        self.inner.through.cancelled()
    }

    /// Ask the run for another ceiling on provider calls at once. The next
    /// requests follow it, and the job record keeps it for resume.
    pub fn set_concurrency(&self, limit: usize) {
        self.inner.concurrency.send_replace(Some(limit.max(1)));
    }

    /// The ceiling last asked for during this run, if any.
    pub fn concurrency(&self) -> Option<usize> {
        *self.inner.concurrency.borrow()
    }

    /// Sees every [`JobControl::set_concurrency`] after this call.
    pub fn watch_concurrency(&self) -> watch::Receiver<Option<usize>> {
        self.inner.concurrency.subscribe()
    }

    /// The cap a paid approval set and what the job spent before this run;
    /// set before the run's first call.
    pub fn set_budget(&self, budget: Budget) {
        *self.inner.budget.lock().unwrap_or_else(|e| e.into_inner()) = budget;
    }

    pub fn budget(&self) -> Budget {
        self.inner
            .budget
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Counts and journals every provider attempt of this run.
    pub fn meter(&self) -> Meter {
        self.inner.meter.clone()
    }
}

// --- checkpoint ---------------------------------------------------------------------

/// One translation an earlier run already paid for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointEntry {
    pub src_sha: String,
    pub text: String,
    /// The unchanged-copy retry was already spent on this entry.
    pub retried: bool,
}

/// A replayed checkpoint.
#[derive(Debug, Clone, Default)]
pub struct CheckpointState {
    pub header: Map<String, Value>,
    /// `(file, key)` → entry.
    pub entries: HashMap<(String, String), CheckpointEntry>,
    pub usage: UsageTotals,
    /// The last `rules` record.
    pub labels: Option<LabelRecord>,
    /// `curated` and `ledger` records, in journal order.
    pub terms: Vec<TermsLine>,
    /// Slow mode's submissions still open — sent or maybe sent, and not
    /// known to have ended — in journal order.
    pub remote: Vec<RemoteRecord>,
    /// Whether a run of the job ever came to its end.
    pub(crate) completed: bool,
    /// The last reviewing of the job and what came of it so far.
    pub(crate) pass: Option<Pass>,
}

/// What the calls to one model in one role came to over a job's runs.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelUsage {
    /// `provider/model`.
    pub model: Option<String>,
    pub role: Option<Role>,
    pub usage: UsageTotals,
}

/// A `remote` record: calls sent together to a provider's batch endpoint,
/// journaled before they go out ([`crate::slow`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteRecord {
    /// The job's own name for the submission, journaled before it went out
    /// and sent along as its tag. Empty in records from before intents,
    /// which were journaled once the provider had answered.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub intent: String,
    /// The provider's batch id, once the provider confirmed the submission
    /// or a lookup found its batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// `id` came from a lookup, not from the provider's answer to the
    /// submission: a batch whose results hold none of its requests is
    /// someone else's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub found: bool,
    /// Batches a lookup found for it whose results held none of its
    /// requests: never its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<String>,
    pub provider: String,
    /// `provider/model`.
    pub model: String,
    /// The requests it carries, by their digests.
    pub custom_ids: Vec<String>,
    /// What the job's budget holds back for it: the most it can cost. A
    /// resumed run holds it again until the submission ends.
    pub reserved_usd: f64,
    /// Input tokens it may keep queued at the provider, estimated: what a
    /// provider that caps its queue counts against the next submission.
    #[serde(default)]
    pub input_tokens: u64,
    /// When the job decided to send it (Unix ms): its batch cannot be older.
    pub submitted_ms: u64,
    /// The newest batch the provider listed just before it went out: the
    /// batch it made, if any, is listed before that one. `None` when the
    /// provider listed none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The provider's clock at that listing (Unix ms), if it said: its batch
    /// was made soon after, by the provider's clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_ms: Option<u64>,
    /// Its requests went out as `<intent>-<digest>`, so a result is its own
    /// only when its id names it. Builds before that sent the bare digest,
    /// a character longer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub namespaced: bool,
}

impl RemoteRecord {
    /// What its `remote_id` and `remote_end` records name it by.
    pub fn key(&self) -> &str {
        if self.intent.is_empty() {
            self.id.as_deref().unwrap_or_default()
        } else {
            &self.intent
        }
    }
}

/// How a remote submission ended for the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteEnd {
    /// The provider ended it and its results were kept and counted: the
    /// record carries what it cost.
    Collected,
    /// Nothing in it ran: the provider refused it, or has no batch for a
    /// submission whose answer was lost.
    Unsent,
    /// Older journals only: the job cancelled it.
    Cancelled,
    /// The provider would not say what became of it and it has surely
    /// ended: the record counts its whole hold as spent.
    Lost,
}

/// What made a ledger change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerCall {
    /// Curation finished: the ledger's version 1.
    Curation,
    /// One answer call. It counts toward the job's cap even when it decided
    /// nothing.
    Answer,
    /// Questions the person's own glossary settled, with no call.
    Settle,
    /// Names the review settled ([`crate::finish`]).
    Review,
}

/// A `ledger` record: decisions one change made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerRecord {
    pub source: String,
    pub target: String,
    pub call: LedgerCall,
    #[serde(default)]
    pub entries: Vec<LedgerEntry>,
    /// The names a [`LedgerCall::Review`] was asked about, each with the kind
    /// of thing it names, those it left as they were included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<(String, String)>,
}

/// A `curated` record: one finished chunk of a curation still under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuratedRecord {
    pub source: String,
    pub target: String,
    /// The candidates the chunk sent, lowercased.
    #[serde(default)]
    pub terms: Vec<String>,
    /// What the chunk kept; nothing when it gave up.
    #[serde(default)]
    pub entries: Vec<LedgerEntry>,
    /// Of a call that read the settled names over instead, its answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<ReadNames>,
}

/// New names for rows of a table of settled ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadNames {
    /// [`source_digest`] of what the call asked.
    pub asked: String,
    /// By row number.
    pub names: IndexMap<String, Rendering>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermsLine {
    Curated(CuratedRecord),
    Ledger(LedgerRecord),
}

impl TermsLine {
    fn parse(record: Value) -> Option<TermsLine> {
        match record.get("t").and_then(Value::as_str)? {
            "curated" => serde_json::from_value(record).ok().map(TermsLine::Curated),
            "ledger" => serde_json::from_value(record).ok().map(TermsLine::Ledger),
            _ => None,
        }
    }
}

/// The term desk's part of a journal, for one language pair.
#[derive(Debug, Clone, Default)]
pub struct TermsState {
    pub ledger: Ledger,
    /// Curation finished; the ledger holds its version 1.
    pub curated: bool,
    /// The candidates an unfinished curation already sent, lowercased.
    pub sent: HashSet<String>,
    /// What those chunks kept.
    pub kept: Vec<LedgerEntry>,
    /// What an unfinished curation's readings renamed, by what they asked.
    pub read: HashMap<String, IndexMap<String, Rendering>>,
    /// Answer calls the job has made.
    pub answer_calls: usize,
}

impl TermsState {
    pub fn of<'a>(lines: impl IntoIterator<Item = &'a TermsLine>, pair: &LangPair) -> TermsState {
        let ours = |source: &str, target: &str| {
            source.eq_ignore_ascii_case(&pair.source) && target.eq_ignore_ascii_case(&pair.target)
        };
        let mut state = TermsState::default();
        for line in lines {
            match line {
                TermsLine::Curated(record) if ours(&record.source, &record.target) => {
                    if !state.curated {
                        state.sent.extend(record.terms.iter().cloned());
                        state.kept.extend(record.entries.iter().cloned());
                        let read = record.read.iter();
                        state
                            .read
                            .extend(read.map(|read| (read.asked.clone(), read.names.clone())));
                    }
                }
                TermsLine::Ledger(record) if ours(&record.source, &record.target) => {
                    match record.call {
                        LedgerCall::Curation => {
                            state.curated = true;
                            state.sent.clear();
                            state.kept.clear();
                            state.read.clear();
                        }
                        LedgerCall::Answer => state.answer_calls += 1,
                        LedgerCall::Settle | LedgerCall::Review => {}
                    }
                    state.ledger.apply(record.entries.iter().cloned());
                }
                _ => {}
            }
        }
        state
    }
}

/// A `rules` record: the label rules a job settled for its language pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelRecord {
    pub version: u64,
    pub source: String,
    pub target: String,
    pub rules: Vec<LabelRule>,
}

impl LabelRecord {
    /// The rules, when this record holds `pair`'s in the current shape: a
    /// record of another shape or pair decides nothing for this run.
    pub fn rules_for(&self, pair: &LangPair) -> Option<&[LabelRule]> {
        (self.version == LABEL_RULES_VERSION
            && self.source.eq_ignore_ascii_case(&pair.source)
            && self.target.eq_ignore_ascii_case(&pair.target))
        .then_some(self.rules.as_slice())
    }
}

impl CheckpointState {
    pub fn identity(&self) -> Option<&str> {
        self.header.get("identity").and_then(Value::as_str)
    }

    /// The reusable translation of one entry. A recorded entry whose source
    /// digest changed is stale: the pack rewrote the string.
    pub fn matches(&self, file: &str, key: &str, digest: &str) -> Option<&CheckpointEntry> {
        self.entries
            .get(&(file.to_owned(), key.to_owned()))
            .filter(|entry| entry.src_sha == digest)
    }

    /// The label rules an earlier run settled for `pair`.
    pub fn label_rules(&self, pair: &LangPair) -> Option<&[LabelRule]> {
        self.labels.as_ref()?.rules_for(pair)
    }

    /// What earlier runs curated and decided for `pair`.
    pub fn terms(&self, pair: &LangPair) -> TermsState {
        TermsState::of(&self.terms, pair)
    }

    /// What slow mode's open submissions hold back: a resumed run holds it
    /// again, whether or not it fits, until each submission ends.
    pub fn open_hold_usd(&self) -> f64 {
        self.remote.iter().map(|remote| remote.reserved_usd).sum()
    }
}

/// Append-only, fsync'd journal of one job. Clones are handles on the same
/// journal and share its write lock.
#[derive(Debug, Clone)]
pub struct Checkpoint {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
    /// Record kinds a test makes fail to be written.
    #[cfg(test)]
    failing: Arc<Mutex<HashSet<&'static str>>>,
}

impl Checkpoint {
    pub fn new(path: PathBuf) -> Self {
        Checkpoint {
            path,
            lock: Arc::default(),
            #[cfg(test)]
            failing: Arc::default(),
        }
    }

    /// Make writing `kind` records fail, or work again.
    #[cfg(test)]
    pub(crate) fn fail(&self, kind: &'static str, failing: bool) {
        let mut kinds = self.failing.lock().unwrap_or_else(|e| e.into_inner());
        if failing {
            kinds.insert(kind);
        } else {
            kinds.remove(kind);
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file holds any record.
    pub fn exists(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|m| m.len() > 0)
    }

    /// The first `begin` record; `None` for a job no run has begun.
    pub(crate) fn header(&self) -> io::Result<Option<Map<String, Value>>> {
        Ok(self.replay(|| true)?.0.map(|state| state.header))
    }

    fn line(record: Map<String, Value>) -> Vec<u8> {
        let mut full = Map::new();
        full.insert("v".to_owned(), json!(CHECKPOINT_VERSION));
        full.insert("ts".to_owned(), json!(now_ms()));
        full.extend(record);
        let mut text = Value::Object(full).to_string();
        text.push('\n');
        text.into_bytes()
    }

    fn append(&self, record: Map<String, Value>) -> io::Result<()> {
        #[cfg(test)]
        if let Some(kind) = record.get("t").and_then(Value::as_str)
            && self
                .failing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(kind)
        {
            return Err(io::Error::other(format!(
                "{kind} records fail in this test"
            )));
        }
        let mut data = Self::line(record);
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&self.path)?;
        let length = file.seek(SeekFrom::End(0))?;
        if length > 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut last = [0u8];
            file.read_exact(&mut last)?;
            if last[0] != b'\n' {
                // A crash tore the previous append; start a new line so this
                // record is not skipped along with it.
                data.insert(0, b'\n');
            }
        }
        file.write_all(&data)?;
        file.sync_all()
    }

    fn record(kind: &str, fields: Value) -> Map<String, Value> {
        let mut record = Map::new();
        record.insert("t".to_owned(), json!(kind));
        if let Value::Object(fields) = fields {
            record.extend(fields);
        }
        record
    }

    /// Begin a fresh run: atomically replace any earlier checkpoint.
    pub fn start(&self, header: Value) -> io::Result<()> {
        let data = Self::line(Self::record("begin", header));
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_atomic(&self.path, &data)
    }

    /// The job's pack is in another folder now, as `header` says: the journal
    /// belongs to it there.
    pub fn moved(&self, header: Value) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = fs::read(&self.path)?;
        let end = data
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(data.len(), |at| at + 1);
        let mut begin: Map<String, Value> = serde_json::from_slice(&data[..end])?;
        for name in ["identity", "modpack_path"] {
            begin.insert(name.to_owned(), header[name].clone());
        }
        let mut moved = Value::Object(begin).to_string().into_bytes();
        moved.push(b'\n');
        moved.extend_from_slice(&data[end..]);
        write_atomic(&self.path, &moved)
    }

    /// Begin a resumed run, keeping every recorded translation.
    pub fn resume(&self, header: Value) -> io::Result<()> {
        let mut record = Self::record("begin", header);
        record.insert("resumed".to_owned(), json!(true));
        self.append(record)
    }

    pub fn record_plan(&self, total: usize, settled: usize) -> io::Result<()> {
        self.append(Self::record(
            "plan",
            json!({"total": total, "settled": settled}),
        ))
    }

    /// The label rules the job settled, as one record: a torn write leaves
    /// none, and the next run settles them again.
    pub fn record_label_rules(&self, pair: &LangPair, rules: &[LabelRule]) -> io::Result<()> {
        self.append(Self::record(
            "rules",
            json!({
                "version": LABEL_RULES_VERSION,
                "source": pair.source,
                "target": pair.target,
                "rules": rules,
            }),
        ))
    }

    /// The label rules the job settled for `pair`, without replaying every
    /// batch: only `rules` lines are parsed, and the last one wins.
    pub fn label_rules(&self, pair: &LangPair) -> io::Result<Option<Vec<LabelRule>>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut saved: Option<LabelRecord> = None;
        for line in io::BufReader::new(file).split(b'\n') {
            let line = line?;
            // Quotes inside a JSON string are escaped, so batch text cannot
            // forge this marker; a malformed or torn line is skipped.
            if line.windows(11).any(|window| window == br#""t":"rules""#)
                && let Ok(record) = serde_json::from_slice(&line)
            {
                saved = Some(record);
            }
        }
        Ok(saved.and_then(|record| record.rules_for(pair).map(<[_]>::to_vec)))
    }

    /// One finished chunk of a curation that may yet be interrupted: a
    /// resumed curation sends neither its candidates nor pays for them again.
    pub fn record_curated(
        &self,
        pair: &LangPair,
        terms: &[String],
        entries: &[LedgerEntry],
    ) -> io::Result<()> {
        self.append(Self::record(
            "curated",
            json!({
                "source": pair.source,
                "target": pair.target,
                "terms": terms,
                "entries": entries,
            }),
        ))
    }

    /// The answer of a call that read the settled names over, for a curation
    /// that may yet be interrupted.
    pub fn record_names_read(&self, pair: &LangPair, read: &ReadNames) -> io::Result<()> {
        self.append(Self::record(
            "curated",
            json!({ "source": pair.source, "target": pair.target, "read": read }),
        ))
    }

    /// Decisions one change of the ledger made, before anyone is told.
    pub fn record_ledger(
        &self,
        pair: &LangPair,
        call: LedgerCall,
        entries: &[LedgerEntry],
    ) -> io::Result<()> {
        self.append(Self::record(
            "ledger",
            json!({
                "source": pair.source,
                "target": pair.target,
                "call": call,
                "entries": entries,
            }),
        ))
    }

    /// The term desk's records for `pair`, without replaying every batch.
    pub fn terms(&self, pair: &LangPair) -> io::Result<TermsState> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(TermsState::default()),
            Err(e) => return Err(e),
        };
        let mut lines = Vec::new();
        for line in io::BufReader::new(file).split(b'\n') {
            let line = line?;
            // As with `rules`: batch text cannot forge these markers.
            let marked = line.windows(13).any(|window| window == br#""t":"curated""#)
                || line.windows(12).any(|window| window == br#""t":"ledger""#);
            if marked
                && let Ok(record) = serde_json::from_slice(&line)
                && let Some(parsed) = TermsLine::parse(record)
            {
                lines.push(parsed);
            }
        }
        Ok(TermsState::of(&lines, pair))
    }

    /// Names the review settled, and which names it was asked about: one
    /// record, so a name is never asked about twice or decided unasked.
    pub(crate) fn record_names(
        &self,
        pair: &LangPair,
        asked: &[(String, String)],
        entries: &[LedgerEntry],
    ) -> io::Result<()> {
        self.append(Self::record(
            "ledger",
            json!({
                "source": pair.source,
                "target": pair.target,
                "call": LedgerCall::Review,
                "entries": entries,
                "asked": asked,
            }),
        ))
    }

    /// One step of a review.
    pub(crate) fn record_pass(&self, step: &PassRecord<'_>) -> io::Result<()> {
        self.append(Self::record(step.kind(), step.fields()))
    }

    /// One completed batch: `(key, source digest, text)` rows of one file.
    pub fn record_batch(
        &self,
        file: &str,
        rows: &[(String, String, String)],
        retried: bool,
    ) -> io::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let entries: Vec<Value> = rows.iter().map(|(k, d, t)| json!([k, d, t])).collect();
        let mut record = Self::record("batch", json!({"file": file, "entries": entries}));
        if retried {
            record.insert("retried".to_owned(), json!(true));
        }
        self.append(record)
    }

    /// One provider attempt ([`crate::budget::Meter`]): a `usage` record
    /// that also names the model asked and how the attempt ended, so a
    /// failed attempt the provider billed counts like any other.
    pub fn record_attempt(&self, attempt: &Attempt) -> io::Result<()> {
        self.record_attempt_of(attempt, None)
    }

    /// [`Checkpoint::record_attempt`] by the model in `role`.
    pub(crate) fn record_attempt_of(
        &self,
        attempt: &Attempt,
        role: Option<Role>,
    ) -> io::Result<()> {
        let usage = &attempt.usage;
        let mut record = Self::record(
            "usage",
            json!({
                "input": usage.input,
                "output": usage.output,
                "cache_read": usage.cache_read,
                "cache_write": usage.cache_write,
                "cost": usage.cost,
                "model": attempt.model,
                "outcome": attempt.outcome,
            }),
        );
        if let Some(role) = role {
            record.insert("role".to_owned(), json!(role));
        }
        self.append(record)
    }

    /// What the journaled attempts used, by the model each asked and its
    /// role, in the order they first appear; `None` for attempts journaled
    /// before they said. Without replaying every batch. A collected
    /// slow-mode submission's usage rides in its `remote_end` and is not
    /// here.
    pub fn usage_by_model(&self) -> io::Result<Vec<ModelUsage>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut models: Vec<ModelUsage> = Vec::new();
        for line in io::BufReader::new(file).split(b'\n') {
            let line = line?;
            // As with `rules`: batch text cannot forge this marker.
            if line.windows(11).any(|window| window == br#""t":"usage""#)
                && let Ok(Value::Object(record)) = serde_json::from_slice(&line)
                && record.get("t").and_then(Value::as_str) == Some("usage")
            {
                let model = record.get("model").and_then(Value::as_str);
                let role = record
                    .get("role")
                    .and_then(|role| serde_json::from_value(role.clone()).ok());
                let usage = usage_of(&record);
                match models
                    .iter_mut()
                    .find(|spent| spent.model.as_deref() == model && spent.role == role)
                {
                    Some(spent) => spent.usage.add(&usage),
                    None => models.push(ModelUsage {
                        model: model.map(str::to_owned),
                        role,
                        usage,
                    }),
                }
            }
        }
        Ok(models)
    }

    /// A model chain moved on. Replay ignores it: a resumed run starts
    /// from the first model again.
    pub fn record_switch(&self, switch: &crate::model::fallback::ModelSwitch) -> io::Result<()> {
        self.append(Self::record(
            "switch",
            serde_json::to_value(switch).expect("a switch serializes"),
        ))
    }

    /// A submission to the provider's batch endpoint, before it goes out.
    pub fn record_remote(&self, remote: &RemoteRecord) -> io::Result<()> {
        self.append(Self::record(
            "remote",
            serde_json::to_value(remote).expect("a remote batch serializes"),
        ))
    }

    /// The provider's id for the submission named `key`, from its answer to
    /// the submission.
    pub fn record_remote_id(&self, key: &str, id: &str) -> io::Result<()> {
        self.append(Self::record("remote_id", json!({"intent": key, "id": id})))
    }

    /// A lookup found batch `id` for the submission named `key`, whose
    /// answer was lost.
    pub fn record_remote_found(&self, key: &str, id: &str) -> io::Result<()> {
        self.append(Self::record(
            "remote_id",
            json!({"intent": key, "id": id, "found": true}),
        ))
    }

    /// Batch `id`, which a lookup found for the submission named `key`,
    /// holds none of its requests: the submission's batch is unknown again,
    /// and never that one.
    pub fn record_remote_rejected(&self, key: &str, id: &str) -> io::Result<()> {
        self.append(Self::record(
            "remote_id",
            json!({"intent": key, "rejected": id}),
        ))
    }

    /// The submission named `key` ended. A collected one carries what it
    /// cost, so a crash can never count it twice: the record that closes it
    /// is the one that counts it.
    pub fn record_remote_end(
        &self,
        key: &str,
        end: RemoteEnd,
        usage: Option<&UsageTotals>,
    ) -> io::Result<()> {
        let mut record = Self::record("remote_end", json!({"id": key, "end": end}));
        if let Some(usage) = usage {
            record.insert(
                "usage".to_owned(),
                serde_json::to_value(usage).expect("usage serializes"),
            );
        }
        self.append(record)
    }

    /// The remote submissions still open, without replaying every batch:
    /// what a resumed run looks after and a deleted job must cancel.
    pub fn open_remote(&self) -> io::Result<Vec<RemoteRecord>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut open = Vec::new();
        let mut usage = UsageTotals::default();
        for line in io::BufReader::new(file).split(b'\n') {
            let line = line?;
            // As with `rules`: batch text cannot forge these markers.
            if (line.windows(12).any(|window| window == br#""t":"remote""#)
                || line
                    .windows(15)
                    .any(|window| window == br#""t":"remote_id""#)
                || line
                    .windows(16)
                    .any(|window| window == br#""t":"remote_end""#))
                && let Ok(Value::Object(record)) = serde_json::from_slice(&line)
            {
                remote_line(&mut open, &mut usage, record);
            }
        }
        Ok(open)
    }

    /// Where slow mode keeps collected results until a run has used them:
    /// next to the journal.
    pub fn results_dir(&self) -> PathBuf {
        self.path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("remote")
    }

    fn results_path(&self, key: &str) -> io::Result<PathBuf> {
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(io::Error::other(format!("not a submission name: {key:?}")));
        }
        Ok(self.results_dir().join(format!("{key}.jsonl")))
    }

    /// Keep the results of the submission named `key`, synced to disk with
    /// the folder entry, before its `remote_end` is journaled.
    pub fn keep_results(&self, key: &str, raw: &str) -> io::Result<()> {
        let path = self.results_path(key)?;
        let dir = self.results_dir();
        fs::create_dir_all(&dir)?;
        write_atomic(&path, raw.as_bytes())?;
        // The rename is durable only once the folder is.
        #[cfg(unix)]
        File::open(&dir)?.sync_all()?;
        Ok(())
    }

    /// Every kept result file: `(submission name, raw results)`.
    pub fn kept_results(&self) -> io::Result<Vec<(String, String)>> {
        let entries = match fs::read_dir(self.results_dir()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut kept = Vec::new();
        for entry in entries {
            let path = entry?.path();
            let Some(key) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".jsonl"))
            else {
                continue;
            };
            let key = key.to_owned();
            if self.results_path(&key).is_ok() {
                kept.push((key, fs::read_to_string(&path)?));
            }
        }
        kept.sort();
        Ok(kept)
    }

    /// Forget the results of the submission named `key`: every answer in
    /// them was used.
    pub fn drop_results(&self, key: &str) -> io::Result<()> {
        match fs::remove_file(self.results_path(key)?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Forget every kept result: the job completed.
    pub fn drop_all_results(&self) -> io::Result<()> {
        match fs::remove_dir_all(self.results_dir()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Every provider batch id the journal names, open or ended: a lookup
    /// for a lost submission never adopts one of the job's other batches. A
    /// batch found for a submission and then rejected is nobody's again.
    pub fn remote_batch_ids(&self) -> io::Result<Vec<String>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut ids = Vec::new();
        for line in io::BufReader::new(file).split(b'\n') {
            let line = line?;
            // As with `rules`: batch text cannot forge these markers.
            if !(line.windows(12).any(|window| window == br#""t":"remote""#)
                || line
                    .windows(15)
                    .any(|window| window == br#""t":"remote_id""#))
            {
                continue;
            }
            let Ok(Value::Object(record)) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if let Some(rejected) = record.get("rejected").and_then(Value::as_str) {
                ids.retain(|id| id != rejected);
            } else if let Some(id) = record.get("id").and_then(Value::as_str) {
                ids.push(id.to_owned());
            }
        }
        Ok(ids)
    }

    pub fn record_end(
        &self,
        status: &str,
        reason: Option<&str>,
        error: Option<&str>,
    ) -> io::Result<()> {
        self.append(Self::record(
            "end",
            json!({"status": status, "reason": reason, "error": error}),
        ))
    }

    /// Replay the journal; `None` without a `begin` record.
    pub fn load(&self) -> Option<CheckpointState> {
        self.replay(|| false).ok()?.0
    }

    /// Read one journal record at a time. On interruption the immutable
    /// header still identifies this job, but replayed usage is incomplete.
    pub(crate) fn replay(
        &self,
        stop: impl Fn() -> bool,
    ) -> io::Result<(Option<CheckpointState>, bool)> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((None, true)),
            Err(e) => return Err(e),
        };
        let mut input = io::BufReader::new(file);
        let mut line = Vec::new();
        let mut state = CheckpointState::default();
        let mut header = None;
        let complete = 'records: loop {
            if header.is_some() && stop() {
                break false;
            }
            line.clear();
            if input.read_until(b'\n', &mut line)? == 0 {
                break true;
            }
            let Ok(Value::Object(record)) = serde_json::from_slice(&line) else {
                continue;
            };
            match record.get("t").and_then(Value::as_str) {
                Some("begin") => {
                    if header.is_none() {
                        header = Some(record);
                    }
                }
                Some("usage") => state.usage.add(&usage_of(&record)),
                Some("batch") => {
                    let (Some(file), Some(rows)) = (
                        record.get("file").and_then(Value::as_str),
                        record.get("entries").and_then(Value::as_array),
                    ) else {
                        continue;
                    };
                    let retried = record
                        .get("retried")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    for row in rows {
                        if header.is_some() && stop() {
                            break 'records false;
                        }
                        let Some(
                            [
                                Value::String(key),
                                Value::String(digest),
                                Value::String(text),
                            ],
                        ) = row.as_array().map(Vec::as_slice)
                        else {
                            continue;
                        };
                        let slot = (file.to_owned(), key.clone());
                        // The latest record wins, but a spent retry stays
                        // spent while its source is unchanged.
                        let spent = state.entries.get(&slot).is_some_and(|previous| {
                            previous.retried && previous.src_sha == *digest
                        });
                        state.entries.insert(
                            slot,
                            CheckpointEntry {
                                src_sha: digest.clone(),
                                text: text.clone(),
                                retried: retried || spent,
                            },
                        );
                    }
                }
                Some("rules") => {
                    if let Ok(saved) = serde_json::from_value(Value::Object(record)) {
                        state.labels = Some(saved);
                    }
                }
                Some("curated" | "ledger") => {
                    let line = TermsLine::parse(Value::Object(record));
                    if let (Some(pass), Some(TermsLine::Ledger(ledger))) = (&mut state.pass, &line)
                    {
                        pass.asked.extend(ledger.asked.iter().cloned());
                    }
                    state.terms.extend(line);
                }
                Some("pass" | "read" | "read_end" | "redone" | "settled" | "pass_end") => {
                    Pass::replay(&mut state.pass, record);
                }
                Some("end")
                    if record.get("status").and_then(Value::as_str)
                        == Some(JobState::Completed.as_str()) =>
                {
                    state.completed = true;
                    if let Some(pass) = &mut state.pass {
                        pass.run_completed();
                    }
                }
                Some("remote" | "remote_id" | "remote_end") => {
                    remote_line(&mut state.remote, &mut state.usage, record);
                }
                _ => {}
            }
        };
        Ok((
            header.map(|header| {
                state.header = header;
                state
            }),
            complete,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use moru_core::glossary::LangPair;
    use serde_json::json;

    use super::{
        Checkpoint, JobControl, JobOptions, JobRecord, JobState, Pause, PauseReason, UsageTotals,
        source_digest,
    };
    use crate::budget::{Attempt, Outcome};
    use crate::rules::LabelRule;

    #[test]
    fn replays_batches_and_skips_a_torn_line() {
        let dir = tempfile::tempdir().unwrap();
        let checkpoint = Checkpoint::new(dir.path().join("c.jsonl"));
        checkpoint.start(json!({"identity": "x"})).unwrap();
        let digest = source_digest("Diamond");
        checkpoint
            .record_batch(
                "a.json",
                &[("k".into(), digest.clone(), "다이아몬드".into())],
                false,
            )
            .unwrap();
        checkpoint
            .record_attempt(&Attempt {
                model: "anthropic/fixture".into(),
                usage: UsageTotals {
                    calls: 1,
                    input: 10,
                    output: 5,
                    cost: 0.25,
                    ..Default::default()
                },
                outcome: Outcome::Answered,
            })
            .unwrap();
        // A crash mid-append.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(checkpoint.path())
            .unwrap();
        file.write_all(b"{\"t\":\"batch\",\"file\":\"a.js").unwrap();
        checkpoint
            .record_batch(
                "a.json",
                &[("k2".into(), source_digest("Gold"), "금".into())],
                true,
            )
            .unwrap();

        let state = checkpoint.load().unwrap();
        assert_eq!(state.identity(), Some("x"));
        assert_eq!(
            state.matches("a.json", "k", &digest).unwrap().text,
            "다이아몬드"
        );
        assert!(
            state
                .matches("a.json", "k", &source_digest("Emerald"))
                .is_none()
        );
        assert!(
            state
                .matches("a.json", "k2", &source_digest("Gold"))
                .unwrap()
                .retried
        );
        assert_eq!(state.usage.cost, 0.25);
        assert_eq!(state.usage.calls, 1);
    }

    #[test]
    fn a_paused_job_is_listed_by_the_moru_before_this_one_too() {
        // The reasons 2.0 knows; any other takes its whole job list down.
        const KNOWN: [&str; 8] = [
            "user",
            "quota",
            "rate_limit",
            "journal",
            "budget",
            "batch_refused",
            "batch_unknown",
            "unreachable",
        ];
        for reason in [
            PauseReason::User,
            PauseReason::Quota,
            PauseReason::Credit,
            PauseReason::AccountRefused,
            PauseReason::RateLimit,
            PauseReason::Journal,
            PauseReason::Budget,
            PauseReason::BatchRefused,
            PauseReason::BatchUnknown,
            PauseReason::Unreachable,
        ] {
            let record = JobRecord {
                id: "x".into(),
                modpack: "/packs/x".into(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: "test/model".into(),
                options: JobOptions::default(),
                state: JobState::Paused,
                pause: Some(Pause {
                    reason,
                    resume_at_ms: Some(5),
                    detail: "why".into(),
                }),
                usage: UsageTotals::default(),
                created_ms: 1,
                updated_ms: 2,
            };
            let kept = serde_json::to_value(&record).unwrap();
            assert!(
                KNOWN.contains(&kept["pause"]["reason"].as_str().unwrap()),
                "{kept}"
            );
            let read: JobRecord = serde_json::from_value(kept).unwrap();
            assert_eq!(read.pause, record.pause);
        }
        // An unfinished build wrote the exact reason; a later one may name one
        // this build does not know.
        let read = |pause: serde_json::Value| {
            let mut record = json!({
                "id": "x", "modpack": "p", "source": "a", "target": "b", "model": "m/m",
                "options": JobOptions::default(), "state": "paused",
                "created_ms": 1, "updated_ms": 2,
            });
            record["pause"] = pause;
            serde_json::from_value::<JobRecord>(record).unwrap().pause
        };
        let credit = json!({"reason": "credit", "resume_at_ms": null});
        assert_eq!(read(credit).unwrap().reason, PauseReason::Credit);
        let later = json!({"reason": "quota", "exact": "weather", "resume_at_ms": null});
        assert_eq!(read(later).unwrap().reason, PauseReason::Quota);
        assert_eq!(read(json!(null)), None);
    }

    #[test]
    fn a_try_either_gets_through_or_gives_way() {
        let control = JobControl::unattended();
        assert!(control.is_trying());
        assert!(control.give_way() && control.is_cancelled());
        // Its answer came in a moment too late: the job stays as it was.
        control.let_through();
        assert!(control.is_trying());

        let control = JobControl::unattended();
        control.let_through();
        assert!(!control.give_way());
        assert!(!control.is_trying() && !control.is_cancelled());
        // Nobody calls off what somebody asked for.
        assert!(!JobControl::new().give_way());
    }

    #[test]
    fn a_fresh_start_discards_the_old_journal() {
        let dir = tempfile::tempdir().unwrap();
        let checkpoint = Checkpoint::new(dir.path().join("c.jsonl"));
        checkpoint.start(json!({})).unwrap();
        checkpoint
            .record_batch("a", &[("k".into(), "d".into(), "t".into())], false)
            .unwrap();
        checkpoint.start(json!({})).unwrap();
        assert!(checkpoint.load().unwrap().entries.is_empty());
    }

    #[test]
    fn label_rules_replay_for_their_pair_and_a_fresh_start_drops_them() {
        let dir = tempfile::tempdir().unwrap();
        let checkpoint = Checkpoint::new(dir.path().join("c.jsonl"));
        let korean = LangPair::new("en_us", "ko_kr");
        checkpoint.start(json!({})).unwrap();
        assert_eq!(checkpoint.load().unwrap().label_rules(&korean), None);
        let rules = [LabelRule {
            source: "Better Blockz".into(),
            target: "베터 블록즈".into(),
        }];
        checkpoint.record_label_rules(&korean, &rules).unwrap();
        // Batch text that quotes the record's marker is escaped, not a record.
        checkpoint
            .record_batch(
                "a",
                &[("k".into(), "d".into(), r#"{"t":"rules","rules":[]}"#.into())],
                false,
            )
            .unwrap();
        checkpoint.resume(json!({})).unwrap();
        let state = checkpoint.load().unwrap();
        assert_eq!(state.label_rules(&korean), Some(&rules[..]));
        assert_eq!(
            state.label_rules(&LangPair::new("EN_US", "KO_KR")),
            Some(&rules[..])
        );
        assert_eq!(state.label_rules(&LangPair::new("en_us", "ja_jp")), None);
        assert_eq!(
            checkpoint.label_rules(&korean).unwrap(),
            Some(rules.to_vec())
        );
        checkpoint.start(json!({})).unwrap();
        assert_eq!(checkpoint.load().unwrap().label_rules(&korean), None);
        assert_eq!(checkpoint.label_rules(&korean).unwrap(), None);
    }

    #[test]
    fn a_job_whose_pack_moved_keeps_everything_it_paid_for() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Checkpoint::new(dir.path().join("journal.jsonl"));
        let header = |folder: &str| json!({"identity": folder, "modpack_path": folder});
        journal.start(header("/old")).unwrap();
        let row = ("key".to_owned(), source_digest("Text"), "번역".to_owned());
        journal.record_batch("a.json", &[row], false).unwrap();
        journal.moved(header("/new")).unwrap();
        assert_eq!(journal.header().unwrap().unwrap()["identity"], "/new");
        let state = journal.load().unwrap();
        assert!(
            state
                .matches("a.json", "key", &source_digest("Text"))
                .is_some()
        );
    }

    #[test]
    fn a_submission_closes_once_and_counts_what_it_cost_once() {
        use super::{RemoteEnd, RemoteRecord};

        let dir = tempfile::tempdir().unwrap();
        let checkpoint = Checkpoint::new(dir.path().join("c.jsonl"));
        checkpoint.start(json!({"identity": "x"})).unwrap();
        let submission = |intent: &str, id: Option<&str>| RemoteRecord {
            intent: intent.into(),
            id: id.map(str::to_owned),
            found: false,
            rejected: Vec::new(),
            provider: "anthropic".into(),
            model: "anthropic/fixture".into(),
            custom_ids: vec!["c1".into()],
            reserved_usd: 0.25,
            input_tokens: 10,
            submitted_ms: 1,
            after: Some("msgbatch_before".into()),
            listed_ms: Some(2),
            namespaced: true,
        };
        // Journaled before it went out, then its id.
        checkpoint.record_remote(&submission("a1", None)).unwrap();
        checkpoint.record_remote_id("a1", "msgbatch_1").unwrap();
        // A submission from before intents, named by its batch id.
        checkpoint
            .record_remote(&submission("", Some("msgbatch_0")))
            .unwrap();
        // One whose answer was lost.
        checkpoint.record_remote(&submission("a2", None)).unwrap();
        let open = checkpoint.open_remote().unwrap();
        assert_eq!(open.len(), 3);
        assert_eq!(open[0].id.as_deref(), Some("msgbatch_1"));
        assert!(!open[0].found);
        assert_eq!(open[2].id, None);
        assert_eq!(open[2].after.as_deref(), Some("msgbatch_before"));
        let state = checkpoint.load().unwrap();
        assert_eq!(state.remote, open);
        assert!((state.open_hold_usd() - 0.75).abs() < 1e-12);

        // A lookup finds a batch for it that turns out to be someone else's,
        // then another.
        checkpoint.record_remote_found("a2", "msgbatch_x").unwrap();
        assert!(checkpoint.open_remote().unwrap()[2].found);
        checkpoint
            .record_remote_rejected("a2", "msgbatch_x")
            .unwrap();
        let open = checkpoint.open_remote().unwrap();
        assert_eq!((open[2].id.as_deref(), open[2].found), (None, false));
        assert_eq!(open[2].rejected, ["msgbatch_x"]);
        assert_eq!(
            checkpoint.remote_batch_ids().unwrap(),
            ["msgbatch_1", "msgbatch_0"],
            "a rejected batch is nobody's again"
        );
        checkpoint.record_remote_found("a2", "msgbatch_2").unwrap();
        let open = checkpoint.open_remote().unwrap();
        assert_eq!(
            (open[2].id.as_deref(), open[2].found),
            (Some("msgbatch_2"), true)
        );
        assert_eq!(checkpoint.load().unwrap().remote, open);

        let cost = UsageTotals {
            calls: 2,
            input: 100,
            output: 10,
            cost: 0.5,
            ..Default::default()
        };
        checkpoint
            .record_remote_end("a1", RemoteEnd::Collected, Some(&cost))
            .unwrap();
        // An end for what is already closed counts nothing.
        checkpoint
            .record_remote_end("a1", RemoteEnd::Collected, Some(&cost))
            .unwrap();
        checkpoint
            .record_remote_end("msgbatch_0", RemoteEnd::Collected, None)
            .unwrap();
        // Lost for good: its hold counts as spent.
        let held = UsageTotals {
            cost: 0.25,
            ..Default::default()
        };
        checkpoint
            .record_remote_end("a2", RemoteEnd::Lost, Some(&held))
            .unwrap();
        let state = checkpoint.load().unwrap();
        assert!(state.remote.is_empty());
        assert_eq!(state.usage.calls, 2);
        assert!((state.usage.cost - 0.75).abs() < 1e-12);
        assert!(checkpoint.open_remote().unwrap().is_empty());
        assert_eq!(
            checkpoint.remote_batch_ids().unwrap(),
            ["msgbatch_1", "msgbatch_0", "msgbatch_2"]
        );

        // Kept results stay until dropped, by submission name only.
        checkpoint.keep_results("a1", "{}\n").unwrap();
        assert_eq!(
            checkpoint.kept_results().unwrap(),
            [("a1".to_owned(), "{}\n".to_owned())]
        );
        assert!(checkpoint.keep_results("../a1", "{}").is_err());
        checkpoint.drop_results("a1").unwrap();
        assert!(checkpoint.kept_results().unwrap().is_empty());
        checkpoint.keep_results("a2", "{}\n").unwrap();
        checkpoint.drop_all_results().unwrap();
        assert!(!checkpoint.results_dir().exists());
    }
}
