//! 「인스턴스에 바로 적용」: put a finished job's resource pack and overrides
//! into the instance it translated, and put the instance back on 되돌리기.
//!
//! The resource pack goes into `resourcepacks/` and last in `resourcePacks` in
//! `options.txt`, above the mods' own text; the overrides archive unpacks into
//! the instance folder, as the install steps of an export say. The files come
//! from a fresh export, so they match the instance as it is now. Before
//! anything is written, every file that would be replaced is copied into the
//! job's app data, and a receipt lists each file with its hashes; a note binds
//! the receipt to this job and instance, so a copied job folder can undo
//! nothing. Writes stay inside the instance and never pass a link or junction
//! (`root`), and nothing happens while the game runs there (`game`).

mod game;
mod options;
mod root;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use moru_core::archive::Overlay;
use moru_core::cause::cause;
use moru_core::golden::validate_relative_path;
use moru_core::lock::Lock;
use moru_core::output::{OVERRIDES_DIRNAME, RESOURCEPACK_DIRNAME};
use moru_runtime::{ExportKind, ManualExportOptions};
use moru_translate::job::now_ms;
use moru_translate::review::{Review, Withheld, WithheldFile};
use moru_translate::{JobDir, JobState};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use crate::jobs::lock::JobLock;
use crate::jobs::{FinishStep, moved_on, stamp};
use crate::locations::identity::GAME_DIRS;
use crate::locations::{DirectoryGrant, Instance, Notes};
use crate::{Workbench, blocking, detail, safe_id};

pub use game::GameState;
use root::{Dir, Entry, Keep};

/// The job's app data for its apply: the receipt and the files it replaced.
const STORE: &str = "applied";
const RECEIPT: &str = "receipt.json";
const BACKUPS: &str = "files";
/// The job's note binding the receipt to the job and its instance.
const NOTE: &str = "applied";
/// Held while any job applies or undoes, by every app on the same data.
pub(crate) const GATE: &str = ".instance-apply";
const OPTIONS: &str = "options.txt";
const PACKS: &str = "resourcepacks";
const MAX_FILES: usize = 100_000;
/// Overrides are read whole before anything is written.
const MAX_OVERRIDES: u64 = 512 * 1024 * 1024;
const MAX_OPTIONS: u64 = 4 * 1024 * 1024;
const MAX_RECEIPT: u64 = 64 * 1024 * 1024;
/// Where an export keeps the world datapack. The game never reads it from
/// the instance folder, only from a world's `datapacks/` or a global loader.
const WORLD_DATAPACKS: &str = "moru-world-datapacks/";
const DATAPACK: &str = "moru-translation";

/// Where the world datapack went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "place", rename_all = "snake_case")]
pub enum Datapack {
    /// A global loader's folder, so every world gets it.
    Loader { folder: String },
    /// Each world there was; worlds made later do not have it.
    Worlds { worlds: usize },
    /// No loader and no world: nothing was put anywhere.
    Manual,
}

/// Why a job cannot be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Blocked {
    NotCompleted,
    /// The tutorial pack lives in the app.
    Example,
    /// A map's translation is a copy of the map.
    Map,
    /// The pack came as a file: no game runs in it.
    Zip,
    NoInstance,
    /// The instance folder moved or was replaced.
    Moved,
}

/// What the export window and the completion card show about a job.
#[derive(Debug, Serialize)]
pub struct ApplyState {
    blocked: Option<Blocked>,
    /// The instance's launcher name, else its folder name.
    instance: Option<String>,
    game: GameState,
    /// The game's language now, from `options.txt`.
    language: Option<String>,
    /// `options.txt` is there and readable, so applying turns the pack on.
    can_enable: bool,
    applied: Option<Applied>,
    /// Another job's translation is applied to this instance.
    other_job: bool,
}

/// One job's apply, as people see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Applied {
    applied_ms: u64,
    /// Its file name in `resourcepacks/`.
    resource_pack: Option<String>,
    /// Turned on in `options.txt`.
    enabled: bool,
    /// The game language it set.
    language: Option<String>,
    /// Files it made, and files it replaced.
    created: usize,
    replaced: usize,
    /// The job's translation changed after it.
    behind: bool,
    /// Where the world datapack went, when the translation has one.
    datapack: Option<Datapack>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ApplyOutcome {
    /// `withheld`: what the instance goes without. Its files are the
    /// instance's own, or the job's where the export already left them out.
    Applied {
        applied: Applied,
        withheld: Withheld,
    },
    /// The game is running there: nothing was written.
    Running,
    /// Whether the game runs cannot be told: the person says.
    Unknown,
    /// Another job's translation is applied there: undo that first.
    OtherJob,
}

/// Another job's translation in the same game.
pub(crate) struct Before {
    pub(crate) job: JobDir,
    /// It set the game's language too.
    pub(crate) language: bool,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UndoOutcome {
    /// `kept`: files changed after applying, left as they are.
    Undone {
        kept: usize,
    },
    Running,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Override,
    ResourcePack,
    Options,
}

/// One file applying wrote, in the order it was written.
#[derive(Debug, Serialize, Deserialize)]
struct Written {
    /// Inside the instance, `/`-separated.
    path: String,
    role: Role,
    /// SHA-256 of the file it replaced, kept as `backup`; none for a new file.
    before: Option<String>,
    backup: Option<String>,
    after: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Receipt {
    applied_ms: u64,
    /// What the job held then ([`crate::jobs::stamp`]); none when 2.0
    /// applied it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stamp: Option<String>,
    /// All that 2.0 compares.
    revision: u64,
    resource_pack: Option<String>,
    options: Option<options::Edit>,
    files: Vec<Written>,
    /// Folders applying makes, parents first.
    dirs: Vec<String>,
    #[serde(default)]
    datapack: Option<Datapack>,
}

#[derive(Serialize, Deserialize)]
struct AppliedNote {
    grant: DirectoryGrant,
    /// SHA-256 of the receipt as written.
    receipt: String,
    /// And of the shorter one that replaces it when some files could not be
    /// written. Both undo: a file never written is as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revised: Option<String>,
}

impl Workbench {
    pub async fn apply_state(&self, id: String) -> Result<ApplyState, String> {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            this.apply_view(&job)
        })
        .await
    }

    /// `game_closed` is the person's answer when the app cannot tell whether
    /// the game runs; a running game always refuses. `language` also sets the
    /// game's language to the job's.
    pub async fn apply_to_instance(
        &self,
        id: String,
        game_closed: bool,
        language: bool,
    ) -> Result<ApplyOutcome, String> {
        let lease = self.lease_for_change(&id, None).await?;
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            let _gate = this.apply_gate()?;
            let _applying = this.busy(crate::updater::Activity::Applying);
            let job = this.open_job(&id)?;
            let outcome = this.apply(&job, game_closed, language)?;
            if matches!(outcome, ApplyOutcome::Applied { .. }) {
                this.step_done(&job, FinishStep::Place)?;
                this.tell_job(&id);
            }
            Ok(outcome)
        })
        .await
    }

    pub async fn undo_apply(&self, id: String, game_closed: bool) -> Result<UndoOutcome, String> {
        let lease = self.lease_for_change(&id, None).await?;
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            let _gate = this.apply_gate()?;
            let _applying = this.busy(crate::updater::Activity::Applying);
            let job = this.open_job(&id)?;
            let outcome = this.undo(&job, game_closed)?;
            if matches!(outcome, UndoOutcome::Undone { .. }) {
                // What the person took out stays out.
                this.drop_step(&job, FinishStep::Place)?;
                this.tell_job(&id);
            }
            Ok(outcome)
        })
        .await
    }

    pub(crate) fn apply_gate(&self) -> Result<JobLock, String> {
        JobLock::try_take(&self.jobs_dir(), GATE)
            .map_err(detail)?
            .ok_or_else(|| "Another apply is still running.".into())
    }

    fn apply_view(&self, job: &JobDir) -> Result<ApplyState, String> {
        let mut state = ApplyState {
            blocked: None,
            instance: None,
            game: GameState::Unknown,
            language: None,
            can_enable: false,
            applied: None,
            other_job: false,
        };
        if self.is_example(job) {
            state.blocked = Some(Blocked::Example);
            return Ok(state);
        }
        if job.record.options.map {
            state.blocked = Some(Blocked::Map);
            return Ok(state);
        }
        if self.zip_of(Path::new(&job.record.modpack)).is_some() {
            state.blocked = Some(Blocked::Zip);
            return Ok(state);
        }
        let notes = Notes::new(self, job)?;
        let instance = match self.instance_for(job, &notes) {
            Ok(instance) => instance,
            Err(_) => {
                let bound = notes.get::<Instance>("instance").ok().flatten().is_some();
                state.blocked = Some(if bound {
                    Blocked::Moved
                } else {
                    Blocked::NoInstance
                });
                return Ok(state);
            }
        };
        let path = instance.grant.checked()?.to_owned();
        state.instance = instance.metadata.name.or_else(|| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        });
        // One applied before the job went on can still be taken out.
        state.applied = self
            .applied_receipt(job, &notes, &instance.grant)?
            .map(|receipt| summary(job, &receipt));
        if job.record.state != JobState::Completed {
            state.blocked = Some(Blocked::NotCompleted);
        }
        state.other_job =
            state.applied.is_none() && self.applied_elsewhere(job, &instance.grant)?.is_some();
        let root = open_root(&instance.grant)?;
        let game = game_folder(&root).map_err(detail)?;
        state.game = game::state(&path.join(game));
        if let Some(text) = read_options(&root, game) {
            state.language = options::language(&text);
            state.can_enable = options::readable(&text);
        }
        Ok(state)
    }

    /// Whether the game runs where the job's translation goes.
    pub(crate) fn game_of(&self, job: &JobDir) -> Result<GameState, String> {
        let grant = self.instance_for(job, &Notes::new(self, job)?)?.grant;
        let game = game_folder(&open_root(&grant)?).map_err(detail)?;
        Ok(game::state(&grant.checked()?.join(game)))
    }

    /// The job whose translation is in this job's instance, when it is
    /// another one's.
    pub(crate) fn applied_before(&self, job: &JobDir) -> Result<Option<Before>, String> {
        let grant = self.instance_for(job, &Notes::new(self, job)?)?.grant;
        let Some(other) = self.applied_elsewhere(job, &grant)? else {
            return Ok(None);
        };
        let receipt = self.applied_receipt(&other, &Notes::new(self, &other)?, &grant)?;
        let language = receipt
            .and_then(|receipt| receipt.options)
            .is_some_and(|edit| edit.lang.is_some());
        Ok(Some(Before {
            job: other,
            language,
        }))
    }

    pub(crate) fn apply(
        &self,
        job: &JobDir,
        game_closed: bool,
        language: bool,
    ) -> Result<ApplyOutcome, String> {
        if self.is_example(job) {
            return Err("The tutorial translation is not applied to an instance.".into());
        }
        if job.record.options.map {
            return Err("This job translates a map. Save a translated copy of it instead.".into());
        }
        if self.zip_of(Path::new(&job.record.modpack)).is_some() {
            return Err("apply-no-game: The pack came as a ZIP. No game runs in it.".into());
        }
        if job.record.state != JobState::Completed {
            return Err("Only a finished translation can be applied.".into());
        }
        let notes = Notes::new(self, job)?;
        let grant = self.instance_for(job, &notes)?.grant;
        if self.applied_elsewhere(job, &grant)?.is_some() {
            return Ok(ApplyOutcome::OtherJob);
        }
        let root = open_root(&grant)?;
        let game = game_folder(&root).map_err(detail)?;
        let game_path = grant.checked()?.join(game);
        if let Some(outcome) = refusal(game::state(&game_path), game_closed) {
            return Ok(outcome);
        }
        self.check_job_source(job)?;
        let previous = self.applied_receipt(job, &notes, &grant)?;
        let held = (stamp(job)?, Review::new(job).revision().map_err(detail)?);
        let stage = tempfile::Builder::new()
            .prefix(".apply-")
            .tempdir_in(&job.dir)
            .map_err(detail)?;
        // Applied before, the instance is read as it was then: what the game
        // has stays until there is something to put in its place.
        let originals = self.lend_originals(job)?;
        let exported = moru_runtime::export_job_with_options(
            job,
            self.fonts(),
            stage.path(),
            ManualExportOptions {
                bilingual: false,
                per_mod: false,
            },
            &self.export_name(job),
            None,
        )?;
        drop(originals);
        let file = |kind| {
            exported
                .files
                .iter()
                .find(|(found, _)| *found == kind)
                .map(|(_, path)| path)
        };
        let version = job.record.options.minecraft_version.as_deref();
        let format = moru_core::output::pack_format_for_minecraft_version(version, u32::MAX);
        let lang = language.then(|| options::game_language(&job.record.target, format <= 2));
        let lock = file(ExportKind::MoruLock).ok_or("The export has no translation record.")?;
        let rows = Rows(Lock::read(lock).map_err(detail)?);
        let nothing = |left_out: Vec<WithheldFile>| {
            let mut withheld = exported.withheld.clone();
            withheld.files.extend(left_out);
            format!("no installable translations in this job: {withheld}")
        };
        let (overrides, pack) = (file(ExportKind::Overrides), file(ExportKind::ResourcePack));
        if overrides.is_none() && pack.is_none() {
            return Err(nothing(Vec::new()));
        }
        // The export took a while: look again right before writing.
        if let Some(outcome) = refusal(game::state(&game_path), game_closed) {
            return Ok(outcome);
        }
        if let Some(previous) = previous {
            revert(&root, &Store::of(job), &previous)?;
            forget(job, &notes)?;
        }
        let mut plan = Plan::new(&root, game);
        if let Some(overrides) = overrides {
            plan.overrides(overrides, &rows)?;
        }
        if let Some(pack) = pack {
            plan.resource_pack(pack, &rows)?;
        }
        plan.options(lang.as_deref(), format <= 3);
        if !plan.installs() {
            return Err(nothing(plan.left_out));
        }
        let store = Store::fresh(job).map_err(detail)?;
        let mut receipt = plan.backup(&store, held)?;
        let written = serde_json::to_vec(&receipt).map_err(detail)?;
        store.write_receipt(&written).map_err(detail)?;
        let mut note = AppliedNote {
            grant,
            receipt: digest(&written),
            revised: None,
        };
        notes.put(NOTE, Some(&note))?;
        let installed = plan.install(|file| self.placed(job, file)).and_then(|()| {
            if plan.installs() {
                Ok(())
            } else {
                Err(nothing(std::mem::take(&mut plan.left_out)))
            }
        });
        if let Err(error) = installed {
            // Every file goes back as it was, and the record with it. A record
            // that could not be undone stays, so 되돌리기 can finish it.
            return Err(match revert(&root, &store, &receipt) {
                Ok(_) => match forget(job, &notes) {
                    Ok(()) => error,
                    Err(cleanup) => format!("{error} ({cleanup})"),
                },
                Err(undo) => format!("{error} Undo did not finish: {undo}"),
            });
        }
        if plan.steps.len() < receipt.files.len() {
            plan.keep_written(&mut receipt);
            let revised = serde_json::to_vec(&receipt).map_err(detail)?;
            note.revised = Some(digest(&revised));
            notes.put(NOTE, Some(&note))?;
            store.write_receipt(&revised).map_err(detail)?;
        }
        let mut withheld = exported.withheld;
        withheld.files.append(&mut plan.left_out);
        Ok(ApplyOutcome::Applied {
            applied: summary(job, &receipt),
            withheld,
        })
    }

    pub(crate) fn undo(&self, job: &JobDir, game_closed: bool) -> Result<UndoOutcome, String> {
        let notes = Notes::new(self, job)?;
        let grant = self.instance_for(job, &notes)?.grant;
        let Some(receipt) = self.applied_receipt(job, &notes, &grant)? else {
            return Err("This translation is not applied to its instance.".into());
        };
        let root = open_root(&grant)?;
        let game = game_folder(&root).map_err(detail)?;
        match refusal(game::state(&grant.checked()?.join(game)), game_closed) {
            Some(ApplyOutcome::Running) => return Ok(UndoOutcome::Running),
            Some(_) => return Ok(UndoOutcome::Unknown),
            None => {}
        }
        let kept = revert(&root, &Store::of(job), &receipt)?;
        forget(job, &notes)?;
        Ok(UndoOutcome::Undone { kept })
    }

    /// This job's receipt, when its note says it applied to `grant`.
    fn applied_receipt(
        &self,
        job: &JobDir,
        notes: &Notes,
        grant: &DirectoryGrant,
    ) -> Result<Option<Receipt>, String> {
        let Some(note) = notes.get::<Option<AppliedNote>>(NOTE)?.flatten() else {
            return Ok(None);
        };
        if note.grant != *grant {
            return Err("The translation was applied to another folder.".into());
        }
        Store::of(job).receipt(&note).map(Some)
    }

    /// Another job whose translation is applied to the instance.
    fn applied_elsewhere(
        &self,
        job: &JobDir,
        grant: &DirectoryGrant,
    ) -> Result<Option<JobDir>, String> {
        for entry in fs::read_dir(self.jobs_dir()).map_err(detail)? {
            let entry = entry.map_err(detail)?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if id == job.record.id || !safe_id(&id) || !entry.path().join("job.json").is_file() {
                continue;
            }
            let Ok(other) = self.open_job(&id) else {
                continue;
            };
            let note = Notes::new(self, &other)
                .and_then(|notes| notes.get::<Option<AppliedNote>>(NOTE))
                .ok()
                .flatten()
                .flatten();
            if note.is_some_and(|note| note.grant == *grant) {
                return Ok(Some(other));
            }
        }
        Ok(None)
    }

    /// While a translation from this job's source language is in its
    /// instance, lend the instance as it was before to the job's export or
    /// publication (see `originals_of`).
    pub(crate) fn lend_originals(
        &self,
        job: &JobDir,
    ) -> Result<Option<moru_runtime::originals::Lent>, String> {
        let instance = Path::new(&job.record.modpack);
        let source = &job.record.source;
        Ok(self
            .originals_of(instance, source)?
            .map(|overlay| moru_runtime::originals::lend(instance, source, overlay)))
    }

    /// The instance in `folder` as it was before a translation from `source`
    /// was applied there, whichever job applied it: the files it replaced,
    /// read from the backup and checked against their hashes, and the files it
    /// added as missing. A file changed since it was written is the
    /// instance's own and is read as it is. None when nothing is applied
    /// there, or the applied translation read another language: then the
    /// applied text is what a translation from it reads.
    pub(crate) fn originals_of(
        &self,
        folder: &Path,
        source: &str,
    ) -> Result<Option<Overlay>, String> {
        let Some((job, note)) = self.applied_in(folder)? else {
            return Ok(None);
        };
        if !job.record.source.eq_ignore_ascii_case(source) {
            return Ok(None);
        }
        let store = Store::of(&job);
        let receipt = store.receipt(&note)?;
        let root = open_root(&note.grant)?;
        let mut overlay = Overlay::default();
        for file in &receipt.files {
            let fail = |error: io::Error| format!("{}: {error}", file.path);
            match at(&root, &file.path, None, look).map_err(fail)? {
                Some(Now::File(digest, _)) if digest == file.after => {}
                _ => continue,
            }
            let original = match (&file.before, &file.backup) {
                (Some(before), Some(backup)) => {
                    let mut bytes = Vec::new();
                    store
                        .open(backup)
                        .and_then(|mut copy| copy.read_to_end(&mut bytes))
                        .map_err(fail)?;
                    if digest(&bytes) != *before {
                        return Err("The apply backup was changed outside the app.".into());
                    }
                    Some(bytes)
                }
                _ => None,
            };
            overlay.insert(file.path.clone(), original);
        }
        Ok((!overlay.is_empty()).then_some(overlay))
    }

    /// The job whose translation is in `folder` now, with its note; one
    /// instance holds one job's translation at a time.
    fn applied_in(&self, folder: &Path) -> Result<Option<(JobDir, AppliedNote)>, String> {
        for entry in fs::read_dir(self.jobs_dir()).map_err(detail)? {
            let entry = entry.map_err(detail)?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !safe_id(&id) || !entry.path().join("job.json").is_file() {
                continue;
            }
            let Ok(job) = self.open_job(&id) else {
                continue;
            };
            let note = Notes::new(self, &job)
                .and_then(|notes| notes.get::<Option<AppliedNote>>(NOTE))
                .ok()
                .flatten()
                .flatten();
            if let Some(note) = note
                && note.grant.checked().is_ok_and(|path| path == folder)
            {
                return Ok(Some((job, note)));
            }
        }
        Ok(None)
    }

    /// Whether this job's translation is in its instance now.
    pub(crate) fn has_apply(&self, job: &JobDir) -> bool {
        Notes::new(self, job)
            .and_then(|notes| notes.get::<Option<AppliedNote>>(NOTE))
            .is_ok_and(|note| note.flatten().is_some())
    }
}

/// What a game state means for writing: nothing while it runs, the person's
/// word when it cannot be told.
fn refusal(state: GameState, closed: bool) -> Option<ApplyOutcome> {
    match state {
        GameState::Closed => None,
        GameState::Running => Some(ApplyOutcome::Running),
        GameState::Unknown if closed => None,
        GameState::Unknown => Some(ApplyOutcome::Unknown),
    }
}

fn summary(job: &JobDir, receipt: &Receipt) -> Applied {
    let edit = receipt.options.as_ref();
    let files = || {
        receipt
            .files
            .iter()
            .filter(|file| file.role != Role::Options)
    };
    Applied {
        applied_ms: receipt.applied_ms,
        resource_pack: receipt.resource_pack.clone(),
        enabled: edit.is_some_and(|edit| edit.pack.is_some()),
        language: edit
            .and_then(|edit| edit.lang.as_ref())
            .map(|lang| lang.after.clone()),
        created: files().filter(|file| file.before.is_none()).count(),
        replaced: files().filter(|file| file.before.is_some()).count(),
        datapack: receipt.datapack.clone(),
        // Unreadable review history surfaces where it is used.
        behind: moved_on(
            job,
            receipt.stamp.as_deref(),
            Some(receipt.revision),
            &Store::of(job).0.join(RECEIPT),
        )
        .unwrap_or(false),
    }
}

fn forget(job: &JobDir, notes: &Notes) -> Result<(), String> {
    notes.put(NOTE, None::<AppliedNote>)?;
    Store::of(job).clear().map_err(detail)
}

/// The instance folder, held for the whole apply: still the granted folder.
fn open_root(grant: &DirectoryGrant) -> Result<Dir, String> {
    let path = grant.checked()?;
    let root = Dir::open(path).map_err(detail)?;
    if !root.is(grant.checked()?).map_err(detail)? {
        return Err("The folder moved or was replaced. Choose the original folder again.".into());
    }
    Ok(root)
}

/// The game's folder in the instance: the instance itself when it holds the
/// mods or the options, else its `.minecraft` or `minecraft` folder that does.
fn game_folder(root: &Dir) -> io::Result<&'static str> {
    let played = |dir: &Dir| -> io::Result<bool> {
        Ok(!matches!(dir.entry("mods")?, Entry::Missing)
            || !matches!(dir.entry(OPTIONS)?, Entry::Missing))
    };
    if played(root)? {
        return Ok("");
    }
    for folder in GAME_DIRS {
        if let Some((dir, _)) = root.child(folder, false)?
            && played(&dir)?
        {
            return Ok(folder);
        }
    }
    Ok("")
}

fn inside(game: &str, name: &str) -> String {
    if game.is_empty() {
        name.to_owned()
    } else {
        format!("{game}/{name}")
    }
}

/// Where the world datapack goes, inside the game folder: a global loader's
/// folder when the pack has one (the scanner's pack roots, as the instance
/// or its `config/` holds them, then Global Packs), else each world's
/// `datapacks/`; nowhere when there is neither.
fn datapack_place(root: &Dir, game: &str) -> io::Result<(Datapack, Vec<String>)> {
    let loaders = moru_core::scanner::PACK_ROOTS
        .iter()
        .filter(|(folder, kind)| *kind == "datapacks" && *folder != "datapacks")
        .flat_map(|(folder, _)| [format!("config/{folder}"), (*folder).to_owned()])
        .chain(["global_packs/required_data".to_owned()]);
    for folder in loaders {
        if at(root, &inside(game, &format!("{folder}/.")), None, |_, _| {
            Ok(())
        })?
        .is_some()
        {
            // The pack's own folder comes with its files.
            return Ok((
                Datapack::Loader {
                    folder: folder.clone(),
                },
                vec![folder],
            ));
        }
    }
    let saves = inside(game, "saves");
    let mut worlds =
        at(root, &format!("{saves}/."), None, |saves, _| saves.names())?.unwrap_or_default();
    worlds.sort_unstable();
    let mut folders = Vec::new();
    for world in worlds {
        if world.starts_with('.') || validate_relative_path(&world).is_err() {
            continue;
        }
        let level = at(
            root,
            &format!("{saves}/{world}/level.dat"),
            None,
            |dir, name| dir.entry(name),
        )?;
        if matches!(level, Some(Entry::File(_))) {
            folders.push(format!("saves/{world}/datapacks"));
        }
    }
    let place = match folders.len() {
        0 => Datapack::Manual,
        worlds => Datapack::Worlds { worlds },
    };
    Ok((place, folders))
}

/// Run `then` on the folder holding `path` and its file name. Missing folders
/// are made when `made` collects them, else there is nothing to run on.
fn at<T>(
    root: &Dir,
    path: &str,
    mut made: Option<&mut Vec<String>>,
    then: impl FnOnce(&Dir, &str) -> io::Result<T>,
) -> io::Result<Option<T>> {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut held: Option<Dir> = None;
    let mut walked = 0;
    for part in folders.split('/').filter(|part| !part.is_empty()) {
        walked += part.len() + usize::from(walked > 0);
        let parent = held.as_ref().unwrap_or(root);
        match parent.child(part, made.is_some())? {
            Some((dir, created)) => {
                if created && let Some(made) = made.as_deref_mut() {
                    made.push(folders[..walked].to_owned());
                }
                held = Some(dir);
            }
            None => return Ok(None),
        }
    }
    then(held.as_ref().unwrap_or(root), name).map(Some)
}

/// The game's options; none when there are none the app can read and write
/// back: a missing file, a link, or one the game could not have written.
fn read_options(root: &Dir, game: &str) -> Option<String> {
    let bytes = at(root, &inside(game, OPTIONS), None, |dir, name| {
        let mut bytes = Vec::new();
        dir.read(name)?
            .take(MAX_OPTIONS + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    })
    .ok()??;
    (bytes.len() as u64 <= MAX_OPTIONS)
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
}

/// How many translated rows each exported file has.
struct Rows(Lock);

impl Rows {
    fn overrides(&self, name: &str) -> usize {
        self.0
            .files()
            .get(&format!("{OVERRIDES_DIRNAME}/{name}"))
            .map_or(0, |file| file.entries().len())
    }

    fn resource_pack(&self) -> usize {
        let tree = format!("{RESOURCEPACK_DIRNAME}/");
        self.0
            .files()
            .iter()
            .filter(|(id, _)| id.starts_with(&tree))
            .map(|(_, file)| file.entries().len())
            .sum()
    }
}

enum Source {
    Bytes(Vec<u8>),
    File(PathBuf),
}

struct Step {
    path: String,
    role: Role,
    source: Source,
    after: String,
    /// The translated rows it brings.
    rows: usize,
    /// The file being replaced, when there is one.
    keep: Option<Keep>,
}

/// What applying writes. A file that can't be written is left out with its
/// reason, and the rest is applied without it.
struct Plan<'a> {
    root: &'a Dir,
    game: &'a str,
    steps: Vec<Step>,
    left_out: Vec<WithheldFile>,
    /// Paths taken so far, folded: Windows and macOS see one file for both
    /// spellings.
    taken: HashSet<String>,
    resource_pack: Option<String>,
    options: Option<options::Edit>,
    /// Folders to make, parents first.
    dirs: Vec<String>,
    datapack: Option<Datapack>,
}

impl<'a> Plan<'a> {
    fn new(root: &'a Dir, game: &'a str) -> Self {
        Self {
            root,
            game,
            steps: Vec::new(),
            left_out: Vec::new(),
            taken: HashSet::new(),
            resource_pack: None,
            options: None,
            dirs: Vec::new(),
            datapack: None,
        }
    }

    /// Whether anything of the translation itself goes in.
    fn installs(&self) -> bool {
        self.steps.iter().any(|step| step.role != Role::Options)
    }

    /// Takes the step when its file can go where it belongs; true when so.
    fn add(&mut self, mut step: Step) -> bool {
        match self.target(&step.path) {
            Ok(keep) => {
                step.keep = keep;
                self.steps.push(step);
                true
            }
            Err(reason) => {
                self.leave_out(step, reason);
                false
            }
        }
    }

    fn leave_out(&mut self, step: Step, reason: String) {
        match step.role {
            Role::Override => {}
            Role::ResourcePack => self.resource_pack = None,
            Role::Options => self.options = None,
        }
        self.left_out.push(WithheldFile {
            file: step.path,
            reason,
            rows: step.rows,
        });
    }

    /// The file standing at `path`, if any, checked before anything is
    /// written: each folder on the way is a real folder, the file a plain
    /// file, and no other step writes it. Notes the folders to make.
    fn target(&mut self, path: &str) -> Result<Option<Keep>, String> {
        if validate_relative_path(path).is_err() {
            return Err("the file's path is not allowed on every system".into());
        }
        if !self.taken.insert(path.to_lowercase()) {
            return Err("another file of the same path is delivered".into());
        }
        let found = at(self.root, path, None, |dir, name| dir.entry(name));
        match found.map_err(|error| cause(&error))? {
            Some(Entry::File(keep)) => return Ok(Some(keep)),
            Some(Entry::Missing) => return Ok(None),
            Some(Entry::Other) => return Err("not a plain file".into()),
            None => {}
        }
        // The folders from the first missing one down are made.
        let folders = path.rsplit_once('/').map_or("", |(folders, _)| folders);
        let mut held: Option<Dir> = None;
        let mut walked = 0;
        let mut missing = false;
        for part in folders.split('/').filter(|part| !part.is_empty()) {
            walked += part.len() + usize::from(walked > 0);
            if !missing {
                let child = held.as_ref().unwrap_or(self.root).child(part, false);
                match child.map_err(|error| cause(&error))? {
                    Some((dir, _)) => {
                        held = Some(dir);
                        continue;
                    }
                    None => missing = true,
                }
            }
            let folder = &folders[..walked];
            if self.taken.insert(format!("{folder}/")) {
                self.dirs.push(folder.to_owned());
            }
        }
        Ok(None)
    }

    /// Every file in the overrides archive, read and checked before anything is written.
    fn overrides(&mut self, archive: &Path, rows: &Rows) -> Result<(), String> {
        let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive).map_err(detail)?))
            .map_err(detail)?;
        if zip.len() > MAX_FILES {
            return Err("The overrides archive has too many files.".into());
        }
        let mut total = 0u64;
        let mut files = Vec::with_capacity(zip.len());
        for index in 0..zip.len() {
            let mut member = zip.by_index(index).map_err(detail)?;
            if member.is_dir() {
                continue;
            }
            let name = member.name().map_err(detail)?.into_owned();
            if !member.is_file() {
                return Err(format!("{name}: not a plain file"));
            }
            total = total.saturating_add(member.size());
            if total > MAX_OVERRIDES {
                return Err("The overrides archive is too large.".into());
            }
            let mut bytes = Vec::with_capacity(usize::try_from(member.size()).unwrap_or(0));
            (&mut member)
                .take(MAX_OVERRIDES + 1)
                .read_to_end(&mut bytes)
                .map_err(detail)?;
            files.push((name, bytes));
        }
        files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let file = |path: String, bytes: Vec<u8>, rows: usize| Step {
            path,
            role: Role::Override,
            after: digest(&bytes),
            source: Source::Bytes(bytes),
            rows,
            keep: None,
        };
        let mut datapack = Vec::new();
        for (name, bytes) in files {
            let rows = rows.overrides(&name);
            if let Some(inside_pack) = name.strip_prefix(WORLD_DATAPACKS) {
                // The pack folder goes where the game loads it, not its note.
                if inside_pack.starts_with(&format!("{DATAPACK}/")) {
                    datapack.push((inside_pack.to_owned(), bytes, rows));
                }
                continue;
            }
            self.add(file(name, bytes, rows));
        }
        if datapack.is_empty() {
            return Ok(());
        }
        let (place, folders) = datapack_place(self.root, self.game).map_err(detail)?;
        for folder in folders {
            for (inside_pack, bytes, rows) in &datapack {
                let path = inside(self.game, &format!("{folder}/{inside_pack}"));
                self.add(file(path, bytes.clone(), *rows));
            }
        }
        self.datapack = Some(place);
        Ok(())
    }

    fn resource_pack(&mut self, pack: &Path, rows: &Rows) -> Result<(), String> {
        let name = pack
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Non-Unicode resource pack name.")?
            .to_owned();
        let after = pump(
            &mut BufReader::new(File::open(pack).map_err(detail)?),
            &mut io::sink(),
        )
        .map_err(detail)?;
        let step = Step {
            path: inside(self.game, &format!("{PACKS}/{name}")),
            role: Role::ResourcePack,
            source: Source::File(pack.to_owned()),
            after,
            rows: rows.resource_pack(),
            keep: None,
        };
        if self.add(step) {
            self.resource_pack = Some(name);
        }
        Ok(())
    }

    /// Our pack on top in `options.txt`, and the language when asked. A
    /// missing file stays missing: a game that never ran writes its own, and a
    /// pack shipping default options copies them only when there is none.
    fn options(&mut self, lang: Option<&str>, legacy: bool) {
        let Some(text) = read_options(self.root, self.game) else {
            return;
        };
        let pack = self
            .resource_pack
            .as_deref()
            .map(|name| options::pack_id(name, legacy));
        let Some((text, Some(edit))) = options::edit(&text, pack.as_deref(), lang, legacy) else {
            return;
        };
        let bytes = text.into_bytes();
        let step = Step {
            path: inside(self.game, OPTIONS),
            role: Role::Options,
            after: digest(&bytes),
            source: Source::Bytes(bytes),
            rows: 0,
            keep: None,
        };
        if self.add(step) {
            self.options = Some(edit);
        }
    }

    /// Copy every file about to be replaced into the store; the receipt, with
    /// the job's stamp and review revision. A file that can't be read is not
    /// replaced.
    fn backup(
        &mut self,
        store: &Store,
        (stamp, revision): (Option<String>, u64),
    ) -> Result<Receipt, String> {
        let mut files = Vec::with_capacity(self.steps.len());
        for step in std::mem::take(&mut self.steps) {
            let kept = match step.keep {
                None => None,
                Some(_) => match at(self.root, &step.path, None, |dir, name| dir.read(name)) {
                    Ok(Some(mut original)) => Some(
                        store
                            .keep(files.len(), &mut original)
                            .map_err(|error| format!("{}: {}", step.path, cause(&error)))?,
                    ),
                    Ok(None) => {
                        self.leave_out(step, "not found".into());
                        continue;
                    }
                    Err(error) => {
                        self.leave_out(step, cause(&error));
                        continue;
                    }
                },
            };
            let (backup, before) = kept.unzip();
            files.push(Written {
                path: step.path.clone(),
                role: step.role,
                before,
                backup,
                after: step.after.clone(),
            });
            self.steps.push(step);
        }
        Ok(Receipt {
            applied_ms: now_ms(),
            stamp,
            revision,
            resource_pack: self.resource_pack.clone(),
            options: self.options.clone(),
            files,
            datapack: self.datapack.clone(),
            dirs: std::mem::take(&mut self.dirs),
        })
    }

    /// Write every file that can be written. A full disk stops it all: what
    /// still fits would be a random part of the translation.
    fn install(&mut self, wrote: impl Fn(&str)) -> Result<(), String> {
        let mut made = Vec::new();
        for step in std::mem::take(&mut self.steps) {
            let turns_on = |edit: &options::Edit| edit.pack.is_some();
            if step.role == Role::Options
                && self.resource_pack.is_none()
                && self.options.as_ref().is_some_and(turns_on)
            {
                // The pack it turns on could not be written.
                self.options = None;
                continue;
            }
            let mut source: Box<dyn Read> = match &step.source {
                Source::Bytes(bytes) => Box::new(bytes.as_slice()),
                Source::File(path) => match File::open(path) {
                    Ok(file) => Box::new(BufReader::new(file)),
                    Err(error) => {
                        self.leave_out(step, cause(&error));
                        continue;
                    }
                },
            };
            let written = at(self.root, &step.path, Some(&mut made), |dir, name| {
                dir.write(name, &mut source, step.keep, &step.after)
            });
            drop(source);
            match written {
                Ok(_) => {
                    wrote(&step.path);
                    self.steps.push(step);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
                    ) =>
                {
                    return Err(format!("{}: {}", step.path, cause(&error)));
                }
                Err(error) => self.leave_out(step, cause(&error)),
            }
        }
        Ok(())
    }

    /// The receipt without the files that could not be written.
    fn keep_written(&self, receipt: &mut Receipt) {
        let written: HashSet<&str> = self.steps.iter().map(|step| step.path.as_str()).collect();
        receipt
            .files
            .retain(|file| written.contains(file.path.as_str()));
        receipt.resource_pack.clone_from(&self.resource_pack);
        receipt.options.clone_from(&self.options);
    }
}

/// What is at a written path now.
enum Now {
    Missing,
    File(String, Keep),
    Other,
}

/// Put back what the receipt wrote, newest first: a replaced file gets its
/// copy back, a new file goes, and so does every folder made for them once
/// empty. A file changed since it was written stays as it is and is counted,
/// except `options.txt`, which loses only our entries. Running it twice is
/// harmless, so an undo that stopped halfway can simply run again.
fn revert(root: &Dir, store: &Store, receipt: &Receipt) -> Result<usize, String> {
    let mut kept = 0;
    for file in receipt.files.iter().rev() {
        let fail = |error: io::Error| format!("{}: {error}", file.path);
        let current = at(root, &file.path, None, look)
            .map_err(fail)?
            .unwrap_or(Now::Missing);
        match (&file.before, current) {
            (None, Now::File(digest, _)) if digest == file.after => {
                at(root, &file.path, None, |dir, name| dir.remove(name)).map_err(fail)?;
            }
            (None, Now::Missing) => {}
            (Some(before), Now::File(digest, _)) if digest == *before => {}
            (Some(before), Now::File(digest, keep)) if digest == file.after => {
                restore(root, store, file, before, Some(keep)).map_err(fail)?;
            }
            (Some(before), Now::Missing) => {
                restore(root, store, file, before, None).map_err(fail)?
            }
            (Some(_), Now::File(_, keep)) if file.role == Role::Options => {
                let edit = receipt
                    .options
                    .as_ref()
                    .ok_or("The apply record has no options edit.")?;
                unedit(root, &file.path, edit, keep).map_err(fail)?;
            }
            _ => kept += 1,
        }
    }
    for dir in receipt.dirs.iter().rev() {
        // Only an empty folder goes; one holding anything else stays.
        let _ = at(root, dir, None, |parent, name| parent.remove_dir(name));
    }
    Ok(kept)
}

fn look(dir: &Dir, name: &str) -> io::Result<Now> {
    Ok(match dir.entry(name)? {
        Entry::Missing => Now::Missing,
        Entry::Other => Now::Other,
        Entry::File(keep) => Now::File(pump(&mut dir.read(name)?, &mut io::sink())?, keep),
    })
}

fn restore(
    root: &Dir,
    store: &Store,
    file: &Written,
    before: &str,
    keep: Option<Keep>,
) -> io::Result<()> {
    let backup = file
        .backup
        .as_deref()
        .ok_or_else(|| io::Error::other("the apply record has no copy of it"))?;
    let mut copy = store.open(backup)?;
    // A copy that no longer matches its hash fails the write and stays unused.
    at(root, &file.path, Some(&mut Vec::new()), |dir, name| {
        dir.write(name, &mut copy, keep, before)
    })?;
    Ok(())
}

/// Take our entries out of an `options.txt` the game wrote since.
fn unedit(root: &Dir, path: &str, edit: &options::Edit, keep: Keep) -> io::Result<()> {
    at(root, path, None, |dir, name| {
        let mut text = String::new();
        dir.read(name)?
            .take(MAX_OPTIONS + 1)
            .read_to_string(&mut text)?;
        if text.len() as u64 > MAX_OPTIONS {
            return Err(io::Error::other("too large to be the game's options"));
        }
        let reverted = options::revert(&text, edit);
        if reverted == text {
            return Ok(());
        }
        let bytes = reverted.into_bytes();
        dir.write(name, &mut bytes.as_slice(), Some(keep), &digest(&bytes))
    })?;
    Ok(())
}

/// The job's apply record in its app data.
struct Store(PathBuf);

impl Store {
    fn of(job: &JobDir) -> Self {
        Self(job.dir.join(STORE))
    }

    /// An empty store, without anything an interrupted apply left.
    fn fresh(job: &JobDir) -> io::Result<Self> {
        let store = Self::of(job);
        store.clear()?;
        fs::create_dir_all(store.0.join(BACKUPS))?;
        Ok(store)
    }

    fn clear(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.0) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Keep a copy of a file about to be replaced: its name and SHA-256.
    fn keep(&self, index: usize, data: &mut dyn Read) -> io::Result<(String, String)> {
        let name = format!("{BACKUPS}/{index}");
        let mut file = File::create_new(self.0.join(&name))?;
        let digest = pump(data, &mut file)?;
        file.sync_all()?;
        Ok((name, digest))
    }

    fn open(&self, name: &str) -> io::Result<File> {
        let valid = name
            .strip_prefix(BACKUPS)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|index| {
                !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())
            });
        if !valid {
            return Err(io::Error::other("the apply record names no copy"));
        }
        File::open(self.0.join(name))
    }

    fn write_receipt(&self, bytes: &[u8]) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(self.0.join(RECEIPT))
            .map_err(|error| error.error)?;
        Ok(())
    }

    /// The receipt, when it is one the note names.
    fn receipt(&self, note: &AppliedNote) -> Result<Receipt, String> {
        let mut bytes = Vec::new();
        File::open(self.0.join(RECEIPT))
            .and_then(|file| file.take(MAX_RECEIPT + 1).read_to_end(&mut bytes))
            .map_err(detail)?;
        let found = digest(&bytes);
        if found != note.receipt && Some(&found) != note.revised.as_ref() {
            return Err("The apply record was changed outside the app.".into());
        }
        let receipt: Receipt = serde_json::from_slice(&bytes).map_err(detail)?;
        if receipt
            .files
            .iter()
            .map(|file| file.path.as_str())
            .chain(receipt.dirs.iter().map(String::as_str))
            .any(|path| validate_relative_path(path).is_err())
        {
            return Err("The apply record names a path outside the instance.".into());
        }
        Ok(receipt)
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

fn digest(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&SHA256, bytes).as_ref())
}

/// Copy `data` into `out`; the SHA-256 of what went through.
fn pump(data: &mut dyn Read, out: &mut dyn Write) -> io::Result<String> {
    let mut hash = Context::new(&SHA256);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match data.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hash.update(&buffer[..read]);
        out.write_all(&buffer[..read])?;
    }
    Ok(hex(hash.finish().as_ref()))
}
