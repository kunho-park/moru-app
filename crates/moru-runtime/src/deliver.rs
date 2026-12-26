use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use moru_core::archive;
use moru_core::cause::at;
use moru_core::glossary::LangPair;
use moru_core::golden::validate_relative_path;
use moru_core::lock::{self, Modpack, Origin};
use moru_core::output::{
    self, FileOutput, GenerationResult, LeftOut, OutputConfig, RefusedRow, RowRule, mcmeta,
};
use moru_core::scanner::{Scanner, minecraft_version, mod_category};
use moru_core::text::{one_line, prefix};
use moru_core::textures::is_picture;
use moru_core::world;
use moru_recipe::Recipe;
use moru_translate::job::{ModelUsage, RESULT_FILE};
use moru_translate::pictures::Readings;
use moru_translate::review::{NewLines, Review, ReviewFilter, Withheld};
use moru_translate::scope::{self, FileWork};
use moru_translate::{
    EntryStatus, JobDir, JobRecord, LaneFile, Quality, Role, Stats, UsageTotals, glossary_version,
    lane_files, output_config,
};
use moru_web_client::{
    AiReviewStats, CancellationToken, CostStats, FileStats, ModBatchMetadata, ModBatchUpload,
    ModFiles, ModUpload, Operation, PackFiles, PackMetadata, PackReceipt, PackStats, PackUpload,
    PublicModel, ReviewStats, RoleStats, RunStats, StatsRole, StatsV2, StringStats, WebClient,
    WebError,
};
use serde::{Deserialize, Serialize};
use tempfile::{Builder, TempDir};

use crate::mods::ModIdentity;
use crate::pictures::{BESIDE, FontShelf, Gallery, Now, ONLY_HERE};
use crate::recipes::Recipes;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// What an exported file is. Its name is for players, so callers tell the
/// files apart by kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportKind {
    ResourcePack,
    Overrides,
    ResourcePackBilingual,
    OverridesBilingual,
    MoruLock,
    /// One mod's share of the resource pack.
    ModPack,
}

/// The pack as players know it, for export names: the launcher's name and
/// version, else the modpack folder's name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackName {
    pub name: String,
    pub version: Option<String>,
}

impl PackName {
    /// The modpack folder's own name, without a version.
    pub fn folder(job: &JobDir) -> Self {
        let path = Path::new(&job.record.modpack);
        if job.record.options.map {
            return Self::map(path);
        }
        Self {
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            version: None,
        }
    }

    /// A map's own name: its zip, or the folder that was unpacked into, can
    /// be called anything.
    pub fn map(path: &Path) -> Self {
        Self {
            name: world::cover(path)
                .map(|cover| cover.name)
                .or_else(|| Some(path.file_name()?.to_string_lossy().into_owned()))
                .unwrap_or_default(),
            version: None,
        }
    }
}

/// The longest file and folder names before ` Bilingual Overrides.zip`, in the
/// UTF-16 units Windows counts. Its paths end at 259, and the app's own export
/// folder below a 20-character account name, the longest there is, takes 108:
/// 108 + 40 + 1 + 84 + 24 = 257.
const FILE_UNITS: usize = 84;
const FOLDER_UNITS: usize = 40;
/// Linux and macOS end a name at 255 UTF-8 bytes; the longest addition is
/// ` 원문 병기 덮어쓰기.zip` with 31.
const NAME_BYTES: usize = 200;
/// The pack name gives way first; a version only past this.
const VERSION_UNITS: usize = 24;

/// Export file and folder names in the language the pack translates into:
/// the game's resource-pack list shows a ZIP's file name.
pub(crate) struct Names {
    /// `<pack> 한글패치 <version>`, for the files and, shorter, their folder.
    base: String,
    folder: String,
    /// 한글패치 for Korean, else the language's own name.
    language: String,
    overrides: &'static str,
    bilingual: &'static str,
    lines: &'static str,
}

impl Names {
    pub(crate) fn new(target: &str, pack: &PackName) -> Self {
        let locale = target.to_lowercase();
        let language = locale.split('_').next().unwrap_or_default();
        let (overrides, bilingual, lines) = match language {
            "ko" => ("덮어쓰기", "원문 병기", "리소스팩"),
            "ja" => ("上書き", "原文併記", "リソースパック"),
            "zh" if matches!(locale.as_str(), "zh_tw" | "zh_hk") => ("覆蓋", "雙語", "資源包"),
            "zh" => ("覆盖", "双语", "资源包"),
            _ => ("Overrides", "Bilingual", "Resource Pack"),
        };
        let language = if language == "ko" {
            "한글패치".to_owned()
        } else {
            clean(mcmeta::language_name(&locale).unwrap_or(locale.as_str()))
        };
        let version = pack.version.as_deref().map(clean).unwrap_or_default();
        let tail = match cut(&version, VERSION_UNITS, NAME_BYTES) {
            "" => language.clone(),
            version => format!("{language} {version}"),
        };
        let name = clean(&pack.name);
        let within = |units: usize| {
            let name = cut(
                &name,
                units.saturating_sub(tail.encode_utf16().count() + 1),
                NAME_BYTES.saturating_sub(tail.len() + 1),
            );
            // A long language and version alone can fill a folder's name.
            portable(cut(&joined(name, &tail), units, NAME_BYTES).to_owned())
        };
        Self {
            base: within(FILE_UNITS),
            folder: within(FOLDER_UNITS),
            language,
            overrides,
            bilingual,
            lines,
        }
    }

    /// `<base>.zip`, with ` 원문 병기` and then ` 덮어쓰기` before `.zip` for
    /// the bilingual edition and the overrides archive.
    fn zip(&self, bilingual: bool, overrides: bool) -> String {
        let mut name = self.base.clone();
        for word in [(bilingual, self.bilingual), (overrides, self.overrides)]
            .into_iter()
            .filter_map(|(on, word)| on.then_some(word))
        {
            name.push(' ');
            name.push_str(word);
        }
        name + ".zip"
    }

    /// `<namespace> 한글패치.zip`, numbered from ` (2)` while `taken` holds it.
    fn mod_pack(&self, namespace: &str, taken: &mut HashSet<String>) -> String {
        let namespace = clean(namespace);
        let stem = joined(cut(&namespace, FILE_UNITS, NAME_BYTES), &self.language);
        let mut n = 1;
        loop {
            let name = portable(numbered(&stem, n) + ".zip");
            if taken.insert(name.to_lowercase()) {
                return name;
            }
            n += 1;
        }
    }

    pub(crate) fn folder(&self, n: usize) -> String {
        numbered(&self.folder, n)
    }

    /// `<folder> 리소스팩.zip`: what of a map needs no copy of it.
    pub(crate) fn line_pack(&self, n: usize) -> String {
        numbered(&joined(&self.folder, self.lines), n) + ".zip"
    }
}

fn joined(name: &str, tail: &str) -> String {
    if name.is_empty() {
        tail.to_owned()
    } else {
        format!("{name} {tail}")
    }
}

fn numbered(stem: &str, n: usize) -> String {
    if n == 1 {
        stem.to_owned()
    } else {
        format!("{stem} ({n})")
    }
}

/// Text every supported host keeps in a file name: one line, with a space
/// for each character Windows reserves and no dot or space at either end.
fn clean(text: &str) -> String {
    let allowed = text.replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], " ");
    one_line(&allowed).trim_matches([' ', '.']).to_owned()
}

/// `text` within `units` and `bytes` ([`prefix`]). What has to go goes in
/// whole words and whole brackets, and leaves no separator behind.
fn cut(text: &str, units: usize, bytes: usize) -> &str {
    let mut kept = prefix(text, units, bytes);
    if kept.len() == text.len() {
        return text;
    }
    // A name without spaces, or one long word, is cut where the limit falls.
    if !text[kept.len()..].starts_with(' ')
        && let Some(space) = kept.rfind(' ')
        && space >= kept.len() / 2
    {
        kept = &kept[..space];
    }
    while let Some((at, bracket)) = open_bracket(kept) {
        kept = match &kept[..at] {
            // The whole name is in brackets: only the opening one goes.
            "" => kept[bracket.len_utf8()..].trim_start(),
            before => before,
        };
    }
    kept.trim_end_matches(|c: char| {
        c.is_whitespace()
            || (c.is_ascii_punctuation() && !")]}'!".contains(c))
            || "–—·•".contains(c)
    })
}

/// The first bracket nothing closes, and where it stands.
fn open_bracket(text: &str) -> Option<(usize, char)> {
    const PAIRS: [(char, char); 8] = [
        ('(', ')'),
        ('[', ']'),
        ('{', '}'),
        ('（', '）'),
        ('［', '］'),
        ('【', '】'),
        ('「', '」'),
        ('『', '』'),
    ];
    let mut open: Vec<(usize, char, char)> = Vec::new();
    for (at, c) in text.char_indices() {
        if let Some(&(_, close)) = PAIRS.iter().find(|(bracket, _)| *bracket == c) {
            open.push((at, c, close));
        } else if open.last().is_some_and(|&(_, _, close)| close == c) {
            open.pop();
        }
    }
    open.first().map(|&(at, bracket, _)| (at, bracket))
}

/// A Win32 device name keeps its meaning before an extension (`con.x.zip`),
/// so such a name gets a leading underscore.
fn portable(name: String) -> String {
    if validate_relative_path(&name).is_ok() {
        name
    } else {
        format!("_{name}")
    }
}

#[derive(Deserialize)]
struct Summary {
    artifact: Option<String>,
    stats: Stats,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManualExportOptions {
    pub bilingual: bool,
    pub per_mod: bool,
}

impl Default for ManualExportOptions {
    fn default() -> Self {
        Self {
            bilingual: true,
            per_mod: false,
        }
    }
}

struct Prepared {
    files: PackFiles,
    namespace_packs: Vec<PathBuf>,
    excluded_source_files: usize,
    /// Pictures with their words translated.
    pictures: usize,
    /// Everything that stays in the source language, for a person to open.
    withheld: Withheld,
    /// The review revision a publication reflects; 0 for exports.
    revision: u64,
    /// Per-mod sharing: each identified jar's packs, then the jars skipped
    /// and the jars whose pack could not be made.
    mod_packs: Vec<ModUpload>,
    mods_skipped: usize,
    mods_failed: usize,
}

/// Always render the reviewed rows from the selected job, never zip a modpack folder
/// or reuse artifacts left behind by an earlier/unsuccessful export.
fn prepare(
    job: &JobDir,
    destination: &Path,
    publish: Option<&mut PackMetadata>,
    options: ManualExportOptions,
    names: &Names,
    share: Option<&ModShare>,
    fonts: FontShelf<'_>,
) -> Result<Prepared, String> {
    let record = &job.record;
    let root = Path::new(&record.modpack);
    if record.options.map {
        return Err("This job translates a map. Save a translated copy of it instead.".into());
    }
    // A job from before the pack's own files could be read for it knows no
    // version to compare.
    if publish.is_some()
        && let Some(translated) = &record.options.minecraft_version
        && minecraft_version::detect(root).is_some_and(|version| version != *translated)
    {
        return Err(
            "The Minecraft version has changed. Translate the updated pack before publishing."
                .into(),
        );
    }
    // While the app has a translation from this job's source language in the
    // instance, read the instance as it was before.
    let overlay = crate::originals::lent(root, &record.source);
    // What the job leaves out is not delivered, and its lines count as the
    // pack's untranslated ones.
    let mut scoped = record.options.clone();
    let readings = Readings::load(job).map_err(err)?;
    let (lanes, left, excluded_source_files) = {
        let scanner = Scanner::new(&record.source, &record.target, &[]);
        let scan = match &overlay {
            Some(overlay) => scanner.scan_over(root, overlay),
            None => scanner.scan(root),
        }
        .map_err(err)?;
        let (mut lanes, excluded) = lane_files(&scan, record.options.minecraft_version.as_deref());
        lanes.extend(readings.files(&record.source, &record.target));
        let parted = scope::part(&scan.mods, &record.target, &mut scoped, lanes, excluded);
        (parted.files, parted.left, parted.unsupported.len())
    };
    let left_out = &scoped.left_out;
    let review = Review::new(job);
    let trees =
        TempDir::new_in(destination).map_err(|error| err(at(destination.display(), error)))?;
    let mut config = OutputConfig::new(&record.modpack, &trees.path().to_string_lossy());
    config.source_locale.clone_from(&record.source);
    config.target_locale.clone_from(&record.target);
    config.overlay = overlay;
    config
        .minecraft_version
        .clone_from(&record.options.minecraft_version);
    config.pack_format = output::pack_format_for_minecraft_version(
        record.options.minecraft_version.as_deref(),
        config.pack_format,
    );
    let pair = LangPair::new(&record.source, &record.target);
    config.glossary = job
        .load_glossary(&pair)
        .map_err(err)?
        .map(|terms| glossary_version(terms.rules()));
    let model = PublicModel::new(&record.model).ok();
    config.model = model.as_ref().map(|m| m.as_str().to_owned());
    let (mut rows, mut withheld, revision) = if publish.is_some() {
        // Read before freezing the rows: a change committed in between only
        // makes the receipt look older, never newer than what was sent.
        let revision = review.revision().map_err(err)?;
        let (rows, withheld) = review.publication_outputs(&lanes).map_err(err)?;
        (rows, withheld, revision)
    } else {
        let (rows, withheld) = review.file_outputs(&lanes).map_err(err)?;
        (rows, withheld, 0)
    };
    if let Some(metadata) = publish.as_deref() {
        // These labels are embedded verbatim in the downloadable lock (and
        // version in pack.mcmeta), outside the client's JSON privacy filter.
        if std::iter::once(metadata.modpack_name.as_str())
            .chain(metadata.modpack_version.as_deref())
            .map(str::trim)
            .any(|label| {
                label.starts_with(['/', '\\'])
                    || label.starts_with("~/")
                    || matches!(label.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..])
            })
        {
            return Err("Use a public pack name and version, not a local path.".into());
        }
        config.modpack = Some(Modpack {
            name: Some(metadata.modpack_name.clone()),
            version: metadata.modpack_version.clone(),
            curseforge: metadata.curseforge_id.map(u64::from),
        });
    }
    for file in &mut rows {
        for (_, model_name) in file.origins.values_mut() {
            // The job has a single model; use the normalized default in the lock for that model.
            // Distinct future role models must be normalized separately, never sent as endpoint URLs.
            if let Some(name) = model_name {
                *model_name = if *name == record.model {
                    None
                } else {
                    PublicModel::new(name).ok().map(|m| m.as_str().to_owned())
                };
            }
        }
    }
    let mut painted = Painted::of(job, readings, &rows, fonts)?;
    withheld.extend(&rows, painted.undrawn.clone(), Vec::new());
    painted.take_undrawn(&mut rows);
    // Most of a picture is somebody else's work: only how to draw it goes up.
    let mut described = Vec::new();
    if publish.is_some() {
        withheld.extend(&rows, Vec::new(), painted.unshared(&rows));
        described = painted.take_shared(&mut rows);
        config.at_top = painted.shared.at_top();
    } else {
        config.pictures = std::mem::take(&mut painted.files);
    }
    let result = output::generate(&config, &rows).map_err(err)?;
    let written = result.resourcepack_files.len() + result.override_files.len();
    let files = written - config.at_top.len() + painted.recipes.len();
    // Neither the bilingual pack nor those of single mods get it.
    config.at_top.clear();
    withheld.extend(&rows, result.refused, result.left_out);
    let resource = !result.resourcepack_files.is_empty();
    let overrides = !result.override_files.is_empty();
    if !resource && !overrides {
        let mut message = "no installable translations in this job".to_owned();
        if !withheld.is_empty() {
            message.push_str(&format!(": {withheld}"));
        }
        return Err(message);
    }
    let zip = |present: bool, tree: String, name: &str| -> Result<Option<PathBuf>, String> {
        if !present {
            return Ok(None);
        }
        let path = destination.join(name);
        output::create_zip_from_directory(Path::new(&tree), &path)
            .map_err(|error| err(at(name, error)))?;
        Ok(Some(path))
    };
    let resource_pack = zip(
        resource,
        config.resourcepack_dir(),
        &names.zip(false, false),
    )?;
    let override_archive = zip(overrides, config.overrides_dir(), &names.zip(false, true))?;
    // It has no rows of pictures that are only described.
    let lock = result.lock.as_ref();
    if lock.is_none() && described.is_empty() {
        return Err("the export has no source-backed translation lock".into());
    }
    let lock_path = lock.map(|_| destination.join(lock::FILE_NAME));
    if let (Some(from), Some(to)) = (&result.lock_path, &lock_path) {
        fs::rename(from, to).map_err(|error| err(at(lock::FILE_NAME, error)))?;
    }

    let namespace_packs = match &resource_pack {
        Some(primary) if options.per_mod => namespace_archives(primary, destination, names)?,
        _ => Vec::new(),
    };
    // Built before the bilingual rendering below rewrites `rows`.
    let (mod_packs, mods_skipped, mods_failed) = match share {
        Some(share) => mod_packs(
            job,
            &config,
            &rows,
            &lanes,
            &left,
            &withheld.new,
            &review,
            share,
            destination,
            names,
            &painted,
        )?,
        None => (Vec::new(), 0, 0),
    };
    let (resource_pack_bilingual, overrides_bilingual) = if options.bilingual {
        annotate_bilingual(&mut rows, &lanes);
        config.description = Some(bilingual_description(&config, names));
        // The same files as above: what it goes without is already listed.
        let trees = output::generate_trees(&config, &rows).map_err(err)?;
        let resource = !trees.resourcepack_files.is_empty();
        let resource_pack_bilingual =
            zip(resource, config.resourcepack_dir(), &names.zip(true, false))?;
        let overrides_bilingual = zip(overrides, config.overrides_dir(), &names.zip(true, true))?;
        (resource_pack_bilingual, overrides_bilingual)
    } else {
        (None, None)
    };

    if let Some(metadata) = publish {
        let summary: Summary = serde_json::from_reader(BufReader::new(
            File::open(job.dir.join(RESULT_FILE)).map_err(err)?,
        ))
        .map_err(err)?;
        let mut translated = 0;
        let mut memory = 0;
        let mut manual = 0;
        let mut count = |origin: Origin| match origin {
            Origin::Model => translated += 1,
            Origin::Tm => memory += 1,
            Origin::Hand | Origin::Review => manual += 1,
        };
        let mut folders = BTreeSet::new();
        for (path, file) in lock.into_iter().flat_map(|lock| lock.files()) {
            if let Some((folder, _)) = path
                .strip_prefix("overrides/")
                .and_then(|rest| rest.split_once('/'))
            {
                folders.insert(folder.to_owned());
            }
            file.entries()
                .values()
                .for_each(|entry| count(entry.origin()));
        }
        for file in &described {
            let origin = |key| file.origins.get(key).map_or(Origin::Model, |(by, _)| *by);
            file.fresh.keys().for_each(|key| count(origin(key)));
        }
        // Rows kept from an earlier version carry its maker into the lock; they
        // are 이전 버전 here, not this run's model, memory or hand work.
        let decided = moru_translate::previous::Previous::load(&job.dir).map_err(err)?;
        let mut previous = 0;
        if let Some(decided) = &decided {
            let left_out: HashSet<&str> = withheld
                .files
                .iter()
                .map(|file| file.file.as_str())
                .collect();
            for row in review.list(ReviewFilter::All).map_err(err)? {
                if row.status != EntryStatus::Previous || left_out.contains(row.id.file.as_str()) {
                    continue;
                }
                let Some(kept) = decided.row(&row.id.file, &row.id.key) else {
                    continue;
                };
                previous += 1;
                let count: &mut u64 = match kept.origin {
                    Origin::Model => &mut translated,
                    Origin::Tm => &mut memory,
                    Origin::Hand | Origin::Review => &mut manual,
                };
                *count = count.saturating_sub(1);
            }
        }
        let new = withheld.new_lines();
        let total = (summary.stats.total_entries + left_out.entries + new) as u64;
        let skipped = (summary.stats.skipped_entries + left_out.entries - left_out.lines) as u64;
        let covered = translated + memory + manual + previous;
        // Unreadable files have no known string count: this denominator is
        // meaningful for the whole pack only when nothing was excluded.
        let coverage = (excluded_source_files == 0).then(|| {
            (covered as f64 * 100.0 / total.saturating_sub(skipped).max(1) as f64).min(100.0)
        });
        metadata.source_lang.clone_from(&record.source);
        metadata.target_lang.clone_from(&record.target);
        metadata.artifact_id.clone_from(&summary.artifact);
        metadata.stats = PackStats {
            total_entries: Some(total),
            translated_entries: Some(translated + manual),
            failed_entries: Some(withheld.failed() as u64),
            tm_hits: Some(memory),
            coverage_percent: coverage,
            model,
            ..Default::default()
        };
        // Each call counts for the model it went to, and a row shows a cost
        // only when its own model has a public API price.
        let mut roles = Vec::new();
        let (mut usage, mut cost) = (UsageTotals::default(), None);
        let attempts = job.checkpoint.usage_by_model().map_err(err)?;
        for (role, name, spent) in spent_by_role(record, attempts) {
            usage.add(&spent);
            let priced = list_price(&name, &spent);
            if let Some(priced) = priced {
                *cost.get_or_insert(0.0) += priced;
            }
            roles.push(RoleStats {
                role: Some(role),
                model: PublicModel::new(&name).ok(),
                calls: Some(spent.calls),
                input_tokens: Some(spent.input),
                output_tokens: Some(spent.output),
                cache_read_tokens: Some(spent.cache_read),
                cache_write_tokens: Some(spent.cache_write),
                cost_usd: priced,
            });
        }
        let input = usage
            .input
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write);
        metadata.stats_v2 = Some(StatsV2 {
            harness_version: Some(env!("CARGO_PKG_VERSION").into()),
            prompt_artifact: summary.artifact,
            roles,
            strings: Some(StringStats {
                total: Some(total),
                translated: Some(translated),
                tm_hits: Some(memory),
                manual_edits: Some(manual),
                previous_version: Some(previous),
                skipped: Some(skipped),
                failed: Some(withheld.failed() as u64),
                pending: Some((withheld.pending() + left_out.lines + new) as u64),
                coverage_percent: coverage,
                ..Default::default()
            }),
            files: Some(FileStats {
                count: Some(files as u64),
                supported_files_only: (excluded_source_files > 0).then_some(true),
                overrides_folders: folders.into_iter().collect(),
                ..Default::default()
            }),
            review: ai_review(job)?,
            run: Some(RunStats {
                lanes_max: Some(record.options.max_concurrent as u64),
                ..Default::default()
            }),
            cost: Some(CostStats {
                total_usd: cost,
                cache_read_ratio: (input > 0).then(|| usage.cache_read as f64 / input as f64),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    Ok(Prepared {
        files: PackFiles {
            resource_pack,
            overrides: override_archive,
            resource_pack_bilingual,
            overrides_bilingual,
            moru_lock: lock_path,
        },
        namespace_packs,
        excluded_source_files,
        pictures: painted.count,
        withheld,
        revision,
        mod_packs,
        mods_skipped,
        mods_failed,
    })
}

/// The pictures of a job's modpack with their translation in them.
#[derive(Default)]
struct Painted {
    files: Vec<(String, Vec<u8>)>,
    /// How many pictures these are.
    count: usize,
    /// Rows whose words are not in their picture.
    undrawn: Vec<RefusedRow>,
    /// How others draw them: those with all of their words.
    shared: Recipes,
    /// The same one by one, with the files each is for.
    recipes: Vec<(Recipe, Vec<String>)>,
}

impl Painted {
    fn of(
        job: &JobDir,
        readings: Readings,
        rows: &[FileOutput],
        fonts: FontShelf<'_>,
    ) -> Result<Self, String> {
        let mut painted = Self::default();
        let rows = rows.iter().filter(|file| is_picture(&file.source_path));
        let texts: HashMap<&str, &str> = rows
            .flat_map(|file| &file.fresh)
            .map(|(key, text)| (key.as_str(), text.as_str()))
            .collect();
        if texts.is_empty() {
            return Ok(painted);
        }
        let text = |key: &str| texts.get(key).copied();
        for drawn in Gallery::open(job, readings, fonts)?.draw_all(text) {
            if let Now::InFiles(png, mut paths) = drawn.now {
                if let Some(recipe) = drawn.recipe
                    && painted.shared.add(&paths, &recipe)
                {
                    painted.recipes.push((recipe, paths.clone()));
                }
                painted.count += usize::from(!paths.is_empty());
                let last = paths.pop();
                let copies = paths.into_iter().map(|path| (path, png.clone()));
                painted.files.extend(copies);
                painted.files.extend(last.map(|path| (path, png.clone())));
            }
            painted.undrawn.extend(drawn.left);
        }
        Ok(painted)
    }

    /// Take out the rows no picture shows: the lock has what the files have.
    fn take_undrawn(&self, rows: &mut [FileOutput]) {
        for row in &self.undrawn {
            let mut files = rows.iter_mut();
            let file = files.find(|file| file.source_path == row.source_path);
            if let Some(FileOutput { fresh, full, .. }) = file {
                fresh.shift_remove(&row.key);
                full.shift_remove(&row.key);
            }
        }
    }

    /// Those of [`Painted::shared`] that lie in the mod jar `jar`.
    fn shared_in(&self, jar: &str) -> Recipes {
        let mut recipes = Recipes::default();
        for (recipe, paths) in &self.recipes {
            let paths = paths.iter().filter(|path| jar_of(path) == Some(jar));
            recipes.add(paths, recipe);
        }
        recipes
    }

    /// Why others don't get the picture `file` translated: they have it with
    /// all of its words, or as it was.
    fn kept_back(&self, file: &FileOutput) -> Option<&'static str> {
        let mut recipes = self.recipes.iter();
        let is_shared = recipes.any(|(_, paths)| paths.contains(&file.source_path));
        // It looks as it should without anybody drawing.
        let is_same = file.fresh.iter().all(|(key, text)| {
            let source = file.source.get(key);
            source.is_some_and(|source| moru_picture::is_same(source, text))
        });
        let mut undrawn = self.undrawn.iter();
        if is_shared || is_same {
            None
        } else if undrawn.any(|row| row.source_path == file.source_path) {
            Some(BESIDE)
        } else {
            Some(ONLY_HERE)
        }
    }

    /// The pictures of these rows that only the person's own pack can have.
    fn unshared(&self, rows: &[FileOutput]) -> Vec<LeftOut> {
        let pictures = rows.iter().filter(|file| is_picture(&file.source_path));
        let left = pictures.filter_map(|file| {
            Some(LeftOut {
                source_path: file.source_path.clone(),
                reason: self.kept_back(file)?.to_owned(),
            })
        });
        left.collect()
    }

    /// Take all pictures out of `rows`, and give those that others have too.
    fn take_shared(&self, rows: &mut Vec<FileOutput>) -> Vec<FileOutput> {
        let pictures = rows.extract_if(.., |file| is_picture(&file.source_path));
        pictures
            .filter(|file| self.kept_back(file).is_none())
            .collect()
    }
}

/// What the job's own reviewers changed and nobody took back; `None` for a
/// job they never read.
fn ai_review(job: &JobDir) -> Result<Option<ReviewStats>, String> {
    let quality = Quality::load(job).map_err(err)?;
    if quality.is_none_or(|quality| quality.read == 0) {
        return Ok(None);
    }
    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    for row in Review::new(job).list(ReviewFilter::All).map_err(err)? {
        if let Some(correction) = row.corrected {
            let kind = serde_json::to_value(correction.category).map_err(err)?;
            let kind = kind.as_str().unwrap_or_default().to_owned();
            *by_kind.entry(kind).or_default() += 1;
        }
    }
    Ok(Some(ReviewStats {
        ai_review: Some(AiReviewStats {
            requested: Some(true),
            applied: Some(by_kind.values().sum()),
            by_kind,
            ..Default::default()
        }),
        ..Default::default()
    }))
}

/// The job's calls by role and the model each went to: a fallback's count
/// for the fallback. Attempts journaled before they said their role are the
/// term model's when only its chain names their model, and translations
/// otherwise. Calls the journal names no model for are the job's model's:
/// attempts journaled before they named it, and slow-mode batches, which
/// only a chain's first model sends. Its row comes first, since the site
/// takes the first translation row as the pack's model.
fn spent_by_role(
    record: &JobRecord,
    attempts: Vec<ModelUsage>,
) -> Vec<(StatsRole, String, UsageTotals)> {
    let options = &record.options;
    let translates =
        |model: &str| model == record.model || options.fallbacks.iter().any(|f| f.model == model);
    let terms = |model: &str| {
        options.terms_model.as_deref() == Some(model)
            || options.terms_fallbacks.iter().any(|f| f.model == model)
    };
    let mut spent = vec![(
        Role::Translate,
        record.model.clone(),
        UsageTotals::default(),
    )];
    let mut journaled = UsageTotals::default();
    for ModelUsage { model, role, usage } in attempts {
        journaled.add(&usage);
        let model = model.unwrap_or_else(|| record.model.clone());
        let role = role.unwrap_or(if !translates(&model) && terms(&model) {
            Role::Terms
        } else {
            Role::Translate
        });
        match spent
            .iter_mut()
            .find(|(of, name, _)| *of == role && *name == model)
        {
            Some((_, _, total)) => total.add(&usage),
            None => spent.push((role, model, usage)),
        }
    }
    // What the record counts beyond the attempts: the slow-mode batches.
    spent[0].2.add(&record.usage.since(&journaled));
    spent
        .into_iter()
        .map(|(role, model, usage)| {
            let role = match role {
                Role::Translate => StatsRole::Translate,
                // The site knows no reader of pictures.
                Role::Terms | Role::Pictures => StatsRole::Terms,
                Role::Review => StatsRole::Review,
                Role::Merge => StatsRole::ReviewMerge,
            };
            (role, model, usage)
        })
        .collect()
}

/// The job in `root` whose publication was `approved`, as it was then.
pub(crate) fn still_approved(root: &Path, approved: &JobRecord) -> Result<JobDir, String> {
    let job = JobDir::open(root, &approved.id).map_err(err)?;
    let source = Path::new(&approved.modpack);
    if job.record != *approved || source.canonicalize().map_err(err)? != source {
        return Err("The job or its source changed after publication was approved.".into());
    }
    if job.dir.join("toolbox-mock").try_exists().map_err(err)?
        || job.dir.join("example").try_exists().map_err(err)?
    {
        return Err("Tutorial and scripted test jobs cannot be published.".into());
    }
    Ok(job)
}

/// What all the job's calls come to at public API prices; `None` when none
/// of its models has one.
pub(crate) fn listed_cost(job: &JobDir) -> Result<Option<f64>, String> {
    let attempts = job.checkpoint.usage_by_model().map_err(err)?;
    let spent = spent_by_role(&job.record, attempts);
    let priced = spent
        .iter()
        .filter_map(|(_, model, spent)| list_price(model, spent));
    Ok(priced.reduce(|sum, usd| sum + usd))
}

/// What the calls to `provider/model` come to at its public API price, the
/// only cost that is published; `None` without one. A plan's calls bill
/// nothing themselves, so their tokens are priced as the maker's API would.
fn list_price(model: &str, spent: &UsageTotals) -> Option<f64> {
    let public = lock::public_model(model);
    let (provider, name) = public.split_once('/')?;
    let cost = &moru_llm::catalog().model(provider, name)?.cost;
    if cost.rates.input <= 0.0 && cost.rates.output <= 0.0 {
        return None;
    }
    if public == model {
        return Some(spent.cost);
    }
    // No long-context tier: these are many short calls, summed.
    let rates = moru_llm::cost::effective_token_cost(cost, None);
    Some(
        (rates.input * spent.input as f64
            + rates.output * spent.output as f64
            + rates.cache_read * spent.cache_read as f64
            + rates.cache_write * spent.cache_write as f64)
            / 1_000_000.0,
    )
}

/// The rows' translated display names followed by their source text, where the
/// file has room for both.
fn annotate_bilingual(rows: &mut [FileOutput], lanes: &[LaneFile]) {
    let originals: HashMap<_, _> = lanes
        .iter()
        .map(|file| (file.path.as_str(), &file.source))
        .collect();
    for row in rows {
        let Some(source) = originals.get(row.source_path.as_str()) else {
            continue;
        };
        let rule = RowRule::of(&row.source_path);
        for (key, value) in &mut row.full {
            if let Some(annotated) = source.get(key).and_then(|text| {
                output::bilingual::annotated(key, text, value)
                    .filter(|both| rule.refusals(&row.source_path, key, text, both).is_empty())
            }) {
                if let Some(fresh) = row.fresh.get_mut(key) {
                    fresh.clone_from(&annotated);
                }
                *value = annotated;
            }
        }
    }
}

/// The pack description with the bilingual edition named on its first line.
fn bilingual_description(config: &OutputConfig, names: &Names) -> String {
    let description = config.description();
    match description.split_once('\n') {
        Some((first, link)) => format!("{first} · {}\n{link}", names.bilingual),
        None => description,
    }
}

/// Per-mod sharing: the jars to share under their CurseForge projects.
#[derive(Clone, Debug, Default)]
pub struct ModShare {
    /// By jar path relative to the pack, as the scan names it.
    pub identities: BTreeMap<String, ModIdentity>,
    /// The pack's loader as moru.gg files it.
    pub loader: Option<String>,
}

/// What per-mod sharing did, kept with the publication receipt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModShareOutcome {
    pub shared: usize,
    /// Jars with translations that no launcher or lookup identified, or
    /// whose pack had nothing installable.
    pub skipped: usize,
    pub failed: usize,
    /// Mods whose registration reached the site but whose answer did not
    /// come back: they may be on the site. Never sent again on their own,
    /// as each send adds a version.
    #[serde(default)]
    pub unknown: usize,
}

/// Whether a failed batch upload may still have registered its mods: the
/// registration was sent and its answer was lost or unreadable.
fn may_have_registered(error: &WebError) -> bool {
    match error {
        WebError::Cancelled
        | WebError::Timeout(Operation::RegisterMods)
        | WebError::Network(Operation::RegisterMods)
        | WebError::Protocol {
            operation: Operation::RegisterMods,
            ..
        } => true,
        WebError::Http {
            operation: Operation::RegisterMods,
            status,
            ..
        } => !matches!(*status, 400 | 401 | 403 | 429),
        _ => false,
    }
}

#[derive(Default)]
struct JarCounts {
    total: u64,
    translated: u64,
    failed: u64,
    skipped: u64,
}

/// Review rows by the mod jar they come from, with what the job leaves out
/// of the jar and the `new` lines it has no rows for.
fn jar_counts(
    review: &Review,
    left: &[LaneFile],
    new: &[NewLines],
    target: &str,
) -> Result<HashMap<String, JarCounts>, String> {
    let mut counts: HashMap<String, JarCounts> = HashMap::new();
    for file in left {
        if let Some((jar, _)) = archive::split_member(&file.path) {
            let work = FileWork::of(file, target);
            let count = counts.entry(jar.to_owned()).or_default();
            count.total += work.entries as u64;
            count.skipped += (work.entries - work.lines) as u64;
        }
    }
    for file in new {
        if let Some((jar, _)) = archive::split_member(&file.file) {
            counts.entry(jar.to_owned()).or_default().total += file.rows as u64;
        }
    }
    for row in review.list(ReviewFilter::All).map_err(err)? {
        let Some((jar, _)) = archive::split_member(&row.id.file) else {
            continue;
        };
        let count = counts.entry(jar.to_owned()).or_default();
        count.total += 1;
        match row.status {
            EntryStatus::Failed => count.failed += 1,
            EntryStatus::Skipped => count.skipped += 1,
            EntryStatus::Pending => {}
            _ if row.translated_text.is_some() => count.translated += 1,
            _ => {}
        }
    }
    Ok(counts)
}

/// The mod jar the file at the scan path `path` lies in.
fn jar_of(path: &str) -> Option<&str> {
    let (jar, _) = archive::split_member(path)?;
    jar.ends_with(".jar").then_some(jar)
}

/// The installable resource pack in `trees`, zipped at `zip` with its rows of
/// the lock, if there is one; `None` when it holds nothing.
fn resource_zip(
    config: &OutputConfig,
    trees: GenerationResult,
    zip: &Path,
) -> Result<Option<PathBuf>, String> {
    if trees.resourcepack_files.is_empty() {
        return Ok(None);
    }
    let folder = PathBuf::from(config.resourcepack_dir());
    if let Some(lock) = trees.lock {
        let lock = lock.of_resource_pack().to_string();
        fs::write(folder.join(lock::FILE_NAME), lock).map_err(err)?;
    }
    output::create_zip_from_directory(&folder, zip).map_err(err)?;
    Ok(Some(zip.to_owned()))
}

/// One resource pack per identified mod jar, plain and bilingual, from the
/// rows the whole pack was made of. The plain one says what each line was
/// made from: the whole pack's lock isn't there for whoever has one mod.
/// Returns the uploads, then the jars skipped and the jars whose pack could
/// not be made.
#[allow(clippy::too_many_arguments)]
fn mod_packs(
    job: &JobDir,
    config: &OutputConfig,
    rows: &[FileOutput],
    lanes: &[LaneFile],
    left: &[LaneFile],
    new: &[NewLines],
    review: &Review,
    share: &ModShare,
    destination: &Path,
    names: &Names,
    painted: &Painted,
) -> Result<(Vec<ModUpload>, usize, usize), String> {
    let mut by_jar: BTreeMap<&str, Vec<FileOutput>> = BTreeMap::new();
    for row in rows {
        if let Some(jar) = jar_of(&row.source_path)
            && !row.fresh.is_empty()
        {
            by_jar.entry(jar).or_default().push(row.clone());
        }
    }
    let described = painted.recipes.iter().flat_map(|(_, paths)| paths);
    for jar in described.filter_map(|path| jar_of(path)) {
        by_jar.entry(jar).or_default();
    }
    if by_jar.is_empty() {
        return Ok((Vec::new(), 0, 0));
    }
    let counts = jar_counts(review, left, new, &job.record.target)?;
    let (mut packs, mut skipped, mut failed) = (Vec::new(), 0, 0);
    for (index, (jar, mut jar_rows)) in by_jar.into_iter().enumerate() {
        let Some(identity) = share.identities.get(jar) else {
            skipped += 1;
            continue;
        };
        let mut game_versions = identity.game_versions.clone();
        if game_versions.is_empty() {
            let job_version: Vec<String> = job
                .record
                .options
                .minecraft_version
                .iter()
                .cloned()
                .collect();
            game_versions = crate::mods::minecraft_versions(&job_version);
        }
        if game_versions.is_empty() {
            skipped += 1;
            continue;
        }
        let dir = destination.join("mods").join(index.to_string());
        let mut jar_config = config.clone();
        jar_config.output_dir = dir.to_string_lossy().into_owned();
        // A mod's pack names no modpack release.
        jar_config.modpack = None;
        jar_config.description = None;
        jar_config.at_top = painted.shared_in(jar).at_top();
        let plain = output::generate(&jar_config, &jar_rows)
            .map_err(err)
            .and_then(|trees| resource_zip(&jar_config, trees, &dir.join("resource_pack.zip")));
        let plain = match plain {
            Ok(Some(plain)) => plain,
            Ok(None) => {
                skipped += 1;
                continue;
            }
            Err(_) => {
                failed += 1;
                continue;
            }
        };
        annotate_bilingual(&mut jar_rows, lanes);
        jar_config.description = Some(bilingual_description(&jar_config, names));
        jar_config.at_top.clear();
        let bilingual = output::generate_trees(&jar_config, &jar_rows)
            .map_err(err)
            .and_then(|trees| {
                resource_zip(&jar_config, trees, &dir.join("resource_pack_bilingual.zip"))
            });
        let _ = fs::remove_dir_all(jar_config.resourcepack_dir());
        let _ = fs::remove_dir_all(jar_config.overrides_dir());
        let Ok(bilingual) = bilingual else {
            failed += 1;
            continue;
        };
        let file = jar.rsplit('/').next().unwrap_or(jar);
        let count = counts.get(jar);
        let (total, translated, failed_rows, skipped_rows) = count.map_or((0, 0, 0, 0), |c| {
            (c.total, c.translated, c.failed, c.skipped)
        });
        let coverage = (translated as f64 * 100.0
            / total.saturating_sub(skipped_rows).max(1) as f64)
            .min(100.0);
        let name = mod_category(file);
        let name = name.trim_start_matches("Mod: ").trim();
        let version = identity
            .file_name
            .as_deref()
            .unwrap_or(file)
            .trim_end_matches(".jar");
        packs.push(ModUpload {
            curseforge_id: identity.project_id,
            curseforge_file_id: Some(identity.file_id),
            name: (!name.is_empty()).then(|| prefix(name, 200, usize::MAX).to_owned()),
            version: (!version.is_empty()).then(|| prefix(version, 100, usize::MAX).to_owned()),
            game_versions,
            loader: share.loader.clone(),
            stats: PackStats {
                total_entries: Some(total),
                translated_entries: Some(translated),
                failed_entries: Some(failed_rows),
                coverage_percent: Some((coverage * 100.0).round() / 100.0),
                ..Default::default()
            },
            files: ModFiles {
                resource_pack: Some(plain),
                resource_pack_bilingual: bilingual,
            },
        });
    }
    Ok((packs, skipped, failed))
}

/// Register the mod packs in batches the site accepts. A failed batch
/// counts its mods as failed; the whole pack is already published.
async fn share_mod_packs(
    web: &WebClient,
    batch: &ModBatchMetadata,
    packs: Vec<ModUpload>,
    mut outcome: ModShareOutcome,
    cancel: &CancellationToken,
) -> ModShareOutcome {
    for chunk in packs.chunks(MAX_MOD_BATCH) {
        let upload = ModBatchUpload {
            metadata: batch.clone(),
            mods: chunk.to_vec(),
        };
        match web.upload_mod_batch(&upload, cancel).await {
            Ok(receipt) => {
                let shared = receipt.packs.len().min(chunk.len());
                outcome.shared += shared;
                outcome.failed += chunk.len() - shared;
            }
            // A mod the client refuses must not cost the rest of its batch.
            Err(WebError::InvalidInput(_)) if chunk.len() > 1 => {
                for module in chunk {
                    let single = ModBatchUpload {
                        metadata: batch.clone(),
                        mods: vec![module.clone()],
                    };
                    match web.upload_mod_batch(&single, cancel).await {
                        Ok(receipt) if !receipt.packs.is_empty() => outcome.shared += 1,
                        Err(error) if may_have_registered(&error) => outcome.unknown += 1,
                        _ => outcome.failed += 1,
                    }
                }
            }
            Err(error) if may_have_registered(&error) => outcome.unknown += chunk.len(),
            Err(_) => outcome.failed += chunk.len(),
        }
    }
    outcome
}

/// Mods per `/api/translations/batch` call: each carries up to two archive
/// uploads at once, and macOS allows 256 open files by default.
const MAX_MOD_BATCH: usize = 40;

/// Mod packs staged with a publication, shared once the whole pack's
/// receipt is kept. The staging folder lives as long as this does.
pub struct PendingMods {
    _dir: TempDir,
    batch: ModBatchMetadata,
    packs: Vec<ModUpload>,
    outcome: ModShareOutcome,
}

impl fmt::Debug for PendingMods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingMods")
            .field("packs", &self.packs.len())
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

impl PendingMods {
    /// The outcome already, when no mod pack is left to upload.
    pub fn finished(&self) -> Option<ModShareOutcome> {
        self.packs.is_empty().then_some(self.outcome)
    }

    /// The mods shared, skipped and failed; never fails the publication.
    pub async fn share(self, web: &WebClient, cancel: &CancellationToken) -> ModShareOutcome {
        share_mod_packs(web, &self.batch, self.packs, self.outcome, cancel).await
    }
}

/// The resource pack `primary` as one pack for each mod namespace. They hold
/// its compressed members as they are, so nothing can be in one and not in
/// the other.
fn namespace_archives(primary: &Path, out: &Path, names: &Names) -> Result<Vec<PathBuf>, String> {
    let mut base =
        zip::ZipArchive::new(BufReader::new(File::open(primary).map_err(err)?)).map_err(err)?;
    let metadata = base
        .index_for_name("pack.mcmeta")
        .ok_or("the resource pack has no pack.mcmeta")?;
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for index in 0..base.len() {
        if let Some(Ok(name)) = base.name_for_index(index)
            && let Some((namespace, _)) = name
                .strip_prefix("assets/")
                .and_then(|rest| rest.split_once('/'))
        {
            groups.entry(namespace.to_owned()).or_default().push(index);
        }
    }
    let mut paths = Vec::with_capacity(groups.len());
    // A pack named like one of its mods keeps its own name; the mod's gets " (2)".
    let mut taken: HashSet<String> = [(false, false), (false, true), (true, false), (true, true)]
        .into_iter()
        .map(|(bilingual, overrides)| names.zip(bilingual, overrides).to_lowercase())
        .collect();
    for (namespace, assets) in groups {
        let name = names.mod_pack(&namespace, &mut taken);
        let path = out.join(&name);
        let file = File::create_new(&path).map_err(|error| err(at(&name, error)))?;
        let mut zip = zip::ZipWriter::new(file);
        for index in std::iter::once(metadata).chain(assets) {
            let member = base.by_index_raw(index).map_err(err)?;
            zip.raw_copy_file(member)
                .map_err(|error| err(at(&name, error.into())))?;
        }
        zip.finish().map_err(|error| err(at(&name, error.into())))?;
        paths.push(path);
    }
    Ok(paths)
}

/// What an export made, and what it goes without.
#[derive(Debug)]
pub struct Exported {
    pub files: Vec<(ExportKind, PathBuf)>,
    /// Pictures with their words translated.
    pub pictures: usize,
    pub withheld: Withheld,
}

/// Write what the job delivers of `files` as folders into `out`, not packed,
/// with `moru.lock` beside them. `fonts` are for the words in its pictures.
pub fn export_folders(
    job: &JobDir,
    fonts: FontShelf<'_>,
    out: &Path,
    files: &[LaneFile],
) -> Result<GenerationResult, String> {
    let record = &job.record;
    let readings = Readings::load(job).map_err(err)?;
    let mut lanes = files.to_vec();
    lanes.extend(readings.files(&record.source, &record.target));
    lanes.retain(|file| !record.options.leaves_out(&file.path));
    let (mut rows, _) = Review::new(job).file_outputs(&lanes).map_err(err)?;
    let painted = Painted::of(job, readings, &rows, fonts)?;
    painted.take_undrawn(&mut rows);
    let mut config = output_config(job, &out.to_string_lossy()).map_err(err)?;
    config.pictures = painted.files;
    let mut result = output::generate(&config, &rows).map_err(err)?;
    result.refused.extend(painted.undrawn);
    Ok(result)
}

/// How to draw the job's pictures, for players who have the originals. `fonts`
/// are to draw them here first: only one with all of its words has a recipe.
pub fn recipes_of(job: &JobDir, fonts: FontShelf<'_>) -> Result<Recipes, String> {
    let record = &job.record;
    let readings = Readings::load(job).map_err(err)?;
    let mut lanes = readings.files(&record.source, &record.target);
    lanes.retain(|file| !record.options.leaves_out(&file.path));
    let (rows, _) = Review::new(job).file_outputs(&lanes).map_err(err)?;
    Ok(Painted::of(job, readings, &rows, fonts)?.shared)
}

/// Export into a new folder inside `out`, named after the modpack folder.
/// `fonts` are for the words in its pictures.
pub fn export_job(job: &JobDir, fonts: FontShelf<'_>, out: &Path) -> Result<Exported, String> {
    export_job_with_options(
        job,
        fonts,
        out,
        ManualExportOptions::default(),
        &PackName::folder(job),
        None,
    )
}

/// The files an export or upload carries, by kind, in a fixed order.
fn kinds(files: PackFiles) -> impl Iterator<Item = (ExportKind, PathBuf)> {
    [
        (ExportKind::ResourcePack, files.resource_pack),
        (ExportKind::Overrides, files.overrides),
        (
            ExportKind::ResourcePackBilingual,
            files.resource_pack_bilingual,
        ),
        (ExportKind::OverridesBilingual, files.overrides_bilingual),
        (ExportKind::MoruLock, files.moru_lock),
    ]
    .into_iter()
    .filter_map(|(kind, path)| Some((kind, path?)))
}

/// Exports become visible all at once, in a new folder named like the
/// pack's files, inside `out`, which is created when missing. Failure never
/// publishes a partial folder, and choosing a directory holding someone
/// else's files never overwrites them. A rebuild of the `previous` folder
/// takes its place when that folder can move, so the folder people opened
/// keeps its name.
pub fn export_job_with_options(
    job: &JobDir,
    fonts: FontShelf<'_>,
    out: &Path,
    options: ManualExportOptions,
    pack: &PackName,
    previous: Option<&Path>,
) -> Result<Exported, String> {
    let names = Names::new(&job.record.target, pack);
    let stage = fs::create_dir_all(out)
        .and_then(|()| Builder::new().prefix(".moru-").tempdir_in(out))
        .map_err(|error| err(at(out.display(), error)))?;
    let prepared = prepare(job, stage.path(), None, options, &names, None, fonts)?;
    let files: Vec<_> = kinds(prepared.files)
        .chain(
            prepared
                .namespace_packs
                .into_iter()
                .map(|path| (ExportKind::ModPack, path)),
        )
        .collect();
    let base = out.join(names.folder(1));
    let target = match previous {
        Some(previous) if previous == base && replace_folder(stage.path(), previous) => base,
        _ => publish_folder(stage.path(), out, &names)?,
    };
    // The rename consumed the old path; do not let TempDir try to remove it.
    let _ = stage.keep();
    let files = files
        .into_iter()
        .map(|(kind, path)| {
            let name = path.file_name().expect("generated export file");
            (kind, target.join(name))
        })
        .collect();
    Ok(Exported {
        files,
        pictures: prepared.pictures,
        withheld: prepared.withheld,
    })
}

/// Rename the finished stage to the first free `<base>`, `<base> (2)`, …
fn publish_folder(stage: &Path, out: &Path, names: &Names) -> Result<PathBuf, String> {
    for n in 1..=1000 {
        let target = out.join(names.folder(n));
        match output::publish_new_directory(stage, &target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(err(at(target.display(), error))),
        }
    }
    Err("This folder already holds too many exports of the pack.".into())
}

/// Move `previous` into a hidden sibling, give the stage its name, then let
/// the sibling go with the old files. False leaves `previous` as it was,
/// e.g. while Windows holds one of its files open.
fn replace_folder(stage: &Path, previous: &Path) -> bool {
    let Some(aside) = previous
        .parent()
        .and_then(|out| Builder::new().prefix(".moru-").tempdir_in(out).ok())
    else {
        return false;
    };
    let old = aside.path().join("old");
    if fs::rename(previous, &old).is_err() {
        return false;
    }
    if output::publish_new_directory(stage, previous).is_ok() {
        return true;
    }
    if fs::rename(&old, previous).is_err() {
        // Never delete the last good export: it stays in the hidden sibling.
        let _ = aside.keep();
    }
    false
}

#[derive(Debug)]
pub enum PublishError {
    Prepare(String),
    Upload(WebError),
}

impl PublishError {
    /// A timed-out or invalid response is not proof that registration failed.
    pub fn may_have_registered(&self) -> bool {
        match self {
            Self::Upload(
                WebError::Cancelled
                | WebError::Timeout(Operation::RegisterPack | Operation::RegisterMap)
                | WebError::Network(Operation::RegisterPack | Operation::RegisterMap)
                | WebError::Protocol {
                    operation: Operation::RegisterPack | Operation::RegisterMap,
                    ..
                },
            ) => true,
            Self::Upload(WebError::Http {
                operation: Operation::RegisterPack | Operation::RegisterMap,
                status,
                ..
            }) => !matches!(*status, 400 | 401 | 403 | 429),
            _ => false,
        }
    }
}

impl fmt::Display for PublishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prepare(error) => f.write_str(error),
            Self::Upload(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for PublishError {}

impl From<String> for PublishError {
    fn from(error: String) -> Self {
        Self::Prepare(error)
    }
}

/// Local publication outcome. Only the receipt comes from the web service.
#[derive(Debug)]
pub struct JobPublication {
    pub receipt: PackReceipt,
    pub excluded_source_files: usize,
    /// What the published files leave in the source language.
    pub withheld: Withheld,
    /// The review revision the published files reflect.
    pub review_revision: u64,
    /// Per-mod sharing's result, once [`PendingMods::share`] ran.
    pub mods: Option<ModShareOutcome>,
    /// The mod packs to share, when sharing was asked for: the caller keeps
    /// the whole pack's receipt first, then shares them.
    pub pending_mods: Option<PendingMods>,
}

/// Publish only the immutable, validated review snapshot. The staging directory outlives the PUTs and is removed on every exit path.
/// `fonts` are to draw its pictures here first: how to draw them goes up, and
/// never a picture. With `share`, each identified mod jar's own pack is staged for
/// [`JobPublication::pending_mods`]; sharing never fails the publication.
pub async fn publish_job(
    job: &JobDir,
    fonts: FontShelf<'_>,
    mut metadata: PackMetadata,
    web: &WebClient,
    cancel: &CancellationToken,
    share: Option<&ModShare>,
) -> Result<JobPublication, PublishError> {
    let sharing = share.cloned();
    let approved = job.record.clone();
    let root = job
        .dir
        .parent()
        .ok_or_else(|| "invalid job directory".to_owned())?
        .to_owned();
    let (data, offline) = (fonts.data.to_owned(), fonts.offline);
    let staging = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let fonts = FontShelf {
            data: &data,
            offline,
        };
        let job = still_approved(&root, &approved)?;
        let dir = TempDir::new().map_err(err)?;
        // Upload slots go by kind; the staged files share the export names.
        let names = Names::new(
            &job.record.target,
            &PackName {
                name: metadata.modpack_name.clone(),
                version: metadata.modpack_version.clone(),
            },
        );
        let Prepared {
            files,
            excluded_source_files,
            withheld,
            revision,
            mod_packs,
            mods_skipped,
            mods_failed,
            ..
        } = prepare(
            &job,
            dir.path(),
            Some(&mut metadata),
            ManualExportOptions::default(),
            &names,
            sharing.as_ref(),
            fonts,
        )?;
        // The site's announcement of the whole pack counts its mod packs.
        if sharing.is_some() {
            metadata.mod_pack_count = Some(u32::try_from(mod_packs.len()).unwrap_or(u32::MAX));
        }
        let upload = PackUpload { metadata, files };
        Ok((
            dir,
            upload,
            excluded_source_files,
            withheld,
            revision,
            (mod_packs, mods_skipped, mods_failed),
        ))
    });
    let (dir, upload, excluded_source_files, withheld, review_revision, mod_packs) = tokio::select! {
        result = staging => result.map_err(err)??,
        () = cancel.cancelled() => return Err("publication cancelled".to_owned().into()),
    };
    let receipt = web
        .upload_pack(&upload, cancel)
        .await
        .map_err(PublishError::Upload)?;
    let pending_mods = match share {
        Some(_) => {
            let (packs, skipped, failed) = mod_packs;
            let metadata = &upload.metadata;
            Some(PendingMods {
                _dir: dir,
                batch: ModBatchMetadata {
                    modpack_curseforge_id: metadata.curseforge_id,
                    modpack_name: metadata.modpack_name.clone(),
                    modpack_version: metadata.modpack_version.clone(),
                    source_lang: metadata.source_lang.clone(),
                    target_lang: metadata.target_lang.clone(),
                    is_manual_translation: metadata.is_manual_translation,
                },
                packs,
                outcome: ModShareOutcome {
                    skipped,
                    failed,
                    ..ModShareOutcome::default()
                },
            })
        }
        None => None,
    };
    Ok(JobPublication {
        receipt,
        excluded_source_files,
        withheld,
        review_revision,
        mods: None,
        pending_mods,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No picture can be drawn with these.
    fn no_fonts() -> FontShelf<'static> {
        FontShelf {
            data: Path::new("no-fonts"),
            offline: true,
        }
    }

    use moru_core::archive::{Archive, NewMember, write_zip};
    use moru_translate::JobState;
    use moru_translate::budget::{Attempt, Outcome};
    use moru_translate::job::Fallback;
    use moru_translate::model::fallback::{ChainRole, ModelSwitch, SwitchCause};
    use serde_json::{Value, json};

    const EXCLUDED_BOOK: NewMember<'static> = NewMember {
        name: "data/alpha/patchouli_books/hidden/en_us/entries/private_book.json",
        data: br#"{"name":"Read the NEVER_SEND_PRIVATE_BOOK chapter."}"#,
        deflate: false,
    };

    fn installable_job(temp: &TempDir, mixed: bool) -> JobDir {
        let pack = temp.path().join("pack");
        fs::create_dir_all(pack.join("mods")).unwrap();
        let a = "assets/alpha/lang/en_us.json";
        let b = "assets/beta/lang/en_us.json";
        let extra = "kubejs/assets/pack/lang/en_us.json";
        fs::create_dir_all(pack.join(extra).parent().unwrap()).unwrap();
        let data = [
            (a, "item.alpha.one"),
            (b, "item.beta.two"),
            (extra, "gui.pack.extra"),
        ]
        .map(|(path, key)| {
            (
                path,
                key,
                serde_json::to_vec(&json!({(key):"Read the book"})).unwrap(),
            )
        });
        let mut members: Vec<_> = data[..2]
            .iter()
            .map(|(name, _, bytes)| NewMember {
                name,
                data: bytes,
                deflate: false,
            })
            .collect();
        if mixed {
            members.push(EXCLUDED_BOOK);
        }
        let zip = write_zip(&members).unwrap();
        fs::write(pack.join("mods/both.jar"), zip).unwrap();
        fs::write(pack.join(extra), &data[2].2).unwrap();
        let entries = data.map(|(path,key,_)| json!({
            "file": if path == extra { path.to_owned() } else { format!("mods/both.jar!/{path}") },
            "key":key,"source_text":"Read the book","translated_text":"책 읽기","errors":[],"status":"passed"
        }));
        finished_job(temp, &pack, &entries)
    }

    fn finished_job(temp: &TempDir, pack: &Path, entries: &[Value]) -> JobDir {
        let job = JobDir::create(
            &temp.path().join("jobs"),
            JobRecord {
                id: "export".into(),
                modpack: pack.to_str().unwrap().into(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: "test/model".into(),
                options: Default::default(),
                state: JobState::Completed,
                pause: None,
                usage: Default::default(),
                created_ms: 1,
                updated_ms: 2,
            },
        )
        .unwrap();
        let stats = Stats {
            total_entries: entries.len(),
            ..Default::default()
        };
        job.write_result(&json!({"job":"export","entries":entries,"stats":stats}))
            .unwrap();
        job
    }

    /// A picture nobody can draw into without its font keeps its words, and
    /// they are listed; the text around it is delivered.
    #[test]
    fn a_picture_without_its_font_stays_as_it_is() {
        let temp = TempDir::new().unwrap();
        let mut job = installable_job(&temp, false);
        let button = "config/fancymenu/assets/exit.png";
        let picture = moru_core::textures::Rgba {
            width: 64,
            height: 32,
            pixels: vec![[20, 20, 60, 255]; 64 * 32],
        };
        let png = picture.png();
        let pack = temp.path().join("pack");
        fs::create_dir_all(pack.join(button).parent().unwrap()).unwrap();
        fs::write(pack.join(button), &png).unwrap();
        let id = moru_core::textures::id_of(&png);
        let readings = json!({"read": {&id: {
            "file": button, "key": id, "width": 64, "height": 32,
            "place": "in the menus", "pieces": [{
                "text": "EXIT", "box": [200, 200, 800, 800],
                "role": "words", "color": "#ffffff",
            }],
        }}});
        fs::write(job.dir.join("pictures.json"), readings.to_string()).unwrap();
        let row = format!("{id}.0_text");
        let mut entries: Vec<Value> =
            serde_json::from_slice::<Value>(&fs::read(job.dir.join(RESULT_FILE)).unwrap()).unwrap()
                ["entries"]
                .as_array()
                .unwrap()
                .clone();
        entries.push(json!({
            "file": button, "key": row, "source_text": "EXIT",
            "translated_text": "나가기", "errors": [], "status": "passed",
        }));
        let stats = Stats {
            total_entries: entries.len(),
            ..Default::default()
        };
        job.write_result(&json!({"job": "export", "entries": entries, "stats": stats}))
            .unwrap();

        let exported = export_job(&job, no_fonts(), &temp.path().join("exports")).unwrap();
        assert_eq!(exported.pictures, 0);
        let [left] = &exported.withheld.rows[..] else {
            panic!("{:?}", exported.withheld);
        };
        assert_eq!(
            (left.id.file.as_str(), left.id.key.as_str()),
            (button, &*row)
        );
        assert!(
            left.reasons[0].starts_with("the font "),
            "{:?}",
            left.reasons
        );
        let file = |wanted| {
            let mut files = exported.files.iter();
            &files.find(|(kind, _)| *kind == wanted).unwrap().1
        };
        let mut overrides = Archive::open(file(ExportKind::Overrides)).unwrap();
        let mut has = |path: &str| overrides.read(path).unwrap().is_some();
        assert!(has("kubejs/assets/pack/lang/ko_kr.json") && !has(button));
        let lock = lock::Lock::read(file(ExportKind::MoruLock)).unwrap();
        assert!(lock.files().keys().all(|path| !path.ends_with(".png")));

        // It holds back nothing else that goes up.
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let stage = tempfile::tempdir().unwrap();
        let published = prepare(
            &job,
            stage.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        )
        .unwrap();
        assert_eq!(published.withheld, exported.withheld);
        let pack = published.files.resource_pack.unwrap();
        let members = Archive::open(&pack).unwrap().names();
        assert!(!members.contains(&crate::recipes::FILE_NAME.to_owned()));
        let strings = metadata.stats_v2.unwrap().strings.unwrap();
        assert_eq!((strings.total, strings.translated), (Some(4), Some(3)));

        // As folders it is the same.
        let lane = |path: &str, key: &str| LaneFile {
            path: path.into(),
            handler: "language".into(),
            namespace: "pack".into(),
            source: [(key.to_owned(), "Read the book".to_owned())].into(),
            existing: Default::default(),
        };
        let files = [lane("kubejs/assets/pack/lang/en_us.json", "gui.pack.extra")];
        let folder = temp.path().join("folders");
        let made = export_folders(&job, no_fonts(), &folder, &files).unwrap();
        assert_eq!((made.override_files.len(), made.refused.len()), (1, 1));
        assert!(!folder.join("overrides").join(button).exists());

        // Left out by the person, nobody misses it.
        job.record.options.scope = Some(moru_translate::Scope {
            kinds: [moru_translate::TextKind::Pictures].into(),
            ..Default::default()
        });
        job.save().unwrap();
        let exported = export_job(&job, no_fonts(), &temp.path().join("exports")).unwrap();
        assert!(exported.withheld.is_empty(), "{:?}", exported.withheld);
    }

    /// One row of a guide: `(source, saved translation, saved status)`.
    type Page = (&'static str, &'static str, &'static str);

    fn guide_path(entry: &str) -> String {
        format!("mods/guide.jar!/assets/guide/patchouli_books/book/en_us/entries/{entry}.json")
    }

    /// A finished job over a mod's guidebook, its rows as an earlier version
    /// of the app saved them.
    fn guide_job(temp: &TempDir, book: &[(&str, &[Page])]) -> JobDir {
        let pack = temp.path().join("pack");
        fs::create_dir_all(pack.join("mods")).unwrap();
        let files: Vec<(String, Vec<u8>)> = book
            .iter()
            .map(|(entry, pages)| {
                let pages: Vec<_> = pages
                    .iter()
                    .map(|(source, ..)| json!({"type": "patchouli:text", "text": source}))
                    .collect();
                let path = guide_path(entry);
                let member = path.split_once("!/").unwrap().1.to_owned();
                (member, json!({"pages": pages}).to_string().into_bytes())
            })
            .collect();
        let members: Vec<_> = files
            .iter()
            .map(|(name, data)| NewMember {
                name,
                data,
                deflate: false,
            })
            .collect();
        fs::write(pack.join("mods/guide.jar"), write_zip(&members).unwrap()).unwrap();
        let entries: Vec<_> = book
            .iter()
            .flat_map(|(entry, pages)| {
                pages
                    .iter()
                    .enumerate()
                    .map(move |(at, (source, text, status))| {
                        json!({
                            "file": guide_path(entry),
                            "key": format!("pages[{at}].text"),
                            "source_text": source,
                            "translated_text": text,
                            "errors": [],
                            "status": status,
                        })
                    })
            })
            .collect();
        finished_job(temp, &pack, &entries)
    }

    /// The page texts of a guide entry inside a delivered resource pack.
    fn delivered_pages(zip: &Path, entry: &str) -> Option<Vec<String>> {
        let name = format!("assets/guide/patchouli_books/book/ko_kr/entries/{entry}.json");
        let bytes = Archive::open(zip).unwrap().read(&name).unwrap()?;
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        let pages = page["pages"].as_array().unwrap();
        Some(
            pages
                .iter()
                .map(|page| page["text"].as_str().unwrap().to_owned())
                .collect(),
        )
    }

    /// Everything a delivery withheld, as `(entry, key, first reason)`.
    fn withheld_pages(withheld: &Withheld) -> Vec<(String, &str, &str)> {
        assert!(withheld.files.is_empty(), "{:?}", withheld.files);
        withheld
            .rows
            .iter()
            .map(|row| {
                assert_eq!(row.status, EntryStatus::Failed);
                let entry = row.id.file.rsplit('/').next().unwrap();
                (
                    entry.trim_end_matches(".json").to_owned(),
                    row.id.key.as_str(),
                    row.reasons[0].as_str(),
                )
            })
            .collect()
    }

    /// The same job exported and prepared for publication.
    fn delivered(job: &JobDir, temp: &TempDir) -> [(PathBuf, Withheld); 2] {
        let exported = export_job(job, no_fonts(), &temp.path().join("exports")).unwrap();
        let pack = exported
            .files
            .into_iter()
            .find_map(|(kind, path)| (kind == ExportKind::ResourcePack).then_some(path));
        let stage = temp.path().join("publish");
        fs::create_dir(&stage).unwrap();
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let options = ManualExportOptions::default();
        let prepared = prepare(
            job,
            &stage,
            Some(&mut metadata),
            options,
            &names(),
            None,
            no_fonts(),
        )
        .unwrap();
        assert_eq!(
            metadata.stats.failed_entries,
            Some(prepared.withheld.failed() as u64)
        );
        [
            (pack.unwrap(), exported.withheld),
            (prepared.files.resource_pack.unwrap(), prepared.withheld),
        ]
    }

    /// Ad Astra's own Korean page has two pages for the English three, so the
    /// job kept the text of another page, markup and all.
    #[test]
    fn a_row_that_changes_markup_stays_behind_alone() {
        let temp = tempfile::tempdir().unwrap();
        let job = guide_job(
            &temp,
            &[(
                "the_moon",
                &[
                    ("The Moon is grey.", "달은 회색이에요.", "passed"),
                    (
                        "The Moon has no air.",
                        "$(k:jump)로 높이 뛰어요.",
                        "skipped",
                    ),
                    (
                        "Press $(k:jump) to float.",
                        "$(k:jump)를 눌러 떠올라요.",
                        "passed",
                    ),
                ],
            )],
        );
        for (pack, withheld) in delivered(&job, &temp) {
            assert_eq!(
                withheld_pages(&withheld),
                [(
                    "the_moon".to_owned(),
                    "pages[1].text",
                    "markup $(k:jump) added or duplicated (1x); do not invent markup"
                )]
            );
            assert_eq!(
                delivered_pages(&pack, "the_moon").unwrap(),
                [
                    "달은 회색이에요.",
                    "The Moon has no air.",
                    "$(k:jump)를 눌러 떠올라요.",
                ]
            );
        }
    }

    #[test]
    fn every_refused_row_is_named_at_once_and_a_mendable_one_is_mended() {
        let temp = tempfile::tempdir().unwrap();
        let link = ("See [Oil](https://a.b/oil).", "오일을 보세요.", "warning");
        let tile = (
            "$(item)Aphorism Tiles/$ show text.",
            "$(item)격언 타일$은 글을 보여 줘요.",
            "warning",
        );
        let job = guide_job(
            &temp,
            &[
                ("entity_filter", &[tile, link]),
                ("lubricant", &[link]),
                ("aphorism_tile", &[link, tile]),
            ],
        );
        let reason = "markup https://a.b/oil dropped (1x); it must appear exactly as in the source";
        let mended = "$(item)격언 타일/$은 글을 보여 줘요.";
        for (pack, withheld) in delivered(&job, &temp) {
            assert_eq!(
                withheld_pages(&withheld),
                [
                    ("entity_filter".to_owned(), "pages[1].text", reason),
                    ("lubricant".to_owned(), "pages[0].text", reason),
                    ("aphorism_tile".to_owned(), "pages[0].text", reason),
                ]
            );
            assert_eq!(
                delivered_pages(&pack, "entity_filter").unwrap(),
                [mended, link.0]
            );
            assert_eq!(
                delivered_pages(&pack, "aphorism_tile").unwrap(),
                [link.0, mended]
            );
            // Nothing of it is translated: the mod's own page stays in place.
            assert_eq!(delivered_pages(&pack, "lubricant"), None);
        }
    }

    #[test]
    fn a_job_with_nothing_to_install_says_what_stands_in_the_way() {
        let temp = tempfile::tempdir().unwrap();
        let page = ("See [Oil](https://a.b/oil).", "오일을 보세요.", "warning");
        let job = guide_job(&temp, &[("oil", &[page])]);
        let because = format!(
            ": {} / pages[0].text: markup https://a.b/oil dropped (1x); it must appear exactly as in the source",
            guide_path("oil")
        );
        let exports = temp.path().join("exports");
        assert_eq!(
            export_job(&job, no_fonts(), &exports).unwrap_err(),
            format!("no installable translations in this job{because}")
        );
        assert_eq!(fs::read_dir(&exports).unwrap().count(), 0);
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let refusal = prepare(
            &job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        );
        assert_eq!(
            refusal.err().unwrap(),
            format!("no translated rows can be delivered{because}")
        );
    }

    /// A mod deleted after its translation, a file nobody may read: the rest
    /// of the pack is still delivered.
    #[test]
    fn a_source_that_cannot_be_read_is_left_out_with_its_cause() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, false);
        fs::remove_file(Path::new(&job.record.modpack).join("mods/both.jar")).unwrap();
        let exported = export_job(&job, no_fonts(), &temp.path().join("exports")).unwrap();
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let published = prepare(
            &job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        )
        .unwrap();
        assert!(published.files.resource_pack.is_none());
        for (withheld, overrides) in [
            (
                &exported.withheld,
                exported
                    .files
                    .iter()
                    .any(|(kind, _)| *kind == ExportKind::Overrides),
            ),
            (&published.withheld, published.files.overrides.is_some()),
        ] {
            assert!(overrides);
            let files: Vec<_> = withheld
                .files
                .iter()
                .map(|file| (file.file.as_str(), file.reason.as_str(), file.rows))
                .collect();
            assert_eq!(
                files,
                [
                    (
                        "mods/both.jar!/assets/alpha/lang/en_us.json",
                        "not found",
                        1
                    ),
                    ("mods/both.jar!/assets/beta/lang/en_us.json", "not found", 1),
                ]
            );
            assert!(withheld.rows.is_empty());
        }
    }

    #[test]
    fn an_output_folder_that_cannot_be_used_is_named_with_the_cause() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, false);
        // Missing folders are made.
        let deep = temp.path().join("a/b/c");
        export_job(&job, no_fonts(), &deep).unwrap();
        let file = temp.path().join("taken");
        fs::write(&file, "").unwrap();
        let error = export_job(&job, no_fonts(), &file.join("exports")).unwrap_err();
        assert!(
            error.starts_with(&format!("{}: ", file.join("exports").display())),
            "{error}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = temp.path().join("locked");
            fs::create_dir(&locked).unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
            // An administrator writes there all the same.
            if fs::write(locked.join("probe"), "").is_err() {
                assert_eq!(
                    export_job(&job, no_fonts(), &locked).unwrap_err(),
                    format!("{}: access denied", locked.display())
                );
            }
        }
    }

    fn pack() -> PackName {
        PackName {
            name: "FTB Evolution Lite".into(),
            version: Some("1.4.0".into()),
        }
    }

    fn names() -> Names {
        Names::new("ko_kr", &pack())
    }

    fn file_names(files: &[(ExportKind, PathBuf)]) -> BTreeSet<(ExportKind, &str)> {
        files
            .iter()
            .map(|(kind, path)| (*kind, path.file_name().unwrap().to_str().unwrap()))
            .collect()
    }

    #[test]
    fn manual_variants_keep_primary_outputs_and_split_only_reviewed_base_assets() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, false);
        let out = temp.path().join("exports");
        fs::create_dir(&out).unwrap();

        let files = export_job_with_options(
            &job,
            no_fonts(),
            &out,
            ManualExportOptions {
                bilingual: false,
                per_mod: true,
            },
            &pack(),
            None,
        )
        .unwrap()
        .files;
        let dir = out.join("FTB Evolution Lite 한글패치 1.4.0");
        assert!(files.iter().all(|(_, p)| p.parent() == Some(dir.as_path())));
        assert_eq!(
            file_names(&files),
            BTreeSet::from([
                (
                    ExportKind::ResourcePack,
                    "FTB Evolution Lite 한글패치 1.4.0.zip"
                ),
                (
                    ExportKind::Overrides,
                    "FTB Evolution Lite 한글패치 1.4.0 덮어쓰기.zip"
                ),
                (ExportKind::MoruLock, "moru.lock"),
                (ExportKind::ModPack, "alpha 한글패치.zip"),
                (ExportKind::ModPack, "beta 한글패치.zip"),
            ])
        );
        let mut base = Archive::open(&dir.join("FTB Evolution Lite 한글패치 1.4.0.zip")).unwrap();
        for ns in ["alpha", "beta"] {
            let name = format!("assets/{ns}/lang/ko_kr.json");
            let mut split = Archive::open(&dir.join(format!("{ns} 한글패치.zip"))).unwrap();
            assert_eq!(split.members().len(), 2);
            assert_eq!(
                split.read("pack.mcmeta").unwrap().unwrap(),
                base.read("pack.mcmeta").unwrap().unwrap()
            );
            let bytes = split.read(&name).unwrap().unwrap();
            assert_eq!(bytes, base.read(&name).unwrap().unwrap());
            let table: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert!(table.as_object().unwrap().values().any(|v| v == "책 읽기"));
        }
        drop(base);
        // The same pack again: a numbered folder beside the first, same file names.
        let default =
            export_job_with_options(&job, no_fonts(), &out, Default::default(), &pack(), None)
                .unwrap()
                .files;
        let again = out.join("FTB Evolution Lite 한글패치 1.4.0 (2)");
        assert!(
            default
                .iter()
                .all(|(_, p)| p.parent() == Some(again.as_path()))
        );
        assert_eq!(
            file_names(&default),
            BTreeSet::from([
                (
                    ExportKind::ResourcePack,
                    "FTB Evolution Lite 한글패치 1.4.0.zip"
                ),
                (
                    ExportKind::Overrides,
                    "FTB Evolution Lite 한글패치 1.4.0 덮어쓰기.zip"
                ),
                (
                    ExportKind::ResourcePackBilingual,
                    "FTB Evolution Lite 한글패치 1.4.0 원문 병기.zip"
                ),
                (
                    ExportKind::OverridesBilingual,
                    "FTB Evolution Lite 한글패치 1.4.0 원문 병기 덮어쓰기.zip"
                ),
                (ExportKind::MoruLock, "moru.lock"),
            ])
        );
        assert_eq!(fs::read_dir(&out).unwrap().count(), 2);

        // A rebuild of the first folder takes its place and keeps its name.
        let rebuilt = export_job_with_options(
            &job,
            no_fonts(),
            &out,
            Default::default(),
            &pack(),
            Some(&dir),
        )
        .unwrap()
        .files;
        assert_eq!(file_names(&rebuilt), file_names(&default));
        assert!(
            rebuilt
                .iter()
                .all(|(_, p)| p.parent() == Some(dir.as_path()) && p.is_file())
        );
        assert!(!dir.join("alpha 한글패치.zip").exists());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 2);

        // The command line names the folder after the modpack folder.
        let cli = export_job(&job, no_fonts(), &temp.path().join("cli")).unwrap();
        assert!(cli.withheld.is_empty());
        assert!(cli.files.contains(&(
            ExportKind::ResourcePack,
            temp.path().join("cli/pack 한글패치/pack 한글패치.zip")
        )));
    }

    #[test]
    fn names_speak_the_target_language_and_hold_on_every_host() {
        let all = |target: &str, name: &str, version: Option<&str>| {
            let names = Names::new(
                target,
                &PackName {
                    name: name.into(),
                    version: version.map(Into::into),
                },
            );
            [
                names.zip(false, false),
                names.zip(false, true),
                names.zip(true, false),
                names.zip(true, true),
                names.folder(1),
                names.folder(2),
            ]
        };
        assert_eq!(
            all("ko_kr", "FTB Evolution Lite", Some("1.4.0")),
            [
                "FTB Evolution Lite 한글패치 1.4.0.zip",
                "FTB Evolution Lite 한글패치 1.4.0 덮어쓰기.zip",
                "FTB Evolution Lite 한글패치 1.4.0 원문 병기.zip",
                "FTB Evolution Lite 한글패치 1.4.0 원문 병기 덮어쓰기.zip",
                "FTB Evolution Lite 한글패치 1.4.0",
                "FTB Evolution Lite 한글패치 1.4.0 (2)",
            ]
        );
        assert_eq!(
            all("ja_JP", "FTB Evolution Lite", Some("1.4.0")),
            [
                "FTB Evolution Lite 日本語 1.4.0.zip",
                "FTB Evolution Lite 日本語 1.4.0 上書き.zip",
                "FTB Evolution Lite 日本語 1.4.0 原文併記.zip",
                "FTB Evolution Lite 日本語 1.4.0 原文併記 上書き.zip",
                "FTB Evolution Lite 日本語 1.4.0",
                "FTB Evolution Lite 日本語 1.4.0 (2)",
            ]
        );
        // Without a version the name has none; other languages use their own name.
        assert_eq!(all("ko_kr", "Create", None)[0], "Create 한글패치.zip");
        assert_eq!(all("ko_kr", "Create", Some(" . "))[4], "Create 한글패치");
        assert_eq!(
            all("zh_tw", "Create", None)[3],
            "Create 繁體中文 雙語 覆蓋.zip"
        );
        assert_eq!(
            all("de_de", "Create", None)[1],
            "Create Deutsch Overrides.zip"
        );
        assert_eq!(all("eo_uy", "Create", None)[0], "Create eo_uy.zip");
        // Characters Windows reserves, controls, bidi overrides and edge dots go.
        assert_eq!(
            all(
                "ko_kr",
                " Create: Above/Beyond?\u{202e} * \"v2\"\t.. ",
                Some("1.0.")
            )[0],
            "Create Above Beyond v2 한글패치 1.0.zip"
        );
        assert_eq!(
            all("ko_kr", "CON.v2", None)[1],
            "_CON.v2 한글패치 덮어쓰기.zip"
        );
        assert_eq!(all("ko_kr", "???", Some("2.0"))[0], "한글패치 2.0.zip");

        // A mod named like the pack, or like a Windows device, keeps a usable name.
        let names = Names::new(
            "ko_kr",
            &PackName {
                name: "Create".into(),
                version: None,
            },
        );
        let mut taken = HashSet::from([names.zip(false, false).to_lowercase()]);
        assert_eq!(
            names.mod_pack("create", &mut taken),
            "create 한글패치 (2).zip"
        );
        assert_eq!(names.mod_pack("con.x", &mut taken), "_con.x 한글패치.zip");
        assert_eq!(names.mod_pack("alpha", &mut taken), "alpha 한글패치.zip");
        let ja = Names::new("ja_jp", &pack());
        assert_eq!(
            ja.mod_pack("alpha", &mut HashSet::new()),
            "alpha 日本語.zip"
        );
    }

    #[test]
    fn a_long_pack_name_ends_with_a_whole_word_and_leaves_no_bracket_open() {
        let file = |name: &str, version: &str| {
            let version = (!version.is_empty()).then(|| version.to_owned());
            let name = name.to_owned();
            Names::new("ko_kr", &PackName { name, version }).zip(false, false)
        };
        const WAR: &str =
            "The Last War - TaCZ Guns And Adventure (Survival Horror Zombie Apocalypse)";
        for (name, version, expected) in [
            (
                WAR,
                "1.20.1-63.0.0",
                "The Last War - TaCZ Guns And Adventure 한글패치 1.20.1-63.0.0.zip",
            ),
            // Short enough: nothing is touched, whatever it looks like.
            (
                "Remain [Zombie + SCP Apocalypse (Beta",
                "",
                "Remain [Zombie + SCP Apocalypse (Beta 한글패치.zip",
            ),
            (
                "The Longest Modpack Name Anybody Ever Came Up With For Fun - Reforged and Remastered",
                "1.0",
                "The Longest Modpack Name Anybody Ever Came Up With For Fun - Reforged and 한글패치 1.0.zip",
            ),
            (
                "(The Longest Modpack Name Anybody Ever Came Up With For Fun, Reforged and Remastered)",
                "",
                "The Longest Modpack Name Anybody Ever Came Up With For Fun, Reforged and 한글패치.zip",
            ),
        ] {
            assert_eq!(file(name, version), expected);
        }
        // A name without spaces is cut between characters, never inside one.
        let astronauts = file(&"👩\u{200d}🚀".repeat(40), "2");
        assert_eq!(
            astronauts,
            format!("{} 한글패치 2.zip", "👩\u{200d}🚀".repeat(15))
        );
        assert_eq!(
            file(&"각".repeat(200), &"9".repeat(40)),
            format!("{} 한글패치 {}.zip", "각".repeat(54), "9".repeat(24))
        );

        // The app's own export folder below the longest Windows account name.
        let root = r"C:\Users\\AppData\Local\gg.moru.workbench\jobs\\exports\".len() + 20 + 32;
        for target in ["ko_kr", "ja_jp", "en_us", "id_id", "xx_yy"] {
            for name in ["W", "가", "👩\u{200d}🚀", "word "] {
                let names = Names::new(
                    target,
                    &PackName {
                        name: name.repeat(300),
                        version: Some("1.20.1-63.0.0-hotfix.2024.12".into()),
                    },
                );
                let folder = names.folder(1);
                for file in [names.zip(true, true), names.zip(false, false)] {
                    let units = |text: &str| text.encode_utf16().count();
                    assert!(root + units(&folder) + 1 + units(&file) <= 259, "{file}");
                    for name in [&file, &names.folder(1000)] {
                        assert!(name.len() <= 255, "{name}");
                        validate_relative_path(name).unwrap();
                    }
                }
            }
        }
    }

    #[test]
    fn publication_uses_only_supported_members_and_discloses_no_exclusion_details() {
        for mixed in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let job = installable_job(&temp, mixed);
            let mut metadata = PackMetadata {
                modpack_name: "Fixture".into(),
                ..Default::default()
            };
            let prepared = prepare(
                &job,
                temp.path(),
                Some(&mut metadata),
                Default::default(),
                &names(),
                None,
                no_fonts(),
            )
            .unwrap();
            assert_eq!(prepared.excluded_source_files, usize::from(mixed));
            let public = json!({"metadata": metadata, "v2": metadata.stats_v2});
            // An omitted author note must stay omitted: the site can match an
            // existing release even when the client did not send pack_id.
            assert!(public["metadata"].get("description").is_none());
            assert!(public["metadata"].get("changelog").is_none());
            assert_eq!(
                public["v2"]["files"]
                    .get("supported_files_only")
                    .and_then(|v| v.as_bool()),
                mixed.then_some(true),
            );
            for stats in [&public["metadata"]["stats"], &public["v2"]["strings"]] {
                assert_eq!(
                    stats
                        .get("coverage_percent")
                        .map(|value| value.as_f64().unwrap()),
                    (!mixed).then_some(100.0),
                );
            }
            let forbidden = [
                "private_book",
                "NEVER_SEND_PRIVATE_BOOK",
                "both.jar",
                &job.record.modpack,
            ];
            let public = public.to_string();
            assert!(!public.contains("excluded_source_files"));
            for needle in forbidden {
                assert!(!public.contains(needle));
            }
            let files = prepared.files;
            let lock = fs::read_to_string(files.moru_lock.unwrap()).unwrap();
            assert_eq!(lock::Lock::parse(&lock).unwrap().entry_count(), 3);
            for needle in forbidden {
                assert!(!lock.contains(needle));
            }
            for (resource, path) in [
                (true, files.resource_pack),
                (true, files.resource_pack_bilingual),
                (false, files.overrides),
                (false, files.overrides_bilingual),
            ] {
                let path = path.unwrap();
                let mut zip = Archive::open(&path).unwrap();
                let names: BTreeSet<_> = zip.names().into_iter().collect();
                let expected: &[&str] = if resource {
                    &[
                        "pack.mcmeta",
                        "pack.png",
                        "assets/alpha/lang/ko_kr.json",
                        "assets/beta/lang/ko_kr.json",
                    ]
                } else {
                    &["kubejs/assets/pack/lang/ko_kr.json"]
                };
                assert_eq!(names, expected.iter().map(|s| s.to_string()).collect());
                for name in names {
                    let bytes = zip.read(&name).unwrap().unwrap();
                    for needle in forbidden {
                        assert!(
                            !bytes
                                .windows(needle.len())
                                .any(|window| window == needle.as_bytes())
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_pack_on_another_game_version_is_not_published_unless_the_job_never_knew_one() {
        let temp = tempfile::tempdir().unwrap();
        let mut job = installable_job(&temp, true);
        fs::write(
            Path::new(&job.record.modpack).join("manifest.json"),
            br#"{"manifestType":"minecraftModpack","minecraft":{"version":"1.21.1"}}"#,
        )
        .unwrap();
        let publish = |job: &JobDir| {
            let mut metadata = PackMetadata {
                modpack_name: "Fixture".into(),
                ..PackMetadata::default()
            };
            let options = ManualExportOptions::default();
            prepare(
                job,
                temp.path(),
                Some(&mut metadata),
                options,
                &names(),
                None,
                no_fonts(),
            )
            .map(|_| ())
        };
        job.record.options.minecraft_version = Some("1.20.1".into());
        assert!(
            publish(&job)
                .unwrap_err()
                .contains("Minecraft version has changed")
        );
        // 2.0 could not read every launcher's files, so this is news to the
        // job and not a change of the pack.
        job.record.options.minecraft_version = None;
        assert_eq!(publish(&job), Ok(()));
    }

    #[test]
    fn an_upload_has_a_public_name_and_a_line_that_still_fits() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, true);
        let root = Path::new(&job.record.modpack);
        let mut metadata = PackMetadata::default();
        let publish = |metadata: &mut PackMetadata| {
            let prepared = prepare(
                &job,
                temp.path(),
                Some(metadata),
                Default::default(),
                &names(),
                None,
                no_fonts(),
            );
            prepared.map(|prepared| prepared.withheld.failed())
        };
        metadata.modpack_name.clone_from(&job.record.modpack);
        let refused = publish(&mut metadata).unwrap_err();
        assert!(refused.contains("not a local path"));
        metadata.modpack_name = "Fixture".into();
        metadata.modpack_version = Some(r"C:\Users\local\instance".into());
        let refused = publish(&mut metadata).unwrap_err();
        assert!(refused.contains("not a local path"));
        metadata.modpack_version = None;

        // The mod has neither of its two lines any more, the pack has its own.
        let without = write_zip(&[EXCLUDED_BOOK]).unwrap();
        fs::write(root.join("mods/both.jar"), without).unwrap();
        assert_eq!(publish(&mut metadata), Ok(2));
        fs::remove_file(root.join("kubejs/assets/pack/lang/en_us.json")).unwrap();
        let refused = publish(&mut metadata).unwrap_err();
        assert!(refused.contains("no translated rows can be delivered"));
    }

    #[test]
    fn partial_publication_preserves_caller_supplied_notes_verbatim() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, true);
        let description = "𠀀".repeat(2500);
        let changelog = "작성자가 남긴 변경 기록\n두 번째 줄";
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            description: Some(description.clone()),
            changelog: Some(changelog.into()),
            ..Default::default()
        };
        let prepared = prepare(
            &job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        )
        .unwrap();
        assert!(prepared.excluded_source_files > 0);
        assert_eq!(metadata.description.as_deref(), Some(description.as_str()));
        assert_eq!(metadata.changelog.as_deref(), Some(changelog));
    }

    #[test]
    fn publication_leaves_unfinished_rows_in_the_source_language_like_an_export() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, false);
        let root = Path::new(&job.record.modpack).to_owned();
        let alpha = "assets/alpha/lang/en_us.json";
        let beta = "assets/beta/lang/en_us.json";
        let extra = "kubejs/assets/pack/lang/en_us.json";
        let sources = [
            json!({"item.alpha.one": "Read the book", "item.alpha.broken": "Mend the anvil"}),
            json!({"item.beta.two": "Read the book"}),
            json!({"gui.pack.extra": "Read the book", "gui.pack.later": "Open the gate"}),
        ]
        .map(|table| serde_json::to_vec(&table).unwrap());
        let members = [(alpha, &sources[0]), (beta, &sources[1])].map(|(name, data)| NewMember {
            name,
            data,
            deflate: false,
        });
        fs::write(root.join("mods/both.jar"), write_zip(&members).unwrap()).unwrap();
        fs::write(root.join(extra), &sources[2]).unwrap();
        let rows = [
            (alpha, "item.alpha.one", "Read the book"),
            (alpha, "item.alpha.broken", "Mend the anvil"),
            (beta, "item.beta.two", "Read the book"),
            (extra, "gui.pack.extra", "Read the book"),
            (extra, "gui.pack.later", "Open the gate"),
        ];
        let save = |statuses: [&str; 5]| {
            let entries: Vec<_> = rows
                .iter()
                .zip(statuses)
                .map(|(&(path, key, source), status)| {
                    json!({
                        "file": if path == extra { path.to_owned() } else { format!("mods/both.jar!/{path}") },
                        "key": key,
                        "source_text": source,
                        "translated_text": (status == "passed").then_some("책 읽기"),
                        "errors": [],
                        "status": status,
                    })
                })
                .collect();
            let stats = Stats {
                total_entries: entries.len(),
                ..Default::default()
            };
            job.write_result(&json!({"job": "export", "entries": entries, "stats": stats}))
                .unwrap();
        };
        save(["passed", "failed", "passed", "passed", "pending"]);

        let published = temp.path().join("published");
        fs::create_dir(&published).unwrap();
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let prepared = prepare(
            &job,
            &published,
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        )
        .unwrap();
        assert_eq!(
            (prepared.withheld.failed(), prepared.withheld.pending()),
            (1, 1)
        );
        assert_eq!(metadata.stats.failed_entries, Some(1));
        assert_eq!(metadata.stats.translated_entries, Some(3));
        assert_eq!(metadata.stats.coverage_percent, Some(60.0));
        let strings = metadata
            .stats_v2
            .as_ref()
            .and_then(|v2| v2.strings.as_ref())
            .unwrap();
        assert_eq!(
            (strings.total, strings.failed, strings.pending),
            (Some(5), Some(1), Some(1))
        );
        assert_eq!(strings.coverage_percent, Some(60.0));
        let lock = fs::read_to_string(prepared.files.moru_lock.as_ref().unwrap()).unwrap();
        assert_eq!(lock::Lock::parse(&lock).unwrap().entry_count(), 3);

        // Players see the source text for withheld rows: absent from the
        // resource pack, unchanged in the full override file.
        let read = |zip: &Path, name: &str| -> serde_json::Value {
            let bytes = Archive::open(zip).unwrap().read(name).unwrap().unwrap();
            serde_json::from_slice(&bytes).unwrap()
        };
        let resource_lang = "assets/alpha/lang/ko_kr.json";
        let override_lang = "kubejs/assets/pack/lang/ko_kr.json";
        let pack = prepared.files.resource_pack.as_deref().unwrap();
        let overrides = prepared.files.overrides.as_deref().unwrap();
        assert_eq!(
            read(pack, resource_lang),
            json!({"item.alpha.one": "책 읽기"})
        );
        assert_eq!(
            read(overrides, override_lang),
            json!({"gui.pack.extra": "책 읽기", "gui.pack.later": "Open the gate"})
        );
        let out = temp.path().join("exports");
        fs::create_dir(&out).unwrap();
        let exported: BTreeMap<_, _> = export_job_with_options(
            &job,
            no_fonts(),
            &out,
            ManualExportOptions {
                bilingual: false,
                per_mod: false,
            },
            &self::pack(),
            None,
        )
        .unwrap()
        .files
        .into_iter()
        .collect();
        assert_eq!(
            read(&exported[&ExportKind::ResourcePack], resource_lang),
            read(pack, resource_lang)
        );
        assert_eq!(
            read(&exported[&ExportKind::Overrides], override_lang),
            read(overrides, override_lang)
        );

        save(["failed", "failed", "pending", "failed", "pending"]);
        let refused = prepare(
            &job,
            &published,
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        );
        let refused = refused.err().unwrap();
        assert!(refused.contains("no translated rows can be delivered"));
    }

    /// Mods for 1.12 and earlier write their namespace as they like, and a
    /// device name is only a problem for a file on Windows.
    #[test]
    fn a_namespace_that_makes_no_file_name_still_gets_its_pack() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join("primary.zip");
        let members = [
            "pack.mcmeta",
            "pack.png",
            "assets/IC2/lang/ko_kr.lang",
            "assets/ic2/lang/ko_kr.lang",
            "assets/con/lang/ko_kr.json",
        ]
        .map(|name| NewMember {
            name,
            data: name.as_bytes(),
            deflate: false,
        });
        fs::write(&primary, write_zip(&members).unwrap()).unwrap();
        let packs = namespace_archives(&primary, temp.path(), &names()).unwrap();
        let mut contents: Vec<_> = packs
            .iter()
            .map(|path| {
                let name = path.file_name().unwrap().to_str().unwrap();
                (name, Archive::open(path).unwrap().names())
            })
            .collect();
        contents.sort_unstable();
        let pack = |member: &str| vec!["pack.mcmeta".to_owned(), member.to_owned()];
        assert_eq!(
            contents,
            [
                ("IC2 한글패치.zip", pack("assets/IC2/lang/ko_kr.lang")),
                ("con 한글패치.zip", pack("assets/con/lang/ko_kr.json")),
                ("ic2 한글패치 (2).zip", pack("assets/ic2/lang/ko_kr.lang")),
            ]
        );
    }

    #[test]
    fn only_a_definitive_rejection_makes_registration_safe_to_retry() {
        let registration_status = |status| {
            PublishError::Upload(WebError::Http {
                operation: Operation::RegisterPack,
                status,
                retry_after: None,
            })
        };
        for status in [400, 401, 403, 429] {
            assert!(!registration_status(status).may_have_registered());
        }
        for status in [200, 409, 500, 504] {
            assert!(registration_status(status).may_have_registered());
        }
        for error in [
            WebError::Timeout(Operation::RegisterPack),
            WebError::Network(Operation::RegisterPack),
            WebError::Protocol {
                operation: Operation::RegisterPack,
                reason: "unexpected JSON response",
            },
            WebError::Cancelled,
        ] {
            assert!(PublishError::Upload(error).may_have_registered());
        }
        for error in [
            WebError::Network(Operation::UploadSlots),
            WebError::Timeout(Operation::PutArtifact),
        ] {
            assert!(!PublishError::Upload(error).may_have_registered());
        }
        assert!(!PublishError::Prepare("invalid export".into()).may_have_registered());
    }

    #[test]
    fn no_installable_archive_carries_the_lock() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, false);
        let out = temp.path().join("exports");
        fs::create_dir(&out).unwrap();
        let every_variant = ManualExportOptions {
            bilingual: true,
            per_mod: true,
        };
        let exported =
            export_job_with_options(&job, no_fonts(), &out, every_variant, &pack(), None)
                .unwrap()
                .files;
        let lock_beside = exported[0].1.parent().unwrap().join(lock::FILE_NAME);
        assert!(exported.contains(&(ExportKind::MoruLock, lock_beside.clone())));
        assert!(lock_beside.is_file());

        let stage = tempfile::tempdir().unwrap();
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let upload = prepare(
            &job,
            stage.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        )
        .unwrap()
        .files;
        // The upload sends the lock as its own file, never inside an archive.
        let uploaded_lock = upload.moru_lock.clone().unwrap();
        assert_eq!(uploaded_lock, stage.path().join(lock::FILE_NAME));
        assert_eq!(lock::Lock::read(&uploaded_lock).unwrap().entry_count(), 3);

        let archives: Vec<PathBuf> = exported
            .into_iter()
            .chain(kinds(upload))
            .filter(|(kind, _)| *kind != ExportKind::MoruLock)
            .map(|(_, path)| path)
            .collect();
        // Primary, bilingual and two per-mod packs, both overrides, then the
        // four archives the upload carries.
        assert_eq!(archives.len(), 10);
        for archive in &archives {
            let names = Archive::open(archive).unwrap().names();
            assert!(names.iter().any(|name| name.ends_with("/ko_kr.json")));
            assert!(
                !names.iter().any(|name| name.ends_with(lock::FILE_NAME)),
                "{}: {names:?}",
                archive.display()
            );
        }
    }

    #[test]
    fn parts_left_out_are_not_delivered_and_never_count_as_covered() {
        let temp = tempfile::tempdir().unwrap();
        let mut job = installable_job(&temp, false);
        job.record.options.scope = Some(scope::Scope {
            files: BTreeSet::from([
                "mods/both.jar!/assets/beta/".to_owned(),
                "kubejs/".to_owned(),
            ]),
            ..Default::default()
        });
        job.save().unwrap();
        // What a run with this scope leaves: the rows it covers.
        let mut result: serde_json::Value =
            serde_json::from_slice(&fs::read(job.dir.join(RESULT_FILE)).unwrap()).unwrap();
        result["stats"]["total_entries"] = json!(1);
        job.write_result(&result).unwrap();
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let share = ModShare {
            identities: BTreeMap::from([(
                "mods/both.jar".to_owned(),
                ModIdentity {
                    project_id: 1,
                    file_id: 2,
                    game_versions: vec!["1.20.1".into()],
                    file_name: None,
                    source: crate::mods::IdentitySource::Fingerprint,
                },
            )]),
            loader: None,
        };
        let prepared = prepare(
            &job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            Some(&share),
            no_fonts(),
        )
        .unwrap();
        assert!(prepared.files.overrides.is_none());
        let pack = Archive::open(prepared.files.resource_pack.as_deref().unwrap())
            .unwrap()
            .names();
        assert!(pack.contains(&"assets/alpha/lang/ko_kr.json".to_owned()));
        assert!(!pack.iter().any(|name| name.contains("beta")));
        // One of the pack's three lines, however complete the job is.
        let covered = |percent: Option<f64>, expected: f64| {
            assert!((percent.unwrap() - expected).abs() < 0.01, "{percent:?}");
        };
        covered(metadata.stats.coverage_percent, 100.0 / 3.0);
        let strings = metadata.stats_v2.unwrap().strings.unwrap();
        assert_eq!(
            (strings.total, strings.translated, strings.pending),
            (Some(3), Some(1), Some(2))
        );
        let [module] = prepared.mod_packs.as_slice() else {
            panic!("one jar, one pack");
        };
        assert_eq!(module.stats.total_entries, Some(2));
        covered(module.stats.coverage_percent, 50.0);
    }

    #[test]
    fn of_a_picture_only_how_to_draw_all_of_it_goes_up() {
        let output = |path: &str, words: &[&str]| {
            let words = words.iter().enumerate();
            let fresh: moru_core::parsers::Entries = words
                .map(|(at, text)| (format!("p.{at}_text"), (*text).to_owned()))
                .collect();
            FileOutput {
                source_path: path.to_owned(),
                full: fresh.clone(),
                fresh,
                namespace: String::new(),
                source: Default::default(),
                origins: Default::default(),
            }
        };
        let (own, copy) = (
            "mods/ours.jar!/assets/ours/textures/exit.png",
            "mods/theirs.jar!/assets/theirs/textures/exit.png",
        );
        let (partly, here) = ("config/menu/partly.png", "config/menu/here.png");
        let same = "config/menu/tnt.png";
        let text = "kubejs/assets/ours/lang/en_us.json";
        let recipe = Recipe {
            of: moru_recipe::hash(b"a file"),
            coarse: true,
            pieces: Vec::new(),
        };
        let painted = Painted {
            undrawn: vec![RefusedRow {
                source_path: partly.to_owned(),
                key: "p.0_text".to_owned(),
                reasons: vec!["unclear".to_owned()],
            }],
            recipes: vec![(recipe, vec![own.to_owned(), copy.to_owned()])],
            ..Default::default()
        };
        let mut rows = vec![
            output(own, &["나가기"]),
            output(text, &["책 읽기"]),
            output(partly, &["시작", "설정"]),
            output(here, &["도움말"]),
            FileOutput {
                source: [("p.0_text".to_owned(), "TNT".to_owned())].into(),
                ..output(same, &["TNT"])
            },
        ];
        painted.take_undrawn(&mut rows);
        let left = painted.unshared(&rows).into_iter();
        let left: Vec<_> = left.map(|file| (file.source_path, file.reason)).collect();
        let stays = |path: &str, why: &str| (path.to_owned(), why.to_owned());
        assert_eq!(left, [stays(partly, BESIDE), stays(here, ONLY_HERE)]);
        let paths = |rows: &[FileOutput]| -> Vec<String> {
            rows.iter().map(|file| file.source_path.clone()).collect()
        };
        assert_eq!(paths(&painted.take_shared(&mut rows)), [own, same]);
        assert_eq!(paths(&rows), [text]);

        // Each mod's pack says it of what lies in that mod.
        let namespaces = |jar: &str| -> Vec<String> {
            let file: Value = serde_json::from_slice(&painted.shared_in(jar).json()).unwrap();
            let of = file["pictures"].as_object().unwrap().keys();
            of.cloned().collect()
        };
        assert_eq!(namespaces("mods/ours.jar"), ["ours"]);
        assert_eq!(namespaces("mods/theirs.jar"), ["theirs"]);
        assert!(painted.shared_in("mods/none.jar").at_top().is_empty());
    }

    /// The job is one the released 2.2.0 made of the pack beside it. That one
    /// read the menu's line in three pieces, took the letter in the picture
    /// for a word, and never saw the lines on the title.
    #[test]
    fn a_job_of_2_2_0_goes_up_with_all_that_still_fits() {
        const ID: &str = "7679dc8b37ad";
        let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/job-2.2.0");
        let temp = TempDir::new().unwrap();
        let jobs = temp.path().join("jobs");
        fs::create_dir_all(jobs.join(ID)).unwrap();
        let pack = serde_json::to_string(&kept.join("pack")).unwrap();
        for file in fs::read_dir(kept.join("job")).unwrap() {
            let file = file.unwrap();
            let text = fs::read_to_string(file.path()).unwrap();
            let text = text.replace("\"PACK\"", &pack);
            fs::write(jobs.join(ID).join(file.file_name()), text).unwrap();
        }
        let job = JobDir::open(&jobs, ID).unwrap();
        let mut metadata = PackMetadata {
            modpack_name: "Lantern".into(),
            ..Default::default()
        };
        let prepared = prepare(
            &job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        )
        .unwrap();

        let lang = "assets/lantern/lang/ko_kr.json";
        let mut resources = Archive::open(&prepared.files.resource_pack.unwrap()).unwrap();
        let lines = resources.read(lang).unwrap().unwrap();
        let lines: Value = serde_json::from_slice(&lines).unwrap();
        assert_eq!(
            lines,
            json!({"item.lantern.oil": "등잔 기름", "gui.lantern.refuel": "등불에 기름 넣기"})
        );
        let left = prepared.withheld.rows.iter();
        let left: Vec<_> = left
            .map(|row| (row.id.key.as_str(), row.reasons[0].as_str()))
            .collect();
        let changed = "the source text changed after the translation";
        let font = "the font Galmuri14 could not be fetched: offline mode (--offline)";
        assert_eq!(
            left,
            [
                ("element[1].source", changed),
                ("element[1].source.part[1]", changed),
                ("element[1].source.part[2]", changed),
                ("231954cb171a6c79.1_text", changed),
                ("231954cb171a6c79.0_text", font),
            ]
        );
        assert_eq!(prepared.withheld.new_lines(), 2);
        let strings = metadata.stats_v2.unwrap().strings.unwrap();
        assert_eq!(
            (
                strings.total,
                strings.translated,
                strings.failed,
                strings.pending
            ),
            (Some(9), Some(2), Some(5), Some(2))
        );
    }

    #[test]
    fn a_mods_own_pack_says_how_to_draw_its_pictures() {
        let temp = TempDir::new().unwrap();
        let job = installable_job(&temp, false);
        let recipe = Recipe {
            of: moru_recipe::hash(b"a file"),
            coarse: true,
            pieces: Vec::new(),
        };
        let picture = |path: &str| (recipe.clone(), vec![path.to_owned()]);
        let painted = Painted {
            recipes: vec![
                picture("mods/both.jar!/assets/alpha/textures/exit.png"),
                picture("mods/drawn.jar!/assets/drawn/textures/exit.png"),
            ],
            ..Default::default()
        };
        let identity = ModIdentity {
            project_id: 238_222,
            file_id: 5_101_366,
            game_versions: vec!["1.20.1".into()],
            file_name: None,
            source: crate::mods::IdentitySource::Fingerprint,
        };
        let jars = ["mods/both.jar", "mods/drawn.jar"];
        let share = ModShare {
            identities: jars.map(|jar| (jar.to_owned(), identity.clone())).into(),
            loader: None,
        };
        let line = |text: &str| [("item.alpha.one".to_owned(), text.to_owned())];
        let rows = [FileOutput {
            source_path: "mods/both.jar!/assets/alpha/lang/en_us.json".to_owned(),
            fresh: line("책 읽기").into(),
            full: line("책 읽기").into(),
            namespace: "alpha".to_owned(),
            source: line("Read the book").into(),
            origins: Default::default(),
        }];
        let (packs, skipped, failed) = mod_packs(
            &job,
            &output_config(&job, "").unwrap(),
            &rows,
            &[],
            &[],
            &[],
            &Review::new(&job),
            &share,
            temp.path(),
            &names(),
            &painted,
        )
        .unwrap();
        assert_eq!((packs.len(), skipped, failed), (2, 0, 0));
        let members = |path: &Option<PathBuf>| {
            let path = path.as_deref();
            path.map(|path| Archive::open(path).unwrap().names())
        };
        let description = crate::recipes::FILE_NAME.to_owned();
        let [both, drawn] = [0, 1].map(|at| &packs[at].files);
        let plain = members(&both.resource_pack).unwrap();
        assert!(plain.contains(&description));
        assert!(plain.contains(&"assets/alpha/lang/ko_kr.json".to_owned()));
        let bilingual = members(&both.resource_pack_bilingual).unwrap();
        assert!(!bilingual.contains(&description));
        // One with nothing but pictures gets a pack too.
        let mut plain = members(&drawn.resource_pack).unwrap();
        plain.sort_unstable();
        assert_eq!(plain, [&*description, "pack.mcmeta", "pack.png"]);
        assert_eq!(members(&drawn.resource_pack_bilingual), None);
    }

    #[test]
    fn identified_jars_get_their_own_packs_from_the_published_rows() {
        let temp = tempfile::tempdir().unwrap();
        let job = installable_job(&temp, false);
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let identity = ModIdentity {
            project_id: 238_222,
            file_id: 5_101_366,
            game_versions: vec!["1.20.1".into()],
            file_name: Some("both-1.0.jar".into()),
            source: crate::mods::IdentitySource::Fingerprint,
        };
        let share = ModShare {
            identities: BTreeMap::from([("mods/both.jar".to_owned(), identity)]),
            loader: Some("forge".into()),
        };
        let prepared = prepare(
            &job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            Some(&share),
            no_fonts(),
        )
        .unwrap();
        assert_eq!((prepared.mods_skipped, prepared.mods_failed), (0, 0));
        let [pack] = prepared.mod_packs.as_slice() else {
            panic!("one jar, one pack: {}", prepared.mod_packs.len());
        };
        assert_eq!(
            (pack.curseforge_id, pack.curseforge_file_id),
            (238_222, Some(5_101_366))
        );
        assert_eq!(pack.name.as_deref(), Some("Both"));
        assert_eq!(pack.version.as_deref(), Some("both-1.0"));
        assert_eq!(pack.loader.as_deref(), Some("forge"));
        assert_eq!(pack.game_versions, ["1.20.1"]);
        assert_eq!(
            (pack.stats.total_entries, pack.stats.translated_entries),
            (Some(2), Some(2))
        );
        // Only the jar's own files, never the pack's loose ones.
        let plain = pack.files.resource_pack.as_deref().unwrap();
        let members = Archive::open(plain).unwrap().names();
        assert!(members.contains(&"assets/alpha/lang/ko_kr.json".to_owned()));
        assert!(members.contains(&"assets/beta/lang/ko_kr.json".to_owned()));
        assert!(members.contains(&"pack.mcmeta".to_owned()));
        assert!(!members.iter().any(|name| name.contains("pack/lang")));
        let bilingual = pack.files.resource_pack_bilingual.as_deref().unwrap();
        let mut bilingual = Archive::open(bilingual).unwrap();
        let text = bilingual
            .read("assets/alpha/lang/ko_kr.json")
            .unwrap()
            .unwrap();
        assert!(String::from_utf8(text).unwrap().contains("Read the book"));

        // Which text its lines are from goes along, and nothing about the
        // modpack or the model.
        let text = Archive::open(plain).unwrap().read(lock::FILE_NAME).unwrap();
        let text = String::from_utf8(text.unwrap()).unwrap();
        for told in ["Fixture", "test/model", "modpack", "mods/", "pack/lang"] {
            assert!(!text.contains(told), "{told}: {text}");
        }
        let lock = lock::Lock::parse(&text).unwrap();
        assert_eq!(
            (lock.source.as_str(), lock.target.as_str()),
            ("en_us", "ko_kr")
        );
        let rows = lock.files().iter().flat_map(|(file, rows)| {
            let rows = rows.entries().iter();
            rows.map(move |(key, row)| (file.as_str(), key.as_str(), row))
        });
        let rows: Vec<_> = rows
            .map(|(file, key, row)| (file, key, row.source_hash(), row.translation()))
            .collect();
        let source = lock::hash(b"Read the book");
        assert_eq!(
            rows,
            [
                (
                    "resourcepack/assets/alpha/lang/ko_kr.json",
                    "item.alpha.one",
                    source,
                    "책 읽기"
                ),
                (
                    "resourcepack/assets/beta/lang/ko_kr.json",
                    "item.beta.two",
                    source,
                    "책 읽기"
                ),
            ]
        );
        assert!(!bilingual.names().contains(&lock::FILE_NAME.to_owned()));

        // A jar nobody identified is counted, not built.
        let elsewhere = temp.path().join("unnamed");
        fs::create_dir_all(&elsewhere).unwrap();
        let unnamed = prepare(
            &job,
            &elsewhere,
            Some(&mut metadata),
            Default::default(),
            &names(),
            Some(&ModShare::default()),
            no_fonts(),
        )
        .unwrap();
        assert!(unnamed.mod_packs.is_empty());
        assert_eq!(unnamed.mods_skipped, 1);
    }

    #[test]
    fn published_stats_credit_each_call_to_the_model_that_made_it() {
        let temp = tempfile::tempdir().unwrap();
        let mut job = installable_job(&temp, false);
        // A plan, which has no public API price, translates until its quota
        // runs out and a priced fallback takes over; the term model has its
        // own price.
        let (plan, fallback, terms) = (
            "chatgpt/gpt-6",
            "anthropic/claude-opus-5",
            "deepseek/deepseek-flash",
        );
        job.record.model = plan.into();
        job.record.options.fallbacks = vec![Fallback {
            model: fallback.into(),
            effort: None,
        }];
        job.record.options.terms_model = Some(terms.into());
        // The record counts every call: the journal's attempts, and two
        // slow-mode batches whose usage rides in `remote_end` records instead.
        job.record.usage = UsageTotals {
            calls: 8,
            input: 10_400,
            output: 1_790,
            cost: 0.625,
            ..Default::default()
        };
        job.save().unwrap();
        let journal = &job.checkpoint;
        journal.start(json!({"identity": "export"})).unwrap();
        // From before attempts named their model.
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(journal.path())
            .unwrap();
        io::Write::write_all(
            &mut file,
            b"{\"t\":\"usage\",\"input\":100,\"output\":10,\"cost\":0.0}\n",
        )
        .unwrap();
        let attempt = |model: &str, input: u64, output: u64, cost: f64, outcome: Outcome| {
            journal
                .record_attempt(&Attempt {
                    model: model.into(),
                    usage: UsageTotals {
                        calls: 1,
                        input,
                        output,
                        cost,
                        ..Default::default()
                    },
                    outcome,
                })
                .unwrap();
        };
        attempt(terms, 1_000, 100, 0.125, Outcome::Answered);
        attempt(plan, 2_000, 400, 0.0, Outcome::Answered);
        attempt(plan, 500, 0, 0.0, Outcome::Failed);
        journal
            .record_switch(&ModelSwitch {
                role: ChainRole::Translate,
                from: plan.into(),
                to: fallback.into(),
                cause: SwitchCause::Quota,
            })
            .unwrap();
        attempt(fallback, 3_000, 600, 0.25, Outcome::Answered);
        attempt(fallback, 3_000, 600, 0.25, Outcome::Answered);

        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        prepare(
            &job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            None,
            no_fonts(),
        )
        .unwrap();
        let v2 = serde_json::to_value(metadata.stats_v2.unwrap()).unwrap();
        // The job's model first, with the unnamed attempts and the batches;
        // the fallback's calls and cost are its own.
        assert_eq!(
            v2["roles"],
            json!([
                {"role": "translate", "maker": "openai", "model": "openai/gpt-6", "calls": 5, "input_tokens": 3_400,
                 "output_tokens": 490, "cache_read_tokens": 0, "cache_write_tokens": 0, "cost_usd": null},
                {"role": "terms", "maker": "deepseek", "model": "deepseek/deepseek-flash", "calls": 1, "input_tokens": 1_000,
                 "output_tokens": 100, "cache_read_tokens": 0, "cache_write_tokens": 0, "cost_usd": 0.125},
                {"role": "translate", "maker": "anthropic", "model": "anthropic/claude-opus-5", "calls": 2, "input_tokens": 6_000,
                 "output_tokens": 1_200, "cache_read_tokens": 0, "cache_write_tokens": 0, "cost_usd": 0.5},
            ])
        );
        assert_eq!(v2["cost"]["total_usd"], json!(0.625));
    }

    /// Everything a publication sends, as one text: the metadata, the lock and
    /// every member of the archives, those of its mod among them.
    fn published(temp: &TempDir, job: &JobDir) -> (serde_json::Value, String) {
        let mut metadata = PackMetadata {
            modpack_name: "Fixture".into(),
            ..Default::default()
        };
        let identity = ModIdentity {
            project_id: 1,
            file_id: 2,
            game_versions: vec!["1.20.1".into()],
            file_name: None,
            source: crate::mods::IdentitySource::Fingerprint,
        };
        let share = ModShare {
            identities: BTreeMap::from([("mods/both.jar".to_owned(), identity)]),
            loader: None,
        };
        let prepared = prepare(
            job,
            temp.path(),
            Some(&mut metadata),
            Default::default(),
            &names(),
            Some(&share),
            no_fonts(),
        )
        .unwrap();
        let metadata = json!({"pack": &metadata, "stats_v2": &metadata.stats_v2});
        let mut text = metadata.to_string();
        let files = prepared.files;
        text.push_str(&fs::read_to_string(files.moru_lock.unwrap()).unwrap());
        let [module] = &prepared.mod_packs[..] else {
            panic!("one jar, one pack: {}", prepared.mod_packs.len());
        };
        text.push_str(&serde_json::to_string(module).unwrap());
        for path in [
            files.resource_pack,
            files.overrides,
            files.resource_pack_bilingual,
            files.overrides_bilingual,
            module.files.resource_pack.clone(),
            module.files.resource_pack_bilingual.clone(),
        ]
        .into_iter()
        .flatten()
        {
            text.push_str(path.file_name().unwrap().to_str().unwrap());
            let mut archive = Archive::open(&path).unwrap();
            for name in archive.names() {
                text.push_str(&name);
                text.push_str(&String::from_utf8_lossy(
                    &archive.read(&name).unwrap().unwrap(),
                ));
            }
        }
        (metadata, text)
    }

    #[test]
    fn a_chatgpt_plans_job_is_published_as_the_makers_models_at_list_prices() {
        // The same calls through an API key and through either ChatGPT
        // sign-in: what moru.gg gets does not tell them apart.
        let publish = |provider: &str| {
            let temp = tempfile::tempdir().unwrap();
            let mut job = installable_job(&temp, false);
            job.record.model = format!("{provider}/gpt-6-luna");
            job.record.options.terms_model = Some(format!("{provider}/gpt-6-sol"));
            job.save().unwrap();
            let journal = &job.checkpoint;
            journal.start(json!({"identity": "export"})).unwrap();
            for (model, input, output) in [("gpt-6-luna", 40_000, 9_000), ("gpt-6-sol", 3_000, 500)]
            {
                let mut usage = moru_llm::Usage {
                    input,
                    output,
                    cache_read: 1_000,
                    ..Default::default()
                };
                let openai = moru_llm::catalog().model("openai", model).unwrap();
                moru_llm::cost::calculate_usage_cost(&openai.cost, &mut usage, None);
                journal
                    .record_attempt(&Attempt {
                        model: format!("{provider}/{model}"),
                        usage: UsageTotals {
                            calls: 1,
                            input,
                            output,
                            cache_read: 1_000,
                            // A plan's call bills nothing.
                            cost: if provider == "openai" {
                                usage.cost.total
                            } else {
                                0.0
                            },
                            ..Default::default()
                        },
                        outcome: Outcome::Answered,
                    })
                    .unwrap();
            }
            published(&temp, &job)
        };
        let (api, _) = publish("openai");
        for route in ["openai-codex", "chatgpt"] {
            let (metadata, text) = publish(route);
            for trace in ["codex", "chatgpt", "plan", "subscription"] {
                assert!(!text.to_lowercase().contains(trace), "{route}: {trace}");
            }
            let models: Vec<_> = metadata["stats_v2"]["roles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|role| role["model"].as_str().unwrap())
                .collect();
            assert_eq!(models, ["openai/gpt-6-luna", "openai/gpt-6-sol"]);
            let cost = |value: &serde_json::Value| {
                value["stats_v2"]["cost"]["total_usd"].as_f64().unwrap()
            };
            assert!(cost(&api) > 0.0);
            assert!((cost(&metadata) - cost(&api)).abs() < 1e-12, "{route}");
        }
    }

    /// A batch whose answer was lost may be on the site: it is never
    /// counted as failed, and is not sent again.
    #[test]
    fn a_lost_batch_answer_may_have_registered() {
        let http = |status| WebError::Http {
            operation: Operation::RegisterMods,
            status,
            retry_after: None,
        };
        assert!(may_have_registered(&WebError::Timeout(
            Operation::RegisterMods
        )));
        assert!(may_have_registered(&WebError::Network(
            Operation::RegisterMods
        )));
        assert!(may_have_registered(&http(502)));
        assert!(!may_have_registered(&http(400)));
        assert!(!may_have_registered(&http(429)));
        assert!(!may_have_registered(&WebError::Timeout(
            Operation::UploadSlots
        )));
        assert!(!may_have_registered(&WebError::InvalidInput("bad mod")));
    }
}
