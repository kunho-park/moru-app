//! A Java save as it was chosen: a world folder, or the zip a map is shared
//! as, with the save in a folder of it or in a zip of its own. Reading it
//! never writes into it; a folder is read under Minecraft's own session lock,
//! and nothing is taken from files that change meanwhile.
//! https://minecraft.wiki/w/Java_Edition_level_format

use std::{
    fs::{self, File, Metadata},
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::SystemTime,
};

use flate2::read::MultiGzDecoder;

use super::{nbt::Tag, region};
use crate::archive::is_safe_name;
use crate::cause::at;
use crate::golden::is_link;

const LEVEL: &str = "level.dat";
pub(super) const LOCK: &str = "session.lock";
/// What Minecraft has written into the lock since 1.16.
const LOCKED: &[u8] = "☃".as_bytes();
const MAX_ENTRIES: usize = 200_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_DEPTH: usize = 48;
/// One file of a save in memory; a region file at its largest is far below.
pub(super) const MAX_FILE: u64 = if cfg!(test) {
    4 * 1024 * 1024
} else {
    2 * 1024 * 1024 * 1024
};
/// Memory set aside for a file before any of it is there: a zip can claim any
/// size.
const MAX_RESERVED: u64 = 16 * 1024 * 1024;
/// A member this large that unpacks to more than so many times its size was
/// made to fill a disk. Region files with nothing but padding stay below.
const LARGE: u64 = 64 * 1024 * 1024;
const MAX_RATIO: u64 = 400;
/// Zips in a zip that may hold the save, and folders above it in one.
const MAX_INNER: usize = 4;
const MAX_ABOVE: usize = 5;
/// How far below a chosen folder the save is looked for, and in how many
/// folders.
const MAX_BELOW: usize = 3;
const MAX_FOLDERS: usize = 256;
const MAX_LEVEL: u64 = 64 * 1024 * 1024;
const MAX_ICON: u64 = 1024 * 1024;

const CHANGED: &str =
    "world-changed: The save changed while it was read. Close Minecraft and try again.";
const NOT_A_SAVE: &str =
    "world-invalid: This is not a Minecraft Java world: its level.dat can't be read.";
const BEDROCK: &str =
    "world-bedrock: This is a Bedrock world. moru translates Java Edition worlds.";
const TOO_LARGE: &str = "world-limit: A world can have at most 200,000 files and 64 GiB.";

// POSIX fcntl locks are process-scoped. Don't acquire and release overlapping
// descriptors for the same lock file from different app threads.
static OPERATION: Mutex<()> = Mutex::new(());

type Result<T, E = String> = std::result::Result<T, E>;

/// What tells a file apart from what replaces it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    directory: bool,
    #[cfg(unix)]
    inode: (u64, u64),
}

impl Stamp {
    fn new(meta: &Metadata) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        if !ordinary(meta) {
            return Err(io::Error::other(
                "a world can't hold links or special files",
            ));
        }
        Ok(Self {
            len: meta.len(),
            modified: meta.modified()?,
            directory: meta.is_dir(),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Entry {
    path: PathBuf,
    stamp: Stamp,
}

struct Session {
    file: File,
    stamp: Stamp,
    content: Vec<u8>,
}

/// One file, by its path inside the save.
#[derive(Debug)]
pub(super) struct SaveFile {
    pub path: String,
    pub size: u64,
    from: usize,
}

/// A zip, on the disk or in memory.
#[derive(Clone, Debug)]
pub(super) enum Zipped {
    File(PathBuf),
    Memory(Arc<[u8]>),
}

/// What a zip is read from.
pub(super) enum Stream {
    File(BufReader<File>),
    Memory(Cursor<Arc<[u8]>>),
}

pub(super) type Archive = zip::ZipArchive<Stream>;

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::File(file) => file.read(buf),
            Stream::Memory(bytes) => bytes.read(buf),
        }
    }
}

impl Seek for Stream {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Stream::File(file) => file.seek(to),
            Stream::Memory(bytes) => bytes.seek(to),
        }
    }
}

impl Zipped {
    pub fn open(&self) -> io::Result<Archive> {
        Ok(zip::ZipArchive::new(match self {
            Zipped::File(path) => Stream::File(BufReader::new(File::open(path)?)),
            Zipped::Memory(bytes) => Stream::Memory(Cursor::new(bytes.clone())),
        })?)
    }
}

/// The zip in a zip that holds the save, unpacked.
struct Inner {
    /// Its number and name in the zip around it.
    member: usize,
    name: String,
    /// Gone from the disk with this.
    _file: Option<tempfile::TempPath>,
}

enum Origin {
    Folder {
        // Drop the operating-system lock before releasing the in-process guard.
        session: Option<Session>,
        _guard: MutexGuard<'static, ()>,
        stamp: Stamp,
        entries: Vec<Entry>,
        root: PathBuf,
    },
    Zip {
        zip: Zipped,
        /// The folder the save lies in, with its slash; empty at the top.
        prefix: String,
        /// The zip that was chosen, when the save's own is in it.
        outer: Option<(Zipped, Inner)>,
        /// The chosen file, and what it was.
        chosen: Option<(PathBuf, Stamp)>,
    },
}

pub(super) struct Save {
    origin: Origin,
    pub files: Vec<SaveFile>,
    /// The save's folder name, or the zip's when it has no folder.
    pub name: String,
    /// The data version its level.dat was written by; 0 before Java 1.9.
    pub version: i32,
    pub release: Option<String>,
    /// Files and folders in `datapacks/` that the world has turned off. The
    /// game loads all others, also those it doesn't know yet.
    pub disabled_packs: Vec<String>,
    /// Members of the zip whose names would lead out of a folder.
    pub unsafe_names: Vec<String>,
}

/// Where in a chosen folder or zip the save is.
enum Place {
    Folder(PathBuf),
    Zip {
        zip: Zipped,
        prefix: String,
        outer: Option<(Zipped, Inner)>,
    },
}

/// Whether `path` is a save or holds exactly one: what decides between
/// reading a map and reading a modpack. An error names the worlds when there
/// are several.
pub fn holds_save(path: &Path) -> Result<bool> {
    Ok(locate(path)?.is_some())
}

/// What a map is called and looks like, known before its text is read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cover {
    pub name: String,
    /// What its maker called it, as the game's world list shows it but
    /// without the colours. None for a world nobody named.
    pub title: Option<String>,
    /// The game version that last saved it.
    pub release: Option<String>,
    /// Its picture in the game's world list, a PNG file.
    pub icon: Option<Vec<u8>>,
}

/// The cover of the map at `path`; `None` when there is no single save.
pub fn cover(path: &Path) -> Option<Cover> {
    let place = locate(path).ok()??;
    let nbt = place.level().unwrap_or_default();
    let level = Tag::root(&nbt).ok();
    let data = level.as_ref().and_then(|level| level.get(b"Data"));
    Some(Cover {
        name: place.name(path),
        title: data.and_then(titled),
        release: data.and_then(saved_by),
        icon: place.file("icon.png", MAX_ICON),
    })
}

/// The game version that last saved the world at `path`.
pub fn release(path: &Path) -> Option<String> {
    let nbt = locate(path).ok()??.level()?;
    saved_by(Tag::root(&nbt).ok()?.get(b"Data")?)
}

impl Place {
    /// The save's folder name, or the zip's when it has no folder.
    fn name(&self, path: &Path) -> String {
        match self {
            Place::Folder(root) => root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            Place::Zip { prefix, outer, .. } => zipped_name(path, outer.as_ref(), prefix),
        }
    }

    /// A small file of the save.
    fn file(&self, name: &str, limit: u64) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let read = match self {
            Place::Folder(root) => File::open(root.join(name))
                .ok()?
                .take(limit + 1)
                .read_to_end(&mut bytes),
            Place::Zip { zip, prefix, .. } => zip
                .open()
                .ok()?
                .by_name(&format!("{prefix}{name}"))
                .ok()?
                .take(limit + 1)
                .read_to_end(&mut bytes),
        };
        (read.ok()? as u64 <= limit).then_some(bytes)
    }

    /// Its `level.dat`, unpacked.
    fn level(&self) -> Option<Vec<u8>> {
        let level = self.file(LEVEL, MAX_LEVEL)?;
        let mut nbt = Vec::new();
        region::bounded(MultiGzDecoder::new(level.as_slice()), &mut nbt).ok()?;
        Some(nbt)
    }
}

/// `text` without the colour codes map makers put into what the world list
/// shows.
fn plain(text: &str) -> String {
    let mut parts = text.split('§');
    let mut plain = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        plain.extend(part.chars().skip(1));
    }
    plain.trim().to_owned()
}

/// A world's name, unless it is the one the game gives every new world.
fn titled(data: Tag<'_>) -> Option<String> {
    const NEW: [&str; 6] = [
        "world",
        "new world",
        "새로운 세계",
        "新規ワールド",
        "新的世界",
        "nouveau monde",
    ];
    let name = plain(&data.get(b"LevelName")?.string()?);
    let known = name.to_lowercase();
    // A second one is called `New World (1)`.
    let own = known.split(" (").next().unwrap_or_default();
    (!name.is_empty() && !NEW.contains(&own)).then_some(name)
}

/// The game version in a `level.dat`; what map makers write instead of one
/// is none.
fn saved_by(data: Tag<'_>) -> Option<String> {
    let plain = plain(&data.get(b"Version")?.get(b"Name")?.string()?);
    let named = plain.starts_with(|c: char| c.is_ascii_digit())
        && plain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '));
    named.then_some(plain)
}

fn zipped_name(path: &Path, outer: Option<&(Zipped, Inner)>, prefix: &str) -> String {
    match prefix.trim_end_matches('/').rsplit('/').next() {
        Some(folder) if !folder.is_empty() => folder.to_owned(),
        _ => outer
            .map_or(path, |(_, inner)| Path::new(&inner.name))
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}

/// Whether a zip with this file in it is a modpack: its worlds are part of
/// it.
fn of_a_modpack(name: &str) -> bool {
    const FILES: [&str; 4] = [
        "manifest.json",
        "modrinth.index.json",
        "instance.cfg",
        "mmc-pack.json",
    ];
    const FOLDERS: [&str; 6] = ["mods", "config", "kubejs", "saves", "versions", "overrides"];
    let mut above = name.split('/');
    above.next_back();
    FILES.contains(&name) || above.any(|folder| FOLDERS.contains(&folder))
}

/// The folders in one that may hold a world of its own, sorted. A modpack
/// can carry a world; it is still a modpack.
fn below(folder: &Path) -> Vec<PathBuf> {
    const OF_A_MODPACK: [&str; 6] = [
        "mods",
        "config",
        "kubejs",
        "resourcepacks",
        "saves",
        "versions",
    ];
    if OF_A_MODPACK.iter().any(|name| folder.join(name).is_dir()) {
        return Vec::new();
    }
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut folders: Vec<PathBuf> = entries
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort_unstable();
    folders
}

/// `None` when nothing here is a save.
fn locate(path: &Path) -> Result<Option<Place>> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(None);
    };
    if meta.is_dir() {
        if path.join(LEVEL).is_file() {
            return Ok(Some(Place::Folder(path.to_owned())));
        }
        let mut folders = vec![path.to_owned()];
        for _ in 0..MAX_BELOW {
            folders = folders.iter().flat_map(|path| below(path)).collect();
            folders.truncate(MAX_FOLDERS);
            let mut found = folders.iter().filter(|path| path.join(LEVEL).is_file());
            match (found.next(), found.next()) {
                (None, _) => {}
                (Some(one), None) => return Ok(Some(Place::Folder(one.clone()))),
                _ => {
                    folders.retain(|path| path.join(LEVEL).is_file());
                    return Err(several(folders.iter().map(|path| {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    })));
                }
            }
        }
        return Ok(None);
    }
    if !meta.is_file() || !is_zip(path) {
        return Ok(None);
    }
    locate_zipped(Zipped::File(path.to_owned()))
}

fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

fn locate_zipped(zip: Zipped) -> Result<Option<Place>> {
    let Ok(mut archive) = zip.open() else {
        return Ok(None);
    };
    if let Some(prefix) = locate_among(&archive)? {
        return Ok(Some(Place::Zip {
            zip,
            prefix,
            outer: None,
        }));
    }
    // A site may have put the author's zip into one of its own.
    let names =
        || (0..archive.len()).filter_map(|at| Some((at, archive.name_for_index(at)?.ok()?)));
    if names().any(|(_, name)| of_a_modpack(&name)) {
        return Ok(None);
    }
    let inner: Vec<(usize, String)> = names()
        .filter(|(_, name)| is_zip(Path::new(&**name)) && is_safe_name(name))
        .map(|(at, name)| (at, name.into_owned()))
        .take(MAX_INNER + 1)
        .collect();
    if inner.len() > MAX_INNER {
        return Ok(None);
    }
    let mut found = Vec::new();
    for (member, name) in inner {
        let Ok((unpacked, file)) = unpack(&zip, &mut archive, member) else {
            continue;
        };
        let Ok(own) = unpacked.open() else { continue };
        if let Some(prefix) = locate_among(&own)? {
            let inner = Inner {
                member,
                name,
                _file: file,
            };
            found.push(Place::Zip {
                zip: unpacked,
                prefix,
                outer: Some((zip.clone(), inner)),
            });
        }
    }
    if found.len() > 1 {
        return Err(several(found.iter().map(|place| place.name(Path::new("")))));
    }
    Ok(found.pop())
}

/// The folder of the one save among a zip's files, with its slash.
fn locate_among(archive: &Archive) -> Result<Option<String>> {
    let names = || archive.file_names().filter_map(std::result::Result::ok);
    // Two folders down at most in a modpack, which keeps its worlds deeper.
    let modpack = names().any(|name| of_a_modpack(&name));
    let deepest = if modpack { 2 } else { MAX_ABOVE };
    let depth = |prefix: &str| prefix.matches('/').count();
    let mut prefixes: Vec<String> = names()
        .filter_map(|name| Some(name.strip_suffix(LEVEL)?.to_owned()))
        .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
        .filter(|prefix| depth(prefix) <= deepest && is_safe_name(prefix))
        .collect();
    let Some(least) = prefixes.iter().map(|prefix| depth(prefix)).min() else {
        return Ok(None);
    };
    prefixes.retain(|prefix| depth(prefix) == least);
    prefixes.sort_unstable();
    prefixes.dedup();
    if prefixes.len() > 1 {
        let names = prefixes
            .iter()
            .map(|prefix| prefix.trim_end_matches('/').to_owned());
        return Err(several(names));
    }
    Ok(prefixes.pop())
}

/// A zip of its own out of `outer`, kept where that one is.
fn unpack(
    outer: &Zipped,
    archive: &mut Archive,
    member: usize,
) -> io::Result<(Zipped, Option<tempfile::TempPath>)> {
    let mut member = archive.by_index(member)?;
    let size = member.size();
    if size > MAX_BYTES || absurd(size, member.compressed_size()) {
        return Err(io::Error::other("the zip in it is too large"));
    }
    let mut source = (&mut member).take(size + 1);
    let done = |written: u64| match written == size {
        true => Ok(()),
        false => Err(io::Error::other("the zip in it is damaged")),
    };
    match outer {
        Zipped::File(_) => {
            let mut file = tempfile::NamedTempFile::new()?;
            done(io::copy(&mut source, &mut file)?)?;
            let path = file.into_temp_path();
            Ok((Zipped::File(path.to_path_buf()), Some(path)))
        }
        Zipped::Memory(_) => {
            let mut bytes = Vec::with_capacity(size.min(MAX_RESERVED) as usize);
            done(io::copy(&mut source, &mut bytes)?)?;
            Ok((Zipped::Memory(bytes.into()), None))
        }
    }
}

/// Whether a member claims more than its packed bytes can honestly hold.
fn absurd(size: u64, packed: u64) -> bool {
    size > LARGE && size / packed.max(1) > MAX_RATIO
}

fn several(names: impl Iterator<Item = String>) -> String {
    let names: Vec<String> = names.collect();
    format!(
        "world-several: There is more than one world here. Choose one: {}",
        names.join(", ")
    )
}

impl Save {
    pub fn open(path: &Path) -> Result<Self> {
        match locate(path)? {
            Some(Place::Folder(root)) => Self::open_folder(&root),
            Some(place) => {
                let unreadable =
                    |error: io::Error| format!("world-invalid: {}", at(path.display(), error));
                let path = path.canonicalize().map_err(|_| NOT_A_SAVE)?;
                let stamp = metadata(&path).map_err(unreadable)?;
                Self::open_zip(place, Some((path, stamp)))
            }
            None => Err(NOT_A_SAVE.into()),
        }
    }

    /// The save in the bytes of a zip.
    pub fn from_zip(bytes: Arc<[u8]>) -> Result<Self> {
        let place = locate_zipped(Zipped::Memory(bytes))?.ok_or(NOT_A_SAVE)?;
        Self::open_zip(place, None)
    }

    fn open_folder(root: &Path) -> Result<Self> {
        let guard = OPERATION.lock().unwrap_or_else(|error| error.into_inner());
        let root = root.canonicalize().map_err(|_| NOT_A_SAVE)?;
        let stamp = metadata(&root).map_err(|_| NOT_A_SAVE)?;
        let session = session(&root.join(LOCK))?;
        let entries = inventory(&root)?;
        let mut files: Vec<SaveFile> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.stamp.directory)
            .map(|(from, entry)| SaveFile {
                path: slashed(&entry.path),
                size: entry.stamp.len,
                from,
            })
            .collect();
        // Paths sort by their folders' names, but files are found by their
        // whole path: `region-old/` comes before `region/` there.
        files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let name = root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let origin = Origin::Folder {
            session,
            _guard: guard,
            stamp,
            entries,
            root,
        };
        Self::with_level(origin, files, name, Vec::new())
    }

    fn open_zip(place: Place, chosen: Option<(PathBuf, Stamp)>) -> Result<Self> {
        let path = chosen.as_ref().map(|(path, _)| path.clone());
        let name = place.name(&path.unwrap_or_default());
        let Place::Zip { zip, prefix, outer } = place else {
            return Err(NOT_A_SAVE.into());
        };
        let unreadable = |error: io::Error| format!("world-invalid: {name}: {error}");
        let mut archive = zip.open().map_err(unreadable)?;
        let mut files: Vec<SaveFile> = Vec::new();
        let mut unsafe_names = Vec::new();
        let mut bytes = 0u64;
        for from in 0..archive.len() {
            let member = archive
                .by_index_raw(from)
                .map_err(|error| unreadable(error.into()))?;
            let name = match member.name() {
                Ok(name) if is_safe_name(&name) => name,
                _ => {
                    let name = String::from_utf8_lossy(member.name_raw());
                    unsafe_names.push(name.into_owned());
                    continue;
                }
            };
            let Some(inside) = name.strip_prefix(prefix.as_str()) else {
                continue;
            };
            if member.is_dir() || inside.is_empty() {
                continue;
            }
            if absurd(member.size(), member.compressed_size()) {
                return Err(format!(
                    "world-large: {inside} would unpack to {} MB from {} KB. No world has such a file.",
                    member.size() >> 20,
                    member.compressed_size() >> 10
                ));
            }
            bytes = bytes.saturating_add(member.size());
            if files.len() >= MAX_ENTRIES || bytes > MAX_BYTES {
                return Err(TOO_LARGE.into());
            }
            files.push(SaveFile {
                path: inside.to_owned(),
                size: member.size(),
                from,
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        // Of two members with one name the later is the file.
        files.dedup_by(|later, kept| {
            let same = later.path == kept.path;
            if same {
                (kept.size, kept.from) = (later.size, later.from);
            }
            same
        });
        let origin = Origin::Zip {
            zip,
            prefix,
            outer,
            chosen,
        };
        Self::with_level(origin, files, name, unsafe_names)
    }

    fn with_level(
        origin: Origin,
        files: Vec<SaveFile>,
        name: String,
        unsafe_names: Vec<String>,
    ) -> Result<Self> {
        let mut save = Save {
            origin,
            files,
            name,
            version: 0,
            release: None,
            disabled_packs: Vec::new(),
            unsafe_names,
        };
        let bedrock = save.files.iter().any(|file| file.path == "db/CURRENT");
        let level = save
            .files
            .iter()
            .position(|file| file.path == LEVEL)
            .ok_or(NOT_A_SAVE)?;
        let bytes = save.reader().read(level).map_err(|_| NOT_A_SAVE)?;
        let mut nbt = Vec::new();
        if region::bounded(MultiGzDecoder::new(bytes.as_slice()), &mut nbt).is_err() {
            return Err(if bedrock { BEDROCK } else { NOT_A_SAVE }.into());
        }
        let root = Tag::root(&nbt).map_err(|_| NOT_A_SAVE)?;
        let data = root.get(b"Data").ok_or(NOT_A_SAVE)?;
        // Region files older than Anvil have their own format, unread since 1.2.
        if data
            .get(b"version")
            .and_then(Tag::int)
            .is_some_and(|version| version < 19133)
        {
            return Err(
                "world-old: This world is from before Minecraft 1.2. Open it once in a newer version."
                    .into(),
            );
        }
        save.version = data
            .get(b"DataVersion")
            .and_then(Tag::int)
            .unwrap_or_default();
        save.release = saved_by(data);
        let packs = data.get(b"DataPacks");
        let listed = |list: &[u8]| {
            let names = packs.and_then(|packs| packs.get(list));
            let names = names.into_iter().flat_map(Tag::list);
            names.filter_map(Tag::string).collect::<Vec<_>>()
        };
        let enabled = listed(b"Enabled");
        save.disabled_packs = listed(b"Disabled")
            .into_iter()
            .filter(|name| !enabled.contains(name))
            .filter_map(|name| Some(name.strip_prefix("file/")?.to_owned()))
            .collect();
        Ok(save)
    }

    pub fn reader(&self) -> Reader<'_> {
        Reader {
            save: self,
            archive: None,
        }
    }

    /// Whether every file is still the one that was listed.
    pub fn verify(&self) -> Result<()> {
        match &self.origin {
            Origin::Folder {
                stamp,
                entries,
                root,
                session,
                ..
            } => {
                let current = inventory(root).map_err(|_| CHANGED)?;
                let same = metadata(root).is_ok_and(|root| root == *stamp)
                    && current == *entries
                    && session.as_ref().is_none_or(|session| {
                        session
                            .file
                            .metadata()
                            .and_then(|meta| Stamp::new(&meta))
                            .is_ok_and(|stamp| stamp == session.stamp)
                    });
                if same { Ok(()) } else { Err(CHANGED.into()) }
            }
            Origin::Zip { chosen, .. } => {
                let same = |(path, stamp): &(PathBuf, Stamp)| {
                    metadata(path).is_ok_and(|now| now == *stamp)
                };
                match chosen.as_ref().is_none_or(same) {
                    true => Ok(()),
                    false => Err(CHANGED.into()),
                }
            }
        }
    }

    pub fn is_zip(&self) -> bool {
        matches!(self.origin, Origin::Zip { .. })
    }

    /// The zip with the save and the folder in it that is the save.
    pub fn zip(&self) -> Option<(&Zipped, &str)> {
        match &self.origin {
            Origin::Zip { zip, prefix, .. } => Some((zip, prefix)),
            Origin::Folder { .. } => None,
        }
    }

    /// The zip around the save's own, and which of its members that is.
    pub fn outer(&self) -> Option<(&Zipped, usize)> {
        match &self.origin {
            Origin::Zip {
                outer: Some((zip, inner)),
                ..
            } => Some((zip, inner.member)),
            _ => None,
        }
    }

    /// The folders of a save that has any, for an exact copy.
    pub fn directories(&self) -> impl Iterator<Item = &Path> {
        let entries = match &self.origin {
            Origin::Folder { entries, .. } => entries.as_slice(),
            Origin::Zip { .. } => &[],
        };
        entries
            .iter()
            .filter(|entry| entry.stamp.directory)
            .map(|entry| entry.path.as_path())
    }

    /// Where a file of a world folder lies, and when it was changed.
    pub fn on_disk(&self, file: &SaveFile) -> Option<(PathBuf, &Path, SystemTime)> {
        match &self.origin {
            Origin::Folder { entries, root, .. } => {
                let entry = &entries[file.from];
                Some((root.join(&entry.path), &entry.path, entry.stamp.modified))
            }
            Origin::Zip { .. } => None,
        }
    }

    /// A copy never goes into the save it is made from.
    pub fn holds(&self, folder: &Path) -> bool {
        match &self.origin {
            Origin::Folder { root, .. } => folder.starts_with(root),
            Origin::Zip { .. } => false,
        }
    }
}

/// Reads a save's files on one thread.
pub(super) struct Reader<'s> {
    save: &'s Save,
    archive: Option<Archive>,
}

impl<'s> Reader<'s> {
    pub fn save(&self) -> &'s Save {
        self.save
    }

    pub fn read(&mut self, index: usize) -> io::Result<Vec<u8>> {
        let size = self.save.files[index].size;
        if size > MAX_FILE {
            return Err(io::Error::other("the file is too large"));
        }
        let mut bytes = Vec::with_capacity(size.min(MAX_RESERVED) as usize);
        self.copy(index, &mut bytes)?;
        Ok(bytes)
    }

    /// A file's bytes to `out`, exactly as many as it was listed with.
    pub fn copy(&mut self, index: usize, out: &mut impl Write) -> io::Result<()> {
        let file = &self.save.files[index];
        let written = match &self.save.origin {
            Origin::Folder {
                entries,
                root,
                session,
                ..
            } => {
                let entry = &entries[file.from];
                // Another descriptor for the lock would release it on closing.
                if let Some(session) = session.as_ref().filter(|_| file.path == LOCK) {
                    return out.write_all(&session.content);
                }
                let mut open = open_read(&root.join(&entry.path))?;
                let same = |open: &File| -> io::Result<()> {
                    if Stamp::new(&open.metadata()?)? == entry.stamp {
                        Ok(())
                    } else {
                        Err(io::Error::other("the file changed while it was read"))
                    }
                };
                same(&open)?;
                let written = io::copy(&mut (&mut open).take(file.size + 1), out)?;
                same(&open)?;
                written
            }
            Origin::Zip { zip, .. } => {
                let archive = match &mut self.archive {
                    Some(archive) => archive,
                    none => none.insert(zip.open()?),
                };
                let member = archive.by_index(file.from)?;
                io::copy(&mut member.take(file.size + 1), out)?
            }
        };
        if written != file.size {
            return Err(io::Error::other("the file changed while it was read"));
        }
        Ok(())
    }
}

fn slashed(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

/// Hold the lock Minecraft holds while a world is open. Before 1.16 the file
/// only had a time in it, and a save without one was never opened here.
fn session(path: &Path) -> Result<Option<Session>> {
    let failed = |error: io::Error| format!("world-open: {}", at(path.display(), error));
    let stamp = match metadata(path) {
        Ok(stamp) => stamp,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    if stamp.directory || stamp.len != LOCKED.len() as u64 {
        return Ok(None);
    }
    let mut file = open_read(path).map_err(failed)?;
    lock_session(&file).map_err(|_| {
        "world-open: Minecraft has this world open. Close it and try again.".to_owned()
    })?;
    let mut content = Vec::new();
    (&mut file)
        .take(LOCKED.len() as u64 + 1)
        .read_to_end(&mut content)
        .map_err(failed)?;
    Ok(Some(Session {
        file,
        stamp,
        content,
    }))
}

fn inventory(root: &Path) -> Result<Vec<Entry>> {
    fn walk(
        root: &Path,
        relative: &Path,
        depth: usize,
        entries: &mut Vec<Entry>,
        bytes: &mut u64,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err("world-limit: A world's folders can nest 48 deep.".into());
        }
        let folder = root.join(relative);
        let failed =
            |path: &Path, error: io::Error| format!("world-invalid: {}", at(path.display(), error));
        for entry in fs::read_dir(&folder).map_err(|error| failed(&folder, error))? {
            let entry = entry.map_err(|error| failed(&folder, error))?;
            let path = relative.join(entry.file_name());
            let stamp = metadata(&entry.path()).map_err(|error| failed(&path, error))?;
            if entries.len() >= MAX_ENTRIES {
                return Err(TOO_LARGE.into());
            }
            if stamp.directory {
                walk(root, &path, depth + 1, entries, bytes)?;
            } else {
                *bytes = bytes.saturating_add(stamp.len);
                if *bytes > MAX_BYTES {
                    return Err(TOO_LARGE.into());
                }
            }
            entries.push(Entry { path, stamp });
        }
        Ok(())
    }
    let mut entries = Vec::new();
    walk(root, Path::new(""), 0, &mut entries, &mut 0)?;
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn metadata(path: &Path) -> io::Result<Stamp> {
    Stamp::new(&fs::symlink_metadata(path)?)
}

fn ordinary(meta: &Metadata) -> bool {
    !is_link(meta) && (meta.is_file() || meta.is_dir())
}

#[cfg(unix)]
fn open_read(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    Ok(File::from(open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}

#[cfg(windows)]
fn open_read(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const SHARE_READ_WRITE: u32 = 3;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .share_mode(SHARE_READ_WRITE)
        .open(path)?;
    if !ordinary(&file.metadata()?) {
        return Err(io::Error::other("not an ordinary file"));
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_read(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(unix)]
fn lock_session(file: &File) -> io::Result<()> {
    // Java NIO uses fcntl, not flock (std::fs::File::try_lock on Unix).
    Ok(rustix::fs::fcntl_lock(
        file,
        rustix::fs::FlockOperation::NonBlockingLockShared,
    )?)
}

#[cfg(windows)]
fn lock_session(file: &File) -> io::Result<()> {
    file.try_lock_shared().map_err(Into::into)
}

#[cfg(not(any(unix, windows)))]
fn lock_session(_: &File) -> io::Result<()> {
    Ok(())
}
