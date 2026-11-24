//! Directory trees as the golden files store them: a sorted list of
//! `{"path", "dir"}`, `{"path", "text"}`, `{"path", "base64"}` and
//! `{"path", "zip": [{"name", "method", "text"|"base64"}]}` entries.

use std::fs;
use std::io;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::pytext;
use crate::zipfile::{self, NewMember, ZipFile};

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

/// A zip's records, or None when it does not read or uses a method the
/// tree format cannot store.
pub fn zip_members(data: &[u8]) -> Option<Vec<Value>> {
    let zip = ZipFile::from_bytes(data.to_vec()).ok()?;
    let mut members = Vec::new();
    for info in zip.infolist() {
        if !matches!(info.compress_type, zipfile::STORED | zipfile::DEFLATED) {
            return None;
        }
        let contents = zip.read_info(info).ok()?;
        let mut base = serde_json::Map::new();
        base.insert("name".to_owned(), json!(info.filename));
        base.insert("method".to_owned(), json!(info.compress_type));
        members.push(with_blob(base, &contents));
    }
    Some(members)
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
        if entry.file_type()?.is_dir() {
            if !excluded {
                out.push(json!({"path": rel, "dir": true}));
            }
            walk(&path, &rel, exclude, out)?;
            continue;
        }
        if excluded {
            continue;
        }
        let data = fs::read(&path)?;
        let lowered = pytext::lower(&name);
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

/// Recreate a stored tree under `root`.
pub fn materialize(entries: &[Value], root: &Path) -> io::Result<()> {
    fs::create_dir_all(root)?;
    for entry in entries {
        let path = root.join(entry["path"].as_str().unwrap_or_default());
        if entry["dir"].as_bool() == Some(true) {
            fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Some(members) = entry["zip"].as_array() {
            let contents: Vec<(String, u16, Vec<u8>)> = members
                .iter()
                .map(|member| {
                    let name = member["name"].as_str().unwrap_or_default().to_owned();
                    let method = member["method"].as_u64().unwrap_or(0) as u16;
                    (name, method, blob_bytes(member))
                })
                .collect();
            let members: Vec<NewMember<'_>> = contents
                .iter()
                .map(|(name, method, data)| NewMember {
                    name,
                    method: *method,
                    data,
                })
                .collect();
            fs::write(&path, zipfile::write_archive(&members)?)?;
        } else {
            fs::write(&path, blob_bytes(entry))?;
        }
    }
    Ok(())
}

/// A temporary root whose name holds no locale-shaped chunk (no `_`).
pub fn case_root() -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new().prefix("moru-golden-").tempdir()
}
