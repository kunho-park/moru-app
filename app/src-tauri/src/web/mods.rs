//! A job's mod jars on moru.gg: which CurseForge project each one is, for
//! per-mod sharing after a publication. Identification runs only for that,
//! never as part of a scan.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Mutex;

use moru_core::archive::split_member;
use moru_runtime::mods::{self, Identities};
use moru_runtime::{ModShare, PendingMods};
use moru_translate::review::{Review, ReviewFilter};
use moru_translate::{EntryStatus, JobDir};
use moru_web_client::{CancellationToken, WebClient};
use tokio::sync::watch;

use super::Publication;
use crate::updater::Busy;
use crate::{Lease, Workbench, blocking, detail, lock, write_json};

/// Mod packs still uploading after their publication returned, by job: a
/// receipt reads as sharing while its job is here.
#[derive(Default)]
pub(crate) struct ModShares(Mutex<HashMap<String, watch::Receiver<bool>>>);

impl ModShares {
    pub(crate) fn running(&self, id: &str) -> bool {
        lock(&self.0).contains_key(id)
    }
}

/// The jar `path` names a member of, as the scan names jars.
fn jar_of(path: &str) -> Option<&str> {
    let (archive, _) = split_member(path)?;
    archive.ends_with(".jar").then_some(archive)
}

/// Jars with a translated row in the job's review: what a publication can
/// share per mod.
fn translated_jars(job: &JobDir) -> Result<Vec<String>, String> {
    let rows = Review::new(job).list(ReviewFilter::All).map_err(detail)?;
    Ok(rows
        .iter()
        .filter(|row| {
            row.translated_text.is_some()
                && !matches!(
                    row.status,
                    EntryStatus::Failed | EntryStatus::Skipped | EntryStatus::Pending
                )
        })
        .filter_map(|row| jar_of(&row.id.file).map(str::to_owned))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

impl Workbench {
    /// Share the staged mod packs after the pack's receipt was kept. The
    /// task owns the job's lease and the restart gate's count until it has
    /// rewritten the receipt, so deletion, another publication of the job
    /// and an update restart wait for the uploads.
    pub(super) fn share_in_background(
        &self,
        job: &JobDir,
        publication: &Publication,
        pending: PendingMods,
        web: &WebClient,
        lease: Lease,
        publishing: Busy,
    ) {
        let id = job.record.id.clone();
        let (done, waiting) = watch::channel(false);
        lock(&self.0.mod_shares.0).insert(id.clone(), waiting);
        let (this, web, dir) = (self.clone(), web.clone(), job.dir.clone());
        let mut saved = publication.clone();
        saved.sharing = false;
        tokio::spawn(async move {
            saved.facts.mods = Some(pending.share(&web, &CancellationToken::new()).await);
            let receipt = dir.join(super::RECEIPT_FILE);
            if let Err(error) = blocking(move || write_json(&receipt, &saved)).await {
                moru_core::warn!("the mod-pack counts were not kept with the receipt: {error}");
            }
            lock(&this.0.mod_shares.0).remove(&id);
            drop((lease, publishing));
            let _ = done.send(true);
        });
    }

    /// The job's receipt once the mod packs still uploading for it are done;
    /// at once when none are.
    pub async fn await_mod_share(&self, id: String) -> Result<Option<Publication>, String> {
        let waiting = lock(&self.0.mod_shares.0).get(&id).cloned();
        if let Some(mut waiting) = waiting {
            // A task that ended without saying so is done too.
            let _ = waiting.wait_for(|done| *done).await;
        }
        let job = self.fetch_job(id).await?;
        self.receipt(&job)
    }
}

impl Workbench {
    async fn identify_jars(&self, root: &Path, jars: &[String], web: &WebClient) -> Identities {
        mods::identify(
            &self.0.data,
            root,
            jars,
            Some(web),
            &CancellationToken::new(),
        )
        .await
    }

    /// What a publication of `job` shares per mod: none while per-mod
    /// sharing is off or the person is signed out, as the site requires an
    /// account for it. Identification failures only leave jars out.
    pub(crate) async fn mod_share(
        &self,
        job: &JobDir,
        web: &WebClient,
        loader: Option<String>,
    ) -> Result<Option<ModShare>, String> {
        if !self.settings().share_mods || !web.signed_in() {
            return Ok(None);
        }
        let id = job.record.id.clone();
        let this = self.clone();
        let jars = blocking(move || translated_jars(&this.open_job(&id)?)).await?;
        let identities = self
            .identify_jars(Path::new(&job.record.modpack), &jars, web)
            .await;
        Ok(Some(ModShare {
            identities: identities.found,
            loader,
        }))
    }
}
