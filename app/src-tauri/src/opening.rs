//! What a person hands over to translate, picked in a dialog or dropped on
//! the window: the folder of a modpack or a map, or either in one file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moru_cli::desktop_inputs::{directory, regular_file};
use moru_core::pack_zip::PackZip;
use moru_core::{scanner, world};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::locations::identity::GAME_DIRS;
use crate::locations::instance_metadata;
use crate::{Environment, Workbench, blocking, detail, lock, path_text, read_json, write_json};

const UNPACKED: &str = "unpacked";
/// Beside an unpacked pack, once all of it is there.
const NOTE: &str = "zip.json";
const UNKNOWN: &str = "pack-unknown: This is no modpack and no Minecraft Java world.";

/// A pack that came in one file. There is no game to put its translation into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromZip {
    /// Mods the file only names: their text is not there to translate.
    pub missing_mods: usize,
}

/// A drag over the window. The page never learns what was dropped, only
/// that it can have it opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DropEvent {
    Over,
    Left,
    Dropped { token: Uuid },
}

type Watch = Arc<dyn Fn(DropEvent) + Send + Sync>;

#[derive(Default)]
pub(crate) struct Drops {
    watch: Mutex<Option<Watch>>,
    /// The last ones, until the page opens them.
    dropped: Mutex<Option<(Uuid, Vec<PathBuf>)>>,
}

/// The folder the game runs in: `path`, or the one a launcher keeps in its
/// instance's.
fn game_folder(path: &Path) -> Option<PathBuf> {
    let played = |folder: &Path| {
        let mut folders = scanner::FOLDERS.iter();
        folders.any(|name| folder.join(name).is_dir())
    };
    if played(path) {
        return Some(path.to_owned());
    }
    let mut inside = GAME_DIRS.iter().map(|name| path.join(name));
    inside.find(|folder| played(folder))?.canonicalize().ok()
}

fn unreadable(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => format!("disk-full: {error}"),
        _ => format!("zip-unreadable: {error}"),
    }
}

impl Workbench {
    /// Take `path` for the next job. What is in it says what it is, whatever
    /// the person was asked for.
    pub(crate) fn open_path(&self, path: &Path) -> Result<String, String> {
        // A desktop moved to another drive is a link to the person's folder.
        let path = path.canonicalize().map_err(detail)?;
        let is_example = match &self.0.environment {
            Environment::Native { example } => example
                .canonicalize()
                .is_ok_and(|root| path.starts_with(root)),
            Environment::Portable { fixture, .. } if path.starts_with(fixture) => false,
            Environment::Portable { .. } => {
                return Err("The QA host can only open its configured fixture.".into());
            }
        };
        if path.is_file() {
            return self.open_file(&regular_file(&path)?);
        }
        let path = directory(&path)?;
        if !path.join("level.dat").is_file()
            && let Some(game) = game_folder(&path)
        {
            return self.select(game, is_example);
        }
        match world::holds_save(&path)? {
            true => self.select(path, false),
            false => Err(UNKNOWN.into()),
        }
    }

    fn open_file(&self, file: &Path) -> Result<String, String> {
        let Some(mut pack) = PackZip::open(file).map_err(unreadable)? else {
            return match world::holds_save(file)? {
                true => self.select(file.to_owned(), false),
                false => Err(UNKNOWN.into()),
            };
        };
        let folder = self.unpack(file, &mut pack)?;
        if pack.missing_mods > 0
            && let Some((game, metadata)) = self.installed(&instance_metadata(&folder))?
        {
            // The same pack with its mods: the one that is played.
            return self.select_with(game, false, Some(metadata));
        }
        self.select(folder, false)
    }

    /// Lay `pack` out under the app's data. The same file always goes to the
    /// same folder, so that a pack handed over twice is one pack.
    fn unpack(&self, file: &Path, pack: &mut PackZip) -> Result<PathBuf, String> {
        let _one = lock(&self.0.unpacking);
        let info = file.metadata().map_err(detail)?;
        let id = format!("{file:?} {} {:?}", info.len(), info.modified().ok());
        let id = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
        let home = self
            .0
            .data
            .join(UNPACKED)
            .join(URL_SAFE_NO_PAD.encode(&id.as_ref()[..12]));
        // A name Windows would cut short is no name for a folder.
        let name = file.file_stem().and_then(|name| name.to_str());
        let name = name.map(|name| name.trim_end_matches([' ', '.']));
        let folder = home.join(name.filter(|name| !name.is_empty()).unwrap_or("modpack"));
        if !home.join(NOTE).is_file() {
            self.forget_unpacked();
            let _ = fs::remove_dir_all(&home);
            fs::create_dir_all(&folder).map_err(unreadable)?;
            let laid_out = pack.unpack(&folder).map_err(unreadable).and_then(|()| {
                let note = FromZip {
                    missing_mods: pack.missing_mods,
                };
                write_json(&home.join(NOTE), &note)
            });
            if let Err(error) = laid_out {
                let _ = fs::remove_dir_all(&home);
                return Err(error);
            }
        }
        folder.canonicalize().map_err(detail)
    }

    /// The note of the pack in `folder`, when it came in one file.
    pub(crate) fn zip_of(&self, folder: &Path) -> Option<FromZip> {
        let home = folder.strip_prefix(self.0.data.join(UNPACKED)).ok()?;
        let home = home.components().next()?;
        let note = self.0.data.join(UNPACKED).join(home).join(NOTE);
        read_json(&note).ok().flatten()
    }

    /// Unpacked packs that no job reads and nobody has open.
    pub(crate) fn spare_unpacked(&self) -> Vec<PathBuf> {
        let jobs = self.job_ids().into_iter().filter_map(|id| {
            let job = self.open_job(&id).ok()?;
            Some(PathBuf::from(job.record.modpack))
        });
        let open = lock(&self.0.selected)
            .as_ref()
            .map(|open| open.path.clone());
        let used: Vec<PathBuf> = jobs.chain(open).collect();
        let folders = fs::read_dir(self.0.data.join(UNPACKED));
        folders
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|folder| !used.iter().any(|path| path.starts_with(folder)))
            .collect()
    }

    pub(crate) fn forget_unpacked(&self) {
        for folder in self.spare_unpacked() {
            if let Err(error) = fs::remove_dir_all(&folder) {
                moru_core::warn!("{} was not removed: {error}", path_text(&folder));
            }
        }
    }

    /// Tell `watch` of what is dragged over the window from now on.
    pub fn watch_drops(&self, watch: impl Fn(DropEvent) + Send + Sync + 'static) {
        *lock(&self.0.drops.watch) = Some(Arc::new(watch));
    }

    pub fn drag(&self, event: DropEvent) {
        let watch = lock(&self.0.drops.watch).clone();
        if let Some(watch) = watch {
            watch(event);
        }
    }

    /// The system says these were let go over the window.
    pub fn dropped(&self, paths: Vec<PathBuf>) {
        let token = Uuid::new_v4();
        *lock(&self.0.drops.dropped) = Some((token, paths));
        self.drag(DropEvent::Dropped { token });
    }

    /// The one thing that was dropped last, when `token` is still for it.
    pub(crate) fn last_dropped(&self, token: Uuid) -> Option<PathBuf> {
        let dropped = lock(&self.0.drops.dropped);
        let (_, paths) = dropped.as_ref().filter(|(last, _)| *last == token)?;
        match paths.as_slice() {
            [path] => Some(path.clone()),
            _ => None,
        }
    }

    pub(crate) fn forget_dropped(&self, token: Uuid) {
        lock(&self.0.drops.dropped).take_if(|(last, _)| *last == token);
    }

    pub async fn open_dropped(&self, token: Uuid) -> Result<String, String> {
        let this = self.clone();
        blocking(move || {
            let dropped = lock(&this.0.drops.dropped).take_if(|(last, _)| *last == token);
            let paths = dropped.map(|(_, paths)| paths).unwrap_or_default();
            match paths.as_slice() {
                [path] => this.open_path(path),
                [] => Err(UNKNOWN.into()),
                _ => Err("drop-several: Drop one modpack or map at a time.".into()),
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests;
