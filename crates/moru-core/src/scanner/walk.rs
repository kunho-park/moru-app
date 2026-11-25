//! Directory walks below the modpack root, in a fixed order so a scan
//! gives the same result on every filesystem: each folder's matching files
//! by name, then its subfolders by name. Names starting with `.` are
//! skipped. Links into the selected root may be followed once.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{ControlledScanError, Inventory, Observer};

/// Which file names a walk keeps.
#[derive(Debug, Clone, Copy)]
pub enum NamePattern {
    /// Any name containing a dot.
    AnyDotted,
    /// Names ending in this suffix, case-sensitive.
    EndsWith(&'static str),
}

impl NamePattern {
    pub fn matches(self, name: &str) -> bool {
        match self {
            NamePattern::AnyDotted => name.contains('.'),
            NamePattern::EndsWith(suffix) => name.ends_with(suffix),
        }
    }
}

pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

/// `(files, folders)` of one directory, visible names only, sorted.
fn list(
    dir: &Path,
    root: &Path,
    observer: &impl Observer,
) -> Result<(Vec<String>, Vec<String>), ControlledScanError> {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok((files, dirs));
    };
    for entry in entries.flatten() {
        observer.advance();
        observer.check()?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_hidden(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            dirs.push(name);
        } else if kind.is_file() {
            files.push(name);
        } else if let Ok(link) = entry.path().canonicalize()
            && link.starts_with(root)
        {
            if link.is_dir() {
                dirs.push(name);
            } else if link.is_file() {
                files.push(name);
            }
        }
    }
    files.sort_unstable();
    dirs.sort_unstable();
    Ok((files, dirs))
}

/// Files directly in `root/rel`, as root-relative paths.
pub fn files_in(root: &Path, rel: &str, pattern: NamePattern) -> Vec<String> {
    files_in_with(root, rel, pattern, &Inventory).expect("inventory scans cannot be interrupted")
}

pub(super) fn files_in_with(
    root: &Path,
    rel: &str,
    pattern: NamePattern,
    observer: &impl Observer,
) -> Result<Vec<String>, ControlledScanError> {
    observer.check()?;
    let Ok(root) = root.canonicalize() else {
        return Ok(Vec::new());
    };
    let Ok(dir) = root.join(rel).canonicalize() else {
        return Ok(Vec::new());
    };
    if !dir.starts_with(&root) {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    collect_files(
        list(&dir, &root, observer)?.0,
        rel,
        pattern,
        &mut found,
        observer,
    )?;
    Ok(found)
}

/// Every matching file below `root/rel`, as root-relative paths.
pub fn files_below(root: &Path, rel: &str, pattern: NamePattern) -> Vec<String> {
    files_below_with(root, rel, pattern, &Inventory).expect("inventory scans cannot be interrupted")
}

pub(super) fn files_below_with(
    root: &Path,
    rel: &str,
    pattern: NamePattern,
    observer: &impl Observer,
) -> Result<Vec<String>, ControlledScanError> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(root) = root.canonicalize() {
        walk(
            &root,
            rel.to_owned(),
            pattern,
            &mut seen,
            &mut found,
            observer,
        )?;
    }
    Ok(found)
}

fn walk(
    root: &Path,
    rel: String,
    pattern: NamePattern,
    seen: &mut HashSet<PathBuf>,
    found: &mut Vec<String>,
    observer: &impl Observer,
) -> Result<(), ControlledScanError> {
    observer.check()?;
    let dir = root.join(&rel);
    let Ok(canonical) = fs::canonicalize(&dir) else {
        return Ok(());
    };
    if !canonical.starts_with(root) || !seen.insert(canonical) {
        return Ok(());
    }
    let (files, dirs) = list(&dir, root, observer)?;
    collect_files(files, &rel, pattern, found, observer)?;
    for name in dirs {
        walk(root, join(&rel, &name), pattern, seen, found, observer)?;
    }
    Ok(())
}

fn collect_files(
    files: Vec<String>,
    rel: &str,
    pattern: NamePattern,
    found: &mut Vec<String>,
    observer: &impl Observer,
) -> Result<(), ControlledScanError> {
    for name in files {
        observer.check()?;
        if pattern.matches(&name) {
            found.push(join(rel, &name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_files_before_subfolders_and_skips_hidden_names() {
        let tmp = tempfile::tempdir().unwrap();
        for path in [
            "c/b/x.json",
            "c/a.json",
            "c/z/y.txt",
            "c/.git/h.json",
            "c/nodot",
        ] {
            let path = tmp.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        assert_eq!(
            files_below(tmp.path(), "c", NamePattern::AnyDotted),
            ["c/a.json", "c/b/x.json", "c/z/y.txt"]
        );
        assert_eq!(
            files_in(tmp.path(), "c", NamePattern::EndsWith(".json")),
            ["c/a.json"]
        );
        assert!(files_below(tmp.path(), "missing", NamePattern::AnyDotted).is_empty());
    }
}
