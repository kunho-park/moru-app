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

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use rayon::prelude::*;
use regex::Regex;
use xxhash_rust::xxh3::xxh3_64;

use crate::archive::{self, Archive};
use crate::handlers::{self, Handler};
use crate::parsers::{Entries, SUPPORTED_EXTENSIONS};
use crate::text;
use cache::{ArchiveRecord, MemberRecord, ScanCache, Stamp};
use walk::NamePattern;

/// The scan could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanError(pub String);

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScanError {}

/// Directory fragments a jar member must contain to be read.
const DIR_FILTER_WHITELIST: [&str; 6] = [
    "lang/",
    "assets/",
    "data/",
    "kubejs/",
    "config/",
    "patchouli_books/",
];

/// Jar directories that never hold text.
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

/// `(relative root, file_type)` for every place a pack can be installed.
pub const PACK_ROOTS: [(&str, &str); 6] = [
    ("resourcepacks", "resourcepacks"),
    ("openloader/resources", "resourcepacks"),
    ("paxi/resourcepacks", "resourcepacks"),
    ("datapacks", "datapacks"),
    ("openloader/data", "datapacks"),
    ("paxi/datapacks", "datapacks"),
];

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
    /// For language files that parse: the entries, with the strings an
    /// enabled resource pack replaces already replaced.
    pub entries: Option<Entries>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageFilePair {
    pub source_path: String,
    pub target_path: Option<String>,
    pub namespace: String,
    pub mod_id: String,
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
    pub excluded_mods: Vec<ExcludedMod>,
    pub source_overrides: Vec<SourceOverride>,
    pub total_source_files: usize,
    pub total_target_files: usize,
    pub total_paired: usize,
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
    /// Archives answered from the cache without being opened.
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
    let mut read = |name: &str| zip.read(name).ok().flatten();
    let mut ids = BTreeSet::new();
    if let Some(fabric) = read("fabric.mod.json").and_then(|b| parse_json(&b))
        && let Some(id) = fabric["id"].as_str()
    {
        ids.insert(id.to_owned());
    }
    if let Some(quilt) = read("quilt.mod.json").and_then(|b| parse_json(&b))
        && let Some(id) = quilt["quilt_loader"]["id"].as_str()
    {
        ids.insert(id.to_owned());
    }
    for entry in ["META-INF/mods.toml", "META-INF/neoforge.mods.toml"] {
        let Some(bytes) = read(entry) else {
            continue;
        };
        let data = text::decode(&bytes)
            .parse::<toml::Table>()
            .unwrap_or_default();
        if let Some(toml::Value::String(id)) = data.get("modId") {
            ids.insert(id.clone());
        }
        if let Some(toml::Value::Array(mods)) = data.get("mods") {
            for item in mods {
                if let toml::Value::Table(table) = item
                    && let Some(toml::Value::String(id)) = table.get("modId")
                {
                    ids.insert(id.clone());
                }
            }
        }
    }
    if let Some(serde_json::Value::Array(mods)) = read("mcmod.info").and_then(|b| parse_json(&b)) {
        for item in &mods {
            if let Some(id) = item["modid"].as_str() {
                ids.insert(id.to_owned());
            }
        }
    }
    ids.retain(|id| !id.trim().is_empty());
    ids
}

/// Top-level `assets/<namespace>` names.
pub fn asset_namespaces(names: &[String]) -> BTreeSet<String> {
    names
        .iter()
        .filter_map(|entry| {
            let unified = entry.replace('\\', "/");
            let parts: Vec<&str> = unified.split('/').collect();
            (parts.len() > 2 && parts[0] == "assets" && !parts[1].is_empty())
                .then(|| parts[1].to_owned())
        })
        .collect()
}

fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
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

/// Queue the loose files a handler claims.
fn push_loose(
    sources: &mut Vec<Source>,
    paths: Vec<String>,
    file_type: &'static str,
    category: &'static str,
) {
    for rel in paths {
        if let Some(handler) = handlers::handler_for(&rel) {
            sources.push(Source::Loose {
                rel,
                handler,
                file_type,
                category,
            });
        }
    }
}

/// Byte ranges of locale-shaped chunks: `xx_yy` not preceded by a letter
/// or digit and followed by `/`, `\`, `.` or the end.
fn locale_chunks(text: &str) -> Vec<(usize, usize)> {
    if let Some(range) = handlers::lang_filename_locale(text) {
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
    if let Some(range) = handlers::lang_filename_locale(path_lower) {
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
    if let Some(range) = handlers::lang_filename_locale(path_lower) {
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
    let lowered = entry.to_lowercase();
    if !SUPPORTED_EXTENSIONS.contains(&handlers::suffix(entry).as_str()) {
        return false;
    }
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
    },
}

/// What reading one source produced.
#[derive(Default)]
struct Outcome {
    files: Vec<TranslationFile>,
    excluded: Option<ExcludedMod>,
    /// The cache file the archive's record lives in.
    cache_key: Option<String>,
    cached: bool,
    members_read: usize,
}

fn entries_for(handler: Handler, name: &str, bytes: &[u8]) -> Option<Entries> {
    (handler == Handler::Language)
        .then(|| handlers::extract_language_text(name, &text::decode(bytes)).ok())
        .flatten()
}

/// The settings a scan runs with.
pub struct Scanner {
    source_locale: String,
    target_locale: String,
    mod_blacklist: BTreeSet<String>,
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
        }
    }

    pub fn scan(&self, modpack: &Path) -> Result<ScanResult, ScanError> {
        self.scan_with(modpack, &ScanOptions::default())
            .map(|(result, _)| result)
    }

    pub fn scan_with(
        &self,
        modpack: &Path,
        options: &ScanOptions,
    ) -> Result<(ScanResult, ScanTimings), ScanError> {
        let started = Instant::now();
        if !modpack.is_dir() {
            return Err(ScanError(format!(
                "modpack folder not found: {}",
                modpack.display()
            )));
        }
        let mut timings = ScanTimings::default();
        let mut result = ScanResult {
            modpack_path: modpack.to_string_lossy().into_owned(),
            source_locale: self.source_locale.clone(),
            target_locale: self.target_locale.clone(),
            paired_files: Vec::new(),
            source_only_files: Vec::new(),
            target_only_files: Vec::new(),
            translation_files: Vec::new(),
            excluded_mods: Vec::new(),
            source_overrides: Vec::new(),
            total_source_files: 0,
            total_target_files: 0,
            total_paired: 0,
        };

        let mark = Instant::now();
        let cache = match &options.cache_dir {
            Some(dir) => ScanCache::open(dir, modpack)
                .map_err(|error| ScanError(format!("opening the scan cache: {error}")))?,
            None => ScanCache::disabled(),
        };
        timings.cache_load = mark.elapsed();

        let mark = Instant::now();
        let sources = Self::sources(modpack);
        timings.walk = mark.elapsed();

        let mark = Instant::now();
        let reads: Vec<Outcome> = sources
            .par_iter()
            .map(|source| self.read_source(modpack, source, &cache))
            .collect();
        timings.read = mark.elapsed();

        let mut keep = HashSet::new();
        for (source, read) in sources.iter().zip(reads) {
            match source {
                Source::Loose { .. } => timings.loose_files += read.files.len(),
                Source::Archive { .. } => timings.archives += 1,
            }
            timings.archives_cached += usize::from(read.cached);
            timings.members_read += read.members_read;
            result.translation_files.extend(read.files);
            result.excluded_mods.extend(read.excluded);
            keep.extend(read.cache_key);
        }

        let mark = Instant::now();
        self.apply_source_overrides(modpack, &mut result);
        timings.overrides = mark.elapsed();

        let mark = Instant::now();
        self.build_file_pairs(&mut result);
        timings.pairing = mark.elapsed();

        let mark = Instant::now();
        cache
            .prune(&keep)
            .map_err(|error| ScanError(format!("tidying the scan cache: {error}")))?;
        timings.cache_save = mark.elapsed();
        timings.total = started.elapsed();
        Ok((result, timings))
    }

    /// Everything to read, in result order: config, quest books, KubeJS,
    /// Patchouli, loose packs, zipped resource packs, the resources
    /// overlay, then mod jars.
    fn sources(root: &Path) -> Vec<Source> {
        let mut sources = Vec::new();
        let config: Vec<String> = walk::files_below(root, "config", NamePattern::AnyDotted)
            .into_iter()
            .filter(|path| {
                let lowered = path.to_lowercase();
                !(lowered.contains("ftbquests")
                    || lowered.contains("the_vault/quest")
                    || lowered.contains("the_vault\\quest"))
            })
            .collect();
        push_loose(&mut sources, config, "config", "Configuration");
        let vault = walk::files_below(
            root,
            "config/the_vault/quest",
            NamePattern::EndsWith(".json"),
        );
        push_loose(&mut sources, vault, "the_vault_quest", "The Vault Quests");
        let quests = walk::files_below(root, "config/ftbquests", NamePattern::AnyDotted)
            .into_iter()
            .filter(|path| matches!(handlers::suffix(path).as_str(), ".snbt" | ".nbt" | ".json5"))
            .collect();
        push_loose(&mut sources, quests, "ftbquests", "FTB Quests");
        let kubejs = walk::files_below(root, "kubejs", NamePattern::AnyDotted);
        push_loose(&mut sources, kubejs, "kubejs", "KubeJS");
        let books = walk::files_below(root, "patchouli_books", NamePattern::AnyDotted);
        push_loose(&mut sources, books, "patchouli", "Patchouli Books");
        for (rel_root, file_type) in PACK_ROOTS {
            let files = walk::files_below(root, rel_root, NamePattern::AnyDotted);
            push_loose(&mut sources, files, file_type, "Resource/Data Packs");
        }
        for (rel_root, file_type) in PACK_ROOTS {
            if file_type != "resourcepacks" {
                continue;
            }
            for rel in walk::files_in(root, rel_root, NamePattern::EndsWith(".zip")) {
                sources.push(Source::Archive {
                    rel,
                    kind: ArchiveKind::ResourcePack,
                });
            }
        }
        let overlay = walk::files_below(root, "resources", NamePattern::AnyDotted);
        push_loose(&mut sources, overlay, "resources", "Resources Overlay");
        for rel in walk::files_in(root, "mods", NamePattern::EndsWith(".jar")) {
            sources.push(Source::Archive {
                rel,
                kind: ArchiveKind::ModJar,
            });
        }
        sources
    }

    fn read_source(&self, root: &Path, source: &Source, cache: &ScanCache) -> Outcome {
        match source {
            Source::Loose {
                rel,
                handler,
                file_type,
                category,
            } => {
                let Ok(bytes) = std::fs::read(root.join(rel)) else {
                    return Outcome::default();
                };
                Outcome {
                    files: vec![TranslationFile {
                        input_path: rel.clone(),
                        file_type,
                        lang_type: LangType::Source,
                        jar_name: None,
                        category: (*category).to_owned(),
                        handler: *handler,
                        hash: xxh3_64(&bytes),
                        entries: entries_for(*handler, rel, &bytes),
                    }],
                    ..Outcome::default()
                }
            }
            Source::Archive { rel, kind } => self.read_archive(root, rel, *kind, cache),
        }
    }

    /// The blacklisted id a jar answers to: its declared ids, or its asset
    /// namespaces when it declares none.
    fn blacklisted_id(&self, record: &ArchiveRecord) -> Option<String> {
        if self.mod_blacklist.is_empty() {
            return None;
        }
        let candidates = if record.mod_ids.is_empty() {
            &record.namespaces
        } else {
            &record.mod_ids
        };
        candidates
            .iter()
            .find(|candidate| self.mod_blacklist.contains(&normalize_mod_id(candidate)))
            .cloned()
    }

    fn read_archive(
        &self,
        root: &Path,
        rel: &str,
        kind: ArchiveKind,
        cache: &ScanCache,
    ) -> Outcome {
        let path = root.join(rel);
        let Some(stamp) = Stamp::of(&path) else {
            return Outcome::default();
        };
        let jar_name = handlers::file_name(rel).to_owned();
        let mut read = Outcome::default();
        let blacklisted = |record: &ArchiveRecord| match kind {
            ArchiveKind::ModJar => self.blacklisted_id(record),
            ArchiveKind::ResourcePack => None,
        };

        let cached = cache
            .get(rel, stamp)
            .filter(|record| record.members.is_some() || blacklisted(record).is_some());
        let record = match cached {
            Some(record) => {
                read.cached = true;
                record
            }
            None => {
                let Ok(mut zip) = Archive::open(&path) else {
                    return read;
                };
                let members = zip.members();
                let names: Vec<String> = members.iter().map(|m| m.name.clone()).collect();
                let mut record = ArchiveRecord {
                    path: rel.to_owned(),
                    stamp,
                    mod_ids: Vec::new(),
                    namespaces: Vec::new(),
                    members: None,
                };
                if kind == ArchiveKind::ModJar {
                    record.mod_ids = declared_mod_ids(&mut zip).into_iter().collect();
                    record.namespaces = asset_namespaces(&names).into_iter().collect();
                }
                if blacklisted(&record).is_none() {
                    let mut claimed = Vec::new();
                    for member in members.iter().filter(|m| !m.is_dir) {
                        let wanted = match kind {
                            ArchiveKind::ModJar => should_read_from_jar(&member.name),
                            ArchiveKind::ResourcePack => should_read_from_pack(&member.name),
                        };
                        let full = archive::member_path(rel, &member.name);
                        let Some(handler) = wanted.then(|| handlers::handler_for(&full)).flatten()
                        else {
                            continue;
                        };
                        let Ok(bytes) = zip.read_index(member.index) else {
                            continue;
                        };
                        read.members_read += 1;
                        claimed.push(MemberRecord {
                            name: member.name.clone(),
                            hash: xxh3_64(&bytes),
                            entries: entries_for(handler, &member.name, &bytes),
                        });
                    }
                    record.members = Some(claimed);
                }
                cache.put(&record);
                record
            }
        };
        read.cache_key = Some(ScanCache::key(rel, stamp));

        if let Some(mod_id) = blacklisted(&record) {
            read.excluded = Some(ExcludedMod { mod_id, jar_name });
            return read;
        }
        let (file_type, category, jar) = match kind {
            ArchiveKind::ModJar => ("mod", mod_category(&jar_name), Some(jar_name)),
            ArchiveKind::ResourcePack => ("resourcepacks", "Resource/Data Packs".to_owned(), None),
        };
        for member in record.members.into_iter().flatten() {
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
            });
        }
        read
    }

    /// `<ns>` of an `assets/<ns>/lang/<source locale>.*` file.
    fn lang_namespace(&self, path: &str) -> Option<String> {
        let parts: Vec<&str> = path.split('/').collect();
        let n = parts.len();
        if n < 4 || parts[n - 2] != "lang" {
            return None;
        }
        if stem(parts[n - 1]).to_lowercase() != self.source_locale {
            return None;
        }
        (parts[n - 4] == "assets").then(|| parts[n - 3].to_owned())
    }

    /// Strings from the packs `options.txt` enables replace the values of
    /// the mods' own lang files.
    fn apply_source_overrides(&self, root: &Path, result: &mut ScanResult) {
        let (overrides, packs) = overrides::collect_overrides(root, &self.source_locale);
        if overrides.is_empty() {
            return;
        }
        let mut applied: IndexMap<String, usize> = IndexMap::new();
        for file in &mut result.translation_files {
            if file.file_type != "mod" {
                continue;
            }
            let Some(namespace_overrides) = self
                .lang_namespace(&file.input_path)
                .and_then(|ns| overrides.get(&ns))
            else {
                continue;
            };
            let Some(entries) = &mut file.entries else {
                continue;
            };
            for (pack, count) in overrides::apply_overrides(entries, namespace_overrides) {
                *applied.entry(pack).or_default() += count;
            }
        }
        result.source_overrides = packs
            .into_iter()
            .filter_map(|pack| {
                let keys = applied.get(&pack).copied().unwrap_or(0);
                (keys > 0).then_some(SourceOverride { pack, keys })
            })
            .collect();
    }

    /// Mark each file source or target and pair them by base path. Files
    /// in a third locale are neither.
    fn build_file_pairs(&self, result: &mut ScanResult) {
        let mut detected: BTreeSet<String> = BTreeSet::new();
        for file in &result.translation_files {
            let lowered = file.input_path.replace('\\', "/").to_lowercase();
            detected.extend(detected_locales(&lowered).into_iter().map(str::to_owned));
        }
        detected.remove(&self.source_locale);
        detected.remove(&self.target_locale);

        let mut source_files: IndexMap<String, usize> = IndexMap::new();
        let mut target_files: IndexMap<String, usize> = IndexMap::new();
        for (index, file) in result.translation_files.iter_mut().enumerate() {
            let lowered = file.input_path.replace('\\', "/").to_lowercase();
            if let Some(range) = handlers::lang_filename_locale(&lowered) {
                let code = &lowered[range.clone()];
                let files = if code == self.source_locale {
                    file.lang_type = LangType::Source;
                    &mut source_files
                } else if code == self.target_locale {
                    file.lang_type = LangType::Target;
                    &mut target_files
                } else {
                    continue;
                };
                let mut base = lowered;
                base.replace_range(range, "LOCALE");
                files.insert(base, index);
                continue;
            }
            if detected
                .iter()
                .any(|locale| path_has_locale(&lowered, locale))
            {
                continue;
            }
            let base = base_path(&file.input_path);
            if path_has_locale(&lowered, &self.target_locale)
                && !path_has_locale(&lowered, &self.source_locale)
            {
                file.lang_type = LangType::Target;
                target_files.insert(base, index);
            } else {
                file.lang_type = LangType::Source;
                source_files.insert(base, index);
            }
        }
        result.total_source_files = source_files.len();
        result.total_target_files = target_files.len();

        let mut matched: IndexSet<&String> = IndexSet::new();
        for (base, &index) in &source_files {
            let file = &result.translation_files[index];
            let (namespace, mod_id) = extract_namespace(file);
            let target_path = target_files.get(base).map(|&target| {
                matched.insert(base);
                result.translation_files[target].input_path.clone()
            });
            let pair = LanguageFilePair {
                source_path: file.input_path.clone(),
                target_path,
                namespace,
                mod_id,
            };
            if pair.target_path.is_some() {
                result.total_paired += 1;
                result.paired_files.push(pair);
            } else {
                result.source_only_files.push(pair);
            }
        }
        for (base, &index) in &target_files {
            if !matched.contains(base) {
                let path = &result.translation_files[index].input_path;
                result.target_only_files.push(path.clone());
            }
        }
    }
}

/// `(namespace, mod_id)` from the path's `assets/` (or overlay
/// `resources/`) segment, the jar name, or the file type.
fn extract_namespace(file: &TranslationFile) -> (String, String) {
    let parts: Vec<&str> = file.input_path.split('/').collect();
    let mod_name = match (&file.jar_name, file.file_type) {
        (Some(jar), "mod") => Some(clean_mod_name(jar)).filter(|name| !name.is_empty()),
        _ => None,
    };
    if let Some(index) = parts.iter().position(|&part| part == "assets")
        && let Some(&namespace) = parts.get(index + 1)
    {
        return (
            namespace.to_owned(),
            mod_name.unwrap_or_else(|| namespace.to_owned()),
        );
    }
    if file.file_type == "resources"
        && let Some(index) = parts.iter().position(|&part| part == "resources")
        && let Some(&namespace) = parts.get(index + 1)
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
