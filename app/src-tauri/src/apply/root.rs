//! Folders inside the instance, opened one name at a time without following a
//! link, junction or other reparse point, so nothing is read or written outside
//! the instance however its folders change meanwhile. Unix keeps a descriptor
//! per folder and works relative to it. Windows keeps every folder on the way
//! open without delete sharing, so none of them can be renamed, removed or
//! swapped for a junction while it is in use.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use super::pump;

/// What a name in a folder is, never following it.
pub(super) enum Entry {
    Missing,
    File(Keep),
    /// A folder, link, junction, device or anything else that is not a plain file.
    Other,
}

fn not_real(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{name} is a link or not a plain folder or file"),
    )
}

fn temp_name() -> String {
    format!(".moru-apply-{}.tmp", uuid::Uuid::new_v4().simple())
}

fn check(digest: String, expected: &str) -> io::Result<()> {
    if digest == expected {
        Ok(())
    } else {
        Err(io::Error::other("the content changed while it was copied"))
    }
}

#[cfg(unix)]
pub(super) use unix::{Dir, Keep};
#[cfg(windows)]
pub(super) use windows::{Dir, Keep};

#[cfg(unix)]
mod unix {
    use super::*;
    use rustix::fs::{
        AtFlags, FileType, Mode, OFlags, fchmod, fsync, mkdirat, open, openat, renameat, statat,
        unlinkat,
    };
    use rustix::io::Errno;
    use std::os::unix::fs::MetadataExt;

    const FOLDER: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    const READ: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);
    const CREATE: OFlags = OFlags::WRONLY
        .union(OFlags::CREATE)
        .union(OFlags::EXCL)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    /// The permission bits of a file being replaced, kept by its replacement.
    #[derive(Clone, Copy, Debug)]
    pub(in super::super) struct Keep(Mode);

    pub(in super::super) struct Dir(File);

    impl Dir {
        pub(in super::super) fn open(path: &Path) -> io::Result<Self> {
            Ok(Self(File::from(open(path, FOLDER, Mode::empty())?)))
        }

        /// Whether this is the folder at `path` now.
        pub(in super::super) fn is(&self, path: &Path) -> io::Result<bool> {
            let (open, named) = (self.0.metadata()?, path.symlink_metadata()?);
            Ok(open.dev() == named.dev() && open.ino() == named.ino())
        }

        /// The folder `name`, made first when missing and `create`; true when
        /// this call made it.
        pub(in super::super) fn child(
            &self,
            name: &str,
            create: bool,
        ) -> io::Result<Option<(Self, bool)>> {
            let made = match openat(&self.0, name, FOLDER, Mode::empty()) {
                Ok(fd) => return Ok(Some((Self(File::from(fd)), false))),
                Err(Errno::NOENT) if create => {
                    match mkdirat(&self.0, name, Mode::from_raw_mode(0o777)) {
                        Ok(()) => true,
                        Err(Errno::EXIST) => false,
                        Err(error) => return Err(error.into()),
                    }
                }
                Err(Errno::NOENT) => return Ok(None),
                Err(Errno::LOOP | Errno::NOTDIR | Errno::MLINK) => return Err(not_real(name)),
                Err(error) => return Err(error.into()),
            };
            match openat(&self.0, name, FOLDER, Mode::empty()) {
                Ok(fd) => Ok(Some((Self(File::from(fd)), made))),
                Err(Errno::LOOP | Errno::NOTDIR | Errno::MLINK) => Err(not_real(name)),
                Err(error) => Err(error.into()),
            }
        }

        pub(in super::super) fn entry(&self, name: &str) -> io::Result<Entry> {
            match statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => Ok(match FileType::from_raw_mode(stat.st_mode) {
                    FileType::RegularFile => Entry::File(Keep(Mode::from_raw_mode(stat.st_mode))),
                    _ => Entry::Other,
                }),
                Err(Errno::NOENT) => Ok(Entry::Missing),
                Err(error) => Err(error.into()),
            }
        }

        pub(in super::super) fn read(&self, name: &str) -> io::Result<File> {
            let file = match openat(&self.0, name, READ, Mode::empty()) {
                Ok(fd) => File::from(fd),
                Err(Errno::LOOP | Errno::MLINK) => return Err(not_real(name)),
                Err(error) => return Err(error.into()),
            };
            if !file.metadata()?.is_file() {
                return Err(not_real(name));
            }
            Ok(file)
        }

        /// Replace or create `name` with `data` all at once, keeping the
        /// replaced file's permissions. Nothing lands unless what was read
        /// has the SHA-256 `expected`.
        pub(in super::super) fn write(
            &self,
            name: &str,
            data: &mut dyn Read,
            keep: Option<Keep>,
            expected: &str,
        ) -> io::Result<()> {
            let temp = temp_name();
            let mut file = File::from(openat(&self.0, &temp, CREATE, Mode::from_raw_mode(0o666))?);
            let written = (|| {
                if let Some(Keep(mode)) = keep {
                    fchmod(&file, mode)?;
                }
                check(pump(data, &mut file)?, expected)?;
                file.sync_all()?;
                Ok(renameat(&self.0, &temp, &self.0, name)?)
            })();
            if written.is_err() {
                let _ = unlinkat(&self.0, &temp, AtFlags::empty());
            } else {
                let _ = fsync(&self.0);
            }
            written
        }

        pub(in super::super) fn remove(&self, name: &str) -> io::Result<()> {
            Ok(unlinkat(&self.0, name, AtFlags::empty())?)
        }

        /// Remove the folder `name` when it is empty.
        pub(in super::super) fn remove_dir(&self, name: &str) -> io::Result<()> {
            Ok(unlinkat(&self.0, name, AtFlags::REMOVEDIR)?)
        }

        /// The names in this folder that are valid Unicode.
        pub(in super::super) fn names(&self) -> io::Result<Vec<String>> {
            let mut names = Vec::new();
            for entry in rustix::fs::Dir::read_from(&self.0)? {
                if let Ok(name) = entry?.file_name().to_str()
                    && name != "."
                    && name != ".."
                {
                    names.push(name.to_owned());
                }
            }
            Ok(names)
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use moru_core::golden::is_link;
    use std::fs::{self, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::rc::Rc;

    const SHARE_READ: u32 = 0x1;
    const SHARE_WRITE: u32 = 0x2;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    #[derive(Clone, Copy, Debug)]
    pub(in super::super) struct Keep;

    /// A folder held open with every folder above it. Write sharing lets
    /// files inside be created and renamed; without delete sharing nobody can
    /// rename or remove the folder itself meanwhile.
    struct Pin {
        _handle: File,
        _parent: Option<Rc<Pin>>,
    }

    pub(in super::super) struct Dir {
        path: PathBuf,
        pin: Rc<Pin>,
    }

    fn pin(path: &Path, parent: Option<Rc<Pin>>) -> io::Result<Rc<Pin>> {
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ | SHARE_WRITE)
            .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
            .open(path)?;
        let info = handle.metadata()?;
        if !info.is_dir() || is_link(&info) {
            return Err(not_real(&path.to_string_lossy()));
        }
        Ok(Rc::new(Pin {
            _handle: handle,
            _parent: parent,
        }))
    }

    impl Dir {
        pub(in super::super) fn open(path: &Path) -> io::Result<Self> {
            Ok(Self {
                pin: pin(path, None)?,
                path: path.to_owned(),
            })
        }

        /// Held open, the folder cannot have changed since it was checked.
        pub(in super::super) fn is(&self, _: &Path) -> io::Result<bool> {
            Ok(true)
        }

        pub(in super::super) fn child(
            &self,
            name: &str,
            create: bool,
        ) -> io::Result<Option<(Self, bool)>> {
            let path = self.path.join(name);
            let made = match pin(&path, Some(self.pin.clone())) {
                Ok(pin) => return Ok(Some((Self { path, pin }, false))),
                Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
                    match fs::create_dir(&path) {
                        Ok(()) => true,
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
                        Err(error) => return Err(error),
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            let pin = pin(&path, Some(self.pin.clone()))?;
            Ok(Some((Self { path, pin }, made)))
        }

        pub(in super::super) fn entry(&self, name: &str) -> io::Result<Entry> {
            match fs::symlink_metadata(self.path.join(name)) {
                Ok(info) if info.is_file() && !is_link(&info) => Ok(Entry::File(Keep)),
                Ok(_) => Ok(Entry::Other),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Entry::Missing),
                Err(error) => Err(error),
            }
        }

        pub(in super::super) fn read(&self, name: &str) -> io::Result<File> {
            let file = OpenOptions::new()
                .read(true)
                .share_mode(SHARE_READ)
                .custom_flags(OPEN_REPARSE_POINT)
                .open(self.path.join(name))?;
            let info = file.metadata()?;
            if !info.is_file() || is_link(&info) {
                return Err(not_real(name));
            }
            Ok(file)
        }

        pub(in super::super) fn write(
            &self,
            name: &str,
            data: &mut dyn Read,
            _: Option<Keep>,
            expected: &str,
        ) -> io::Result<()> {
            let temp = self.path.join(temp_name());
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(OPEN_REPARSE_POINT)
                .open(&temp)?;
            let written = (|| {
                check(pump(data, &mut file)?, expected)?;
                file.sync_all()
            })();
            drop(file);
            let written = written.and_then(|()| fs::rename(&temp, self.path.join(name)));
            if written.is_err() {
                let _ = fs::remove_file(&temp);
            }
            written
        }

        pub(in super::super) fn remove(&self, name: &str) -> io::Result<()> {
            fs::remove_file(self.path.join(name))
        }

        pub(in super::super) fn remove_dir(&self, name: &str) -> io::Result<()> {
            fs::remove_dir(self.path.join(name))
        }

        pub(in super::super) fn names(&self) -> io::Result<Vec<String>> {
            let mut names = Vec::new();
            for entry in fs::read_dir(&self.path)? {
                if let Ok(name) = entry?.file_name().into_string() {
                    names.push(name);
                }
            }
            Ok(names)
        }
    }
}
