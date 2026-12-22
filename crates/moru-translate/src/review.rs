//! Review a persisted translation job without rewriting the lane's results.
//! Each commit stores one atomic batch of overlays on exact source rows;
//! export applies those overlays and gives only approved rows review origin.

mod ai;
mod materialize;
mod retranslate;
mod storage;
mod terms;
mod together;
mod validate;

use std::collections::{HashMap, HashSet};
use std::fmt;

use moru_core::glossary::{LangPair, store::RunGlossary};
use moru_core::output::{FileOutput, GenerationResult, OutputConfig, OutputError};
use serde::{Deserialize, Serialize};

use crate::job::{JobDir, JobError, JobRecord, source_digest};
use crate::lane::{EntryStatus, LaneFile};
use crate::model::TranslationModel;
use crate::previous::Previous;

pub use ai::{
    AI_REVIEW_MAX_ROWS, AiReview, AiReviewCalls, AiReviewPlan, Finding, FindingCategory,
    ReviewModels,
};
pub use retranslate::RetranslateCalls;
pub(crate) use storage::lock_job;
use storage::{BaseFiles, BaseRow, Baseline, Current, Edit, JobStamp, Journal, Snapshot};
pub use terms::ReviewTerm;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RowId {
    pub file: String,
    pub key: String,
    pub source_digest: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFilter {
    #[default]
    All,
    Failed,
    Warning,
    Pending,
}

impl ReviewFilter {
    fn includes(self, status: EntryStatus) -> bool {
        match self {
            Self::All => true,
            Self::Failed => status == EntryStatus::Failed,
            Self::Warning => status == EntryStatus::Warning,
            Self::Pending => status == EntryStatus::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRow {
    pub id: RowId,
    pub source_text: String,
    pub translated_text: Option<String>,
    pub status: EntryStatus,
    pub errors: Vec<String>,
    pub revision: u64,
    pub reviewed: bool,
    /// Current text differs from the original lane result, not merely approved.
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualEdit {
    pub id: RowId,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewIssue {
    pub code: String,
    pub message: String,
    pub blocking: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewChange {
    pub id: RowId,
    pub before: Option<String>,
    pub after: String,
    pub revision: u64,
    pub issues: Vec<ReviewIssue>,
    baseline: Baseline,
    /// The job's ledger version a model proposal was made under: a later
    /// term decision makes it stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ledger: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetranslateFailure {
    pub id: RowId,
    pub errors: Vec<String>,
}

/// A preview can round-trip through JSON in a separate CLI invocation or a
/// desktop request. Commit still checks the job, text, revision and rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewPreview {
    job: JobStamp,
    pub changes: Vec<PreviewChange>,
    pub failures: Vec<RetranslateFailure>,
    /// Why the model stopped answering partway, such as a spent quota or a
    /// lost connection, so a caller with more rows stops too. Never saved.
    #[serde(skip)]
    pub stopped: Option<String>,
    /// The glossary reading a term replacement applies: committing it is
    /// the person standing behind that reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<ReviewTerm>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewBatch {
    pub id: u64,
    pub rows: usize,
    pub undone: bool,
}

/// Rows a publication leaves out, exactly as a local export does: the game
/// shows their source text. Fixing them in review makes them deliverable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Withheld {
    pub failed: usize,
    /// Pending rows and rows that never got a translation.
    pub pending: usize,
}

impl Withheld {
    pub const fn rows(self) -> usize {
        self.failed + self.pending
    }
}

#[derive(Debug)]
pub enum ReviewError {
    Job(JobError),
    WrongJob,
    InvalidSelection(&'static str),
    NotPublishable(&'static str),
    Conflict { id: RowId, reason: &'static str },
    InvalidEdit { id: RowId, issues: Vec<ReviewIssue> },
    UnknownBatch(u64),
    AlreadyUndone(u64),
    Output(OutputError),
}

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Job(error) => write!(f, "{error}"),
            Self::WrongJob => {
                f.write_str("the preview or export configuration belongs to a different job")
            }
            Self::InvalidSelection(reason) | Self::NotPublishable(reason) => f.write_str(reason),
            Self::Conflict { id, reason } => write!(f, "{} / {}: {reason}", id.file, id.key),
            Self::InvalidEdit { id, issues } => {
                write!(f, "{} / {}: invalid review edit", id.file, id.key)?;
                for issue in issues.iter().filter(|issue| issue.blocking) {
                    write!(f, "; {}", issue.message)?;
                }
                Ok(())
            }
            Self::UnknownBatch(id) => write!(f, "review batch {id} does not exist"),
            Self::AlreadyUndone(id) => write!(f, "review batch {id} is already undone"),
            Self::Output(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ReviewError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Job(error) => Some(error),
            Self::Output(error) => Some(error),
            _ => None,
        }
    }
}

impl From<JobError> for ReviewError {
    fn from(error: JobError) -> Self {
        Self::Job(error)
    }
}

/// A handle for an existing job, safe to use from separate invocations.
/// Mutations re-read state under the same cross-process lock as translation.
#[derive(Debug)]
pub struct Review<'a> {
    job: &'a JobDir,
}

impl<'a> Review<'a> {
    pub const fn new(job: &'a JobDir) -> Self {
        Self { job }
    }

    pub fn list(&self, filter: ReviewFilter) -> Result<Vec<ReviewRow>, ReviewError> {
        let Snapshot { files, journal, .. } = self.snapshot()?;
        let state = journal.replay()?;
        state.check_bases(&files)?;
        let mut rows = Vec::new();
        for (file, entries) in files {
            for (key, base) in entries {
                let Current {
                    translated,
                    status,
                    errors,
                    revision,
                    reviewed,
                } = state.current(&file, &key, &base);
                if !filter.includes(status) {
                    continue;
                }
                let changed = reviewed && translated != base.translated.as_deref();
                let (text, errors) = if reviewed {
                    (translated.map(str::to_owned), errors.to_vec())
                } else {
                    (base.translated, base.errors)
                };
                rows.push(ReviewRow {
                    id: RowId {
                        file: file.clone(),
                        key,
                        source_digest: source_digest(&base.source),
                    },
                    source_text: base.source,
                    translated_text: text,
                    status,
                    errors,
                    revision,
                    reviewed,
                    changed,
                });
            }
        }
        Ok(rows)
    }

    /// Literal, case-sensitive replacement in current text only. A pending
    /// or failed row with no text is never filled from its source.
    pub fn propose_replace(
        &self,
        filter: ReviewFilter,
        find: &str,
        replacement: &str,
        rows: Option<&[RowId]>,
    ) -> Result<ReviewPreview, ReviewError> {
        if find.is_empty() {
            return Err(ReviewError::InvalidSelection("find text must not be empty"));
        }
        let Snapshot {
            record,
            files,
            journal,
        } = self.snapshot()?;
        let state = journal.replay()?;
        state.check_bases(&files)?;
        let mut preview = ReviewPreview::new(&record);
        if find == replacement {
            return Ok(preview);
        }
        let glossary = self.glossary(&record)?;
        visit_scope(&files, rows, |file, key, base| {
            let current = state.current(file, key, base);
            if filter.includes(current.status)
                && let Some(before) = current.translated.filter(|text| text.contains(find))
            {
                preview.changes.push(change(
                    base.id(file, key),
                    base,
                    &current,
                    before.replace(find, replacement),
                    &glossary,
                ));
            }
        })?;
        Ok(preview.judged(&files, &state))
    }

    pub fn propose_manual(&self, edits: &[ManualEdit]) -> Result<ReviewPreview, ReviewError> {
        let Snapshot {
            record,
            files,
            journal,
        } = self.snapshot()?;
        let state = journal.replay()?;
        state.check_bases(&files)?;
        let glossary = self.glossary(&record)?;
        let mut preview = ReviewPreview::new(&record);
        unique(edits.iter().map(|edit| &edit.id))?;
        for edit in edits {
            let base = matching_row(&files, &edit.id)?;
            let current = state.current(&edit.id.file, &edit.id.key, base);
            preview.changes.push(change(
                edit.id.clone(),
                base,
                &current,
                edit.text.clone(),
                &glossary,
            ));
        }
        Ok(preview.judged(&files, &state))
    }

    /// Use the lane's batch prompts and protection with a caller-supplied
    /// model. A model answer only becomes reviewed after explicit commit.
    pub async fn retranslate(
        &self,
        selected: &[RowId],
        model: &dyn TranslationModel,
    ) -> Result<ReviewPreview, ReviewError> {
        if selected.is_empty() {
            return Err(ReviewError::InvalidSelection(
                "select at least one row to retranslate",
            ));
        }
        unique(selected.iter())?;
        let snapshot = self.snapshot()?;
        let glossary = self.glossary(&snapshot.record)?;
        let labels = self
            .job
            .label_rules()?
            .with_glossary(Some(glossary.index()));
        let ledger = self.job.ledger()?;
        retranslate::preview(snapshot, &glossary, &labels, &ledger, selected, model).await
    }

    /// What retranslating `selected` sends, for its approval: the rows with
    /// text to translate, packed into model batches file by file as
    /// [`Review::retranslate`] packs them.
    pub fn retranslate_calls(&self, selected: &[RowId]) -> Result<RetranslateCalls, ReviewError> {
        unique(selected.iter())?;
        retranslate::calls(&self.snapshot()?, selected)
    }

    /// A preview with nothing in it yet, for collecting answers that arrive
    /// in several calls. Commit checks it against the job like any other.
    pub fn empty_preview(&self) -> Result<ReviewPreview, ReviewError> {
        Ok(ReviewPreview::new(&storage::load_record(self.job)?))
    }

    /// Commit exactly these preview rows together. A conflict or blocking
    /// validation issue leaves every row unchanged.
    pub fn commit(
        &self,
        preview: &ReviewPreview,
        selected: &[RowId],
    ) -> Result<ReviewBatch, ReviewError> {
        if selected.is_empty() {
            return Err(ReviewError::InvalidSelection(
                "select at least one preview row to commit",
            ));
        }
        unique(selected.iter())?;
        let _lock = lock_job(self.job)?;
        let Snapshot {
            record,
            files,
            mut journal,
        } = Snapshot::load(self.job)?;
        if !preview.job.matches(&record) {
            return Err(ReviewError::WrongJob);
        }
        let state = journal.replay()?;
        state.check_bases(&files)?;
        let glossary = self.glossary(&record)?;
        if preview.term.as_ref().is_some_and(|term| {
            !glossary
                .index()
                .rules()
                .iter()
                .any(|rule| term.matches(rule))
        }) {
            return Err(ReviewError::InvalidSelection(
                "select a reading from this job's glossary",
            ));
        }
        let mut by_id = HashMap::with_capacity(preview.changes.len());
        for change in &preview.changes {
            if by_id.insert(&change.id, change).is_some() {
                return Err(ReviewError::InvalidSelection(
                    "the preview contains duplicate rows",
                ));
            }
        }
        let mut ledger = None;
        let mut saved = Vec::with_capacity(selected.len());
        for id in selected {
            let change = by_id.get(id).ok_or(ReviewError::InvalidSelection(
                "a selected row is missing from the preview",
            ))?;
            let base = matching_row(&files, id)?;
            let current = state.current(&id.file, &id.key, base);
            if current.revision != change.revision
                || current.translated != change.before.as_deref()
                || !change.baseline.matches(base)
            {
                return Err(ReviewError::Conflict {
                    id: id.clone(),
                    reason: "the row changed after preview; generate a new preview",
                });
            }
            if let Some(version) = change.ledger {
                let now = match ledger {
                    Some(now) => now,
                    None => *ledger.insert(self.job.ledger()?.version()),
                };
                if now != version {
                    return Err(ReviewError::Conflict {
                        id: id.clone(),
                        reason: "the job's terms changed after preview; generate a new preview",
                    });
                }
            }
            let issues =
                validate::candidate(&glossary, &id.file, &id.key, &base.source, &change.after);
            if issues.iter().any(|issue| issue.blocking) {
                return Err(ReviewError::InvalidEdit {
                    id: id.clone(),
                    issues,
                });
            }
            saved.push(Edit {
                id: id.clone(),
                baseline: change.baseline.clone(),
                text: change.after.clone(),
                warnings: issues.into_iter().map(|issue| issue.message).collect(),
            });
        }
        let changes = saved.iter().map(|edit| (&edit.id, edit.text.as_str()));
        if let Some((id, issue)) = together::conflicts(&files, &state, changes)
            .into_iter()
            .next()
        {
            return Err(ReviewError::InvalidEdit {
                id: id.clone(),
                issues: vec![issue],
            });
        }
        journal.commit(saved)
    }

    pub fn batches(&self) -> Result<Vec<ReviewBatch>, ReviewError> {
        let _lock = lock_job(self.job)?;
        let record = storage::load_record(self.job)?;
        Journal::load(self.job, &record)?.batches()
    }

    /// Undo only if this batch is still the last active change to each of
    /// its rows. Lane results and later changes to other rows are untouched.
    pub fn undo(&self, batch_id: u64) -> Result<ReviewBatch, ReviewError> {
        let _lock = lock_job(self.job)?;
        let record = storage::load_record(self.job)?;
        Journal::load(self.job, &record)?.undo(batch_id)
    }

    /// Use the current source scan for routing; reject changed export rows
    /// instead of locking translations against a different source.
    pub fn file_outputs(&self, files: &[LaneFile]) -> Result<Vec<FileOutput>, ReviewError> {
        let previous = Previous::load(&self.job.dir)?;
        // An export needs the lane's result; missing, it is an error, not an empty pack.
        let snapshot = {
            let _lock = lock_job(self.job)?;
            Snapshot::load(self.job)?
        };
        materialize::outputs(
            snapshot,
            files,
            materialize::Purpose::Export,
            previous.as_ref(),
        )
        .map(|(outputs, _)| outputs)
    }

    /// Freeze a completed job's deliverable rows under the job lock. Failed,
    /// pending and empty rows are left out as a local export leaves them out,
    /// and counted; every saved row must still match the scanned source.
    pub fn publication_outputs(
        &self,
        files: &[LaneFile],
    ) -> Result<(Vec<FileOutput>, Withheld), ReviewError> {
        let _lock = lock_job(self.job)?;
        let previous = Previous::load(&self.job.dir)?;
        materialize::outputs(
            Snapshot::load(self.job)?,
            files,
            materialize::Purpose::Publish,
            previous.as_ref(),
        )
    }

    /// Rises with every committed change and undo. Recorded with a
    /// publication or export, it tells whether reviewed rows moved on since.
    pub fn revision(&self) -> Result<u64, ReviewError> {
        Journal::revision(self.job)
    }

    /// Rebuild both resource-pack and override outputs with the core writer.
    pub fn materialize(
        &self,
        config: &OutputConfig,
        files: &[LaneFile],
    ) -> Result<GenerationResult, ReviewError> {
        let _lock = lock_job(self.job)?;
        let previous = Previous::load(&self.job.dir)?;
        materialize::generate(Snapshot::load(self.job)?, config, files, previous.as_ref())
    }

    fn snapshot(&self) -> Result<Snapshot, ReviewError> {
        let _lock = lock_job(self.job)?;
        Snapshot::load_reviewable(self.job)
    }

    fn glossary(&self, record: &JobRecord) -> Result<RunGlossary, ReviewError> {
        let pair = LangPair::new(&record.source, &record.target);
        Ok(self
            .job
            .load_glossary(&pair)?
            .unwrap_or_else(|| RunGlossary::new(pair, Vec::new())))
    }
}

impl ReviewPreview {
    fn new(record: &JobRecord) -> Self {
        Self {
            job: JobStamp::of(record),
            changes: Vec::new(),
            failures: Vec::new(),
            stopped: None,
            term: None,
        }
    }
}

fn matching_row<'a>(files: &'a BaseFiles, id: &RowId) -> Result<&'a BaseRow, ReviewError> {
    files
        .get(&id.file)
        .and_then(|rows| rows.get(&id.key))
        .filter(|row| row.matches_source(id))
        .ok_or_else(|| ReviewError::Conflict {
            id: id.clone(),
            reason: "the source row is missing or has changed",
        })
}

/// A selection is authoritative, not a view filter applied after making every change.
fn visit_scope(
    files: &BaseFiles,
    rows: Option<&[RowId]>,
    mut visit: impl FnMut(&str, &str, &BaseRow),
) -> Result<(), ReviewError> {
    if let Some(rows) = rows {
        unique(rows)?;
        for id in rows {
            visit(&id.file, &id.key, matching_row(files, id)?);
        }
    } else {
        for (file, entries) in files {
            for (key, base) in entries {
                visit(file, key, base);
            }
        }
    }
    Ok(())
}

fn unique<'a>(ids: impl IntoIterator<Item = &'a RowId>) -> Result<(), ReviewError> {
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(ReviewError::InvalidSelection(
                "the selection contains duplicate rows",
            ));
        }
    }
    Ok(())
}

fn change(
    id: RowId,
    base: &BaseRow,
    current: &Current<'_>,
    after: String,
    glossary: &RunGlossary,
) -> PreviewChange {
    let issues = validate::candidate(glossary, &id.file, &id.key, &base.source, &after);
    validated_change(id, base, current, after, issues)
}

fn validated_change(
    id: RowId,
    base: &BaseRow,
    current: &Current<'_>,
    after: String,
    issues: Vec<ReviewIssue>,
) -> PreviewChange {
    PreviewChange {
        id,
        before: current.translated.map(str::to_owned),
        after,
        revision: current.revision,
        issues,
        baseline: Baseline::of(base),
        ledger: None,
    }
}

#[cfg(test)]
mod tests;
