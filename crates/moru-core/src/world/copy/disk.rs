//! A copy on the disk, as a folder or a zip. It is put together beside its
//! place and moved there whole, so nothing is ever replaced and a copy that
//! fails leaves nothing behind.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use super::{Content, Copied, Result, Stage, archive_copy, translated, wrap};
use crate::cause::at;
use crate::output::{FileOutput, publish_new_directory};
use crate::parallel::*;
use crate::progress::Inventory;
use crate::world::save::Save;
use crate::world::save::disk::LOCK;
use crate::world::scan::Scanned;

/// Is told each file that has its translation.
pub(in crate::world) type Wrote<'a> = &'a (dyn Fn(&str) + Sync);

/// A folder that becomes the copy.
struct Beside<'a> {
    root: PathBuf,
    wrote: Wrote<'a>,
}

impl Stage for Beside<'_> {
    fn store(&self, path: &str, bytes: Vec<u8>) -> Result<()> {
        let target = create_parent(&self.root, path)?;
        fs::write(&target, bytes).map_err(failed(&target))?;
        (self.wrote)(path);
        Ok(())
    }

    fn content(&self, path: &str) -> Content {
        Content::File(self.root.join(path))
    }

    fn clear(&self) -> Result<()> {
        fs::remove_dir_all(&self.root)
            .and_then(|()| fs::create_dir(&self.root))
            .map_err(failed(&self.root))
    }
}

/// Where `path` goes below `root`, its folder made.
fn create_parent(root: &Path, path: &str) -> Result<PathBuf> {
    let target = root.join(path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(failed(&target))?;
    }
    Ok(target)
}

fn failed(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("world-destination: {}", at(path.display(), error))
}

/// Where the copy goes, when nothing is in its way.
pub(in crate::world) fn place(save: &Save, destination: &Path) -> Result<PathBuf> {
    let parent = destination
        .parent()
        .map(|parent| match parent.as_os_str().is_empty() {
            // A name alone is in the current folder.
            true => Path::new("."),
            false => parent,
        })
        .and_then(|parent| parent.canonicalize().ok())
        .ok_or("world-destination: The folder for the copy doesn't exist.")?;
    if save.folder().is_some_and(|folder| folder.holds(&parent)) {
        return Err("world-destination: The copy can't go into the world it is made from.".into());
    }
    let destination = parent.join(destination.file_name().unwrap_or_default());
    if destination.symlink_metadata().is_ok() {
        return Err(format!(
            "world-destination: There is already something at {}.",
            destination.display()
        ));
    }
    Ok(destination)
}

/// `destination`, from [`place`], ending in `.zip` makes a zip, anything else
/// a world folder.
pub(in crate::world) fn write(
    save: &Save,
    scanned: &Scanned,
    files: &[FileOutput],
    destination: PathBuf,
    locales: (&str, &str),
    wrote: Wrote<'_>,
) -> Result<Copied> {
    let parent = destination.parent().unwrap_or(&destination);
    let zipped = destination
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    let mut stage = tempfile::Builder::new();
    stage.prefix(".moru-world-");
    // It becomes the copy, which is as open to others as any new folder.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        stage.permissions(fs::Permissions::from_mode(0o777));
    }
    let folder = stage.tempdir_in(parent).map_err(failed(parent))?;
    // A folder deeper than the worlds beside it, where the game doesn't list
    // what may be half of one.
    let root = folder.path().join("copy");
    fs::create_dir(&root).map_err(failed(parent))?;
    let stage = Beside {
        root: root.clone(),
        wrote,
    };
    let mut done = translated(save, scanned, files, &stage, locales, &Inventory)?;

    if zipped {
        // Unpacked beside the original, the folder must not be the original.
        let name = destination.file_stem().unwrap_or_default();
        let name = name.to_string_lossy();
        let mut path = folder.path().join("copy.zip");
        let create = |path: &Path| File::create_new(path).map(io::BufWriter::new);
        let out = create(&path).map_err(failed(&destination))?;
        archive_copy(save, &stage, &done.changed, &name, out, &Inventory)
            .map_err(failed(&destination))?;
        if save.outer().is_some() {
            let around = folder.path().join("outer.zip");
            let out = create(&around).map_err(failed(&destination))?;
            let dropped = wrap(save, Content::File(path), out).map_err(failed(&destination))?;
            done.dropped.extend(dropped);
            path = around;
        }
        save.verify()?;
        // Windows flushes a file only through a handle that may write to it.
        File::options()
            .write(true)
            .open(&path)
            .and_then(|zip| zip.sync_all())
            .and_then(|()| tempfile::TempPath::try_from_path(path))
            .and_then(|zip| {
                zip.persist_noclobber(&destination)
                    .map_err(|error| error.error)
            })
            .map_err(failed(&destination))?;
    } else {
        folder_copy(save, &root, &done.changed)?;
        save.verify()?;
        publish_new_directory(&root, &destination).map_err(failed(&destination))?;
    }
    Ok(done.copied(destination, save, scanned))
}

/// Fill `stage` with everything the translation left alone.
fn folder_copy(save: &Save, stage: &Path, changed: &HashSet<String>) -> Result<()> {
    let Some(folder) = save.folder() else {
        return unzip(save, stage, changed);
    };
    for directory in folder.directories() {
        let target = stage.join(directory);
        fs::create_dir_all(&target).map_err(failed(&target))?;
    }
    (0..save.files.len())
        .into_par_iter()
        .map_init(
            || save.reader(),
            |reader, index| {
                let file = &save.files[index];
                let (source, relative, modified) = folder.on_disk(file);
                let target = stage.join(relative);
                if !changed.contains(&file.path) {
                    // The lock is ours to read; anyone else would let go of it.
                    if file.path == LOCK {
                        let bytes = reader.read(index).map_err(failed(&target))?;
                        fs::write(&target, bytes).map_err(failed(&target))?;
                    } else {
                        // Wine copies the file and then says it copied nothing.
                        let copied = fs::copy(&source, &target)
                            .and_then(|_| fs::metadata(&target))
                            .map_err(failed(&target))?;
                        if copied.len() != file.size {
                            return Err(format!("world-changed: {}", file.path));
                        }
                    }
                }
                // Players sort by it, and it says when a map was made.
                let _ = File::options()
                    .write(true)
                    .open(&target)
                    .and_then(|file| file.set_modified(modified));
                Ok(())
            },
        )
        .collect()
}

fn unzip(save: &Save, stage: &Path, changed: &HashSet<String>) -> Result<()> {
    (0..save.files.len())
        .into_par_iter()
        .map_init(
            || save.reader(),
            |reader, index| {
                let file = &save.files[index];
                if changed.contains(&file.path) {
                    return Ok(());
                }
                let target = create_parent(stage, &file.path)?;
                let mut out = File::create(&target).map_err(failed(&target))?;
                reader
                    .copy(index, &mut out)
                    .map_err(|error| format!("world-changed: {}: {error}", file.path))
            },
        )
        .collect()
}
