//! Installable output (`output/generator.py`) for language files: the
//! resource pack (`pack.mcmeta`, `pack.png`, `assets/<ns>/lang/*` with
//! fresh entries only), override copies of loose lang files, and the zips.
//!
//! Files another handler owns (Patchouli books, FTB Quests, KubeJS
//! scripts, quest JSON) are refused with [`OutputError::Unsupported`]
//! rather than written differently from v1. The bilingual variant
//! (`output/bilingual.py`) is not ported.

pub mod mcmeta;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::handlers::{self, Handler};
use crate::parsers::{self, Entries, Format};
use crate::pyjson::{self, Json};
use crate::pypath;
use crate::pyre;
use crate::pytext;
use crate::zipfile::{self, NewMember};

pub const DEFAULT_PACK_FORMAT: u32 = 15;
/// From this format `pack.mcmeta` takes `min_format`/`max_format`
/// instead of `pack_format` (MC 1.21.9).
pub const MINOR_VERSION_ERA_FORMAT: u32 = 65;
pub const RESOURCEPACK_DIRNAME: &str = "resourcepack";
pub const OVERRIDES_DIRNAME: &str = "overrides";
pub const DEFAULT_DESCRIPTION: &str = "§a모루§7로 번역됨 — §amoru.gg";

/// The bundled anvil icon, shipped as `pack.png`.
pub const PACK_ICON: &[u8] = include_bytes!("../assets/pack.png");

/// First release using each resource-pack format, newest first.
const RESOURCE_PACK_FORMATS: &[(&[u32], u32)] = &[
    (&[26, 2], 88),
    (&[26, 1], 84),
    (&[1, 21, 11], 75),
    (&[1, 21, 9], 69),
    (&[1, 21, 7], 64),
    (&[1, 21, 6], 63),
    (&[1, 21, 5], 55),
    (&[1, 21, 4], 46),
    (&[1, 21, 2], 42),
    (&[1, 21], 34),
    (&[1, 20, 5], 32),
    (&[1, 20, 3], 22),
    (&[1, 20, 2], 18),
    (&[1, 20], 15),
    (&[1, 19, 4], 13),
    (&[1, 19, 3], 12),
    (&[1, 19], 9),
    (&[1, 18], 8),
    (&[1, 17], 7),
    (&[1, 16, 2], 6),
    (&[1, 15], 5),
    (&[1, 13], 4),
    (&[1, 11], 3),
    (&[1, 9], 2),
    (&[1, 6, 1], 1),
];

static RELEASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let d = pyre::digit_class();
    Regex::new(&format!(r"\Av?({d}{{1,4}}(?:\.{d}+){{0,3}})(?:\n)?\z"))
        .expect("release pattern compiles")
});

fn digit_run(chars: &[char], start: usize) -> usize {
    chars[start.min(chars.len())..]
        .iter()
        .take_while(|&&c| pyre::digit_value(c).is_some())
        .count()
}

/// `re.search(r"(?<!\d)(1\.\d+(?:\.\d+)?)(?!\d)")`. Greedy digit runs never
/// end before a digit, so the first start that fits is the match.
fn embedded_release(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    for at in 0..chars.len() {
        if chars[at] != '1' || chars.get(at + 1) != Some(&'.') {
            continue;
        }
        if at > 0 && pyre::digit_value(chars[at - 1]).is_some() {
            continue;
        }
        let minor = digit_run(&chars, at + 2);
        if minor == 0 {
            continue;
        }
        let mut end = at + 2 + minor;
        if chars.get(end) == Some(&'.') {
            let patch = digit_run(&chars, end + 1);
            if patch > 0 {
                end += 1 + patch;
            }
        }
        return Some(chars[at..end].iter().collect());
    }
    None
}

fn release_tuple(mc_version: &str) -> Option<Vec<u64>> {
    let stripped = pyre::strip(mc_version);
    let release = match RELEASE_RE.captures(stripped) {
        Some(captures) => captures.get(1).expect("group 1").as_str().to_owned(),
        None => embedded_release(stripped)?,
    };
    // Saturating keeps Python's order: no real version part comes close.
    release
        .split('.')
        .map(|part| {
            part.chars().try_fold(0u64, |acc, c| {
                Some(
                    acc.saturating_mul(10)
                        .saturating_add(u64::from(pyre::digit_value(c)?)),
                )
            })
        })
        .collect()
}

/// `pack_format_for_minecraft_version`.
pub fn pack_format_for_minecraft_version(mc_version: Option<&str>, fallback: u32) -> u32 {
    let Some(release) = mc_version.and_then(release_tuple) else {
        return fallback;
    };
    RESOURCE_PACK_FORMATS
        .iter()
        .find(|(first, _)| {
            first
                .iter()
                .map(|&n| u64::from(n))
                .cmp(release.iter().copied())
                .is_le()
        })
        .map_or(fallback, |&(_, format)| format)
}

/// Where one translated file goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    ResourcePack,
    Override,
    /// A jar's own `data/` tree: no channel can deliver it.
    SkipJarData,
    /// An override-type file inside an extracted archive.
    SkipExtracted,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Route::ResourcePack => "resource_pack",
            Route::Override => "override",
            Route::SkipJarData => "skip_jar_data",
            Route::SkipExtracted => "skip_extracted",
        }
    }
}

const OVERRIDE_MARKERS: [&str; 5] = [
    "kubejs/",
    "config/",
    "scripts/",
    "/ftbquests/",
    "patchouli_books/",
];
const EXTRACTED_MARKERS: [&str; 2] = [".mct_cache", "extracted"];

/// `route_for`.
pub fn route_for(source_path: &str) -> Route {
    let norm = pytext::lower(&source_path.replace('\\', "/"));
    let extracted = EXTRACTED_MARKERS.iter().any(|marker| norm.contains(marker));
    if extracted && norm.contains("/data/") {
        return Route::SkipJarData;
    }
    if OVERRIDE_MARKERS.iter().any(|marker| norm.contains(marker)) {
        if !extracted {
            return Route::Override;
        }
        if norm.contains("patchouli_books/") && norm.contains("/assets/") {
            return Route::ResourcePack;
        }
        return Route::SkipExtracted;
    }
    Route::ResourcePack
}

/// `jar_name_for`: the path segment after `extracted`.
pub fn jar_name_for(source_path: &str) -> String {
    let unified = source_path.replace('\\', "/");
    let parts: Vec<&str> = unified.split('/').collect();
    parts
        .iter()
        .position(|part| pytext::lower(part) == "extracted")
        .and_then(|index| parts.get(index + 1))
        .map_or_else(String::new, |&jar| jar.to_owned())
}

/// `[A-Za-z0-9]` under Python's IGNORECASE, which adds `İ`, `ı`, `ſ` and
/// the Kelvin sign.
fn ascii_alnum_ignorecase(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '\u{130}' | '\u{131}' | '\u{17F}' | '\u{212A}')
}

/// Python IGNORECASE equality of one pattern character against one text
/// character.
fn ignorecase_eq(pattern: char, text: char) -> bool {
    let fold = |c: char| -> String {
        match c {
            '\u{130}' | '\u{131}' => "i".to_owned(),
            '\u{17F}' => "s".to_owned(),
            '\u{212A}' => "k".to_owned(),
            c => pytext::lower(c.encode_utf8(&mut [0u8; 4])),
        }
    };
    pattern == text || fold(pattern) == fold(text)
}

fn locale_case_style(token: &str) -> &'static str {
    if pytext::is_lower_str(token) {
        return "lower";
    }
    if pytext::is_upper_str(token) {
        return "upper";
    }
    let parts: Vec<&str> = token.split('_').collect();
    if parts.len() == 2
        && !parts[0].is_empty()
        && !parts[1].is_empty()
        && pytext::is_lower_str(parts[0])
        && pytext::is_upper_str(parts[1])
    {
        return "pascal_locale";
    }
    "mixed"
}

fn apply_case_style(target_locale: &str, style: &str) -> String {
    let lowered = pytext::lower(target_locale);
    match style {
        "upper" => pytext::upper(&lowered),
        "pascal_locale" => match lowered.split_once('_') {
            Some((lang, region)) if !region.contains('_') => {
                format!("{lang}_{}", pytext::upper(region))
            }
            _ => lowered,
        },
        _ => lowered,
    }
}

/// `utils/locale_helper.replace_locale_in_path`: every standalone,
/// case-insensitive occurrence of the source locale becomes the target,
/// in the same case style when `preserve_case`.
pub fn replace_locale_in_path(
    path: &str,
    source_locale: &str,
    target_locale: &str,
    preserve_case: bool,
) -> String {
    let source: Vec<char> = pytext::lower(source_locale).chars().collect();
    if source.is_empty() {
        return path.to_owned();
    }
    let chars: Vec<char> = path.chars().collect();
    let mut out = String::with_capacity(path.len());
    let mut at = 0;
    while at < chars.len() {
        let end = at + source.len();
        let hit = end <= chars.len()
            && (at == 0 || !ascii_alnum_ignorecase(chars[at - 1]))
            && chars[at..end]
                .iter()
                .zip(&source)
                .all(|(&t, &p)| ignorecase_eq(p, t))
            && chars.get(end).is_none_or(|&c| !ascii_alnum_ignorecase(c));
        if hit {
            let token: String = chars[at..end].iter().collect();
            if preserve_case {
                out.push_str(&apply_case_style(target_locale, locale_case_style(&token)));
            } else {
                out.push_str(&pytext::lower(target_locale));
            }
            at = end;
        } else {
            out.push(chars[at]);
            at += 1;
        }
    }
    out
}

/// One source file's translations, ready to route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOutput {
    pub source_path: String,
    /// Entries this run produced.
    pub fresh: Entries,
    /// `fresh` plus the translations the modpack already had.
    pub full: Entries,
    pub namespace: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputConfig {
    pub modpack_root: String,
    pub output_dir: String,
    pub source_locale: String,
    pub target_locale: String,
    pub pack_format: u32,
    pub description: String,
}

impl OutputConfig {
    pub fn new(modpack_root: &str, output_dir: &str) -> Self {
        OutputConfig {
            modpack_root: pypath::normalize(modpack_root),
            output_dir: pypath::normalize(output_dir),
            source_locale: "en_us".to_owned(),
            target_locale: "ko_kr".to_owned(),
            pack_format: DEFAULT_PACK_FORMAT,
            description: DEFAULT_DESCRIPTION.to_owned(),
        }
    }

    pub fn resourcepack_dir(&self) -> String {
        pypath::join(&self.output_dir, RESOURCEPACK_DIRNAME)
    }

    pub fn overrides_dir(&self) -> String {
        pypath::join(&self.output_dir, OVERRIDES_DIRNAME)
    }
}

/// A translated file no channel can deliver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarDataLoss {
    pub source_path: String,
    pub r#mod: String,
    pub entry_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerationResult {
    pub resourcepack_files: Vec<String>,
    pub override_files: Vec<String>,
    pub pack_mcmeta: Option<String>,
    pub pack_icon: Option<String>,
    pub skipped_existing: usize,
    pub jar_data_losses: Vec<JarDataLoss>,
    pub errors: Vec<String>,
}

#[derive(Debug)]
pub enum OutputError {
    /// A file v1 writes through a handler this port does not have yet.
    Unsupported {
        source_path: String,
        handler: &'static str,
    },
    Io(io::Error),
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputError::Unsupported {
                source_path,
                handler,
            } => {
                write!(f, "{source_path}: the {handler} output is not ported yet")
            }
            OutputError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for OutputError {}

impl From<io::Error> for OutputError {
    fn from(error: io::Error) -> Self {
        OutputError::Io(error)
    }
}

/// How a deliverable file is written.
enum Plan {
    /// Merged into a resource-pack lang file.
    Lang,
    /// Copied to the overrides tree through the lang parser its output
    /// name selects; `None` when v1 finds no parser and skips it.
    Override(Option<Format>),
}

fn plan_for(config: &OutputConfig, file: &FileOutput, route: Route) -> Result<Plan, OutputError> {
    let unsupported = |handler: &'static str| OutputError::Unsupported {
        source_path: file.source_path.clone(),
        handler,
    };
    if let Some(handler) = handlers::handler_for(&file.source_path)
        && handler != Handler::Language
    {
        return Err(unsupported(handler.name()));
    }
    if route != Route::Override {
        return Ok(Plan::Lang);
    }
    let output = override_output_path(config, file);
    match Format::for_path(Path::new(&output)) {
        Some(format) => Ok(Plan::Override(Some(format))),
        None if parser_exists(&output) => Err(unsupported("parser")),
        None => Ok(Plan::Override(None)),
    }
}

/// `OutputGenerator.generate` with `bilingual_names=False`. Every file is
/// checked before anything is written, so an unsupported file leaves the
/// output untouched.
pub fn generate(
    config: &OutputConfig,
    files: &[FileOutput],
) -> Result<GenerationResult, OutputError> {
    let routes: Vec<Route> = files
        .iter()
        .map(|file| route_for(&file.source_path))
        .collect();
    let mut plans = Vec::with_capacity(files.len());
    for (file, &route) in files.iter().zip(&routes) {
        let deliverable =
            matches!(route, Route::ResourcePack | Route::Override) && !file.fresh.is_empty();
        plans.push(if deliverable {
            Some(plan_for(config, file, route)?)
        } else {
            None
        });
    }

    let mut result = GenerationResult::default();
    for tree in [config.resourcepack_dir(), config.overrides_dir()] {
        if Path::new(&tree).exists() {
            fs::remove_dir_all(&tree)?;
        }
    }

    let mut buckets: IndexMap<String, (String, Entries)> = IndexMap::new();
    for ((file, route), plan) in files.iter().zip(routes).zip(plans) {
        match route {
            Route::SkipJarData => {
                if !file.fresh.is_empty() {
                    result.jar_data_losses.push(JarDataLoss {
                        source_path: file.source_path.clone(),
                        r#mod: jar_name_for(&file.source_path),
                        entry_count: file.fresh.len(),
                    });
                }
                continue;
            }
            Route::SkipExtracted => continue,
            _ => {}
        }
        let Some(plan) = plan else {
            result.skipped_existing += 1;
            continue;
        };
        match plan {
            Plan::Override(format) => match write_override(config, file, format) {
                Ok(Some(path)) => result.override_files.push(path),
                Ok(None) => {}
                Err(error) => result.errors.push(format!(
                    "Failed to generate output for {}: {error}",
                    file.source_path
                )),
            },
            Plan::Lang => {
                let output = lang_output_path(config, file);
                let bucket = buckets
                    .entry(output)
                    .or_insert_with(|| (file.source_path.clone(), Entries::new()));
                bucket
                    .1
                    .extend(file.fresh.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
    }
    for (output, (source, data)) in buckets {
        match write_lang_file(&output, &source, &data) {
            Ok(()) => result.resourcepack_files.push(output),
            Err(error) => result
                .errors
                .push(format!("Failed to write lang file {output}: {error}")),
        }
    }
    if !result.resourcepack_files.is_empty() {
        result.pack_mcmeta = Some(write_pack_mcmeta(config)?);
        let icon = pypath::join(&config.resourcepack_dir(), "pack.png");
        fs::write(&icon, PACK_ICON)?;
        result.pack_icon = Some(icon);
    }
    Ok(result)
}

/// `BaseParser.create_parser` would find a parser this port lacks.
fn parser_exists(path: &str) -> bool {
    let suffix = pytext::lower(&pypath::suffix(path));
    parsers::SUPPORTED_EXTENSIONS.contains(&suffix.as_str())
}

/// `_asset_relative`: the path below `/assets/` or `/resources/`, locale
/// swapped. The marker is found in the lowercased path and its index used
/// on the original, as v1 does.
fn asset_relative(config: &OutputConfig, source_path: &str) -> Option<String> {
    let source: Vec<char> = source_path.replace('\\', "/").chars().collect();
    let lower: Vec<char> = pytext::lower(&source.iter().collect::<String>())
        .chars()
        .collect();
    for marker in ["/assets/", "/resources/"] {
        let marker: Vec<char> = marker.chars().collect();
        if let Some(index) = lower
            .windows(marker.len())
            .position(|window| window == marker.as_slice())
        {
            let rel: String = source.iter().skip(index + marker.len()).collect();
            return Some(replace_locale_in_path(
                &rel,
                &config.source_locale,
                &config.target_locale,
                config.pack_format < 3,
            ));
        }
    }
    None
}

fn lang_output_path(config: &OutputConfig, file: &FileOutput) -> String {
    let assets = pypath::join(&config.resourcepack_dir(), "assets");
    if let Some(rel) = asset_relative(config, &file.source_path) {
        return pypath::join(&assets, &rel);
    }
    let namespace = if file.namespace.is_empty() {
        "minecraft"
    } else {
        &file.namespace
    };
    let suffix = pypath::suffix(&file.source_path);
    let suffix = if suffix.is_empty() {
        ".json".to_owned()
    } else {
        suffix
    };
    pypath::join(
        &pypath::join(&pypath::join(&assets, namespace), "lang"),
        &format!("{}{suffix}", config.target_locale),
    )
}

/// `_write_lang_file`: `.lang` through its parser (sorted, directive kept),
/// everything else as a flat sorted JSON object.
fn write_lang_file(output: &str, source: &str, data: &Entries) -> Result<(), String> {
    let path = Path::new(output);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    if pytext::lower(&pypath::suffix(output)) == ".lang" {
        return parsers::lang::dump_file(path, Some(Path::new(source)), data)
            .map_err(|error| error.to_string());
    }
    let mut sorted: Vec<(&String, &String)> = data.iter().collect();
    sorted.sort();
    let payload = pyjson::dumps_indent(&pyjson::object_of(sorted), 2);
    pytext::write_text(path, &payload).map_err(|error| error.to_string())
}

fn write_pack_mcmeta(config: &OutputConfig) -> io::Result<String> {
    let format = Json::Int(config.pack_format.to_string());
    let mut pack = IndexMap::new();
    if config.pack_format >= MINOR_VERSION_ERA_FORMAT {
        pack.insert("min_format".to_owned(), format.clone());
        pack.insert("max_format".to_owned(), format);
    } else {
        pack.insert("pack_format".to_owned(), format);
    }
    pack.insert(
        "description".to_owned(),
        Json::Str(mcmeta::fit_description(&config.description)),
    );
    let mcmeta = Json::Object(IndexMap::from([("pack".to_owned(), Json::Object(pack))]));
    let path = pypath::join(&config.resourcepack_dir(), "pack.mcmeta");
    fs::create_dir_all(config.resourcepack_dir())?;
    pytext::write_text(Path::new(&path), &pyjson::dumps_indent(&mcmeta, 2))?;
    Ok(path)
}

fn override_output_path(config: &OutputConfig, file: &FileOutput) -> String {
    let resolve = |path: &str| {
        fs::canonicalize(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| pypath::normalize(path))
    };
    let rel = pypath::relative_to(&resolve(&file.source_path), &resolve(&config.modpack_root))
        .unwrap_or_else(|| pypath::name(&file.source_path));
    let rel = replace_locale_in_path(&rel, &config.source_locale, &config.target_locale, true);
    pypath::join(&config.overrides_dir(), &rel)
}

/// `_write_override`: the full merged file at its modpack-relative path.
/// The folder is created even when no parser takes the file, as in v1.
fn write_override(
    config: &OutputConfig,
    file: &FileOutput,
    format: Option<Format>,
) -> Result<Option<String>, String> {
    let output = override_output_path(config, file);
    let path = Path::new(&output);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let Some(format) = format else {
        return Ok(None);
    };
    format
        .dump(path, Some(Path::new(&file.source_path)), &file.full)
        .map_err(|error| error.to_string())?;
    Ok(Some(output))
}

/// `create_zip_from_directory`: every file below `source_dir`, sorted by
/// path components, under its relative name, deflated.
pub fn create_zip_from_directory(source_dir: &Path, zip_path: &Path) -> io::Result<()> {
    let mut files: Vec<(Vec<String>, PathBuf)> = Vec::new();
    collect_files(source_dir, &mut Vec::new(), &mut files)?;
    files.sort();
    let contents: Vec<(String, Vec<u8>)> = files
        .into_iter()
        .map(|(parts, path)| Ok((parts.join("/"), fs::read(path)?)))
        .collect::<io::Result<_>>()?;
    let members: Vec<NewMember<'_>> = contents
        .iter()
        .map(|(name, data)| NewMember {
            name,
            method: zipfile::DEFLATED,
            data,
        })
        .collect();
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(zip_path, zipfile::write_archive(&members)?)
}

fn collect_files(
    dir: &Path,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, PathBuf)>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        prefix.push(entry.file_name().to_string_lossy().into_owned());
        if entry.file_type()?.is_dir() {
            collect_files(&path, prefix, out)?;
        } else if path.is_file() {
            out.push((prefix.clone(), path));
        }
        prefix.pop();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
