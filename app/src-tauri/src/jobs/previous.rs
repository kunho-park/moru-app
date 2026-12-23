//! Where a job's previous-version translation comes from
//! ([`moru_translate::previous`]), tried in this order: a finished job of
//! this app for another version of the pack, the newest moru.gg translation
//! of an older version, and, when neither has a lock, an older version's
//! folder with its translation installed — how v1 compared old and new.

use std::cmp::Reverse;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::LangPair;
use moru_core::lock::{self, Lock};
use moru_core::scanner::ScanProgress;
use moru_translate::previous::{self, Kind, Previous, Source, Taken};
use moru_translate::{JobControl, JobDir, JobRecord, JobState, LaneFile};
use moru_web_client::{CancellationToken, WebClient};
use serde::Serialize;
use tokio::runtime::Handle;

use super::{Scan, ScopePreview};
use crate::existing::{release, same_release};
use crate::locations::identity::{PackIdentity, pack_identity, version};
use crate::{InstanceMetadata, VERSION, Workbench, blocking, canonical_dir, path_text, safe_id};

#[cfg(test)]
mod tests;

/// How long a lock download may take before the run goes on without it.
const LOCK_WAIT: Duration = Duration::from_secs(90);
/// The check and the start of a job usually ask for the same lock.
const LOCK_KEPT: Duration = Duration::from_secs(600);

static LAST_LOCK: Mutex<Option<(String, Instant, Lock)>> = Mutex::new(None);

/// What the start page says about an earlier translation.
#[derive(Debug, Serialize)]
pub struct PreviousPreview {
    /// Lines kept from it.
    pub(super) reused: usize,
    /// Lines still for the model.
    pub(super) translate: usize,
    /// Where the kept lines come from, in the order tried.
    pub(super) sources: Vec<Taken>,
}

impl Scan {
    /// Lines to translate that `previous` keeps.
    pub(super) fn kept_by(&self, previous: &Previous, target: &str) -> usize {
        let kept = |file: &LaneFile, key: &str, text: &str| {
            previous.get(&file.path, key, text).is_some()
                && classify_entry(
                    target,
                    key,
                    text,
                    file.existing.get(key).map(String::as_str),
                ) == EntryAction::Translate
        };
        self.files
            .iter()
            .flat_map(|file| file.source.iter().map(move |(key, text)| (file, key, text)))
            .filter(|(file, key, text)| kept(file, key, text))
            .count()
    }
}

impl Workbench {
    /// The start page's numbers with what an earlier version's translation
    /// keeps of the selected pack, which `folder` must still be: `None` when
    /// it keeps nothing.
    pub async fn previous_translation(
        &self,
        folder: String,
        source: String,
        target: String,
    ) -> Result<Option<ScopePreview>, String> {
        let pair = super::pair(source, target)?;
        let selection = self.selection()?;
        if path_text(&selection.path) != folder {
            return Err("The selected modpack changed.".into());
        }
        let settings = self.settings();
        if selection.is_example || !settings.translation.reuse_previous {
            return Ok(None);
        }
        let this = self.clone();
        blocking(move || {
            let Some(sources) = this.previous_sources(
                &selection.path,
                &pair,
                None,
                &Handle::current(),
                None,
                &|_| {},
            )?
            else {
                return Ok(None);
            };
            if sources.is_empty() {
                return Ok(None);
            }
            this.preview_previous(&selection.path, &pair, &sources)
        })
        .await
    }

    /// This app's jobs with a `wanted` record for the pack in `folder`, or
    /// for one of its name, each with the instance it was made for.
    pub(super) fn jobs_of_pack(
        &self,
        folder: &Path,
        pack: &PackIdentity,
        wanted: impl Fn(&JobRecord) -> bool,
    ) -> Vec<(JobDir, Option<InstanceMetadata>)> {
        let Ok(entries) = fs::read_dir(self.jobs_dir()) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|id| safe_id(id))
            .filter_map(|id| self.open_job(&id).ok())
            .filter(|job| wanted(&job.record) && !self.is_example(job) && !self.is_mock(job))
            .filter_map(|job| {
                let instance = self.job_locations(&job).instance;
                let name = instance
                    .as_ref()
                    .and_then(|instance| instance.name.as_deref());
                let same_pack = Path::new(&job.record.modpack) == folder
                    || name
                        .zip(pack.name.as_deref())
                        .is_some_and(|(a, b)| same_name(a, b));
                same_pack.then_some((job, instance))
            })
            .collect()
    }

    /// The earlier translations of the pack in `folder`, in the order they
    /// are tried; `asking` is the job that wants them, never its own source.
    /// `None` once `control` stops the job.
    pub(super) fn previous_sources(
        &self,
        folder: &Path,
        pair: &LangPair,
        asking: Option<&str>,
        runtime: &Handle,
        control: Option<&JobControl>,
        progress: &(dyn Fn(ScanProgress) + Sync),
    ) -> Result<Option<Vec<Source>>, String> {
        let stopped = || control.is_some_and(JobControl::is_stopping);
        let pack = pack_identity(folder);
        let mut sources: Vec<Source> = self
            .job_source(folder, pair, &pack, asking)
            .into_iter()
            .collect();
        if stopped() {
            return Ok(None);
        }
        let Some(site) = self.site_source(folder, pair, runtime, control) else {
            return Ok(None);
        };
        sources.extend(site);
        if !sources.is_empty() {
            return Ok(Some(sources));
        }
        // Without a lock anywhere, what an older version's folder has installed.
        let Some(folder) = self.folder_source(folder, pair, &pack, runtime, control, progress)?
        else {
            return Ok(None);
        };
        Ok(Some(folder.into_iter().collect()))
    }

    /// The newest finished job of this app for another version of the pack,
    /// with the lock its export keeps.
    fn job_source(
        &self,
        folder: &Path,
        pair: &LangPair,
        pack: &PackIdentity,
        asking: Option<&str>,
    ) -> Option<Source> {
        let mut jobs = self.jobs_of_pack(folder, pack, |record| {
            record.state == JobState::Completed
                && Some(record.id.as_str()) != asking
                && record.source.eq_ignore_ascii_case(&pair.source)
                && record.target.eq_ignore_ascii_case(&pair.target)
        });
        jobs.sort_by_key(|(job, _)| Reverse(job.record.updated_ms));
        let installed = version(pack.version.as_deref());
        jobs.into_iter().find_map(|(job, instance)| {
            let made_for = version(instance.as_ref().and_then(|i| i.version.as_deref()));
            // The same version again is a new translation, not an update.
            if let (Some(made_for), Some(installed)) = (&made_for, &installed)
                && same_release(made_for, installed)
            {
                return None;
            }
            let lock = Lock::read(&self.auto_folder(&job)?.join(lock::FILE_NAME)).ok()?;
            Some(Source {
                kind: Kind::Job,
                version: made_for,
                lock,
            })
        })
    }

    /// The newest moru.gg translation of an older version, when the site has
    /// its lock. `None` once `control` stops the job.
    fn site_source(
        &self,
        folder: &Path,
        pair: &LangPair,
        runtime: &Handle,
        control: Option<&JobControl>,
    ) -> Option<Option<Source>> {
        let lookup = self.existing_translation_at(folder.to_owned(), pair.target.clone());
        let Ok(Some(found)) = wait(runtime, control, lookup)? else {
            return Some(None);
        };
        // Translated for this very version: translating it again is a choice.
        if found.exact || found.lock.is_none() {
            return Some(None);
        }
        let Some(origin) = self.web_origin().map(str::to_owned) else {
            return Some(None);
        };
        let key = format!("{origin}\n{}", found.pack_id);
        let source = |lock| Source {
            kind: Kind::Site,
            version: Some(found.modpack_version.clone()),
            lock,
        };
        if let Some(lock) = remembered(&key) {
            return Some(Some(source(lock)));
        }
        let Ok(web) = WebClient::new(&origin, VERSION, None) else {
            return Some(None);
        };
        let cancel = CancellationToken::new();
        let read = tokio::time::timeout(LOCK_WAIT, web.pack_lock(&found.pack_id, &cancel));
        let Ok(Ok(Some(text))) = wait(runtime, control, read)? else {
            return Some(None);
        };
        let Ok(lock) = Lock::parse(&text) else {
            return Some(None);
        };
        remember(key, &lock);
        Some(Some(source(lock)))
    }

    /// An older version of the pack installed in another launcher instance,
    /// with the translation installed there and the source text it shipped.
    /// `Ok(None)` once `control` stops the job.
    fn folder_source(
        &self,
        folder: &Path,
        pair: &LangPair,
        pack: &PackIdentity,
        runtime: &Handle,
        control: Option<&JobControl>,
        progress: &(dyn Fn(ScanProgress) + Sync),
    ) -> Result<Option<Option<Source>>, String> {
        let Some(installed) = version(pack.version.as_deref()) else {
            return Ok(Some(None));
        };
        let Some(listed) = wait(runtime, control, self.list_launchers()) else {
            return Ok(None);
        };
        let Ok(listed) = listed else {
            return Ok(Some(None));
        };
        let here = canonical_dir(folder).unwrap_or_else(|_| folder.to_owned());
        let older = listed.instances.iter().filter_map(|instance| {
            let path = canonical_dir(Path::new(&instance.path)).ok()?;
            if path == here {
                return None;
            }
            let other = pack_identity(&path);
            let same_pack = match (pack.curseforge_id, other.curseforge_id) {
                (Some(mine), Some(theirs)) => mine == theirs,
                _ => other
                    .name
                    .as_deref()
                    .zip(pack.name.as_deref())
                    .is_some_and(|(a, b)| same_name(a, b)),
            };
            let made_for = version(other.version.as_deref())?;
            (same_pack && !same_release(&made_for, &installed)).then_some((path, made_for))
        });
        let Some((path, made_for)) = closest_older(older, &installed) else {
            return Ok(Some(None));
        };
        let Some(old) =
            self.scan_current(&path, pair, None, control, &|update| progress(update))?
        else {
            return Ok(None);
        };
        let mut naming = previous::naming(&path_text(&path), pair, old.version.as_deref());
        // Hashes come from the folder as it was before a translation was applied there.
        naming.overlay = self
            .originals_of(&path, &pair.source)?
            .map(std::sync::Arc::new);
        let stopped = || control.is_some_and(JobControl::is_stopping);
        let Some(source) = Source::folder(&path, &old.files, &naming, Some(made_for), stopped)
        else {
            return Ok(None);
        };
        Ok(Some((source.lock.entry_count() > 0).then_some(source)))
    }
}

/// The run waits for `future` until the job stops: `None` then.
fn wait<T>(
    runtime: &Handle,
    control: Option<&JobControl>,
    future: impl Future<Output = T>,
) -> Option<T> {
    runtime.block_on(async {
        match control {
            Some(control) => tokio::select! {
                biased;
                _ = control.stopped() => None,
                value = future => Some(value),
            },
            None => Some(future.await),
        }
    })
}

fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

/// The newest version below `installed`; without numbers to order them by,
/// the first found.
fn closest_older(
    found: impl Iterator<Item = (PathBuf, String)>,
    installed: &str,
) -> Option<(PathBuf, String)> {
    let mine = release(installed);
    let mut first = None;
    let mut best: Option<(Vec<u32>, PathBuf, String)> = None;
    for (path, made_for) in found {
        match (&mine, release(&made_for)) {
            (Some(mine), Some(theirs)) if theirs < *mine => {
                if best.as_ref().is_none_or(|(seen, ..)| theirs > *seen) {
                    best = Some((theirs, path, made_for));
                }
            }
            (Some(_), _) => {}
            (None, _) => {
                first.get_or_insert((path, made_for));
            }
        }
    }
    best.map(|(_, path, made_for)| (path, made_for)).or(first)
}

fn remembered(key: &str) -> Option<Lock> {
    let slot = crate::lock(&LAST_LOCK);
    let (seen, at, lock) = slot.as_ref()?;
    (seen == key && at.elapsed() < LOCK_KEPT).then(|| lock.clone())
}

fn remember(key: String, lock: &Lock) {
    *crate::lock(&LAST_LOCK) = Some((key, Instant::now(), lock.clone()));
}
