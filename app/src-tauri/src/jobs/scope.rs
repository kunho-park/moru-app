//! What a job leaves out ([`moru_translate::scope`]): the choice a scan
//! starts from, what the rest comes to while the person changes it, and the
//! choice a job keeps for its next run.

use std::collections::HashSet;
use std::mem;

use moru_core::scanner::normalize_mod_id;
use moru_translate::previous::{self, Previous, Source};
use moru_translate::scope::{FileWork, Unit};
use moru_translate::{LeftOut, Scope};

use super::*;
use crate::locations::identity::pack_identity;

const NEEDS_RUN: &str = "scope-needs-run: This would translate more. Start it with its price.";

/// The scan the start page shows, kept so a changed choice costs no new
/// scan. A job scans the pack again before it sends anything.
pub(crate) struct Scanned {
    folder: PathBuf,
    pair: LangPair,
    pub(super) scan: Scan,
    /// What an earlier version's translation keeps, over the whole pack.
    previous: Option<Previous>,
}

/// The parts left out, for a person: files, and lines a run would translate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct LeftView {
    pub(crate) files: usize,
    pub(crate) lines: usize,
}

impl From<&LeftOut> for LeftView {
    fn from(left: &LeftOut) -> Self {
        Self {
            files: left.files,
            lines: left.lines,
        }
    }
}

/// What the start row shows for one choice of what to leave out.
#[derive(Serialize)]
pub struct ScopePreview {
    scope: Scope,
    files: usize,
    entries: usize,
    existing: usize,
    pending: usize,
    left_out: LeftView,
    offers: Vec<super::quotes::Offer>,
    previous: Option<PreviousPreview>,
}

/// A job's pack by mod and kind, with what the job leaves out of it.
#[derive(Serialize)]
pub struct JobScope {
    scope: Scope,
    units: Vec<Unit>,
    left_out: LeftView,
    /// Lines a resumed run would send with this choice.
    pending: usize,
}

impl ScanWork {
    fn add(&mut self, work: &FileWork) {
        let bytes = work.bytes + work.lines * LINE_FRAMING;
        self.existing += work.existing;
        self.pending += work.lines;
        self.batches += work
            .lines
            .div_ceil(DEFAULT_BATCH_SIZE)
            .max(bytes.div_ceil(DEFAULT_MAX_BATCH_CHARS));
        self.bytes += bytes;
    }
}

impl Scan {
    /// Leave out what `scope` says and nothing else.
    pub(crate) fn rescope(&mut self, scope: Option<&Scope>) {
        let mut files = mem::take(&mut self.files);
        files.append(&mut self.left);
        let mut unsupported = mem::take(&mut self.unsupported);
        unsupported.append(&mut self.left_unsupported);
        let mut options = JobOptions {
            scope: scope.cloned(),
            ..JobOptions::default()
        };
        let parted =
            moru_translate::scope::part(&self.mods, &self.target, &mut options, files, unsupported);
        let left: HashSet<&str> = parted.left.iter().map(|file| file.path.as_str()).collect();
        let mut work = ScanWork {
            entries: parted.files.iter().map(|file| file.source.len()).sum(),
            ..ScanWork::default()
        };
        for unit in &self.units {
            for file in &unit.files {
                if left.is_empty() || !left.contains([&*unit.root, &*file.path].concat().as_str()) {
                    work.add(&file.work);
                }
            }
        }
        self.work = work;
        self.files = parted.files;
        self.unsupported = parted.unsupported;
        self.left = parted.left;
        self.left_unsupported = parted.left_unsupported;
        self.left_out = options.left_out;
    }

    /// Every scanned file, whatever the job leaves out.
    pub(super) fn everything(&self) -> impl Iterator<Item = &LaneFile> {
        self.files.iter().chain(&self.left)
    }
}

impl Workbench {
    /// `scan` as the start page keeps it, with the scope it starts from.
    pub(super) fn keep_scanned(
        &self,
        folder: PathBuf,
        pair: LangPair,
        mut scan: Scan,
    ) -> (Scanned, Scope) {
        let scope = self.first_scope(&folder, &pair, &scan);
        scan.rescope(Some(&scope));
        let scanned = Scanned {
            folder,
            pair,
            scan,
            previous: None,
        };
        (scanned, scope)
    }

    /// What a new job of the pack leaves out unless the person says
    /// otherwise: what its latest job did, else the mods the settings leave
    /// out of every pack.
    pub(super) fn first_scope(&self, folder: &Path, pair: &LangPair, scan: &Scan) -> Scope {
        let latest = self
            .jobs_of_pack(folder, &pack_identity(folder), |job| {
                job.options.scope.is_some()
                    && job.source.eq_ignore_ascii_case(&pair.source)
                    && job.target.eq_ignore_ascii_case(&pair.target)
            })
            .into_iter()
            .max_by_key(|(job, _)| job.record.created_ms)
            .and_then(|(job, _)| job.record.options.scope);
        latest.unwrap_or_else(|| {
            let skip: HashSet<String> = self
                .settings()
                .translation
                .skip_mods
                .iter()
                .map(|id| normalize_mod_id(id))
                .collect();
            Scope {
                mods: scan
                    .units
                    .iter()
                    .flat_map(|unit| &unit.ids)
                    .filter(|id| skip.contains(*id))
                    .cloned()
                    .collect(),
                ..Scope::default()
            }
        })
    }

    /// The start page's numbers with `scope` left out of the selected pack.
    pub async fn scope_preview(
        &self,
        source: String,
        target: String,
        scope: Scope,
    ) -> Result<ScopePreview, String> {
        let pair = pair(source, target)?;
        let folder = self.selection()?.path;
        let this = self.clone();
        blocking(move || {
            let mut kept = lock(&this.0.scanned);
            let scanned = this.scanned(&mut kept, &folder, &pair)?;
            let scope = scope.normalized();
            scanned.scan.rescope(Some(&scope));
            let (files, entries, existing, pending) = scanned.scan.counts();
            let offers = this.offers(&scanned.scan, &scanned.pair);
            Ok(ScopePreview {
                files,
                entries,
                existing,
                pending,
                left_out: (&scanned.scan.left_out).into(),
                offers,
                previous: this.previous_preview(scanned),
                scope,
            })
        })
        .await
    }

    /// What the earlier translation in `scanned` keeps of its scope; `None`
    /// when it keeps nothing.
    fn previous_preview(&self, scanned: &mut Scanned) -> Option<PreviousPreview> {
        let previous = scanned.previous.as_ref()?;
        scanned.scan.leave_out(previous, &scanned.pair.target);
        let (reused, translate) = (scanned.scan.work.reused, scanned.scan.work.pending);
        (reused > 0).then(|| {
            PreviousPreview::new(
                reused,
                translate,
                previous.sources.clone(),
                self.offers(&scanned.scan, &scanned.pair),
            )
        })
    }

    /// The kept scan of `folder`, made now when the last one was of another
    /// pack or pair, or a run took its place.
    fn scanned<'a>(
        &self,
        kept: &'a mut Option<Scanned>,
        folder: &Path,
        pair: &LangPair,
    ) -> Result<&'a mut Scanned, String> {
        let fits = kept
            .as_ref()
            .is_some_and(|scanned| scanned.folder == folder && scanned.pair == *pair);
        if !fits {
            let scan = self
                .scan_current(folder, pair, None, None, &|_| {})?
                .expect("uninterrupted scan");
            *kept = Some(self.keep_scanned(folder.to_owned(), pair.clone(), scan).0);
        }
        Ok(kept.as_mut().expect("kept above"))
    }

    /// [`Workbench::previous_translation`] over the kept scan of `folder`.
    pub(super) fn preview_previous(
        &self,
        folder: &Path,
        pair: &LangPair,
        sources: &[Source],
    ) -> Result<Option<PreviousPreview>, String> {
        let mut kept = lock(&self.0.scanned);
        let scanned = self.scanned(&mut kept, folder, pair)?;
        let naming = previous::naming(&path_text(folder), pair, scanned.scan.version.as_deref());
        // Over the whole pack, so what is put back later finds its rows too.
        scanned.previous = Previous::decide(sources, scanned.scan.everything(), &naming, || false);
        Ok(self.previous_preview(scanned))
    }

    /// The pack of a job that is not running, by mod and kind.
    pub async fn job_scope(&self, id: String) -> Result<JobScope, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease(&id, None)?;
            let job = this.open_job(&id)?;
            let scan = this.scan_job(&job, job.record.options.scope.as_ref())?;
            let left = this.rest_of(&job, &scan)?;
            Ok(JobScope {
                scope: job.record.options.scope.unwrap_or_default(),
                left_out: (&scan.left_out).into(),
                pending: left.pending,
                units: scan.units,
            })
        })
        .await
    }

    /// Change what a job leaves out. One that stopped keeps it for its next
    /// run. A finished one stays finished: it can leave more out, or take
    /// back what is translated already, and anything else is a run of its
    /// own, with a price ([`Workbench::resume_job`]).
    pub async fn set_job_scope(&self, id: String, scope: Scope) -> Result<Job, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease(&id, None)?;
            let mut job = this.open_job(&id)?;
            if this.is_mock(&job) {
                return Err("A scripted test job keeps what it started with.".into());
            }
            if job.record.state == JobState::Cancelled {
                return Err("A stopped job cannot run again.".into());
            }
            let scope = scope.normalized();
            let before = job.record.options.scope.clone().unwrap_or_default();
            if scope == before {
                return this.view(&job, true);
            }
            let scan = this.scan_job(&job, Some(&scope))?;
            require_files(&scan)?;
            if job.record.state == JobState::Completed
                && this.rest_of(&job, &scan)?.pending > 0
            {
                return Err(NEEDS_RUN.into());
            }
            job.record.options.scope = Some(scope);
            job.record.options.left_out = scan.left_out;
            job.record.updated_ms = now_ms();
            job.save().map_err(detail)?;
            this.view(&job, true)
        })
        .await
    }

    pub(super) fn scan_job(&self, job: &JobDir, scope: Option<&Scope>) -> Result<Scan, String> {
        self.check_bound_instance(job)?;
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let folder = Path::new(&job.record.modpack);
        Ok(self
            .scan_current(folder, &pair, scope, None, &|_| {})?
            .expect("uninterrupted scan"))
    }

    /// What a run of `job` over `scan` would still send.
    fn rest_of(&self, job: &JobDir, scan: &Scan) -> Result<ScanWork, String> {
        let previous = Previous::load(&job.dir)
            .map_err(detail)?
            .unwrap_or_default();
        let journal = job
            .checkpoint
            .exists()
            .then(|| job.checkpoint.load())
            .flatten();
        Ok(scan.rest(job, &previous, journal.as_ref()))
    }
}

#[cfg(test)]
mod tests;
