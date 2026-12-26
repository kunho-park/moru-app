//! Find every translatable file in a modpack — loose folders, mod jars,
//! resource and data packs — and pair source-locale files with their
//! target-locale counterparts.
//!
//! A scan reads; it never writes into the modpack. Archives are read in
//! memory: the central directory says what is inside, and only the
//! members a handler claims are decompressed. Archives and loose files are
//! read in parallel; the result keeps a fixed order.

pub mod cache;
pub mod minecraft_version;
pub mod overrides;
pub mod walk;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use rayon::prelude::*;
use regex::Regex;
use xxhash_rust::xxh3::xxh3_64;

use crate::archive::{self, Archive};
use crate::glossary::vanilla;
use crate::handlers::{self, Handler};
use crate::jar::{self, HardcodedMod, HardcodedVerdict};
use crate::parsers::{Entries, SUPPORTED_EXTENSIONS};
pub(crate) use crate::progress::{Inventory, Observer};
use crate::scene::Scene;
use crate::structured::RowRule;
use crate::text;
use crate::textures::{self, Named, Texture};
use crate::world::{self, MapInfo, MapSource};
use cache::{ArchiveRecord, MemberRecord, ScanCache, Stamp};
use walk::NamePattern;

pub use crate::handlers::PACK_ROOTS;
pub use crate::progress::{ControlledScanError, ScanError, ScanPhase};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanProgress {
    pub phase: ScanPhase,
    pub done: usize,
    pub total: Option<usize>,
    pub found: Found,
}

/// Files with text to translate read so far, by the handler that reads them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found([usize; Handler::REGISTRY.len()]);

impl Found {
    pub fn files(&self) -> impl Iterator<Item = (Handler, usize)> {
        Handler::REGISTRY
            .into_iter()
            .map(|handler| (handler, self.0[handler as usize]))
            .filter(|(_, files)| *files > 0)
    }

    fn add(&mut self, read: &[TranslationFile]) {
        for file in read {
            if file.lang_type != LangType::Target
                && file
                    .entries
                    .as_ref()
                    .is_some_and(|entries| !entries.is_empty())
            {
                self.0[file.handler as usize] += 1;
            }
        }
    }
}

struct Controlled<'a, C, P> {
    interrupted: &'a C,
    progress: &'a P,
    done: AtomicUsize,
    total: AtomicUsize,
    last: Mutex<ScanProgress>,
}

impl<C: Fn() -> bool + Sync, P: Fn(ScanProgress) + Sync> Observer for Controlled<'_, C, P> {
    const PAIR_ONLY: bool = true;
    fn check(&self) -> Result<(), ControlledScanError> {
        if (self.interrupted)() {
            Err(ControlledScanError::Interrupted)
        } else {
            Ok(())
        }
    }
    fn begin(&self, phase: ScanPhase, total: Option<usize>) {
        let mut last = self.last.lock().unwrap();
        self.done.store(0, Ordering::Relaxed);
        self.total
            .store(total.unwrap_or(usize::MAX), Ordering::Relaxed);
        *last = ScanProgress {
            phase,
            done: 0,
            total,
            ..*last
        };
        (self.progress)(*last);
    }
    fn found(&self, read: &[TranslationFile]) {
        self.last.lock().unwrap().found.add(read);
    }
    fn advance(&self) {
        let done = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        let total = self.total.load(Ordering::Relaxed);
        let milestone = if total == usize::MAX {
            done.is_power_of_two()
        } else {
            done == total || done.is_multiple_of(total.div_ceil(100).max(1))
        };
        if !milestone {
            return;
        }
        let mut last = self.last.lock().unwrap();
        if done > last.done {
            last.done = done;
            (self.progress)(*last);
        }
    }
}

/// Directory fragments a jar member must contain to be read.
const DIR_FILTER_WHITELIST: [&str; 6] = [
    "lang/",
    "assets/",
    "data/",
    "kubejs/",
    "config/",
    "patchouli_books/",
];

/// Jar directories that never hold text, except in the advancements, loot
/// tables and structures the datapack handler claims before this filter.
const EXCLUDED_JAR_DIRS: [&str; 16] = [
    "/recipes/",
    "/tags/",
    "/loot_tables/",
    "/advancements/",
    "/structures/",
    "/worldgen/",
    "/dimension/",
    "/dimension_type/",
    "\\recipes\\",
    "\\tags\\",
    "\\loot_tables\\",
    "\\advancements\\",
    "\\structures\\",
    "\\worldgen\\",
    "\\dimension\\",
    "\\dimension_type\\",
];

/// The folders of a modpack a scan looks in.
pub const FOLDERS: [&str; 12] = [
    "mods",
    "config",
    "configureddefaults",
    "kubejs",
    "patchouli_books",
    "resourcepacks",
    "datapacks",
    "openloader",
    "paxi",
    "resources",
    "assets",
    "data",
];

/// Whether a scan of a modpack may read `path`, one below the pack: what a
/// copy of a pack cannot go without.
pub fn reads(path: &str) -> bool {
    if path
        .split('/')
        .any(|part| part.is_empty() || walk::is_hidden(part))
    {
        return false;
    }
    match path.split_once('/') {
        Some(("mods", jar)) => jar.ends_with(".jar") && !jar.contains('/'),
        Some((folder, _)) => FOLDERS.contains(&folder),
        None => path == "options.txt",
    }
}

/// Whether a file is a source or target translation file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LangType {
    Source,
    Target,
}

impl LangType {
    pub fn as_str(self) -> &'static str {
        match self {
            LangType::Source => "source",
            LangType::Target => "target",
        }
    }
}

/// One file a handler claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationFile {
    /// Relative to the modpack, `/`-separated; an archive member is
    /// `<archive>!/<member>`.
    pub input_path: String,
    pub file_type: &'static str,
    pub lang_type: LangType,
    pub jar_name: Option<String>,
    pub category: String,
    /// The handler that claimed the file.
    pub handler: Handler,
    /// xxh3-64 of the file's bytes.
    pub hash: u64,
    /// Data-only text slots; an empty map means the file had no eligible text.
    pub entries: Option<Entries>,
    pub parse_error: Option<String>,
    pub manual_review: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageFilePair {
    pub source_path: String,
    pub target_path: Option<String>,
    pub namespace: String,
    pub mod_id: String,
    source_index: usize,
    target_index: Option<usize>,
}

/// A mod jar with files a handler claimed, or pictures with words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModJar {
    /// The archive's path, as in [`TranslationFile::input_path`].
    pub path: String,
    /// The ids it declares, or its asset namespaces when it declares none.
    pub ids: Vec<String>,
    /// The name it declares for people.
    pub name: Option<String>,
}

/// A mod jar left out by the blacklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcludedMod {
    pub mod_id: String,
    pub jar_name: String,
}

/// Source strings one enabled resource pack replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceOverride {
    pub pack: String,
    pub keys: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanResult {
    pub modpack_path: String,
    pub source_locale: String,
    pub target_locale: String,
    pub paired_files: Vec<LanguageFilePair>,
    pub source_only_files: Vec<LanguageFilePair>,
    pub target_only_files: Vec<String>,
    pub translation_files: Vec<TranslationFile>,
    pub mods: Vec<ModJar>,
    pub excluded_mods: Vec<ExcludedMod>,
    pub source_overrides: Vec<SourceOverride>,
    pub total_source_files: usize,
    pub total_target_files: usize,
    pub total_paired: usize,
    /// Mod jars whose classes hold display text no language file reaches,
    /// in scan order. Empty unless the scanner looked at classes.
    pub hardcoded: Vec<HardcodedMod>,
    /// Pictures the game shows that may have words in them. Empty unless the
    /// scanner looked for them.
    pub textures: Vec<Texture>,
    /// What was scanned, when it is a map and not a modpack.
    pub map: Option<MapInfo>,
    /// What a map knows of where its rows show; empty for a modpack.
    pub scenes: Vec<Scene>,
    language_resolution: HashMap<usize, overrides::Resolution>,
}

impl ScanResult {
    /// Paired first, then source-only.
    pub fn all_translation_pairs(&self) -> impl Iterator<Item = &LanguageFilePair> {
        self.paired_files.iter().chain(&self.source_only_files)
    }

    /// The scanned file at `path`.
    pub fn file(&self, path: &str) -> Option<&TranslationFile> {
        self.translation_files
            .iter()
            .find(|file| file.input_path == path)
    }

    /// The exact inventory file selected during pairing, without searching
    /// the entire inventory for its path again.
    pub fn source_file(&self, pair: &LanguageFilePair) -> &TranslationFile {
        &self.translation_files[pair.source_index]
    }

    /// Source entries this pair owns. Multiple inventory files may carry
    /// the same Minecraft key, but it should be translated at most once.
    pub fn source_entries(&self, pair: &LanguageFilePair) -> Option<Entries> {
        let entries = self.source_file(pair).entries.as_ref()?;
        let Some(resolution) = self.language_resolution.get(&pair.source_index) else {
            return Some(entries.clone());
        };
        Some(
            owned_rows(entries, resolution)
                .filter_map(|row| row.map(|(k, v)| (k.clone(), v.clone())))
                .collect(),
        )
    }

    /// Use the effective target values of enabled language tables, or the
    /// paired sibling for files that do not participate in that stack.
    /// Empty or copied values remain entries for the lane to classify.
    pub fn target_entries(&self, pair: &LanguageFilePair) -> Entries {
        let paired = self.paired_target(pair);
        let Some(resolution) = self.language_resolution.get(&pair.source_index) else {
            return paired.cloned().unwrap_or_default();
        };
        let entries = self.source_file(pair).entries.as_ref().unwrap();
        self.resolved_rows(pair, entries, resolution)
            .filter_map(|(_, target)| target.map(|(k, v)| (k.clone(), v.clone())))
            .collect()
    }

    /// For each source line the pair owns, in [`ScanResult::lane_entries`]'
    /// order, the path of the file its target line was read from.
    pub fn target_paths<'a>(
        &'a self,
        pair: &'a LanguageFilePair,
    ) -> Box<dyn Iterator<Item = Option<&'a str>> + 'a> {
        let path = |index: usize| self.translation_files[index].input_path.as_str();
        let Some(entries) = self.source_file(pair).entries.as_ref() else {
            return Box::new(std::iter::empty());
        };
        let paired = self.paired_target(pair);
        let beside = move |key: &String| {
            paired
                .is_some_and(|rows| rows.contains_key(key))
                .then(|| pair.target_index.map(path))
                .flatten()
        };
        let Some(resolution) = self.language_resolution.get(&pair.source_index) else {
            return Box::new(entries.keys().map(beside));
        };
        let mut overlay = resolution.overlay_targets.iter().peekable();
        Box::new(
            owned_rows(entries, resolution)
                .enumerate()
                .filter_map(move |(i, row)| {
                    let (key, _) = row?;
                    let over = overlay.next_if(|(source, _)| *source == i);
                    Some(over.map_or_else(|| beside(key), |(_, at)| Some(path(at.file))))
                }),
        )
    }

    fn paired_target(&self, pair: &LanguageFilePair) -> Option<&Entries> {
        pair.target_index
            .and_then(|index| self.translation_files[index].entries.as_ref())
    }

    /// Copy both effective maps for the lane in one pass over an overlay.
    /// The pack's own lines the writer would refuse are left out, so they
    /// count as text to translate. An unparseable source has no maps;
    /// interruption discards all copies.
    pub fn lane_entries(
        &self,
        pair: &LanguageFilePair,
        interrupted: &impl Fn() -> bool,
    ) -> Result<Option<(Entries, Entries)>, ControlledScanError> {
        let file = self.source_file(pair);
        let Some(entries) = file.entries.as_ref() else {
            return Ok(None);
        };
        let Some(resolution) = self.language_resolution.get(&pair.source_index) else {
            let copy = |entries: &Entries| -> Result<Entries, ControlledScanError> {
                let mut map = Entries::with_capacity(entries.len());
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i.is_multiple_of(128) && interrupted() {
                        return Err(ControlledScanError::Interrupted);
                    }
                    map.insert(k.clone(), v.clone());
                }
                Ok(map)
            };
            let source = copy(entries)?;
            let mut existing = self
                .paired_target(pair)
                .map(copy)
                .transpose()?
                .unwrap_or_default();
            RowRule::of(&file.input_path).retain_writable(&file.input_path, &source, &mut existing);
            return Ok(Some((source, existing)));
        };
        let mut source = Entries::with_capacity(entries.len() - resolution.shadowed.len());
        let mut target = Entries::new();
        for (i, (src, dst)) in self.resolved_rows(pair, entries, resolution).enumerate() {
            if i.is_multiple_of(128) && interrupted() {
                return Err(ControlledScanError::Interrupted);
            }
            if let Some((k, v)) = src {
                source.insert(k.clone(), v.clone());
            }
            if let Some((k, v)) = dst {
                target.insert(k.clone(), v.clone());
            }
        }
        Ok(Some((source, target)))
    }

    fn resolved_rows<'a>(
        &'a self,
        pair: &LanguageFilePair,
        entries: &'a Entries,
        resolution: &'a overrides::Resolution,
    ) -> impl Iterator<Item = (Option<TableRow<'a>>, Option<TableRow<'a>>)> + 'a {
        let paired = self.paired_target(pair);
        let mut overlay = resolution.overlay_targets.iter().peekable();
        owned_rows(entries, resolution)
            .enumerate()
            .map(move |(i, row)| {
                let Some(row) = row else {
                    return (None, None);
                };
                let target = if let Some(&(_, at)) = overlay.next_if(|(source, _)| *source == i) {
                    self.translation_files[at.file]
                        .entries
                        .as_ref()
                        .and_then(|rows| rows.get_index(at.entry))
                } else {
                    paired.and_then(|rows| rows.get_key_value(row.0))
                };
                (Some(row), target)
            })
    }

    /// Display-only clues for runtime expressions, never model input.
    pub fn manual_review(&self) -> impl Iterator<Item = (&str, &str)> {
        self.translation_files.iter().flat_map(|file| {
            file.manual_review
                .iter()
                .map(move |note| (file.input_path.as_str(), note.as_str()))
        })
    }
}

type TableRow<'a> = (&'a String, &'a String);

/// Preserve inventory indices (including shadowed rows) for the overlay
/// references and for interrupting even a fully shadowed, very large table.
fn owned_rows<'a>(
    entries: &'a Entries,
    resolution: &'a overrides::Resolution,
) -> impl Iterator<Item = Option<TableRow<'a>>> {
    let mut shadowed = resolution.shadowed.iter().copied().peekable();
    entries
        .iter()
        .enumerate()
        .map(move |(i, row)| shadowed.next_if_eq(&i).is_none().then_some(row))
}

/// Where the time of one scan went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanTimings {
    pub cache_load: Duration,
    /// Listing folders.
    pub walk: Duration,
    /// Reading archives and loose files, decompressing and parsing.
    pub read: Duration,
    pub overrides: Duration,
    pub pairing: Duration,
    pub cache_save: Duration,
    pub total: Duration,
    pub archives: usize,
    /// Archive inventories reused without re-parsing the ZIP or its members.
    pub archives_cached: usize,
    pub loose_files: usize,
    /// Archive members decompressed.
    pub members_read: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Keep what was read about each archive here, and reuse it while the
    /// archive is unchanged.
    pub cache_dir: Option<PathBuf>,
}

/// Lowercase, alphanumerics only: `Entity Culling` and `entityculling`
/// name the same mod.
pub fn normalize_mod_id(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

fn parse_json(bytes: &[u8]) -> Option<serde_json::Value> {
    let text = text::decode(bytes);
    serde_json::from_str(&text).ok()
}

/// The ids a jar declares in fabric.mod.json, quilt.mod.json,
/// (neoforge.)mods.toml or mcmod.info.
pub fn declared_mod_ids<R: Read + Seek>(zip: &mut Archive<R>) -> BTreeSet<String> {
    declared_mods(zip).into_keys().collect()
}

/// The same with the name each goes by, when the loader metadata has one.
pub fn declared_mods<R: Read + Seek>(zip: &mut Archive<R>) -> BTreeMap<String, Option<String>> {
    declared_mods_with(zip, &Inventory).expect("inventory scans cannot be interrupted")
}

/// Declared id → the name it goes by, when the loader metadata has one.
fn declared_mods_with<R: Read + Seek>(
    zip: &mut Archive<R>,
    observer: &impl Observer,
) -> Result<BTreeMap<String, Option<String>>, ControlledScanError> {
    let mut read = |name: &str| zip.read(name).ok().flatten();
    let mut mods = BTreeMap::new();
    let mut declare = |id: &str, name: Option<&str>| {
        if id.trim().is_empty() {
            return;
        }
        // A name still holding a build placeholder says nothing.
        let name = name
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.contains("${"));
        let known = mods.entry(id.to_owned()).or_insert(None);
        if known.is_none() {
            *known = name.map(str::to_owned);
        }
    };
    observer.check()?;
    if let Some(fabric) = read("fabric.mod.json").and_then(|b| parse_json(&b))
        && let Some(id) = fabric["id"].as_str()
    {
        declare(id, fabric["name"].as_str());
    }
    observer.check()?;
    if let Some(quilt) = read("quilt.mod.json").and_then(|b| parse_json(&b))
        && let Some(id) = quilt["quilt_loader"]["id"].as_str()
    {
        declare(id, quilt["quilt_loader"]["metadata"]["name"].as_str());
    }
    for entry in ["META-INF/mods.toml", "META-INF/neoforge.mods.toml"] {
        observer.check()?;
        let Some(bytes) = read(entry) else {
            continue;
        };
        let data = text::decode(&bytes)
            .parse::<toml::Table>()
            .unwrap_or_default();
        if let Some(toml::Value::String(id)) = data.get("modId") {
            declare(id, data.get("displayName").and_then(toml::Value::as_str));
        }
        if let Some(toml::Value::Array(mods)) = data.get("mods") {
            for item in mods {
                observer.check()?;
                if let toml::Value::Table(table) = item
                    && let Some(toml::Value::String(id)) = table.get("modId")
                {
                    declare(id, table.get("displayName").and_then(toml::Value::as_str));
                }
            }
        }
    }
    observer.check()?;
    if let Some(serde_json::Value::Array(mods)) = read("mcmod.info").and_then(|b| parse_json(&b)) {
        for item in &mods {
            observer.check()?;
            if let Some(id) = item["modid"].as_str() {
                declare(id, item["name"].as_str());
            }
        }
    }
    Ok(mods)
}

/// Top-level `assets/<namespace>` names.
pub fn asset_namespaces(names: &[String]) -> BTreeSet<String> {
    names
        .iter()
        .filter_map(|name| asset_namespace(name).map(str::to_owned))
        .collect()
}

fn asset_namespace(path: &str) -> Option<&str> {
    let mut parts = path.split(['/', '\\']);
    if parts.next()? != "assets" {
        return None;
    }
    let ns = parts.next()?;
    (!ns.is_empty() && parts.next().is_some()).then_some(ns)
}

fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

/// The id a jar's findings go by: its first declared id, else its first
/// asset namespace, else its file name without the extension.
fn primary_mod_id(record: &ArchiveRecord, jar_name: &str) -> String {
    record
        .mod_ids
        .first()
        .or(record.namespaces.first())
        .cloned()
        .unwrap_or_else(|| stem(jar_name).to_owned())
}

/// Loader and version tags trimmed off a jar name.
static CLEAN_MOD_NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[-_](?:forge|fabric|quilt|neoforge|mc|v?\d).*")
        .expect("mod name pattern compiles")
});

/// A jar's mod name: `Jade-1.20.1-forge-11.6.1.jar` → `Jade`.
pub fn clean_mod_name(jar_name: &str) -> String {
    CLEAN_MOD_NAME_RE
        .replace_all(stem(jar_name), "")
        .into_owned()
}

/// `Mod: <Name>` from the jar name's first dash-separated word.
pub fn mod_category(jar_name: &str) -> String {
    let head = stem(jar_name).split('-').next().unwrap_or("");
    format!("Mod: {}", text::title(&head.replace('_', " ")))
}

fn locale_at(bytes: &[u8], at: usize) -> bool {
    bytes.get(at..at + 5).is_some_and(|chunk| match chunk {
        [a, b, b'_', c, d] => [a, b, c, d].iter().all(|x| x.is_ascii_lowercase()),
        _ => false,
    })
}

/// What to look at in the loose file `rel`, one of the pack's own files or
/// of an enabled resource pack.
fn shown(rel: &str, own: bool) -> Option<Source> {
    let rel = rel.to_owned();
    if textures::may_be_read(&rel, own) {
        Some(Source::Texture { rel, own })
    } else {
        is_font(&rel).then_some(Source::Font { rel })
    }
}

fn is_font(path: &str) -> bool {
    let below = path.rfind("assets/").map(|at| &path[at..]);
    below.is_some_and(|asset| asset.split('/').nth(2) == Some("font")) && path.ends_with(".json")
}

/// The pictures in `zip` that may have words in them. One that moves or is
/// stretched by a file beside it stays out: the game looks for that file in
/// the pack the picture is from.
fn pictures_in<R: Read + Seek>(
    zip: &mut Archive<R>,
    observer: &impl Observer,
) -> Result<Vec<Texture>, ControlledScanError> {
    let mut candidates = Vec::new();
    let mut without = HashSet::new();
    let mut bytes = Vec::new();
    for index in 0..zip.member_count() {
        let Some(name) = zip.member_name(index).map(|name| name.into_owned()) else {
            continue;
        };
        if textures::may_be_read(&name, false) {
            candidates.push((index, name));
        } else if let Some(picture) = name.strip_suffix(".mcmeta") {
            without.insert(picture.to_owned());
        } else if is_font(&name) && zip.read_index_into(index, &mut bytes, 1 << 20).is_ok() {
            without.extend(textures::glyphs(&bytes));
        }
    }
    let mut found = Vec::new();
    for (index, name) in candidates {
        observer.check()?;
        if !without.contains(&name)
            && zip
                .read_index_into(index, &mut bytes, textures::MAX_BYTES)
                .is_ok()
        {
            found.extend(textures::look(&name, &bytes, false));
        }
    }
    Ok(found)
}

/// Where the pictures are that the game shows.
struct Shown<'a> {
    loose: Vec<String>,
    /// Archives, and whose assets each has.
    archives: Vec<(&'a str, Vec<String>)>,
    enabled: &'a overrides::EnabledPacks,
}

impl Shown<'_> {
    /// The pictures that are `named`, besides those in `found`. A player looks
    /// at them whatever their folder is called and however their letters are
    /// drawn, so only their size counts.
    fn named(
        &self,
        root: &Path,
        named: &Named,
        found: &[Texture],
        observer: &impl Observer,
        overlay: Option<&archive::Overlay>,
    ) -> Result<Vec<Texture>, ControlledScanError> {
        let found: HashSet<&str> = found.iter().map(|picture| picture.path.as_str()).collect();
        let loose = self.loose.iter().filter(|rel| {
            let shown = overrides::shown(rel, self.enabled);
            shown.is_some_and(|(_, asset)| named.assets.contains(asset))
        });
        let files = named.files.iter().filter(|rel| archive::is_safe_name(rel));
        let files = loose.chain(files).map(String::as_str);
        let files: BTreeSet<&str> = files.filter(|rel| !found.contains(rel)).collect();
        let loose = files.into_par_iter().map(|rel| {
            observer.check()?;
            let png = archive::read_path_over(root, rel, overlay).unwrap_or_default();
            let picture = textures::look(rel, &png, true);
            Ok::<_, ControlledScanError>(Vec::from_iter(picture))
        });

        let mut assets: HashMap<&str, Vec<String>> = HashMap::new();
        for asset in &named.assets {
            let of = asset.split('/').next().unwrap_or_default();
            assets
                .entry(of)
                .or_default()
                .push(format!("assets/{asset}"));
        }
        let archived = self.archives.par_iter().map(|(rel, namespaces)| {
            let of_it = namespaces.iter().filter_map(|of| assets.get(of.as_str()));
            let mut names = of_it.flatten().peekable();
            if names.peek().is_none() {
                return Ok(Vec::new());
            }
            let path = archive::confined_path(root, &root.join(rel));
            let Ok(mut zip) = path.and_then(|path| Archive::open(&path)) else {
                return Ok(Vec::new());
            };
            let mut pngs = Vec::new();
            for name in names {
                observer.check()?;
                let path = archive::member_path(rel, name);
                if found.contains(path.as_str()) || zip.has(&format!("{name}.mcmeta")) {
                    continue;
                }
                if let Ok(Some(png)) = zip.read_capped(name, textures::MAX_BYTES) {
                    pngs.push((path, png));
                }
            }
            // One mod may have all of a pack's, and large ones.
            let pngs = pngs.into_par_iter();
            Ok(pngs
                .filter_map(|(path, png)| textures::look(&path, &png, true))
                .collect())
        });
        let pictures: Result<Vec<Vec<Texture>>, _> = loose.chain(archived).collect();
        let mut pictures = pictures?.concat();
        pictures.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(pictures)
    }
}

/// Queue the loose files a handler claims.
fn push_loose(
    sources: &mut Vec<Source>,
    paths: impl IntoIterator<Item = String>,
    file_type: &'static str,
    category: &'static str,
    observer: &impl Observer,
) -> Result<(), ControlledScanError> {
    for rel in paths {
        observer.check()?;
        if let Some(handler) = handlers::handler_for(&rel) {
            if file_type == "resourcepacks" && handler == Handler::Datapack {
                continue;
            }
            sources.push(Source::Loose {
                rel,
                handler,
                file_type,
                category,
            });
        }
    }
    Ok(())
}

/// Byte ranges of locale-shaped chunks: `xx_yy` not preceded by a letter
/// or digit and followed by `/`, `\`, `.` or the end.
fn locale_chunks(text: &str) -> Vec<(usize, usize)> {
    if let Some(range) = handlers::path_locale(text) {
        return vec![(range.start, range.end)];
    }
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at + 5 <= bytes.len() {
        let boundary =
            at == 0 || !(bytes[at - 1].is_ascii_lowercase() || bytes[at - 1].is_ascii_digit());
        let end = at + 5;
        if boundary
            && locale_at(bytes, at)
            && matches!(bytes.get(end), None | Some(b'/' | b'\\' | b'.'))
        {
            found.push((at, end));
            at = end;
        } else {
            at += 1;
        }
    }
    found
}

/// Whether the lowercased path holds `locale` as a standalone chunk.
pub fn path_has_locale(path_lower: &str, locale: &str) -> bool {
    if let Some(range) = handlers::path_locale(path_lower) {
        return &path_lower[range] == locale;
    }
    locale_chunks(path_lower)
        .into_iter()
        .any(|(start, end)| &path_lower[start..end] == locale)
}

/// The path lowercased, `/`-separated, locale chunks replaced by
/// `LOCALE`: a source file and its translation share it.
pub fn base_path(file_path: &str) -> String {
    let normalized = file_path.replace('\\', "/").to_lowercase();
    let mut out = String::with_capacity(normalized.len());
    let mut last = 0;
    for (start, end) in locale_chunks(&normalized) {
        out.push_str(&normalized[last..start]);
        out.push_str("LOCALE");
        last = end;
    }
    out.push_str(&normalized[last..]);
    out
}

/// Locale folder or file names: `/xx_yy` followed by `/`, `\`, `.` or the
/// end.
fn detected_locales(path_lower: &str) -> Vec<&str> {
    if let Some(range) = handlers::path_locale(path_lower) {
        return vec![&path_lower[range]];
    }
    let bytes = path_lower.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if matches!(bytes[at], b'/' | b'\\') && locale_at(bytes, at + 1) {
            let end = at + 6;
            match bytes.get(end) {
                Some(b'/' | b'\\' | b'.') => {
                    found.push(&path_lower[at + 1..end]);
                    at = end + 1;
                    continue;
                }
                None => {
                    found.push(&path_lower[at + 1..end]);
                    break;
                }
                _ => {}
            }
        }
        at += 1;
    }
    found
}

/// Whether a jar member is worth reading: a supported extension, inside a
/// folder that can hold text, outside the data folders that never do.
fn should_read_from_jar(entry: &str) -> bool {
    if crate::structured::datapack::accepts(entry) || crate::structured::guide::accepts(entry) {
        return true;
    }
    let Some((stem, extension)) = handlers::file_name(entry).rsplit_once('.') else {
        return false;
    };
    if stem.is_empty()
        || !SUPPORTED_EXTENSIONS
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(&ext[1..]))
    {
        return false;
    }
    let lowered = entry.to_lowercase();
    if EXCLUDED_JAR_DIRS.iter().any(|dir| lowered.contains(dir)) {
        return false;
    }
    DIR_FILTER_WHITELIST.iter().any(|dir| lowered.contains(dir))
}

/// Whether a resource-pack zip member counts, as a file in an unpacked
/// pack folder would: no hidden folder or file, a dot in the name.
fn should_read_from_pack(entry: &str) -> bool {
    let mut parts = entry.split('/').peekable();
    while let Some(part) = parts.next() {
        if walk::is_hidden(part) {
            return false;
        }
        if parts.peek().is_none() {
            return part.contains('.');
        }
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    ModJar,
    ResourcePack,
    DataPack,
}

/// Something the scan reads, in result order.
enum Source {
    Loose {
        rel: String,
        handler: Handler,
        file_type: &'static str,
        category: &'static str,
    },
    Archive {
        rel: String,
        kind: ArchiveKind,
        /// Whether the game shows its pictures.
        shown: bool,
    },
    Texture {
        rel: String,
        /// Whether the pack's maker put it there.
        own: bool,
    },
    /// A font definition: the pictures it names are letters, not words.
    Font { rel: String },
}

/// Everything a scan reads.
struct Sources {
    all: Vec<Source>,
    /// The loose pictures in whatever the game shows, chosen or not.
    pictures: Vec<String>,
}

/// What reading one source produced.
#[derive(Default)]
struct Outcome {
    files: Vec<TranslationFile>,
    jar: Option<ModJar>,
    excluded: Option<ExcludedMod>,
    /// The cache file the archive's record lives in.
    cache_key: Option<String>,
    cached: bool,
    members_read: usize,
    hardcoded: Option<HardcodedMod>,
    textures: Vec<Texture>,
    glyphs: Vec<String>,
    /// The pictures this file of the pack names.
    named: Named,
    /// Whose assets the archive has, if the game shows its pictures.
    namespaces: Vec<String>,
}

pub(crate) fn entries_for(
    handler: Handler,
    name: &str,
    bytes: &[u8],
) -> (Option<Entries>, Option<String>, Vec<String>) {
    if handler == Handler::KubeJsDisplayName {
        return match crate::structured::scan_script(name, bytes) {
            Ok((entries, notes)) => (Some(entries), None, notes),
            Err(error) => (None, Some(error), Vec::new()),
        };
    }
    let parsed = if handler == Handler::Language {
        handlers::extract_language_text(name, &text::decode(bytes)).map_err(|e| e.to_string())
    } else {
        crate::structured::extract(handler, name, bytes)
    };
    match parsed {
        Ok(entries) => (Some(entries), None, Vec::new()),
        Err(error) => (None, Some(error), Vec::new()),
    }
}

/// The settings a scan runs with.
pub struct Scanner {
    source_locale: String,
    target_locale: String,
    mod_blacklist: BTreeSet<String>,
    hardcoded: bool,
    map_pack: Option<PathBuf>,
    pictures: bool,
}

impl Scanner {
    pub fn new(source_locale: &str, target_locale: &str, mod_blacklist: &[String]) -> Self {
        Scanner {
            source_locale: source_locale.to_lowercase(),
            target_locale: target_locale.to_lowercase(),
            mod_blacklist: mod_blacklist
                .iter()
                .filter(|entry| !entry.trim().is_empty())
                .map(|entry| normalize_mod_id(entry))
                .collect(),
            hardcoded: false,
            map_pack: None,
            pictures: false,
        }
    }

    /// Read a map with the resource pack at `pack`, a zip or a folder, instead
    /// of the one it has.
    pub fn with_map_pack(mut self, pack: Option<&Path>) -> Self {
        self.map_pack = pack.map(Path::to_owned);
        self
    }

    /// Also read mod jars' classes for display text no language file
    /// reaches ([`ScanResult::hardcoded`]). The verdict is kept with each
    /// archive's cache record, so an unchanged jar is read once.
    pub fn with_hardcoded_text(mut self, on: bool) -> Self {
        self.hardcoded = on;
        self
    }

    /// Also look for pictures that may have words in them
    /// ([`ScanResult::textures`]). Those of an archive are kept with its
    /// cache record.
    pub fn with_pictures(mut self, on: bool) -> Self {
        self.pictures = on;
        self
    }

    pub fn scan(&self, modpack: &Path) -> Result<ScanResult, ScanError> {
        self.scan_with(modpack, &ScanOptions::default())
            .map(|(result, _)| result)
    }

    /// [`Scanner::scan`], reading the files `overlay` holds from it.
    pub fn scan_over(
        &self,
        modpack: &Path,
        overlay: &archive::Overlay,
    ) -> Result<ScanResult, ScanError> {
        self.scan_with_over(modpack, &ScanOptions::default(), Some(overlay))
            .map(|(result, _)| result)
    }

    pub fn scan_with(
        &self,
        modpack: &Path,
        options: &ScanOptions,
    ) -> Result<(ScanResult, ScanTimings), ScanError> {
        self.scan_with_over(modpack, options, None)
    }

    /// [`Scanner::scan_with`], reading the files `overlay` holds from it.
    pub fn scan_with_over(
        &self,
        modpack: &Path,
        options: &ScanOptions,
        overlay: Option<&archive::Overlay>,
    ) -> Result<(ScanResult, ScanTimings), ScanError> {
        self.scan_inner(modpack, options, &Inventory, overlay)
            .map_err(|error| match error {
                ControlledScanError::Scan(error) => error,
                ControlledScanError::Interrupted => {
                    unreachable!("inventory scans cannot be interrupted")
                }
            })
    }

    /// A translation scan: explicit third-locale language tables still
    /// participate in path detection, but their unused text is not parsed.
    /// Progress callbacks are serialized, including during parallel reads.
    pub fn scan_controlled(
        &self,
        modpack: &Path,
        options: &ScanOptions,
        interrupted: &(impl Fn() -> bool + Sync),
        progress: &(impl Fn(ScanProgress) + Sync),
    ) -> Result<(ScanResult, ScanTimings), ControlledScanError> {
        self.scan_controlled_over(modpack, options, interrupted, progress, None)
    }

    /// [`Scanner::scan_controlled`], reading the files `overlay` holds from it.
    pub fn scan_controlled_over(
        &self,
        modpack: &Path,
        options: &ScanOptions,
        interrupted: &(impl Fn() -> bool + Sync),
        progress: &(impl Fn(ScanProgress) + Sync),
        overlay: Option<&archive::Overlay>,
    ) -> Result<(ScanResult, ScanTimings), ControlledScanError> {
        let observer = Controlled {
            interrupted,
            progress,
            done: AtomicUsize::new(0),
            total: AtomicUsize::new(usize::MAX),
            last: Mutex::new(ScanProgress {
                phase: ScanPhase::Walk,
                done: 0,
                total: None,
                found: Found::default(),
            }),
        };
        self.scan_inner(modpack, options, &observer, overlay)
    }

    fn scan_inner<O: Observer>(
        &self,
        modpack: &Path,
        options: &ScanOptions,
        observer: &O,
        overlay: Option<&archive::Overlay>,
    ) -> Result<(ScanResult, ScanTimings), ControlledScanError> {
        observer.begin(ScanPhase::Walk, None);
        observer.check()?;
        let started = Instant::now();
        // Only a map comes as a file, the zip it is shared as.
        if modpack.is_file() || world::holds_save(modpack).map_err(ScanError)? {
            return self.scan_map(modpack, observer);
        }
        if !modpack.is_dir() {
            return Err(
                ScanError(format!("modpack folder not found: {}", modpack.display())).into(),
            );
        }
        let mut timings = ScanTimings::default();
        let mut result = self.nothing_yet(modpack);

        let mark = Instant::now();
        let cache = match &options.cache_dir {
            Some(dir) if O::PAIR_ONLY => {
                ScanCache::open_pair(dir, modpack, &self.source_locale, &self.target_locale)
                    .map_err(|error| ScanError(format!("opening the scan cache: {error}")))?
            }
            Some(dir) => ScanCache::open(dir, modpack)
                .map_err(|error| ScanError(format!("opening the scan cache: {error}")))?,
            None => ScanCache::disabled(),
        };
        timings.cache_load = mark.elapsed();

        let mark = Instant::now();
        let enabled_packs = overrides::enabled_packs(modpack, overlay, observer)?;
        let Sources {
            all: sources,
            pictures,
        } = self.sources(modpack, &enabled_packs, observer)?;
        timings.walk = mark.elapsed();

        let mark = Instant::now();
        observer.begin(ScanPhase::Read, Some(sources.len()));
        let reads: Result<Vec<_>, _> = sources
            .par_iter()
            .map(|source| {
                observer.check()?;
                let read = self.read_source(modpack, source, &cache, observer, overlay)?;
                observer.found(&read.files);
                observer.advance();
                Ok::<_, ControlledScanError>(read)
            })
            .collect();
        let reads = reads?;
        timings.read = mark.elapsed();

        let mut keep = HashSet::new();
        let mut glyphs = HashSet::new();
        let mut named = Named::default();
        let mut archives = Vec::new();
        for (source, read) in sources.iter().zip(reads) {
            observer.check()?;
            match source {
                Source::Loose { .. } => timings.loose_files += read.files.len(),
                Source::Archive { rel, .. } => {
                    timings.archives += 1;
                    archives.push((rel.as_str(), read.namespaces));
                }
                Source::Texture { .. } | Source::Font { .. } => {}
            }
            timings.archives_cached += usize::from(read.cached);
            timings.members_read += read.members_read;
            result.translation_files.extend(read.files);
            result.mods.extend(read.jar);
            result.excluded_mods.extend(read.excluded);
            result.hardcoded.extend(read.hardcoded);
            result.textures.extend(read.textures);
            glyphs.extend(read.glyphs);
            named.add(read.named);
            keep.extend(read.cache_key);
        }
        if self.pictures {
            let shown = Shown {
                loose: pictures,
                archives,
                enabled: &enabled_packs,
            };
            let more = shown.named(modpack, &named, &result.textures, observer, overlay)?;
            result.textures.extend(more);
        }
        result.textures = overrides::on_top(result.textures, &glyphs, &enabled_packs);
        // Only who plays in another language sees the pictures for it.
        result.textures.retain(|picture| {
            let language = textures::language(&picture.path);
            language.is_none_or(|language| language == self.source_locale)
        });

        let mark = Instant::now();
        observer.begin(ScanPhase::Pair, Some(result.translation_files.len()));
        self.build_file_pairs(&mut result, &enabled_packs, observer)?;
        timings.pairing = mark.elapsed();

        let mark = Instant::now();
        observer.begin(ScanPhase::Overlay, None);
        (result.language_resolution, result.source_overrides) = overrides::resolve(
            &enabled_packs,
            &self.source_locale,
            &self.target_locale,
            result.paired_files.iter().chain(&result.source_only_files),
            &mut result.translation_files,
            observer,
        )?;
        timings.overrides = mark.elapsed();

        let mark = Instant::now();
        if !cache
            .prune_while(&keep, || observer.check().is_ok())
            .map_err(|error| ScanError(format!("tidying the scan cache: {error}")))?
        {
            return Err(ControlledScanError::Interrupted);
        }
        timings.cache_save = mark.elapsed();
        timings.total = started.elapsed();
        Ok((result, timings))
    }

    fn nothing_yet(&self, root: &Path) -> ScanResult {
        ScanResult {
            modpack_path: root.to_string_lossy().into_owned(),
            source_locale: self.source_locale.clone(),
            target_locale: self.target_locale.clone(),
            paired_files: Vec::new(),
            source_only_files: Vec::new(),
            target_only_files: Vec::new(),
            translation_files: Vec::new(),
            mods: Vec::new(),
            excluded_mods: Vec::new(),
            source_overrides: Vec::new(),
            total_source_files: 0,
            total_target_files: 0,
            total_paired: 0,
            hardcoded: Vec::new(),
            textures: Vec::new(),
            map: None,
            scenes: Vec::new(),
            language_resolution: HashMap::new(),
        }
    }

    /// A map's text as files of rows, and its resource pack's language files.
    fn scan_map<O: Observer>(
        &self,
        root: &Path,
        observer: &O,
    ) -> Result<(ScanResult, ScanTimings), ControlledScanError> {
        let started = Instant::now();
        let source = MapSource {
            save: root,
            pack: self.map_pack.as_deref(),
        };
        let scan = world::scan(source, observer)?;
        let mut timings = ScanTimings {
            read: started.elapsed(),
            loose_files: scan.documents,
            ..ScanTimings::default()
        };
        let mut result = self.nothing_yet(root);
        let file = |input_path, handler, hash, read: (Option<Entries>, Option<String>, _)| {
            TranslationFile {
                input_path,
                file_type: "map",
                lang_type: LangType::Source,
                jar_name: None,
                category: "Map".to_owned(),
                handler,
                hash,
                entries: read.0,
                parse_error: read.1,
                manual_review: read.2,
            }
        };
        for (path, rows) in scan.rows {
            let mut hasher = xxhash_rust::xxh3::Xxh3::new();
            for (key, text) in &rows {
                hasher.update(key.as_bytes());
                hasher.update(&[0]);
                hasher.update(text.as_bytes());
                hasher.update(&[0]);
            }
            let read = (Some(rows), None, Vec::new());
            result
                .translation_files
                .push(file(path, Handler::World, hasher.digest(), read));
        }
        for (path, bytes) in scan.languages {
            observer.check()?;
            let mut read = self.parse_member::<O>(Handler::Language, &path, &bytes);
            if let Some(lines) = &mut read.0 {
                world::drop_games_lines(&path, &self.source_locale, lines, &vanilla::lang_file);
            }
            result
                .translation_files
                .push(file(path, Handler::Language, xxh3_64(&bytes), read));
        }
        result.scenes = scan.scenes;
        let mark = Instant::now();
        observer.begin(ScanPhase::Pair, Some(result.translation_files.len()));
        self.build_file_pairs(&mut result, &overrides::EnabledPacks::new(), observer)?;
        let mut info = scan.info;
        let chosen = info.pack.as_ref().is_some_and(|pack| pack.chosen);
        for pair in result.all_translation_pairs() {
            let path = pair.source_path.as_str();
            let own = result.paired_target(pair);
            for (key, text) in result.source_file(pair).entries.iter().flatten() {
                let own = own.and_then(|own| own.get(key)).map(String::as_str);
                if world::needs_copy(path, text, own, chosen) {
                    let list = world::list_of(path).to_owned();
                    *info.map_rows.entry(list).or_default() += 1;
                } else {
                    info.pack_rows += 1;
                }
            }
        }
        result.map = Some(info);
        timings.pairing = mark.elapsed();
        timings.total = started.elapsed();
        Ok((result, timings))
    }

    /// Everything to read, in result order: config, quest books, KubeJS,
    /// Patchouli, loose packs, zipped resource packs, the resources
    /// overlay, then mod jars.
    fn sources(
        &self,
        root: &Path,
        enabled_packs: &overrides::EnabledPacks,
        observer: &impl Observer,
    ) -> Result<Sources, ControlledScanError> {
        let below = |rel: &str, pattern| walk::files_below_with(root, rel, pattern, observer);
        let immediate = |rel: &str, pattern| walk::files_in_with(root, rel, pattern, observer);
        let mut sources = Vec::new();
        let (mut chosen, mut pictures) = (Vec::new(), Vec::new());
        let mut look = |files: &[String], own: bool| {
            if self.pictures {
                let with_more: HashSet<&str> = files
                    .iter()
                    .filter_map(|rel| rel.strip_suffix(".mcmeta"))
                    .collect();
                let alone = files.iter().filter(|rel| !with_more.contains(rel.as_str()));
                chosen.extend(alone.clone().filter_map(|rel| shown(rel, own)));
                pictures.extend(alone.filter(|rel| textures::is_picture(rel)).cloned());
            }
        };
        let loader_pack = |rel: &str| overrides::always_mounted(rel);
        let mounted = |pack: &str| enabled_packs.contains_key(pack) || loader_pack(pack);
        let config = below("config", NamePattern::AnyDotted)?;
        look(&config, true);
        let config = config.into_iter().filter(|path| {
            let lowered = path.to_lowercase();
            !(lowered.contains("ftbquests")
                || lowered.contains("the_vault/quest")
                || lowered.contains("the_vault\\quest"))
        });
        push_loose(&mut sources, config, "config", "Configuration", observer)?;
        let vault = below("config/the_vault/quest", NamePattern::EndsWith(".json"))?;
        push_loose(
            &mut sources,
            vault,
            "the_vault_quest",
            "The Vault Quests",
            observer,
        )?;
        for rel in below("config/ftbquests", NamePattern::AnyDotted)? {
            observer.check()?;
            if Handler::FtbQuests.can_handle(&rel) {
                sources.push(Source::Loose {
                    rel,
                    handler: Handler::FtbQuests,
                    file_type: "ftbquests",
                    category: "FTB Quests",
                });
            }
        }
        let kubejs = below("kubejs", NamePattern::AnyDotted)?;
        look(&kubejs, true);
        push_loose(&mut sources, kubejs, "kubejs", "KubeJS", observer)?;
        let books = below("patchouli_books", NamePattern::AnyDotted)?;
        push_loose(
            &mut sources,
            books,
            "patchouli",
            "Patchouli Books",
            observer,
        )?;
        for (name, kind) in [("data", "datapacks"), ("assets", "resourcepacks")] {
            push_loose(
                &mut sources,
                below(name, NamePattern::AnyDotted)?,
                kind,
                "Resource/Data Packs",
                observer,
            )?;
        }
        for (rel_root, file_type) in PACK_ROOTS {
            let files = below(rel_root, NamePattern::AnyDotted)?;
            if self.pictures && file_type == "resourcepacks" {
                let shown: Vec<String> = files
                    .iter()
                    .filter(|rel| {
                        let below = rel[rel_root.len() + 1..].find('/');
                        below.is_some_and(|at| mounted(&rel[..rel_root.len() + 1 + at]))
                    })
                    .cloned()
                    .collect();
                look(&shown, false);
            }
            push_loose(
                &mut sources,
                files,
                file_type,
                "Resource/Data Packs",
                observer,
            )?;
        }
        // Unpacked config-mounted files were already visited by the config walk.
        for (rel_root, file_type) in PACK_ROOTS.into_iter().chain([
            ("config/openloader/resources", "resourcepacks"),
            ("config/paxi/resourcepacks", "resourcepacks"),
            ("config/openloader/data", "datapacks"),
            ("config/paxi/datapacks", "datapacks"),
        ]) {
            for rel in immediate(rel_root, NamePattern::EndsWith(".zip"))? {
                observer.check()?;
                let pack = file_type == "resourcepacks";
                sources.push(Source::Archive {
                    shown: pack && mounted(&rel),
                    rel,
                    kind: if pack {
                        ArchiveKind::ResourcePack
                    } else {
                        ArchiveKind::DataPack
                    },
                });
            }
        }
        // A wrapper can store its options and selected packs under the
        // launcher directory. Do not walk its unselected folders.
        for (pack, &folder) in enabled_packs {
            observer.check()?;
            let already_scanned = pack
                .rsplit_once('/')
                .is_some_and(|(parent, _)| overrides::is_pack_root(parent));
            if folder && !already_scanned {
                let files = below(pack, NamePattern::AnyDotted)?;
                look(&files, false);
                push_loose(
                    &mut sources,
                    files,
                    "resourcepacks",
                    "Resource/Data Packs",
                    observer,
                )?;
            } else if !folder && (!already_scanned || !pack.ends_with(".zip")) {
                sources.push(Source::Archive {
                    rel: pack.clone(),
                    kind: ArchiveKind::ResourcePack,
                    shown: true,
                });
            }
        }
        let overlay = below("resources", NamePattern::AnyDotted)?;
        look(&overlay, true);
        push_loose(
            &mut sources,
            overlay,
            "resources",
            "Resources Overlay",
            observer,
        )?;
        for rel in immediate("mods", NamePattern::EndsWith(".jar"))? {
            observer.check()?;
            sources.push(Source::Archive {
                rel,
                kind: ArchiveKind::ModJar,
                shown: true,
            });
        }
        sources.extend(chosen);
        Ok(Sources {
            all: sources,
            pictures,
        })
    }

    fn read_source<O: Observer>(
        &self,
        root: &Path,
        source: &Source,
        cache: &ScanCache,
        observer: &O,
        overlay: Option<&archive::Overlay>,
    ) -> Result<Outcome, ControlledScanError> {
        match source {
            Source::Loose {
                rel,
                handler,
                file_type,
                category,
            } => {
                let read = match overlay.and_then(|overlay| overlay.read(rel)) {
                    Some(read) => read,
                    None => archive::confined_path(root, &root.join(rel)).and_then(std::fs::read),
                };
                let Ok(bytes) = read else {
                    return Ok(Outcome::default());
                };
                observer.check()?;
                let (entries, parse_error, manual_review) =
                    self.parse_member::<O>(*handler, rel, &bytes);
                let named = match self.pictures {
                    true => Named::by(&bytes),
                    false => Named::default(),
                };
                Ok(Outcome {
                    named,
                    files: vec![TranslationFile {
                        input_path: rel.clone(),
                        file_type,
                        lang_type: LangType::Source,
                        jar_name: None,
                        category: (*category).to_owned(),
                        handler: *handler,
                        hash: xxh3_64(&bytes),
                        entries,
                        parse_error,
                        manual_review,
                    }],
                    ..Outcome::default()
                })
            }
            Source::Texture { rel, .. } | Source::Font { rel } => {
                let read = match overlay.and_then(|overlay| overlay.read(rel)) {
                    Some(read) => read,
                    None => archive::confined_path(root, &root.join(rel)).and_then(std::fs::read),
                };
                let bytes = read.unwrap_or_default();
                let mut read = Outcome::default();
                match source {
                    Source::Texture { own, .. } => {
                        read.textures.extend(textures::look(rel, &bytes, *own));
                    }
                    _ => read.glyphs = textures::glyphs(&bytes),
                }
                Ok(read)
            }
            // A pack the app added (its own resource pack) was not there before.
            Source::Archive { rel, .. } if overlay.is_some_and(|overlay| overlay.absent(rel)) => {
                Ok(Outcome::default())
            }
            Source::Archive { rel, kind, shown } => {
                self.read_archive(root, rel, *kind, *shown, cache, observer)
            }
        }
    }

    fn parse_member<O: Observer>(
        &self,
        handler: Handler,
        name: &str,
        bytes: &[u8],
    ) -> (Option<Entries>, Option<String>, Vec<String>) {
        if O::PAIR_ONLY
            && handler == Handler::Language
            && let Some(range) = handlers::lang_filename_locale(name)
            && !name[range.clone()].eq_ignore_ascii_case(&self.source_locale)
            && !name[range].eq_ignore_ascii_case(&self.target_locale)
        {
            // Still keep its actual path and hash: detection of legacy
            // locale-shaped paths elsewhere depends on the inventory.
            return (None, None, Vec::new());
        }
        if O::PAIR_ONLY
            && handler == Handler::Guide
            && crate::structured::guide::locale_slot(name)
                .is_some_and(|(_, locale)| locale != self.source_locale)
        {
            // A page in another language, the target's included, is never work.
            return (None, None, Vec::new());
        }
        entries_for(handler, name, bytes)
    }

    /// The blacklisted id a jar answers to: its declared ids, or its asset
    /// namespaces when it declares none.
    fn blacklisted_id(&self, record: &ArchiveRecord) -> Option<String> {
        if self.mod_blacklist.is_empty() {
            return None;
        }
        record
            .ids()
            .iter()
            .find(|candidate| self.mod_blacklist.contains(&normalize_mod_id(candidate)))
            .cloned()
    }

    fn read_archive<O: Observer>(
        &self,
        root: &Path,
        rel: &str,
        kind: ArchiveKind,
        shown: bool,
        cache: &ScanCache,
        observer: &O,
    ) -> Result<Outcome, ControlledScanError> {
        let Ok(path) = archive::confined_path(root, &root.join(rel)) else {
            return Ok(Outcome::default());
        };
        let Some(stamp) = Stamp::of(&path) else {
            return Ok(Outcome::default());
        };
        let jar_name = handlers::file_name(rel).to_owned();
        let mut read = Outcome::default();
        let blacklisted = |record: &ArchiveRecord| match kind {
            ArchiveKind::ModJar => self.blacklisted_id(record),
            ArchiveKind::ResourcePack | ArchiveKind::DataPack => None,
        };

        // Launchers can replace an archive while preserving its size and
        // timestamp. Validate all bytes before approving paid work. On a
        // miss parse the same open file, not a subsequently replaced path.
        let checked = if O::PAIR_ONLY && cache.enabled() {
            let Ok(mut file) = std::fs::File::open(&path) else {
                return Ok(read);
            };
            let mut hasher = xxhash_rust::xxh3::Xxh3::new();
            let mut buf = [0u8; 65536];
            // A jar that opens but doesn't read is like one that doesn't open.
            loop {
                observer.check()?;
                let Ok(n) = file.read(&mut buf) else {
                    return Ok(read);
                };
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            if file.rewind().is_err() {
                return Ok(read);
            }
            Some((hasher.digest(), file))
        } else {
            None
        };
        let fingerprint = checked.as_ref().map(|(digest, _)| *digest);
        let cached = cache
            .get_with(rel, stamp, fingerprint, observer)?
            .filter(|record| record.members.is_some() || blacklisted(record).is_some());
        let wants_classes = |record: &ArchiveRecord| {
            self.hardcoded && kind == ArchiveKind::ModJar && blacklisted(record).is_none()
        };
        let lacks_verdict = |record: &ArchiveRecord| {
            let verdict = record.hardcoded.as_ref();
            wants_classes(record)
                && verdict.is_none_or(|verdict| verdict.locale != self.source_locale)
        };
        let lacks_pictures = |record: &ArchiveRecord| {
            self.pictures && shown && record.textures.is_none() && blacklisted(record).is_none()
        };
        let mut record = match cached {
            // A record from a scan that did not read classes, or read them
            // for another source language, gains a verdict now; one from a
            // scan that did not look at pictures gains those.
            Some(mut record) if lacks_verdict(&record) || lacks_pictures(&record) => {
                read.cached = true;
                let opened = match checked {
                    Some((_, file)) => Archive::new(std::io::BufReader::new(file)),
                    None => Archive::open(&path),
                };
                if let Ok(mut zip) = opened {
                    if lacks_verdict(&record) {
                        record.hardcoded =
                            Some(self.hardcoded_verdict(&mut zip, &record, &jar_name, observer)?);
                    }
                    if lacks_pictures(&record) {
                        record.textures = Some(pictures_in(&mut zip, observer)?);
                    }
                    observer.check()?;
                    cache.put_with(&record, fingerprint, observer)?;
                }
                record
            }
            Some(record) => {
                read.cached = true;
                record
            }
            None => {
                let opened = match checked {
                    Some((_, file)) => Archive::new(std::io::BufReader::new(file)),
                    None => Archive::open(&path),
                };
                let Ok(mut zip) = opened else {
                    return Ok(read);
                };
                let mut record = ArchiveRecord {
                    path: rel.to_owned(),
                    stamp,
                    mod_ids: Vec::new(),
                    mod_name: None,
                    namespaces: Vec::new(),
                    members: None,
                    hardcoded: None,
                    textures: None,
                };
                if kind == ArchiveKind::ModJar {
                    let mut names = Vec::new();
                    for (id, name) in declared_mods_with(&mut zip, observer)? {
                        record.mod_ids.push(id);
                        names.extend(name);
                    }
                    record.mod_name = names.into_iter().next();
                }
                let mut namespaces = BTreeSet::new();
                for index in 0..zip.member_count() {
                    observer.check()?;
                    if let Some(name) = zip.member_name(index)
                        && let Some(ns) = asset_namespace(&name)
                        && !namespaces.contains(ns)
                    {
                        namespaces.insert(ns.to_owned());
                    }
                }
                record.namespaces = namespaces.into_iter().collect();
                if blacklisted(&record).is_none() {
                    let mut claimed = Vec::new();
                    for index in 0..zip.member_count() {
                        observer.check()?;
                        let Some(name) = zip.member_name(index) else {
                            continue;
                        };
                        if name.ends_with('/') {
                            continue;
                        }
                        let wanted = match kind {
                            ArchiveKind::ModJar => should_read_from_jar(&name),
                            ArchiveKind::ResourcePack => should_read_from_pack(&name),
                            ArchiveKind::DataPack => {
                                should_read_from_pack(&name)
                                    && crate::structured::datapack::accepts(&name)
                            }
                        };
                        if !wanted {
                            continue;
                        }
                        let full = archive::member_path(rel, &name);
                        let Some(handler) = handlers::handler_for(&full) else {
                            continue;
                        };
                        if kind == ArchiveKind::ResourcePack && handler == Handler::Datapack {
                            continue;
                        }
                        let name = name.into_owned();
                        let Ok(bytes) = zip.read_index(index) else {
                            continue;
                        };
                        observer.check()?;
                        read.members_read += 1;
                        let (entries, parse_error, manual_review) =
                            self.parse_member::<O>(handler, &name, &bytes);
                        claimed.push(MemberRecord {
                            name,
                            hash: xxh3_64(&bytes),
                            entries,
                            parse_error,
                            manual_review,
                        });
                    }
                    record.members = Some(claimed);
                    if wants_classes(&record) {
                        record.hardcoded =
                            Some(self.hardcoded_verdict(&mut zip, &record, &jar_name, observer)?);
                    }
                    if lacks_pictures(&record) {
                        record.textures = Some(pictures_in(&mut zip, observer)?);
                    }
                }
                observer.check()?;
                cache.put_with(&record, fingerprint, observer)?;
                record
            }
        };
        if cache.enabled() {
            read.cache_key = Some(ScanCache::key(rel, stamp));
        }

        if let Some(mod_id) = blacklisted(&record) {
            read.excluded = Some(ExcludedMod { mod_id, jar_name });
            return Ok(read);
        }
        if self.pictures && shown {
            let textures = record.textures.take().into_iter().flatten();
            read.textures = textures
                .map(|texture| Texture {
                    path: archive::member_path(rel, &texture.path),
                    ..texture
                })
                .collect();
            read.namespaces = record.namespaces.clone();
        }
        if let Some(verdict) = record.hardcoded.take().filter(|verdict| {
            self.hardcoded
                && kind == ArchiveKind::ModJar
                && verdict.count > 0
                && verdict.locale == self.source_locale
        }) {
            read.hardcoded = Some(HardcodedMod {
                mod_id: primary_mod_id(&record, &jar_name),
                jar: rel.to_owned(),
                version: verdict.version,
                strings: verdict.strings,
                count: verdict.count,
            });
        }
        let has_files = record.members.as_ref().is_some_and(|m| !m.is_empty());
        if kind == ArchiveKind::ModJar && (has_files || !read.textures.is_empty()) {
            read.jar = Some(ModJar {
                path: rel.to_owned(),
                ids: record.ids().to_vec(),
                name: record.mod_name.take(),
            });
        }
        let (file_type, category, jar) = match kind {
            ArchiveKind::ModJar => ("mod", mod_category(&jar_name), Some(jar_name)),
            ArchiveKind::ResourcePack => ("resourcepacks", "Resource/Data Packs".to_owned(), None),
            ArchiveKind::DataPack => ("datapacks", "Resource/Data Packs".to_owned(), None),
        };
        for member in record.members.into_iter().flatten() {
            observer.check()?;
            let input_path = archive::member_path(rel, &member.name);
            let Some(handler) = handlers::handler_for(&input_path) else {
                continue;
            };
            read.files.push(TranslationFile {
                input_path,
                file_type,
                lang_type: LangType::Source,
                jar_name: jar.clone(),
                category: category.clone(),
                handler,
                hash: member.hash,
                entries: member.entries,
                parse_error: member.parse_error,
                manual_review: member.manual_review,
            });
        }
        Ok(read)
    }

    /// What `zip`'s classes hold; the version is read only for a jar that
    /// hardcodes something, since reports are made per mod version.
    fn hardcoded_verdict<R: Read + Seek, O: Observer>(
        &self,
        zip: &mut Archive<R>,
        record: &ArchiveRecord,
        jar_name: &str,
        observer: &O,
    ) -> Result<HardcodedVerdict, ControlledScanError> {
        let interrupted = || observer.check().is_err();
        let (strings, count) = jar::find_hardcoded(zip, &self.source_locale, &interrupted)
            .ok_or(ControlledScanError::Interrupted)?;
        let version = if count > 0 {
            jar::hardcoded::declared_version(zip, &primary_mod_id(record, jar_name))
        } else {
            None
        };
        Ok(HardcodedVerdict {
            strings,
            count,
            version,
            locale: self.source_locale.clone(),
        })
    }

    // The 1.12 reader prefers a parseable SNBT file and falls back to the
    // older binary sibling. A scan must not translate both or delete either.
    fn choose_ftb_siblings(
        files: &[TranslationFile],
        observer: &impl Observer,
    ) -> Result<HashSet<usize>, ControlledScanError> {
        let mut binaries = HashMap::new();
        for (index, file) in files.iter().enumerate() {
            observer.check()?;
            if file.handler == Handler::FtbQuests
                && let Some((stem, ext)) = file.input_path.rsplit_once('.')
                && ext.eq_ignore_ascii_case("nbt")
                && crate::structured::legacy_ftb_data(&file.input_path)
            {
                binaries.insert(stem, index);
            }
        }
        let mut ignored = HashSet::new();
        if !binaries.is_empty() {
            for (index, file) in files.iter().enumerate() {
                observer.check()?;
                if file.handler == Handler::FtbQuests
                    && let Some((stem, ext)) = file.input_path.rsplit_once('.')
                    && ext.eq_ignore_ascii_case("snbt")
                    && let Some(&old) = binaries.get(stem)
                {
                    ignored.insert(if file.entries.is_some() || files[old].entries.is_none() {
                        old
                    } else {
                        index
                    });
                }
            }
        }
        Ok(ignored)
    }

    /// Mark each file source or target and pair them by base path. Files
    /// in a third locale are neither.
    fn build_file_pairs(
        &self,
        result: &mut ScanResult,
        enabled_packs: &overrides::EnabledPacks,
        observer: &impl Observer,
    ) -> Result<(), ControlledScanError> {
        let mut detected = HashSet::new();
        for file in &result.translation_files {
            observer.check()?;
            // A guide's language folders say nothing about other files.
            if matches!(file.handler, Handler::Guide | Handler::World) {
                continue;
            }
            let lowered = file.input_path.replace('\\', "/").to_lowercase();
            for locale in detected_locales(&lowered) {
                if !detected.contains(locale) {
                    detected.insert(locale.to_owned());
                }
            }
        }
        detected.remove(&self.source_locale);
        detected.remove(&self.target_locale);

        // A page the guide already has in the target language stays as its
        // translator wrote it, so the source page is not work. A pack that is
        // not selected shows no page in the game.
        let translated_pages: HashSet<String> = result
            .translation_files
            .iter()
            .filter(|file| {
                file.handler == Handler::Guide
                    && overrides::mounted(&file.input_path, enabled_packs).is_some()
            })
            .filter_map(|file| crate::structured::guide::locale_slot(&file.input_path))
            .filter(|(_, locale)| *locale == self.target_locale)
            .map(|(base, _)| base)
            .collect();
        let mut source_files: IndexMap<String, usize> = IndexMap::new();
        let mut target_files: IndexMap<String, usize> = IndexMap::new();
        // Whole-file assets in the target language, by layer: a book page a
        // selected pack translates is the one the game opens.
        let mut translated_assets: HashMap<String, (usize, usize)> = HashMap::new();
        let ignored = Self::choose_ftb_siblings(&result.translation_files, observer)?;
        for (index, file) in result.translation_files.iter_mut().enumerate() {
            observer.check()?;
            observer.advance();
            if ignored.contains(&index) {
                continue;
            }
            if file.handler == Handler::Guide {
                if let Some((base, locale)) =
                    crate::structured::guide::locale_slot(&file.input_path)
                {
                    if locale == self.target_locale {
                        file.lang_type = LangType::Target;
                    } else if locale == self.source_locale && !translated_pages.contains(&base) {
                        source_files.insert(base, index);
                    }
                }
                continue;
            }
            let lowered = file.input_path.replace('\\', "/").to_lowercase();
            if matches!(
                file.handler,
                Handler::Datapack | Handler::Menu | Handler::World
            ) {
                // A resource named en_us is still a function/tip ID, not a language slot.
                // A loot table or structure without text stays in the inventory,
                // where it owns its ID, but isn't work.
                if file.entries.as_ref().is_some_and(Entries::is_empty)
                    && crate::structured::datapack::work_only_with_text(&file.input_path)
                {
                    continue;
                }
                source_files.insert(lowered, index);
                continue;
            }
            if let Some(range) = handlers::path_locale(&lowered) {
                let code = &lowered[range.clone()];
                let files = if code == self.source_locale {
                    file.lang_type = LangType::Source;
                    &mut source_files
                } else if code == self.target_locale {
                    file.lang_type = LangType::Target;
                    if file.handler != Handler::Language
                        && let Some((layer, asset)) =
                            overrides::mounted(&file.input_path, enabled_packs)
                    {
                        let top = translated_assets
                            .entry(base_path(asset))
                            .or_insert((layer, index));
                        if top.0 <= layer {
                            *top = (layer, index);
                        }
                    }
                    &mut target_files
                } else {
                    continue;
                };
                let base = if file.handler == Handler::Language
                    && let Some((mount, namespace, _, format)) =
                        overrides::asset_language(&file.input_path)
                {
                    // Fold the locale spelling, not the identity of its
                    // containing pack on a case-sensitive filesystem.
                    format!("{mount}/assets/{namespace}/lang/LOCALE.{format}")
                } else {
                    let mut base = lowered;
                    base.replace_range(range, "LOCALE");
                    base
                };
                files.insert(base, index);
                continue;
            }
            let chunks = locale_chunks(&lowered);
            if chunks
                .iter()
                .any(|&(start, end)| detected.contains(&lowered[start..end]))
            {
                continue;
            }
            let has = |locale: &str| {
                chunks
                    .iter()
                    .any(|&(start, end)| &lowered[start..end] == locale)
            };
            let is_target = has(&self.target_locale) && !has(&self.source_locale);
            let mut base = lowered;
            for (start, end) in chunks.into_iter().rev() {
                base.replace_range(start..end, "LOCALE");
            }
            if is_target {
                file.lang_type = LangType::Target;
                target_files.insert(base, index);
            } else {
                file.lang_type = LangType::Source;
                source_files.insert(base, index);
            }
        }
        result.total_source_files = source_files.len();
        result.total_target_files = target_files.len();

        for (base, &index) in &source_files {
            observer.check()?;
            let file = &result.translation_files[index];
            let (namespace, mod_id) = extract_namespace(file);
            let over = (file.handler != Handler::Language && !translated_assets.is_empty())
                .then(|| overrides::mounted(&file.input_path, enabled_packs))
                .flatten()
                .and_then(|(layer, asset)| {
                    let &(top, target) = translated_assets.get(&base_path(asset))?;
                    (top > layer).then_some(target)
                });
            let target_index = over.or_else(|| target_files.get(base).copied());
            let target_path =
                target_index.map(|target| result.translation_files[target].input_path.clone());
            let pair = LanguageFilePair {
                source_path: file.input_path.clone(),
                target_path,
                namespace,
                mod_id,
                source_index: index,
                target_index,
            };
            if pair.target_path.is_some() {
                result.total_paired += 1;
                result.paired_files.push(pair);
            } else {
                result.source_only_files.push(pair);
            }
        }
        for (base, &index) in &target_files {
            observer.check()?;
            if !source_files.contains_key(base) {
                let path = &result.translation_files[index].input_path;
                result.target_only_files.push(path.clone());
            }
        }
        Ok(())
    }
}

/// `(namespace, mod_id)` from the path's `assets/` (or overlay
/// `resources/`) segment, the jar name, or the file type.
fn extract_namespace(file: &TranslationFile) -> (String, String) {
    let namespace_in = |component: &str| {
        file.input_path
            .split('/')
            .skip_while(|&part| part != component)
            .nth(1)
    };
    let mod_name = match (&file.jar_name, file.file_type) {
        (Some(jar), "mod") => Some(clean_mod_name(jar)).filter(|name| !name.is_empty()),
        _ => None,
    };
    let language_namespace = if file.handler == Handler::Language {
        overrides::asset_language(&file.input_path).map(|(_, namespace, _, _)| namespace)
    } else {
        None
    };
    if let Some(namespace) = language_namespace.or_else(|| namespace_in("assets")) {
        return (
            namespace.to_owned(),
            mod_name.unwrap_or_else(|| namespace.to_owned()),
        );
    }
    if file.file_type == "resources"
        && let Some(namespace) = namespace_in("resources")
    {
        return (namespace.to_owned(), namespace.to_owned());
    }
    if let Some(name) = mod_name {
        return (name.clone(), name);
    }
    (file.file_type.to_owned(), file.file_type.to_owned())
}

/// Scan with these settings and no cache.
pub fn scan_modpack(
    modpack: &Path,
    source_locale: &str,
    target_locale: &str,
    mod_blacklist: &[String],
) -> Result<ScanResult, ScanError> {
    Scanner::new(source_locale, target_locale, mod_blacklist).scan(modpack)
}

#[cfg(test)]
mod tests;
