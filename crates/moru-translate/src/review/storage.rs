use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use moru_core::lines;
use moru_core::output::RowRule;
use moru_core::placeholder;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::job::{JOB_FILE, JobDir, JobError, JobRecord, RESULT_FILE, source_digest};
use crate::lane::{EntryResult, EntryStatus};
use crate::texts::Row;

use super::{FindingCategory, ReviewBatch, ReviewError, ReviewedBy, RowId, validate};

const REVIEW_FILE: &str = "review.json";
const REVIEW_VERSION: u32 = 1;

/// What a job says that somebody else is working on.
pub const IN_USE: &str = "the job is in use; wait for the translation or review action to finish";
/// Reading a job and saving a line of it take a moment, which is waited out. A
/// run takes longer.
const PATIENCE: Duration = Duration::from_secs(3);

/// To change the job: nobody else reads or changes it meanwhile.
pub(crate) fn lock_job(job: &JobDir) -> Result<File, JobError> {
    hold(job, File::try_lock)
}

/// To read the job: others may read it too, and nobody changes it.
pub(crate) fn read_job(job: &JobDir) -> Result<File, JobError> {
    hold(job, File::try_lock_shared)
}

// Keep the lock file at a stable path; closing the handle, including on
// process exit, releases the OS lock. Never replace or unlink the lock file.
fn hold(job: &JobDir, take: impl Fn(&File) -> Result<(), TryLockError>) -> Result<File, JobError> {
    let path = job.dir.join("review.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| JobError::Io(path.clone(), error))?;
    let asked = Instant::now();
    loop {
        match take(&file) {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if asked.elapsed() < PATIENCE => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(TryLockError::WouldBlock) => {
                let error = io::Error::new(io::ErrorKind::WouldBlock, IN_USE);
                return Err(JobError::Io(path, error));
            }
            Err(TryLockError::Error(error)) => return Err(JobError::Io(path, error)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct JobStamp {
    id: String,
    created_ms: u64,
    modpack: String,
    source: String,
    target: String,
    model: String,
}

impl JobStamp {
    pub(super) fn of(record: &JobRecord) -> Self {
        Self {
            id: record.id.clone(),
            created_ms: record.created_ms,
            modpack: record.modpack.clone(),
            source: record.source.clone(),
            target: record.target.clone(),
            model: record.model.clone(),
        }
    }

    pub(super) fn matches(&self, record: &JobRecord) -> bool {
        self.id == record.id
            && self.created_ms == record.created_ms
            && self.modpack == record.modpack
            && self.source == record.source
            && self.target == record.target
            && self.model == record.model
    }
}

fn read<T: DeserializeOwned>(file: File, path: &Path) -> Result<T, JobError> {
    serde_json::from_reader(BufReader::new(file))
        .map_err(|error| JobError::Corrupt(path.to_owned(), error.to_string()))
}

pub(super) fn load_record(job: &JobDir) -> Result<JobRecord, JobError> {
    let path = job.dir.join(JOB_FILE);
    let file = File::open(&path).map_err(|error| JobError::Io(path.clone(), error))?;
    let record = read(file, &path)?;
    if !JobStamp::of(&job.record).matches(&record) {
        return Err(JobError::Mismatch(format!(
            "job {} was replaced; reopen it before reviewing",
            job.record.id
        )));
    }
    Ok(record)
}

#[derive(Deserialize)]
struct ResultFile {
    job: String,
    entries: Vec<EntryResult>,
}

pub(crate) type BaseFiles = IndexMap<String, IndexMap<String, BaseRow>>;

pub(crate) struct BaseRow {
    pub source: String,
    pub translated: Option<String>,
    pub status: EntryStatus,
    pub errors: Vec<String>,
    /// What the writer of the row's file takes.
    pub rule: RowRule,
    /// The text it is a line of, when that is several rows.
    pub text: Option<Arc<BaseText>>,
}

/// A text that its file has in several rows ([`moru_core::lines`]), as the
/// run left it.
pub(crate) struct BaseText {
    /// The keys of its lines.
    pub lines: Vec<String>,
    /// Another one as soon as a line has another source or translation.
    digest: String,
}

/// Tell the lines of each text in the file at `path` of it. One of which only
/// some lines are the pack's own was translated row by row.
fn join_lines(path: &str, rows: &mut IndexMap<String, BaseRow>) {
    let entries = rows
        .iter()
        .map(|(key, row)| (key.as_str(), row.source.as_str()));
    for text in lines::texts(path, entries) {
        let lines = || text.iter().filter_map(|&at| rows.get_index(at));
        let own = lines().filter(|(_, row)| row.status == EntryStatus::Skipped);
        if ![0, text.len()].contains(&own.count()) {
            continue;
        }
        let mut whole = String::new();
        for (_, row) in lines() {
            let translated = row.translated.as_deref().unwrap_or_default();
            whole.extend([row.source.as_str(), "\u{1f}", translated, "\u{1e}"]);
        }
        let whole = Arc::new(BaseText {
            lines: lines().map(|(key, _)| key.clone()).collect(),
            digest: source_digest(&whole),
        });
        for at in text {
            rows[at].text = Some(Arc::clone(&whole));
        }
    }
}

impl BaseRow {
    /// The row by itself.
    pub fn row<'r>(&'r self, file: &'r str, key: &'r str) -> Row<'r> {
        Row {
            file,
            rule: self.rule,
            key,
            source: &self.source,
            lines: &[],
        }
    }

    pub fn id(&self, file: &str, key: &str) -> RowId {
        RowId {
            file: file.to_owned(),
            key: key.to_owned(),
            source_digest: source_digest(&self.source),
        }
    }

    pub fn matches_source(&self, id: &RowId) -> bool {
        source_digest(&self.source) == id.source_digest
    }
}

pub(crate) struct Snapshot {
    pub record: JobRecord,
    pub files: BaseFiles,
    pub journal: Journal,
}

impl Snapshot {
    // Call while the job is held so the result and job metadata are coherent.
    pub fn load(job: &JobDir) -> Result<Self, ReviewError> {
        Self::load_with(job, false)
    }

    /// What review reads. A job stopped before its first row has no result
    /// yet, so nothing to review.
    pub fn load_reviewable(job: &JobDir) -> Result<Self, ReviewError> {
        Self::load_with(job, true)
    }

    fn load_with(job: &JobDir, missing_is_empty: bool) -> Result<Self, ReviewError> {
        let record = load_record(job)?;
        let path = job.dir.join(RESULT_FILE);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if missing_is_empty && error.kind() == io::ErrorKind::NotFound => {
                let journal = Journal::load(job, &record)?;
                return Ok(Self {
                    record,
                    files: BaseFiles::new(),
                    journal,
                });
            }
            Err(error) => return Err(JobError::Io(path, error).into()),
        };
        let raw: ResultFile = read(file, &path)?;
        if raw.job != record.id {
            return Err(JobError::Corrupt(path, "result belongs to another job".to_owned()).into());
        }

        let mut files = BaseFiles::new();
        // A result lists its rows file by file.
        let mut last: Option<(String, RowRule)> = None;
        for entry in raw.entries {
            let rule = match &last {
                Some((file, rule)) if *file == entry.file => *rule,
                _ => {
                    let rule = RowRule::of(&entry.file);
                    last = Some((entry.file.clone(), rule));
                    rule
                }
            };
            let keys = files.entry(entry.file).or_default();
            let row = BaseRow {
                source: entry.source_text,
                translated: entry.translated_text,
                status: entry.status,
                errors: entry.errors,
                rule,
                text: None,
            };
            if keys.insert(entry.key, row).is_some() {
                return Err(JobError::Corrupt(path, "duplicate result file/key".to_owned()).into());
            }
        }
        // What was left out since the run is not part of the job any more.
        files.retain(|file, _| !record.options.leaves_out(file));
        for (file, rows) in &mut files {
            join_lines(file, rows);
        }
        let journal = Journal::load(job, &record)?;
        Ok(Self {
            record,
            files,
            journal,
        })
    }
}

/// The rows review settled, a person's and the job's reviewers', as the last
/// run left them. A later run keeps them so: it neither pays for them again
/// nor changes the result the review was written over.
#[derive(Debug, Default)]
pub struct Held(HashMap<String, HashMap<String, HeldRow>>);

#[derive(Debug)]
pub(crate) struct HeldRow {
    pub base: EntryResult,
    /// The text review gave it.
    pub text: String,
}

/// A row with a text of its own to keep.
fn held_row(state: &State<'_>, file: &str, key: &str, row: &BaseRow) -> Option<HeldRow> {
    let current = state.current(file, key, row);
    if current.edit.is_none() {
        current.delivered()?;
    }
    Some(HeldRow {
        base: EntryResult {
            file: file.to_owned(),
            key: key.to_owned(),
            source_text: row.source.clone(),
            translated_text: row.translated.clone(),
            status: row.status,
            errors: row.errors.clone(),
        },
        text: current.translated?.into_owned(),
    })
}

impl Held {
    pub(super) fn load(job: &JobDir) -> Result<Self, ReviewError> {
        let mut held = Held::default();
        if Journal::revision(job)? == 0 {
            return Ok(held);
        }
        let Snapshot { files, journal, .. } = Snapshot::load_reviewable(job)?;
        let state = journal.replay()?;
        for (&file, keys) in &state.files {
            let Some(rows) = files.get(file) else {
                continue;
            };
            for (&key, history) in keys {
                let Some(row) = rows.get(key).filter(|row| history.standing(row).is_some()) else {
                    continue;
                };
                // The other lines of its text stay with it.
                let lines = row.text.as_deref().map_or(&[][..], |text| &text.lines);
                let whole = lines
                    .iter()
                    .map(|key| held_row(&state, file, key, &rows[key]));
                let whole: Option<Vec<_>> = whole.collect();
                let own = || held_row(&state, file, key, row).into_iter().collect();
                let whole = whole.filter(|lines| !lines.is_empty()).unwrap_or_else(own);
                let held = held.0.entry(file.to_owned()).or_default();
                held.extend(whole.into_iter().map(|row| (row.base.key.clone(), row)));
            }
        }
        Ok(held)
    }

    pub(crate) fn get(&self, file: &str, key: &str, source: &str) -> Option<&HeldRow> {
        self.0
            .get(file)?
            .get(key)
            .filter(|row| row.base.source_text == source)
    }

    /// Whether a run keeps the row whose source text is `source`.
    pub fn contains(&self, file: &str, key: &str, source: &str) -> bool {
        self.get(file, key, source).is_some()
    }
}

/// The part of a lane row that can change even when its source does not:
/// e.g. resuming a job can turn a pending row into a different translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Baseline {
    status: EntryStatus,
    text_digest: Option<String>,
}

impl Baseline {
    pub fn of(row: &BaseRow) -> Self {
        let line = || row.translated.as_deref().map(source_digest);
        Self {
            status: row.status,
            text_digest: row
                .text
                .as_ref()
                .map(|text| text.digest.clone())
                .or_else(line),
        }
    }

    pub fn matches(&self, row: &BaseRow) -> bool {
        let of_text = |text: &Arc<BaseText>| self.text_digest.as_ref() == Some(&text.digest);
        self.status == row.status
            && (row.text.as_ref().is_some_and(of_text)
                // A line from before its text was one, or a row of its own.
                || self.text_digest == row.translated.as_deref().map(source_digest))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Edit {
    pub id: RowId,
    pub baseline: Baseline,
    pub text: String,
    pub warnings: Vec<String>,
    /// Why the job's reviewers changed it; a person says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<FindingCategory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The job's own reviewers, as the maker of a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Reviewers {
    /// `provider/model`.
    pub model: String,
    /// The reviewing it came from, which so commits once.
    pub pass: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Event {
    Commit {
        edits: Vec<Edit>,
        /// `None`: a person.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<Reviewers>,
    },
    Undo {
        batch_id: u64,
        /// Its edits that stay, by their place in it: lines of a text that
        /// somebody has changed since.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        kept: Vec<usize>,
    },
}

#[derive(Serialize, Deserialize)]
struct SavedJournal {
    version: u32,
    job: JobStamp,
    events: Vec<Event>,
}

pub(crate) struct Journal {
    path: PathBuf,
    saved: SavedJournal,
}

#[derive(Default)]
struct RowHistory<'a> {
    revision: u64,
    edits: Vec<(u64, Standing<'a>)>,
}

impl<'a> RowHistory<'a> {
    /// The edit `row` stands on. One made for another source text waits
    /// until that comes back. What a person wrote for this source holds
    /// whatever a run makes of the row; what the reviewers wrote corrected
    /// one translation and goes with it.
    fn standing(&self, row: &BaseRow) -> Option<Standing<'a>> {
        self.edits
            .iter()
            .rev()
            .map(|(_, standing)| *standing)
            .find(|Standing { edit, by }| {
                row.matches_source(&edit.id) && (by.is_none() || edit.baseline.matches(row))
            })
    }
}

/// An edit and who made it: `None` for a person.
#[derive(Clone, Copy)]
pub(crate) struct Standing<'a> {
    pub edit: &'a Edit,
    pub by: Option<&'a Reviewers>,
}

#[derive(Default)]
pub(crate) struct State<'a> {
    files: IndexMap<&'a str, IndexMap<&'a str, RowHistory<'a>>>,
    undone: HashSet<u64>,
}

pub(crate) struct Current<'a> {
    pub translated: Option<Cow<'a, str>>,
    pub status: EntryStatus,
    pub errors: Cow<'a, [String]>,
    pub revision: u64,
    pub edit: Option<Standing<'a>>,
}

impl<'a> Current<'a> {
    /// A person settled the row.
    pub fn reviewed(&self) -> bool {
        self.edit.is_some_and(|standing| standing.by.is_none())
    }

    /// The reviewers' edit the row stands on.
    pub fn corrected(&self) -> Option<(&'a Edit, &'a Reviewers)> {
        let Standing { edit, by } = self.edit?;
        Some((edit, by?))
    }

    /// What that was about.
    pub fn category(&self) -> Option<FindingCategory> {
        let (edit, _) = self.corrected()?;
        Some(edit.category.unwrap_or(FindingCategory::Translation))
    }

    /// The text the game would show.
    pub fn delivered(&self) -> Option<Cow<'a, str>> {
        let unusable = matches!(self.status, EntryStatus::Failed | EntryStatus::Pending);
        let text = self
            .translated
            .as_ref()
            .filter(|text| !unusable && !text.is_empty());
        text.cloned()
    }
}

fn settled(warnings: &[String]) -> EntryStatus {
    if warnings.is_empty() {
        EntryStatus::Passed
    } else {
        EntryStatus::Warning
    }
}

impl State<'_> {
    fn row(&self, file: &str, key: &str) -> Option<&RowHistory<'_>> {
        self.files.get(file)?.get(key)
    }

    /// The row as it stands, judged by today's checks whatever version saved
    /// it: a text its file's writer refuses is a failure even where the lane
    /// or a reviewer passed it, and a placeholder that was only miscounted
    /// is none.
    pub fn current<'a>(&'a self, file: &str, key: &str, base: &'a BaseRow) -> Current<'a> {
        let history = self.row(file, key);
        let edit = history.and_then(|row| row.standing(base));
        let (text, status, errors) = match edit {
            Some(Standing { edit, .. }) => (
                Some(edit.text.as_str()),
                settled(&edit.warnings),
                edit.warnings.as_slice(),
            ),
            None => (
                base.translated.as_deref(),
                base.status,
                base.errors.as_slice(),
            ),
        };
        let mut current = Current {
            translated: text.map(|text| placeholder::repair(&base.source, text)),
            status,
            errors: Cow::Borrowed(errors),
            revision: history.map_or(0, |row| row.revision),
            edit,
        };
        let Some(text) = current
            .translated
            .as_deref()
            .filter(|text| !text.is_empty())
        else {
            return current;
        };
        if status == EntryStatus::Failed {
            if validate::only_miscounted(base.row(file, key), text, errors) {
                let left: Vec<String> = errors
                    .iter()
                    .filter(|message| !validate::is_miscount(message))
                    .cloned()
                    .collect();
                current.status = settled(&left);
                current.errors = Cow::Owned(left);
            }
        } else if status != EntryStatus::Pending {
            let refusals = match base.text {
                // Its colours may be in another line of the text.
                Some(_) => RowRule::refusals_of_line,
                None => RowRule::refusals,
            };
            let mut refused = refusals(base.rule, file, key, &base.source, text);
            if !refused.is_empty() {
                refused.extend(errors.iter().cloned());
                current.status = EntryStatus::Failed;
                current.errors = Cow::Owned(refused);
            }
        }
        current
    }
}

impl Journal {
    pub fn load(job: &JobDir, record: &JobRecord) -> Result<Self, ReviewError> {
        let path = job.dir.join(REVIEW_FILE);
        let saved: SavedJournal = match File::open(&path) {
            Ok(file) => read(file, &path)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => SavedJournal {
                version: REVIEW_VERSION,
                job: JobStamp::of(record),
                events: Vec::new(),
            },
            Err(error) => return Err(JobError::Io(path, error).into()),
        };
        if saved.version != REVIEW_VERSION || !saved.job.matches(record) {
            return Err(JobError::Corrupt(
                path,
                "review history is for a different job or version".to_owned(),
            )
            .into());
        }
        Ok(Self { path, saved })
    }

    /// Every commit and undo appends one event, so the count marks any
    /// review change. The file is replaced atomically: no lock is needed.
    pub fn revision(job: &JobDir) -> Result<u64, ReviewError> {
        #[derive(Deserialize)]
        struct Events {
            events: Vec<serde::de::IgnoredAny>,
        }
        let path = job.dir.join(REVIEW_FILE);
        match File::open(&path) {
            Ok(file) => Ok(read::<Events>(file, &path)?.events.len() as u64),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(JobError::Io(path, error).into()),
        }
    }

    fn batch(&self, id: u64) -> Option<&[Edit]> {
        let index = usize::try_from(id.checked_sub(1)?).ok()?;
        match self.saved.events.get(index)? {
            Event::Commit { edits, .. } => Some(edits),
            Event::Undo { .. } => None,
        }
    }

    /// Whether what `pass` settled is in already.
    pub fn has_pass(&self, pass: &str) -> bool {
        self.saved
            .events
            .iter()
            .any(|event| matches!(event, Event::Commit { by: Some(by), .. } if by.pass == pass))
    }

    fn corrupt(&self) -> ReviewError {
        JobError::Corrupt(self.path.clone(), "invalid review history".to_owned()).into()
    }

    pub fn replay(&self) -> Result<State<'_>, ReviewError> {
        let mut state = State::default();
        for (index, event) in self.saved.events.iter().enumerate() {
            let revision = index as u64 + 1;
            match event {
                Event::Commit { edits, by } if !edits.is_empty() => {
                    for edit in edits {
                        let row = state
                            .files
                            .entry(&edit.id.file)
                            .or_default()
                            .entry(&edit.id.key)
                            .or_default();
                        if row.revision == revision {
                            return Err(self.corrupt());
                        }
                        let by = by.as_ref();
                        row.edits.push((revision, Standing { edit, by }));
                        row.revision = revision;
                    }
                }
                Event::Undo { batch_id, kept } if *batch_id < revision => {
                    let edits = self.batch(*batch_id).ok_or_else(|| self.corrupt())?;
                    let undone = edits.iter().enumerate();
                    for (_, edit) in undone.filter(|(at, _)| !kept.contains(at)) {
                        let row = state
                            .files
                            .get_mut(edit.id.file.as_str())
                            .and_then(|rows| rows.get_mut(edit.id.key.as_str()))
                            .ok_or_else(|| self.corrupt())?;
                        if row.edits.pop().map(|(id, _)| id) != Some(*batch_id) {
                            return Err(self.corrupt());
                        }
                        row.revision = revision;
                    }
                    state.undone.insert(*batch_id);
                }
                _ => return Err(self.corrupt()),
            }
        }
        Ok(state)
    }

    pub fn batches(&self) -> Result<Vec<ReviewBatch>, ReviewError> {
        let state = self.replay()?;
        Ok(self
            .saved
            .events
            .iter()
            .enumerate()
            .filter_map(|(index, event)| match event {
                Event::Commit { edits, by } => {
                    let id = index as u64 + 1;
                    Some(ReviewBatch {
                        id,
                        rows: edits.len(),
                        undone: state.undone.contains(&id),
                        by: maker(by.as_ref()),
                    })
                }
                Event::Undo { .. } => None,
            })
            .collect())
    }

    /// Keep `edits`, a person's or the job's reviewers', as one batch.
    pub fn commit(
        &mut self,
        edits: Vec<Edit>,
        by: Option<Reviewers>,
    ) -> Result<ReviewBatch, ReviewError> {
        let batch = ReviewBatch {
            id: self.saved.events.len() as u64 + 1,
            rows: edits.len(),
            undone: false,
            by: maker(by.as_ref()),
        };
        self.append(Event::Commit { edits, by })?;
        Ok(batch)
    }

    /// `files` tells which rows are lines of one text: they go back together,
    /// or not at all when somebody has changed one of them since.
    pub fn undo(&mut self, batch_id: u64, files: &BaseFiles) -> Result<ReviewBatch, ReviewError> {
        let edits = self
            .batch(batch_id)
            .ok_or(ReviewError::UnknownBatch(batch_id))?;
        let state = self.replay()?;
        if state.undone.contains(&batch_id) {
            return Err(ReviewError::AlreadyUndone(batch_id));
        }
        let last = |file: &str, key: &str| {
            let (id, _) = state.row(file, key)?.edits.last()?;
            Some(*id)
        };
        let (mut changed_since, mut kept) = (Vec::new(), Vec::new());
        for (index, edit) in edits.iter().enumerate() {
            let (file, key) = (edit.id.file.as_str(), edit.id.key.as_str());
            let row = files.get(file).and_then(|rows| rows.get(key));
            let text = row.and_then(|row| row.text.as_deref());
            let lines = text.map_or(&[][..], |text| &text.lines);
            if lines.iter().any(|key| last(file, key) > Some(batch_id)) {
                // Its place once the changed ones are taken out.
                kept.push(index - changed_since.len());
            } else if last(file, key) != Some(batch_id) {
                changed_since.push(index);
            }
        }
        let by = match &self.saved.events[batch_id as usize - 1] {
            Event::Commit { by, .. } => maker(by.as_ref()),
            Event::Undo { .. } => ReviewedBy::Person,
        };
        let rows = edits.len() - changed_since.len() - kept.len();
        if (by == ReviewedBy::Person || rows == 0)
            && let Some(edit) = edits.iter().find(|edit| {
                let (file, key) = (edit.id.file.as_str(), edit.id.key.as_str());
                last(file, key) != Some(batch_id)
            })
        {
            return Err(ReviewError::Conflict {
                id: edit.id.clone(),
                reason: "a later review batch changed the row",
            });
        }
        // What someone made of a row since stands by itself. The history
        // keeps to its one rule, undone last first, by not having had it.
        let taken = self.without(batch_id, &changed_since);
        if let Err(error) = self.append(Event::Undo { batch_id, kept }) {
            self.put_back(batch_id, taken);
            return Err(error);
        }
        Ok(ReviewBatch {
            id: batch_id,
            rows,
            undone: true,
            by,
        })
    }

    /// Take the edits at `indexes` out of a batch, and return the ones it had.
    fn without(&mut self, batch_id: u64, indexes: &[usize]) -> Vec<(usize, Edit)> {
        let Some(Event::Commit { edits, .. }) = self.saved.events.get_mut(batch_id as usize - 1)
        else {
            return Vec::new();
        };
        let mut taken: Vec<_> = indexes
            .iter()
            .rev()
            .map(|&index| (index, edits.remove(index)))
            .collect();
        taken.reverse();
        taken
    }

    fn put_back(&mut self, batch_id: u64, taken: Vec<(usize, Edit)>) {
        if let Some(Event::Commit { edits, .. }) = self.saved.events.get_mut(batch_id as usize - 1)
        {
            for (index, edit) in taken {
                edits.insert(index, edit);
            }
        }
    }

    fn append(&mut self, event: Event) -> Result<(), ReviewError> {
        self.saved.events.push(event);
        let tmp = self.path.with_extension("tmp");
        let result = (|| -> io::Result<()> {
            let mut writer = BufWriter::new(File::create(&tmp)?);
            serde_json::to_writer(&mut writer, &self.saved).map_err(io::Error::other)?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
            drop(writer);
            fs::rename(&tmp, &self.path)?;
            #[cfg(unix)]
            if let Some(parent) = self.path.parent() {
                File::open(parent)?.sync_all()?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.saved.events.pop();
            let _ = fs::remove_file(tmp);
            return Err(JobError::Io(self.path.clone(), error).into());
        }
        Ok(())
    }
}

fn maker(by: Option<&Reviewers>) -> ReviewedBy {
    match by {
        Some(_) => ReviewedBy::Ai,
        None => ReviewedBy::Person,
    }
}
