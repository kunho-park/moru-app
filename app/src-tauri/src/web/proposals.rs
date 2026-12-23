//! Glossary proposals (A22). Once a job finishes, the decisions of its term
//! desk that recur go to moru.gg's shared glossary as the model's votes, and
//! the readings the person sets while reviewing it go as theirs. A job's
//! `term-proposals.json` keeps what still has to go and what moru.gg made of
//! every batch. A batch moru.gg did not take stays there for the next app
//! start or job end; nothing here holds up or fails a job.

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

use moru_core::glossary::LangPair;
use moru_translate::job::now_ms;
use moru_translate::review::{Review, ReviewFilter, ReviewTerm, RowId};
use moru_translate::terms::propose::{self, Proposal, ProposalOrigin, SourceRow};
use moru_translate::{JobDir, JobState};
use moru_web_client::{
    CancellationToken, GlossaryProposalBatch, GlossaryProposalReceipt, GlossaryTerm,
    ProposalRejection, ProposalStatus, PublicModel, TermEvidence, WebError,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::public_project_id;
use crate::locations::identity::pack_identity;
use crate::locations::label;
use crate::{Workbench, blocking, detail, lock, read_json, safe_id, write_json};

#[cfg(test)]
mod tests;

const FILE: &str = "term-proposals.json";
/// moru.gg takes 256 KB; evidence keys are the first thing a batch near
/// that gives up.
const BODY_LIMIT: usize = 240 * 1024;

/// One writer of job records at a time, and one round of sending.
#[derive(Default)]
pub(crate) struct Proposals {
    records: Mutex<()>,
    sending: tokio::sync::Mutex<()>,
}

/// What a job's proposals came to, for its history line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ProposalSummary {
    /// Terms moru.gg answered for.
    pub sent: usize,
    /// Of those, the ones it did not reject.
    pub accepted: usize,
    /// Terms that have yet to go.
    pub waiting: usize,
}

/// A job whose proposals moved.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ProposalUpdate {
    pub id: String,
    pub term_proposals: Option<ProposalSummary>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Record {
    /// The job finished: its picks are chosen when its batch is made.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    picks_due: bool,
    /// Its picks were chosen already; a job offers them once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    picked: bool,
    /// Review fixes no batch has carried yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fixes: Vec<Proposal>,
    /// The batch on its way, kept until moru.gg answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<Batch>,
    /// Every batch moru.gg answered, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sent: Vec<Sent>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Batch {
    made_ms: u64,
    /// The term model, maker/model, which the picks are the votes of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modpack_curseforge_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modpack_version: Option<String>,
    terms: Vec<Proposal>,
}

#[derive(Deserialize, Serialize)]
struct Sent {
    at_ms: u64,
    /// Terms moru.gg did not reject.
    accepted: usize,
    /// Why moru.gg refused the whole batch: `http 400`, or `invalid` when it
    /// never left the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
    terms: Vec<SentTerm>,
}

#[derive(Deserialize, Serialize)]
struct SentTerm {
    source: String,
    target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    key_scope: Vec<String>,
    origin: ProposalOrigin,
    /// `created`, `voted`, `unchanged` or `rejected`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    /// Why moru.gg rejected it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// A batch ready to go, with its job's languages.
struct Made {
    source: String,
    target: String,
    batch: Batch,
}

impl Record {
    fn load(dir: &Path) -> Result<Record, String> {
        Ok(read_json(&dir.join(FILE))?.unwrap_or_default())
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        write_json(&dir.join(FILE), self)
    }

    fn waiting(&self) -> bool {
        self.picks_due || !self.fixes.is_empty() || self.pending.is_some()
    }

    fn summary(&self) -> Option<ProposalSummary> {
        let sent: usize = self.sent.iter().map(|batch| batch.terms.len()).sum();
        let accepted = self.sent.iter().map(|batch| batch.accepted).sum();
        let waiting = self.fixes.len() + self.pending.as_ref().map_or(0, |batch| batch.terms.len());
        (sent + waiting > 0).then_some(ProposalSummary {
            sent,
            accepted,
            waiting,
        })
    }

    /// Whether this reading of the person's went already or is on its way.
    fn carries(&self, fix: &Proposal) -> bool {
        let same = |source: &str, target: &str, scope: &[String], origin| {
            origin == ProposalOrigin::Review
                && target == fix.target
                && scope == fix.key_scope.as_slice()
                && source.to_lowercase() == fix.source.to_lowercase()
        };
        self.pending
            .iter()
            .flat_map(|batch| &batch.terms)
            .any(|term| same(&term.source, &term.target, &term.key_scope, term.origin))
            || self
                .sent
                .iter()
                .flat_map(|batch| &batch.terms)
                .any(|term| same(&term.source, &term.target, &term.key_scope, term.origin))
    }
}

impl Sent {
    fn of(batch: Batch, outcome: Result<GlossaryProposalReceipt, WebError>) -> Sent {
        let at_ms = now_ms();
        match outcome {
            Ok(receipt) => Sent {
                at_ms,
                accepted: receipt.accepted,
                refused: None,
                terms: batch
                    .terms
                    .into_iter()
                    .zip(receipt.results)
                    .map(|(term, result)| {
                        SentTerm::of(
                            term,
                            Some(status_name(result.status)),
                            result.error.map(rejection_name),
                        )
                    })
                    .collect(),
            },
            Err(error) => Sent {
                at_ms,
                accepted: 0,
                refused: Some(match error {
                    WebError::Http { status, .. } => format!("http {status}"),
                    _ => "invalid".to_owned(),
                }),
                terms: batch
                    .terms
                    .into_iter()
                    .map(|term| SentTerm::of(term, None, None))
                    .collect(),
            },
        }
    }
}

impl SentTerm {
    fn of(term: Proposal, status: Option<&str>, error: Option<&str>) -> SentTerm {
        SentTerm {
            source: term.source,
            target: term.target,
            key_scope: term.key_scope,
            origin: term.origin,
            status: status.map(str::to_owned),
            error: error.map(str::to_owned),
        }
    }
}

impl Workbench {
    /// Whether a job's terms may go to moru.gg: the person takes part, and
    /// the job publishes, as reports require. A private job's terms stay, and
    /// so do a map's: nothing of its own text goes out.
    pub(super) fn proposes(&self, job: &JobDir) -> bool {
        self.settings().propose_terms
            && self.web_origin().is_some()
            && !self.is_example(job)
            && !self.is_mock(job)
            && !job.record.options.map
            && self.publishes(job)
    }

    /// Published, or approved to publish when it finished.
    fn publishes(&self, job: &JobDir) -> bool {
        (job.record.options.auto_publish && self.settings().auto_upload)
            || self.receipt(job).is_ok_and(|receipt| receipt.is_some())
    }

    /// A job completed or got published: its picks go with the next batch,
    /// once.
    pub(crate) fn propose_finished(&self, job: &JobDir) -> Result<(), String> {
        if job.record.state != JobState::Completed || !self.proposes(job) {
            return Ok(());
        }
        let _records = lock(&self.0.proposals.records);
        let mut record = Record::load(&job.dir)?;
        if record.picks_due || record.picked {
            return Ok(());
        }
        record.picks_due = true;
        record.save(&job.dir)
    }

    /// A term replacement the person applied in review: they stand behind
    /// that reading of the job's glossary on `rows`.
    pub(crate) fn propose_reviewed(
        &self,
        job: &JobDir,
        term: &ReviewTerm,
        rows: &[RowId],
    ) -> Result<(), String> {
        let rows: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| (row.file.as_str(), row.key.as_str()))
            .collect();
        self.record_fix(job, &term.source, &term.target, &term.key_scope, &rows)
    }

    fn record_fix(
        &self,
        job: &JobDir,
        source: &str,
        target: &str,
        key_scope: &[String],
        rows: &[(&str, &str)],
    ) -> Result<(), String> {
        if job.record.state != JobState::Completed || !self.proposes(job) {
            return Ok(());
        }
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let glossary = job.load_glossary(&pair).map_err(detail)?;
        let rules = glossary
            .as_ref()
            .map_or(&[][..], |glossary| glossary.rules());
        let fix = propose::review_fix(
            source,
            target,
            key_scope,
            rows.iter().copied(),
            rules,
            &job.record.target,
        );
        let _records = lock(&self.0.proposals.records);
        let mut record = Record::load(&job.dir)?;
        // The person's latest reading of a term is the one they stand behind,
        // even when it is one moru.gg already has.
        let before = record.fixes.len();
        record
            .fixes
            .retain(|older| !older.is_term(source, key_scope));
        match fix {
            Some(fix) if !record.carries(&fix) => record.fixes.push(fix),
            _ if record.fixes.len() == before => return Ok(()),
            _ => {}
        }
        record.save(&job.dir)
    }

    /// The line a job's history shows.
    pub(crate) fn term_proposals(&self, job: &JobDir) -> Option<ProposalSummary> {
        Record::load(&job.dir).ok()?.summary()
    }

    /// Send what waits in every job, the longest waiting first, and return
    /// the jobs whose line moved. The first answer that means "later" —
    /// offline, rate limited, a sign-in to renew, a site without the route —
    /// ends the round with everything kept.
    pub async fn send_term_proposals(&self) -> Result<Vec<ProposalUpdate>, String> {
        let _sending = self.0.proposals.sending.lock().await;
        if !self.settings().propose_terms || self.web_origin().is_none() {
            return Ok(Vec::new());
        }
        let this = self.clone();
        let waiting = blocking(move || this.waiting_jobs()).await?;
        if waiting.is_empty() {
            return Ok(Vec::new());
        }
        // An unreadable keychain keeps everything for later rather than
        // sending the person's fixes as someone else's.
        let Ok(token) = self.web_token().await else {
            return Ok(Vec::new());
        };
        let web = self.web_client(token)?;
        let installation = lock(&self.0.preferences).installation_id;
        let cancel = CancellationToken::new();
        let mut updates = Vec::new();
        for id in waiting {
            if !self.settings().propose_terms {
                break;
            }
            let this = self.clone();
            let job = id.clone();
            let made = match blocking(move || this.make_batch(&job)).await {
                Ok(Some(made)) => made,
                Ok(None) => continue,
                Err(error) => {
                    // A review in progress holds the job; the next round asks again.
                    eprintln!("warning: term proposals of job {id} were not prepared: {error}");
                    continue;
                }
            };
            let outcome = web
                .submit_terms(&request(installation, &made), &cancel)
                .await;
            let later = outcome.as_ref().err().is_some_and(retry_later);
            let this = self.clone();
            let job = id.clone();
            let made_ms = made.batch.made_ms;
            match blocking(move || this.settle_batch(&job, made_ms, outcome)).await {
                Ok(term_proposals) => updates.push(ProposalUpdate { id, term_proposals }),
                Err(error) => {
                    eprintln!("warning: term proposals of job {id} were not saved: {error}")
                }
            }
            if later {
                break;
            }
        }
        Ok(updates)
    }

    /// Jobs with something to send, the longest untouched record first.
    fn waiting_jobs(&self) -> Result<Vec<String>, String> {
        let mut found = Vec::new();
        for entry in fs::read_dir(self.jobs_dir()).map_err(detail)? {
            let Ok(entry) = entry else { continue };
            let Some(id) = entry
                .file_name()
                .to_str()
                .filter(|id| safe_id(id))
                .map(str::to_owned)
            else {
                continue;
            };
            let path = entry.path().join(FILE);
            if let Ok(Some(record)) = read_json::<Record>(&path)
                && record.waiting()
            {
                let since = fs::metadata(&path)
                    .and_then(|meta| meta.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                found.push((since, id));
            }
        }
        found.sort();
        Ok(found.into_iter().map(|(_, id)| id).collect())
    }

    /// The job's batch on its way, made now from its picks and fixes when
    /// there is none. `None` when nothing is left to send.
    fn make_batch(&self, id: &str) -> Result<Option<Made>, String> {
        let job = self.open_job(id)?;
        if !self.proposes(&job) {
            return Ok(None);
        }
        let _records = lock(&self.0.proposals.records);
        let mut record = Record::load(&job.dir)?;
        if record.pending.is_none() && (record.picks_due || !record.fixes.is_empty()) {
            let picks = if record.picks_due {
                self.picks(&job)?
            } else {
                Vec::new()
            };
            let fixes: Vec<Proposal> = record
                .fixes
                .drain(..record.fixes.len().min(propose::MAX_BATCH))
                .collect();
            let terms = propose::batch(fixes, picks);
            record.picked |= record.picks_due;
            record.picks_due = false;
            if !terms.is_empty() {
                record.pending = Some(new_batch(&job, terms));
            }
            record.save(&job.dir)?;
        }
        Ok(record.pending.map(|batch| Made {
            source: job.record.source,
            target: job.record.target,
            batch,
        }))
    }

    /// The decisions of the job's term desk that recur in its source text.
    fn picks(&self, job: &JobDir) -> Result<Vec<Proposal>, String> {
        let ledger = job.ledger().map_err(detail)?;
        if ledger.is_empty() {
            return Ok(Vec::new());
        }
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let glossary = job.load_glossary(&pair).map_err(detail)?;
        let rules = glossary
            .as_ref()
            .map_or(&[][..], |glossary| glossary.rules());
        let rows = Review::new(job).list(ReviewFilter::All).map_err(detail)?;
        let rows = rows.iter().map(|row| SourceRow {
            file: &row.id.file,
            key: &row.id.key,
            text: &row.source_text,
        });
        Ok(propose::pick(&ledger, rows, rules, &job.record.target, || false).unwrap_or_default())
    }

    /// Keep what moru.gg made of the batch made at `made_ms`; an answer that
    /// means "later" keeps the batch waiting.
    fn settle_batch(
        &self,
        id: &str,
        made_ms: u64,
        outcome: Result<GlossaryProposalReceipt, WebError>,
    ) -> Result<Option<ProposalSummary>, String> {
        if !safe_id(id) {
            return Err("Invalid job ID.".into());
        }
        let dir = self.jobs_dir().join(id);
        let _records = lock(&self.0.proposals.records);
        let mut record = Record::load(&dir)?;
        let answered = record
            .pending
            .as_ref()
            .is_some_and(|batch| batch.made_ms == made_ms)
            && outcome
                .as_ref()
                .err()
                .is_none_or(|error| !retry_later(error));
        if answered && let Some(batch) = record.pending.take() {
            record.sent.push(Sent::of(batch, outcome));
            record.save(&dir)?;
        }
        Ok(record.summary())
    }
}

fn new_batch(job: &JobDir, terms: Vec<Proposal>) -> Batch {
    let pack = pack_identity(Path::new(&job.record.modpack));
    // Without a model of its own, the translation model answered terms.
    let model = job
        .record
        .options
        .terms_model
        .as_deref()
        .unwrap_or(&job.record.model);
    Batch {
        made_ms: now_ms(),
        model: PublicModel::new(model)
            .ok()
            .map(|model| model.as_str().to_owned()),
        modpack_curseforge_id: public_project_id(pack.curseforge_id),
        modpack_version: pack
            .version
            .as_deref()
            .and_then(|version| label(version, 100)),
        terms,
    }
}

/// The request for a batch: the model only when the batch has its votes.
fn request(installation_id: Uuid, made: &Made) -> GlossaryProposalBatch {
    let batch = &made.batch;
    let model = batch
        .terms
        .iter()
        .any(|term| term.origin == ProposalOrigin::Model)
        .then(|| {
            batch
                .model
                .as_deref()
                .and_then(|model| PublicModel::new(model).ok())
        })
        .flatten();
    let mut request = GlossaryProposalBatch {
        installation_id,
        source_lang: Some(made.source.clone()),
        target_lang: made.target.clone(),
        model,
        terms: batch
            .terms
            .iter()
            .map(|term| GlossaryTerm {
                source: term.source.clone(),
                target: term.target.clone(),
                key_scope: term.key_scope.clone(),
                origin: match term.origin {
                    ProposalOrigin::Model => moru_web_client::TermOrigin::Model,
                    ProposalOrigin::Review => moru_web_client::TermOrigin::Review,
                },
                evidence: evidence(term, batch),
            })
            .collect(),
    };
    if serde_json::to_vec(&request).map_or(0, |body| body.len()) > BODY_LIMIT {
        for term in &mut request.terms {
            if let Some(evidence) = &mut term.evidence {
                evidence.keys.clear();
            }
        }
    }
    request
}

fn evidence(term: &Proposal, batch: &Batch) -> Option<TermEvidence> {
    let evidence = TermEvidence {
        modpack_curseforge_id: batch.modpack_curseforge_id,
        modpack_version: batch.modpack_version.clone(),
        mod_id: term.mod_id.clone(),
        keys: term.keys.clone(),
    };
    (evidence.modpack_curseforge_id.is_some()
        || evidence.modpack_version.is_some()
        || evidence.mod_id.is_some()
        || !evidence.keys.is_empty())
    .then_some(evidence)
}

/// Whether moru.gg may take the batch later: it was not reached, was busy or
/// rate limited, wants a fresh sign-in, or does not have the route yet.
fn retry_later(error: &WebError) -> bool {
    match error {
        WebError::Http { status, .. } => matches!(status, 401 | 404 | 408 | 429) || *status >= 500,
        WebError::Network(_)
        | WebError::Timeout(_)
        | WebError::Io { .. }
        | WebError::Cancelled
        | WebError::AuthenticationRequired => true,
        _ => false,
    }
}

fn status_name(status: ProposalStatus) -> &'static str {
    match status {
        ProposalStatus::Created => "created",
        ProposalStatus::Voted => "voted",
        ProposalStatus::Unchanged => "unchanged",
        ProposalStatus::Rejected => "rejected",
    }
}

fn rejection_name(error: ProposalRejection) -> &'static str {
    match error {
        ProposalRejection::Empty => "empty",
        ProposalRejection::TooLong => "too_long",
        ProposalRejection::SameAsSource => "same_as_source",
        ProposalRejection::WrongScript => "wrong_script",
        ProposalRejection::Url => "url",
        ProposalRejection::Placeholder => "placeholder",
        ProposalRejection::FormatCode => "format_code",
        ProposalRejection::ControlChars => "control_chars",
        ProposalRejection::InvalidKeyScope => "invalid_key_scope",
        ProposalRejection::InvalidOrigin => "invalid_origin",
        ProposalRejection::Profanity => "profanity",
        ProposalRejection::VanillaTermExists => "vanilla_term_exists",
        ProposalRejection::TermHidden => "term_hidden",
        ProposalRejection::Conflict => "conflict",
        ProposalRejection::Unknown => "unknown",
    }
}
