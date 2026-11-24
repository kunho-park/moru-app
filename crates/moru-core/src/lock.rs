//! `moru.lock`: what a modpack translation is, entry by entry, so a pack
//! update, someone else's pack or a second contributor can pick up where the
//! last run stopped without the old modpack at hand.
//!
//! The text is deterministic: fixed key order, files and entries sorted, one
//! entry per line, so the same translation always writes the same bytes and a
//! diff reads line by line. Source text is kept only as an xxh3-64 hash; the
//! lock ships inside public resource packs and the original text is not ours
//! to redistribute.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::Path;

use serde_json::{Map, Value};
use xxhash_rust::xxh3::xxh3_64;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::output::{self, Route};
use crate::parsers::Entries;

/// The format this moru reads and writes.
pub const LOCKFILE_VERSION: u64 = 1;
/// Name of the lock, in a modpack folder and at a resource pack's root.
pub const FILE_NAME: &str = "moru.lock";
const MORU_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Who produced a translation. The declaration order is merge precedence:
/// a reviewed line beats a hand edit, which beats translation memory, which
/// beats a fresh model guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    Model,
    Tm,
    Hand,
    Review,
}

impl Origin {
    pub const ALL: [Origin; 4] = [Origin::Model, Origin::Tm, Origin::Hand, Origin::Review];

    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Model => "model",
            Origin::Tm => "tm",
            Origin::Hand => "hand",
            Origin::Review => "review",
        }
    }

    pub fn parse(text: &str) -> Option<Origin> {
        Origin::ALL
            .into_iter()
            .find(|origin| origin.as_str() == text)
    }
}

/// The model name to publish: the company that made the model, not the
/// subscription CLI that happened to serve it.
pub fn public_model(model: &str) -> String {
    const MAKERS: [(&str, &str); 6] = [
        ("codex/", "openai/"),
        ("codex@", "openai/"),
        ("claude-code/", "anthropic/"),
        ("gemini-cli/", "google/"),
        ("agy-cli/", "google/"),
        ("antigravity/", "google/"),
    ];
    MAKERS
        .iter()
        .find_map(|(route, maker)| {
            model
                .strip_prefix(route)
                .map(|rest| format!("{maker}{rest}"))
        })
        .unwrap_or_else(|| model.to_owned())
}

/// The hash the lock stores for file bytes and source texts.
pub fn hash(bytes: &[u8]) -> u64 {
    xxh3_64(bytes)
}

fn parse_hex(text: &str) -> Option<u64> {
    let canonical =
        text.len() == 16 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    canonical
        .then(|| u64::from_str_radix(text, 16).ok())
        .flatten()
}

/// The lock's name for a translated file: where it lands in the export,
/// `resourcepack/<path in the pack>` or `overrides/<path in the modpack>`,
/// with the target locale in place of the source one. `source_path` is
/// relative to the modpack, archive members written `<archive>!/<member>`.
/// `None` for files neither channel delivers.
///
/// Resource pack ids always spell the locale in lower case, so an old
/// `en_US.lang` and a modern `en_us.json` of the same mod share one id.
pub fn file_id(source_path: &str, source: &str, target: &str) -> Option<String> {
    let path = source_path.replace('\\', "/");
    match output::route_for(&path) {
        Route::ResourcePack => {
            let inner = path
                .rsplit_once("!/")
                .map_or(path.as_str(), |(_, member)| member);
            let lower = inner.to_ascii_lowercase();
            let at = if lower.starts_with("assets/") {
                0
            } else {
                lower.find("/assets/")? + 1
            };
            let rel = output::replace_locale_in_path(&inner[at..], source, target, false);
            Some(format!("{}/{rel}", output::RESOURCEPACK_DIRNAME))
        }
        Route::Override if !path.contains("!/") => {
            let rel = output::replace_locale_in_path(&path, source, target, true);
            Some(format!("{}/{rel}", output::OVERRIDES_DIRNAME))
        }
        _ => None,
    }
}

#[derive(Debug)]
pub enum LockError {
    Io(io::Error),
    Zip(ZipError),
    /// The text is not a lock this moru understands.
    Invalid(String),
    UnsupportedVersion(u64),
    /// The lock translates between other locales than the ones asked for.
    LocaleMismatch {
        lock: (String, String),
        wanted: (String, String),
    },
    /// A pack or folder without a `moru.lock`.
    Missing(String),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::Io(error) => write!(f, "{error}"),
            LockError::Zip(error) => write!(f, "{error}"),
            LockError::Invalid(message) => write!(f, "invalid {FILE_NAME}: {message}"),
            LockError::UnsupportedVersion(version) => {
                write!(
                    f,
                    "{FILE_NAME} has lockfileVersion {version}, this moru reads version {LOCKFILE_VERSION}"
                )?;
                if *version > LOCKFILE_VERSION {
                    write!(f, "; a newer moru wrote it, update moru to read it")?;
                }
                Ok(())
            }
            LockError::LocaleMismatch { lock, wanted } => write!(
                f,
                "{FILE_NAME} translates {} -> {}, not {} -> {}",
                lock.0, lock.1, wanted.0, wanted.1
            ),
            LockError::Missing(path) => write!(f, "no {FILE_NAME} in {path}"),
        }
    }
}

impl std::error::Error for LockError {}

impl From<io::Error> for LockError {
    fn from(error: io::Error) -> Self {
        LockError::Io(error)
    }
}

impl From<ZipError> for LockError {
    fn from(error: ZipError) -> Self {
        LockError::Zip(error)
    }
}

/// Which modpack release the translation was made against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Modpack {
    pub curseforge: Option<u64>,
    pub version: Option<String>,
    pub name: Option<String>,
}

/// One translated line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockEntry {
    source: u64,
    translation: String,
    origin: Origin,
    model: Option<String>,
}

impl LockEntry {
    /// The model is kept only for [`Origin::Model`] and published under its
    /// maker's name.
    pub fn new(
        source_text: &str,
        translation: impl Into<String>,
        origin: Origin,
        model: Option<&str>,
    ) -> Self {
        LockEntry {
            source: hash(source_text.as_bytes()),
            translation: translation.into(),
            origin,
            model: model.filter(|_| origin == Origin::Model).map(public_model),
        }
    }

    pub fn source_hash(&self) -> u64 {
        self.source
    }

    pub fn translation(&self) -> &str {
        &self.translation
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
}

/// One translated file: the hash of the source file it was made from and
/// its lines by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLock {
    source: u64,
    entries: BTreeMap<String, LockEntry>,
}

impl FileLock {
    pub fn source_hash(&self) -> u64 {
        self.source
    }

    pub fn entries(&self) -> &BTreeMap<String, LockEntry> {
        &self.entries
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    moru: String,
    pub source: String,
    pub target: String,
    pub modpack: Option<Modpack>,
    pub glossary: Option<String>,
    files: BTreeMap<String, FileLock>,
}

impl Lock {
    pub fn new(source: &str, target: &str) -> Self {
        Lock {
            moru: MORU_VERSION.to_owned(),
            source: source.to_owned(),
            target: target.to_owned(),
            modpack: None,
            glossary: None,
            files: BTreeMap::new(),
        }
    }

    /// Records (or replaces) one file. `id` comes from [`file_id`];
    /// `source_bytes` is the untranslated file as the modpack ships it.
    pub fn insert_file(
        &mut self,
        id: impl Into<String>,
        source_bytes: &[u8],
        entries: impl IntoIterator<Item = (String, LockEntry)>,
    ) {
        let file = FileLock {
            source: hash(source_bytes),
            entries: entries.into_iter().collect(),
        };
        self.files.insert(id.into(), file);
    }

    pub fn files(&self) -> &BTreeMap<String, FileLock> {
        &self.files
    }

    pub fn entry_count(&self) -> usize {
        self.files.values().map(|file| file.entries.len()).sum()
    }

    /// The moru version that wrote the lock this one was parsed from. A lock
    /// is always written with the running version.
    pub fn written_by(&self) -> &str {
        &self.moru
    }

    pub fn parse(text: &str) -> Result<Lock, LockError> {
        let root: Value = serde_json::from_str(text)
            .map_err(|error| LockError::Invalid(format!("not JSON: {error}")))?;
        let root = object(&root, "the top level")?;
        // The version decides how to read everything else, so it is checked
        // before any other field can produce a confusing error.
        let version = root
            .get("lockfileVersion")
            .ok_or_else(|| invalid("`lockfileVersion` is missing"))?
            .as_u64()
            .ok_or_else(|| invalid("`lockfileVersion` must be a whole number"))?;
        if version != LOCKFILE_VERSION {
            return Err(LockError::UnsupportedVersion(version));
        }
        // Unknown fields are refused rather than skipped: rewriting the lock
        // would silently drop them.
        known_fields(
            root,
            &[
                "lockfileVersion",
                "moru",
                "source",
                "target",
                "modpack",
                "glossary",
                "files",
            ],
            "the top level",
        )?;
        let mut files = BTreeMap::new();
        for (id, file) in object(required(root, "files")?, "`files`")? {
            files.insert(id.clone(), parse_file(id, file)?);
        }
        Ok(Lock {
            moru: string(required(root, "moru")?, "`moru`")?,
            source: string(required(root, "source")?, "`source`")?,
            target: string(required(root, "target")?, "`target`")?,
            modpack: root.get("modpack").map(parse_modpack).transpose()?,
            glossary: root
                .get("glossary")
                .map(|value| string(value, "`glossary`"))
                .transpose()?,
            files,
        })
    }

    /// Reads a `moru.lock` file, a resource pack zip, or a folder holding
    /// a `moru.lock`.
    pub fn read(path: &Path) -> Result<Lock, LockError> {
        let missing = || LockError::Missing(path.display().to_string());
        if path.is_dir() {
            return read_from_pack(path)?.ok_or_else(missing);
        }
        let bytes = fs::read(path)?;
        if bytes.starts_with(b"PK") {
            return lock_in_zip(Cursor::new(bytes))?.ok_or_else(missing);
        }
        let text = String::from_utf8(bytes).map_err(|_| invalid("not UTF-8 text"))?;
        Lock::parse(&text)
    }
}

fn invalid(message: impl Into<String>) -> LockError {
    LockError::Invalid(message.into())
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, LockError> {
    value
        .as_object()
        .ok_or_else(|| invalid(format!("{what} must be an object")))
}

fn string(value: &Value, what: &str) -> Result<String, LockError> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("{what} must be a string")))
}

fn required<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a Value, LockError> {
    map.get(key)
        .ok_or_else(|| invalid(format!("`{key}` is missing")))
}

fn known_fields(map: &Map<String, Value>, known: &[&str], what: &str) -> Result<(), LockError> {
    match map.keys().find(|key| !known.contains(&key.as_str())) {
        Some(key) => Err(invalid(format!("unknown field `{key}` in {what}"))),
        None => Ok(()),
    }
}

fn hash_field(value: &Value, what: &str) -> Result<u64, LockError> {
    value
        .as_str()
        .and_then(parse_hex)
        .ok_or_else(|| invalid(format!("{what} must be 16 lowercase hex digits")))
}

fn parse_modpack(value: &Value) -> Result<Modpack, LockError> {
    let map = object(value, "`modpack`")?;
    known_fields(map, &["curseforge", "version", "name"], "`modpack`")?;
    Ok(Modpack {
        curseforge: map
            .get("curseforge")
            .map(|id| {
                id.as_u64()
                    .ok_or_else(|| invalid("`modpack.curseforge` must be a whole number"))
            })
            .transpose()?,
        version: map
            .get("version")
            .map(|v| string(v, "`modpack.version`"))
            .transpose()?,
        name: map
            .get("name")
            .map(|v| string(v, "`modpack.name`"))
            .transpose()?,
    })
}

fn parse_file(id: &str, value: &Value) -> Result<FileLock, LockError> {
    let what = format!("files[{id:?}]");
    let map = object(value, &what)?;
    known_fields(map, &["source", "entries"], &what)?;
    let source = hash_field(required(map, "source")?, &format!("{what}.source"))?;
    let mut entries = BTreeMap::new();
    for (key, entry) in object(required(map, "entries")?, &format!("{what}.entries"))? {
        let at = format!("{what}.entries[{key:?}]");
        entries.insert(key.clone(), parse_entry(entry, &at)?);
    }
    Ok(FileLock { source, entries })
}

fn parse_entry(value: &Value, at: &str) -> Result<LockEntry, LockError> {
    let shape = || {
        invalid(format!(
            "{at} must be [source hash, translation, origin, model?]"
        ))
    };
    let items = value.as_array().ok_or_else(shape)?;
    let (source, translation, origin, model) = match items.as_slice() {
        [source, translation, origin] => (source, translation, origin, None),
        [source, translation, origin, model] => (source, translation, origin, Some(model)),
        _ => return Err(shape()),
    };
    let origin = origin
        .as_str()
        .and_then(Origin::parse)
        .ok_or_else(|| invalid(format!("{at}: origin must be model, tm, hand or review")))?;
    let model = model
        .map(|model| string(model, &format!("{at}: model")))
        .transpose()?;
    if model.is_some() && origin != Origin::Model {
        return Err(invalid(format!("{at}: only a `model` entry names a model")));
    }
    Ok(LockEntry {
        source: hash_field(source, &format!("{at}: source hash"))?,
        translation: string(translation, &format!("{at}: translation"))?,
        origin,
        model,
    })
}

/// JSON string escaping as serde_json writes it: non-ASCII stays readable,
/// which keeps Korean diffs legible.
fn write_json_str(f: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
    f.write_str("\"")?;
    for c in text.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            '\u{8}' => f.write_str("\\b")?,
            '\u{c}' => f.write_str("\\f")?,
            c if c < ' ' => write!(f, "\\u{:04x}", u32::from(c))?,
            c => write!(f, "{c}")?,
        }
    }
    f.write_str("\"")
}

fn write_modpack(f: &mut fmt::Formatter<'_>, modpack: &Modpack) -> fmt::Result {
    f.write_str("{")?;
    let mut sep = "";
    if let Some(id) = modpack.curseforge {
        write!(f, "\"curseforge\":{id}")?;
        sep = ",";
    }
    if let Some(version) = &modpack.version {
        write!(f, "{sep}\"version\":")?;
        write_json_str(f, version)?;
        sep = ",";
    }
    if let Some(name) = &modpack.name {
        write!(f, "{sep}\"name\":")?;
        write_json_str(f, name)?;
    }
    f.write_str("}")
}

fn write_entry(f: &mut fmt::Formatter<'_>, entry: &LockEntry) -> fmt::Result {
    write!(f, "[\"{:016x}\",", entry.source)?;
    write_json_str(f, &entry.translation)?;
    write!(f, ",\"{}\"", entry.origin.as_str())?;
    if let (Origin::Model, Some(model)) = (entry.origin, &entry.model) {
        f.write_str(",")?;
        write_json_str(f, model)?;
    }
    f.write_str("]")
}

fn separator(index: usize, len: usize) -> &'static str {
    if index + 1 < len { "," } else { "" }
}

impl fmt::Display for Lock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{{")?;
        writeln!(f, "  \"lockfileVersion\": {LOCKFILE_VERSION},")?;
        write!(f, "  \"moru\": ")?;
        write_json_str(f, MORU_VERSION)?;
        write!(f, ",\n  \"source\": ")?;
        write_json_str(f, &self.source)?;
        write!(f, ",\n  \"target\": ")?;
        write_json_str(f, &self.target)?;
        writeln!(f, ",")?;
        if let Some(modpack) = &self.modpack {
            write!(f, "  \"modpack\": ")?;
            write_modpack(f, modpack)?;
            writeln!(f, ",")?;
        }
        if let Some(glossary) = &self.glossary {
            write!(f, "  \"glossary\": ")?;
            write_json_str(f, glossary)?;
            writeln!(f, ",")?;
        }
        if self.files.is_empty() {
            writeln!(f, "  \"files\": {{}}")?;
        } else {
            writeln!(f, "  \"files\": {{")?;
            for (index, (id, file)) in self.files.iter().enumerate() {
                write!(f, "    ")?;
                write_json_str(f, id)?;
                writeln!(f, ": {{")?;
                writeln!(f, "      \"source\": \"{:016x}\",", file.source)?;
                if file.entries.is_empty() {
                    writeln!(f, "      \"entries\": {{}}")?;
                } else {
                    writeln!(f, "      \"entries\": {{")?;
                    for (at, (key, entry)) in file.entries.iter().enumerate() {
                        write!(f, "        ")?;
                        write_json_str(f, key)?;
                        write!(f, ": ")?;
                        write_entry(f, entry)?;
                        writeln!(f, "{}", separator(at, file.entries.len()))?;
                    }
                    writeln!(f, "      }}")?;
                }
                writeln!(f, "    }}{}", separator(index, self.files.len()))?;
            }
            writeln!(f, "  }}")?;
        }
        writeln!(f, "}}")
    }
}

/// One file of a fresh scan, as [`plan`] compares it with the lock.
#[derive(Debug, Clone, Default)]
pub struct SourceFile {
    hash: Option<u64>,
    entries: Entries,
}

impl SourceFile {
    pub fn new(bytes: &[u8], entries: Entries) -> Self {
        SourceFile {
            hash: Some(hash(bytes)),
            entries,
        }
    }

    /// Without the file bytes there is no whole-file shortcut; every entry
    /// is compared on its own.
    pub fn without_bytes(entries: Entries) -> Self {
        SourceFile {
            hash: None,
            entries,
        }
    }
}

/// What a fresh scan of one file can take from the lock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilePlan {
    /// The file is byte-identical to the one the lock was made from.
    pub unchanged: bool,
    /// Same source text: the locked translation stands.
    pub reuse: BTreeMap<String, String>,
    /// The source text changed; the old translation is only a hint.
    pub changed: BTreeMap<String, String>,
    /// Keys the lock has never seen.
    pub new: BTreeSet<String>,
    /// Keys the lock has that the scan no longer finds.
    pub gone: BTreeSet<String>,
}

fn same_locale(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn check_locales(lock: &Lock, source: &str, target: &str) -> Result<(), LockError> {
    if same_locale(&lock.source, source) && same_locale(&lock.target, target) {
        return Ok(());
    }
    Err(LockError::LocaleMismatch {
        lock: (lock.source.clone(), lock.target.clone()),
        wanted: (source.to_owned(), target.to_owned()),
    })
}

/// Sorts every entry of a fresh scan (file id -> file) against the lock.
/// Files the lock has but the scan lacks come back with all keys gone.
pub fn plan<'a, K: AsRef<str>>(
    current: impl IntoIterator<Item = (K, &'a SourceFile)>,
    lock: &Lock,
    source: &str,
    target: &str,
) -> Result<BTreeMap<String, FilePlan>, LockError> {
    check_locales(lock, source, target)?;
    let mut plans = BTreeMap::new();
    for (id, file) in current {
        let id = id.as_ref();
        let locked = lock.files.get(id);
        let unchanged =
            matches!((file.hash, locked), (Some(hash), Some(locked)) if hash == locked.source);
        let mut plan = FilePlan {
            unchanged,
            ..FilePlan::default()
        };
        for (key, text) in &file.entries {
            match locked.and_then(|locked| locked.entries.get(key)) {
                None => {
                    plan.new.insert(key.clone());
                }
                // Identical file bytes mean identical source texts; hashing
                // each one again would only cost time.
                Some(entry) if unchanged || entry.source == hash(text.as_bytes()) => {
                    plan.reuse.insert(key.clone(), entry.translation.clone());
                }
                Some(entry) => {
                    plan.changed.insert(key.clone(), entry.translation.clone());
                }
            }
        }
        if let Some(locked) = locked {
            plan.gone = locked
                .entries
                .keys()
                .filter(|key| !file.entries.contains_key(key.as_str()))
                .cloned()
                .collect();
        }
        plans.insert(id.to_owned(), plan);
    }
    for (id, locked) in &lock.files {
        if !plans.contains_key(id) {
            let gone = locked.entries.keys().cloned().collect();
            plans.insert(
                id.clone(),
                FilePlan {
                    gone,
                    ..FilePlan::default()
                },
            );
        }
    }
    Ok(plans)
}

/// Something [`merge`] could not decide; the base side was kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub file: String,
    /// `None` when the two locks were made from different source files.
    pub key: Option<String>,
}

/// Combines two people's work on the same translation. For a file both
/// translated from the same source, each key takes the higher origin
/// (`review` > `hand` > `tm` > `model`, a tie keeps `base`). A file made
/// from different sources is a conflict and stays as in `base`.
pub fn merge(base: &Lock, other: &Lock) -> Result<(Lock, Vec<Conflict>), LockError> {
    check_locales(base, &other.source, &other.target)?;
    let mut merged = base.clone();
    merged.moru = MORU_VERSION.to_owned();
    if merged.modpack.is_none() {
        merged.modpack.clone_from(&other.modpack);
    }
    if merged.glossary.is_none() {
        merged.glossary.clone_from(&other.glossary);
    }
    let mut conflicts = Vec::new();
    for (id, theirs) in &other.files {
        let Some(ours) = merged.files.get_mut(id) else {
            merged.files.insert(id.clone(), theirs.clone());
            continue;
        };
        if ours.source != theirs.source {
            conflicts.push(Conflict {
                file: id.clone(),
                key: None,
            });
            continue;
        }
        for (key, entry) in &theirs.entries {
            match ours.entries.get_mut(key) {
                None => {
                    ours.entries.insert(key.clone(), entry.clone());
                }
                Some(mine) if mine.source != entry.source => conflicts.push(Conflict {
                    file: id.clone(),
                    key: Some(key.clone()),
                }),
                Some(mine) if entry.origin > mine.origin => *mine = entry.clone(),
                Some(_) => {}
            }
        }
    }
    Ok((merged, conflicts))
}

fn lock_in_zip<R: Read + Seek>(reader: R) -> Result<Option<Lock>, LockError> {
    let mut archive = ZipArchive::new(reader)?;
    let Some(index) = archive.index_for_name(FILE_NAME) else {
        return Ok(None);
    };
    let mut text = String::new();
    archive.by_index(index)?.read_to_string(&mut text)?;
    Lock::parse(&text).map(Some)
}

/// The lock at the root of a resource pack, zipped or as a folder. `None`
/// when the pack has none, as packs made before moru wrote locks don't.
pub fn read_from_pack(path: &Path) -> Result<Option<Lock>, LockError> {
    if path.is_dir() {
        return match fs::read_to_string(path.join(FILE_NAME)) {
            Ok(text) => Lock::parse(&text).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        };
    }
    lock_in_zip(fs::File::open(path)?)
}

/// Puts `lock` at the root of a zipped pack, replacing an older one in
/// place. Every other member is copied still compressed, so its bytes do
/// not change. The archive is rewritten next to the original and swapped
/// in only once complete.
pub fn embed_in_pack(zip_path: &Path, lock: &Lock) -> Result<(), LockError> {
    let mut archive = ZipArchive::new(fs::File::open(zip_path)?)?;
    let dir = zip_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut writer = ZipWriter::new(tempfile::NamedTempFile::new_in(dir)?);
    // A fixed timestamp keeps the pack reproducible for the same lock.
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::DEFAULT);
    let text = lock.to_string();
    let mut written = false;
    for index in 0..archive.len() {
        let member = archive.by_index_raw(index)?;
        if member.name_raw() == FILE_NAME.as_bytes() {
            if !written {
                writer.start_file(FILE_NAME, options)?;
                writer.write_all(text.as_bytes())?;
                written = true;
            }
            continue;
        }
        writer.raw_copy_file(member)?;
    }
    if !written {
        writer.start_file(FILE_NAME, options)?;
        writer.write_all(text.as_bytes())?;
    }
    writer.set_raw_comment(archive.comment().into())?;
    let temp = writer.finish()?;
    fs::set_permissions(temp.path(), fs::metadata(zip_path)?.permissions())?;
    temp.persist(zip_path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(pairs: &[(&str, &str)]) -> Entries {
        pairs
            .iter()
            .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect()
    }

    const LANG: &[u8] = br#"{"block.a": "Stone", "block.b": "Dirt"}"#;
    const ID: &str = "resourcepack/assets/demo/lang/ko_kr.json";

    fn sample() -> Lock {
        let mut lock = Lock::new("en_us", "ko_kr");
        lock.modpack = Some(Modpack {
            curseforge: Some(123),
            version: Some("1.2.0".to_owned()),
            name: Some("Demo \"Pack\"".to_owned()),
        });
        lock.glossary = Some("7".to_owned());
        lock.insert_file(
            ID,
            LANG,
            [
                (
                    "block.b".to_owned(),
                    LockEntry::new("Dirt", "흙", Origin::Model, Some("codex/gpt-5.6")),
                ),
                (
                    "block.a".to_owned(),
                    LockEntry::new("Stone", "돌\n\"줄\"", Origin::Hand, None),
                ),
            ],
        );
        lock.insert_file("overrides/config/demo/ko_kr.json", b"{}", []);
        lock
    }

    #[test]
    fn writes_the_same_bytes_whatever_the_insertion_order() {
        let a = sample();
        let mut b = Lock::new("en_us", "ko_kr");
        b.insert_file("overrides/config/demo/ko_kr.json", b"{}", []);
        b.insert_file(
            ID,
            LANG,
            [
                (
                    "block.a".to_owned(),
                    LockEntry::new("Stone", "돌\n\"줄\"", Origin::Hand, None),
                ),
                (
                    "block.b".to_owned(),
                    LockEntry::new("Dirt", "흙", Origin::Model, Some("codex/gpt-5.6")),
                ),
            ],
        );
        b.glossary = Some("7".to_owned());
        b.modpack.clone_from(&a.modpack);
        assert_eq!(a.to_string(), b.to_string());
    }

    #[test]
    fn writes_the_documented_layout() {
        let text = sample().to_string();
        let expected = format!(
            "{{\n  \"lockfileVersion\": 1,\n  \"moru\": \"{MORU_VERSION}\",\n  \"source\": \"en_us\",\n  \
             \"target\": \"ko_kr\",\n  \"modpack\": {{\"curseforge\":123,\"version\":\"1.2.0\",\
             \"name\":\"Demo \\\"Pack\\\"\"}},\n  \"glossary\": \"7\",\n  \"files\": {{\n    \
             \"overrides/config/demo/ko_kr.json\": {{\n      \"source\": \"{:016x}\",\n      \
             \"entries\": {{}}\n    }},\n    \"{ID}\": {{\n      \"source\": \"{:016x}\",\n      \
             \"entries\": {{\n        \"block.a\": [\"{:016x}\",\"돌\\n\\\"줄\\\"\",\"hand\"],\n        \
             \"block.b\": [\"{:016x}\",\"흙\",\"model\",\"openai/gpt-5.6\"]\n      }}\n    }}\n  }}\n}}\n",
            hash(b"{}"),
            hash(LANG),
            hash(b"Stone"),
            hash(b"Dirt"),
        );
        assert_eq!(text, expected);
        // Whatever we write must be plain JSON to any other reader.
        serde_json::from_str::<Value>(&text).unwrap();
    }

    #[test]
    fn round_trips_through_text() {
        let lock = sample();
        let text = lock.to_string();
        let parsed = Lock::parse(&text).unwrap();
        assert_eq!(parsed, lock);
        assert_eq!(parsed.to_string(), text);

        let empty = Lock::new("en_us", "ja_jp");
        assert_eq!(Lock::parse(&empty.to_string()).unwrap(), empty);
    }

    #[test]
    fn hashes_are_zero_padded() {
        let mut lock = Lock::new("en_us", "ko_kr");
        lock.files.insert(
            "f".to_owned(),
            FileLock {
                source: 0xab,
                entries: BTreeMap::new(),
            },
        );
        let text = lock.to_string();
        assert!(text.contains("\"source\": \"00000000000000ab\""), "{text}");
        assert_eq!(Lock::parse(&text).unwrap().files["f"].source, 0xab);
    }

    #[test]
    fn refuses_other_lockfile_versions() {
        let text = sample()
            .to_string()
            .replace("\"lockfileVersion\": 1", "\"lockfileVersion\": 2");
        let error = Lock::parse(&text).unwrap_err();
        assert!(matches!(error, LockError::UnsupportedVersion(2)));
        assert!(error.to_string().contains("update moru"), "{error}");
        // Checked first, even when the rest would not parse either.
        let error = Lock::parse(r#"{"lockfileVersion": 9, "files": 3}"#).unwrap_err();
        assert!(matches!(error, LockError::UnsupportedVersion(9)));
        assert!(matches!(
            Lock::parse(r#"{"files": {}}"#).unwrap_err(),
            LockError::Invalid(_)
        ));
    }

    #[test]
    fn refuses_malformed_locks() {
        let good = sample().to_string();
        let cases = [
            good.replace("\"hand\"", "\"guess\""),
            good.replace("\"glossary\"", "\"glosary\""),
            good.replace(&format!("{:016x}", hash(b"Stone")), "ABCDEF"),
            good.replace("\"hand\"]", "\"hand\",\"openai/x\"]"),
            good.replace(
                "\"model\",\"openai/gpt-5.6\"",
                "\"model\",\"openai/gpt-5.6\",1",
            ),
        ];
        for text in cases {
            assert!(
                matches!(Lock::parse(&text), Err(LockError::Invalid(_))),
                "accepted:\n{text}"
            );
        }
    }

    #[test]
    fn publishes_models_under_their_maker() {
        assert_eq!(public_model("codex/gpt-5.6-terra"), "openai/gpt-5.6-terra");
        assert_eq!(public_model("codex@gpt-5.6"), "openai/gpt-5.6");
        assert_eq!(
            public_model("claude-code/claude-sonnet-4-6"),
            "anthropic/claude-sonnet-4-6"
        );
        assert_eq!(
            public_model("gemini-cli/gemini-3-pro"),
            "google/gemini-3-pro"
        );
        assert_eq!(public_model("agy-cli/gemini-3-pro"), "google/gemini-3-pro");
        assert_eq!(
            public_model("antigravity/gemini-3-pro"),
            "google/gemini-3-pro"
        );
        assert_eq!(public_model("openai/gpt-5"), "openai/gpt-5");
        assert_eq!(public_model("mycodex/x"), "mycodex/x");

        let entry = LockEntry::new(
            "a",
            "가",
            Origin::Model,
            Some("claude-code/claude-opus-4-8"),
        );
        assert_eq!(entry.model(), Some("anthropic/claude-opus-4-8"));
        // Only model output names a model.
        let entry = LockEntry::new("a", "가", Origin::Review, Some("codex/gpt-5"));
        assert_eq!(entry.model(), None);
    }

    #[test]
    fn names_files_by_where_they_land() {
        assert_eq!(
            file_id(
                "mods/create-6.0.4.jar!/assets/create/lang/en_us.json",
                "en_us",
                "ko_kr"
            )
            .as_deref(),
            Some("resourcepack/assets/create/lang/ko_kr.json")
        );
        assert_eq!(
            file_id("mods/old.jar!/assets/old/lang/en_US.lang", "en_us", "ko_kr").as_deref(),
            Some("resourcepack/assets/old/lang/ko_kr.lang")
        );
        assert_eq!(
            file_id("config/demo/en_us.json", "en_us", "ko_kr").as_deref(),
            Some("overrides/config/demo/ko_kr.json")
        );
        assert_eq!(
            file_id("mods/x.jar!/data/x/recipes/a.json", "en_us", "ko_kr"),
            None
        );
    }

    fn scan_of_sample() -> BTreeMap<String, SourceFile> {
        BTreeMap::from([(
            ID.to_owned(),
            SourceFile::new(LANG, entries(&[("block.a", "Stone"), ("block.b", "Dirt")])),
        )])
    }

    #[test]
    fn plan_reuses_a_byte_identical_file_whole() {
        let mut lock = sample();
        // Corrupt one stored text hash: the fast path must not look at it.
        let file = lock.files.get_mut(ID).unwrap();
        file.entries.get_mut("block.a").unwrap().source ^= 1;
        let current = scan_of_sample();
        let plans = plan(&current, &lock, "en_us", "ko_kr").unwrap();
        let file = &plans[ID];
        assert!(file.unchanged);
        assert_eq!(file.reuse.len(), 2);
        assert_eq!(file.reuse["block.a"], "돌\n\"줄\"");
        assert!(file.changed.is_empty() && file.new.is_empty() && file.gone.is_empty());
        // The empty override file was not scanned this time.
        let config = &plans["overrides/config/demo/ko_kr.json"];
        assert!(!config.unchanged && config.gone.is_empty() && config.reuse.is_empty());
    }

    #[test]
    fn plan_sorts_entries_of_an_edited_file() {
        let lock = sample();
        let current = BTreeMap::from([
            (
                ID.to_owned(),
                SourceFile::new(
                    b"edited",
                    entries(&[
                        ("block.a", "Stone"),
                        ("block.b", "Coarse Dirt"),
                        ("block.c", "Sand"),
                    ]),
                ),
            ),
            (
                "resourcepack/assets/fresh/lang/ko_kr.json".to_owned(),
                SourceFile::without_bytes(entries(&[("x", "X")])),
            ),
        ]);
        let plans = plan(&current, &lock, "en_us", "ko_kr").unwrap();
        let file = &plans[ID];
        assert!(!file.unchanged);
        assert_eq!(
            file.reuse,
            BTreeMap::from([("block.a".to_owned(), "돌\n\"줄\"".to_owned())])
        );
        assert_eq!(
            file.changed,
            BTreeMap::from([("block.b".to_owned(), "흙".to_owned())])
        );
        assert_eq!(file.new, BTreeSet::from(["block.c".to_owned()]));
        assert!(file.gone.is_empty());
        assert_eq!(
            plans["resourcepack/assets/fresh/lang/ko_kr.json"].new,
            BTreeSet::from(["x".to_owned()])
        );

        let shrunk = BTreeMap::from([(
            ID.to_owned(),
            SourceFile::without_bytes(entries(&[("block.a", "Stone")])),
        )]);
        let plans = plan(&shrunk, &lock, "en_us", "ko_kr").unwrap();
        assert_eq!(plans[ID].gone, BTreeSet::from(["block.b".to_owned()]));
        assert_eq!(plans[ID].reuse.len(), 1);
    }

    #[test]
    fn plan_without_bytes_never_takes_the_fast_path() {
        let lock = sample();
        let current = BTreeMap::from([(
            ID.to_owned(),
            SourceFile::without_bytes(entries(&[("block.a", "Stone"), ("block.b", "Dirt")])),
        )]);
        let plans = plan(&current, &lock, "en_us", "ko_kr").unwrap();
        assert!(!plans[ID].unchanged);
        assert_eq!(plans[ID].reuse.len(), 2);
    }

    #[test]
    fn plan_refuses_other_locales() {
        let lock = sample();
        let current = scan_of_sample();
        let error = plan(&current, &lock, "en_us", "ja_jp").unwrap_err();
        assert!(matches!(error, LockError::LocaleMismatch { .. }));
        assert!(matches!(
            plan(&current, &lock, "zh_cn", "ko_kr"),
            Err(LockError::LocaleMismatch { .. })
        ));
        assert!(plan(&current, &lock, "en_US", "ko_KR").is_ok());
    }

    fn one_file(source_bytes: &[u8], items: &[(&str, &str, &str, Origin)]) -> Lock {
        let mut lock = Lock::new("en_us", "ko_kr");
        lock.insert_file(
            ID,
            source_bytes,
            items.iter().map(|(key, source, translation, origin)| {
                (
                    (*key).to_owned(),
                    LockEntry::new(source, *translation, *origin, Some("codex/gpt-5")),
                )
            }),
        );
        lock
    }

    #[test]
    fn merge_keeps_the_stronger_origin() {
        let base = one_file(
            LANG,
            &[
                ("a", "Stone", "돌-기계", Origin::Model),
                ("b", "Dirt", "흙-검수", Origin::Review),
                ("c", "Sand", "모래-기억", Origin::Tm),
                ("d", "Gravel", "자갈-손", Origin::Hand),
            ],
        );
        let other = one_file(
            LANG,
            &[
                ("a", "Stone", "돌-손", Origin::Hand),
                ("b", "Dirt", "흙-손", Origin::Hand),
                ("c", "Sand", "모래-다른", Origin::Tm),
                ("e", "Clay", "점토", Origin::Model),
            ],
        );
        let (merged, conflicts) = merge(&base, &other).unwrap();
        assert!(conflicts.is_empty());
        let entries = &merged.files[ID].entries;
        let pick = |key: &str| entries[key].translation.as_str();
        assert_eq!(pick("a"), "돌-손");
        assert_eq!(pick("b"), "흙-검수");
        assert_eq!(pick("c"), "모래-기억", "a tie keeps base");
        assert_eq!(pick("d"), "자갈-손");
        assert_eq!(pick("e"), "점토");
        assert_eq!(entries["e"].model(), Some("openai/gpt-5"));
    }

    #[test]
    fn merge_reports_files_made_from_different_sources() {
        let base = one_file(LANG, &[("a", "Stone", "돌", Origin::Model)]);
        let mut other = one_file(
            b"newer release",
            &[("a", "Stone", "돌-검수", Origin::Review)],
        );
        other.insert_file("overrides/x.json", b"x", []);
        let (merged, conflicts) = merge(&base, &other).unwrap();
        assert_eq!(
            conflicts,
            vec![Conflict {
                file: ID.to_owned(),
                key: None
            }]
        );
        assert_eq!(merged.files[ID], base.files[ID]);
        assert!(merged.files.contains_key("overrides/x.json"));

        let mut other = Lock::new("en_us", "ja_jp");
        other.insert_file(ID, LANG, []);
        assert!(matches!(
            merge(&base, &other),
            Err(LockError::LocaleMismatch { .. })
        ));
    }

    #[test]
    fn merge_reports_entries_with_different_source_text() {
        let base = one_file(LANG, &[("a", "Stone", "돌", Origin::Model)]);
        let other = one_file(LANG, &[("a", "Stones", "돌들", Origin::Review)]);
        let (merged, conflicts) = merge(&base, &other).unwrap();
        assert_eq!(
            conflicts,
            vec![Conflict {
                file: ID.to_owned(),
                key: Some("a".to_owned())
            }]
        );
        assert_eq!(merged.files[ID].entries["a"].translation, "돌");
    }

    fn pack(path: &Path, lock: Option<&Lock>) {
        let mut writer = ZipWriter::new(fs::File::create(path).unwrap());
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file("pack.mcmeta", stored).unwrap();
        writer.write_all(br#"{"pack":{"pack_format":15}}"#).unwrap();
        if let Some(lock) = lock {
            writer.start_file(FILE_NAME, deflated).unwrap();
            writer.write_all(lock.to_string().as_bytes()).unwrap();
        }
        writer
            .start_file("assets/demo/lang/ko_kr.json", deflated)
            .unwrap();
        writer
            .write_all("{\"block.a\": \"돌\"}".repeat(50).as_bytes())
            .unwrap();
        writer.set_comment("made by a test").unwrap();
        writer.finish().unwrap();
    }

    /// Name, CRC and still-compressed bytes of every member but the lock.
    fn raw_members(path: &Path) -> Vec<(String, u32, Vec<u8>)> {
        let mut archive = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        (0..archive.len())
            .filter_map(|index| {
                let mut member = archive.by_index_raw(index).unwrap();
                let name = member.name().unwrap().into_owned();
                if name == FILE_NAME {
                    return None;
                }
                let crc = member.crc32();
                let mut raw = Vec::new();
                member.read_to_end(&mut raw).unwrap();
                Some((name, crc, raw))
            })
            .collect()
    }

    fn member_names(path: &Path) -> Vec<String> {
        let archive = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        archive
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect()
    }

    #[test]
    fn embeds_into_a_pack_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("pack.zip");
        pack(&zip, None);
        let before = raw_members(&zip);
        assert_eq!(read_from_pack(&zip).unwrap(), None);

        let lock = sample();
        embed_in_pack(&zip, &lock).unwrap();
        assert_eq!(read_from_pack(&zip).unwrap().as_ref(), Some(&lock));
        assert_eq!(Lock::read(&zip).unwrap(), lock);
        assert_eq!(raw_members(&zip), before);
        assert_eq!(
            ZipArchive::new(fs::File::open(&zip).unwrap())
                .unwrap()
                .comment(),
            b"made by a test"
        );
        let embedded_once = fs::read(&zip).unwrap();
        embed_in_pack(&zip, &lock).unwrap();
        assert_eq!(
            fs::read(&zip).unwrap(),
            embedded_once,
            "embedding is reproducible"
        );
    }

    #[test]
    fn embedding_replaces_an_older_lock_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("pack.zip");
        let old = Lock::new("en_us", "ko_kr");
        pack(&zip, Some(&old));
        let before = raw_members(&zip);
        let names = member_names(&zip);

        let lock = sample();
        embed_in_pack(&zip, &lock).unwrap();
        assert_eq!(member_names(&zip), names);
        assert_eq!(raw_members(&zip), before);
        assert_eq!(read_from_pack(&zip).unwrap(), Some(lock));
    }

    #[test]
    fn reads_a_lock_from_a_folder_or_a_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_from_pack(dir.path()).unwrap(), None);
        assert!(matches!(Lock::read(dir.path()), Err(LockError::Missing(_))));

        let lock = sample();
        let path = dir.path().join(FILE_NAME);
        fs::write(&path, lock.to_string()).unwrap();
        assert_eq!(read_from_pack(dir.path()).unwrap().as_ref(), Some(&lock));
        assert_eq!(Lock::read(dir.path()).unwrap(), lock);
        assert_eq!(Lock::read(&path).unwrap(), lock);
    }
}
