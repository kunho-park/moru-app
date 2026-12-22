//! A Java save as it was chosen: a world folder, or the zip a map is shared
//! as. Reading it never writes into it; a folder is read under Minecraft's
//! own session lock, and nothing is taken from files that change meanwhile.
//! https://minecraft.wiki/w/Java_Edition_level_format

use std::{
    fs::{self, File, Metadata},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

use flate2::read::MultiGzDecoder;

use super::{nbt::Tag, region};
use crate::archive::is_safe_name;

const LEVEL: &str = "level.dat";
pub(super) const LOCK: &str = "session.lock";
/// What Minecraft has written into the lock since 1.16.
const LOCKED: &[u8] = "☃".as_bytes();
const MAX_ENTRIES: usize = 200_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_DEPTH: usize = 48;
/// One file of a save in memory; a region file at its largest is far below.
const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;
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
        path: PathBuf,
        stamp: Stamp,
        /// The folder the save lies in, with its slash; empty at the top.
        prefix: String,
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
    /// Data packs the world has turned off, as `level.dat` lists them.
    pub disabled_packs: Vec<String>,
}

/// Where in a chosen folder or zip the save is.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    Folder(PathBuf),
    Zip(String),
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
    /// The game version that last saved it.
    pub release: Option<String>,
    /// Its picture in the game's world list, a PNG file.
    pub icon: Option<Vec<u8>>,
}

/// The cover of the map at `path`; `None` when there is no single save.
pub fn cover(path: &Path) -> Option<Cover> {
    let place = locate(path).ok()??;
    Some(Cover {
        name: place.name(path),
        release: place.release(path),
        icon: place.file(path, "icon.png", MAX_ICON),
    })
}

/// The game version that last saved the world at `path`.
pub fn release(path: &Path) -> Option<String> {
    locate(path).ok()??.release(path)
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
            Place::Zip(prefix) => zipped_name(path, prefix),
        }
    }

    /// A small file of the save.
    fn file(&self, path: &Path, name: &str, limit: u64) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let read = match self {
            Place::Folder(root) => File::open(root.join(name))
                .ok()?
                .take(limit + 1)
                .read_to_end(&mut bytes),
            Place::Zip(prefix) => open_zip(path)
                .ok()?
                .by_name(&format!("{prefix}{name}"))
                .ok()?
                .take(limit + 1)
                .read_to_end(&mut bytes),
        };
        (read.ok()? as u64 <= limit).then_some(bytes)
    }

    fn release(&self, path: &Path) -> Option<String> {
        let level = self.file(path, LEVEL, MAX_LEVEL)?;
        let mut nbt = Vec::new();
        region::bounded(MultiGzDecoder::new(level.as_slice()), &mut nbt).ok()?;
        saved_by(Tag::root(&nbt).ok()?.get(b"Data")?)
    }
}

/// The game version in a `level.dat`. Map makers colour it for the world
/// list, and what they write instead of one is none.
fn saved_by(data: Tag<'_>) -> Option<String> {
    let name = data.get(b"Version")?.get(b"Name")?.string()?;
    let mut parts = name.split('§');
    let mut plain = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        plain.extend(part.chars().skip(1));
    }
    let plain = plain.trim();
    let named = plain.starts_with(|c: char| c.is_ascii_digit())
        && plain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '));
    named.then(|| plain.to_owned())
}

fn zipped_name(path: &Path, prefix: &str) -> String {
    match prefix.trim_end_matches('/').rsplit('/').next() {
        Some(folder) if !folder.is_empty() => folder.to_owned(),
        _ => path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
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
        // A modpack can carry a world; it is still a modpack.
        if [
            "mods",
            "config",
            "kubejs",
            "resourcepacks",
            "saves",
            "versions",
        ]
        .iter()
        .any(|name| path.join(name).is_dir())
        {
            return Ok(None);
        }
        let Ok(entries) = fs::read_dir(path) else {
            return Ok(None);
        };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.join(LEVEL).is_file())
            .collect();
        found.sort_unstable();
        return match found.len() {
            0 => Ok(None),
            1 => Ok(found.pop().map(Place::Folder)),
            _ => Err(several(found.iter().map(|path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            }))),
        };
    }
    if !meta.is_file()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return Ok(None);
    }
    let Ok(archive) = open_zip(path) else {
        return Ok(None);
    };
    let mut prefixes: Vec<String> = archive
        .file_names()
        .filter_map(|name| Some(name.ok()?.strip_suffix(LEVEL)?.to_owned()))
        .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
        // Two folders down at most: a modpack's zip keeps its worlds deeper.
        .filter(|prefix| prefix.matches('/').count() <= 2 && is_safe_name(prefix))
        .collect();
    let Some(depth) = prefixes
        .iter()
        .map(|prefix| prefix.matches('/').count())
        .min()
    else {
        return Ok(None);
    };
    prefixes.retain(|prefix| prefix.matches('/').count() == depth);
    prefixes.sort_unstable();
    prefixes.dedup();
    match prefixes.as_slice() {
        [prefix] => Ok(Some(Place::Zip(prefix.clone()))),
        several_worlds => Err(several(
            several_worlds
                .iter()
                .map(|prefix| prefix.trim_end_matches('/').to_owned()),
        )),
    }
}

fn several(names: impl Iterator<Item = String>) -> String {
    let names: Vec<String> = names.collect();
    format!(
        "world-several: There is more than one world here. Choose one: {}",
        names.join(", ")
    )
}

fn open_zip(path: &Path) -> io::Result<zip::ZipArchive<BufReader<File>>> {
    Ok(zip::ZipArchive::new(BufReader::new(File::open(path)?))?)
}

impl Save {
    pub fn open(path: &Path) -> Result<Self> {
        match locate(path)? {
            Some(Place::Folder(root)) => Self::open_folder(&root),
            Some(Place::Zip(prefix)) => Self::open_zip(path, prefix),
            None => Err(NOT_A_SAVE.into()),
        }
    }

    fn open_folder(root: &Path) -> Result<Self> {
        let guard = OPERATION.lock().unwrap_or_else(|error| error.into_inner());
        let root = root.canonicalize().map_err(|_| NOT_A_SAVE)?;
        let stamp = metadata(&root).map_err(|_| NOT_A_SAVE)?;
        let session = session(&root.join(LOCK))?;
        let entries = inventory(&root)?;
        let files = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.stamp.directory)
            .map(|(from, entry)| SaveFile {
                path: slashed(&entry.path),
                size: entry.stamp.len,
                from,
            })
            .collect();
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
        Self::with_level(origin, files, name)
    }

    fn open_zip(path: &Path, prefix: String) -> Result<Self> {
        let path = path.canonicalize().map_err(|_| NOT_A_SAVE)?;
        let unreadable = |error: io::Error| format!("world-invalid: {}: {error}", path.display());
        let stamp = metadata(&path).map_err(unreadable)?;
        let mut archive = open_zip(&path).map_err(unreadable)?;
        let mut files = Vec::new();
        let mut bytes = 0u64;
        for from in 0..archive.len() {
            let member = archive
                .by_index_raw(from)
                .map_err(|error| unreadable(error.into()))?;
            let Ok(name) = member.name() else {
                continue;
            };
            let Some(inside) = name.strip_prefix(prefix.as_str()) else {
                continue;
            };
            if member.is_dir() || inside.is_empty() || !is_safe_name(inside) {
                continue;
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
        let name = zipped_name(&path, &prefix);
        Self::with_level(
            Origin::Zip {
                path,
                stamp,
                prefix,
            },
            files,
            name,
        )
    }

    fn with_level(origin: Origin, files: Vec<SaveFile>, name: String) -> Result<Self> {
        let mut save = Save {
            origin,
            files,
            name,
            version: 0,
            release: None,
            disabled_packs: Vec::new(),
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
        save.disabled_packs = data
            .get(b"DataPacks")
            .and_then(|packs| packs.get(b"Disabled"))
            .into_iter()
            .flat_map(Tag::list)
            .filter_map(Tag::string)
            .map(|name| name.into_owned())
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
            Origin::Zip { path, stamp, .. } => {
                if metadata(path).is_ok_and(|now| now == *stamp) {
                    Ok(())
                } else {
                    Err(CHANGED.into())
                }
            }
        }
    }

    pub fn is_zip(&self) -> bool {
        matches!(self.origin, Origin::Zip { .. })
    }

    /// The chosen zip and the folder in it that holds the save.
    pub fn zip(&self) -> Option<(&Path, &str)> {
        match &self.origin {
            Origin::Zip { path, prefix, .. } => Some((path, prefix)),
            Origin::Folder { .. } => None,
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
    archive: Option<zip::ZipArchive<BufReader<File>>>,
}

impl Reader<'_> {
    pub fn read(&mut self, index: usize) -> io::Result<Vec<u8>> {
        let file = &self.save.files[index];
        if file.size > MAX_FILE {
            return Err(io::Error::other("the file is too large"));
        }
        let mut bytes = Vec::with_capacity(usize::try_from(file.size).unwrap_or(0));
        match &self.save.origin {
            Origin::Folder {
                entries,
                root,
                session,
                ..
            } => {
                let entry = &entries[file.from];
                // Another descriptor for the lock would release it on closing.
                if let Some(session) = session.as_ref().filter(|_| file.path == LOCK) {
                    return Ok(session.content.clone());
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
                (&mut open)
                    .take(entry.stamp.len + 1)
                    .read_to_end(&mut bytes)?;
                same(&open)?;
            }
            Origin::Zip { path, .. } => {
                let archive = match &mut self.archive {
                    Some(archive) => archive,
                    none => none.insert(open_zip(path)?),
                };
                let mut member = archive.by_index(file.from)?;
                (&mut member).take(MAX_FILE).read_to_end(&mut bytes)?;
            }
        }
        if bytes.len() as u64 != file.size {
            return Err(io::Error::other("the file changed while it was read"));
        }
        Ok(bytes)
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
    let failed = |error: io::Error| format!("world-open: {}: {error}", path.display());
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
            |path: &Path, error: io::Error| format!("world-invalid: {}: {error}", path.display());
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
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE: u32 = 0x400;
        if meta.file_attributes() & REPARSE != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink() && (meta.is_file() || meta.is_dir())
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
