//! What a job leaves out ([`moru_translate::scope`]): the choice a scan
//! starts from, what the rest comes to while the person changes it, and the
//! choice a job keeps for its next run.

use std::collections::HashSet;
use std::mem;

use moru_core::scanner::normalize_mod_id;
use moru_translate::budget::Work;
use moru_translate::previous::{self, Previous, Source};
use moru_translate::scope::Unit;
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
    pub(super) scope: Scope,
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
    /// Lines to translate, those an earlier version keeps included.
    pending: usize,
    left_out: LeftView,
    /// What an earlier version's translation keeps of them.
    previous: Option<PreviousPreview>,
    /// What translating the rest comes to with each preset.
    offers: Vec<super::quotes::Offer>,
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
        let mut pictures = mem::take(&mut self.pictures);
        pictures.append(&mut self.left_pictures);
        (self.left_pictures, self.pictures) = pictures
            .into_iter()
            .partition(|picture| options.leaves_out(&picture.file));
        let mut lines = Lines {
            all: parted.files.iter().map(|file| file.source.len()).sum(),
            ..Lines::default()
        };
        for unit in &self.units {
            for file in &unit.files {
                if left.is_empty() || !left.contains([&*unit.root, &*file.path].concat().as_str()) {
                    lines.existing += file.work.existing;
                    lines.pending += file.work.lines;
                }
            }
        }
        self.lines = lines;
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
    pub(super) fn keep_scanned(&self, folder: PathBuf, pair: LangPair, mut scan: Scan) -> Scanned {
        let scope = self.first_scope(&folder, &pair, &scan);
        scan.rescope(Some(&scope));
        Scanned {
            folder,
            pair,
            scan,
            scope,
            previous: None,
        }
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

    /// The start page's numbers with `scope` left out of the selected pack,
    /// and for a map with the lines of moru.gg's translation `shared` kept.
    pub async fn scope_preview(
        &self,
        source: String,
        target: String,
        scope: Scope,
        shared: Option<String>,
    ) -> Result<ScopePreview, String> {
        let pair = pair(source, target)?;
        let selection = self.selection()?;
        let patch = match &shared {
            Some(id) if selection.metadata.map => Some(self.map_patch(id).await?),
            _ => None,
        };
        let this = self.clone();
        blocking(move || {
            let mut kept = lock(&this.0.scanned);
            let scanned = this.scanned(&mut kept, &selection.path, &pair)?;
            scanned.scope = scope.normalized();
            scanned.scan.rescope(Some(&scanned.scope));
            if selection.metadata.map {
                scanned.previous =
                    patch.map(|patch| crate::maps::kept_of(&patch, &scanned.scan, &pair));
            }
            Ok(this.preview(scanned))
        })
        .await
    }

    /// What `read` makes of the kept scan of `folder`.
    pub(crate) fn with_scan<T>(
        &self,
        folder: &Path,
        pair: &LangPair,
        read: impl FnOnce(&Scan) -> T,
    ) -> Result<T, String> {
        let mut kept = lock(&self.0.scanned);
        Ok(read(&self.scanned(&mut kept, folder, pair)?.scan))
    }

    fn preview(&self, scanned: &Scanned) -> ScopePreview {
        let scan = &scanned.scan;
        let (files, entries, existing, pending) = scan.counts();
        let previous = scanned.previous.as_ref();
        ScopePreview {
            scope: scanned.scope.clone(),
            files,
            entries,
            existing,
            pending,
            left_out: (&scan.left_out).into(),
            previous: previous.and_then(|previous| {
                let reused = scan.kept_by(previous, &scanned.pair.target);
                (reused > 0).then(|| PreviousPreview {
                    reused,
                    translate: pending - reused,
                    sources: previous.sources.clone(),
                })
            }),
            offers: self.offers(scan, &scanned.pair, previous),
        }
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
            *kept = Some(self.keep_scanned(folder.to_owned(), pair.clone(), scan));
        }
        Ok(kept.as_mut().expect("kept above"))
    }

    /// [`Workbench::previous_translation`] over the kept scan of `folder`.
    pub(super) fn preview_previous(
        &self,
        folder: &Path,
        pair: &LangPair,
        sources: &[Source],
    ) -> Result<Option<ScopePreview>, String> {
        let mut kept = lock(&self.0.scanned);
        let scanned = self.scanned(&mut kept, folder, pair)?;
        let naming = previous::naming(&path_text(folder), pair, scanned.scan.version.as_deref());
        // Over the whole pack, so what is put back later finds its rows too.
        scanned.previous = Previous::decide(sources, scanned.scan.everything(), &naming, || false);
        Ok(Some(self.preview(scanned)).filter(|preview| preview.previous.is_some()))
    }

    /// The pack of a job that is not running, by mod and kind.
    pub async fn job_scope(&self, id: String) -> Result<JobScope, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease_to_change(&id)?;
            let job = this.open_job(&id)?;
            let scan = this.scan_job(&job, job.record.options.scope.as_ref())?;
            Ok(JobScope {
                pending: lines_left(&job, &scan)?,
                scope: job.record.options.scope.unwrap_or_default(),
                left_out: (&scan.left_out).into(),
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
            let _lease = this.lease_to_change(&id)?;
            let mut job = this.open_job(&id)?;
            if this.is_mock(&job) {
                return Err("A scripted test job keeps what it started with.".into());
            }
            let scope = scope.normalized();
            let before = job.record.options.scope.clone().unwrap_or_default();
            if scope == before {
                return this.view(&job, true);
            }
            let scan = this.scan_job(&job, Some(&scope))?;
            require_files(&scan)?;
            if job.record.state == JobState::Completed && lines_left(&job, &scan)? > 0 {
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
}

/// Lines a run of `job` over `scan` would still send.
fn lines_left(job: &JobDir, scan: &Scan) -> Result<usize, String> {
    let work = Work::left(job, &scan.files, &scan.scenes, false).map_err(detail)?;
    Ok(work.rows)
}

#[cfg(test)]
mod tests;
