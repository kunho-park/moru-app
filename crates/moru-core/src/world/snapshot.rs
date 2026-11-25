//! Inventory and stream a complete save. Keep a Minecraft session lock for
//! in-place saves; detached backups may not have one. All non-target files
//! (player files, command storage, datapacks) are opaque copy bytes.
//! https://minecraft.wiki/w/Java_Edition_level_format#session.lock_format

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

use super::{nbt::Tag, region};

const LOCK: &str = "session.lock";
const MAX_ENTRIES: usize = 100_000;
const MAX_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_DEPTH: usize = 48;
const SNAPSHOT_CHANGED: &str =
    "world-changed: The save changed after it was scanned. Scan it again.";
const LOCK_FORMAT: &str = "world-lock-format: The old or invalid session lock cannot prove this world is closed. Close Minecraft and use a detached backup.";
const BAD_LEVEL: &str =
    "world-invalid: This is not a Minecraft Java Anvil world with a readable level.dat.";

// POSIX fcntl locks are process-scoped. Don't acquire and release overlapping
// descriptors for the same lock file from different app threads.
static OPERATION: Mutex<()> = Mutex::new(());

type Result<T, E = String> = std::result::Result<T, E>;

#[derive(Eq, PartialEq)]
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
                "Symbolic links, mount reparse points and special files are not supported in world copies.",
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

#[derive(Eq, PartialEq)]
struct Entry {
    path: PathBuf,
    stamp: Stamp,
}

struct Session {
    file: File,
    stamp: Stamp,
    content: Vec<u8>,
}

pub(super) struct Snapshot {
    // Drop the operating-system lock before releasing the in-process guard.
    session: Option<Session>,
    _guard: MutexGuard<'static, ()>,
    stamp: Stamp,
    entries: Vec<Entry>,
    pub root: PathBuf,
    pub version: i32,
}

impl Snapshot {
    pub fn open(root: &Path) -> Result<Self> {
        let guard = OPERATION.lock().unwrap_or_else(|error| error.into_inner());
        let root = root.canonicalize().map_err(|_| BAD_LEVEL)?;
        let stamp = metadata(&root).map_err(|_| BAD_LEVEL)?;
        if !stamp.directory
            || !metadata(&root.join("level.dat")).is_ok_and(|stamp| !stamp.directory)
        {
            return Err(BAD_LEVEL.into());
        }
        let session = session(&root.join(LOCK))?;
        let version = level_version(&root.join("level.dat"))?;
        let entries = inventory(&root)?;
        let snapshot = Self {
            session,
            _guard: guard,
            stamp,
            entries,
            root,
            version,
        };
        snapshot.verify_session(&snapshot.entries)?;
        Ok(snapshot)
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.entries
            .iter()
            .filter(|entry| !entry.stamp.directory)
            .map(|entry| entry.path.as_path())
    }

    pub fn fingerprint(
        &self,
        copy_in: Option<&Path>,
        mut inspect: impl FnMut(&Path, &mut File) -> Result<()>,
    ) -> Result<String> {
        let mut digest = Sha256::new();
        digest.update(b"moru-java-world-v1\0");
        hash_path(&mut digest, &self.root);
        let mut buffer = vec![0; 128 * 1024];
        for entry in &self.entries {
            let Entry { path, stamp } = entry;
            digest.update([u8::from(stamp.directory)]);
            hash_path(&mut digest, path);
            let target = copy_in.map(|dest| dest.join(path));
            if stamp.directory {
                if let Some(target) = &target {
                    fs::create_dir(target).map_err(|error| context(target, error))?;
                }
                continue;
            }
            digest.update(stamp.len.to_be_bytes());
            let mut output = target
                .as_deref()
                .map(|path| {
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(path)
                        .map_err(|error| context(path, error))
                })
                .transpose()?;
            if path == Path::new(LOCK) {
                // Don't open another descriptor for this inode: POSIX would
                // release the session lock when closing the additional file.
                let lock = self.session.as_ref().ok_or(SNAPSHOT_CHANGED)?;
                digest.update(&lock.content);
                if let Some(output) = &mut output {
                    output
                        .write_all(&lock.content)
                        .map_err(|error| context(path, error))?;
                }
                continue;
            }
            let source = self.root.join(path);
            let mut file = open_read(&source).map_err(|error| context(path, error))?;
            let before = file
                .metadata()
                .and_then(|meta| Stamp::new(&meta))
                .map_err(|error| context(path, error))?;
            if before != *stamp {
                return Err(SNAPSHOT_CHANGED.into());
            }
            let mut input = (&mut file).take(stamp.len + 1);
            let mut total = 0;
            loop {
                let read = input
                    .read(&mut buffer)
                    .map_err(|error| context(path, error))?;
                if read == 0 {
                    break;
                }
                total += read as u64;
                if total > stamp.len {
                    return Err(SNAPSHOT_CHANGED.into());
                }
                let bytes = &buffer[..read];
                digest.update(bytes);
                if let Some(output) = &mut output {
                    output
                        .write_all(bytes)
                        .map_err(|error| context(path, error))?;
                }
            }
            if total != stamp.len {
                return Err(SNAPSHOT_CHANGED.into());
            }
            inspect(path, &mut file)?;
            let after = file
                .metadata()
                .and_then(|meta| Stamp::new(&meta))
                .map_err(|error| context(path, error))?;
            if after != *stamp {
                return Err(SNAPSHOT_CHANGED.into());
            }
        }
        self.verify_inventory()?;
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut hex = String::with_capacity(64);
        for byte in digest.finalize().iter().copied() {
            hex.push(char::from(HEX[usize::from(byte >> 4)]));
            hex.push(char::from(HEX[usize::from(byte & 15)]));
        }
        Ok(hex)
    }

    pub fn verify_inventory(&self) -> Result<()> {
        let root = metadata(&self.root).map_err(|_| SNAPSHOT_CHANGED)?;
        let current = inventory(&self.root).map_err(|_| SNAPSHOT_CHANGED)?;
        if self.stamp != root || self.entries != current {
            return Err(SNAPSHOT_CHANGED.into());
        }
        self.verify_session(&current)
    }

    fn verify_session(&self, entries: &[Entry]) -> Result<()> {
        let stamp = entries
            .iter()
            .find(|entry| entry.path == Path::new(LOCK))
            .map(|entry| &entry.stamp);
        match (&self.session, stamp) {
            (None, None) => Ok(()),
            (Some(session), Some(stamp)) if *stamp == session.stamp => {
                let current = session
                    .file
                    .metadata()
                    .and_then(|meta| Stamp::new(&meta))
                    .map_err(|_| SNAPSHOT_CHANGED)?;
                if current == session.stamp {
                    Ok(())
                } else {
                    Err(SNAPSHOT_CHANGED.into())
                }
            }
            _ => Err(SNAPSHOT_CHANGED.into()),
        }
    }

    pub fn destination(&self, parent: &Path) -> Result<PathBuf> {
        let parent = parent
            .canonicalize()
            .map_err(|error| format!("world-destination: {error}"))?;
        if parent.starts_with(&self.root)
            || !metadata(&parent).is_ok_and(|stamp| stamp.directory)
            || parent
                .ancestors()
                .any(|path| path.join("level.dat").exists())
        {
            return Err("world-destination: Choose a folder outside any Minecraft world.".into());
        }
        #[cfg(unix)]
        for ancestor in parent.ancestors() {
            let inode = metadata(ancestor)
                .map_err(|error| context(ancestor, error))?
                .inode;
            if inode == self.stamp.inode
                || self
                    .entries
                    .iter()
                    .any(|entry| entry.stamp.directory && entry.stamp.inode == inode)
            {
                return Err(
                    "world-destination: Destination resolves inside the source world.".into(),
                );
            }
        }
        let mut name = self.root.file_name().ok_or(BAD_LEVEL)?.to_owned();
        name.push("-moru");
        let path = parent.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => Err(
                "world-destination: A world copy with that name already exists in this folder."
                    .into(),
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path),
            Err(error) => Err(format!("world-destination: {}", context(&path, error))),
        }
    }
}

fn session(path: &Path) -> Result<Option<Session>> {
    let check = match metadata(path) {
        Ok(stamp) => stamp,
        // Minecraft creates this file before opening a world. A detached
        // download/backup is safe to read only while it stays absent.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(LOCK_FORMAT.into()),
    };
    if check.directory || !(3..=8).contains(&check.len) {
        return Err(LOCK_FORMAT.into());
    }
    let mut file = open_read(path).map_err(|error| context(path, error))?;
    let meta = file.metadata().map_err(|error| context(path, error))?;
    let current = Stamp::new(&meta).map_err(|error| context(path, error))?;
    if current != check {
        return Err(SNAPSHOT_CHANGED.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(LOCK_FORMAT.into());
        }
    }
    lock_session(&file).map_err(|error| {
        format!("world-open: Could not obtain the Minecraft session lock: {error}")
    })?;
    let mut content = Vec::new();
    (&mut file)
        .take(9)
        .read_to_end(&mut content)
        .map_err(|error| context(path, error))?;
    // Pre-1.16 timestamp files don't provide a real lock. Don't risk an
    // open save even if no other process holds an advisory lock on it.
    if !content.starts_with("☃".as_bytes()) || content.len() as u64 != check.len {
        return Err(LOCK_FORMAT.into());
    }
    Ok(Some(Session {
        file,
        stamp: current,
        content,
    }))
}

fn level_version(path: &Path) -> Result<i32> {
    let file = open_read(path).map_err(|_| BAD_LEVEL)?;
    if !file
        .metadata()
        .is_ok_and(|meta| meta.len() <= region::MAX_NBT as u64)
    {
        return Err(BAD_LEVEL.into());
    }
    let mut bytes = Vec::new();
    region::bounded(GzDecoder::new(file), &mut bytes).map_err(|_| BAD_LEVEL)?;
    let root = Tag::root(&bytes).map_err(|_| BAD_LEVEL)?;
    let data = root.get(b"Data").ok_or(BAD_LEVEL)?;
    if data.get(b"version").and_then(Tag::int) != Some(19133) {
        return Err(BAD_LEVEL.into());
    }
    Ok(data
        .get(b"DataVersion")
        .and_then(Tag::int)
        .unwrap_or_default())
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
            return Err("world-limit: World folder nesting exceeds 48 levels.".into());
        }
        let folder = root.join(relative);
        for entry in fs::read_dir(&folder).map_err(|error| context(&folder, error))? {
            let entry = entry.map_err(|error| context(&folder, error))?;
            let path = relative.join(entry.file_name());
            let stamp = metadata(&entry.path()).map_err(|error| context(&path, error))?;
            if entries.len() >= MAX_ENTRIES || (!stamp.directory && stamp.len > MAX_BYTES - *bytes)
            {
                return Err("world-limit: World copy supports at most 100,000 files and directories and 32 GiB.".into());
            }
            if stamp.directory {
                walk(root, &path, depth + 1, entries, bytes)?;
                if entries.len() >= MAX_ENTRIES {
                    return Err(
                        "world-limit: World copy supports at most 100,000 files and directories."
                            .into(),
                    );
                }
            } else {
                *bytes += stamp.len;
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
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .share_mode(SHARE_READ_WRITE)
        .open(path)?;
    if !ordinary(&file.metadata()?) {
        return Err(io::Error::other("Not an ordinary world file."));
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
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn publish(stage: &Path, target: &Path) -> io::Result<()> {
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
pub(super) fn publish(stage: &Path, target: &Path) -> io::Result<()> {
    // Unlike std::fs::rename this never uses a replace-existing flag.
    atomicwrites::move_atomic(stage, target)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn publish(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

pub(super) fn expect_digest(found: &str, expected: &str) -> Result<()> {
    if found == expected {
        Ok(())
    } else {
        Err(SNAPSHOT_CHANGED.into())
    }
}

fn hash_path(digest: &mut Sha256, path: &Path) {
    let bytes = path.as_os_str().as_encoded_bytes();
    digest.update((bytes.len() as u64).to_be_bytes());
    digest.update(bytes);
}

pub(super) fn context(path: &Path, error: impl std::fmt::Display) -> String {
    format!("{}: {error}", path.display())
}
