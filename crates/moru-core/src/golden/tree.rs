//! Directory trees as the golden files store them: a sorted list of
//! `{"path", "dir"}`, `{"path", "text"}`, `{"path", "base64"}` and
//! `{"path", "zip": [{"name", "method", "text"|"base64"}]}` entries.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::archive::{self, Archive, NewMember};

/// Zip method numbers as the tree format stores them.
const STORED: u64 = 0;
const DEFLATED: u64 = 8;

/// Portable slash-delimited paths for untrusted fixture and manifest data.
/// Backslashes, drive prefixes, streams and Windows device names are not
/// accepted on any host; the path must mean the same thing on every host.
pub fn validate_relative_path(path: &str) -> io::Result<()> {
    if path.split('/').all(archive::portable_component) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a portable relative path: {path:?}"),
        ))
    }
}

pub fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

/// Resolve a regular file under an explicitly authorized directory, not
/// through a symlink, reparse point, device or other special file.
pub fn confined_file(root: &Path, relative: &str) -> io::Result<std::path::PathBuf> {
    validate_relative_path(relative)?;
    let root = root.canonicalize()?;
    let mut path = root.clone();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let metadata = path.symlink_metadata()?;
        let regular = if parts.peek().is_some() {
            metadata.is_dir()
        } else {
            metadata.is_file()
        };
        if is_link(&metadata) || !regular {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("not a regular path inside the selected folder: {relative:?}"),
            ));
        }
    }
    let path = path.canonicalize()?;
    if !path.starts_with(&root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("file is outside the selected folder: {relative:?}"),
        ));
    }
    Ok(path)
}

/// Bytes as text when they are UTF-8, else base64.
pub fn blob(data: &[u8]) -> Value {
    match std::str::from_utf8(data) {
        Ok(text) => json!({"text": text}),
        Err(_) => json!({"base64": STANDARD.encode(data)}),
    }
}

pub fn blob_bytes(entry: &Value) -> Vec<u8> {
    if let Some(text) = entry["text"].as_str() {
        return text.as_bytes().to_vec();
    }
    entry["base64"]
        .as_str()
        .and_then(|encoded| STANDARD.decode(encoded).ok())
        .unwrap_or_default()
}

fn with_blob(mut base: serde_json::Map<String, Value>, data: &[u8]) -> Value {
    if let Value::Object(fields) = blob(data) {
        base.extend(fields);
    }
    Value::Object(base)
}

/// A zip's file records, or None when it does not read or uses a method
/// the tree format cannot store.
pub fn zip_members(data: &[u8]) -> Option<Vec<Value>> {
    let files = Archive::from_bytes(data.to_vec()).ok()?.files().ok()?;
    Some(
        files
            .into_iter()
            .map(|(name, deflated, contents)| {
                let mut base = serde_json::Map::new();
                base.insert("name".to_owned(), json!(name));
                base.insert(
                    "method".to_owned(),
                    json!(if deflated { DEFLATED } else { STORED }),
                );
                with_blob(base, &contents)
            })
            .collect(),
    )
}

/// A zip of stored tree members.
pub fn zip_from_members(members: &[Value]) -> io::Result<Vec<u8>> {
    let contents: Vec<(&str, bool, Vec<u8>)> = members
        .iter()
        .filter_map(|member| {
            let name = member["name"].as_str()?;
            // Keep deliberately malformed names that Archive::members
            // itself rejects, as in the frozen scan cases. They are only
            // archive records, never paths on disk or export source IDs.
            if archive::is_safe_name(name)
                && validate_relative_path(name.strip_suffix('/').unwrap_or(name)).is_err()
            {
                return None;
            }
            Some((
                name,
                member["method"].as_u64() == Some(DEFLATED),
                blob_bytes(member),
            ))
        })
        .collect();
    let members: Vec<NewMember<'_>> = contents
        .iter()
        .map(|(name, deflate, data)| NewMember {
            name,
            data,
            deflate: *deflate,
        })
        .collect();
    archive::write_zip(&members)
}

/// Every directory and file below `root`, sorted by path.
pub fn snapshot(root: &Path, exclude: &[&str]) -> io::Result<Vec<Value>> {
    let mut entries = Vec::new();
    walk(root, "", exclude, &mut entries)?;
    entries.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(entries)
}

fn walk(dir: &Path, prefix: &str, exclude: &[&str], out: &mut Vec<Value>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let excluded = exclude.iter().any(|ex| rel.starts_with(ex));
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if !excluded {
                out.push(json!({"path": rel, "dir": true}));
            }
            walk(&path, &rel, exclude, out)?;
            continue;
        }
        if excluded || !kind.is_file() {
            continue;
        }
        let data = fs::read(&path)?;
        let lowered = name.to_lowercase();
        let members = if lowered.ends_with(".zip") || lowered.ends_with(".jar") {
            zip_members(&data)
        } else {
            None
        };
        let mut base = serde_json::Map::new();
        base.insert("path".to_owned(), json!(rel));
        out.push(match members {
            Some(members) => {
                base.insert("zip".to_owned(), Value::Array(members));
                Value::Object(base)
            }
            None => with_blob(base, &data),
        });
    }
    Ok(())
}

/// Recreate a stored tree in a new directory of the private scratch root.
pub fn materialize(entries: &[Value], root: &Path) -> io::Result<()> {
    fs::create_dir(root)?;
    for entry in entries {
        let relative = entry["path"].as_str().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "tree entry without a path")
        })?;
        validate_relative_path(relative)?;
        let path = root.join(relative);
        if entry["dir"].as_bool() == Some(true) {
            fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = match entry["zip"].as_array() {
            Some(members) => zip_from_members(members)?,
            None => blob_bytes(entry),
        };
        fs::File::create_new(&path)?.write_all(&bytes)?;
    }
    Ok(())
}

/// Every file below `root` with its bytes, to tell whether anything
/// changed.
pub fn tree_bytes(root: &Path) -> io::Result<Vec<(String, Vec<u8>)>> {
    fn visit(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let rel = format!("{prefix}/{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                out.push((format!("{rel}/"), Vec::new()));
                visit(&entry.path(), &rel, out)?;
            } else if kind.is_file() {
                out.push((rel, fs::read(entry.path())?));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    visit(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// A temporary root whose name holds no locale-shaped chunk (no `_`).
pub fn case_root() -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("moru-golden-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_paths_have_one_portable_interpretation() {
        for path in [
            "",
            "/sentinel.txt",
            "//server/share/sentinel.txt",
            "C:sentinel.txt",
            r"C:\scratch\sentinel.txt",
            r"fixture\sentinel.txt",
            "../sentinel.txt",
            "fixture/.",
            "fixture//file",
            "fixture/file/",
            "fixture/file.",
            "fixture/file ",
            "fixture/file:stream",
            "fixture/Con .txt",
            "fixture/lpt¹.txt",
            "fixture/file\0",
        ] {
            assert!(validate_relative_path(path).is_err(), "{path:?}");
        }
        for path in [
            "config/.hidden",
            "mods/한글.jar",
            "folder with spaces/en_us.json",
        ] {
            assert!(validate_relative_path(path).is_ok(), "{path:?}");
        }
    }

    #[test]
    fn a_tree_cannot_replace_a_file_outside_its_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("fixture");
        fs::create_dir(&root).unwrap();
        let sentinel = root.join("sentinel.txt");
        fs::write(&sentinel, "untouched").unwrap();
        for (index, path) in ["../sentinel.txt", sentinel.to_str().unwrap()]
            .into_iter()
            .enumerate()
        {
            let entries = [json!({"path": path, "text": "replacement"})];
            assert!(
                materialize(&entries, &root.join(format!("case-{index}"))).is_err(),
                "{path}"
            );
        }
        assert_eq!(fs::read_to_string(sentinel).unwrap(), "untouched");
    }

    #[test]
    fn golden_archives_still_exercise_the_scanners_name_filter() {
        let members = [
            json!({"name": "assets/example/", "method": 0, "text": ""}),
            json!({"name": "assets/example/en_us.json", "method": 8, "text": "{}"}),
            json!({"name": "lang/../discarded/en_us.lang", "method": 8, "text": "demo"}),
            json!({"name": "assets/example/CON.json", "method": 0, "text": "{}"}),
        ];
        let mut archive = Archive::from_bytes(zip_from_members(&members).unwrap()).unwrap();
        assert_eq!(
            archive
                .read("assets/example/en_us.json")
                .unwrap()
                .as_deref(),
            Some(b"{}".as_slice())
        );
        assert!(archive.names().contains(&"assets/example/".to_owned()));
        let malformed = "lang/../discarded/en_us.lang";
        assert!(archive.read(malformed).unwrap().is_some());
        assert!(!archive.names().contains(&malformed.to_owned()));
        assert!(archive.read("assets/example/CON.json").unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_corpus_cannot_supply_json_through_symlinked_files_or_folders() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("golden");
        let outside = temp.path().join("unrelated");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        let sentinel = outside.join("runs.json");
        fs::write(&sentinel, "{}").unwrap();
        symlink(&sentinel, root.join("placeholder.json")).unwrap();
        symlink(&outside, root.join("prompts")).unwrap();
        assert!(crate::golden::read_fixture(&root, "placeholder.json").is_err());
        assert!(crate::golden::read_fixture(&root, "prompts/runs.json").is_err());
    }
}
