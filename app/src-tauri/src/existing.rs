//! Whether moru.gg already has a pack in the target language, asked once the
//! pack is checked and before anything is spent. Only what launcher files say
//! about the pack goes out — its CurseForge id (else its name) and its version
//! — with the language: never a path, a file, the person or the job. The offer
//! is the translation made for the installed version, else the newest one made
//! for an older version, which a run can reuse; never one for a newer version.

use std::path::PathBuf;
use std::time::Duration;

use moru_translate::JobDir;
use moru_web_client::{CancellationToken, CompatibleQuery, CompatibleTranslation, WebClient};
use serde::Serialize;
use url::Url;

use crate::locations::identity::{pack_identity, version};
use crate::{VERSION, Workbench, blocking, detail, path_text};

#[cfg(test)]
mod tests;

/// Long enough for a slow line, short enough that nobody waits on it.
const TIMEOUT: Duration = Duration::from_secs(5);

/// A translation moru.gg published of a pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExistingTranslation {
    /// The site's pack id.
    pub pack_id: String,
    /// The installed version it was matched against.
    pub version: String,
    /// The modpack version the translation was made for.
    pub modpack_version: String,
    /// Its language: the target asked for.
    pub target: String,
    /// Its page on the configured site.
    pub url: String,
    /// Made for the installed version; otherwise for an older one.
    pub exact: bool,
    /// Where the site serves its moru.lock; none when the site says it has none.
    pub lock: Option<String>,
    /// Archives a download brings, when the site says.
    pub files: Option<u32>,
    /// Downloads so far, when the site says.
    pub downloads: Option<u64>,
}

impl Workbench {
    /// The renderer's lookup for the selected pack, which `folder` must still be.
    pub async fn existing_translation(
        &self,
        folder: String,
        target: String,
    ) -> Result<Option<ExistingTranslation>, String> {
        let selection = self.selection()?;
        if path_text(&selection.path) != folder {
            return Err("The selected modpack changed.".into());
        }
        if selection.is_example {
            return Err("The tutorial pack is never looked up.".into());
        }
        self.existing_translation_at(selection.path, target).await
    }

    /// Open the page of a translation [`Workbench::existing_translation`] offered.
    pub async fn open_existing(&self, pack_id: String, url: String) -> Result<(), String> {
        let url = self.pack_page(&pack_id, &url)?;
        let shell = self.0.shell.clone();
        blocking(move || shell.open_browser(&url)).await
    }

    /// What moru.gg has of the pack in `root` in `target`. `Ok(None)`: the site
    /// answered and nothing fits. An error: nothing was asked — the lookup is
    /// off, there is no site, or nothing names the pack or its version — or
    /// the site did not answer in time. Never prompts and never signs in.
    pub(crate) async fn existing_translation_at(
        &self,
        root: PathBuf,
        target: String,
    ) -> Result<Option<ExistingTranslation>, String> {
        self.look_up(root, target, TIMEOUT).await
    }

    async fn look_up(
        &self,
        root: PathBuf,
        target: String,
        limit: Duration,
    ) -> Result<Option<ExistingTranslation>, String> {
        if !self.settings().check_existing {
            return Err("Looking up moru.gg is turned off in settings.".into());
        }
        let origin = self
            .web_origin()
            .ok_or("No web origin is configured.")?
            .to_owned();
        let pack = blocking(move || Ok(pack_identity(&root))).await?;
        let installed = pack
            .version
            .ok_or("The modpack's version is unknown, so nothing can be matched.")?;
        // The site finds a pack by its CurseForge id alone when it has one.
        let curseforge_id = pack.curseforge_id.filter(|&id| i32::try_from(id).is_ok());
        let modpack_name = pack.name.filter(|_| curseforge_id.is_none());
        if curseforge_id.is_none() && modpack_name.is_none() {
            return Err("Nothing names this modpack.".into());
        }
        let query = CompatibleQuery {
            target_lang: target.clone(),
            modpack_name,
            curseforge_id,
            modpack_version: Some(installed.clone()),
            mc_version: None,
        };
        let web = WebClient::new(&origin, VERSION, None).map_err(detail)?;
        let found = tokio::time::timeout(limit, web.compatible(&query, &CancellationToken::new()))
            .await
            .map_err(|_| "moru.gg did not answer in time.")?
            .map_err(detail)?;
        Ok(self.offer(&origin, installed, target, found))
    }

    /// The candidate to show: only one with a readable version and a page on
    /// this site, the one made for `installed` first.
    fn offer(
        &self,
        origin: &str,
        installed: String,
        target: String,
        found: Vec<CompatibleTranslation>,
    ) -> Option<ExistingTranslation> {
        let mut usable: Vec<_> = found
            .into_iter()
            .filter_map(|candidate| {
                let shown = version(Some(&candidate.modpack_version))?;
                let page = self.pack_page(&candidate.pack_id, &candidate.url).ok()?;
                Some((candidate, shown, page))
            })
            .collect();
        let versions: Vec<&str> = usable.iter().map(|(_, shown, _)| shown.as_str()).collect();
        let (at, exact) = choose(&installed, &versions)?;
        let (candidate, modpack_version, page) = usable.swap_remove(at);
        let lock = (candidate.has_lock != Some(false))
            .then(|| Url::parse(origin).ok())
            .flatten()
            .map(|mut lock| {
                lock.set_path(&format!("/api/packs/{}/lock", candidate.pack_id));
                lock.to_string()
            });
        Some(ExistingTranslation {
            pack_id: candidate.pack_id,
            version: installed,
            modpack_version,
            target,
            url: page.to_string(),
            exact,
            lock,
            files: candidate.files,
            downloads: candidate.download_count,
        })
    }
}

/// In the folder of a job whose translation came from moru.gg.
const TAKEN_FILE: &str = "taken.json";

/// Why a job cannot translate or review anything: its translation was taken
/// from moru.gg whole, and nothing of it was made here.
pub(crate) fn taken_refusal(job: &JobDir) -> Option<&'static str> {
    job.dir
        .join(TAKEN_FILE)
        .is_file()
        .then_some("taken: This translation came from moru.gg. Translate the pack to change it.")
}

/// Which published version to offer for `installed`: the one made for it,
/// else the newest made for an older release. The site lists the most
/// downloaded first, and a tie keeps that order.
fn choose(installed: &str, published: &[&str]) -> Option<(usize, bool)> {
    if let Some(at) = published
        .iter()
        .position(|version| same_release(installed, version))
    {
        return Some((at, true));
    }
    let mine = release(installed)?;
    published
        .iter()
        .enumerate()
        .filter_map(|(at, version)| Some((at, release(version)?)))
        .filter(|(_, older)| *older < mine)
        .max_by(|(a, older_a), (b, older_b)| older_a.cmp(older_b).then(b.cmp(a)))
        .map(|(at, _)| (at, false))
}

/// The same release however it is written: "1.20.1-ETA-3" and
/// "1.20.1 ETA 3" as moru.gg matches them, "4.01.2" and "4.1.2" as numbers.
/// Both are versions as [`version`] shows them.
pub(crate) fn same_release(a: &str, b: &str) -> bool {
    let key = spelling(a);
    (!key.is_empty() && key == spelling(b)) || release(a).is_some_and(|a| release(b) == Some(a))
}

/// moru.gg's `versionMatchKey`: lower case, and every run of anything but
/// letters and digits one dash, none at either end.
fn spelling(version: &str) -> String {
    let mut key = String::with_capacity(version.len());
    for c in version.chars() {
        if c.is_ascii_alphanumeric() {
            key.push(c.to_ascii_lowercase());
        } else if !key.is_empty() && !key.ends_with('-') {
            key.push('-');
        }
    }
    if key.ends_with('-') {
        key.pop();
    }
    key
}

/// A dotted numeric release ("1.10.1"), the only kind that can be ordered:
/// whether "3.2b" comes before "3.2" cannot be known.
pub(crate) fn release(version: &str) -> Option<Vec<u32>> {
    version
        .split('.')
        .map(|part| {
            ((1..=6).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        })
        .collect()
}
