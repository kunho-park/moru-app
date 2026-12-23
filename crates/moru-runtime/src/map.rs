//! A map's delivery: a translated copy of the whole save, never a pack.

use std::path::{Path, PathBuf};

use moru_core::scanner::Scanner;
use moru_core::world::{self, Copied, Left};
use moru_translate::review::{Review, Withheld};
use moru_translate::{JobDir, lane_files, scope};
use serde::Serialize;

use crate::deliver::{Names, PackName};

/// A translated copy of a job's map.
#[derive(Debug, Serialize)]
pub struct MapExport {
    pub path: PathBuf,
    /// Files that differ from the map's.
    pub changed: usize,
    /// Texts that differ, each counted once.
    pub translated: usize,
    /// Rows the copy goes without, to fix in review.
    pub withheld: Withheld,
    /// Texts the map keeps whatever is translated.
    pub left: Vec<Left>,
    /// Files of the map's zip whose names lead out of it; the copy has none.
    pub dropped: Vec<String>,
}

/// Where the copy of a job's map goes in `folder`: named like a pack's
/// export, `<map> 한글패치` into Korean, and numbered while that is taken.
pub fn map_copy_path(job: &JobDir, map: &PackName, folder: &Path, zip: bool) -> PathBuf {
    let names = Names::new(&job.record.target, map);
    let extension = if zip { ".zip" } else { "" };
    (1..)
        .map(|n| folder.join(names.folder(n) + extension))
        .find(|path| path.symlink_metadata().is_err())
        .expect("a free name")
}

/// Write the job's map with its reviewed translation to `destination`, a zip
/// when its name ends in `.zip` and a world folder otherwise. Nothing may be
/// there yet, except a folder that is no world: that gets the copy in it. The
/// map itself is only read.
pub fn export_map(job: &JobDir, destination: &Path) -> Result<MapExport, String> {
    let record = &job.record;
    let source = Path::new(&record.modpack);
    let inside;
    let destination = if destination.is_dir() && !destination.join("level.dat").exists() {
        inside = map_copy_path(job, &PackName::folder(job), destination, source.is_file());
        &inside
    } else {
        destination
    };
    let scan = Scanner::new(&record.source, &record.target, &[])
        .scan(source)
        .map_err(|error| error.to_string())?;
    if scan.map.is_none() {
        return Err("This job does not translate a map.".into());
    }
    let (lanes, unsupported) = lane_files(&scan, record.options.minecraft_version.as_deref());
    let parted = scope::part(
        &scan.mods,
        &record.target,
        &mut record.options.clone(),
        lanes,
        unsupported,
    );
    let (files, mut withheld) = Review::new(job)
        .file_outputs(&parted.files)
        .map_err(|error| error.to_string())?;
    drop((scan, parted));
    let Copied {
        path,
        changed,
        translated,
        refused,
        left,
        dropped,
    } = world::translate(source, &files, destination, &record.source, &record.target)?;
    withheld.extend(&files, refused, Vec::new());
    Ok(MapExport {
        path,
        changed,
        translated,
        withheld,
        left,
        dropped,
    })
}
