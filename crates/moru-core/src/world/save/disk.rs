//! A save on the disk: a zip file, or a world folder, which is read under
//! Minecraft's own session lock.

use std::{
    fs::{self, File, Metadata},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::SystemTime,
};

use flate2::read::MultiGzDecoder;

use super::{
    Archive, Held, LEVEL, MAX_BYTES, MAX_ENTRIES, MAX_FILE, NOT_A_SAVE, Origin, Result, Save,
    SaveFile, Storage, Stream, TOO_LARGE, Zipped, is_zip, locate_zipped, saved_by, several, titled,
};
use crate::archive::{NewMember, write_zip};
use crate::cause::at;
use crate::golden::is_link;
use crate::world::{nbt::Tag, region, resources::is_resource_pack};

pub(in crate::world) const LOCK: &str = "session.lock";
/// What Minecraft has written into the lock since 1.16.
const LOCKED: &[u8] = "☃".as_bytes();
const MAX_DEPTH: usize = 48;
/// How far below a chosen folder the save is looked for, and in how many
/// folders.
const MAX_BELOW: usize = 3;
const MAX_FOLDERS: usize = 256;
const MAX_LEVEL: u64 = 64 * 1024 * 1024;
const MAX_ICON: u64 = 1024 * 1024;

// POSIX fcntl locks are process-scoped. Don't acquire and release overlapping
// descriptors for the same lock file from different app threads.
static OPERATION: Mutex<()> = Mutex::new(());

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

/// A zip file.
struct ZipFile {
    path: PathBuf,
    /// What it was when it was chosen.
    stamp: Option<Stamp>,
    /// Gone from the disk with this.
    _temporary: Option<tempfile::TempPath>,
}

impl ZipFile {
    fn at(path: PathBuf, stamp: Option<Stamp>) -> Arc<dyn Storage> {
        Arc::new(ZipFile {
            path,
            stamp,
            _temporary: None,
        })
    }
}

impl Storage for ZipFile {
    fn open(&self) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(BufReader::new(File::open(&self.path)?)))
    }

    fn keep(&self, inner: &mut dyn Read, _: u64) -> io::Result<Arc<dyn Storage>> {
        let mut file = tempfile::NamedTempFile::new()?;
        io::copy(inner, &mut file)?;
        let path = file.into_temp_path();
        Ok(Arc::new(ZipFile {
            path: path.to_path_buf(),
            stamp: None,
            _temporary: Some(path),
        }))
    }

    fn unchanged(&self) -> bool {
        self.stamp
            .as_ref()
            .is_none_or(|stamp| metadata(&self.path).is_ok_and(|now| now == *stamp))
    }
}

/// Where in a chosen folder or zip the save is.
enum Place {
    Folder(PathBuf),
    Zip(Zipped),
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
            Place::Folder(root) => folder_name(root),
            Place::Zip(zipped) => zipped.name(path),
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
            Place::Zip(Zipped { zip, prefix, .. }) => zip
                .archive()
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

fn folder_name(root: &Path) -> String {
    root.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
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
                    return Err(several(folders.iter().map(|path| folder_name(path))));
                }
            }
        }
        return Ok(None);
    }
    if !meta.is_file() || !is_zip(path) {
        return Ok(None);
    }
    Ok(locate_zipped(ZipFile::at(path.to_owned(), None))?.map(Place::Zip))
}

/// A map on the disk.
#[derive(Clone, Copy, Debug)]
pub struct MapSource<'a> {
    /// A world folder, or the zip a map is shared as.
    pub save: &'a Path,
    /// The resource pack a person chose for it, a zip or a folder, instead of
    /// what it has itself.
    pub pack: Option<&'a Path>,
}

impl<'a, P: AsRef<Path> + ?Sized> From<&'a P> for MapSource<'a> {
    fn from(save: &'a P) -> Self {
        MapSource {
            save: save.as_ref(),
            pack: None,
        }
    }
}

/// Whether `path` is a resource pack a map can have, itself or in the one
/// folder of it that is a pack; an error says why it is none.
pub fn check_pack(path: &Path) -> Result<()> {
    read_pack(path).map(drop)
}

const ABOUT: &str = "pack.mcmeta";

/// The resource pack at `path`, as a zip.
fn read_pack(path: &Path) -> Result<Held> {
    const NONE: &str =
        "map-pack-invalid: This is no resource pack: it has no pack.mcmeta with its assets.";
    const LARGE: &str = "map-pack-large: A resource pack for a map can have at most 2 GiB.";
    let gone = |error: io::Error| format!("map-pack-gone: {}", at(path.display(), error));
    let meta = fs::metadata(path).map_err(gone)?;
    let zip = if meta.is_dir() {
        let below = fs::read_dir(path).map_err(gone)?.flatten();
        let below: Vec<PathBuf> = below
            .map(|entry| entry.path())
            .filter(|path| path.join(ABOUT).is_file())
            .collect();
        let path = match below.as_slice() {
            [one] if !path.join(ABOUT).is_file() => one,
            _ => path,
        };
        let files = inventory(path).map_err(|_| NONE)?;
        let hidden = |entry: &Entry| {
            let mut parts = entry.path.iter();
            parts.any(|part| part.as_encoded_bytes().starts_with(b"."))
        };
        let files = files
            .into_iter()
            .filter(|entry| !entry.stamp.directory && !hidden(entry));
        let files: Vec<Entry> = files.collect();
        if files.iter().map(|entry| entry.stamp.len).sum::<u64>() > MAX_FILE {
            return Err(LARGE.into());
        }
        let read = files.iter().map(|entry| {
            let bytes = fs::read(path.join(&entry.path))?;
            Ok((slashed(&entry.path), bytes))
        });
        let read: Vec<(String, Vec<u8>)> = read.collect::<io::Result<_>>().map_err(gone)?;
        let packed = |name: &str| name.ends_with(".png") || name.ends_with(".ogg");
        let members = read.iter().map(|(name, data)| NewMember {
            name,
            data,
            deflate: !packed(name),
        });
        write_zip(&members.collect::<Vec<_>>()).map_err(gone)?
    } else if meta.len() > MAX_FILE {
        return Err(LARGE.into());
    } else {
        fs::read(path).map_err(gone)?
    };
    let zip = Held::from(zip);
    let pack = (&zip as &dyn Storage).archive().map_err(|_| NONE)?;
    if is_resource_pack(&pack) {
        return Ok(zip);
    }
    let names = pack.file_names().filter_map(std::result::Result::ok);
    let below = names.filter_map(|name| Some(name.strip_suffix(ABOUT)?.to_owned()));
    let below: Vec<String> = below
        .filter(|folder| folder.ends_with('/') && folder.matches('/').count() == 1)
        .collect();
    let [folder] = below.as_slice() else {
        return Err(NONE.into());
    };
    let zip = below_folder(pack, folder).map_err(gone)?;
    let whole = (&zip as &dyn Storage).archive();
    let whole = whole.is_ok_and(|pack| is_resource_pack(&pack));
    whole.then_some(zip).ok_or_else(|| NONE.into())
}

/// What `folder` in `pack` holds, as a zip of its own.
fn below_folder(mut pack: Archive, folder: &str) -> io::Result<Held> {
    let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    for index in 0..pack.len() {
        let name = pack.name_for_index(index).and_then(std::result::Result::ok);
        let name = name.and_then(|name| Some(name.strip_prefix(folder)?.to_owned()));
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            writer.raw_copy_file_rename(pack.by_index_raw(index)?, name)?;
        }
    }
    Ok(Held::from(writer.finish()?.into_inner()))
}

impl Save {
    /// The map at `source`, with the pack that was chosen for it.
    pub fn of(source: MapSource<'_>) -> Result<Self> {
        let mut save = Self::open(source.save)?;
        if let Some(pack) = source.pack {
            save.choose(folder_name(pack), read_pack(pack)?);
        }
        Ok(save)
    }

    pub fn open(path: &Path) -> Result<Self> {
        match locate(path)? {
            Some(Place::Folder(root)) => Self::open_folder(&root),
            Some(Place::Zip(mut zipped)) => {
                let unreadable =
                    |error: io::Error| format!("world-invalid: {}", at(path.display(), error));
                let path = path.canonicalize().map_err(|_| NOT_A_SAVE)?;
                let stamp = metadata(&path).map_err(unreadable)?;
                let chosen = match &mut zipped.outer {
                    Some(outer) => &mut outer.zip,
                    None => &mut zipped.zip,
                };
                *chosen = ZipFile::at(path.clone(), Some(stamp));
                Self::open_zip(zipped, &path)
            }
            None => Err(NOT_A_SAVE.into()),
        }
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
                packed: entry.stamp.len,
                from,
            })
            .collect();
        // Paths sort by their folders' names, but files are found by their
        // whole path: `region-old/` comes before `region/` there.
        files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let name = folder_name(&root);
        let folder = Folder {
            session,
            _guard: guard,
            stamp,
            entries,
            root,
        };
        Self::with_level(Origin::Folder(folder), files, name, Vec::new())
    }

    /// The world folder this is, unless it is in a zip.
    pub fn folder(&self) -> Option<&Folder> {
        match &self.origin {
            Origin::Folder(folder) => Some(folder),
            Origin::Zip(_) => None,
        }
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

/// A world folder and everything in it when it was opened.
pub(in crate::world) struct Folder {
    // Drop the operating-system lock before releasing the in-process guard.
    session: Option<Session>,
    _guard: MutexGuard<'static, ()>,
    stamp: Stamp,
    entries: Vec<Entry>,
    root: PathBuf,
}

impl Folder {
    /// Whether every file is still the one that was listed.
    pub(super) fn unchanged(&self) -> bool {
        inventory(&self.root).is_ok_and(|current| current == self.entries)
            && metadata(&self.root).is_ok_and(|root| root == self.stamp)
            && self.session.as_ref().is_none_or(|session| {
                session
                    .file
                    .metadata()
                    .and_then(|meta| Stamp::new(&meta))
                    .is_ok_and(|stamp| stamp == session.stamp)
            })
    }

    /// Its folders, for an exact copy.
    pub fn directories(&self) -> impl Iterator<Item = &Path> {
        self.entries
            .iter()
            .filter(|entry| entry.stamp.directory)
            .map(|entry| entry.path.as_path())
    }

    /// Where a file lies, its path below the world, and when it was changed.
    pub fn on_disk(&self, file: &SaveFile) -> (PathBuf, &Path, SystemTime) {
        let entry = &self.entries[file.from];
        (
            self.root.join(&entry.path),
            &entry.path,
            entry.stamp.modified,
        )
    }

    /// A copy never goes into the save it is made from.
    pub fn holds(&self, folder: &Path) -> bool {
        folder.starts_with(&self.root)
    }

    /// A file's bytes to `out`, and how many there were.
    pub(super) fn copy(&self, file: &SaveFile, out: &mut impl Write) -> io::Result<u64> {
        let entry = &self.entries[file.from];
        // Another descriptor for the lock would release it on closing.
        if let Some(session) = self.session.as_ref().filter(|_| file.path == LOCK) {
            return out.write_all(&session.content).map(|()| file.size);
        }
        let mut open = open_read(&self.root.join(&entry.path))?;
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
        Ok(written)
    }
}

/// A world folder that is not held, and what was in it.
pub(super) struct Left {
    root: PathBuf,
    entries: Vec<Entry>,
}

impl Folder {
    pub(super) fn leave(self) -> Left {
        Left {
            root: self.root,
            entries: self.entries,
        }
    }
}

impl Left {
    /// The same save, held again.
    pub fn open(&self) -> Result<Save> {
        let save = Save::open_folder(&self.root)?;
        match save.folder() {
            Some(folder) if folder.entries == self.entries => Ok(save),
            _ => Err(super::CHANGED.into()),
        }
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
