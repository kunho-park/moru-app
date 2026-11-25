//! Read only regular files below the explicitly chosen root. On Unix, every
//! component is opened relative to an already-open directory with NOFOLLOW.

use std::fs::File;
use std::io;
use std::path::Path;

#[derive(PartialEq, Eq)]
pub(super) enum Kind {
    Directory,
    File,
    Other,
}

pub(super) struct Entry {
    pub(super) name: String,
    pub(super) kind: Kind,
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
    use std::os::fd::OwnedFd;

    pub(in super::super) struct Folder(OwnedFd);

    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    const FILE: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);

    impl Folder {
        pub(in super::super) fn open(root: &Path) -> io::Result<Self> {
            Ok(Self(fs::open(
                root.canonicalize()?,
                DIRECTORY,
                Mode::empty(),
            )?))
        }

        pub(in super::super) fn child(&self, name: &str) -> io::Result<Self> {
            Ok(Self(fs::openat(&self.0, name, DIRECTORY, Mode::empty())?))
        }

        pub(in super::super) fn file(&self, name: &str) -> io::Result<File> {
            regular(File::from(fs::openat(&self.0, name, FILE, Mode::empty())?))
        }

        pub(in super::super) fn has_entry(&self, name: &str) -> bool {
            !matches!(
                fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW),
                Err(rustix::io::Errno::NOENT)
            )
        }

        pub(in super::super) fn entries(
            &self,
        ) -> io::Result<impl Iterator<Item = io::Result<Entry>> + '_> {
            Ok(Dir::read_from(&self.0)?.map(|entry| {
                let entry = entry?;
                let name = entry.file_name();
                let kind = match entry.file_type() {
                    FileType::Unknown => fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)
                        .map_or(FileType::Unknown, |stat| {
                            FileType::from_raw_mode(stat.st_mode)
                        }),
                    kind => kind,
                };
                let kind = match kind {
                    FileType::RegularFile => Kind::File,
                    FileType::Directory => Kind::Directory,
                    _ => Kind::Other,
                };
                // Invalid UTF-8 is still counted against the traversal budget.
                Ok(Entry {
                    name: name.to_str().unwrap_or_default().to_owned(),
                    kind,
                })
            }))
        }
    }
}

#[cfg(not(unix))]
mod platform {
    use super::*;
    use std::fs::{self, Metadata};
    use std::path::PathBuf;

    #[cfg(windows)]
    use std::{
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        rc::Rc,
    };

    pub(in super::super) struct Folder {
        path: PathBuf,
        #[cfg(windows)]
        anchor: Rc<Anchor>,
    }

    // Keep the child and every ancestor open without write/delete sharing.
    // A component cannot be swapped for a junction between inspection and use.
    #[cfg(windows)]
    struct Anchor {
        _handle: File,
        _parent: Option<Rc<Anchor>>,
    }

    #[cfg(windows)]
    fn open_nofollow(path: &Path, directory: bool) -> io::Result<File> {
        const FILE_SHARE_READ: u32 = 1;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT
                    | if directory {
                        FILE_FLAG_BACKUP_SEMANTICS
                    } else {
                        0
                    },
            )
            .open(path)
    }

    fn is_link(metadata: &Metadata) -> bool {
        #[cfg(windows)]
        {
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        }
        #[cfg(not(windows))]
        metadata.is_symlink()
    }

    impl Folder {
        pub(in super::super) fn open(root: &Path) -> io::Result<Self> {
            let path = root.canonicalize()?;
            #[cfg(windows)]
            let anchor = Rc::new(Anchor {
                _handle: open_nofollow(&path, true)?,
                _parent: None,
            });
            #[cfg(windows)]
            let metadata = anchor._handle.metadata()?;
            #[cfg(not(windows))]
            let metadata = path.symlink_metadata()?;
            if !metadata.is_dir() || is_link(&metadata) {
                return Err(io::Error::other("Selected pack root is not a directory"));
            }
            Ok(Self {
                path,
                #[cfg(windows)]
                anchor,
            })
        }

        pub(in super::super) fn child(&self, name: &str) -> io::Result<Self> {
            let path = self.path.join(name);
            #[cfg(windows)]
            let (metadata, anchor) = {
                let handle = open_nofollow(&path, true)?;
                (
                    handle.metadata()?,
                    Rc::new(Anchor {
                        _handle: handle,
                        _parent: Some(self.anchor.clone()),
                    }),
                )
            };
            #[cfg(not(windows))]
            let metadata = path.symlink_metadata()?;
            if is_link(&metadata)
                || !metadata.is_dir()
                || !path.canonicalize()?.starts_with(&self.path)
            {
                return Err(io::Error::other("Not a regular pack directory"));
            }
            Ok(Self {
                path,
                #[cfg(windows)]
                anchor,
            })
        }

        pub(in super::super) fn file(&self, name: &str) -> io::Result<File> {
            let path = self.path.join(name);
            #[cfg(windows)]
            let file = open_nofollow(&path, false)?;
            #[cfg(not(windows))]
            let file = File::open(&path)?;
            if is_link(&file.metadata()?)
                || is_link(&path.symlink_metadata()?)
                || !path.canonicalize()?.starts_with(&self.path)
            {
                return Err(io::Error::other("File is outside the selected pack"));
            }
            regular(file)
        }

        pub(in super::super) fn has_entry(&self, name: &str) -> bool {
            !self
                .path
                .join(name)
                .symlink_metadata()
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        }

        pub(in super::super) fn entries(
            &self,
        ) -> io::Result<impl Iterator<Item = io::Result<Entry>> + '_> {
            Ok(fs::read_dir(&self.path)?.map(|entry| {
                let entry = entry?;
                let metadata = entry.metadata()?;
                let kind = if is_link(&metadata) {
                    Kind::Other
                } else if metadata.is_dir() {
                    Kind::Directory
                } else if metadata.is_file() {
                    Kind::File
                } else {
                    Kind::Other
                };
                Ok(Entry {
                    name: entry.file_name().into_string().unwrap_or_default(),
                    kind,
                })
            }))
        }
    }
}

pub(super) use platform::Folder;

impl Folder {
    pub(super) fn below(&self, rel: &str) -> io::Result<Self> {
        let mut parts = rel.split('/');
        let mut dir = self.child(parts.next().unwrap_or_default())?;
        for name in parts {
            dir = dir.child(name)?;
        }
        Ok(dir)
    }

    pub(super) fn file_at(&self, rel: &str) -> io::Result<File> {
        if let Some((dir, name)) = rel.rsplit_once('/') {
            self.below(dir)?.file(name)
        } else {
            self.file(rel)
        }
    }
}

fn regular(file: File) -> io::Result<File> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Not a regular pack file"));
    }
    Ok(file)
}
