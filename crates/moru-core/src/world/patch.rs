//! A map's translation without the map, to share it: each row by where it
//! stands and a digest of its source, and what it became. To someone without
//! the map it says nothing about it, and it fits another version of the map
//! wherever that says the same.
//!
//! The file is gzipped JSON. It comes from the internet, so its size and its
//! shape are checked before anything in it is used; what a row says is
//! checked again as any translation is, when it goes into the copy.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::mem::discriminant;
use std::path::Path;
use std::sync::Arc;

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::copy::{self, Copied};
use super::plan::{holds, is_rows, place_key};
use super::resources::Resources;
use super::save::Save;
use super::scan::{self, Scanned};
use crate::archive::{is_safe_name, split_member};
use crate::handlers::{Handler, lang_filename_locale};
use crate::output::{FileOutput, replace_locale_in_path};
use crate::parsers::Entries;
use crate::scanner::{Inventory, entries_for};

const FORMAT: &str = "moru-map-patch";
const VERSION: u32 = 1;
/// Which reader the rows are from. It grows by one whenever the texts of a map
/// come to be other rows than before, or their rows get other keys.
const READER: u32 = 1;
/// What moru.gg takes.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_UNPACKED: u64 = 64 * 1024 * 1024;
const MAX_ROWS: usize = 200_000;
const MAX_TEXT: usize = 65_535;

const INVALID: &str = "patch-invalid: This file is no map translation, or it is damaged.";
const NEWER: &str =
    "patch-newer: This translation was made by a newer moru. Update moru to use it.";
const LARGE: &str = "patch-large: A map translation can be 5 MB at most.";
const EMPTY: &str = "patch-empty: There is nothing translated to put into a patch.";

type Result<T, E = String> = std::result::Result<T, E>;

/// One row of a map in the other language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchRow {
    /// The list or the language file it is in.
    pub file: String,
    /// Its place there, without the words the map calls it by.
    pub key: String,
    /// [`digest`] of its source text.
    pub digest: String,
    /// None when it reads the same in both languages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    format: String,
    version: u32,
    /// [`READER`] of whoever made it.
    #[serde(default)]
    reader: u32,
    /// What the map is called.
    pub map: String,
    /// The game version that last saved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    /// [`super::MapInfo::fingerprint`] of the map it was made from.
    pub fingerprint: String,
    pub source: String,
    pub target: String,
    /// Under its maker's name, whichever way it was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub rows: Vec<PatchRow>,
}

/// Where a patch's rows stand in a map ([`Patch::fit`]).
pub struct Fit<'p> {
    /// A file of the map, a row in it by its position, and what the patch
    /// has for it.
    pub rows: Vec<(usize, usize, &'p PatchRow)>,
    /// Rows of the patch the map has no place for.
    pub unmatched: usize,
    /// Rows of the map the patch says nothing about.
    pub left: Vec<(usize, usize)>,
}

/// What [`apply`] made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Applied {
    #[serde(flatten)]
    pub copied: Copied,
    /// Rows of the patch the map has no place for.
    pub unmatched: usize,
    /// Rows of the map the patch says nothing about.
    pub missing: usize,
}

/// Tells a changed source text, as in a job's checkpoint.
pub fn digest(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes())[..8])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Patch {
    /// The translations of a map's `files`. `map`, `release` and
    /// `fingerprint` are the ones its scan told.
    pub fn new(
        map: &str,
        release: Option<&str>,
        fingerprint: &str,
        (source, target): (&str, &str),
        model: Option<&str>,
        files: &[FileOutput],
    ) -> Result<Self> {
        let mut rows = Vec::new();
        for file in files.iter().filter(|file| of_a_map(&file.source_path)) {
            for (key, text) in &file.fresh {
                let Some(own) = file.source.get(key) else {
                    continue;
                };
                rows.push(PatchRow {
                    file: file.source_path.clone(),
                    key: place_key(&file.source_path, key).into_owned(),
                    digest: digest(own),
                    text: (text != own).then(|| text.clone()),
                });
            }
        }
        let patch = Patch {
            format: FORMAT.to_owned(),
            version: VERSION,
            reader: READER,
            map: map.to_owned(),
            release: release.map(str::to_owned),
            fingerprint: fingerprint.to_owned(),
            source: source.to_lowercase(),
            target: target.to_lowercase(),
            model: model.map(crate::lock::public_model),
            rows,
        };
        if patch.translated() == 0 {
            return Err(EMPTY.into());
        }
        Ok(patch)
    }

    /// Rows that say something else than their source.
    pub fn translated(&self) -> usize {
        self.rows.iter().filter(|row| row.text.is_some()).count()
    }

    pub fn write(&self) -> Result<Vec<u8>> {
        let failed = |error: std::io::Error| format!("patch-invalid: {error}");
        let mut out = GzEncoder::new(Vec::new(), Compression::best());
        serde_json::to_writer(&mut out, self).map_err(|error| failed(error.into()))?;
        let bytes = out.finish().map_err(failed)?;
        match bytes.len() > MAX_BYTES || self.rows.len() > MAX_ROWS {
            true => Err(LARGE.into()),
            false => Ok(bytes),
        }
    }

    /// The patch in a file from anywhere.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Header {
            format: String,
            version: u32,
        }
        if bytes.len() > MAX_BYTES {
            return Err(LARGE.into());
        }
        let mut json = Vec::new();
        MultiGzDecoder::new(bytes)
            .take(MAX_UNPACKED + 1)
            .read_to_end(&mut json)
            .map_err(|_| INVALID)?;
        if json.len() as u64 > MAX_UNPACKED {
            return Err(LARGE.into());
        }
        let header: Header = serde_json::from_slice(&json).map_err(|_| INVALID)?;
        if header.format != FORMAT {
            return Err(INVALID.into());
        }
        if header.version > VERSION {
            return Err(NEWER.into());
        }
        let patch: Patch = serde_json::from_slice(&json).map_err(|_| INVALID)?;
        if patch.rows.len() > MAX_ROWS {
            return Err(LARGE.into());
        }
        match patch.sound() {
            true => Ok(patch),
            false => Err(INVALID.into()),
        }
    }

    /// Where its rows stand in the `files` of a map with `fingerprint`, each
    /// file its path and its texts.
    pub fn fit(&self, files: &[(&str, &Entries)], fingerprint: &str) -> Fit<'_> {
        let mut places: HashMap<Place<'_>, VecDeque<(usize, usize)>> = HashMap::new();
        for (file, (path, texts)) in files.iter().enumerate() {
            for (at, (key, text)) in texts.iter().enumerate() {
                places
                    .entry((path, place_key(path, key), digest(text)))
                    .or_default()
                    .push_back((file, at));
            }
        }
        // The same words at the same place, in the order of both.
        let mut rows: Vec<(usize, usize, &PatchRow)> = Vec::with_capacity(self.rows.len());
        let mut used = vec![false; self.rows.len()];
        for (row, used) in self.rows.iter().zip(&mut used) {
            let key = Cow::Borrowed(row.key.as_str());
            let place = (row.file.as_str(), key, row.digest.clone());
            if let Some((file, at)) = places.get_mut(&place).and_then(VecDeque::pop_front) {
                rows.push((file, at, row));
                *used = true;
            }
        }
        // Another version may have moved them, or say them in more places, and
        // another reader may have called their places something else. Words
        // that have one translation keep it there.
        let mut left: Vec<(usize, usize)> = places.into_values().flatten().collect();
        left.sort_unstable();
        let same_reader = self.reader == READER;
        if !same_reader || self.fingerprint != fingerprint {
            let kind = |file, key| holds(file, key).map(|row| discriminant(&row.class));
            // By what holds them; to another reader, that may be anything.
            let mut known: HashMap<_, Vec<usize>> = HashMap::new();
            for (index, row) in self.rows.iter().enumerate() {
                if let Some(kind) = kind(&row.file, &row.key) {
                    let of = (Some(kind), row.digest.clone());
                    known.entry(of).or_default().push(index);
                }
                if !same_reader {
                    let of = (None, row.digest.clone());
                    known.entry(of).or_default().push(index);
                }
            }
            left.retain(|&(file, at)| {
                let (path, texts) = files[file];
                let same = texts.get_index(at).and_then(|(key, text)| {
                    let own =
                        kind(path, key).and_then(|kind| known.get(&(Some(kind), digest(text))));
                    own.or_else(|| known.get(&(None, digest(text))))
                });
                let Some([first, others @ ..]) = same.map(Vec::as_slice) else {
                    return true;
                };
                let row = &self.rows[*first];
                if others
                    .iter()
                    .any(|other| self.rows[*other].text != row.text)
                {
                    return true;
                }
                rows.push((file, at, row));
                for index in same.into_iter().flatten() {
                    used[*index] = true;
                }
                false
            });
        }
        Fit {
            rows,
            unmatched: used.iter().filter(|used| !**used).count(),
            left,
        }
    }

    /// Whether everything in it has the shape moru writes.
    fn sound(&self) -> bool {
        let line = |text: &str, most: usize| {
            !text.trim().is_empty() && text.len() <= most && !text.contains(char::is_control)
        };
        let locale = |text: &str| {
            (2..=16).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        let print = |text: &str| {
            (16..=128).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":_.-".contains(&b))
        };
        let row = |row: &PatchRow| {
            let digest = row.digest.len() == 16
                && row
                    .digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            let text = row.text.as_deref().is_none_or(|text| {
                (1..=MAX_TEXT).contains(&text.len())
                    && !text.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\t'))
            });
            digest && text && line(&row.file, 1024) && of_a_map(&row.file) && line(&row.key, 1024)
        };
        line(&self.map, 1024)
            && self.release.as_deref().is_none_or(|text| line(text, 128))
            && self.model.as_deref().is_none_or(|text| line(text, 256))
            && print(&self.fingerprint)
            && locale(&self.source)
            && locale(&self.target)
            && self.source != self.target
            && self.rows.iter().all(row)
    }
}

/// Whether a row's file is a list of a map or a language file in its zip.
fn of_a_map(path: &str) -> bool {
    is_rows(path)
        || split_member(path).is_some_and(|(archive, member)| {
            is_safe_name(archive) && is_safe_name(member) && lang_filename_locale(member).is_some()
        })
}

/// The file of a row, its place there and the digest of its text.
type Place<'p> = (&'p str, Cow<'p, str>, String);

/// A map opened to be read once and written once.
struct Open {
    save: Save,
    scanned: Scanned,
}

impl Open {
    fn new(save: Save) -> Result<Self> {
        let resources = Resources::of(&save).map_err(|error| error.0)?;
        let scanned =
            scan::scan(&save, resources, false, &Inventory).map_err(|error| error.to_string())?;
        Ok(Open { save, scanned })
    }

    /// The patch as the files an export of this map would have, how many of
    /// its rows have no place here, and how many rows it leaves out.
    fn fit(&self, patch: &Patch) -> Result<(Vec<FileOutput>, usize, usize)> {
        let mut files: Vec<FileOutput> = Vec::new();
        for lane in &self.scanned.plan.lanes {
            files.push(FileOutput {
                source_path: lane.path.clone(),
                source: lane.rows.clone(),
                ..FileOutput::default()
            });
        }
        // What the map's own resource pack or the game says in the other
        // language stays.
        let mut said: Vec<Entries> = vec![Entries::new(); files.len()];
        let languages = &self.scanned.resources.languages;
        for (path, bytes) in languages {
            let locale = lang_filename_locale(path).map(|at| &path[at]);
            if !locale.is_some_and(|locale| locale.eq_ignore_ascii_case(&patch.source)) {
                continue;
            }
            let entries = |path: &str, bytes| entries_for(Handler::Language, path, bytes).0;
            let Some(source) = entries(path, bytes) else {
                continue;
            };
            let other = replace_locale_in_path(path, &patch.source, &patch.target, true);
            let own = languages.iter().find(|(path, _)| *path == other);
            let own = own.and_then(|(path, bytes)| entries(path, bytes));
            let mut own = own.unwrap_or_default();
            let mut work = source.clone();
            scan::drop_games_lines(path, &patch.source, &mut work);
            let games = source.iter().filter(|(key, _)| !work.contains_key(*key));
            own.extend(games.map(|(key, text)| (key.clone(), text.clone())));
            said.push(own);
            files.push(FileOutput {
                source_path: path.clone(),
                source,
                ..FileOutput::default()
            });
        }

        let fingerprint = self.scanned.fingerprint();
        let texts: Vec<(&str, &Entries)> = files
            .iter()
            .map(|file| (file.source_path.as_str(), &file.source))
            .collect();
        let Fit {
            rows: fits,
            unmatched,
            left,
        } = patch.fit(&texts, &fingerprint);
        let missing = left.iter().filter(|(file, at)| {
            let key = files[*file].source.get_index(*at).map(|(key, _)| key);
            !key.is_some_and(|key| said[*file].contains_key(key))
        });
        let missing = missing.count();
        for (file, at, row) in fits {
            let output = &mut files[file];
            if let Some((key, own)) = output.source.get_index(at) {
                let text = row.text.as_ref().unwrap_or(own);
                output.full.insert(key.clone(), text.clone());
                output.fresh.insert(key.clone(), text.clone());
            }
        }
        if files.iter().all(|file| file.fresh.is_empty()) {
            return Err(MISMATCH.into());
        }
        Ok((files, unmatched, missing))
    }
}

const MISMATCH: &str =
    "patch-mismatch: Nothing of this translation fits this map. It was made for another one.";

/// Write a copy of the map at `source` with a patch's translations to
/// `destination`, as [`super::translate`] does.
pub fn apply(source: &Path, patch: &Patch, destination: &Path) -> Result<Applied> {
    let open = Open::new(Save::open(source)?)?;
    let destination = copy::place(&open.save, destination)?;
    let (files, unmatched, missing) = open.fit(patch)?;
    let locales = (patch.source.as_str(), patch.target.as_str());
    let copied = copy::write(
        &open.save,
        &open.scanned,
        &files,
        destination,
        locales,
        &|_| (),
    )?;
    Ok(Applied {
        copied,
        unmatched,
        missing,
    })
}

/// [`apply`] in memory: the bytes of a map's zip to those of its copy, with
/// the world in it called `name`.
pub fn apply_zip(map: Arc<[u8]>, patch: &Patch, name: &str) -> Result<(Vec<u8>, Applied)> {
    let open = Open::new(Save::from_zip(map)?)?;
    let (files, unmatched, missing) = open.fit(patch)?;
    let locales = (patch.source.as_str(), patch.target.as_str());
    let (bytes, copied) = copy::write_bytes(&open.save, &open.scanned, &files, name, locales)?;
    let applied = Applied {
        copied,
        unmatched,
        missing,
    };
    Ok((bytes, applied))
}

// --- fingerprints -------------------------------------------------------------------

/// The fingerprint of the map at `source`, as [`super::MapInfo`] has it.
pub fn fingerprint(source: &Path) -> Result<String> {
    let open = Open::new(Save::open(source)?)?;
    Ok(open.scanned.fingerprint())
}

/// The fingerprint of the map in the bytes of a zip.
pub fn fingerprint_zip(map: Arc<[u8]>) -> Result<String> {
    let open = Open::new(Save::from_zip(map)?)?;
    Ok(open.scanned.fingerprint())
}

/// A mark of one text of a map, by what kind of text it is.
pub(super) fn mark(kind: &[u8; 4], text: &[u8]) -> u128 {
    let mut hash = Sha256::new_with_prefix(kind);
    // A pack that was unpacked or checked out elsewhere says the same.
    for line in text.split(|byte| *byte == b'\n') {
        hash.update(line.strip_suffix(b"\r").unwrap_or(line));
        hash.update(b"\n");
    }
    u128::from_be_bytes(hash.finalize()[..16].try_into().expect("16 of 32 bytes"))
}

impl Scanned {
    /// What tells this map's text from any other's, whoever has played it:
    /// a digest of its functions, commands and signs and of its resource
    /// pack's languages. A map with nothing of that is known by all it says.
    pub fn fingerprint(&self) -> String {
        let languages = &self.resources.languages;
        let mut marks = self.marks.clone();
        marks.extend(languages.iter().map(|(_, bytes)| mark(b"lang", bytes)));
        if marks.is_empty() {
            let rows = self.plan.lanes.iter().flat_map(|lane| lane.rows.values());
            marks.extend(rows.map(|text| mark(b"text", text.as_bytes())));
        }
        if marks.is_empty() {
            return String::new();
        }
        let mut hash = Sha256::new();
        for mark in &marks {
            hash.update(mark.to_be_bytes());
        }
        format!("1-{}", hex(&hash.finalize()[..16]))
    }
}
