//! The directory walks the scanner performs with `glob.iglob` and
//! `Path.rglob`, in the same order (directory-listing order, which is the
//! order `os.scandir` returns) and with the same hidden-name rules.

use std::fs;

/// `fnmatch` for the scanner's basename patterns: `*.*`, `*.json`,
/// `*.zip`, `*.jar`.
#[derive(Debug, Clone, Copy)]
pub enum NamePattern {
    /// `*.*`: any name containing a dot.
    AnyDotted,
    /// `*<suffix>`, case-sensitive as on POSIX.
    EndsWith(&'static str),
}

impl NamePattern {
    fn matches(self, name: &str) -> bool {
        match self {
            NamePattern::AnyDotted => name.contains('.'),
            NamePattern::EndsWith(suffix) => name.ends_with(suffix),
        }
    }
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// `_iterdir`: entry names in listing order; `dironly` keeps entries that
/// are directories after following symlinks. Unreadable directories list
/// nothing.
fn list_dir(dir: &str, dironly: bool) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        if dironly && !fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// `_rlistdir(dirname, dironly=True)`: every visible subdirectory, depth
/// first, a directory before its children.
fn rlistdir(dir: &str, out: &mut Vec<String>) {
    for name in list_dir(dir, true) {
        if is_hidden(&name) {
            continue;
        }
        let path = join(dir, &name);
        out.push(path.clone());
        rlistdir(&path, out);
    }
}

/// `_glob1(dirname, pattern)`: visible entries of one directory matching
/// the pattern, files and directories alike.
pub fn glob_in_dir(dir: &str, pattern: NamePattern) -> Vec<String> {
    list_dir(dir, false)
        .into_iter()
        .filter(|name| !is_hidden(name) && pattern.matches(name))
        .map(|name| join(dir, &name))
        .collect()
}

/// `iglob(f"{root}/**/{pattern}", recursive=True)`: the root, then every
/// visible subdirectory, each listed for matching names.
pub fn glob_recursive(root: &str, pattern: NamePattern) -> Vec<String> {
    if !fs::metadata(root).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let mut dirs = vec![root.to_owned()];
    rlistdir(root, &mut dirs);
    dirs.iter()
        .flat_map(|dir| glob_in_dir(dir, pattern))
        .collect()
}

/// `Path(root).rglob("*")` (3.13, symlinks not followed): each directory's
/// entries in listing order, then the most recently found unvisited
/// subdirectory (a stack).
pub fn rglob_all(root: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = join(&dir, &entry.file_name().to_string_lossy());
            found.push(path.clone());
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                stack.push(path);
            }
        }
    }
    found
}
