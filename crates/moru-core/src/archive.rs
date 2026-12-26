//! Jars and resource-pack zips, read in memory.
//!
//! A file inside an archive is named `<archive>!/<member>`, the archive
//! relative to the modpack (`mods/create-6.0.4.jar!/assets/create/lang/en_us.json`).
//! Nothing is ever unpacked to disk: the central directory says what is
//! inside, and only the members someone asks for are decompressed.

use std::io::{self, Cursor, Read, Seek, Write};
#[cfg(feature = "native")]
use std::{fs::File, io::BufReader, path::Path};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Between the archive path and the member path.
pub const MEMBER_SEPARATOR: &str = "!/";

/// `(archive, member)` for a path naming an archive member.
pub fn split_member(path: &str) -> Option<(&str, &str)> {
    path.split_once(MEMBER_SEPARATOR)
}

/// `<archive>!/<member>`.
pub fn member_path(archive: &str, member: &str) -> String {
    format!("{archive}{MEMBER_SEPARATOR}{member}")
}

/// A single file name that means the same thing on every supported host.
pub(crate) fn portable_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    // Win32 devices retain their special meaning before a file extension.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    !["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"]
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
        && !stem.split_at_checked(3).is_some_and(|(prefix, suffix)| {
            (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
                && matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        })
}

/// A member name that stays inside the archive: no absolute path, no `..`.
/// Anything else could escape the output folder once the name becomes a
/// path on export, so such members are never offered.
pub fn is_safe_name(name: &str) -> bool {
    !name.starts_with(['/', '\\'])
        && !name.contains(['\0', ':'])
        && !name
            .split(['/', '\\'])
            .any(|part| part == ".." || part.ends_with([' ', '.']))
}

/// One open archive.
pub struct Archive<R> {
    zip: ZipArchive<R>,
}

/// One central-directory record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberInfo {
    pub index: usize,
    pub name: String,
    pub is_dir: bool,
}

#[cfg(feature = "native")]
impl Archive<BufReader<File>> {
    pub fn open(path: &Path) -> io::Result<Self> {
        Archive::new(BufReader::new(File::open(path)?))
    }
}

impl Archive<Cursor<Vec<u8>>> {
    pub fn from_bytes(data: Vec<u8>) -> io::Result<Self> {
        Archive::new(Cursor::new(data))
    }
}

impl<R: Read + Seek> Archive<R> {
    pub(crate) fn new(reader: R) -> io::Result<Self> {
        Ok(Archive {
            zip: ZipArchive::new(reader)?,
        })
    }

    /// Inspect one central-directory name without first copying every path.
    /// Shares the exact same safety filter as the public inventory.
    pub(crate) fn member_name(&self, index: usize) -> Option<std::borrow::Cow<'_, str>> {
        let name = self.zip.name_for_index(index)?.ok()?;
        is_safe_name(&name).then_some(name)
    }

    pub(crate) fn member_count(&self) -> usize {
        self.zip.len()
    }

    /// Every record with a readable, safe name, in central-directory
    /// order. A name repeated in the directory is listed once.
    pub fn members(&self) -> Vec<MemberInfo> {
        (0..self.zip.len())
            .filter_map(|index| {
                let name = self.member_name(index)?;
                Some(MemberInfo {
                    index,
                    is_dir: name.ends_with('/'),
                    name: name.into_owned(),
                })
            })
            .collect()
    }

    /// The names of [`Archive::members`].
    pub fn names(&self) -> Vec<String> {
        self.members()
            .into_iter()
            .map(|member| member.name)
            .collect()
    }

    pub fn read_index(&mut self, index: usize) -> io::Result<Vec<u8>> {
        let mut file = self.zip.by_index(index)?;
        let mut data = Vec::with_capacity(usize::try_from(file.size()).unwrap_or(0).min(1 << 24));
        file.read_to_end(&mut data)?;
        Ok(data)
    }

    /// The member's bytes into `buf`, reusing its allocation. A member
    /// larger than `limit` is refused without reading it.
    pub fn read_index_into(
        &mut self,
        index: usize,
        buf: &mut Vec<u8>,
        limit: u64,
    ) -> io::Result<()> {
        buf.clear();
        let file = self.zip.by_index(index)?;
        if file.size() > limit {
            return Err(io::Error::other("archive member exceeds the size limit"));
        }
        file.take(limit + 1).read_to_end(buf)?;
        if buf.len() as u64 > limit {
            return Err(io::Error::other("archive member exceeds the size limit"));
        }
        Ok(())
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }

    /// The member's bytes, or None when the archive has no such member.
    pub fn read(&mut self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match self.zip.index_for_name(name) {
            Some(index) => self.read_index(index).map(Some),
            None => Ok(None),
        }
    }

    /// [`Archive::read`], refusing a member larger than `limit`.
    pub fn read_capped(&mut self, name: &str, limit: u64) -> io::Result<Option<Vec<u8>>> {
        let Some(index) = self.zip.index_for_name(name) else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        self.read_index_into(index, &mut bytes, limit)?;
        Ok(Some(bytes))
    }

    /// `(name, deflated, bytes)` for every file record, in order; directory
    /// records are skipped. Stored and deflated members are all an archive
    /// written by moru holds; any other method is an error.
    pub fn files(&mut self) -> io::Result<Vec<(String, bool, Vec<u8>)>> {
        let mut out = Vec::new();
        for member in self.members() {
            if member.is_dir {
                continue;
            }
            let deflated = match self.zip.by_index_raw(member.index)?.compression() {
                CompressionMethod::Stored => false,
                CompressionMethod::Deflated => true,
                other => {
                    return Err(io::Error::other(format!(
                        "{}: unexpected compression {other}",
                        member.name
                    )));
                }
            };
            out.push((member.name, deflated, self.read_index(member.index)?));
        }
        Ok(out)
    }
}

/// Selecting a pack is not permission to read through links to files outside it.
#[cfg(feature = "native")]
pub(crate) fn confined_path(root: &Path, candidate: &Path) -> io::Result<std::path::PathBuf> {
    let root = root.canonicalize()?;
    let resolved = candidate.canonicalize()?;
    if resolved.starts_with(&root) {
        Ok(resolved)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file is outside the selected modpack",
        ))
    }
}

/// The bytes behind a scan path: a file below `root`, or a member of an
/// archive below `root`. Absolute paths are taken as they are.
#[cfg(feature = "native")]
pub fn read_path(root: &Path, path: &str) -> io::Result<Vec<u8>> {
    let resolve = |name: &str| {
        let input = Path::new(name);
        if input.is_absolute() {
            Ok(input.to_owned())
        } else {
            confined_path(root, &root.join(input))
        }
    };
    match split_member(path) {
        Some((archive, member)) => {
            Archive::open(&resolve(archive)?)?
                .read(member)?
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("{archive} has no member {member}"),
                    )
                })
        }
        None => std::fs::read(resolve(path)?),
    }
}

/// Loose files a read sees differently from the disk, by path relative to
/// the modpack: the bytes a file had before something else replaced it, or
/// nothing for a file that was not there. The desktop app lends one while a
/// translation it put into the instance is there, so a scan or an export
/// reads the instance as it was before.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Overlay(std::collections::BTreeMap<String, Option<Vec<u8>>>);

impl Overlay {
    pub fn insert(&mut self, path: String, bytes: Option<Vec<u8>>) {
        self.0.insert(path, bytes);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the overlay says the file was not there.
    pub fn absent(&self, path: &str) -> bool {
        matches!(self.0.get(path), Some(None))
    }

    /// The file's bytes as the overlay has them; `None` when the disk has the answer.
    pub fn read(&self, path: &str) -> Option<io::Result<Vec<u8>>> {
        self.0.get(path).map(|bytes| {
            bytes.clone().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("{path} was not there"))
            })
        })
    }
}

/// [`read_path`], with `overlay` answering for the loose files it holds.
#[cfg(feature = "native")]
pub fn read_path_over(root: &Path, path: &str, overlay: Option<&Overlay>) -> io::Result<Vec<u8>> {
    match overlay.and_then(|overlay| overlay.read(path)) {
        Some(read) => read,
        None => read_path(root, path),
    }
}

/// A file to put in a new archive.
pub struct NewMember<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
    pub deflate: bool,
}

/// A zip holding `members` in the order given, with fixed timestamps so
/// the same input always gives the same bytes.
pub fn write_zip(members: &[NewMember<'_>]) -> io::Result<Vec<u8>> {
    Ok(write_zip_to(Cursor::new(Vec::new()), members)?.into_inner())
}

pub fn write_zip_to<W: io::Write + Seek>(out: W, members: &[NewMember<'_>]) -> io::Result<W> {
    let mut writer = ZipWriter::new(out);
    for member in members {
        let method = if member.deflate {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        writer.start_file(
            member.name,
            SimpleFileOptions::default().compression_method(method),
        )?;
        writer.write_all(member.data)?;
    }
    Ok(writer.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_archives_read_back() {
        let data = write_zip(&[
            NewMember {
                name: "assets/a/lang/en_us.json",
                data: b"{}",
                deflate: true,
            },
            NewMember {
                name: "dir/",
                data: b"",
                deflate: false,
            },
            NewMember {
                name: "../escape.json",
                data: b"x",
                deflate: false,
            },
        ])
        .unwrap();
        let mut archive = Archive::from_bytes(data).unwrap();
        assert_eq!(archive.names(), ["assets/a/lang/en_us.json", "dir/"]);
        assert_eq!(
            archive.read("assets/a/lang/en_us.json").unwrap().unwrap(),
            b"{}"
        );
        assert!(archive.read("missing").unwrap().is_none());
        let files = archive.files().unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].1);
    }

    #[test]
    fn member_paths_split_at_the_first_separator() {
        assert_eq!(
            split_member("mods/a.jar!/assets/a/lang/en_us.json"),
            Some(("mods/a.jar", "assets/a/lang/en_us.json"))
        );
        assert_eq!(split_member("config/a.json"), None);
        assert_eq!(member_path("mods/a.jar", "x/y"), "mods/a.jar!/x/y");
    }
}
