//! A map's translation without the map, to share it: each row by where it
//! stands and a digest of its source, and what it became, and so for the
//! cells of its pictures. To someone without the map it says nothing about
//! it, and it fits another version of the map wherever that says the same.
//!
//! The file is gzipped JSON. It comes from the internet, so its size and its
//! shape are checked before anything in it is used; what a row says is
//! checked again as any translation is, when it goes into the copy.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
#[cfg(feature = "native")]
use std::io::Cursor;
use std::io::{Read, Seek, Write};
use std::mem::discriminant;
#[cfg(feature = "native")]
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::read::{DeflateDecoder, MultiGzDecoder};
use flate2::write::{DeflateEncoder, GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::copy::{self, Changes, Copied};
use super::lines::MapWay;
use super::pictures::{self, CELLS, COLORS, MapTile};
use super::plan::{PICTURES, holds, is_rows, place_key};
use super::resources::Resources;
#[cfg(feature = "native")]
use super::save::disk::MapSource;
use super::save::{Save, Storage};
use super::scan::{self, Asked, Scanned};
use crate::archive::{is_safe_name, split_member};
#[cfg(feature = "native")]
use crate::glossary::vanilla;
use crate::handlers::{extract_language_text, lang_filename_locale};
use crate::parsers::Entries;
use crate::progress::{Inventory, Observer};
use crate::translated::{FileOutput, replace_locale_in_path};

pub use crate::progress::CopyStep;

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
const MAX_PICTURES: usize = 20_000;
/// A bit for every cell of a map item.
const MARKS: usize = CELLS / 8;
/// Longer than any [`PatchPicture::cells`]: even what can't be packed takes
/// four letters for three bytes and a few more.
const MAX_CELLS: usize = 2 * (MARKS + CELLS);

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

/// The new cells of one map item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchPicture {
    /// Its number in the map the patch was made from.
    pub map: i32,
    /// Of all its cells there: 16 hex digits.
    pub digest: String,
    /// The cells that change: a bit for each of the map item's, set for
    /// these, then the new colour of each; deflated, in Base64.
    pub cells: String,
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
    /// Each map item once, by their numbers. Readers from before there were
    /// any go without.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<PatchPicture>,
}

/// Where a patch's rows stand in a map ([`Patch::fit`]).
pub struct Fit<'p> {
    /// A file of the map, a row in it by its position, and what the patch
    /// has for it.
    pub rows: Vec<(usize, usize, &'p PatchRow)>,
    /// Whether the patch was made from this very version of the map.
    pub same: bool,
    /// Translations of the patch the map has a place for.
    pub translated: usize,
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
    /// Whether the patch was made from this very version of the map.
    pub same: bool,
    /// Translations of the patch that are in the copy.
    pub written: usize,
    /// Rows of the patch the map has no place for.
    pub unmatched: usize,
    /// Rows of the map the patch says nothing about.
    pub missing: usize,
    /// Map items of the patch whose new picture is in the copy.
    pub pictures: usize,
    /// Those the map has no place for: none of its map items looks like what
    /// the patch replaces, or too many do.
    pub pictures_unmatched: usize,
}

/// Tells a changed source text, as in a job's checkpoint.
pub fn digest(text: &str) -> String {
    digest_of(text.as_bytes())
}

fn digest_of(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes)[..8])
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl PatchPicture {
    /// `None` when nothing changes.
    fn new(map: i32, old: &[u8], new: &[u8]) -> std::io::Result<Option<Self>> {
        let mut marks = [0; MARKS];
        let mut cells = Vec::new();
        for (at, (old, new)) in old.iter().zip(new).enumerate() {
            if old != new {
                marks[at / 8] |= 1 << (at % 8);
                cells.push(*new);
            }
        }
        if cells.is_empty() {
            return Ok(None);
        }
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::best());
        packed.write_all(&marks)?;
        packed.write_all(&cells)?;
        Ok(Some(PatchPicture {
            map,
            digest: digest_of(old),
            cells: STANDARD.encode(packed.finish()?),
        }))
    }

    /// Put its cells among those of a map item. `None` when they are nothing
    /// moru writes.
    fn paint(&self, item: &mut [u8]) -> Option<()> {
        if self.cells.len() > MAX_CELLS {
            return None;
        }
        let packed = STANDARD.decode(&self.cells).ok()?;
        let mut cells = Vec::with_capacity(MARKS + CELLS);
        DeflateDecoder::new(packed.as_slice())
            .take((MARKS + CELLS) as u64 + 1)
            .read_to_end(&mut cells)
            .ok()?;
        let (marks, cells) = cells.split_at_checked(MARKS)?;
        let marked = (0..CELLS).filter(|at| marks[at / 8] >> (at % 8) & 1 == 1);
        let real = cells.iter().all(|cell| usize::from(*cell) < COLORS);
        if cells.is_empty() || cells.len() != marked.clone().count() || !real {
            return None;
        }
        for (at, cell) in marked.zip(cells) {
            item[at] = *cell;
        }
        Some(())
    }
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
            pictures: Vec::new(),
        };
        if patch.translated() == 0 {
            return Err(EMPTY.into());
        }
        Ok(patch)
    }

    /// The patch with `tiles`, as [`super::translate`] puts them into a copy
    /// of the map at `source`.
    #[cfg(feature = "native")]
    pub fn with_pictures(mut self, source: &Path, tiles: &[MapTile]) -> Result<Self> {
        let save = Save::open(source)?;
        let files = pictures::files(&save);
        let new: BTreeMap<i32, &MapTile> = tiles.iter().map(|tile| (tile.map, tile)).collect();
        let files = new.keys().filter_map(|map| Some((*map, *files.get(map)?)));
        let files: Vec<(i32, usize)> = files.collect();
        let old = pictures::read(&save, &files, |_, _, cells| Some(cells.to_vec()))?;
        for (map, tile) in new {
            let old = old.get(&map).ok_or_else(|| pictures::missing(map))?;
            let picture = PatchPicture::new(map, old, &tile.colors);
            let picture = picture.map_err(|error| format!("patch-invalid: {error}"))?;
            self.pictures.extend(picture);
        }
        Ok(self)
    }

    /// The cells its pictures have for the map at `source`, for
    /// [`super::translate`], and how many of them have no place there.
    #[cfg(feature = "native")]
    pub fn tiles(&self, source: &Path) -> Result<(Vec<MapTile>, usize)> {
        let painted = Painted::new(&Save::open(source)?, &self.pictures)?;
        Ok((painted.tiles, painted.unmatched))
    }

    /// Whether a resource pack alone can show all of it.
    pub fn way(&self) -> MapWay {
        match self.pictures.is_empty() && !self.rows.iter().any(|row| is_rows(&row.file)) {
            true => MapWay::Pack,
            false => MapWay::Copy,
        }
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
        match bytes.len() > MAX_BYTES || self.is_long() {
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
        if patch.is_long() {
            return Err(LARGE.into());
        }
        match patch.sound() {
            true => Ok(patch),
            false => Err(INVALID.into()),
        }
    }

    fn is_long(&self) -> bool {
        self.rows.len() > MAX_ROWS || self.pictures.len() > MAX_PICTURES
    }

    /// Where its rows stand in the `files` of a map with `fingerprint`, each
    /// file its path and its texts.
    pub fn fit(&self, files: &[(&str, &Entries)], fingerprint: &str) -> Fit<'_> {
        // A pack is in the map, beside it or somewhere else, by version and by
        // whoever has it. What is in it tells its files.
        fn named(path: &str) -> &str {
            let member = split_member(path).filter(|_| !is_rows(path));
            member.map_or(path, |(_, member)| member)
        }
        let mut places: HashMap<Place<'_>, VecDeque<(usize, usize)>> = HashMap::new();
        for (file, (path, texts)) in files.iter().enumerate() {
            for (at, (key, text)) in texts.iter().enumerate() {
                places
                    .entry((named(path), place_key(path, key), digest(text)))
                    .or_default()
                    .push_back((file, at));
            }
        }
        // The same words at the same place, in the order of both.
        let mut rows: Vec<(usize, usize, &PatchRow)> = Vec::with_capacity(self.rows.len());
        let mut used = vec![false; self.rows.len()];
        for (row, used) in self.rows.iter().zip(&mut used) {
            let key = Cow::Borrowed(row.key.as_str());
            let place = (named(&row.file), key, row.digest.clone());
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
        let same = self.fingerprint == fingerprint;
        let same_reader = self.reader == READER;
        if !same_reader || !same {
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
                let alike = texts.get_index(at).and_then(|(key, text)| {
                    let own =
                        kind(path, key).and_then(|kind| known.get(&(Some(kind), digest(text))));
                    own.or_else(|| known.get(&(None, digest(text))))
                });
                let Some([first, others @ ..]) = alike.map(Vec::as_slice) else {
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
                for index in alike.into_iter().flatten() {
                    used[*index] = true;
                }
                false
            });
        }
        // The words in pictures only have places among `files` for whoever
        // translates them. A copy gets the cells.
        let read = files.iter().any(|(path, _)| *path == PICTURES);
        let unmatched = self.rows.iter().zip(&used).filter(|(row, used)| {
            let painted = !read && row.file == PICTURES;
            !**used && !painted
        });
        let unmatched = unmatched.count();
        let found = self.rows.iter().zip(&used).filter(|(_, used)| **used);
        Fit {
            rows,
            // Another reader may tell the same map by something else.
            same: same || (!same_reader && unmatched == 0),
            translated: found.filter(|(row, _)| row.text.is_some()).count(),
            unmatched,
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
        let digest = |digest: &str| {
            digest.len() == 16
                && digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let row = |row: &PatchRow| {
            let text = row.text.as_deref().is_none_or(|text| {
                (1..=MAX_TEXT).contains(&text.len())
                    && !text.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\t'))
            });
            digest(&row.digest)
                && text
                && line(&row.file, 1024)
                && of_a_map(&row.file)
                && line(&row.key, 1024)
        };
        let mut item = [0; CELLS];
        let mut picture =
            |picture: &PatchPicture| digest(&picture.digest) && picture.paint(&mut item).is_some();
        let in_order = |two: &[PatchPicture]| two[0].map < two[1].map;
        line(&self.map, 1024)
            && self.release.as_deref().is_none_or(|text| line(text, 128))
            && self.model.as_deref().is_none_or(|text| line(text, 256))
            && print(&self.fingerprint)
            && locale(&self.source)
            && locale(&self.target)
            && self.source != self.target
            && self.rows.iter().all(row)
            && self.pictures.windows(2).all(in_order)
            && self.pictures.iter().all(&mut picture)
    }
}

/// The cells a map gets from a patch.
#[derive(Default)]
struct Painted {
    tiles: Vec<MapTile>,
    /// Pictures of the patch without a place.
    unmatched: usize,
}

impl Painted {
    fn new(save: &Save, patch: &[PatchPicture]) -> Result<Self> {
        if patch.is_empty() {
            return Ok(Self::default());
        }
        let digests: HashSet<&str> = patch.iter().map(|new| new.digest.as_str()).collect();
        let files: Vec<(i32, usize)> = pictures::files(save).into_iter().collect();
        let mut own = pictures::read(save, &files, |_, _, cells| {
            let digest = digest_of(cells);
            let known = digests.contains(digest.as_str());
            known.then(|| (digest, cells.to_vec()))
        })?;
        let mut new: BTreeMap<i32, &PatchPicture> = BTreeMap::new();
        let mut moved: BTreeMap<&str, Vec<&PatchPicture>> = BTreeMap::new();
        for picture in patch {
            let same = own.get(&picture.map);
            if same.is_some_and(|(digest, _)| *digest == picture.digest) {
                new.insert(picture.map, picture);
            } else {
                moved.entry(&picture.digest).or_default().push(picture);
            }
        }
        // Another version of the map can have given them other numbers. What
        // looks the same in more places than the patch knows may be a part of
        // other pictures there.
        let mut places: HashMap<&str, Vec<i32>> = HashMap::new();
        for (map, (digest, _)) in own.iter().filter(|(map, _)| !new.contains_key(map)) {
            places.entry(digest).or_default().push(*map);
        }
        let mut unmatched = 0;
        for (digest, pictures) in moved {
            let places = places.remove(digest).unwrap_or_default();
            let alike = pictures.iter().all(|new| new.cells == pictures[0].cells);
            if alike && (1..=pictures.len()).contains(&places.len()) {
                new.extend(places.into_iter().map(|map| (map, pictures[0])));
            } else {
                unmatched += pictures.len();
            }
        }
        let mut tiles = Vec::with_capacity(new.len());
        for (map, picture) in new {
            if let Some((_, mut colors)) = own.remove(&map) {
                picture.paint(&mut colors).ok_or(INVALID)?;
                tiles.push(MapTile { map, colors });
            }
        }
        Ok(Painted { tiles, unmatched })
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
    fn new(save: Save, observer: &impl Observer) -> Result<Self> {
        let resources = Resources::of(&save).map_err(|error| error.0)?;
        let scanned = scan::scan(&save, resources, Asked::Rows, observer)
            .map_err(|error| error.to_string())?;
        Ok(Open { save, scanned })
    }

    /// `games` has the game's own lines in a language.
    fn fit(&self, patch: &Patch, games: &GameLines<'_>) -> Result<Fitted> {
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
        let languages = || self.scanned.resources.all_languages();
        for (path, bytes) in languages() {
            let locale = lang_filename_locale(path).map(|at| &path[at]);
            if !locale.is_some_and(|locale| locale.eq_ignore_ascii_case(&patch.source)) {
                continue;
            }
            let entries = |path: &str, bytes: &[u8]| {
                extract_language_text(path, &crate::text::decode(bytes)).ok()
            };
            let Some(source) = entries(path, bytes) else {
                continue;
            };
            let other = replace_locale_in_path(path, &patch.source, &patch.target, true);
            let own = languages().find(|(path, _)| *path == other);
            let own = own.and_then(|(path, bytes)| entries(path, bytes));
            let mut own = own.unwrap_or_default();
            let mut work = source.clone();
            scan::drop_games_lines(path, &patch.source, &mut work, games);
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
            same,
            translated,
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
        let painted = Painted::new(&self.save, &patch.pictures)?;
        if painted.tiles.is_empty() && files.iter().all(|file| file.fresh.is_empty()) {
            return Err(MISMATCH.into());
        }
        // Nothing tells which picture a word is in, only that all are there.
        let words = match painted.tiles.is_empty() || painted.unmatched > 0 {
            true => 0,
            false => {
                let words = patch.rows.iter().filter(|row| row.file == PICTURES);
                words.filter(|row| row.text.is_some()).count()
            }
        };
        Ok(Fitted {
            files,
            pictures: patch.pictures.len() - painted.unmatched,
            painted,
            same,
            translated: translated + words,
            unmatched,
            missing,
        })
    }
}

type GameLines<'g> = dyn Fn(&str) -> Option<Entries> + 'g;

/// A patch as the files an export of a map would have.
struct Fitted {
    files: Vec<FileOutput>,
    /// Those of the patch that have a place.
    pictures: usize,
    painted: Painted,
    same: bool,
    translated: usize,
    unmatched: usize,
    missing: usize,
}

impl Fitted {
    fn changes<'f>(&'f self, patch: &'f Patch) -> Changes<'f> {
        Changes {
            files: &self.files,
            tiles: &self.painted.tiles,
            locales: (&patch.source, &patch.target),
        }
    }

    fn applied(self, copied: Copied) -> Applied {
        Applied {
            same: self.same,
            written: self.translated.saturating_sub(copied.refused.len()),
            unmatched: self.unmatched,
            missing: self.missing,
            pictures: self.pictures,
            pictures_unmatched: self.painted.unmatched,
            copied,
        }
    }
}

const MISMATCH: &str =
    "patch-mismatch: Nothing of this translation fits this map. It was made for another one.";

/// Write a copy of the map at `source` with a patch's translations to
/// `destination`, as [`super::translate`] does.
#[cfg(feature = "native")]
pub fn apply<'m>(
    source: impl Into<MapSource<'m>>,
    patch: &Patch,
    destination: &Path,
) -> Result<Applied> {
    let open = Open::new(Save::of(source.into())?, &Inventory)?;
    let destination = copy::disk::place(&open.save, destination)?;
    let fit = open.fit(patch, &vanilla::lang_file)?;
    let (save, scanned) = (&open.save, &open.scanned);
    let copied = copy::disk::write(save, scanned, fit.changes(patch), destination, &|_| ())?;
    Ok(fit.applied(copied))
}

/// [`apply`] in memory: the bytes of a map's zip to those of its copy, with
/// the world in it called `name`.
#[cfg(feature = "native")]
pub fn apply_zip(map: Arc<[u8]>, patch: &Patch, name: &str) -> Result<(Vec<u8>, Applied)> {
    let mut out = Cursor::new(Vec::new());
    let (map, games) = (Arc::new(map), &vanilla::lang_file);
    let applied = apply_to(map, patch, name, &mut out, &|_, _, _| {}, games)?;
    Ok((out.into_inner(), applied))
}

/// Passes a step on, and how many bytes of how many it has behind it.
struct Told<'f>(&'f (dyn Fn(CopyStep, u64, u64) + Sync));

impl Observer for Told<'_> {
    const PAIR_ONLY: bool = false;

    fn done(&self, step: CopyStep, bytes: u64, of: u64) {
        (self.0)(step, bytes, of);
    }
}

/// [`apply`] for a zip that is wherever it is, into `out` as it is made.
/// `progress` hears of each step how many bytes are done and of how many.
/// `games` is asked for the game's own lines in a language when the map
/// brings some of them.
pub fn apply_to(
    map: Arc<dyn Storage>,
    patch: &Patch,
    name: &str,
    out: impl Write + Seek,
    progress: &(dyn Fn(CopyStep, u64, u64) + Sync),
    games: &dyn Fn(&str) -> Option<Entries>,
) -> Result<Applied> {
    let observer = Told(progress);
    let open = Open::new(Save::from_zip(map)?, &observer)?;
    let fit = open.fit(patch, games)?;
    let (save, scanned) = (&open.save, &open.scanned);
    let copied = copy::write_to(save, scanned, fit.changes(patch), name, out, &observer)?;
    Ok(fit.applied(copied))
}

// --- fingerprints -------------------------------------------------------------------

/// The fingerprint of the map at `source`, as [`super::MapInfo`] has it.
#[cfg(feature = "native")]
pub fn fingerprint(source: &Path) -> Result<String> {
    let open = Open::new(Save::open(source)?, &Inventory)?;
    Ok(open.scanned.fingerprint())
}

/// The fingerprint of the map in the bytes of a zip.
pub fn fingerprint_zip(map: Arc<[u8]>) -> Result<String> {
    fingerprint_of(Arc::new(map))
}

/// The fingerprint of the map in a zip, wherever that is.
pub fn fingerprint_of(map: Arc<dyn Storage>) -> Result<String> {
    let open = Open::new(Save::from_zip(map)?, &Inventory)?;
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
        // A pack somebody chose says nothing about which map it is.
        let languages = &self.resources.languages;
        let languages = self.resources.replaced.as_ref().unwrap_or(languages);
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
