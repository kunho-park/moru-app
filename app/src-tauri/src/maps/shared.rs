//! A translation of the chosen map that moru.gg has already. Only the lines
//! come from there; which of them fit is read from the map itself, and the
//! copy is written here.

use std::sync::Arc;
use std::time::Duration;

use moru_core::glossary::LangPair;
use moru_core::world::MapWay;
use moru_core::world::patch::Patch;
use moru_runtime::pictures::{SHARED_PATCH, shared_patch};
use moru_translate::job::now_ms;
use moru_translate::previous::Previous;
use moru_translate::{JobDir, LaneFile, Scope};
use moru_web_client::{CancellationToken, MapCandidate, MapMatch, MapQuery, WebClient};
use serde::Serialize;
use tokio::time::{Instant, timeout_at};

use super::title;
use crate::jobs::Scan;
use crate::taken::{GONE, Taken};
use crate::{Job, Selection, Workbench, blocking, detail};

/// The person waits for this on the way to the start.
const PATIENCE: Duration = Duration::from_secs(10);
/// The site lists the likeliest first.
const LOOKED_AT: usize = 3;

/// The last patch that was read, by its translation's id.
pub(crate) type Kept = std::sync::Mutex<Option<(String, Arc<Patch>)>>;

/// A translation moru.gg has of the chosen map, or of another release of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SharedMap {
    /// The site's translation id.
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    /// Its page on the configured site.
    pub url: String,
    /// Made from the very same text.
    pub exact: bool,
    /// Lines of this map it translates, of all there are to translate.
    pub lines: usize,
    pub of: usize,
    /// [`MapWay::Pack`] when a resource pack alone shows all of it.
    pub way: MapWay,
    pub author: Option<String>,
    pub downloads: u64,
}

impl Workbench {
    /// The best translation moru.gg has for the chosen map; `None` when
    /// nothing there fits a line of it, or the person looks nothing up.
    pub async fn shared_map(
        &self,
        source: String,
        target: String,
    ) -> Result<Option<SharedMap>, String> {
        let pair = crate::jobs::pair(source, target)?;
        let selection = self.selection()?;
        if !selection.metadata.map
            || selection.is_example
            || !self.settings().check_existing
            || self.web_origin().is_none()
        {
            return Ok(None);
        }
        let (this, map, own) = (self.clone(), selection.clone(), pair.clone());
        let query = blocking(move || {
            let fingerprint = this.with_scan(map.source(), &own, |scan| {
                let info = scan.map.as_ref();
                info.map_or_else(String::new, |map| map.fingerprint.clone())
            })?;
            Ok(MapQuery {
                target_lang: own.target,
                source_lang: Some(own.source),
                fingerprint: (!fingerprint.is_empty()).then_some(fingerprint),
                name: title(&map.path).map(|title| title.name),
            })
        })
        .await?;
        if query.fingerprint.is_none() && query.name.is_none() {
            return Ok(None);
        }
        let web = self.web_client(None)?;
        let (cancel, until) = (CancellationToken::new(), Instant::now() + PATIENCE);
        let found = timeout_at(until, web.map_patches(&query, &cancel))
            .await
            .map_err(|_| "moru.gg did not answer in time.")?
            .map_err(detail)?;
        let mut best: Option<SharedMap> = None;
        for candidate in found.into_iter().take(LOOKED_AT) {
            let read = self.look_into(&web, candidate, &selection, &pair);
            let Ok(looked) = timeout_at(until, read).await else {
                break;
            };
            // One that is broken or for another map leaves room for the next.
            let Ok((shared, patch)) = looked else {
                continue;
            };
            if shared.lines > best.as_ref().map_or(0, |best| best.lines) {
                *crate::lock(&self.0.map_patch) = Some((shared.id.clone(), patch));
                let all = shared.lines == shared.of;
                best = Some(shared);
                if all {
                    break;
                }
            }
        }
        Ok(best)
    }

    async fn look_into(
        &self,
        web: &WebClient,
        candidate: MapCandidate,
        map: &Selection,
        pair: &LangPair,
    ) -> Result<(SharedMap, Arc<Patch>), String> {
        let url = self.map_page(&candidate.url)?;
        let patch = read(web, &candidate.translation_id).await?;
        let (this, map, pair) = (self.clone(), map.clone(), pair.clone());
        let theirs = patch.clone();
        let (lines, of) = blocking(move || {
            this.with_scan(map.source(), &pair, |scan| {
                let previous = kept_of(&theirs, scan, &pair);
                (scan.kept_by(&previous, &pair.target), scan.counts().3)
            })
        })
        .await?;
        let shared = SharedMap {
            id: candidate.translation_id,
            name: candidate.map_name,
            version: candidate.version,
            url: url.to_string(),
            exact: candidate.matched == MapMatch::Fingerprint,
            lines,
            of,
            way: patch.way(),
            author: candidate.author,
            downloads: candidate.download_count,
        };
        Ok((shared, patch))
    }

    /// The patch of translation `id`, as it was just looked into or read
    /// again.
    pub(crate) async fn map_patch(&self, id: &str) -> Result<Arc<Patch>, String> {
        if let Some((of, patch)) = &*crate::lock(&self.0.map_patch)
            && of == id
        {
            return Ok(patch.clone());
        }
        let patch = read(&self.web_client(None)?, id).await?;
        *crate::lock(&self.0.map_patch) = Some((id.to_owned(), patch.clone()));
        Ok(patch)
    }

    /// Take the lines translation `id` has for the chosen map, as they are,
    /// and write its copy.
    pub async fn take_map(
        &self,
        id: String,
        url: String,
        source: String,
        target: String,
    ) -> Result<Job, String> {
        let pair = crate::jobs::pair(source, target)?;
        let selection = self.selection()?;
        if !selection.metadata.map {
            return Err("This translation is of a map.".into());
        }
        let from = Taken {
            url: self.map_page(&url)?.to_string(),
            pack_id: id.clone(),
        };
        let patch = self.map_patch(&id).await?;
        let this = self.clone();
        let job = blocking(move || {
            // What a resource pack alone shows comes as one.
            let scope = Scope {
                way: patch.way(),
                ..Scope::default()
            };
            let scan = this
                .scan_current(selection.source(), &pair, Some(&scope), None, &|_| {})?
                .expect("uninterrupted scan");
            let rows = kept_of(&patch, &scan, &pair);
            let id = this.keep_taken(&selection, pair, &scan, scope, &rows, from)?;
            if !patch.pictures.is_empty() {
                Self::start_from(&this.open_job(&id)?, &patch)?;
            }
            Ok(id)
        })
        .await?;
        self.finish_job(job.clone(), now_ms()).await;
        self.view_of(job).await
    }

    /// The start of a job that keeps the lines of `patch`: its first run
    /// decides which of them still fit ([`keep_shared`]).
    pub(crate) fn start_from(job: &JobDir, patch: &Patch) -> Result<(), String> {
        std::fs::write(job.dir.join(SHARED_PATCH), patch.write()?).map_err(detail)
    }
}

/// What a job that started from a translation of moru.gg keeps of it in
/// `scan`; `None` for any other.
pub(crate) fn keep_shared(
    job: &JobDir,
    scan: &Scan,
    pair: &LangPair,
) -> Result<Option<Previous>, String> {
    Ok(shared_patch(job)?.map(|patch| kept_of(&patch, scan, pair)))
}

/// The lines of the map in `scan` that `patch` translates.
pub(crate) fn kept_of(patch: &Patch, scan: &Scan, pair: &LangPair) -> Previous {
    let fingerprint = scan.map.as_ref().map_or("", |map| &map.fingerprint);
    let files: &[LaneFile] = &scan.files;
    Previous::of_map(patch, files, fingerprint, pair)
}

async fn read(web: &WebClient, id: &str) -> Result<Arc<Patch>, String> {
    let bytes = web
        .map_patch(id, &CancellationToken::new())
        .await
        .map_err(detail)?
        .ok_or(GONE)?;
    Patch::read(&bytes).map(Arc::new)
}
