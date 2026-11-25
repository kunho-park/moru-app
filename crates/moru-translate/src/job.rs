//! The durable job record: `job.json` says what the job is and where it
//! stands, `checkpoint.jsonl` holds every batch it already paid for (v1's
//! `pipeline/checkpoint.py`, record for record).
//!
//! Each checkpoint record is one `write` plus `fsync`. A crash can tear only
//! the record being written, and replay skips a malformed line, so an
//! interruption of any kind loses at most the batches still in flight.
//!
//! Records, in order: `begin` (a fresh run replaces the file, a resume
//! appends another), `plan` (entries needing a translation and how many were
//! settled without the model), `batch` (`[key, source digest, text]` rows of
//! one file; `retried` marks the one-shot unchanged-copy retry), `usage` (one
//! model call's tokens and cost) and `end` (the run stopped).

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use moru_core::glossary::{LangPair, TermRule, store::RunGlossary};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::prompt::{SpeechLevel, TermStyle};

pub const CHECKPOINT_VERSION: u64 = 1;
pub const JOB_FILE: &str = "job.json";
pub const CHECKPOINT_FILE: &str = "checkpoint.jsonl";
pub const RESULT_FILE: &str = "result.json";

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
    /// The provider account is out of capacity: credit, a daily quota, a
    /// subscription window.
    Quota,
    /// Throttled with nothing getting through for longer than a per-minute
    /// window lasts.
    RateLimit,
}

impl PauseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            PauseReason::User => "user",
            PauseReason::Quota => "quota",
            PauseReason::RateLimit => "rate_limit",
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

/// The knobs of a job; fixed for its life, so a resume translates the rest
/// the way the start translated the first part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobOptions {
    #[serde(default)]
    pub speech_level: SpeechLevel,
    #[serde(default)]
    pub term_style: TermStyle,
    /// Release from the launcher or `--minecraft-version`. Without one the glossary uses the latest release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_version: Option<String>,
    #[serde(default)]
    pub no_tm: bool,
    pub batch_size: usize,
    pub max_batch_chars: usize,
    /// Provider calls at once; the limiter shrinks it under overload.
    pub max_concurrent: usize,
    /// Repair passes for entries the deterministic checks reject.
    pub max_refine: usize,
    /// Name-first wave, name bindings and sibling context.
    pub use_graph: bool,
}

impl Default for JobOptions {
    fn default() -> Self {
        JobOptions {
            speech_level: SpeechLevel::Auto,
            term_style: TermStyle::Auto,
            minecraft_version: None,
            no_tm: false,
            batch_size: moru_core::batching::DEFAULT_BATCH_SIZE,
            max_batch_chars: moru_core::batching::DEFAULT_MAX_BATCH_CHARS,
            max_concurrent: 15,
            max_refine: 2,
            use_graph: true,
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
    #[serde(default)]
    pub pause: Option<Pause>,
    /// Every run of the job so far.
    #[serde(default)]
    pub usage: UsageTotals,
    pub created_ms: u64,
    pub updated_ms: u64,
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
        let path = self.dir.join("glossary.json");
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(JobError::Io(path, error)),
        };
        let saved: SavedGlossary<Option<String>, Vec<TermRule>> =
            serde_json::from_reader(io::BufReader::new(file))
                .map_err(|e| JobError::Corrupt(path, e.to_string()))?;
        Ok(Some(RunGlossary::new(pair.clone(), saved.rules)))
    }

    pub fn save_glossary(
        &self,
        rules: &[TermRule],
        vanilla_version: Option<&str>,
    ) -> Result<(), JobError> {
        let path = self.dir.join("glossary.json");
        let bytes = serde_json::to_vec(&SavedGlossary {
            vanilla_version,
            rules,
        })
        .expect("term rules serialize");
        write_atomic(&path, &bytes).map_err(|e| JobError::Io(path, e))
    }

    /// Atomically rewrite `job.json`.
    pub fn save(&self) -> Result<(), JobError> {
        let path = self.dir.join(JOB_FILE);
        let text = serde_json::to_string_pretty(&self.record).expect("a job record serializes");
        write_atomic(&path, text.as_bytes()).map_err(|e| JobError::Io(path, e))
    }

    pub fn write_result(&self, value: &Value) -> Result<(), JobError> {
        let path = self.dir.join(RESULT_FILE);
        let text = serde_json::to_string_pretty(value).expect("a result serializes");
        write_atomic(&path, text.as_bytes()).map_err(|e| JobError::Io(path, e))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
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
/// calls in flight finish and be recorded; cancel drops them.
#[derive(Debug, Clone, Default)]
pub struct JobControl {
    inner: std::sync::Arc<ControlInner>,
}

#[derive(Debug, Default)]
struct ControlInner {
    paused: AtomicBool,
    cancel: CancellationToken,
}

impl JobControl {
    pub fn new() -> Self {
        JobControl::default()
    }

    pub fn pause(&self) {
        self.inner.paused.store(true, Ordering::SeqCst);
    }

    pub fn cancel(&self) {
        self.inner.cancel.cancel();
    }

    pub fn is_paused(&self) -> bool {
        self.inner.paused.load(Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancel.is_cancelled()
    }

    pub fn cancelled(&self) -> tokio_util::sync::WaitForCancellationFuture<'_> {
        self.inner.cancel.cancelled()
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
}

/// Append-only, fsync'd journal of one job.
#[derive(Debug)]
pub struct Checkpoint {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Checkpoint {
    pub fn new(path: PathBuf) -> Self {
        Checkpoint {
            path,
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file holds any record.
    pub fn exists(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|m| m.len() > 0)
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

    pub fn record_usage(&self, usage: &UsageTotals) -> io::Result<()> {
        self.append(Self::record(
            "usage",
            json!({
                "input": usage.input,
                "output": usage.output,
                "cache_read": usage.cache_read,
                "cache_write": usage.cache_write,
                "cost": usage.cost,
            }),
        ))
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

    /// Records in file order; a torn or malformed line is skipped.
    fn records(&self) -> Vec<Map<String, Value>> {
        let Ok(bytes) = fs::read(&self.path) else {
            return Vec::new();
        };
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| match serde_json::from_str::<Value>(line) {
                Ok(Value::Object(record)) if record.get("t").is_some_and(Value::is_string) => {
                    Some(record)
                }
                _ => None,
            })
            .collect()
    }

    /// Replay the journal; `None` without a `begin` record.
    pub fn load(&self) -> Option<CheckpointState> {
        let mut state = CheckpointState::default();
        let mut header = None;
        for record in self.records() {
            match record["t"].as_str() {
                Some("begin") => {
                    if header.is_none() {
                        header = Some(record);
                    }
                }
                Some("usage") => {
                    let count = |name: &str| record.get(name).and_then(Value::as_u64).unwrap_or(0);
                    state.usage.add(&UsageTotals {
                        calls: 1,
                        input: count("input"),
                        output: count("output"),
                        cache_read: count("cache_read"),
                        cache_write: count("cache_write"),
                        cost: record.get("cost").and_then(Value::as_f64).unwrap_or(0.0),
                    });
                }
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
                _ => {}
            }
        }
        state.header = header?;
        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::json;

    use super::{Checkpoint, UsageTotals, source_digest};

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
            .record_usage(&UsageTotals {
                calls: 1,
                input: 10,
                output: 5,
                cost: 0.25,
                ..Default::default()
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
}
