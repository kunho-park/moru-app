//! Which CurseForge file each mod jar is: the launcher's own record first,
//! then the jar's fingerprint looked up through moru.gg. Per-mod sharing
//! needs the project, and untranslatable reports name it.
//!
//! This runs only when something needs it, never as part of a scan. Answers
//! are kept in the app data folder by fingerprint, a hash of the jar's
//! bytes, and each jar's fingerprint by its size and modification time, so
//! an unchanged jar is hashed and asked about once.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use moru_core::jar::{self, LauncherSource};
use moru_translate::job::now_ms;
use moru_web_client::{CancellationToken, FingerprintMatch, WebClient};
use serde::{Deserialize, Serialize};

const CACHE_FILE: &str = "curseforge-files.json";
/// CurseForge may list a file it did not know a week later.
const UNKNOWN_FOR_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const LOOKUP_CHUNK: usize = 1000;
/// One writer of the cache file per process at a time.
static CACHE_GATE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentitySource {
    /// The CurseForge app's instance file.
    Instance,
    /// A Prism Launcher (packwiz) index entry.
    Prism,
    /// The jar's bytes matched one CurseForge file.
    Fingerprint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModIdentity {
    pub project_id: u32,
    pub file_id: u32,
    /// The Minecraft versions CurseForge lists for the file, without loader
    /// or side labels; a launcher record has none.
    pub game_versions: Vec<String>,
    /// CurseForge's name for the file, when a lookup gave one.
    pub file_name: Option<String>,
    pub source: IdentitySource,
}

#[derive(Debug, Default)]
pub struct Identities {
    /// By jar path relative to the pack, as the scan names it.
    pub found: BTreeMap<String, ModIdentity>,
    /// A jar could not be read or the lookup failed; the rest still count.
    pub incomplete: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    /// By the jar's absolute path.
    #[serde(default)]
    jars: BTreeMap<String, JarStamp>,
    #[serde(default)]
    files: BTreeMap<u32, Lookup>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct JarStamp {
    size: u64,
    mtime_ns: u64,
    fingerprint: u32,
}

#[derive(Clone, Serialize, Deserialize)]
struct Lookup {
    checked_ms: u64,
    /// None: no single CurseForge file has these bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<FingerprintMatch>,
}

impl Lookup {
    fn current(&self, now: u64) -> bool {
        self.file.is_some() || now.saturating_sub(self.checked_ms) < UNKNOWN_FOR_MS
    }
}

fn cache_path(data: &Path) -> PathBuf {
    data.join(CACHE_FILE)
}

/// An unreadable cache only costs another lookup.
fn load(data: &Path) -> Cache {
    fs::read(cache_path(data))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(data: &Path, cache: &Cache) -> io::Result<()> {
    fs::create_dir_all(data)?;
    let mut partial = tempfile::NamedTempFile::new_in(data)?;
    serde_json::to_writer(partial.as_file_mut(), cache)?;
    partial
        .persist(cache_path(data))
        .map_err(|error| error.error)?;
    Ok(())
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), u64::try_from(mtime.as_nanos()).ok()?))
}

/// Release versions only (`1.20` or `1.20.1`): CurseForge also lists
/// loaders, sides and Java versions.
pub fn minecraft_versions(listed: &[String]) -> Vec<String> {
    let release = |version: &str| {
        let parts: Vec<&str> = version.split('.').collect();
        (2..=3).contains(&parts.len())
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut versions: Vec<String> = Vec::new();
    for version in listed {
        if release(version) && !versions.contains(version) {
            versions.push(version.clone());
        }
    }
    versions.truncate(20);
    versions
}

fn identity_of(file: &FingerprintMatch) -> ModIdentity {
    ModIdentity {
        project_id: file.project_id,
        file_id: file.file_id,
        game_versions: minecraft_versions(&file.game_versions),
        file_name: Some(file.file_name.clone()).filter(|name| !name.is_empty()),
        source: IdentitySource::Fingerprint,
    }
}

struct Local {
    found: BTreeMap<String, ModIdentity>,
    /// Jars launchers did not name, with their fingerprints.
    hashed: Vec<(String, PathBuf, u32, (u64, u64))>,
    known: HashMap<u32, Option<FingerprintMatch>>,
    incomplete: bool,
}

/// Launcher records, then fingerprints from the cache or the jar's bytes,
/// then what the cache already knows about them.
fn identify_locally(data: &Path, root: &Path, jars: &[String]) -> Local {
    let launchers = jar::launcher_identities(root);
    let mut local = Local {
        found: BTreeMap::new(),
        hashed: Vec::new(),
        known: HashMap::new(),
        incomplete: false,
    };
    let mut unnamed = Vec::new();
    for rel in jars {
        let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
        match launchers.get(&name) {
            Some(record) => {
                local.found.insert(
                    rel.clone(),
                    ModIdentity {
                        project_id: record.project_id,
                        file_id: record.file_id,
                        game_versions: Vec::new(),
                        file_name: None,
                        source: match record.source {
                            LauncherSource::Instance => IdentitySource::Instance,
                            LauncherSource::Prism => IdentitySource::Prism,
                        },
                    },
                );
            }
            None => unnamed.push(rel.clone()),
        }
    }
    if unnamed.is_empty() {
        return local;
    }
    let cache = {
        let _gate = CACHE_GATE
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        load(data)
    };
    let now = now_ms();
    let mut to_hash = Vec::new();
    for rel in unnamed {
        let path = root.join(&rel);
        let Some(stamp) = stamp(&path) else {
            local.incomplete = true;
            continue;
        };
        let key = path.to_string_lossy().into_owned();
        match cache.jars.get(&key) {
            Some(kept) if (kept.size, kept.mtime_ns) == stamp => {
                local.hashed.push((rel, path, kept.fingerprint, stamp));
            }
            _ => to_hash.push((rel, path, stamp)),
        }
    }
    let paths: Vec<PathBuf> = to_hash.iter().map(|(_, path, _)| path.clone()).collect();
    for ((rel, path, stamp), fingerprint) in to_hash
        .into_iter()
        .zip(jar::curseforge_fingerprints(&paths))
    {
        match fingerprint {
            Ok(fingerprint) => local.hashed.push((rel, path, fingerprint, stamp)),
            Err(_) => local.incomplete = true,
        }
    }
    for (_, _, fingerprint, _) in &local.hashed {
        if let Some(lookup) = cache
            .files
            .get(fingerprint)
            .filter(|lookup| lookup.current(now))
        {
            local.known.insert(*fingerprint, lookup.file.clone());
        }
    }
    local
}

/// The CurseForge identity of each of `jars`, paths relative to the pack at
/// `root` as the scan names them (`mods/create-6.0.4.jar`). Jars nobody can
/// name are absent. `web` asks moru.gg about fingerprints the cache does not
/// know; without it only launcher records and the cache answer. Failures
/// only leave jars out.
pub async fn identify(
    data: &Path,
    root: &Path,
    jars: &[String],
    web: Option<&WebClient>,
    cancel: &CancellationToken,
) -> Identities {
    let (owned_data, owned_root, owned_jars) = (data.to_owned(), root.to_owned(), jars.to_vec());
    let Ok(mut local) = tokio::task::spawn_blocking(move || {
        identify_locally(&owned_data, &owned_root, &owned_jars)
    })
    .await
    else {
        return Identities {
            found: BTreeMap::new(),
            incomplete: true,
        };
    };
    let mut unknown: Vec<u32> = local
        .hashed
        .iter()
        .map(|(_, _, fingerprint, _)| *fingerprint)
        .filter(|fingerprint| !local.known.contains_key(fingerprint))
        .collect();
    unknown.sort_unstable();
    unknown.dedup();
    let mut asked = Vec::new();
    let mut answers: HashMap<u32, Vec<FingerprintMatch>> = HashMap::new();
    if let Some(web) = web {
        for chunk in unknown.chunks(LOOKUP_CHUNK) {
            match web.curseforge_fingerprints(chunk, cancel).await {
                Ok(matches) => {
                    asked.extend_from_slice(chunk);
                    for found in matches {
                        answers.entry(found.fingerprint).or_default().push(found);
                    }
                }
                Err(_) => {
                    local.incomplete = true;
                    break;
                }
            }
        }
    } else if !unknown.is_empty() {
        local.incomplete = true;
    }
    let now = now_ms();
    for fingerprint in &asked {
        // The same bytes on two projects name neither: sharing under the
        // wrong project is worse than not sharing. Several files of one
        // project name it, by its earliest file.
        let file = answers.remove(fingerprint).and_then(|files| {
            let project = files.first()?.project_id;
            if files.iter().any(|file| file.project_id != project) {
                return None;
            }
            files.into_iter().min_by_key(|file| file.file_id)
        });
        local.known.insert(*fingerprint, file);
    }
    let Local {
        mut found,
        hashed,
        known,
        incomplete,
    } = local;
    for (rel, _, fingerprint, _) in &hashed {
        if let Some(Some(file)) = known.get(fingerprint) {
            found.insert(rel.clone(), identity_of(file));
        }
    }
    let remember = hashed
        .into_iter()
        .map(|(_, path, fingerprint, (size, mtime_ns))| {
            (
                path.to_string_lossy().into_owned(),
                JarStamp {
                    size,
                    mtime_ns,
                    fingerprint,
                },
            )
        })
        .collect::<Vec<_>>();
    let learned: Vec<(u32, Lookup)> = asked
        .iter()
        .map(|fingerprint| {
            (
                *fingerprint,
                Lookup {
                    checked_ms: now,
                    file: known.get(fingerprint).cloned().flatten(),
                },
            )
        })
        .collect();
    let data = data.to_owned();
    let _ = tokio::task::spawn_blocking(move || {
        let _gate = CACHE_GATE
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut cache = load(&data);
        let changed = remember
            .iter()
            .any(|(path, kept)| cache.jars.get(path) != Some(kept))
            || !learned.is_empty();
        if !changed {
            return;
        }
        cache.jars.extend(remember);
        cache.files.extend(learned);
        // Forget jars that are gone and answers that went stale.
        cache.jars.retain(|path, _| Path::new(path).is_file());
        let now = now_ms();
        cache.files.retain(|_, lookup| lookup.current(now));
        let _ = save(&data, &cache);
    })
    .await;
    Identities { found, incomplete }
}

#[cfg(test)]
mod tests;
