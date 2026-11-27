//! Deleting jobs: one native question for the whole request, then each job
//! folder leaves the list in one step and is removed behind it.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use moru_core::golden::is_link;
use moru_llm::batch::{BatchState, Lookup};
use moru_translate::job::{RemoteRecord, now_ms};
use moru_translate::{JobState, TranslationModel, TransportPolicy};
use serde::Serialize;
use url::Url;
use uuid::Uuid;

use crate::locations::Notes;
use crate::prompts::{self, Lang};
use crate::{Held, Lease, Workbench, blocking, detail, safe_id};

/// A job folder on its way out. The name fails `safe_id`, so the job list
/// never shows it.
const TOMBSTONE: &str = ".deleting-";

#[derive(Debug, Serialize)]
pub struct JobDeletion {
    deleted: Vec<String>,
    refused: Vec<Refusal>,
    /// Deleted jobs whose batches still out could not be cancelled: they
    /// may still run and be billed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remote_left: Vec<RemoteLeft>,
}

/// A deleted job's batches the provider may still run, and why: `batches`
/// a cancel did not reach, and `unverified` ones a lookup adopted by their
/// size and time, never cancelled because they may be someone else's.
#[derive(Debug, Serialize)]
struct RemoteLeft {
    id: String,
    batches: usize,
    #[serde(skip_serializing_if = "is_zero")]
    unverified: usize,
    detail: String,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// What cancelling one job's batches left running: the last failure, and
/// the batches never cancelled because they may be someone else's.
#[derive(Default)]
struct Left {
    failed: Option<String>,
    unverified: usize,
}

/// A job left in place, and why.
#[derive(Debug, Serialize)]
struct Refusal {
    id: String,
    reason: Reason,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    /// Not a job folder the app owns: a bad id, a link, a file, a bad record.
    Invalid,
    /// Already gone.
    Missing,
    /// Translating or retranslating rows, here or in another app on the
    /// same data.
    Running,
    /// Other work in this app holds the job: an export, a publication, a
    /// review.
    Busy,
    /// Its translation is in its instance; its backup is the only way back,
    /// so it goes only after undo.
    Applied,
    /// Reading or moving the folder failed.
    Failed,
}

/// A job that may go. Its lease and lock keep every other piece of work off
/// it, in this app and others, until it is gone or the question is declined.
struct Deletable {
    lease: Lease,
    id: String,
    dir: PathBuf,
    state: JobState,
    published: bool,
    /// Keyed while the folder is still in place: the key covers its identity.
    notes: Option<Notes>,
    /// The job's model, its slow-mode submissions still open, and every
    /// batch id its journal names, so a lookup never takes one of them for
    /// a lost submission's batch.
    model: String,
    remote: Vec<RemoteRecord>,
    known: Vec<String>,
}

impl Workbench {
    /// Delete jobs after one native question with their numbers. A job that
    /// cannot go is refused with a reason and the rest still go; declining
    /// deletes nothing. The modpack, exports the person saved elsewhere, the
    /// memory, the glossary and packs on the site stay as they are.
    pub async fn delete_jobs(&self, ids: Vec<String>) -> Result<JobDeletion, String> {
        let this = self.clone();
        let (targets, mut refused, bytes) = blocking(move || {
            let (targets, refused) = this.deletable(ids);
            let bytes = disk_size(targets.iter().map(|target| target.dir.as_path()));
            Ok((targets, refused, bytes))
        })
        .await?;
        if targets.is_empty() {
            return Ok(JobDeletion {
                deleted: Vec::new(),
                refused,
                remote_left: Vec::new(),
            });
        }
        let jobs = |state| targets.iter().filter(|job| job.state == state).count();
        let site = self
            .web_origin()
            .and_then(|origin| Url::parse(origin).ok())
            .and_then(|url| {
                let host = url.host_str()?;
                Some(
                    url.port()
                        .map_or(host.to_owned(), |port| format!("{host}:{port}")),
                )
            });
        let mut confirmed_batches = 0;
        let mut unverified_batches = 0;
        let mut pending_submissions = 0;
        for record in targets.iter().flat_map(|job| &job.remote) {
            match (record.found, &record.id) {
                (true, _) => unverified_batches += 1,
                (false, None) => pending_submissions += 1,
                (false, Some(_)) => confirmed_batches += 1,
            }
        }
        let (title, message) = prompts::delete_jobs(
            Lang::of(&self.settings().ui_locale),
            &prompts::JobsToDelete {
                paused: jobs(JobState::Paused),
                completed: jobs(JobState::Completed),
                cancelled: jobs(JobState::Cancelled),
                published: targets.iter().filter(|job| job.published).count(),
                site: site.as_deref(),
                bytes,
                confirmed_batches,
                unverified_batches,
                pending_submissions,
            },
        );
        self.approve(title, message).await?;
        // Batches still out stop before their journal goes; a job whose
        // route or key is gone goes anyway, and the result says so.
        let mut remote_left = Vec::new();
        for target in targets.iter().filter(|job| !job.remote.is_empty()) {
            // A batch only a lookup by size and time tied to the job may be
            // someone else's: it is never cancelled.
            let (unverified, open): (Vec<_>, Vec<_>) = target
                .remote
                .iter()
                .cloned()
                .partition(|record| record.found);
            let mut left = Left {
                unverified: unverified.len(),
                ..Left::default()
            };
            if !open.is_empty() {
                self.cancel_remote(&target.model, &open, &target.known, &mut left)
                    .await;
            }
            if left.failed.is_some() || left.unverified > 0 {
                remote_left.push(RemoteLeft {
                    id: target.id.clone(),
                    batches: if left.failed.is_some() {
                        open.len() - (left.unverified - unverified.len())
                    } else {
                        0
                    },
                    unverified: left.unverified,
                    detail: left.failed.unwrap_or_default(),
                });
            }
        }
        let this = self.clone();
        blocking(move || {
            let mut deleted = Vec::with_capacity(targets.len());
            for mut target in targets {
                match this.bury(&mut target) {
                    Ok(()) => {
                        this.0.review_approvals.forget(&target.id);
                        deleted.push(target.id);
                    }
                    Err((reason, detail)) => refused.push(Refusal {
                        id: target.id,
                        reason,
                        detail,
                    }),
                }
            }
            Ok(JobDeletion {
                deleted,
                refused,
                remote_left,
            })
        })
        .await
    }

    fn deletable(&self, ids: Vec<String>) -> (Vec<Deletable>, Vec<Refusal>) {
        let mut seen = HashSet::with_capacity(ids.len());
        let (mut targets, mut refused) = (Vec::new(), Vec::new());
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            match self.deletable_job(&id) {
                Ok(target) => targets.push(target),
                Err((reason, detail)) => refused.push(Refusal { id, reason, detail }),
            }
        }
        (targets, refused)
    }

    fn deletable_job(&self, id: &str) -> Result<Deletable, (Reason, Option<String>)> {
        if !safe_id(id) {
            return Err((Reason::Invalid, None));
        }
        // The lease runs, exports, publications and reviews take, with the
        // job's lock that other apps on the same data take too.
        let lease = self.try_lease(id, None, true).map_err(|held| match held {
            Held::Here { runs: true } | Held::Elsewhere => (Reason::Running, None),
            Held::Here { runs: false } => (Reason::Busy, None),
            Held::Failed(error) => (Reason::Failed, Some(error)),
        })?;
        match fs::symlink_metadata(self.jobs_dir().join(id)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err((Reason::Missing, None));
            }
            Err(error) => return Err((Reason::Failed, Some(detail(error)))),
            Ok(info) if !info.is_dir() || is_link(&info) => return Err((Reason::Invalid, None)),
            Ok(_) => {}
        }
        let job = self
            .open_job(id)
            .map_err(|error| (Reason::Invalid, Some(error)))?;
        // Counted, not stored: with the lock here nothing runs the job, so a
        // stored `Running` is a run that ended with its app.
        let state = match job.record.state {
            JobState::Running => JobState::Paused,
            state => state,
        };
        // Under the lease: no apply or undo of this job runs meanwhile.
        if self.has_apply(&job) {
            return Err((Reason::Applied, None));
        }
        let published = matches!(self.receipt(&job), Ok(Some(_)))
            || self.publication_pending(&job).unwrap_or(false);
        Ok(Deletable {
            lease,
            id: id.to_owned(),
            notes: Notes::new(self, &job).ok(),
            // Unreadable, the journal has nothing this app could cancel.
            remote: job.checkpoint.open_remote().unwrap_or_default(),
            known: job.checkpoint.remote_batch_ids().unwrap_or_default(),
            model: job.record.model.clone(),
            dir: job.dir,
            state,
            published,
        })
    }

    /// Cancel a job's batches still out at the provider. A submission whose
    /// answer was lost is looked up first; one with no batch after the
    /// lookup window never went out, and one a lookup can tie to it only by
    /// size and time stays running, counted in `left.unverified`. Each
    /// provider call has its own deadline; the last failure is
    /// `left.failed`.
    async fn cancel_remote(
        &self,
        model: &str,
        open: &[RemoteRecord],
        known: &[String],
        left: &mut Left,
    ) {
        let remote = match self.load_model(model).await {
            Ok(client) => client.batches(),
            Err(error) => {
                left.failed = Some(error);
                return;
            }
        };
        let Some(remote) = remote else {
            left.failed = Some("This model's route has no batch endpoint now.".to_owned());
            return;
        };
        let window = u64::try_from(TransportPolicy::default().slow_lookup_window.as_millis())
            .unwrap_or(u64::MAX);
        for record in open {
            let id = match &record.id {
                Some(id) => id.clone(),
                None => {
                    let known: Vec<String> =
                        known.iter().chain(&record.rejected).cloned().collect();
                    let lookup = Lookup {
                        tag: &record.intent,
                        requests: record.custom_ids.len() as u64,
                        after: record.after.as_deref(),
                        created_by_ms: record.listed_ms.map(|at| at.saturating_add(window)),
                        known: &known,
                    };
                    match remote.find(&lookup).await {
                        // Only OpenAI's tag proves whose a batch is.
                        Ok(Some(status))
                            if status.tag.as_deref() == Some(record.intent.as_str()) =>
                        {
                            status.id
                        }
                        Ok(Some(_)) => {
                            left.unverified += 1;
                            continue;
                        }
                        Ok(None) if now_ms() >= record.submitted_ms.saturating_add(window) => {
                            continue;
                        }
                        Ok(None) => {
                            left.failed =
                                Some("A submission may still reach the provider.".to_owned());
                            continue;
                        }
                        Err(error) => {
                            left.failed = Some(error.message);
                            continue;
                        }
                    }
                }
            };
            if let Err(error) = remote.cancel(&id).await {
                // An ended batch has nothing left to cancel.
                match remote.status(&id).await {
                    Ok(status) if status.state == BatchState::Ended => {}
                    _ => left.failed = Some(error.message),
                }
            }
        }
    }

    /// Take the folder out of the list in one step, then remove it, holding
    /// the job's lock throughout. What cannot be removed now (a file still
    /// open on Windows) stays hidden and goes at the next start.
    fn bury(&self, target: &mut Deletable) -> Result<(), (Reason, Option<String>)> {
        let info =
            fs::symlink_metadata(&target.dir).map_err(|e| (Reason::Failed, Some(detail(e))))?;
        if !info.is_dir() || is_link(&info) {
            return Err((Reason::Invalid, None));
        }
        let tombstone = self.jobs_dir().join(format!(
            "{TOMBSTONE}{}-{}",
            target.id,
            Uuid::new_v4().simple()
        ));
        fs::rename(&target.dir, &tombstone).map_err(|e| (Reason::Failed, Some(detail(e))))?;
        // The job is gone either way; a note left behind can never match
        // another job, whose folder has its own identity.
        if let Some(notes) = &target.notes {
            let _ = notes.remove();
        }
        let _ = fs::remove_dir_all(&tombstone);
        target.lease.remove_lock();
        Ok(())
    }
}

/// Remove what earlier deletions left behind. Quiet: a folder still in use
/// waits for the next start.
pub(crate) fn sweep_deleted(jobs: &Path) {
    let Ok(entries) = fs::read_dir(jobs) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(TOMBSTONE))
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Bytes in the folders, without following links; `None` when counting
/// would keep the question waiting.
fn disk_size<'a>(dirs: impl Iterator<Item = &'a Path>) -> Option<u64> {
    const MAX_ENTRIES: usize = 100_000;
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut stack: Vec<PathBuf> = dirs.map(Path::to_owned).collect();
    let (mut entries, mut total) = (0, 0_u64);
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).ok()? {
            entries += 1;
            if entries > MAX_ENTRIES || Instant::now() > deadline {
                return None;
            }
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                total = total.saturating_add(entry.metadata().ok()?.len());
            }
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests;
