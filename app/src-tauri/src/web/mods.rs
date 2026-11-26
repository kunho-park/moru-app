//! A job's mod jars on moru.gg: which CurseForge project each one is, for
//! per-mod sharing after a publication and for untranslatable reports.
//! Identification runs only for those two, never as part of a scan.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Mutex;

use moru_core::archive::split_member;
use moru_core::jar::HardcodedMod;
use moru_runtime::mods::{self, Identities};
use moru_runtime::{ModShare, PendingMods};
use moru_translate::review::{Review, ReviewFilter};
use moru_translate::{EntryStatus, JobDir, LaneFile};
use moru_web_client::{
    AppReport, CancellationToken, ReportKind, ReportMod, Untranslatable, WebClient,
};
use ring::digest::{SHA256, digest};
use tokio::sync::watch;
use uuid::Uuid;

use super::Publication;
use crate::jobs::hardcoded_short as short;
use crate::jobs::hardcoded_utf16_prefix as utf16_prefix;
use crate::updater::Busy;
use crate::{Lease, VERSION, Workbench, blocking, detail, lock, write_json};

/// Mod packs still uploading after their publication returned, by job: a
/// receipt reads as sharing while its job is here.
#[derive(Default)]
pub(crate) struct ModShares(Mutex<HashMap<String, watch::Receiver<bool>>>);

impl ModShares {
    pub(crate) fn running(&self, id: &str) -> bool {
        lock(&self.0).contains_key(id)
    }
}

/// The site takes 20 reports an hour from an installation; leave room for
/// the error reports of the same run.
const MAX_HARDCODED_REPORTS: usize = 15;
const MAX_SAMPLES: usize = 10;
const SAMPLE_CHARS: usize = 300;

/// The jar `path` names a member of, as the scan names jars.
fn jar_of(path: &str) -> Option<&str> {
    let (archive, _) = split_member(path)?;
    archive.ends_with(".jar").then_some(archive)
}

/// Jars the lane files take text from.
pub(crate) fn jars_of_files(files: &[LaneFile]) -> Vec<String> {
    files
        .iter()
        .filter(|file| !file.source.is_empty())
        .filter_map(|file| jar_of(&file.path).map(str::to_owned))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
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
            let receipt = dir.join("publication.json");
            if let Err(error) = blocking(move || write_json(&receipt, &saved)).await {
                eprintln!("warning: the mod-pack counts were not kept with the receipt: {error}");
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
    /// account for it. `approved` limits it to the jars a run's approval
    /// named. Identification failures only leave jars out.
    pub(crate) async fn mod_share(
        &self,
        job: &JobDir,
        web: &WebClient,
        loader: Option<String>,
        approved: Option<&BTreeSet<String>>,
    ) -> Result<Option<ModShare>, String> {
        if !self.settings().share_mods || !web.signed_in() {
            return Ok(None);
        }
        let id = job.record.id.clone();
        let this = self.clone();
        let mut jars = blocking(move || translated_jars(&this.open_job(&id)?)).await?;
        if let Some(approved) = approved {
            jars.retain(|jar| approved.contains(jar));
        }
        let identities = self
            .identify_jars(Path::new(&job.record.modpack), &jars, web)
            .await;
        Ok(Some(ModShare {
            identities: identities.found,
            loader,
        }))
    }

    /// The jars a run starting now would share with its publication, for
    /// its approval to name; none when it would share none per mod.
    pub(crate) async fn mod_share_plan(
        &self,
        root: &Path,
        files: &[LaneFile],
    ) -> Result<Option<BTreeSet<String>>, String> {
        if !self.settings().share_mods {
            return Ok(None);
        }
        let Some(token) = self.web_token().await? else {
            return Ok(None);
        };
        let web = self.web_client(Some(token))?;
        let jars = jars_of_files(files);
        if jars.is_empty() {
            return Ok(Some(BTreeSet::new()));
        }
        let identities = self.identify_jars(root, &jars, &web).await;
        Ok(Some(identities.found.into_keys().collect()))
    }

    /// The untranslatable reports of a run's hardcoded mods, each naming its
    /// CurseForge project when one is known.
    pub(crate) async fn hardcoded_reports(
        &self,
        job: &JobDir,
        hardcoded: &[HardcodedMod],
        web: &WebClient,
        installation: Uuid,
    ) -> Vec<AppReport> {
        let jars: Vec<String> = hardcoded.iter().map(|found| found.jar.clone()).collect();
        let identities = self
            .identify_jars(Path::new(&job.record.modpack), &jars, web)
            .await;
        hardcoded_reports(
            hardcoded,
            &identities,
            installation,
            &job.record.source,
            &job.record.target,
        )
    }
}

/// Stable per mod id and version, so the site counts a mod version once
/// however many packs and runs report it.
pub(crate) fn hardcoded_fingerprint(found: &HardcodedMod) -> String {
    let version = found
        .version
        .as_deref()
        .unwrap_or_else(|| found.jar.rsplit('/').next().unwrap_or(&found.jar));
    let hash = digest(&SHA256, format!("{}\0{version}", found.mod_id).as_bytes());
    let hex: String = hash.as_ref()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let id: String = found
        .mod_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .take(48)
        .collect();
    format!("hardcoded:{id}:{hex}")
}

/// One report per mod, the mods with the most such text first. Samples are
/// the mod's own strings, short; nothing local is attached.
pub(crate) fn hardcoded_reports(
    hardcoded: &[HardcodedMod],
    identities: &Identities,
    installation: Uuid,
    source: &str,
    target: &str,
) -> Vec<AppReport> {
    let mut mods: Vec<&HardcodedMod> = hardcoded.iter().filter(|found| found.count > 0).collect();
    mods.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.mod_id.cmp(&b.mod_id)));
    mods.into_iter()
        .take(MAX_HARDCODED_REPORTS)
        .map(|found| {
            let mut report = AppReport::new(
                ReportKind::Untranslatable,
                hardcoded_fingerprint(found),
                installation,
                VERSION.to_owned(),
                format!(
                    "{} display strings are compiled into the mod's classes",
                    found.count
                ),
            );
            report.phase = Some("scan".into());
            report.file = Some(utf16_prefix(&found.jar, 500));
            report.source_lang = Some(source.to_owned());
            report.target_lang = Some(target.to_owned());
            report.r#mod = Some(ReportMod {
                id: Some(utf16_prefix(&found.mod_id, 100)),
                version: found
                    .version
                    .as_deref()
                    .map(|version| utf16_prefix(version, 100)),
                curseforge_id: identities
                    .found
                    .get(&found.jar)
                    .map(|identity| identity.project_id),
            });
            report.untranslatable = Some(Untranslatable {
                hardcoded: Some(found.count as u64),
                samples: found
                    .strings
                    .iter()
                    .take(MAX_SAMPLES)
                    .map(|string| short(&string.text, SAMPLE_CHARS))
                    .filter(|sample| !sample.is_empty())
                    .collect(),
                ..Untranslatable::default()
            });
            report
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use moru_core::jar::{HardcodedKind, HardcodedString};
    use moru_runtime::mods::{IdentitySource, ModIdentity};

    use super::*;

    fn found(mod_id: &str, version: Option<&str>, texts: usize) -> HardcodedMod {
        HardcodedMod {
            mod_id: mod_id.to_owned(),
            jar: format!("mods/{mod_id}-2.0.jar"),
            version: version.map(str::to_owned),
            strings: (0..texts)
                .map(|i| HardcodedString {
                    text: format!("Logbook page {i}\n{}", "and more words ".repeat(30)),
                    class_name: "com/example/Books.class".to_owned(),
                    kind: HardcodedKind::Component,
                })
                .collect(),
            count: texts,
        }
    }

    #[test]
    fn one_report_per_mod_with_its_project_and_short_samples() {
        let identities = Identities {
            found: BTreeMap::from([(
                "mods/books-2.0.jar".to_owned(),
                ModIdentity {
                    project_id: 401_890,
                    file_id: 1,
                    game_versions: Vec::new(),
                    file_name: None,
                    source: IdentitySource::Instance,
                },
            )]),
            incomplete: false,
        };
        let installation = Uuid::new_v4();
        let reports = hardcoded_reports(
            &[found("tiny", None, 1), found("books", Some("2.0"), 14)],
            &identities,
            installation,
            "en_us",
            "ko_kr",
        );
        assert_eq!(reports.len(), 2);
        let books = serde_json::to_value(&reports[0]).unwrap();
        assert_eq!(books["kind"], "untranslatable");
        assert_eq!(
            books["mod"],
            serde_json::json!({"id": "books", "version": "2.0", "curseforge_id": 401_890})
        );
        assert_eq!(books["untranslatable"]["hardcoded"], 14);
        let samples = books["untranslatable"]["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 10);
        assert!(samples.iter().all(|sample| {
            let text = sample.as_str().unwrap();
            text.chars().count() <= 300 && !text.contains('\n')
        }));
        assert_eq!(books["file"], "mods/books-2.0.jar");
        // A mod no launcher or lookup named goes without a project.
        let tiny = serde_json::to_value(&reports[1]).unwrap();
        assert!(tiny["mod"].get("curseforge_id").is_none());
        assert!(tiny["mod"].get("version").is_none());
    }

    #[test]
    fn the_fingerprint_follows_the_mod_and_its_version() {
        let a = hardcoded_fingerprint(&found("books", Some("2.0"), 1));
        assert_eq!(a, hardcoded_fingerprint(&found("books", Some("2.0"), 9)));
        assert_ne!(a, hardcoded_fingerprint(&found("books", Some("2.1"), 1)));
        assert_ne!(a, hardcoded_fingerprint(&found("logs", Some("2.0"), 1)));
        assert!(a.starts_with("hardcoded:books:"));
        assert!(
            a.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":_.-".contains(&b))
        );
        // Without a declared version the jar's name stands in.
        assert_ne!(
            hardcoded_fingerprint(&found("books", None, 1)),
            hardcoded_fingerprint(&HardcodedMod {
                jar: "mods/books-3.0.jar".into(),
                ..found("books", None, 1)
            })
        );
    }

    #[test]
    fn the_report_cap_keeps_the_biggest_mods() {
        let many: Vec<HardcodedMod> = (1..=20)
            .map(|i| found(&format!("mod{i}"), Some("1"), i))
            .collect();
        let reports = hardcoded_reports(
            &many,
            &Identities::default(),
            Uuid::new_v4(),
            "en_us",
            "ko_kr",
        );
        assert_eq!(reports.len(), MAX_HARDCODED_REPORTS);
        let first = serde_json::to_value(&reports[0]).unwrap();
        assert_eq!(first["mod"]["id"], "mod20");
    }

    #[test]
    fn jars_come_from_archive_members_only() {
        let file = |path: &str| LaneFile {
            path: path.to_owned(),
            handler: "language".to_owned(),
            namespace: "a".to_owned(),
            source: [("k".to_owned(), "v".to_owned())].into_iter().collect(),
            existing: Default::default(),
        };
        let files = [
            file("mods/a.jar!/assets/a/lang/en_us.json"),
            file("mods/a.jar!/assets/b/lang/en_us.json"),
            file("kubejs/assets/x/lang/en_us.json"),
            file("resourcepacks/p.zip!/assets/p/lang/en_us.json"),
        ];
        assert_eq!(jars_of_files(&files), ["mods/a.jar"]);
    }
}
