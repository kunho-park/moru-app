//! What a scan learned about each archive, kept between scans in a folder
//! the caller chooses (never the modpack). An archive whose size and
//! modification time are unchanged is not opened again.
//!
//! One small file per archive, named after the archive's path, size and
//! modification time, so records are read and written in parallel with
//! the rest of the scan; files no archive of the modpack points at any
//! more are removed after each scan.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::xxh3_64;

use crate::parsers::Entries;

/// Bumped whenever what a record holds, or how members are chosen,
/// changes.
const SCHEMA: u32 = 4;

/// Size and modification time: what tells an archive changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub mtime_ns: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Stamp> {
        let meta = fs::metadata(path).ok()?;
        let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Stamp {
            size: meta.len(),
            mtime_ns: u64::try_from(mtime.as_nanos()).ok()?,
        })
    }
}

/// One member a handler claimed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRecord {
    pub name: String,
    /// xxh3-64 of the member's bytes.
    pub hash: u64,
    /// Text slots extracted from the unmodified member, before source overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Entries>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub manual_review: Vec<String>,
}

/// One archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveRecord {
    /// The archive's path relative to the modpack.
    pub path: String,
    pub stamp: Stamp,
    /// Ids the jar declares in its loader metadata.
    #[serde(default)]
    pub mod_ids: Vec<String>,
    /// `assets/<namespace>` folders.
    #[serde(default)]
    pub namespaces: Vec<String>,
    /// None when the jar was blacklisted and its members never read.
    pub members: Option<Vec<MemberRecord>>,
}

/// The cache folder of one modpack.
#[derive(Debug, Default)]
pub struct ScanCache {
    dir: Option<PathBuf>,
}

impl ScanCache {
    /// No cache: every lookup misses and nothing is written.
    pub fn disabled() -> Self {
        ScanCache::default()
    }

    /// The records for `modpack` below `dir`.
    pub fn open(dir: &Path, modpack: &Path) -> io::Result<Self> {
        let canonical = fs::canonicalize(modpack)?;
        let key = xxh3_64(canonical.to_string_lossy().as_bytes());
        let dir = dir.join(format!("scan-{key:016x}"));
        fs::create_dir_all(&dir)?;
        Ok(ScanCache { dir: Some(dir) })
    }

    /// The record file name for an archive in this state.
    pub fn key(rel: &str, stamp: Stamp) -> String {
        let id = format!(
            "{SCHEMA}\0{}\0{rel}\0{}\0{}",
            env!("CARGO_PKG_VERSION"),
            stamp.size,
            stamp.mtime_ns
        );
        format!("{:016x}.json", xxh3_64(id.as_bytes()))
    }

    /// The record for `rel` when one was kept for this exact state.
    pub fn get(&self, rel: &str, stamp: Stamp) -> Option<ArchiveRecord> {
        let path = self.dir.as_ref()?.join(Self::key(rel, stamp));
        let record: ArchiveRecord = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (record.path == rel && record.stamp == stamp).then_some(record)
    }

    /// Keep `record`. A record that cannot be written only costs the next
    /// scan a re-read.
    pub fn put(&self, record: &ArchiveRecord) {
        let Some(dir) = &self.dir else {
            return;
        };
        let key = Self::key(&record.path, record.stamp);
        let Ok(bytes) = serde_json::to_vec(record) else {
            return;
        };
        let partial = dir.join(format!("{key}.partial"));
        if fs::write(&partial, bytes).is_ok() {
            let _ = fs::rename(&partial, dir.join(key));
        }
    }

    /// Remove every record not in `keep`.
    pub fn prune(&self, keep: &HashSet<String>) -> io::Result<()> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !keep.contains(&name) {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}
