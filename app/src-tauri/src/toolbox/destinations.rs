use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use moru_cli::desktop_inputs::{directory, regular_file, save_path};
use serde_json::{Map, Value};
use tempfile::{NamedTempFile, TempDir};

use crate::{ToolPickKind, detail};

use super::paths::{PickedPath, parent, path_value, private_dir};

pub(super) struct Destinations {
    folders: Vec<(PickedPath, TempDir, PathBuf)>,
    files: Vec<PendingFile>,
}

struct PendingFile {
    destination: PickedPath,
    worker_path: PathBuf,
}

impl Destinations {
    pub(super) fn prepare(
        id: &str,
        mut values: Map<String, Value>,
        paths: Vec<(String, PickedPath)>,
        scratch: &Path,
    ) -> Result<(Map<String, Value>, Self), String> {
        let mut pending = Self {
            folders: Vec::new(),
            files: Vec::new(),
        };
        for (field, target) in paths {
            target.recheck()?;
            match target.kind {
                ToolPickKind::OutputFolder if id == "scan" && field == "cache_dir" => {
                    let cache = super::paths::scan_cache(&target.path)?;
                    set_path(&mut values, &field, &cache)?;
                }
                ToolPickKind::OutputFolder => {
                    let prefix = match id {
                        "bench make-pack" | "bench make-map" => "moru-benchmark-",
                        _ => "moru-export-",
                    };
                    let folder = private_dir(&target.path, prefix)?;
                    // The export manifest helper requires an absent child of a
                    // private directory, not a pre-existing tree it could prune.
                    let work = if id == "export" {
                        folder.path().join("pack")
                    } else {
                        folder.path().to_owned()
                    };
                    set_path(&mut values, &field, &work)?;
                    pending.folders.push((target, folder, work));
                }
                ToolPickKind::SaveFile => {
                    let dir = scratch.join(format!("out-{}", pending.files.len()));
                    fs::create_dir(&dir).map_err(detail)?;
                    let name = target.path.file_name().ok_or("Missing save filename.")?;
                    let work = dir.join(name);
                    if target.existing_save() {
                        fs::copy(&target.path, &work).map_err(detail)?;
                    }
                    set_path(&mut values, &field, &work)?;
                    if id == "export" && field == "zip" {
                        let peer = PickedPath::new(
                            &overrides_zip(&target.path)?,
                            ToolPickKind::SaveFile,
                            false,
                        )?;
                        pending.files.push(PendingFile {
                            destination: peer,
                            worker_path: overrides_zip(&work)?,
                        });
                    }
                    pending.files.push(PendingFile {
                        destination: target,
                        worker_path: work,
                    });
                }
                ToolPickKind::File | ToolPickKind::Folder | ToolPickKind::MapZip => (),
            }
        }
        Ok((values, pending))
    }

    pub(super) fn commit(
        self,
        id: &str,
        code: i32,
        mut saved: impl FnMut(PathBuf),
    ) -> Result<(), String> {
        let keep_nonzero = code == 1 && matches!(id, "export" | "lock merge" | "agent run");
        if code != 0 && !keep_nonzero {
            return Ok(());
        }
        // Do not begin the final writes if a chosen path changed in flight.
        for (destination, _, _) in &self.folders {
            destination.recheck()?;
        }
        for pending in &self.files {
            pending.destination.recheck()?;
        }
        for (destination, dir, work) in self.folders {
            if directory(&work).is_ok() {
                destination.recheck()?;
                let _ = dir.keep();
                saved(work);
            }
        }
        for file in self.files {
            match fs::symlink_metadata(&file.worker_path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(detail(error)),
                Ok(_) => (),
            }
            file.commit()?;
            saved(file.destination.path);
        }
        Ok(())
    }
}

impl PendingFile {
    fn commit(&self) -> Result<(), String> {
        let source = regular_file(&self.worker_path)?;
        self.destination.recheck()?;
        if self.destination.existing_save() {
            return append_session(&self.destination, &source);
        }
        let path = save_path(&self.destination.path)?;
        // On the same filesystem linking is a no-copy, no-clobber publish.
        // A private temp next to the chosen destination handles other filesystems.
        if fs::hard_link(&source, &path).is_ok() {
            return Ok(());
        }
        let mut file = NamedTempFile::new_in(parent(&path)?).map_err(detail)?;
        io::copy(&mut File::open(source).map_err(detail)?, file.as_file_mut()).map_err(detail)?;
        file.as_file().sync_all().map_err(detail)?;
        self.destination.recheck()?;
        file.persist_noclobber(&path).map_err(detail)?;
        Ok(())
    }
}

fn append_session(destination: &PickedPath, worker_path: &Path) -> Result<(), String> {
    let mut target = OpenOptions::new()
        .read(true)
        .append(true)
        .open(&destination.path)
        .map_err(detail)?;
    target.try_lock().map_err(detail)?;
    destination.recheck()?;
    target.rewind().map_err(detail)?;
    let mut source = File::open(worker_path).map_err(detail)?;
    let mut expected = [0; 8192];
    let mut actual = [0; 8192];
    let mut remaining = target.metadata().map_err(detail)?.len();
    while remaining > 0 {
        let count = remaining.min(expected.len() as u64) as usize;
        target.read_exact(&mut expected[..count]).map_err(detail)?;
        source.read_exact(&mut actual[..count]).map_err(detail)?;
        if expected[..count] != actual[..count] {
            return Err(
                "The existing session changed while the tool ran. Nothing was appended.".into(),
            );
        }
        remaining -= count as u64;
    }
    // Append only the new records. Never replace an existing session file.
    destination.recheck()?;
    io::copy(&mut source, &mut target).map_err(detail)?;
    target.sync_all().map_err(detail)
}

pub(super) fn set_path(
    values: &mut Map<String, Value>,
    field: &str,
    path: &Path,
) -> Result<(), String> {
    values.insert(
        field.to_owned(),
        Value::String(path_value(path)?.to_owned()),
    );
    Ok(())
}

pub(super) fn overrides_zip(zip: &Path) -> Result<PathBuf, String> {
    let stem = zip
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("Missing ZIP file stem.")?;
    Ok(zip.with_file_name(format!("{stem}_overrides.zip")))
}
