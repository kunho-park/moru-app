use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::read::{ArchiveOffset, Config};
use zip::{CompressionMethod, ZipArchive, ZipReadOptions};

use crate::archive::{member_path, split_member};

use super::{MAX_PNG_BYTES, inspect, verify};

mod definitions;
mod fs;

use definitions::Exclusions;
use fs::{Folder, Kind};

// Only resource roots, never a recursive walk of the instance. `resources/`
// without `assets/` also supports the legacy Resource Loader overlay layout.
const LOOSE_ASSETS: &[&str] = &[
    "assets",
    "kubejs/assets",
    "kubejs/resources/assets",
    "resources/assets",
    "resources",
];
const RESOURCE_PACKS: &[&str] = &[
    "resourcepacks",
    "openloader/resources",
    "paxi/resourcepacks",
];
const MAX_PATH: usize = 512;
const MAX_DEPTH: usize = 12;
const MAX_ENTRIES: usize = 1_500_000;
const MAX_ARCHIVES: usize = 2048;
const MAX_CANDIDATES: usize = 4096;
const MAX_EXCLUSIONS: usize = 16_384;
const MAX_DEFINITION: usize = 512 * 1024;
const MAX_DEFINITION_BYTES: usize = 32 * 1024 * 1024;
const MAX_SCAN_BYTES: usize = 512 * 1024 * 1024;
const MAX_SCAN_PIXELS: usize = 128 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CENTRAL_DIRECTORY: u64 = 16 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 60_000;

/// `path` is an opaque scan ID: a pack-relative path or `archive!/member`.
/// `asset` is the canonical resource path, with no source-pack prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub path: String,
    pub asset: String,
}

/// Enumerate plausible standalone GUI/guide PNGs in stable scan-ID order.
/// Names do not prove that an image contains text; no OCR is attempted here.
pub fn discover(root: &Path) -> Result<Vec<Candidate>, String> {
    let root = open_root(root)?;
    let catalogue = Catalogue::read(&root, None)?;
    let mut bytes_left = MAX_SCAN_BYTES;
    let mut pixels_left = MAX_SCAN_PIXELS;
    let mut found = Vec::new();
    for group in catalogue.groups {
        let Some(mut source) = group.origin.open(&root) else {
            continue;
        };
        for asset in group.assets {
            if catalogue.excluded.contains(&asset) {
                continue;
            }
            let Some(bytes) = source.read_png(&asset, &mut bytes_left)? else {
                continue;
            };
            let Ok((width, height)) = candidate_size(&bytes) else {
                continue;
            };
            charge(&mut pixels_left, (width * height) as usize)?;
            if verify(&bytes).is_ok() {
                found.push(Candidate {
                    path: group.origin.path_for(&asset),
                    asset,
                });
            }
        }
    }
    found.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// Revalidate a selected scan ID and return the original bytes, never a file
/// found merely by resolving `candidate.path`. The caller owns consent and
/// ties the selected ID/bytes to its workflow; neither field grants access.
pub fn load(root: &Path, candidate: &Candidate) -> Result<Vec<u8>, String> {
    if !eligible_texture(&candidate.asset) || candidate.path.len() > MAX_PATH {
        return Err("Selected image is not an eligible resource texture".into());
    }
    let root = open_root(root)?;
    let catalogue = Catalogue::read(&root, Some(candidate))?;
    if catalogue.excluded.contains(&candidate.asset) {
        return Err("Selected image is used as an atlas, font, or has PNG metadata".into());
    }
    let mut bytes_left = MAX_PNG_BYTES;
    let group = catalogue
        .groups
        .into_iter()
        .next()
        .ok_or("Selected texture is no longer in the pack")?;
    let mut source = group
        .origin
        .open(&root)
        .ok_or("Selected texture source is no longer available")?;
    let bytes = source
        .read_png(&candidate.asset, &mut bytes_left)?
        .ok_or("Selected texture is missing or outside the input limits")?;
    candidate_size(&bytes)?;
    verify(&bytes)?;
    Ok(bytes)
}

fn candidate_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let size @ (width, height) = inspect(bytes)?.size;
    if width < 16 || height < 16 || width * height < 1024 {
        return Err("Texture is too small for text recognition".into());
    }
    Ok(size)
}

fn open_root(root: &Path) -> Result<Folder, String> {
    Folder::open(root).map_err(|error| format!("Cannot open the selected pack directory: {error}"))
}

struct Group {
    origin: Origin,
    assets: Vec<String>,
}

struct Catalogue<'a> {
    groups: Vec<Group>,
    excluded: Exclusions,
    selected: Option<&'a Candidate>,
    names_left: usize,
    archives_left: usize,
    candidates_left: usize,
    definitions_left: usize,
}

impl<'a> Catalogue<'a> {
    fn read(root: &Folder, selected: Option<&'a Candidate>) -> Result<Self, String> {
        let mut catalogue = Self {
            groups: Vec::new(),
            excluded: Exclusions::default(),
            selected,
            names_left: MAX_ENTRIES,
            archives_left: MAX_ARCHIVES,
            candidates_left: MAX_CANDIDATES,
            definitions_left: MAX_DEFINITION_BYTES,
        };
        for &rel in LOOSE_ASSETS {
            catalogue.collect(root, Origin::Loose(rel.into()))?;
        }
        for &parent in RESOURCE_PACKS {
            catalogue.collect_installed(root, parent, ".zip", true)?;
        }
        catalogue.collect_installed(root, "mods", ".jar", false)?;
        Ok(catalogue)
    }

    fn collect_installed(
        &mut self,
        root: &Folder,
        rel: &str,
        extension: &str,
        directories: bool,
    ) -> Result<(), String> {
        let Ok(parent) = root.below(rel) else {
            return Ok(());
        };
        if let Ok(entries) = parent.entries() {
            for entry in entries {
                charge(&mut self.names_left, 1)?;
                let Ok(entry) = entry else { continue };
                if !safe_component(&entry.name) {
                    continue;
                }
                match entry.kind {
                    Kind::Directory if directories => {
                        self.collect(root, Origin::Loose(format!("{rel}/{}/assets", entry.name)))?;
                    }
                    Kind::File if entry.name.ends_with(extension) => {
                        charge(&mut self.archives_left, 1)?;
                        self.collect(root, Origin::Zip(format!("{rel}/{}", entry.name)))?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn collect(&mut self, root: &Folder, origin: Origin) -> Result<(), String> {
        let Some(source) = origin.open(root) else {
            return Ok(());
        };
        let mut group = Group {
            origin,
            assets: Vec::new(),
        };
        match source {
            Source::Loose(folder) => self.loose(&mut group, &folder)?,
            Source::Zip(mut archive) => self.archived(&mut group, &mut archive)?,
        }
        if !group.assets.is_empty() {
            self.groups.push(group);
        }
        Ok(())
    }

    fn loose(&mut self, group: &mut Group, folder: &Folder) -> Result<(), String> {
        let Ok(entries) = folder.entries() else {
            return Ok(());
        };
        for entry in entries {
            charge(&mut self.names_left, 1)?;
            let Ok(entry) = entry else { continue };
            if entry.kind != Kind::Directory || !resource_segment(&entry.name) {
                continue;
            }
            // Do not re-interpret the canonical assets folder as a namespace.
            if matches!(&group.origin, Origin::Loose(rel) if rel == "resources" && entry.name == "assets")
            {
                continue;
            }
            let Ok(namespace) = folder.child(&entry.name) else {
                continue;
            };
            for section in ["font", "atlases", "textures"] {
                let Ok(section_dir) = namespace.child(section) else {
                    continue;
                };
                let mut prefix = format!("assets/{}/{section}", entry.name);
                if section == "textures"
                    && let Some(selected) = self.selected
                {
                    self.selected_loose_texture(group, &section_dir, &prefix, selected)?;
                    continue;
                }
                self.loose_tree(group, &section_dir, &mut prefix, 0, section == "textures")?;
            }
        }
        Ok(())
    }

    fn selected_loose_texture(
        &mut self,
        group: &mut Group,
        folder: &Folder,
        prefix: &str,
        selected: &Candidate,
    ) -> Result<(), String> {
        let Some(tail) = selected
            .asset
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            return Ok(());
        };
        if let Some((rel, name)) = tail.rsplit_once('/') {
            if let Ok(dir) = folder.below(rel) {
                self.selected_loose_file(group, &dir, name, selected)?;
            }
        } else {
            self.selected_loose_file(group, folder, tail, selected)?;
        }
        Ok(())
    }

    fn selected_loose_file(
        &mut self,
        group: &mut Group,
        dir: &Folder,
        name: &str,
        selected: &Candidate,
    ) -> Result<(), String> {
        if dir.has_entry(&format!("{name}.mcmeta")) {
            self.sidecar(&selected.asset)?;
        } else if group.origin.matches_path(selected) && dir.has_entry(name) {
            self.add_texture(group, &selected.asset)?;
        }
        Ok(())
    }

    fn loose_tree(
        &mut self,
        group: &mut Group,
        dir: &Folder,
        name: &mut String,
        depth: usize,
        textures: bool,
    ) -> Result<(), String> {
        let Ok(entries) = dir.entries() else {
            return Ok(());
        };
        for entry in entries {
            charge(&mut self.names_left, 1)?;
            let Ok(entry) = entry else { continue };
            if !resource_segment(&entry.name) || name.len() + 1 + entry.name.len() > MAX_PATH {
                continue;
            }
            let previous = name.len();
            name.push('/');
            name.push_str(&entry.name);
            match asset_type(name) {
                Some(AssetType::Sidecar) => self.sidecar(name.strip_suffix(".mcmeta").unwrap())?,
                Some(AssetType::Texture) if entry.kind == Kind::File => {
                    self.add_texture(group, name)?
                }
                Some(kind @ (AssetType::Font | AssetType::Atlas)) if entry.kind == Kind::File => {
                    if let Ok(file) = dir.file(&entry.name)
                        && let Some(bytes) =
                            read_loose(file, MAX_DEFINITION, &mut self.definitions_left)?
                    {
                        self.definition(kind, &bytes)?;
                    }
                }
                _ => {}
            }
            if entry.kind == Kind::Directory
                && depth < MAX_DEPTH
                && (!textures || !excluded_texture_dir(&entry.name))
                && let Ok(child) = dir.child(&entry.name)
            {
                self.loose_tree(group, &child, name, depth + 1, textures)?;
            }
            name.truncate(previous);
        }
        Ok(())
    }

    fn archived(&mut self, group: &mut Group, archive: &mut Zip) -> Result<(), String> {
        charge(&mut self.names_left, archive.len())?;
        for index in 0..archive.len() {
            let Ok(entry) = archive.by_index_data(index) else {
                continue;
            };
            let Ok(name) = std::str::from_utf8(entry.name_raw()) else {
                continue;
            };
            match asset_type(name) {
                Some(AssetType::Sidecar) => {
                    let name = name.strip_suffix('/').unwrap_or(name);
                    self.sidecar(name.strip_suffix(".mcmeta").unwrap())?;
                }
                Some(AssetType::Texture) if entry.is_file() => self.add_texture(group, name)?,
                Some(kind @ (AssetType::Font | AssetType::Atlas)) if entry.is_file() => {
                    if let Some(bytes) =
                        read_member(archive, index, MAX_DEFINITION, &mut self.definitions_left)?
                    {
                        self.definition(kind, &bytes)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn add_texture(&mut self, group: &mut Group, asset: &str) -> Result<(), String> {
        if self
            .selected
            .is_none_or(|selected| selected.asset == asset && group.origin.matches_path(selected))
        {
            // Give the scan ID a bounded length as well as its archive member.
            if group.origin.prefix_len() + asset.len() <= MAX_PATH {
                charge(&mut self.candidates_left, 1)?;
                group.assets.push(asset.to_owned());
            }
        }
        Ok(())
    }

    fn sidecar(&mut self, asset: &str) -> Result<(), String> {
        if self.selected.is_none_or(|selected| selected.asset == asset) {
            self.excluded.sidecar(asset);
        }
        self.check_exclusion_size()
    }

    fn check_exclusion_size(&self) -> Result<(), String> {
        if self.excluded.len() > MAX_EXCLUSIONS {
            return Err("Pack exceeds the raster discovery limits".into());
        }
        Ok(())
    }

    fn definition(&mut self, kind: AssetType, bytes: &[u8]) -> Result<(), String> {
        match kind {
            AssetType::Font => self.excluded.font(bytes),
            AssetType::Atlas => self.excluded.atlas(bytes),
            _ => unreachable!(),
        }
        self.check_exclusion_size()
    }
}

#[derive(Clone, Copy)]
enum AssetType {
    Texture,
    Sidecar,
    Font,
    Atlas,
}

fn asset_type(asset: &str) -> Option<AssetType> {
    let resource = asset.strip_suffix('/').unwrap_or(asset);
    let (_, section, path) = asset_parts(resource)?;
    match section {
        "textures" if resource == asset && eligible_texture_tail(path) => Some(AssetType::Texture),
        "textures"
            if path
                .strip_suffix(".mcmeta")
                .is_some_and(eligible_texture_tail) =>
        {
            Some(AssetType::Sidecar)
        }
        "font" if resource == asset && path.ends_with(".json") => Some(AssetType::Font),
        "atlases" if resource == asset && path.ends_with(".json") => Some(AssetType::Atlas),
        _ => None,
    }
}

fn asset_parts(asset: &str) -> Option<(&str, &str, &str)> {
    let (ns, rest) = asset.strip_prefix("assets/")?.split_once('/')?;
    let (section, path) = rest.split_once('/')?;
    (asset.len() <= MAX_PATH && resource_segment(ns) && resource_path(path))
        .then_some((ns, section, path))
}

fn texture_tail(asset: &str) -> Option<&str> {
    let (_, kind, tail) = asset_parts(asset)?;
    (kind == "textures").then_some(tail)
}

fn eligible_texture(asset: &str) -> bool {
    texture_tail(asset).is_some_and(eligible_texture_tail)
}

fn eligible_texture_tail(path: &str) -> bool {
    let Some(path) = path.strip_suffix(".png") else {
        return false;
    };
    let (folders, filename) = path.rsplit_once('/').unwrap_or(("", path));
    let words = |word: &str| {
        matches!(
            word,
            "book"
                | "books"
                | "guide"
                | "guides"
                | "guidebook"
                | "guidebooks"
                | "manual"
                | "manuals"
                | "patchouli"
                | "patchouli_books"
                | "tutorial"
                | "tutorials"
                | "instructions"
                | "gui"
                | "guis"
                | "ui"
                | "menu"
                | "menus"
                | "screen"
                | "screens"
                | "loading"
                | "title"
                | "logo"
                | "tip"
                | "tips"
        )
    };
    if excluded_texture_dir(filename) {
        return false;
    }
    if folders.split('/').any(excluded_texture_dir)
        || filename.split(['_', '-', '.']).any(|part| {
            matches!(part, "ascii" | "sheet" | "sheets" | "inventory" | "slots")
                || excluded_texture_dir(part)
        })
    {
        return false;
    }
    folders
        .split('/')
        .flat_map(|part| part.split(['_', '-', '.']))
        .any(words)
        || filename.split(['_', '-', '.']).any(words)
}

fn excluded_texture_dir(name: &str) -> bool {
    matches!(
        name,
        "block"
            | "blocks"
            | "item"
            | "items"
            | "entity"
            | "entities"
            | "effect"
            | "effects"
            | "mob_effect"
            | "mob_effects"
            | "particle"
            | "particles"
            | "atlas"
            | "atlases"
            | "sprite"
            | "sprites"
            | "sheet"
            | "sheets"
            | "font"
            | "fonts"
            | "glyph"
            | "glyphs"
            | "icon"
            | "icons"
            | "widgets"
            | "tiles"
            | "tilemap"
            | "terrain"
            | "environment"
            | "panorama"
            | "screenshot"
            | "screenshots"
    ) || name.contains("spritesheet")
        || name.starts_with("atlas_")
        || name.ends_with("_atlas")
}

fn resource_path(path: &str) -> bool {
    path.len() <= MAX_PATH
        && path.split('/').take(MAX_DEPTH + 2).count() <= MAX_DEPTH + 1
        && path.split('/').all(resource_segment)
}

fn resource_segment(value: &str) -> bool {
    safe_component(value)
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && !value.starts_with('.')
        && !value.ends_with([' ', '.'])
        && !value.contains(['/', '\\', ':', '!', '?', '*', '"', '<', '>', '|'])
        && !value.chars().any(char::is_control)
        && !value.eq_ignore_ascii_case("screenshots")
}

enum Origin {
    Loose(String),
    Zip(String),
}

impl Origin {
    fn path_for(&self, asset: &str) -> String {
        match self {
            Self::Loose(prefix) => format!("{prefix}/{}", asset.strip_prefix("assets/").unwrap()),
            Self::Zip(rel) => member_path(rel, asset),
        }
    }

    fn matches_path(&self, candidate: &Candidate) -> bool {
        match self {
            Self::Loose(prefix) => {
                let tail = candidate
                    .path
                    .strip_prefix(prefix.as_str())
                    .and_then(|rest| rest.strip_prefix('/'));
                tail.is_some() && tail == candidate.asset.strip_prefix("assets/")
            }
            Self::Zip(rel) => {
                split_member(&candidate.path) == Some((rel.as_str(), candidate.asset.as_str()))
            }
        }
    }

    fn prefix_len(&self) -> usize {
        match self {
            Self::Loose(prefix) => prefix.len().saturating_sub("assets".len()),
            Self::Zip(rel) => rel.len() + 2,
        }
    }

    fn open(&self, root: &Folder) -> Option<Source> {
        match self {
            Self::Loose(rel) => root.below(rel).ok().map(Source::Loose),
            Self::Zip(rel) => open_zip(root.file_at(rel).ok()?).map(Source::Zip),
        }
    }
}

type Zip = ZipArchive<BufReader<File>>;

enum Source {
    Loose(Folder),
    Zip(Zip),
}

impl Source {
    fn read_png(&mut self, asset: &str, budget: &mut usize) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Loose(root) => {
                let path = asset.strip_prefix("assets/").unwrap();
                let (parent, name) = path.rsplit_once('/').unwrap();
                let Ok(parent) = root.below(parent) else {
                    return Ok(None);
                };
                if parent.has_entry(&format!("{name}.mcmeta")) {
                    return Ok(None);
                }
                let Ok(file) = parent.file(name) else {
                    return Ok(None);
                };
                read_loose(file, MAX_PNG_BYTES, budget)
            }
            Self::Zip(archive) => {
                if archive
                    .index_for_name_raw(format!("{asset}.mcmeta").as_bytes())
                    .is_some()
                {
                    return Ok(None);
                }
                let Some(index) = archive.index_for_name_raw(asset.as_bytes()) else {
                    return Ok(None);
                };
                read_member(archive, index, MAX_PNG_BYTES, budget)
            }
        }
    }
}

fn charge(remaining: &mut usize, amount: usize) -> Result<(), String> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or("Pack exceeds the raster discovery limits")?;
    Ok(())
}

fn read_loose(file: File, cap: usize, budget: &mut usize) -> Result<Option<Vec<u8>>, String> {
    let Ok(metadata) = file.metadata() else {
        return Ok(None);
    };
    let size = metadata.len();
    if size > cap as u64 {
        return Ok(None);
    }
    charge(budget, size as usize)?;
    Ok(read_payload(file, size))
}

fn read_member(
    archive: &mut Zip,
    index: usize,
    cap: usize,
    budget: &mut usize,
) -> Result<Option<Vec<u8>>, String> {
    let Ok(entry) = archive.by_index_data(index) else {
        return Ok(None);
    };
    let size = entry.size();
    let work = size.max(entry.compressed_size());
    if !entry.is_file()
        || entry.encrypted()
        || work > cap as u64
        || !matches!(
            entry.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
    {
        return Ok(None);
    }
    charge(budget, work as usize)?;
    let options = ZipReadOptions::new().enforce_header_consistency(true);
    let Ok(member) = archive.by_index_with_options(index, options) else {
        return Ok(None);
    };
    Ok(read_payload(member, size))
}

fn read_payload(reader: impl Read, size: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(size as usize);
    // The declared size is not trusted even after the per-entry limit check.
    reader.take(size + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == size).then_some(bytes)
}

fn open_zip(file: File) -> Option<Zip> {
    let length = file.metadata().ok()?.len();
    if length > MAX_ARCHIVE_BYTES {
        return None;
    }
    let mut reader = BufReader::new(file);
    let (offset, entries) = bounded_directory(&mut reader, length)?;
    let config = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    let archive = ZipArchive::with_config(config, reader).ok()?;
    (archive.central_directory_start() == offset
        && archive.len() == entries
        && !archive.has_duplicate_names())
    .then_some(archive)
}

// Cap ZIP32 directory allocation before even opening the index in `zip`.
// No ZIP64, prepended, spanned, or ambiguous archives are needed at these
// limits. For a normal footer its directory must end exactly at the EOCD.
fn bounded_directory(reader: &mut (impl Read + Seek), length: u64) -> Option<(u64, usize)> {
    const FOOTER_SIZE: usize = 22;
    const MAGIC: &[u8] = b"PK\x05\x06";
    let mut tail = vec![0; length.min(65_536 + FOOTER_SIZE as u64) as usize];
    let start = length - tail.len() as u64;
    reader.seek(SeekFrom::Start(start)).ok()?;
    reader.read_exact(&mut tail).ok()?;
    // An embedded JAR may contain earlier footers. The last footer must be
    // valid and unambiguous at EOF; an archive comment containing the EOCD
    // magic is not needed for texture discovery.
    let index = tail.windows(MAGIC.len()).rposition(|part| part == MAGIC)?;
    let footer = tail.get(index..index + FOOTER_SIZE)?;
    let u16_at = |i| u16::from_le_bytes(footer[i..i + 2].try_into().unwrap());
    let u32_at = |i| u32::from_le_bytes(footer[i..i + 4].try_into().unwrap());
    let entries = usize::from(u16_at(10));
    let size = u64::from(u32_at(12));
    let offset = u64::from(u32_at(16));
    if u16_at(4) != 0
        || u16_at(6) != 0
        || u16_at(8) != u16_at(10)
        || entries > MAX_ARCHIVE_ENTRIES
        || size > MAX_CENTRAL_DIRECTORY
        || size < entries as u64 * 46
        || (entries == 0 && size != 0)
        || usize::from(u16_at(20)) != tail.len() - (index + FOOTER_SIZE)
        || offset + size != start + index as u64
    {
        return None;
    }
    // With Known(0), an abutting, indexed directory takes precedence over
    // earlier EOCDs even if its individual records fail to parse.
    if entries != 0 {
        let mut marker = [0; 4];
        reader.seek(SeekFrom::Start(offset)).ok()?;
        reader.read_exact(&mut marker).ok()?;
        if marker != *b"PK\x01\x02" {
            return None;
        }
    }
    Some((offset, entries))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rejects_oversized_zip_members_before_reading() {
        let mut archive = zip::ZipWriter::new(tempfile::tempfile().unwrap());
        let deflate = zip::write::SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated);
        archive
            .start_file("assets/x/textures/gui/large.png", deflate)
            .unwrap();
        archive.write_all(&[0; 4096]).unwrap();
        archive
            .start_file("assets/x/textures/gui/small.png", deflate)
            .unwrap();
        archive.write_all(b"small fixture").unwrap();
        let mut archive = open_zip(archive.finish().unwrap()).unwrap();
        let large = archive
            .index_for_name_raw(b"assets/x/textures/gui/large.png")
            .unwrap();
        let small = archive
            .index_for_name_raw(b"assets/x/textures/gui/small.png")
            .unwrap();
        let mut budget = 128;
        assert!(
            read_member(&mut archive, large, 128, &mut budget)
                .unwrap()
                .is_none()
        );
        assert_eq!(budget, 128);
        assert_eq!(
            read_member(&mut archive, small, 128, &mut budget)
                .unwrap()
                .as_deref(),
            Some(&b"small fixture"[..]),
        );
    }
}
