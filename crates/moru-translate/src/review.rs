//! Review a persisted translation job without rewriting the lane's results.
//! Each commit stores one atomic batch of overlays on exact source rows, a
//! person's or the job's own reviewers' ([`crate::finish`]); export applies
//! those overlays and gives only what a person approved review origin.

mod materialize;
mod retranslate;
pub(crate) mod storage;
mod terms;
pub(crate) mod together;
pub(crate) mod validate;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;

use indexmap::IndexMap;
use moru_core::glossary::{LangPair, store::RunGlossary};
use moru_core::output::{FileOutput, GenerationResult, LeftOut, OutputConfig, RefusedRow};
use moru_core::placeholder;
use serde::{Deserialize, Serialize};

use crate::brief::Brief;
use crate::job::{JobDir, JobError, JobRecord, source_digest};
use crate::lane::{EntryStatus, LaneFile};
use crate::model::TranslationModel;
use crate::previous::Previous;

pub use retranslate::RetranslateCalls;
pub use storage::Held;
pub use storage::IN_USE;
pub(crate) use storage::lock_job;
use storage::{BaseFiles, BaseRow, Baseline, Current, Edit, JobStamp, Journal, Snapshot, State};
pub use terms::ReviewTerm;
use together::Names;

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

/// What a correction is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingCategory {
    /// Codes, placeholders, spacing, or what the file can hold.
    Format,
    /// A name or term that is not the agreed one.
    Terminology,
    /// How it reads.
    Style,
    /// What it says.
    Translation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRow {
    pub id: RowId,
    pub source_text: String,
    pub translated_text: Option<String>,
    pub status: EntryStatus,
    pub errors: Vec<String>,
    pub revision: u64,
    /// A person settled it.
    pub reviewed: bool,
    /// Current text differs from the original lane result, not merely approved.
    pub changed: bool,
    /// The job's reviewers changed it, and no person did since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrected: Option<Correction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    /// `None` for a row without a translation before.
    pub before: Option<String>,
    pub category: FindingCategory,
    /// The reviewer's words, in the target language.
    pub reason: Option<String>,
    /// `provider/model`.
    pub model: String,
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
    /// The other lines of its text when they were translated anew together:
    /// what commits one of them commits all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<String>,
    baseline: Baseline,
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
    #[serde(default)]
    pub by: ReviewedBy,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewedBy {
    #[default]
    Person,
    /// The job's own reviewers.
    Ai,
}

/// What a delivery goes without: the game shows the source text there, and
/// everything else is delivered. A row is fixed in review; a file's reason
/// says what to do about the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Withheld {
    pub rows: Vec<WithheldRow>,
    pub files: Vec<WithheldFile>,
    /// Lines the job knows nothing of. No review can fix them, only another
    /// run, so they count neither as failed nor as pending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new: Vec<NewLines>,
}

/// Lines of a file that came after the translation: the pack has them since,
/// or this moru finds more in it than the one that translated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewLines {
    pub file: String,
    pub rows: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithheldRow {
    pub id: RowId,
    /// `pending` for a row without a translation, `failed` for one whose
    /// translation can't be used.
    pub status: EntryStatus,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithheldFile {
    pub file: String,
    pub reason: String,
    /// The translated rows that stay behind with it.
    pub rows: usize,
}

impl Withheld {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.files.is_empty()
    }

    pub fn pending(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.status == EntryStatus::Pending)
            .count()
    }

    /// Rows with a translation nobody will see, those of whole files included.
    pub fn failed(&self) -> usize {
        self.rows.len() - self.pending() + self.files.iter().map(|file| file.rows).sum::<usize>()
    }

    /// Every row of the job that keeps its source text.
    pub fn count(&self) -> usize {
        self.failed() + self.pending()
    }

    /// The lines the job knows nothing of, all together.
    pub fn new_lines(&self) -> usize {
        self.new.iter().map(|file| file.rows).sum()
    }

    /// With what the writer turned away of the `given` files.
    pub fn extend(
        &mut self,
        given: &[FileOutput],
        refused: Vec<RefusedRow>,
        left_out: Vec<LeftOut>,
    ) {
        if refused.is_empty() && left_out.is_empty() {
            return;
        }
        let given: HashMap<&str, &FileOutput> = given
            .iter()
            .map(|file| (file.source_path.as_str(), file))
            .collect();
        self.rows.extend(refused.into_iter().filter_map(|row| {
            // The pack's own translations have no source here and no review row.
            let source = given[row.source_path.as_str()].source.get(&row.key)?;
            Some(WithheldRow {
                id: RowId {
                    source_digest: source_digest(source),
                    file: row.source_path,
                    key: row.key,
                },
                status: EntryStatus::Failed,
                reasons: row.reasons,
            })
        }));
        self.files
            .extend(left_out.into_iter().map(|file| WithheldFile {
                rows: given[file.source_path.as_str()].fresh.len(),
                file: file.source_path,
                reason: file.reason,
            }));
    }
}

/// The first few reasons, for an error that has to stand on its own.
impl fmt::Display for Withheld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SHOWN: usize = 3;
        let files = self
            .files
            .iter()
            .map(|file| (file.file.as_str(), None, file.reason.as_str()));
        let rows = self.rows.iter().filter_map(|row| {
            let reason = row.reasons.first()?;
            Some((row.id.file.as_str(), Some(&row.id.key), reason.as_str()))
        });
        for (index, (file, key, reason)) in files.chain(rows).take(SHOWN).enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            f.write_str(file)?;
            if let Some(key) = key {
                write!(f, " / {key}")?;
            }
            write!(f, ": {reason}")?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum ReviewError {
    Job(JobError),
    WrongJob,
    InvalidSelection(&'static str),
    NotPublishable(&'static str),
    /// Not one row can be delivered; what was withheld says why.
    NothingToDeliver(Withheld),
    Conflict {
        id: RowId,
        reason: &'static str,
    },
    InvalidEdit {
        id: RowId,
        issues: Vec<ReviewIssue>,
    },
    UnknownBatch(u64),
    AlreadyUndone(u64),
    Output(io::Error),
}

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Job(error) => write!(f, "{error}"),
            Self::WrongJob => {
                f.write_str("the preview or export configuration belongs to a different job")
            }
            Self::InvalidSelection(reason) | Self::NotPublishable(reason) => f.write_str(reason),
            Self::NothingToDeliver(withheld) => {
                f.write_str("no translated rows can be delivered")?;
                let reasons = withheld.to_string();
                if !reasons.is_empty() {
                    write!(f, ": {reasons}")?;
                }
                Ok(())
            }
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

    /// The rows a later run of the job keeps as review left them.
    pub fn held(&self) -> Result<Held, ReviewError> {
        Held::load(self.job)
    }

    pub fn list(&self, filter: ReviewFilter) -> Result<Vec<ReviewRow>, ReviewError> {
        let Snapshot { files, journal, .. } = self.snapshot()?;
        let state = journal.replay()?;
        let mut rows = Vec::new();
        for (file, entries) in files {
            for (key, base) in entries {
                let current = state.current(&file, &key, &base);
                if !filter.includes(current.status) {
                    continue;
                }
                let reviewed = current.reviewed();
                let edited = current.edit.is_some();
                let changed = edited && current.translated.as_deref() != base.translated.as_deref();
                let category = current.category();
                let corrected = current.corrected().zip(category);
                // A line of a corrected text may have stayed as it was.
                let corrected = corrected.filter(|_| changed || base.text.is_none());
                let corrected = corrected.map(|((edit, by), category)| Correction {
                    before: base.translated.clone(),
                    category,
                    reason: edit.reason.clone(),
                    model: by.model.clone(),
                });
                let Current {
                    translated,
                    status,
                    errors,
                    revision,
                    ..
                } = current;
                // Only what differs from the lane's row is copied.
                let text = match translated {
                    Some(Cow::Owned(text)) => Some(text),
                    Some(Cow::Borrowed(text)) if edited => Some(text.to_owned()),
                    _ => None,
                };
                let errors = match errors {
                    Cow::Owned(errors) => Some(errors),
                    Cow::Borrowed(errors) if edited => Some(errors.to_vec()),
                    Cow::Borrowed(_) => None,
                };
                let (text, errors) = (text.or(base.translated), errors.unwrap_or(base.errors));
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
                    corrected,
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
        let mut preview = ReviewPreview::new(&record);
        if find == replacement {
            return Ok(preview);
        }
        let glossary = self.glossary(&record)?;
        visit_scope(&files, rows, |file, key, base| {
            let current = state.current(file, key, base);
            if filter.includes(current.status)
                && let Some(before) = current
                    .translated
                    .as_deref()
                    .filter(|text| text.contains(find))
            {
                preview.changes.push(change(
                    base.id(file, key),
                    base,
                    &current,
                    before.replace(find, replacement),
                ));
            }
        })?;
        Ok(preview.judged(&glossary, &files, &state))
    }

    pub fn propose_manual(&self, edits: &[ManualEdit]) -> Result<ReviewPreview, ReviewError> {
        let Snapshot {
            record,
            files,
            journal,
        } = self.snapshot()?;
        let state = journal.replay()?;
        let glossary = self.glossary(&record)?;
        let mut preview = ReviewPreview::new(&record);
        unique(edits.iter().map(|edit| &edit.id))?;
        for edit in edits {
            let base = matching_row(&files, &edit.id)?;
            let current = state.current(&edit.id.file, &edit.id.key, base);
            preview
                .changes
                .push(change(edit.id.clone(), base, &current, edit.text.clone()));
        }
        Ok(preview.judged(&glossary, &files, &state))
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
        // Without a readable brief a row is retranslated with the rest.
        let brief = Brief::load(self.job).ok().flatten();
        retranslate::preview(
            snapshot,
            &glossary,
            &labels,
            &ledger,
            brief.as_ref(),
            selected,
            model,
        )
        .await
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
        let place = |change: &'_ PreviewChange| (change.id.file.clone(), change.id.key.clone());
        let by_place: HashMap<(String, String), &PreviewChange> = preview
            .changes
            .iter()
            .filter(|change| !change.with.is_empty())
            .map(|change| (place(change), change))
            .collect();
        let mut chosen: IndexMap<&RowId, &PreviewChange> = IndexMap::new();
        for id in selected {
            let change = *by_id.get(id).ok_or(ReviewError::InvalidSelection(
                "a selected row is missing from the preview",
            ))?;
            chosen.insert(&change.id, change);
            for key in &change.with {
                if let Some(line) = by_place.get(&(id.file.clone(), key.clone())) {
                    chosen.insert(&line.id, line);
                }
            }
        }
        for (id, change) in &chosen {
            let base = matching_row(&files, id)?;
            let current = state.current(&id.file, &id.key, base);
            if current.revision != change.revision
                || current.translated.as_deref() != change.before.as_deref()
                || !change.baseline.matches(base)
            {
                return Err(ReviewError::Conflict {
                    id: (*id).clone(),
                    reason: "the row changed after preview; generate a new preview",
                });
            }
        }
        let texts: Vec<(&RowId, &str)> = chosen
            .values()
            .map(|change| (&change.id, change.after.as_str()))
            .collect();
        let issues = validate::changes(&glossary, &files, &state, &texts);
        let mut saved = Vec::with_capacity(chosen.len());
        for (change, issues) in chosen.into_values().zip(issues) {
            if issues.iter().any(|issue| issue.blocking) {
                return Err(ReviewError::InvalidEdit {
                    id: change.id.clone(),
                    issues,
                });
            }
            saved.push(Edit {
                id: change.id.clone(),
                baseline: change.baseline.clone(),
                text: change.after.clone(),
                warnings: issues.into_iter().map(|issue| issue.message).collect(),
                category: None,
                reason: None,
            });
        }
        let changes = saved.iter().map(|edit| (&edit.id, edit.text.as_str()));
        let conflicts = Names::of(&files, &state).conflicts(changes);
        if let Some((id, issue)) = conflicts.into_iter().next() {
            return Err(ReviewError::InvalidEdit {
                id: id.clone(),
                issues: vec![issue],
            });
        }
        journal.commit(saved, None)
    }

    pub fn batches(&self) -> Result<Vec<ReviewBatch>, ReviewError> {
        let _lock = storage::read_job(self.job)?;
        let record = storage::load_record(self.job)?;
        Journal::load(self.job, &record)?.batches()
    }

    /// Undo a person's batch only if it is still the last active change to
    /// each of its rows; of the reviewers' own, the rows nobody changed
    /// since. Lane results and later changes to other rows are untouched.
    pub fn undo(&self, batch_id: u64) -> Result<ReviewBatch, ReviewError> {
        let _lock = lock_job(self.job)?;
        let Snapshot {
            files, mut journal, ..
        } = Snapshot::load_reviewable(self.job)?;
        journal.undo(batch_id, &files)
    }

    /// What an export of the current source scan delivers, and what it goes
    /// without: a row whose source text changed is never written against the
    /// new one.
    pub fn file_outputs(
        &self,
        files: &[LaneFile],
    ) -> Result<(Vec<FileOutput>, Withheld), ReviewError> {
        let previous = Previous::load(&self.job.dir)?;
        // An export needs the lane's result; missing, it is an error, not an empty pack.
        let snapshot = {
            let _lock = storage::read_job(self.job)?;
            Snapshot::load(self.job)?
        };
        materialize::outputs(
            snapshot,
            files,
            materialize::Purpose::Export,
            previous.as_ref(),
        )
    }

    /// Freeze a completed job's deliverable rows under the job lock. What an
    /// export goes without a publication goes without too: neither a pack
    /// that was updated since nor a moru that finds more in it keeps back
    /// what still fits.
    pub fn publication_outputs(
        &self,
        files: &[LaneFile],
    ) -> Result<(Vec<FileOutput>, Withheld), ReviewError> {
        let _lock = storage::read_job(self.job)?;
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

    /// One short text for what the job delivers now: another one after a run
    /// that changed a row, a change of its scope, a committed change or an
    /// undo, and the same again when a scope is put back. `None` before a
    /// run has left a result. Cheap enough for a list of jobs.
    pub fn stamp(&self) -> Result<Option<String>, ReviewError> {
        let revision = self.revision()?;
        Ok(crate::result::digest(self.job)?.map(|digest| format!("{digest}-{revision}")))
    }

    /// Rebuild both resource-pack and override outputs with the core writer.
    pub fn materialize(
        &self,
        config: &OutputConfig,
        files: &[LaneFile],
    ) -> Result<GenerationResult, ReviewError> {
        let _lock = storage::read_job(self.job)?;
        let previous = Previous::load(&self.job.dir)?;
        materialize::generate(Snapshot::load(self.job)?, config, files, previous.as_ref())
    }

    fn snapshot(&self) -> Result<Snapshot, ReviewError> {
        let _lock = storage::read_job(self.job)?;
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

    /// With what the checks say of its changes, and what a map's names get
    /// wrong only together.
    fn judged(mut self, glossary: &RunGlossary, files: &BaseFiles, state: &State<'_>) -> Self {
        let texts = self.changes.iter();
        let texts: Vec<(&RowId, &str)> = texts
            .map(|change| (&change.id, change.after.as_str()))
            .collect();
        let issues = validate::changes(glossary, files, state, &texts);
        for (change, issues) in self.changes.iter_mut().zip(issues) {
            change.issues = issues;
        }
        Names::of(files, state).judge(&mut self);
        self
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

/// A change to be judged ([`ReviewPreview::judged`]).
fn change(id: RowId, base: &BaseRow, current: &Current<'_>, after: String) -> PreviewChange {
    PreviewChange {
        id,
        before: current.translated.as_deref().map(str::to_owned),
        after: placeholder::repaired(&base.source, after),
        revision: current.revision,
        issues: Vec::new(),
        with: Vec::new(),
        baseline: Baseline::of(base),
    }
}

#[cfg(test)]
mod tests;
