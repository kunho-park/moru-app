//! Filesystem checks shared by the native tool runner and its CLI worker.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use moru_core::golden;

fn canonical_entry(path: &Path, directory: bool) -> Result<PathBuf, String> {
    let error = |e| format!("{}: {e}", path.display());
    if path.components().any(|part| match part {
        Component::ParentDir => true,
        #[cfg(windows)]
        Component::Prefix(prefix) => {
            use std::path::Prefix;
            !path.is_absolute()
                || !matches!(
                    prefix.kind(),
                    Prefix::Disk(_)
                        | Prefix::VerbatimDisk(_)
                        | Prefix::UNC(_, _)
                        | Prefix::VerbatimUNC(_, _)
                )
        }
        #[cfg(windows)]
        Component::Normal(name) => !name.to_str().is_some_and(|name| {
            !name.contains('/') && golden::validate_relative_path(name).is_ok()
        }),
        _ => false,
    }) {
        return Err(format!("{}: invalid selected path", path.display()));
    }
    let absolute = std::path::absolute(path).map_err(error)?;
    let mut current = PathBuf::new();
    let mut parts = absolute.components().peekable();
    while let Some(part) = parts.next() {
        current.push(part.as_os_str());
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let metadata = current.symlink_metadata().map_err(error)?;
        let directory = directory || parts.peek().is_some();
        let kind = if directory {
            "directory"
        } else {
            "regular file"
        };
        if golden::is_link(&metadata)
            || !(if directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            })
        {
            return Err(format!(
                "{}: expected a {kind}, not a link",
                current.display()
            ));
        }
    }
    current.canonicalize().map_err(error)
}

/// Resolve an explicitly selected existing file. Do not accept links or devices.
pub fn regular_file(path: &Path) -> Result<PathBuf, String> {
    canonical_entry(path, false)
}

/// Resolve an explicitly selected existing directory. Do not accept links.
pub fn directory(path: &Path) -> Result<PathBuf, String> {
    canonical_entry(path, true)
}

/// Resolve what was selected to translate: a folder, or the zip of a map.
pub fn source(path: &Path) -> Result<PathBuf, String> {
    let zipped = path.is_file()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
    canonical_entry(path, !zipped)
}

/// Resolve an existing regular file named by untrusted data under the selected root.
pub fn confined_file(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let root = directory(root)?;
    golden::confined_file(&root, relative).map_err(|error| format!("{relative:?}: {error}"))
}

pub(crate) fn basename(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{}: expected a UTF-8 file name", path.display()))
}

pub(crate) fn portable_basename(name: &str) -> Result<(), String> {
    if name.contains('/') || golden::validate_relative_path(name).is_err() {
        Err(format!("not a portable file name: {name:?}"))
    } else {
        Ok(())
    }
}

pub(crate) fn fresh_child(parent: &Path, name: &str) -> Result<PathBuf, String> {
    portable_basename(name)?;
    let child = parent.join(name);
    match fs::symlink_metadata(&child) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(child),
        Err(error) => Err(format!("{}: {error}", child.display())),
        Ok(_) => Err(format!(
            "{} already exists; choose a new name",
            child.display()
        )),
    }
}

pub(crate) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Check a new save destination, including a preexisting symlink or dangling
/// link. The writer must still publish atomically without clobbering.
pub fn save_path(path: &Path) -> Result<PathBuf, String> {
    let name = basename(path)?;
    fresh_child(&directory(parent(path))?, name)
}

/// Check a chosen export manifest against the separately chosen source root.
/// The worker independently repeats the check before touching any outputs.
pub fn export_preflight(entries: &Path, source_root: &Path) -> Result<(), String> {
    crate::export::preflight_selected(entries, source_root)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn selected_paths_cannot_cross_a_link_in_an_ancestor() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("inside/leaf")).unwrap();
        fs::write(root.join("inside/leaf/sentinel.txt"), "untouched").unwrap();
        symlink(root.join("inside"), root.join("alias")).unwrap();
        assert!(directory(&root.join("alias/leaf")).is_err());
        assert!(regular_file(&root.join("alias/leaf/sentinel.txt")).is_err());
        assert!(save_path(&root.join("alias/leaf/new.txt")).is_err());
        assert!(!root.join("inside/leaf/new.txt").exists());
        assert!(directory(&root.join("inside/leaf")).is_ok());
    }
}
