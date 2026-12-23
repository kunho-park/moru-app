//! Installable output for language files: the resource pack
//! (`pack.mcmeta`, `pack.png`, `assets/<ns>/lang/*` with fresh entries
//! only), override copies of loose lang files, and the zips. `moru.lock`,
//! when the source text is known, sits beside the trees, never inside one.
//!
//! Structured handlers edit only the translated slots of original game files.
//! Archived server functions and advancements ship in a separate installable datapack.

pub mod bilingual;
pub mod mcmeta;
mod server_pack;
pub use server_pack::{
    ServerPackPreflight, preflight_server_pack, preflight_server_pack_controlled,
};

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};

use crate::archive;
use crate::cause::{at, cause};
use crate::handlers::{self, Handler};
use crate::lines;
use crate::lock::{self, Lock, LockEntry, Modpack, Origin};
use crate::parsers::{self, Entries, Format, json::to_pretty};
pub use crate::structured::RowRule;
use crate::text;

pub const DEFAULT_PACK_FORMAT: u32 = 15;
/// From this format `pack.mcmeta` takes `min_format`/`max_format`
/// instead of `pack_format` (MC 1.21.9).
pub const MINOR_VERSION_ERA_FORMAT: u32 = 65;
pub const RESOURCEPACK_DIRNAME: &str = "resourcepack";
pub const OVERRIDES_DIRNAME: &str = "overrides";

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

/// A whole version string: `1.20.1`, `v26.1`.
static RELEASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\Av?(\d{1,4}(?:\.\d+){0,3})\z").expect("release pattern compiles")
});

/// A `1.x(.y)` release inside a longer string (`Minecraft 1.11.2 Forge`),
/// not glued to other digits; the greedy runs never stop before a digit.
static EMBEDDED_RELEASE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\A|\D)(1\.\d+(?:\.\d+)?)").expect("release pattern compiles"));

fn embedded_release(text: &str) -> Option<&str> {
    EMBEDDED_RELEASE_RE
        .captures(text)
        .and_then(|captures| captures.get(1))
        .map(|found| found.as_str())
}

fn release_tuple(mc_version: &str) -> Option<Vec<u64>> {
    let trimmed = mc_version.trim();
    let release = match RELEASE_RE.captures(trimmed) {
        Some(captures) => captures.get(1).expect("group 1").as_str(),
        None => embedded_release(trimmed)?,
    };
    // Saturating keeps the order: no real version part comes close.
    release
        .split('.')
        .map(|part| {
            part.chars().try_fold(0u64, |acc, c| {
                Some(
                    acc.saturating_mul(10)
                        .saturating_add(u64::from(text::digit_value(c)?)),
                )
            })
        })
        .collect()
}

/// The resource-pack format of a Minecraft version, or `fallback` when the
/// version is unknown or older than resource packs.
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
    /// An override-type file inside an archive.
    SkipExtracted,
    /// Rows of a map, which only its translated copy takes.
    World,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Route::ResourcePack => "resource_pack",
            Route::Override => "override",
            Route::SkipJarData => "skip_jar_data",
            Route::SkipExtracted => "skip_extracted",
            Route::World => "world",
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

/// Where a scanned file's translation is delivered. Loose files in folders
/// the game reads directly become overrides; everything else, including
/// lang files inside jars and zipped packs, goes into the resource pack.
pub fn route_for(source_path: &str) -> Route {
    if crate::world::is_rows(source_path) {
        return Route::World;
    }
    let norm = source_path.replace('\\', "/").to_lowercase();
    let in_archive = norm.contains(archive::MEMBER_SEPARATOR);
    if in_archive
        && crate::scanner::overrides::is_config_pack_lang_member(&norm)
        && handlers::handler_for(source_path) == Some(Handler::Language)
    {
        return Route::ResourcePack;
    }
    if crate::structured::menu::tips_relative(&norm).is_some() {
        return Route::ResourcePack;
    }
    // A page's folder may be named like one the override markers match.
    if in_archive && crate::structured::guide::accepts(&norm) {
        return Route::ResourcePack;
    }
    if crate::structured::datapack::accepts(&norm) {
        return if !in_archive || server_pack::location(&norm).is_some() {
            Route::Override
        } else {
            Route::SkipExtracted
        };
    }
    if in_archive && norm.contains("/data/") {
        return Route::SkipJarData;
    }
    if OVERRIDE_MARKERS.iter().any(|marker| norm.contains(marker)) {
        if !in_archive {
            return Route::Override;
        }
        if norm.contains("patchouli_books/") && norm.contains("/assets/") {
            return Route::ResourcePack;
        }
        return Route::SkipExtracted;
    }
    Route::ResourcePack
}

/// The archive's file name for a member path (`mods/m.jar!/…` → `m.jar`),
/// empty for a loose file.
pub fn jar_name_for(source_path: &str) -> String {
    archive::split_member(source_path)
        .map(|(archive, _)| handlers::file_name(&archive.replace('\\', "/")).to_owned())
        .unwrap_or_default()
}

fn locale_case_style(token: &str) -> &'static str {
    if text::is_lower(token) {
        return "lower";
    }
    if text::is_upper(token) {
        return "upper";
    }
    let parts: Vec<&str> = token.split('_').collect();
    if let [lang, region] = parts.as_slice()
        && text::is_lower(lang)
        && text::is_upper(region)
    {
        return "pascal_locale";
    }
    "mixed"
}

fn apply_case_style(target_locale: &str, style: &str) -> String {
    let lowered = target_locale.to_lowercase();
    match style {
        "upper" => lowered.to_uppercase(),
        "pascal_locale" => match lowered.split_once('_') {
            Some((lang, region)) if !region.contains('_') => {
                format!("{lang}_{}", region.to_uppercase())
            }
            _ => lowered,
        },
        _ => lowered,
    }
}

static ALNUM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\A[a-z0-9]\z").expect("alnum pattern compiles"));

fn is_alnum(c: Option<char>) -> bool {
    c.is_some_and(|c| ALNUM_RE.is_match(c.encode_utf8(&mut [0u8; 4])))
}

/// Every standalone, case-insensitive occurrence of the source locale
/// becomes the target, in the same case style when `preserve_case`.
pub fn replace_locale_in_path(
    path: &str,
    source_locale: &str,
    target_locale: &str,
    preserve_case: bool,
) -> String {
    if source_locale.is_empty() {
        return path.to_owned();
    }
    if let Some(range) = handlers::path_locale(path)
        && path[range.clone()].eq_ignore_ascii_case(source_locale)
    {
        let replacement = if preserve_case {
            apply_case_style(target_locale, locale_case_style(&path[range.clone()]))
        } else {
            target_locale.to_lowercase()
        };
        let mut out = path.to_owned();
        out.replace_range(range, &replacement);
        return out;
    }
    let pattern = Regex::new(&format!("(?i){}", regex::escape(source_locale)))
        .expect("an escaped locale compiles");
    let mut out = String::with_capacity(path.len());
    let mut last = 0;
    let mut at = 0;
    while let Some(found) = pattern.find_at(path, at) {
        let standalone = !is_alnum(path[..found.start()].chars().next_back())
            && !is_alnum(path[found.end()..].chars().next());
        if !standalone {
            at = found.start()
                + path[found.start()..]
                    .chars()
                    .next()
                    .map_or(1, char::len_utf8);
            continue;
        }
        out.push_str(&path[last..found.start()]);
        if preserve_case {
            out.push_str(&apply_case_style(
                target_locale,
                locale_case_style(found.as_str()),
            ));
        } else {
            out.push_str(&target_locale.to_lowercase());
        }
        last = found.end();
        at = found.end();
    }
    out.push_str(&path[last..]);
    out
}

/// One source file's translations, ready to route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileOutput {
    /// A scan path, relative to the modpack root (`mods/m.jar!/…` for an
    /// archive member), or an absolute path to a loose file.
    pub source_path: String,
    /// Entries this run produced.
    pub fresh: Entries,
    /// `fresh` plus the translations the modpack already had.
    pub full: Entries,
    pub namespace: String,
    /// The source text of each key. Only keys found here go into
    /// `moru.lock`; with no source text anywhere, no lock is written.
    pub source: Entries,
    /// Who translated a key, and with which model. Keys not listed count
    /// as [`Origin::Model`] with [`OutputConfig::model`].
    pub origins: IndexMap<String, (Origin, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputConfig {
    pub modpack_root: String,
    pub output_dir: String,
    pub source_locale: String,
    pub target_locale: String,
    pub pack_format: u32,
    pub minecraft_version: Option<String>,
    /// `None` for [`mcmeta::default_description`] in the target language.
    pub description: Option<String>,
    /// The release being translated, recorded in `moru.lock`; its version
    /// also goes into the default description.
    pub modpack: Option<Modpack>,
    pub glossary: Option<String>,
    /// The model behind entries without an origin of their own.
    pub model: Option<String>,
    /// Loose files read as they were before the app put a translation into
    /// the instance.
    pub overlay: Option<std::sync::Arc<archive::Overlay>>,
}

fn join(base: &str, rel: &str) -> String {
    Path::new(base).join(rel).to_string_lossy().into_owned()
}

impl OutputConfig {
    pub fn new(modpack_root: &str, output_dir: &str) -> Self {
        OutputConfig {
            modpack_root: modpack_root.to_owned(),
            output_dir: output_dir.to_owned(),
            source_locale: "en_us".to_owned(),
            target_locale: "ko_kr".to_owned(),
            pack_format: DEFAULT_PACK_FORMAT,
            minecraft_version: None,
            description: None,
            modpack: None,
            glossary: None,
            model: None,
            overlay: None,
        }
    }

    pub fn description(&self) -> String {
        self.description.clone().unwrap_or_else(|| {
            let version = self.modpack.as_ref().and_then(|m| m.version.as_deref());
            mcmeta::default_description(&self.target_locale, version)
        })
    }

    pub fn resourcepack_dir(&self) -> String {
        join(&self.output_dir, RESOURCEPACK_DIRNAME)
    }

    pub fn overrides_dir(&self) -> String {
        join(&self.output_dir, OVERRIDES_DIRNAME)
    }

    /// The source file's text, read from the modpack or the archive it
    /// sits in.
    fn source_text(&self, source_path: &str) -> io::Result<String> {
        archive::read_path_over(
            Path::new(&self.modpack_root),
            source_path,
            self.overlay.as_deref(),
        )
        .map(|bytes| text::decode(&bytes))
    }
}

/// A translated file no channel can deliver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarDataLoss {
    pub source_path: String,
    pub r#mod: String,
    pub entry_count: usize,
}

/// A source file the output goes without; its rows keep their source text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeftOut {
    pub source_path: String,
    pub reason: String,
}

/// A translation its file's writer refused ([`RowRule`]); the slot keeps its
/// source text and the rest of the file is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedRow {
    pub source_path: String,
    pub key: String,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerationResult {
    pub resourcepack_files: Vec<String>,
    pub override_files: Vec<String>,
    pub pack_mcmeta: Option<String>,
    pub pack_icon: Option<String>,
    pub skipped_existing: usize,
    pub jar_data_losses: Vec<JarDataLoss>,
    /// Files that could not be read or written.
    pub left_out: Vec<LeftOut>,
    pub refused: Vec<RefusedRow>,
    /// What this export translated, whenever some file came with its
    /// source text: the app keeps it with the job and sends it to moru.gg.
    pub lock: Option<Lock>,
    /// Where the lock was written: `moru.lock` in the output folder, beside
    /// `resourcepack/` and `overrides/`, so no archive of either carries it.
    pub lock_path: Option<String>,
    /// Translated keys left out of the lock for want of their source text.
    pub lock_skipped: usize,
}

/// Write the resource pack and overrides for `files`, and `moru.lock`
/// beside them. One bad file never stops the others: what could not be
/// delivered is listed in [`GenerationResult::refused`] and
/// [`GenerationResult::left_out`]. Only an output folder that can't be used
/// is an error.
pub fn generate(config: &OutputConfig, files: &[FileOutput]) -> io::Result<GenerationResult> {
    let mut result = generate_trees(config, files)?;
    result.lock = build_lock(config, files, &mut result);
    let path = join(&config.output_dir, lock::FILE_NAME);
    match &result.lock {
        Some(lock) => {
            write_file(&path, lock.to_string()).map_err(|error| at(&path, error))?;
            result.lock_path = Some(path);
        }
        // The trees were just replaced; an earlier export's lock would
        // describe what is no longer there.
        None => {
            if let Err(error) = fs::remove_file(&path)
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(at(path, error));
            }
        }
    }
    Ok(result)
}

/// The installable trees alone. The bilingual sibling is rendered with
/// this, so its parenthetical translations never reach a lock.
pub fn generate_trees(config: &OutputConfig, files: &[FileOutput]) -> io::Result<GenerationResult> {
    let server = preflight_server_pack(
        Path::new(&config.modpack_root),
        config.minecraft_version.as_deref(),
        files
            .iter()
            .map(|file| (file.source_path.as_str(), !file.fresh.is_empty())),
    );
    let mut result = GenerationResult::default();
    for tree in [config.resourcepack_dir(), config.overrides_dir()] {
        if Path::new(&tree).exists() {
            fs::remove_dir_all(&tree).map_err(|error| at(tree, error))?;
        }
    }

    let mut buckets: IndexMap<String, (Vec<&str>, Entries)> = IndexMap::new();
    for file in files {
        let route = route_for(&file.source_path);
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
            Route::SkipExtracted | Route::World => continue,
            Route::ResourcePack | Route::Override => {}
        }
        if file.fresh.is_empty() {
            result.skipped_existing += 1;
            continue;
        }
        let structured = handlers::handler_for(&file.source_path)
            .filter(|&handler| handler != Handler::Language);
        let written = if let Some(reason) = server.reason(&file.source_path) {
            Err(reason)
        } else if let Some(handler) = structured {
            write_structured(config, file, handler, route, &mut result)
        } else if route == Route::Override {
            write_override(config, file).map(|path| result.override_files.extend(path))
        } else {
            let (sources, rows) = buckets.entry(lang_output_path(config, file)).or_default();
            sources.push(&file.source_path);
            rows.extend(file.fresh.iter().map(|(k, v)| (k.clone(), v.clone())));
            Ok(())
        };
        if let Err(reason) = written {
            result.leave_out(&file.source_path, reason);
        }
    }
    let overrides = PathBuf::from(config.overrides_dir());
    let datapack = overrides.join(server_pack::DIR);
    if let Some(metadata) = server.metadata(&config.target_locale)
        && result
            .override_files
            .iter()
            .any(|path| Path::new(path).starts_with(&datapack))
    {
        let install = overrides.join(server_pack::ROOT).join("INSTALL.txt");
        write_file(datapack.join("pack.mcmeta"), metadata)
            .and_then(|()| write_file(install, server_pack::INSTALL))
            .map_err(|error| at(server_pack::DIR, error))?;
    }
    for (output, (sources, data)) in buckets {
        match write_lang_file(config, &output, sources[0], &data) {
            Ok(()) => result.resourcepack_files.push(output),
            Err(reason) => {
                for source in sources {
                    result.leave_out(source, reason.clone());
                }
            }
        }
    }
    if !result.resourcepack_files.is_empty() {
        let icon = join(&config.resourcepack_dir(), "pack.png");
        result.pack_mcmeta =
            Some(write_pack_mcmeta(config).map_err(|error| at("pack.mcmeta", error))?);
        write_file(&icon, PACK_ICON).map_err(|error| at("pack.png", error))?;
        result.pack_icon = Some(icon);
    }
    Ok(result)
}

impl GenerationResult {
    fn leave_out(&mut self, source_path: &str, reason: String) {
        // Some readers name the file first; it is already named here.
        let reason = reason
            .strip_prefix(source_path)
            .and_then(|rest| rest.strip_prefix(": "))
            .map(str::to_owned)
            .unwrap_or(reason);
        self.left_out.push(LeftOut {
            source_path: source_path.to_owned(),
            reason,
        });
    }
}

/// Writes the file, creating its folders.
fn write_file(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    if let Some(parent) = path.as_ref().parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)
}

/// One structured file at its place in the pack or the overrides. A file
/// whose every translation was refused is not written: it would only cover
/// the game's own copy with the source text.
fn write_structured(
    config: &OutputConfig,
    file: &FileOutput,
    handler: Handler,
    route: Route,
    result: &mut GenerationResult,
) -> Result<(), String> {
    let path = if route == Route::Override {
        override_output_path(config, file)
    } else {
        let rel = asset_relative(config, &file.source_path)
            .ok_or("no resource pack or override can carry this file")?;
        join(&config.resourcepack_dir(), &format!("assets/{rel}"))
    };
    let original = archive::read_path_over(
        Path::new(&config.modpack_root),
        &file.source_path,
        config.overlay.as_deref(),
    )
    .map_err(|error| cause(&error))?;
    let written = crate::structured::apply(
        handler,
        &file.source_path,
        &original,
        &file.full,
        &file.source,
    )?;
    if written.taken != 0 || written.refused.is_empty() {
        write_file(&path, written.contents).map_err(|error| cause(&error))?;
        if route == Route::Override {
            result.override_files.push(path);
        } else {
            result.resourcepack_files.push(path);
        }
    }
    result.refused.extend(
        written
            .refused
            .into_iter()
            .map(|(key, reasons)| RefusedRow {
                source_path: file.source_path.clone(),
                key,
                reasons,
            }),
    );
    Ok(())
}

/// The name `moru.lock` gives a translated file: where it lands in the
/// export, `resourcepack/<path in the pack>` or `overrides/<path in the
/// modpack>`. A map's rows are named by their list, since they land all over
/// its copy. `None` for files no channel delivers.
pub fn file_id(config: &OutputConfig, source_path: &str, namespace: &str) -> Option<String> {
    let id = match route_for(source_path) {
        Route::ResourcePack
            if handlers::handler_for(source_path).is_some_and(|h| h != Handler::Language) =>
        {
            format!(
                "{RESOURCEPACK_DIRNAME}/assets/{}",
                asset_relative(config, source_path)?
            )
        }
        Route::ResourcePack => format!(
            "{RESOURCEPACK_DIRNAME}/{}",
            lang_pack_path(config, source_path, namespace)
        ),
        Route::Override => format!(
            "{OVERRIDES_DIRNAME}/{}",
            override_pack_path(config, source_path)
        ),
        Route::World => format!("map/{source_path}"),
        Route::SkipJarData | Route::SkipExtracted => return None,
    };
    Some(id.replace('\\', "/"))
}

/// What `files` translated, as `moru.lock` records it; `None` when no file
/// came with its source text. It never claims a line the output went
/// without.
fn build_lock(
    config: &OutputConfig,
    files: &[FileOutput],
    result: &mut GenerationResult,
) -> Option<Lock> {
    if files.iter().all(|file| file.source.is_empty()) {
        return None;
    }
    let mut lock = Lock::new(&config.source_locale, &config.target_locale);
    lock.modpack.clone_from(&config.modpack);
    lock.glossary.clone_from(&config.glossary);
    let left_out: HashSet<&str> = result
        .left_out
        .iter()
        .map(|file| file.source_path.as_str())
        .collect();
    let refused: HashSet<(&str, &str)> = result
        .refused
        .iter()
        .map(|row| (row.source_path.as_str(), row.key.as_str()))
        .collect();
    let skipped = &mut result.lock_skipped;
    for file in files {
        if left_out.contains(file.source_path.as_str()) {
            continue;
        }
        let Some(id) = file_id(config, &file.source_path, &file.namespace) else {
            continue;
        };
        let mut entries = Vec::with_capacity(file.full.len());
        let texts = whole_texts(file, |key| {
            refused.contains(&(file.source_path.as_str(), key))
        });
        let model = config.model.as_deref();
        for (key, translation) in &file.full {
            if refused.contains(&(file.source_path.as_str(), key.as_str())) {
                continue;
            }
            if let Some(text) = texts.get(key.as_str()) {
                entries.extend(text.as_ref().map(|text| (key.clone(), text.entry(model))));
                continue;
            }
            let Some(source) = file.source.get(key) else {
                *skipped += 1;
                continue;
            };
            let (origin, model) = file
                .origins
                .get(key)
                .map_or((Origin::Model, None), |(origin, model)| {
                    (*origin, model.as_deref())
                });
            let model = model.or(config.model.as_deref());
            entries.push((
                key.clone(),
                LockEntry::new(source, translation, origin, model),
            ));
        }
        if entries.is_empty() {
            continue;
        }
        // Two sources merged into one output file (the same lang path in
        // two jars) can't share one source hash; the first one is kept.
        if lock.files().contains_key(&id) {
            *skipped += entries.len();
            continue;
        }
        match archive::read_path_over(
            Path::new(&config.modpack_root),
            &file.source_path,
            config.overlay.as_deref(),
        ) {
            Ok(bytes) => lock.insert_file(id, &bytes, entries),
            // The translation is in the pack; only its record is missing.
            Err(_) => *skipped += entries.len(),
        }
    }
    Some(lock)
}

/// A text of several lines ([`lines::texts`]) as the lock has it.
struct WholeText<'f> {
    source: String,
    translation: String,
    /// Whoever of its lines' makers counts for most.
    origin: &'f (Origin, Option<String>),
}

impl WholeText<'_> {
    fn entry(&self, model: Option<&str>) -> LockEntry {
        let (origin, own) = self.origin;
        let model = own.as_deref().or(model);
        LockEntry::new(&self.source, &*self.translation, *origin, model)
    }
}

/// The texts of `file` that are several rows, by the key of the first line;
/// the other lines have nothing of their own to say. One that not all lines
/// of were written is none.
fn whole_texts<'f>(
    file: &'f FileOutput,
    refused: impl Fn(&str) -> bool,
) -> HashMap<&'f str, Option<WholeText<'f>>> {
    const MODEL: &(Origin, Option<String>) = &(Origin::Model, None);
    let mut texts = HashMap::new();
    let rows = file
        .source
        .iter()
        .map(|(key, text)| (key.as_str(), text.as_str()));
    for text in lines::texts(&file.source_path, rows) {
        let rows: Vec<(&str, &str)> = text
            .into_iter()
            .filter_map(|line| file.source.get_index(line))
            .map(|(key, source)| (key.as_str(), source.as_str()))
            .collect();
        let translated: Vec<&str> = rows
            .iter()
            .filter(|(key, _)| !refused(key))
            .filter_map(|(key, _)| file.full.get(*key).map(String::as_str))
            .collect();
        let whole = (translated.len() == rows.len()).then(|| WholeText {
            source: lines::joined(rows.iter().map(|row| row.1)),
            translation: lines::joined(translated),
            origin: rows
                .iter()
                .filter_map(|(key, _)| file.origins.get(*key))
                .max_by_key(|(origin, _)| *origin)
                .unwrap_or(MODEL),
        });
        let mut keys = rows.iter().map(|row| row.0);
        texts.extend(keys.next().map(|first| (first, whole)));
        texts.extend(keys.map(|key| (key, None)));
    }
    texts
}

/// Some handler reads this extension, but no lang parser does.
fn parser_exists(path: &str) -> bool {
    parsers::SUPPORTED_EXTENSIONS.contains(&handlers::suffix(path).as_str())
}

/// The extension as written, dot included.
fn suffix_as_written(path: &str) -> &str {
    let name = handlers::file_name(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => &name[dot..],
        _ => "",
    }
}

/// The path below `/assets/` or `/resources/`, locale swapped. A
/// modpack-relative path counts as rooted, so `assets/…` at the top
/// matches too. A guide page moves into its language folder instead.
fn asset_relative(config: &OutputConfig, source_path: &str) -> Option<String> {
    if let Some(rel) = crate::structured::menu::tips_relative(source_path) {
        return Some(rel.to_owned());
    }
    let guide =
        crate::structured::guide::target_path(source_path, &config.target_locale.to_lowercase());
    let source = format!(
        "/{}",
        guide.as_deref().unwrap_or(source_path).replace('\\', "/")
    );
    for marker in ["/assets/", "/resources/"] {
        let found = source
            .as_bytes()
            .windows(marker.len())
            .position(|window| window.eq_ignore_ascii_case(marker.as_bytes()));
        if let Some(index) = found {
            let rel = &source[index + marker.len()..];
            if guide.is_some() {
                return Some(rel.to_owned());
            }
            return Some(replace_locale_in_path(
                rel,
                &config.source_locale,
                &config.target_locale,
                config.pack_format < 3,
            ));
        }
    }
    None
}

/// The lang file's path inside the resource pack.
fn lang_pack_path(config: &OutputConfig, source_path: &str, namespace: &str) -> String {
    if let Some(rel) = asset_relative(config, source_path) {
        return format!("assets/{rel}");
    }
    let namespace = if namespace.is_empty() {
        "minecraft"
    } else {
        namespace
    };
    let suffix = match suffix_as_written(source_path) {
        "" => ".json",
        suffix => suffix,
    };
    format!("assets/{namespace}/lang/{}{suffix}", config.target_locale)
}

fn lang_output_path(config: &OutputConfig, file: &FileOutput) -> String {
    join(
        &config.resourcepack_dir(),
        &lang_pack_path(config, &file.source_path, &file.namespace),
    )
}

/// `.lang` through its parser (sorted, the source's escape directive
/// kept), everything else as a flat sorted JSON object.
fn write_lang_file(
    config: &OutputConfig,
    output: &str,
    source: &str,
    data: &Entries,
) -> Result<(), String> {
    let payload = if handlers::suffix(output) == ".lang" {
        let original = config.source_text(source).unwrap_or_default();
        Format::Lang.dump_text(&original, data)
    } else {
        let mut sorted: Vec<(&String, &String)> = data.iter().collect();
        sorted.sort();
        to_pretty(&parsers::json::object_of(sorted), 2)
    };
    write_file(output, payload).map_err(|error| cause(&error))
}

pub fn pack_metadata(pack_format: u32, description: &str) -> String {
    let format = json!(pack_format);
    let mut pack = serde_json::Map::new();
    if pack_format >= MINOR_VERSION_ERA_FORMAT {
        pack.insert("min_format".to_owned(), format.clone());
        pack.insert("max_format".to_owned(), format);
    } else {
        pack.insert("pack_format".to_owned(), format);
    }
    pack.insert(
        "description".to_owned(),
        Value::String(mcmeta::fit_description(description)),
    );
    to_pretty(&json!({"pack": pack}), 2)
}

fn write_pack_mcmeta(config: &OutputConfig) -> io::Result<String> {
    let path = join(&config.resourcepack_dir(), "pack.mcmeta");
    fs::create_dir_all(config.resourcepack_dir())?;
    fs::write(
        &path,
        pack_metadata(config.pack_format, &config.description()),
    )?;
    Ok(path)
}

/// The source's path below the modpack root: a scan path as it is, an
/// absolute path made relative (its file name when it lies elsewhere).
fn modpack_relative(config: &OutputConfig, source_path: &str) -> String {
    let source = Path::new(source_path);
    if source.is_relative() {
        return source_path.replace('\\', "/");
    }
    let resolve = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let root: PathBuf = resolve(Path::new(&config.modpack_root));
    match resolve(source).strip_prefix(&root) {
        Ok(rel) => rel.to_string_lossy().into_owned(),
        Err(_) => handlers::file_name(source_path).to_owned(),
    }
}

/// The override's path below the modpack root, locale swapped.
fn override_pack_path(config: &OutputConfig, source_path: &str) -> String {
    if let Some((_, member)) = server_pack::location(source_path) {
        return format!("{}/data/{member}", server_pack::DIR);
    }
    if crate::structured::datapack::accepts(source_path)
        || crate::structured::menu::accepts(source_path)
    {
        return modpack_relative(config, source_path);
    }
    let relative = modpack_relative(config, source_path);
    if let Some(path) =
        crate::structured::guide::target_path(&relative, &config.target_locale.to_lowercase())
    {
        return path;
    }
    replace_locale_in_path(
        &relative,
        &config.source_locale,
        &config.target_locale,
        true,
    )
}

fn override_output_path(config: &OutputConfig, file: &FileOutput) -> String {
    join(
        &config.overrides_dir(),
        &override_pack_path(config, &file.source_path),
    )
}

/// The full merged file at its modpack-relative path, through the lang
/// parser its name selects. The folder is created even when no parser takes
/// the file.
fn write_override(config: &OutputConfig, file: &FileOutput) -> Result<Option<String>, String> {
    let relative = override_pack_path(config, &file.source_path);
    let output = join(&config.overrides_dir(), &relative);
    let Some(format) = Format::for_path(&output) else {
        if parser_exists(&output) {
            return Err("this file type has no writer yet".to_owned());
        }
        return Path::new(&output)
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .map(|()| None)
            .map_err(|error| cause(&error));
    };
    let read = |path: &str| config.source_text(path);
    let original = read(&file.source_path).map_err(|error| cause(&error))?;
    let target = if file.source_path == relative {
        None
    } else {
        match read(&relative) {
            Ok(contents) => Some(contents),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(at(relative, error).to_string()),
        }
    };
    let contents = localized(format, &original, target.as_deref(), &file.full);
    write_file(&output, contents).map_err(|error| cause(&error))?;
    Ok(Some(output))
}

/// `original` translated, on top of the target language's own file when there
/// is one.
fn localized(format: Format, original: &str, target: Option<&str>, full: &Entries) -> String {
    match (format, target) {
        (Format::Json, Some(target)) => {
            parsers::json::dump_preserving_target(original, target, full)
        }
        (Format::Lang, Some(target)) => {
            parsers::lang::dump_preserving_target(original, target, full)
        }
        (_, None) => format.dump_text(original, full),
    }
}

/// The language file called `name`; `None` when that isn't one.
pub(crate) fn language_file(
    name: &str,
    original: &str,
    target: Option<&str>,
    full: &Entries,
) -> Option<String> {
    Format::for_path(name).map(|format| localized(format, original, target, full))
}

/// Publish an entire staged output without ever replacing an existing destination.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn publish_new_directory(stage: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(
        CWD,
        stage,
        CWD,
        target,
        RenameFlags::NOREPLACE,
    )?)
}

#[cfg(windows)]
pub fn publish_new_directory(stage: &Path, target: &Path) -> io::Result<()> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    let moved = atomicwrites::move_atomic(stage, target);
    match &moved {
        // Windows moves no folder while anything reads a file in it, and virus
        // scanners and sync clients read every new file.
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(ACCESS_DENIED | SHARING_VIOLATION)
            ) =>
        {
            move_files(stage, target)
        }
        _ => moved,
    }
}

/// The new folder `target` with the files of `stage`, moved one at a time;
/// nothing of it stays when one of them can't be.
#[cfg(any(windows, test))]
fn move_files(stage: &Path, target: &Path) -> io::Result<()> {
    fn fill(from: &Path, to: &Path) -> io::Result<()> {
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let (source, target) = (entry.path(), to.join(entry.file_name()));
            if entry.file_type()?.is_dir() {
                fs::create_dir(&target)?;
                fill(&source, &target)?;
            } else {
                fs::rename(&source, &target).or_else(|_| fs::copy(&source, &target).map(drop))?;
            }
        }
        Ok(())
    }
    fs::create_dir(target)?;
    let filled = fill(stage, target);
    // Best effort: what a reader still holds can't go yet.
    let _ = fs::remove_dir_all(if filled.is_ok() { stage } else { target });
    filled
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn publish_new_directory(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Every file below `source_dir`, sorted by path components, under its
/// relative name, deflated.
pub fn create_zip_from_directory(source_dir: &Path, zip_path: &Path) -> io::Result<()> {
    let mut files = Vec::new();
    collect_files(source_dir, &mut files)?;
    files.sort_unstable();
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut writer = zip::ZipWriter::new(fs::File::create(zip_path)?);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for path in files {
        let name = path
            .strip_prefix(source_dir)
            .expect("collected below source directory");
        writer.start_file_from_path(name, options)?;
        io::copy(&mut fs::File::open(path)?, &mut writer)?;
    }
    writer.finish()?;
    Ok(())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_files(&path, out)?;
        } else if kind.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
