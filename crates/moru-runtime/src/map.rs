//! A map's delivery: a translated copy of the whole save, never a pack.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use moru_core::scanner::Scanner;
use moru_core::world::{self, Copied, Reason};
use moru_translate::review::{Review, ReviewFilter};
use moru_translate::{JobDir, lane_files};

use crate::deliver::{Names, PackName};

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
pub fn export_map(job: &JobDir, destination: &Path) -> Result<Copied, String> {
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
    let (lanes, _) = lane_files(&scan, record.options.minecraft_version.as_deref());
    let review = Review::new(job);
    let files = review
        .file_outputs(&lanes)
        .map_err(|error| error.to_string())?;
    drop((scan, lanes));
    let mut copied = world::translate(source, &files, destination, &record.source, &record.target)?;
    if copied
        .left
        .iter()
        .any(|left| left.reason == Reason::Untranslated)
    {
        // The copy only knows that a text had no translation; the job knows why.
        let failed: HashMap<String, Vec<String>> = review
            .list(ReviewFilter::Failed)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|row| (format!("{}#{}", row.id.file, row.id.key), row.errors))
            .collect();
        for left in &mut copied.left {
            if left.reason == Reason::Untranslated
                && let Some(errors) = failed.get(&left.place)
            {
                left.reason = Reason::Refused;
                left.detail = Some(errors.join("\n"));
            }
        }
    }
    Ok(copied)
}
