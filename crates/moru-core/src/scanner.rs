//! `scanner/modpack_scanner.py`: find every translatable file in a
//! modpack — loose folders, mod jars, resource/data pack roots — and pair
//! source-locale files with their target-locale counterparts.
//!
//! Classification covers every v1 handler so the file counts match; the
//! scan extracts jar members and resource-pack zips into `.mct_cache/`
//! exactly as v1 does. Not ported: the hardcoded-string report
//! (`class_strings.py`, which v1 also caches under `.mct_cache/hardcoded/`).

pub mod extract;
pub mod glob;
pub mod overrides;

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;

use crate::handlers::{self, Handler};
use crate::parsers::SUPPORTED_EXTENSIONS;
use crate::pyjson::{self, Json};
use crate::pypath;
use crate::pyre;
use crate::pytext;
use crate::zipfile::{ZipError, ZipFile};
use glob::NamePattern;

/// The scan stopped with an exception v1 does not catch either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanError(pub String);

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScanError {}

/// Directory fragments a jar member must contain to be extracted.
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

const MAX_SCAN_FILES: usize = 1_000_000;

/// Whether a file is a source, target or undecided translation file.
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

/// `TranslationFile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationFile {
    pub input_path: String,
    pub file_type: &'static str,
    pub lang_type: LangType,
    pub jar_name: Option<String>,
    pub category: String,
    /// The handler that claimed the file.
    pub handler: Handler,
}

/// `LanguageFilePair`.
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

/// `ScanResult`.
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
    fn empty(modpack_path: &str, source_locale: &str, target_locale: &str) -> Self {
        ScanResult {
            modpack_path: modpack_path.to_owned(),
            source_locale: source_locale.to_owned(),
            target_locale: target_locale.to_owned(),
            paired_files: Vec::new(),
            source_only_files: Vec::new(),
            target_only_files: Vec::new(),
            translation_files: Vec::new(),
            excluded_mods: Vec::new(),
            source_overrides: Vec::new(),
            total_source_files: 0,
            total_target_files: 0,
            total_paired: 0,
        }
    }

    /// `all_translation_pairs`: paired first, then source-only.
    pub fn all_translation_pairs(&self) -> impl Iterator<Item = &LanguageFilePair> {
        self.paired_files.iter().chain(&self.source_only_files)
    }
}

/// `normalize_mod_id`: lowercase, alphanumerics only.
pub fn normalize_mod_id(text: &str) -> String {
    pytext::lower(pyre::strip(text))
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

fn json_entry(zip: &ZipFile, name: &str) -> Result<Option<Json>, ScanError> {
    match zip.read(name) {
        Ok(bytes) => Ok(pyjson::loads(&pytext::decode_sig_replace(&bytes)).ok()),
        Err(ZipError::Key(_) | ZipError::Io(_) | ZipError::Value(_) | ZipError::BadZip(_)) => {
            Ok(None)
        }
        Err(error) => Err(ScanError(error.to_string())),
    }
}

fn toml_entry(zip: &ZipFile, name: &str) -> Result<toml::Table, ScanError> {
    match zip.read(name) {
        Ok(bytes) => Ok(pytext::decode_sig_replace(&bytes)
            .parse::<toml::Table>()
            .unwrap_or_default()),
        Err(ZipError::Key(_) | ZipError::Io(_) | ZipError::Value(_) | ZipError::BadZip(_)) => {
            Ok(toml::Table::new())
        }
        Err(error) => Err(ScanError(error.to_string())),
    }
}

fn json_str<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    match value {
        Json::Object(map) => match map.get(key) {
            Some(Json::Str(text)) => Some(text),
            _ => None,
        },
        _ => None,
    }
}

/// `declared_mod_ids`: the ids a jar declares in fabric.mod.json,
/// quilt.mod.json, (neoforge.)mods.toml or mcmod.info.
pub fn declared_mod_ids(zip: &ZipFile) -> Result<BTreeSet<String>, ScanError> {
    let names: IndexSet<&str> = zip.namelist().collect();
    let mut ids = BTreeSet::new();
    if names.contains("fabric.mod.json")
        && let Some(fabric) = json_entry(zip, "fabric.mod.json")?
        && let Some(id) = json_str(&fabric, "id")
    {
        ids.insert(id.to_owned());
    }
    if names.contains("quilt.mod.json")
        && let Some(Json::Object(quilt)) = json_entry(zip, "quilt.mod.json")?
        && let Some(loader) = quilt.get("quilt_loader")
        && let Some(id) = json_str(loader, "id")
    {
        ids.insert(id.to_owned());
    }
    for entry in ["META-INF/mods.toml", "META-INF/neoforge.mods.toml"] {
        if !names.contains(entry) {
            continue;
        }
        let data = toml_entry(zip, entry)?;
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
    if names.contains("mcmod.info")
        && let Some(Json::Array(mods)) = json_entry(zip, "mcmod.info")?
    {
        for item in &mods {
            if let Some(id) = json_str(item, "modid") {
                ids.insert(id.to_owned());
            }
        }
    }
    ids.retain(|id| !pyre::strip(id).is_empty());
    Ok(ids)
}

/// `asset_namespaces`: top-level `assets/<namespace>` names.
pub fn asset_namespaces(zip: &ZipFile) -> BTreeSet<String> {
    zip.namelist()
        .filter_map(|entry| {
            let unified = entry.replace('\\', "/");
            let parts: Vec<&str> = unified.split('/').collect();
            (parts.len() > 2 && parts[0] == "assets" && !parts[1].is_empty())
                .then(|| parts[1].to_owned())
        })
        .collect()
}

/// `_clean_mod_name`: `re.sub(r"[-_](?:forge|fabric|quilt|neoforge|mc|v?\d).*", "", stem, flags=re.I)`.
///
/// The letters are spelled out with Python's IGNORECASE equivalents:
/// `i` also matches `İ` and `ı`.
static CLEAN_MOD_NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    let words = ["forge", "fabric", "quilt", "neoforge", "mc"]
        .map(|word| {
            word.chars()
                .map(|c| match c {
                    'i' => "[iIİı]".to_owned(),
                    c => format!("[{c}{}]", c.to_ascii_uppercase()),
                })
                .collect::<String>()
        })
        .join("|");
    Regex::new(&format!("[-_](?:{words}|[vV]?{}).*", pyre::digit_class()))
        .expect("mod name pattern compiles")
});

pub fn clean_mod_name(jar_name: &str) -> String {
    CLEAN_MOD_NAME_RE
        .replace_all(&pypath::stem(jar_name), "")
        .into_owned()
}

/// `"Mod: " + Path(jar).stem.split("-")[0].replace("_", " ").title()`.
pub fn mod_category(jar_name: &str) -> String {
    let stem = pypath::stem(jar_name);
    let head = stem.split('-').next().unwrap_or("");
    format!("Mod: {}", pytext::title(&head.replace('_', " ")))
}

/// Python `$` without MULTILINE, after a match ending at `end`.
fn dollar(text: &str, end: usize) -> bool {
    end == text.len() || (end + 1 == text.len() && text.as_bytes()[end] == b'\n')
}

fn locale_at(bytes: &[u8], at: usize) -> bool {
    at + 5 <= bytes.len()
        && bytes[at].is_ascii_lowercase()
        && bytes[at + 1].is_ascii_lowercase()
        && bytes[at + 2] == b'_'
        && bytes[at + 3].is_ascii_lowercase()
        && bytes[at + 4].is_ascii_lowercase()
}

/// `LOCALE_CHUNK_RE.finditer`: `(?<![a-z0-9])[a-z]{2}_[a-z]{2}(?=[/\\.]|$)`
/// as byte ranges.
fn locale_chunks(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at + 5 <= bytes.len() {
        let boundary =
            at == 0 || !(bytes[at - 1].is_ascii_lowercase() || bytes[at - 1].is_ascii_digit());
        let end = at + 5;
        if boundary
            && locale_at(bytes, at)
            && (matches!(bytes.get(end), Some(b'/' | b'\\' | b'.')) || dollar(text, end))
        {
            found.push((at, end));
            at = end;
        } else {
            at += 1;
        }
    }
    found
}

/// `ModpackScanner._path_has_locale`.
pub fn path_has_locale(path_lower: &str, locale: &str) -> bool {
    locale_chunks(path_lower)
        .into_iter()
        .any(|(start, end)| &path_lower[start..end] == locale)
}

/// `ModpackScanner._get_base_path`: lowercased, `/`-separated, locale
/// chunks replaced by `LOCALE`.
pub fn base_path(file_path: &str) -> String {
    let normalized = pytext::lower(&file_path.replace('\\', "/"));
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

/// `locale_pattern.findall`: `[/\\]([a-z]{2}_[a-z]{2})(?:[/\\.]|$)`, the
/// separator after a locale consumed.
fn detected_locales(path_lower: &str) -> Vec<&str> {
    let bytes = path_lower.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if matches!(bytes[at], b'/' | b'\\') && locale_at(bytes, at + 1) {
            let end = at + 6;
            if matches!(bytes.get(end), Some(b'/' | b'\\' | b'.')) {
                found.push(&path_lower[at + 1..end]);
                at = end + 1;
                continue;
            }
            if dollar(path_lower, end) {
                found.push(&path_lower[at + 1..end]);
                at = end;
                continue;
            }
        }
        at += 1;
    }
    found
}

/// `ModpackScanner` with its settings.
pub struct Scanner {
    source_locale: String,
    target_locale: String,
    mod_blacklist: BTreeSet<String>,
}

impl Scanner {
    pub fn new(source_locale: &str, target_locale: &str, mod_blacklist: &[String]) -> Self {
        Scanner {
            source_locale: pytext::lower(source_locale),
            target_locale: pytext::lower(target_locale),
            mod_blacklist: mod_blacklist
                .iter()
                .filter(|entry| !pyre::strip(entry).is_empty())
                .map(|entry| normalize_mod_id(entry))
                .collect(),
        }
    }

    /// `ModpackScanner.scan`. `modpack_path` is used as given, the way
    /// `Path(modpack_path)` renders it.
    pub fn scan(&self, modpack_path: &str) -> Result<ScanResult, ScanError> {
        let root = pypath::normalize(modpack_path);
        if !Path::new(&root).exists() {
            return Ok(ScanResult::empty(&root, "en_us", "ko_kr"));
        }
        let mut result = ScanResult::empty(&root, &self.source_locale, &self.target_locale);
        self.extract_resource_pack_zips(&root)?;
        self.load_config_files(&root, &mut result);
        self.load_folder(
            &pypath::join(&root, "config/the_vault/quest"),
            NamePattern::EndsWith(".json"),
            "the_vault_quest",
            "The Vault Quests",
            true,
            &mut result,
        );
        self.load_ftbquests_files(&root, &mut result);
        self.load_folder(
            &pypath::join(&root, "kubejs"),
            NamePattern::AnyDotted,
            "kubejs",
            "KubeJS",
            false,
            &mut result,
        );
        self.load_folder(
            &pypath::join(&root, "patchouli_books"),
            NamePattern::AnyDotted,
            "patchouli",
            "Patchouli Books",
            false,
            &mut result,
        );
        self.load_resourcepack_files(&root, &mut result);
        self.load_folder(
            &pypath::join(&root, "resources"),
            NamePattern::AnyDotted,
            "resources",
            "Resources Overlay",
            true,
            &mut result,
        );
        self.load_mod_files(&root, &mut result)?;
        self.apply_source_overrides(&root, &mut result)?;
        self.build_file_pairs(&mut result);
        Ok(result)
    }

    fn push(
        result: &mut ScanResult,
        path: String,
        file_type: &'static str,
        category: String,
        jar_name: Option<String>,
    ) -> bool {
        let Some(handler) = handlers::handler_for(&path) else {
            return false;
        };
        result.translation_files.push(TranslationFile {
            input_path: path,
            file_type,
            lang_type: LangType::Source,
            jar_name,
            category,
            handler,
        });
        true
    }

    /// `_extract_resource_pack_zips`: unpack each resource-pack root's
    /// zips into `.mct_cache/resourcepacks/<root-slug>/<zip name>/`, once.
    fn extract_resource_pack_zips(&self, root: &str) -> Result<(), ScanError> {
        let cache_root = pypath::join(root, ".mct_cache/resourcepacks");
        for (rel_root, file_type) in PACK_ROOTS {
            if file_type != "resourcepacks" {
                continue;
            }
            let slug = rel_root.replace('/', "_");
            for zip_path in
                glob::glob_in_dir(&pypath::join(root, rel_root), NamePattern::EndsWith(".zip"))
            {
                let extract_dir = pypath::join(
                    &pypath::join(&cache_root, &slug),
                    pypath::basename(&zip_path),
                );
                if Path::new(&extract_dir).exists() {
                    continue;
                }
                match extract::unpack_resource_pack(&zip_path, &extract_dir) {
                    Ok(()) | Err(ZipError::BadZip(_) | ZipError::Io(_)) => {}
                    Err(error) => return Err(ScanError(error.to_string())),
                }
            }
        }
        Ok(())
    }

    fn full(result: &ScanResult) -> bool {
        result.translation_files.len() >= MAX_SCAN_FILES
    }

    /// `_load_config_files`: `config/**/*.*` minus FTB Quests and The Vault
    /// quests, which have their own passes.
    fn load_config_files(&self, root: &str, result: &mut ScanResult) {
        for path in glob::glob_recursive(&pypath::join(root, "config"), NamePattern::AnyDotted) {
            if Self::full(result) {
                break;
            }
            let lowered = pytext::lower(&path);
            if lowered.contains("ftbquests")
                || lowered.contains("the_vault/quest")
                || lowered.contains("the_vault\\quest")
            {
                continue;
            }
            Self::push(result, path, "config", "Configuration".to_owned(), None);
        }
    }

    /// The single-root passes: `<dir>/**/<pattern>` with one file type.
    fn load_folder(
        &self,
        dir: &str,
        pattern: NamePattern,
        file_type: &'static str,
        category: &str,
        require_dir: bool,
        result: &mut ScanResult,
    ) {
        if require_dir && !Path::new(dir).is_dir() {
            return;
        }
        for path in glob::glob_recursive(dir, pattern) {
            if Self::full(result) {
                break;
            }
            Self::push(result, path, file_type, category.to_owned(), None);
        }
    }

    /// `_load_ftbquests_files`: quest-book formats under `config/ftbquests`.
    fn load_ftbquests_files(&self, root: &str, result: &mut ScanResult) {
        let dir = pypath::join(root, "config/ftbquests");
        if !Path::new(&dir).is_dir() {
            return;
        }
        for path in glob::glob_recursive(&dir, NamePattern::AnyDotted) {
            if Self::full(result) {
                break;
            }
            let ext = pytext::lower(pypath::splitext_ext(&path));
            if matches!(ext.as_str(), ".snbt" | ".nbt" | ".json5") {
                Self::push(result, path, "ftbquests", "FTB Quests".to_owned(), None);
            }
        }
    }

    /// `_load_resourcepack_files`: loose packs in every pack root, then the
    /// extracted zips under `.mct_cache`.
    fn load_resourcepack_files(&self, root: &str, result: &mut ScanResult) {
        let mut targets: Vec<(&'static str, String)> = PACK_ROOTS
            .iter()
            .map(|&(rel_root, file_type)| (file_type, pypath::join(root, rel_root)))
            .collect();
        for file_type in ["resourcepacks", "datapacks"] {
            targets.push((
                file_type,
                pypath::join(&pypath::join(root, ".mct_cache"), file_type),
            ));
        }
        for (file_type, dir) in targets {
            for path in glob::glob_recursive(&dir, NamePattern::AnyDotted) {
                if Self::full(result) {
                    break;
                }
                Self::push(
                    result,
                    path,
                    file_type,
                    "Resource/Data Packs".to_owned(),
                    None,
                );
            }
        }
    }

    /// `_load_mod_files`: every `mods/*.jar`. A jar that is not a zip or
    /// cannot be read is skipped; a `ValueError` ends the jar pass, as
    /// v1's outer handler does.
    fn load_mod_files(&self, root: &str, result: &mut ScanResult) -> Result<(), ScanError> {
        for jar_path in
            glob::glob_in_dir(&pypath::join(root, "mods"), NamePattern::EndsWith(".jar"))
        {
            match self.extract_from_jar(root, &jar_path, result) {
                Ok(()) | Err(ZipError::BadZip(_) | ZipError::Io(_)) => {}
                Err(ZipError::Value(_) | ZipError::Key(_)) => break,
                Err(ZipError::Fatal(message)) => return Err(ScanError(message)),
            }
        }
        Ok(())
    }

    fn blacklisted_id(&self, zip: &ZipFile) -> Result<Option<String>, ZipError> {
        if self.mod_blacklist.is_empty() {
            return Ok(None);
        }
        let declared = declared_mod_ids(zip).map_err(|error| ZipError::Fatal(error.0))?;
        let candidates = if declared.is_empty() {
            asset_namespaces(zip)
        } else {
            declared
        };
        Ok(candidates
            .into_iter()
            .find(|candidate| self.mod_blacklist.contains(&normalize_mod_id(candidate))))
    }

    /// `_should_extract_from_jar`.
    fn should_extract_from_jar(entry: &str) -> bool {
        let lowered = pytext::lower(entry);
        let ext = pytext::lower(pypath::splitext_ext(entry));
        if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
            return false;
        }
        if EXCLUDED_JAR_DIRS.iter().any(|dir| lowered.contains(dir)) {
            return false;
        }
        DIR_FILTER_WHITELIST.iter().any(|dir| lowered.contains(dir))
    }

    /// `_extract_from_jar_sync`: blacklist check, then extract every
    /// candidate member into `.mct_cache/extracted/<jar>/` and keep the
    /// ones a handler claims. Duplicate member names are extracted (from
    /// the last record) and recorded once per occurrence, as v1 does.
    fn extract_from_jar(
        &self,
        root: &str,
        jar_path: &str,
        result: &mut ScanResult,
    ) -> Result<(), ZipError> {
        let jar_name = pypath::basename(jar_path).to_owned();
        let category = mod_category(&jar_name);
        let zip = ZipFile::open(Path::new(jar_path))?;
        if let Some(mod_id) = self.blacklisted_id(&zip)? {
            result.excluded_mods.push(ExcludedMod { mod_id, jar_name });
            return Ok(());
        }
        let extract_dir = extract::jar_cache_dir(root, &jar_name)?;
        let entries: Vec<String> = zip.namelist().map(str::to_owned).collect();
        for entry in entries {
            if !Self::should_extract_from_jar(&entry) {
                continue;
            }
            let extracted = match extract::extract_jar_member(&zip, &entry, &extract_dir) {
                Ok(extracted) => extracted,
                Err(ZipError::BadZip(_) | ZipError::Io(_) | ZipError::Key(_)) => continue,
                Err(error) => return Err(error),
            };
            if let Some(extracted) = extracted {
                Self::push(
                    result,
                    extracted,
                    "mod",
                    category.clone(),
                    Some(jar_name.clone()),
                );
            }
        }
        Ok(())
    }

    /// `_lang_namespace`: `<ns>` of an `assets/<ns>/lang/<source>.*` file.
    fn lang_namespace(&self, path: &str) -> Option<String> {
        let parts = pypath::parts(path);
        let n = parts.len();
        if n < 4 || parts[n - 2] != "lang" {
            return None;
        }
        if pytext::lower(&pypath::stem(path)) != self.source_locale {
            return None;
        }
        (parts[n - 4] == "assets").then(|| parts[n - 3].clone())
    }

    /// `_apply_source_overrides`: enabled packs' strings replace the
    /// values of the extracted mod lang files.
    fn apply_source_overrides(&self, root: &str, result: &mut ScanResult) -> Result<(), ScanError> {
        let (overrides, packs) = overrides::collect_overrides(root, &self.source_locale)?;
        if overrides.is_empty() {
            return Ok(());
        }
        let mut applied: IndexMap<String, usize> = IndexMap::new();
        for file in &result.translation_files {
            if file.file_type != "mod" {
                continue;
            }
            let Some(entries) = self
                .lang_namespace(&file.input_path)
                .and_then(|ns| overrides.get(&ns))
            else {
                continue;
            };
            if entries.is_empty() {
                continue;
            }
            for (pack, count) in overrides::apply_overrides(&file.input_path, entries) {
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
        Ok(())
    }

    /// `_build_file_pairs`.
    fn build_file_pairs(&self, result: &mut ScanResult) {
        let mut detected: BTreeSet<String> = BTreeSet::new();
        for file in &result.translation_files {
            let lowered = pytext::lower(&file.input_path.replace('\\', "/"));
            detected.extend(detected_locales(&lowered).into_iter().map(str::to_owned));
        }
        detected.remove(&self.source_locale);
        detected.remove(&self.target_locale);

        let mut source_files: IndexMap<String, usize> = IndexMap::new();
        let mut target_files: IndexMap<String, usize> = IndexMap::new();
        for (index, file) in result.translation_files.iter_mut().enumerate() {
            let base = base_path(&file.input_path);
            let lowered = pytext::lower(&file.input_path.replace('\\', "/"));
            if detected
                .iter()
                .any(|locale| path_has_locale(&lowered, locale))
            {
                continue;
            }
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
                source_path: pypath::normalize(&file.input_path),
                target_path: target_path.map(|path| pypath::normalize(&path)),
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
                result.target_only_files.push(pypath::normalize(path));
            }
        }
    }
}

/// `_extract_namespace`: `(namespace, mod_id)` from the path's `assets/`
/// (or overlay `resources/`) segment, the jar name, or the file type.
fn extract_namespace(file: &TranslationFile) -> (String, String) {
    let parts = pypath::parts(&file.input_path);
    let mod_name = match (&file.jar_name, file.file_type) {
        (Some(jar), "mod") => Some(clean_mod_name(jar)).filter(|name| !name.is_empty()),
        _ => None,
    };
    if let Some(index) = parts.iter().position(|part| part == "assets")
        && let Some(namespace) = parts.get(index + 1)
    {
        return (
            namespace.clone(),
            mod_name.unwrap_or_else(|| namespace.clone()),
        );
    }
    if file.file_type == "resources"
        && let Some(index) = parts.iter().position(|part| part == "resources")
        && let Some(namespace) = parts.get(index + 1)
    {
        return (namespace.clone(), namespace.clone());
    }
    if let Some(name) = mod_name {
        return (name.clone(), name);
    }
    (file.file_type.to_owned(), file.file_type.to_owned())
}

/// `scan_modpack`.
pub fn scan_modpack(
    modpack_path: &str,
    source_locale: &str,
    target_locale: &str,
    mod_blacklist: &[String],
) -> Result<ScanResult, ScanError> {
    Scanner::new(source_locale, target_locale, mod_blacklist).scan(modpack_path)
}

#[cfg(test)]
mod tests;
