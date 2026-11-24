//! Directory walks below the modpack root, in a fixed order so a scan
//! gives the same result on every filesystem: each folder's matching files
//! by name, then its subfolders by name. Names starting with `.` are
//! skipped, the way launchers hide them; symlinked folders are followed
//! once.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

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
fn list(dir: &Path) -> (Vec<String>, Vec<String>) {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return (files, dirs);
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_hidden(&name) {
            continue;
        }
        // Follows symlinks, so a linked folder or file counts as one.
        match fs::metadata(entry.path()) {
            Ok(meta) if meta.is_dir() => dirs.push(name),
            Ok(meta) if meta.is_file() => files.push(name),
            _ => {}
        }
    }
    files.sort();
    dirs.sort();
    (files, dirs)
}

/// Files directly in `root/rel`, as root-relative paths.
pub fn files_in(root: &Path, rel: &str, pattern: NamePattern) -> Vec<String> {
    list(&root.join(rel))
        .0
        .into_iter()
        .filter(|name| pattern.matches(name))
        .map(|name| join(rel, &name))
        .collect()
}

/// Every matching file below `root/rel`, as root-relative paths.
pub fn files_below(root: &Path, rel: &str, pattern: NamePattern) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    walk(root, rel.to_owned(), pattern, &mut seen, &mut found);
    found
}

fn walk(
    root: &Path,
    rel: String,
    pattern: NamePattern,
    seen: &mut HashSet<PathBuf>,
    found: &mut Vec<String>,
) {
    let dir = root.join(&rel);
    let Ok(canonical) = fs::canonicalize(&dir) else {
        return;
    };
    if !seen.insert(canonical) {
        return;
    }
    let (files, dirs) = list(&dir);
    found.extend(
        files
            .into_iter()
            .filter(|name| pattern.matches(name))
            .map(|name| join(&rel, &name)),
    );
    for name in dirs {
        walk(root, join(&rel, &name), pattern, seen, found);
    }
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
