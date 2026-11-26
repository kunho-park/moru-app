//! Local-only Minecraft Java save translation. A scan identifies supported text
//! leaves; a copy accepts only reviewed IDs from the same source fingerprint.

pub(crate) mod fields;
pub(crate) mod nbt;
mod region;
mod snapshot;

use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use self::{
    fields::{Contents, Patch},
    region::{Buffers, Chunk, Region},
    snapshot::{Snapshot, context, expect_digest},
};

const MAX_REGIONS: usize = 8_192;
const MAX_CHUNKS: usize = 250_000;
const MAX_INFLATED: u64 = 64 * 1024 * 1024 * 1024;
const MAX_FIELDS: usize = 8_192;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const LIMIT: &str = "world-limit: Limit: 8,192 regions, 250,000 chunks, 64 GiB decompressed NBT, 8,192 fields and 512 KiB of text.";
const NOT_REVIEWED: &str =
    "world-changed: The reviewed fields no longer match this save. Scan it again.";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Sign,
    HangingSign,
    BookPage,
    DisplayText,
    ItemName,
    ItemLore,
}

impl FieldKind {
    pub fn max_units(self) -> usize {
        match self {
            Self::Sign => 90,
            Self::HangingSign => 60,
            Self::BookPage => 1024,
            Self::ItemName | Self::ItemLore => 256,
            Self::DisplayText => 2048,
        }
    }

    pub fn max_lines(self) -> usize {
        match self {
            Self::BookPage => 14,
            Self::DisplayText => 64,
            _ => 1,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WorldField {
    pub id: String,
    pub kind: FieldKind,
    pub part: Option<u16>,
    pub source: String,
}

#[derive(Debug, Serialize)]
pub struct UnsupportedChunk {
    pub compression: u8,
    pub external: bool,
    pub count: usize,
}

#[derive(Debug, Serialize)]
pub struct WorldScan {
    pub digest: String,
    pub world: String,
    pub regions: usize,
    pub chunks: usize,
    pub unsupported: Vec<UnsupportedChunk>,
    pub fields: Vec<WorldField>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorldChange {
    pub id: String,
    pub text: String,
}

/// Validate a single proposal early. The copy also checks its aggregate line
/// or page with neighboring fragments and the exact original encoding.
pub fn validate_proposal(field: &WorldField, text: &str) -> Result<(), String> {
    fields::check_suggestion(field.kind, &field.source, text)
}

/// Require the complete source fingerprint immediately before a model call.
/// No source lock is held for the duration of network calls.
pub fn verify(source: &Path, digest: &str) -> Result<(), String> {
    let snapshot = Snapshot::open(source)?;
    expect_digest(&snapshot.fingerprint(None, |_, _| Ok(()))?, digest)
}

pub fn scan(source: &Path) -> Result<WorldScan, String> {
    let snapshot = Snapshot::open(source)?;
    let mut result = WorldScan {
        digest: String::new(),
        world: snapshot
            .root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        regions: 0,
        chunks: 0,
        unsupported: Vec::new(),
        fields: Vec::new(),
    };
    let mut unsupported = BTreeMap::new();
    let mut buffers = Buffers::default();
    let mut inflated = 0u64;
    let mut text_bytes = 0;
    result.digest = snapshot.fingerprint(None, |path, file| {
        let Some(contents) = contents(path) else {
            return Ok(());
        };
        result.regions += 1;
        if result.regions > MAX_REGIONS {
            return Err(LIMIT.into());
        }
        let name = region_name(path);
        let region = Region::read(file).map_err(|error| context(path, error))?;
        for slot in region.slots() {
            result.chunks += 1;
            if result.chunks > MAX_CHUNKS {
                return Err(LIMIT.into());
            }
            let n = slot.index();
            let chunk = buffers
                .read_chunk(file, slot)
                .map_err(|error| context(path, error))?;
            match chunk {
                Chunk::Unsupported {
                    compression,
                    external,
                } => *unsupported.entry((compression, external)).or_insert(0) += 1,
                Chunk::Nbt { bytes, .. } => {
                    inflated += bytes.len() as u64;
                    if inflated > MAX_INFLATED {
                        return Err(LIMIT.into());
                    }
                    fields::visit(
                        bytes,
                        contents,
                        snapshot.version,
                        |start, leaf, kind, part, text| {
                            text_bytes += text.len();
                            if result.fields.len() >= MAX_FIELDS || text_bytes > MAX_TEXT_BYTES {
                                return Err(LIMIT.into());
                            }
                            let id = format!("{name}#{n}:{start}:{leaf}");
                            result.fields.push(WorldField {
                                id,
                                kind,
                                part,
                                source: text.to_owned(),
                            });
                            Ok(None)
                        },
                    )
                    .map_err(|error| scoped(path, error))?;
                }
            }
        }
        Ok(())
    })?;
    result.unsupported = unsupported
        .into_iter()
        .map(|((compression, external), count)| UnsupportedChunk {
            compression,
            external,
            count,
        })
        .collect();
    Ok(result)
}

/// Stages an independent, full copy under the chosen parent directory, then
/// publishes it without replacing an existing file or folder. All paths used
/// for filesystem writes come from the checked source inventory, never IDs.
pub fn copy_reviewed(
    source: &Path,
    digest: &str,
    parent: &Path,
    changes: &[WorldChange],
) -> Result<PathBuf, String> {
    let mut selected = selections(changes)?;
    let snapshot = Snapshot::open(source)?;
    let destination = snapshot.destination(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".moru-world-")
        .tempdir_in(destination.parent().expect("destination parent"))
        .map_err(|error| format!("world-destination: {error}"))?;
    let fingerprint = snapshot.fingerprint(Some(stage.path()), |_, _| Ok(()))?;
    expect_digest(&fingerprint, digest)?;

    let mut buffers = Buffers::default();
    let mut changed = false;
    for relative in snapshot.paths() {
        let Some(contents) = contents(relative) else {
            continue;
        };
        let Some(slots) = selected.remove(region_name(relative).as_str()) else {
            continue;
        };
        let mut file = File::options()
            .read(true)
            .write(true)
            .open(stage.path().join(relative))
            .map_err(|error| context(relative, error))?;
        let mut region = Region::read(&mut file).map_err(|error| context(relative, error))?;
        for (index, mut leaves) in slots {
            let slot = region.slot(index).ok_or(NOT_REVIEWED)?;
            let chunk = buffers
                .read_chunk(&mut file, slot)
                .map_err(|error| context(relative, error))?;
            let Chunk::Nbt { compression, bytes } = chunk else {
                return Err(NOT_REVIEWED.into());
            };
            let patches =
                fields::visit(bytes, contents, snapshot.version, |start, leaf, _, _, _| {
                    Ok(leaves.remove(&(start, leaf)))
                })
                .map_err(|error| scoped(relative, error))?;
            if !leaves.is_empty() {
                return Err(NOT_REVIEWED.into());
            }
            if patches.is_empty() {
                continue;
            }
            let rewritten = splice(bytes, patches)?;
            region
                .write_chunk(&mut file, slot, compression, &rewritten)
                .map_err(|error| context(relative, error))?;
            changed = true;
        }
    }
    if !selected.is_empty() {
        return Err(NOT_REVIEWED.into());
    }
    if !changed {
        return Err("world-no-changes: Select at least one edited field.".into());
    }
    snapshot.verify_inventory()?;
    crate::output::publish_new_directory(stage.path(), &destination)
        .map_err(|error| format!("world-destination: {error}"))?;
    let _ = stage.keep();
    Ok(destination)
}

fn scoped(path: &Path, error: String) -> String {
    if error.starts_with("world-") {
        error
    } else {
        format!("world-text: {}", context(path, error))
    }
}

fn splice(original: &[u8], mut patches: Vec<Patch>) -> Result<Vec<u8>, String> {
    patches.sort_unstable_by_key(|patch| patch.span.start);
    let len = patches.iter().fold(original.len(), |size, patch| {
        size + patch.bytes.len() - patch.span.len()
    });
    if len > region::MAX_NBT {
        return Err(LIMIT.into());
    }
    let mut rewritten = Vec::with_capacity(len);
    let mut pos = 0;
    for patch in patches {
        if patch.span.start < pos {
            return Err(NOT_REVIEWED.into());
        }
        rewritten.extend_from_slice(&original[pos..patch.span.start]);
        rewritten.extend_from_slice(&patch.bytes);
        pos = patch.span.end;
    }
    rewritten.extend_from_slice(&original[pos..]);
    Ok(rewritten)
}

type Selections<'a> = BTreeMap<&'a str, BTreeMap<usize, HashMap<(usize, usize), &'a str>>>;

fn selections(changes: &[WorldChange]) -> Result<Selections<'_>, String> {
    if changes.is_empty() {
        return Err("world-no-changes: Select at least one edited field.".into());
    }
    if changes.len() > MAX_FIELDS
        || changes
            .iter()
            .map(|change| change.text.len())
            .sum::<usize>()
            > MAX_TEXT_BYTES
    {
        return Err(LIMIT.into());
    }
    let mut selected: Selections<'_> = BTreeMap::new();
    for change in changes {
        let (path, locator) = change.id.rsplit_once('#').ok_or(NOT_REVIEWED)?;
        let (slot, pair) = locator.split_once(':').ok_or(NOT_REVIEWED)?;
        let (start, leaf) = pair.split_once(':').ok_or(NOT_REVIEWED)?;
        let slot: usize = slot.parse().map_err(|_| NOT_REVIEWED)?;
        let start = start.parse().map_err(|_| NOT_REVIEWED)?;
        let leaf = leaf.parse().map_err(|_| NOT_REVIEWED)?;
        if slot >= 1024
            || selected
                .entry(path)
                .or_default()
                .entry(slot)
                .or_default()
                .insert((start, leaf), &change.text)
                .is_some()
        {
            return Err(NOT_REVIEWED.into());
        }
    }
    Ok(selected)
}

// Legacy vanilla/Forge saves have root and DIM<n> directories; modern ones
// use dimensions/<namespace>/<dimension path>. Don't recurse into auxiliary
// trees (for example dimensions/<ns>/<dim>/data or playerdata).
fn contents(path: &Path) -> Option<Contents> {
    let file = path.file_name()?.to_str()?;
    let stem = file.strip_prefix("r.")?.strip_suffix(".mca")?;
    let (x, z) = stem.split_once('.')?;
    x.parse::<i32>().ok()?;
    z.parse::<i32>().ok()?;
    let folder = path.parent()?;
    let kind = match folder.file_name()?.to_str()? {
        "region" => Contents::Terrain,
        "entities" => Contents::Entities,
        _ => return None,
    };
    let dimension = folder.parent()?;
    if dimension.as_os_str().is_empty() {
        return Some(kind);
    }
    let mut parts = dimension.iter();
    let first = parts.next()?.to_str()?;
    if first == "dimensions" {
        let namespace = parts.next()?.to_str()?;
        let path_head = parts.next()?.to_str()?;
        let auxiliary = |part: &str| {
            matches!(
                part,
                "data"
                    | "datapacks"
                    | "playerdata"
                    | "players"
                    | "commands"
                    | "poi"
                    | "region"
                    | "entities"
            )
        };
        if resource_part(namespace)
            && resource_part(path_head)
            && parts.all(|part| {
                part.to_str()
                    .is_some_and(|name| resource_part(name) && !auxiliary(name))
            })
        {
            return Some(kind);
        }
    } else if parts.next().is_none()
        && first
            .strip_prefix("DIM")
            .is_some_and(|number| number.parse::<i32>().is_ok())
    {
        return Some(kind);
    }
    None
}

fn resource_part(part: &str) -> bool {
    !part.is_empty()
        && part.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-' | b'.')
        })
}

fn region_name(path: &Path) -> String {
    let name = path.to_str().expect("recognized Java region path");
    if cfg!(windows) {
        name.replace('\\', "/")
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests;
