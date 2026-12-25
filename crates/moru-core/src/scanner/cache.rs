//! What a scan learned about each archive, kept between scans in a folder
//! the caller chooses (never the modpack). Inventory scans validate the
//! size and mtime; desktop scans also validate the current archive bytes.
//!
//! One small file per archive, named after the archive's path, size and
//! modification time, so records are read and written in parallel with
//! the rest of the scan; files no archive of the modpack points at any
//! more are removed after each scan.

use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::xxh3_64;

use super::{ControlledScanError, Inventory, Observer};
use crate::jar::CodeMod;
use crate::parsers::Entries;
use crate::textures::Texture;

/// Bumped whenever what a record holds, or how members are chosen,
/// changes.
const SCHEMA: u32 = 11;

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

/// What a jar's classes hold, and the source language whose files were read
/// beside them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeRecord {
    pub locale: String,
    pub mods: Vec<CodeMod>,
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
    /// The name the first of them goes by.
    #[serde(default)]
    pub mod_name: Option<String>,
    /// `assets/<namespace>` folders.
    #[serde(default)]
    pub namespaces: Vec<String>,
    /// None when the jar was blacklisted and its members never read.
    pub members: Option<Vec<MemberRecord>>,
    /// What the jar's classes hold; None until a scan reads them.
    #[serde(default)]
    pub code: Option<CodeRecord>,
    /// The pictures in it that may have words, by their names in it; None
    /// until a scan looks for them.
    #[serde(default)]
    pub textures: Option<Vec<Texture>>,
}

impl ArchiveRecord {
    /// What the jar answers to: its declared ids, or its asset namespaces
    /// when it declares none.
    pub(super) fn ids(&self) -> &[String] {
        if self.mod_ids.is_empty() {
            &self.namespaces
        } else {
            &self.mod_ids
        }
    }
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

    pub(super) fn enabled(&self) -> bool {
        self.dir.is_some()
    }

    /// The records for `modpack` below `dir`.
    pub fn open(dir: &Path, modpack: &Path) -> io::Result<Self> {
        let canonical = fs::canonicalize(modpack)?;
        let key = xxh3_64(canonical.to_string_lossy().as_bytes());
        let dir = dir.join(format!("scan-{key:016x}"));
        fs::create_dir_all(&dir)?;
        Ok(ScanCache { dir: Some(dir) })
    }

    /// A translation-only inventory has not parsed other locales. Do not
    /// share or prune records from a full scan or a different language pair.
    pub(super) fn open_pair(
        dir: &Path,
        modpack: &Path,
        source: &str,
        target: &str,
    ) -> io::Result<Self> {
        let pair = xxh3_64(format!("{source}\0{target}").as_bytes());
        Self::open(&dir.join(format!("pair-{pair:016x}")), modpack)
    }

    /// The record file name for an archive in this state.
    pub fn key(rel: &str, stamp: Stamp) -> String {
        let id = format!(
            "{SCHEMA}\0{}\0{rel}\0{}\0{}",
            env!("CARGO_PKG_VERSION"),
            stamp.size,
            stamp.mtime_ns
        );
        format!("{:016x}.jsonl", xxh3_64(id.as_bytes()))
    }

    /// Names the scanner owns inside `scan-<hash>`, including the previous on-disk format.
    pub fn owns_filename(name: &str) -> bool {
        if let Some(id) = name.strip_prefix(".moru-write-") {
            return id.len() == 16 && id.bytes().all(|b| b.is_ascii_alphanumeric());
        }
        let Some((hash, extension)) = name.split_once('.') else {
            return false;
        };
        hash.len() == 16
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            && matches!(extension, "json" | "jsonl" | "json.partial")
    }

    /// The record for `rel` when one was kept for this exact state.
    pub fn get(&self, rel: &str, stamp: Stamp) -> Option<ArchiveRecord> {
        self.get_with(rel, stamp, None, &Inventory)
            .expect("inventory scans cannot be interrupted")
    }

    pub(super) fn get_with(
        &self,
        rel: &str,
        stamp: Stamp,
        fingerprint: Option<u64>,
        observer: &impl Observer,
    ) -> Result<Option<ArchiveRecord>, ControlledScanError> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        let Ok(file) = fs::File::open(dir.join(Self::key(rel, stamp))) else {
            return Ok(None);
        };
        let mut reader = BufReader::new(file);
        let mut bytes = Vec::new();
        if reader.read_until(b'\n', &mut bytes).is_err() {
            return Ok(None);
        }
        // Counted JSON lines: a short/corrupt member list is never a cache hit.
        type Header = (
            String,
            Stamp,
            Option<u64>,
            Vec<String>,
            Option<String>,
            Vec<String>,
            Option<usize>,
            Option<CodeRecord>,
            Option<Vec<Texture>>,
        );
        let Ok((path, stored, digest, mod_ids, mod_name, namespaces, count, code, textures)) =
            serde_json::from_slice::<Header>(&bytes)
        else {
            return Ok(None);
        };
        if path != rel || stored != stamp || digest != fingerprint {
            return Ok(None);
        }
        let members = if let Some(count) = count {
            let mut members = Vec::new();
            for _ in 0..count {
                observer.check()?;
                bytes.clear();
                if reader.read_until(b'\n', &mut bytes).is_err() {
                    return Ok(None);
                }
                let Ok(member) = serde_json::from_slice(&bytes) else {
                    return Ok(None);
                };
                members.push(member);
            }
            Some(members)
        } else {
            None
        };
        if !matches!(reader.fill_buf(), Ok([])) {
            return Ok(None);
        }
        Ok(Some(ArchiveRecord {
            path,
            stamp,
            mod_ids,
            mod_name,
            namespaces,
            members,
            code,
            textures,
        }))
    }

    /// Keep `record`. A record that cannot be written only costs the next
    /// scan a re-read.
    pub fn put(&self, record: &ArchiveRecord) {
        self.put_with(record, None, &Inventory)
            .expect("inventory scans cannot be interrupted");
    }

    pub(super) fn put_with(
        &self,
        record: &ArchiveRecord,
        fingerprint: Option<u64>,
        observer: &impl Observer,
    ) -> Result<(), ControlledScanError> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let key = Self::key(&record.path, record.stamp);
        let Ok(mut partial) = tempfile::Builder::new()
            .prefix(".moru-write-")
            .rand_bytes(16)
            .tempfile_in(dir)
        else {
            return Ok(());
        };
        {
            let mut writer = BufWriter::new(partial.as_file_mut());
            let header = (
                &record.path,
                record.stamp,
                fingerprint,
                &record.mod_ids,
                &record.mod_name,
                &record.namespaces,
                record.members.as_ref().map(Vec::len),
                &record.code,
                &record.textures,
            );
            if !write_line(&mut writer, &header) {
                return Ok(());
            }
            for member in record.members.iter().flatten() {
                observer.check()?;
                if !write_line(&mut writer, member) {
                    return Ok(());
                }
            }
            if writer.flush().is_err() {
                return Ok(());
            }
        }
        observer.check()?;
        let _ = partial.persist(dir.join(key));
        Ok(())
    }

    /// Remove every record not in `keep`.
    pub fn prune(&self, keep: &HashSet<String>) -> io::Result<()> {
        self.prune_while(keep, || true).map(|_| ())
    }

    /// Build the retirement list without touching old records. The final
    /// check is the commit point of a successful scan; no partial keep-set
    /// (or interrupted directory listing) can erase a previous inventory.
    pub(super) fn prune_while(
        &self,
        keep: &HashSet<String>,
        running: impl Fn() -> bool,
    ) -> io::Result<bool> {
        let Some(dir) = &self.dir else {
            return Ok(running());
        };
        let mut obsolete = Vec::new();
        for entry in fs::read_dir(dir)? {
            if !running() {
                return Ok(false);
            }
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if (name.ends_with(".json") || name.ends_with(".jsonl"))
                && Self::owns_filename(&name)
                && !keep.contains(&name)
            {
                obsolete.push(entry.path());
            }
        }
        if !running() {
            return Ok(false);
        }
        for path in obsolete {
            fs::remove_file(path)?;
        }
        Ok(true)
    }
}

fn write_line(out: &mut impl Write, value: &impl Serialize) -> bool {
    serde_json::to_writer(&mut *out, value).is_ok() && out.write_all(b"\n").is_ok()
}
