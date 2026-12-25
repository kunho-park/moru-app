//! Translations moru.gg has already: which of the launchers' packs it knows,
//! and one of them taken instead of making it again. Only the lines come
//! from the site; every file that goes into the game is written here, from
//! the person's own pack.

use std::collections::BTreeMap;
use std::path::PathBuf;

use moru_core::glossary::LangPair;
use moru_core::lock::Lock;
use moru_translate::job::now_ms;
use moru_translate::previous::{self, Kind, Previous, Source};
use moru_translate::{JobDir, JobOptions, JobRecord, JobState, Scope};
use moru_web_client::{CancellationToken, WebClient};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::jobs::{Scan, keep_places};
use crate::{
    ExistingTranslation, Job, Selection, VERSION, Workbench, blocking, detail, path_text,
    read_json, write_json,
};

/// In the folder of a job whose translation came from moru.gg.
const TAKEN_FILE: &str = "taken.json";
pub(crate) const GONE: &str = "taken-gone: moru.gg has no such translation of this now.";
const LOOKUPS_FILE: &str = "site-lookups.json";
/// The site takes so many lookups an hour from one address: what it said
/// holds this long in the list.
const LOOKUP_KEPT_MS: u64 = 12 * 60 * 60 * 1000;
const LOOKUPS_AT_ONCE: usize = 60;

/// Where a taken translation came from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Taken {
    /// The site's id of the pack, or of a map's translation.
    pub pack_id: String,
    pub url: String,
}

/// What moru.gg has for one of the launchers' packs.
#[derive(Clone, Debug, Serialize)]
pub struct SharedPack {
    /// The launcher list's id.
    pub id: String,
    pub shared: Option<ExistingTranslation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum TakeEvent {
    Download,
    Applying,
}

#[derive(Clone, Deserialize, Serialize)]
struct Lookup {
    at_ms: u64,
    found: Option<ExistingTranslation>,
}

/// Where `job`'s translation came from, when it was taken. An unreadable
/// note still says that it was not made here.
pub(crate) fn taken(job: &JobDir) -> Option<Taken> {
    let path = job.dir.join(TAKEN_FILE);
    path.is_file()
        .then(|| read_json(&path).ok().flatten().unwrap_or_default())
}

/// Refuses to translate, review or share what was taken: nobody here made it.
pub(crate) fn made_here(job: &JobDir) -> Result<(), String> {
    match taken(job) {
        Some(_) => Err(
            "taken: This translation came from moru.gg. Translate the pack to change it.".into(),
        ),
        None => Ok(()),
    }
}

impl Workbench {
    /// Tell `found` what moru.gg has in `target` for each of the launchers'
    /// packs, one after another. What it said lately is not asked again, and
    /// once it does not answer the rest waits for another time.
    pub async fn shared_packs(
        &self,
        target: String,
        found: impl Fn(SharedPack) + Send + Sync,
    ) -> Result<(), String> {
        if !self.settings().check_existing || self.web_origin().is_none() {
            return Ok(());
        }
        let instances = self.list_launchers().await?.instances;
        let path = self.0.data.join(LOOKUPS_FILE);
        let mut known: BTreeMap<String, Lookup> =
            read_json(&path).ok().flatten().unwrap_or_default();
        let now = now_ms();
        known.retain(|_, lookup| lookup.at_ms <= now && now - lookup.at_ms < LOOKUP_KEPT_MS);
        let mut asked = 0;
        for instance in instances {
            let Some(version) = instance.version else {
                continue;
            };
            let key = format!("{target}\n{}\n{version}", instance.name);
            let shared = match known.get(&key) {
                Some(lookup) => lookup.found.clone(),
                None if asked == LOOKUPS_AT_ONCE => continue,
                None => {
                    asked += 1;
                    let folder = PathBuf::from(&instance.path);
                    let answer = self.existing_translation_at(folder, target.clone()).await;
                    let Ok(answer) = answer else { break };
                    let lookup = Lookup {
                        at_ms: now,
                        found: answer.clone(),
                    };
                    known.insert(key, lookup);
                    answer
                }
            };
            found(SharedPack {
                id: instance.id,
                shared,
            });
        }
        if asked > 0 {
            write_json(&path, &known)?;
        }
        Ok(())
    }

    /// Take the translation moru.gg has for the selected pack's very version
    /// and put it into the game. Kept as a finished job, so it can be taken
    /// out again.
    pub async fn take_existing(
        &self,
        pack_id: String,
        source: String,
        target: String,
        tell: impl Fn(TakeEvent) + Send + Sync,
    ) -> Result<Job, String> {
        let pair = crate::jobs::pair(source, target)?;
        let selection = self.selection()?;
        if selection.is_example || selection.metadata.map {
            return Err("Only a modpack's translation can be taken.".into());
        }
        let offered = self
            .existing_translation_at(selection.path.clone(), pair.target.clone())
            .await?
            .filter(|offered| offered.exact && offered.pack_id == pack_id)
            .ok_or(GONE)?;
        tell(TakeEvent::Download);
        let origin = self.web_origin().ok_or("No web origin is configured.")?;
        let web = WebClient::new(origin, VERSION, None).map_err(detail)?;
        let text = web
            .pack_lock(&pack_id, &CancellationToken::new())
            .await
            .map_err(detail)?
            .ok_or(GONE)?;
        let lock = Lock::parse(&text).map_err(|error| format!("taken-broken: {error}"))?;
        tell(TakeEvent::Applying);
        let this = self.clone();
        let id = blocking(move || {
            let folder = &selection.path;
            let scan = this
                .scan_current(folder, &pair, None, None, &|_| {})?
                .expect("uninterrupted scan");
            let naming = previous::naming(&path_text(folder), &pair, scan.version.as_deref());
            let source = Source {
                kind: Kind::Site,
                version: Some(offered.modpack_version),
                lock,
            };
            let rows =
                Previous::decide(&[source], &scan.files, &naming, || false).expect("never stopped");
            let from = Taken {
                pack_id,
                url: offered.url,
            };
            this.keep_taken(&selection, pair, &scan, Scope::default(), &rows, from)
        })
        .await?;
        self.finish_job(id.clone(), now_ms()).await;
        self.view_of(id).await
    }

    /// Keep `rows`, moru.gg's translation of `selection`, as a finished job
    /// that leaves out what `scope` does of `scan`, and return its id.
    pub(crate) fn keep_taken(
        &self,
        selection: &Selection,
        pair: LangPair,
        scan: &Scan,
        scope: Scope,
        rows: &Previous,
        from: Taken,
    ) -> Result<String, String> {
        if rows.reused() == 0 {
            return Err(GONE.into());
        }
        let map = selection.metadata.map;
        // A pack that came as a file has no game.
        let game = self.zip_of(&selection.path).is_none();
        let now = now_ms();
        let id = Uuid::new_v4().simple().to_string();
        let _lease = self.lease(&id, None)?;
        let mut job = JobDir::create(
            &self.jobs_dir(),
            JobRecord {
                id,
                modpack: path_text(&selection.path),
                source: pair.source,
                target: pair.target,
                model: format!("moru.gg/{}", from.pack_id),
                options: JobOptions {
                    minecraft_version: scan.version.clone(),
                    scope: Some(scope),
                    left_out: scan.left_out.clone(),
                    map,
                    map_pack: selection.map_pack.as_deref().map(path_text),
                    // All a map's translation comes to is its copy or pack.
                    apply: map || (game && self.settings().auto_apply),
                    ..JobOptions::default()
                },
                // Nothing shows it before all of it is there.
                state: JobState::Cancelled,
                pause: None,
                usage: Default::default(),
                created_ms: now,
                updated_ms: now,
            },
        )
        .map_err(detail)?;
        self.bind_job_instance(&job, selection)?;
        write_json(&job.dir.join(TAKEN_FILE), &from)?;
        previous::finish(&mut job, &scan.files, rows).map_err(detail)?;
        keep_places(&job.dir, scan);
        self.begin_taken(&job)?;
        Ok(job.record.id)
    }
}
