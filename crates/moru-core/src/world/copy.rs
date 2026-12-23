//! The translated copy of a save, as a folder or a zip. It is put together
//! beside its place and moved there whole, so nothing is ever replaced and a
//! copy that fails leaves nothing behind.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rayon::prelude::*;
use serde::Serialize;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::plan::{self, Left};
use super::region;
use super::save::{Reader, Save};
use super::scan::{self, Kind, Piece, Scanned, Touched, beside, external_file, is_nbt};
use super::text::{Answers, Unit};
use super::visit::Found;
use crate::archive;
use crate::cause::at;
use crate::output::{FileOutput, RefusedRow};
use crate::structured::datapack::structure;

type Result<T, E = String> = std::result::Result<T, E>;
/// New contents, by their path in the save.
type Files = Vec<(String, Vec<u8>)>;

/// What [`super::translate`] made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Copied {
    pub path: PathBuf,
    /// Files that differ from the source's.
    pub changed: usize,
    /// Texts that differ, each counted once.
    pub translated: usize,
    /// Rows whose translation has no place in the copy: they keep their source.
    pub refused: Vec<RefusedRow>,
    /// Texts the map keeps whatever is translated.
    pub left: Vec<Left>,
}

fn failed(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("world-destination: {}", at(path.display(), error))
}

/// Where the copy goes, when nothing is in its way.
pub(super) fn place(save: &Save, destination: &Path) -> Result<PathBuf> {
    let parent = destination
        .parent()
        .map(|parent| match parent.as_os_str().is_empty() {
            // A name alone is in the current folder.
            true => Path::new("."),
            false => parent,
        })
        .and_then(|parent| parent.canonicalize().ok())
        .ok_or("world-destination: The folder for the copy doesn't exist.")?;
    if save.holds(&parent) {
        return Err("world-destination: The copy can't go into the world it is made from.".into());
    }
    let destination = parent.join(destination.file_name().unwrap_or_default());
    if destination.symlink_metadata().is_ok() {
        return Err(format!(
            "world-destination: There is already something at {}.",
            destination.display()
        ));
    }
    Ok(destination)
}

/// `destination`, from [`place`], ending in `.zip` makes a zip, anything else
/// a world folder.
pub(super) fn write(
    save: &Save,
    scanned: &Scanned,
    files: &[FileOutput],
    destination: PathBuf,
    locales: (&str, &str),
) -> Result<Copied> {
    let parent = destination.parent().unwrap_or(&destination);
    let zipped = destination
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    let mut stage = tempfile::Builder::new();
    stage.prefix(".moru-world-");
    // It becomes the copy, which is as open to others as any new folder.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        stage.permissions(fs::Permissions::from_mode(0o777));
    }
    let stage = stage.tempdir_in(parent).map_err(failed(parent))?;

    let rows: BTreeMap<&str, &FileOutput> = files
        .iter()
        .filter(|file| plan::is_rows(&file.source_path))
        .map(|file| (file.source_path.as_str(), file))
        .collect();
    let translated = |path: &str, key: &str| rows.get(path)?.full.get(key).map(String::as_str);
    // A translation with no spelling in one place stays out of all of them,
    // which is only known once the place is written.
    let mut unwritable = HashSet::new();
    let (changed, answers, refused) = loop {
        let (answers, refused) = scanned.plan.answers(&translated, &unwritable);
        let written = rewrite(save, scanned, &answers, stage.path())?;
        let before = unwritable.len();
        unwritable.extend(written.refused);
        if unwritable.len() == before {
            break (written.changed, answers, refused);
        }
        for entry in fs::read_dir(stage.path()).map_err(failed(parent))? {
            let path = entry.map_err(failed(parent))?.path();
            if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            }
            .map_err(failed(&path))?;
        }
    };
    let mut changed: HashSet<String> = changed.into_iter().collect();
    if let Some(path) = languages(save, files, stage.path(), locales)? {
        changed.insert(path);
    }

    if zipped {
        let path = stage.path().join(".copy.zip");
        archive_copy(save, stage.path(), &changed, &path, &destination)
            .map_err(failed(&destination))?;
        save.verify()?;
        tempfile::TempPath::try_from_path(path)
            .and_then(|zip| {
                zip.persist_noclobber(&destination)
                    .map_err(|error| error.error)
            })
            .map_err(failed(&destination))?;
    } else {
        folder_copy(save, stage.path(), &changed)?;
        save.verify()?;
        crate::output::publish_new_directory(stage.path(), &destination)
            .map_err(failed(&destination))?;
        let _ = stage.keep();
    }
    Ok(Copied {
        path: destination,
        changed: changed.len(),
        translated: answers.names.len() + answers.units.len(),
        refused,
        left: scanned.plan.left.clone(),
    })
}

struct Written {
    changed: Vec<String>,
    refused: Vec<Unit>,
}

/// Write every file with translated text into `stage`.
fn rewrite(save: &Save, scanned: &Scanned, answers: &Answers, stage: &Path) -> Result<Written> {
    // A zipped data pack is one file with many documents.
    let mut files: BTreeMap<usize, Vec<&Touched>> = BTreeMap::new();
    for touched in &scanned.touched {
        files
            .entry(touched.document.file)
            .or_default()
            .push(touched);
    }
    let files: Vec<(usize, Vec<&Touched>)> = files.into_iter().collect();
    let refused = Mutex::new(Vec::new());
    let changed: Vec<Vec<String>> = files
        .par_iter()
        .map_init(
            || save.reader(),
            |reader, (index, touched)| {
                let path = &save.files[*index].path;
                let bytes = reader
                    .read(*index)
                    .map_err(|error| format!("world-changed: {path}: {error}"))?;
                let mut refuse = |found: Found| {
                    refused
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .extend(found.refused);
                };
                let written = match (touched.as_slice(), touched[0].document.kind) {
                    (documents, _) if documents[0].document.member.is_some() => {
                        pack(save, path, bytes, documents, answers, &mut refuse)?
                            .map(|bytes| vec![(path.clone(), bytes)])
                    }
                    ([region], Kind::Region { at }) => {
                        region_file(save, reader, region, at, bytes, answers, &mut refuse)?
                    }
                    (documents, _) => {
                        document(save, path, &bytes, documents[0], answers, &mut refuse)?
                            .map(|bytes| vec![(path.clone(), bytes)])
                    }
                };
                let mut changed = Vec::new();
                for (path, bytes) in written.into_iter().flatten() {
                    store(stage, &path, &bytes)?;
                    changed.push(path);
                }
                Ok::<_, String>(changed)
            },
        )
        .collect::<Result<_>>()?;
    Ok(Written {
        changed: changed.into_iter().flatten().collect(),
        refused: refused
            .into_inner()
            .unwrap_or_else(|error| error.into_inner()),
    })
}

fn store(stage: &Path, path: &str, bytes: &[u8]) -> Result<()> {
    let target = stage.join(path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(failed(&target))?;
    }
    fs::write(&target, bytes).map_err(failed(&target))
}

/// A document's new NBT or text; `None` when nothing in it changed. When the
/// result outgrew its format, everything translated in it is refused.
fn visit(
    piece: &Piece<'_>,
    bytes: &[u8],
    answers: &Answers,
    refuse: &mut dyn FnMut(Found),
) -> Result<Option<Vec<u8>>> {
    let (found, edits) = piece.visit(bytes, Some(answers))?;
    if edits.is_empty() {
        refuse(found);
        return Ok(None);
    }
    let text = !(is_nbt(piece.kind) || matches!(piece.kind, Kind::Region { .. }));
    let written = if text {
        let source = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
        Ok(edits.write_text(source).map(String::into_bytes))
    } else {
        edits.write_nbt(bytes)
    };
    match written {
        Ok(new) => {
            refuse(found);
            Ok(new)
        }
        Err(_) => {
            refuse(Found {
                refused: found.sites.into_iter().map(|site| site.unit).collect(),
                ..Found::default()
            });
            Ok(None)
        }
    }
}

fn document(
    save: &Save,
    path: &str,
    bytes: &[u8],
    touched: &Touched,
    answers: &Answers,
    refuse: &mut dyn FnMut(Found),
) -> Result<Option<Vec<u8>>> {
    let piece = Piece {
        kind: touched.document.kind,
        path,
        version: save.version,
        id: touched.document.id(),
    };
    if !is_nbt(piece.kind) {
        return visit(&piece, bytes, answers, refuse);
    }
    let (header, nbt) = scan::unpack(bytes)?;
    let Some(new) = visit(&piece, &nbt, answers, refuse)? else {
        return Ok(None);
    };
    match header {
        Some(header) => structure::deflate(header, &new).map(Some),
        None => Ok(Some(new)),
    }
}

fn region_file(
    save: &Save,
    reader: &mut Reader<'_>,
    touched: &Touched,
    at: (i64, i64),
    mut bytes: Vec<u8>,
    answers: &Answers,
    refuse: &mut dyn FnMut(Found),
) -> Result<Option<Files>> {
    let path = &save.files[touched.document.file].path;
    let mut piece = Piece {
        kind: touched.document.kind,
        path,
        version: save.version,
        id: touched.document.id(),
    };
    let unreadable = |error: io::Error| format!("{path}: {error}");
    let mut files = Vec::new();
    let mut changed = false;
    let mut buffer = Vec::new();
    for slot in region::slots(&bytes) {
        if !touched.chunks.contains(&slot.index) {
            continue;
        }
        let record = slot
            .record(&bytes)
            .map_err(|_| format!("world-changed: {path}"))?;
        let (compression, external) = (record.compression, record.external);
        piece.id.chunk = slot.index;
        let name = external_file(save, path, at, slot.index);
        let new = if external {
            let data = name
                .and_then(|index| reader.read(index).ok())
                .ok_or_else(|| format!("world-changed: {path}"))?;
            let nbt = region::inflate(compression, &data, &mut buffer)
                .map_err(|_| format!("world-changed: {path}"))?;
            visit(&piece, nbt, answers, refuse)?
        } else {
            let nbt = record
                .nbt(&mut buffer)
                .map_err(|_| format!("world-changed: {path}"))?;
            visit(&piece, nbt, answers, refuse)?
        };
        let Some(new) = new else { continue };
        let data = region::deflate(compression, &new).map_err(unreadable)?;
        let beside = beside(path, &region::external_name(at, slot.index));
        if external {
            files.push((beside, data.into_owned()));
        } else {
            changed = true;
            if let Some(data) =
                region::replace(&mut bytes, slot, compression, data).map_err(unreadable)?
            {
                files.push((beside, data));
            }
        }
    }
    if changed {
        files.push((path.clone(), bytes));
    }
    Ok((!files.is_empty()).then_some(files))
}

/// A zipped data pack with its changed members in their places.
fn pack(
    save: &Save,
    path: &str,
    bytes: Vec<u8>,
    documents: &[&Touched],
    answers: &Answers,
    refuse: &mut dyn FnMut(Found),
) -> Result<Option<Vec<u8>>> {
    let unreadable = |error: io::Error| format!("{path}: {error}");
    let mut archive = scan::open_pack(bytes).map_err(unreadable)?;
    let mut members = BTreeMap::new();
    for touched in documents {
        let Some((index, name)) = &touched.document.member else {
            continue;
        };
        let (index, name) = (*index, name.as_str());
        let bytes = scan::read_member(&mut archive, index).map_err(unreadable)?;
        if let Some(new) = document(save, name, &bytes, touched, answers, refuse)? {
            members.insert(name.to_owned(), new);
        }
    }
    if members.is_empty() {
        return Ok(None);
    }
    let mut out = io::Cursor::new(Vec::new());
    rezip(&mut archive, &mut out, |name| members.remove(name)).map_err(unreadable)?;
    Ok(Some(out.into_inner()))
}

/// Copy a zip, its members' bytes, times and order kept, with the contents
/// `change` gives in place of some.
fn rezip<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    out: &mut (impl Write + Seek),
    mut change: impl FnMut(&str) -> Option<Vec<u8>>,
) -> io::Result<()> {
    let mut writer = ZipWriter::new(out);
    copy_members(archive, &mut writer, &mut |name| {
        (name.to_owned(), change(name).map(Content::Bytes))
    })?;
    writer.finish()?;
    Ok(())
}

enum Content {
    Bytes(Vec<u8>),
    File(PathBuf),
    /// A file of the save, by its index.
    Same(usize),
}

/// A member still to be compressed.
struct Fresh {
    name: String,
    content: Content,
    options: SimpleFileOptions,
}

enum Member {
    /// One of the source zip's, under a name of its own when it moves.
    Kept(usize, Option<String>),
    Fresh(Fresh),
}

/// Every member of `archive`, under the name and with the content `change`
/// gives.
fn members<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    change: &mut dyn FnMut(&str) -> (String, Option<Content>),
) -> io::Result<Vec<Member>> {
    let mut members = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let member = archive.by_index_raw(index)?;
        let old = member.name()?.into_owned();
        let (name, content) = change(&old);
        let Some(content) = content else {
            members.push(Member::Kept(index, (name != old).then_some(name)));
            continue;
        };
        let method = match member.compression() {
            CompressionMethod::Stored => CompressionMethod::Stored,
            _ => CompressionMethod::Deflated,
        };
        let mut options = SimpleFileOptions::default().compression_method(method);
        if let Some(modified) = member.last_modified() {
            options = options.last_modified_time(modified);
        }
        if let Some(mode) = member.unix_mode() {
            options = options.unix_permissions(mode);
        }
        members.push(Member::Fresh(Fresh {
            name,
            content,
            options,
        }));
    }
    Ok(members)
}

fn copy_members<R: Read + Seek, W: Write + Seek>(
    archive: &mut zip::ZipArchive<R>,
    writer: &mut ZipWriter<W>,
    change: &mut dyn FnMut(&str) -> (String, Option<Content>),
) -> io::Result<()> {
    for member in members(archive, change)? {
        match member {
            Member::Kept(index, name) => keep(archive, writer, index, name)?,
            Member::Fresh(fresh) => fresh.write(writer, |_| Err(io::Error::other("no save")))?,
        }
    }
    Ok(())
}

fn keep<R: Read + Seek, W: Write + Seek>(
    archive: &mut zip::ZipArchive<R>,
    writer: &mut ZipWriter<W>,
    index: usize,
    name: Option<String>,
) -> io::Result<()> {
    let member = archive.by_index_raw(index)?;
    match name {
        Some(name) => writer.raw_copy_file_rename(member, name)?,
        None => writer.raw_copy_file(member)?,
    }
    Ok(())
}

impl Fresh {
    fn write<W: Write + Seek>(
        self,
        writer: &mut ZipWriter<W>,
        same: impl FnOnce(usize) -> io::Result<Vec<u8>>,
    ) -> io::Result<()> {
        let bytes = match self.content {
            Content::Bytes(bytes) => bytes,
            Content::File(path) => fs::read(path)?,
            Content::Same(index) => same(index)?,
        };
        let large = bytes.len() > u32::MAX as usize;
        writer.start_file(self.name, self.options.large_file(large))?;
        writer.write_all(&bytes)
    }
}

/// The world's resource pack with the target language's files in it, next to
/// everything it had. The answer is its path in the save.
fn languages(
    save: &Save,
    files: &[FileOutput],
    stage: &Path,
    (source, target): (&str, &str),
) -> Result<Option<String>> {
    let Some(index) = scan::resources(save) else {
        return Ok(None);
    };
    let path = &save.files[index].path;
    let unreadable = |error: io::Error| format!("{path}: {error}");
    let outputs: Vec<(&FileOutput, &str)> = files
        .iter()
        .filter(|file| !file.fresh.is_empty())
        .filter_map(|file| {
            let (archive, member) = archive::split_member(&file.source_path)?;
            (archive == path).then_some((file, member))
        })
        .collect();
    if outputs.is_empty() {
        return Ok(None);
    }
    let bytes = save.reader().read(index).map_err(unreadable)?;
    let mut pack = scan::open_pack(bytes).map_err(unreadable)?;
    let mut contents: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (file, member) in outputs {
        let mut text = |name: &str| -> Result<Option<String>> {
            match pack.index_for_name(name) {
                Some(index) => scan::read_member(&mut pack, index)
                    .map(|bytes| Some(crate::text::decode(&bytes)))
                    .map_err(unreadable),
                None => Ok(None),
            }
        };
        let original = text(member)?.ok_or_else(|| format!("world-changed: {member}"))?;
        let name = crate::output::replace_locale_in_path(member, source, target, true);
        let existing = text(&name)?;
        let written =
            crate::output::language_file(&name, &original, existing.as_deref(), &file.full)
                .ok_or_else(|| format!("{member}: not a language file"))?;
        contents.insert(name, written.into_bytes());
    }
    let target = stage.join(path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(failed(&target))?;
    }
    let mut out = File::create(&target).map_err(failed(&target))?;
    let mut writer = ZipWriter::new(&mut out);
    let copied = copy_members(&mut pack, &mut writer, &mut |name| {
        (name.to_owned(), contents.remove(name).map(Content::Bytes))
    });
    copied.map_err(unreadable)?;
    for (name, bytes) in contents {
        let options = options_for(&name);
        writer
            .start_file(name, options)
            .map_err(io::Error::from)
            .and_then(|()| writer.write_all(&bytes))
            .map_err(unreadable)?;
    }
    writer.finish().map_err(|error| unreadable(error.into()))?;
    Ok(Some(path.clone()))
}

/// Fill `stage` with everything the translation left alone.
fn folder_copy(save: &Save, stage: &Path, changed: &HashSet<String>) -> Result<()> {
    if save.is_zip() {
        return unzip(save, stage, changed);
    }
    for folder in save.directories() {
        let target = stage.join(folder);
        fs::create_dir_all(&target).map_err(failed(&target))?;
    }
    (0..save.files.len())
        .into_par_iter()
        .map_init(
            || save.reader(),
            |reader, index| {
                let file = &save.files[index];
                let (source, relative, modified) = save.on_disk(file).expect("a folder's file");
                let target = stage.join(relative);
                if !changed.contains(&file.path) {
                    // The lock is ours to read; anyone else would let go of it.
                    if file.path == super::save::LOCK {
                        let bytes = reader.read(index).map_err(failed(&target))?;
                        fs::write(&target, bytes).map_err(failed(&target))?;
                    } else {
                        let length = fs::copy(&source, &target).map_err(failed(&target))?;
                        if length != file.size {
                            return Err(format!("world-changed: {}", file.path));
                        }
                    }
                }
                // Players sort by it, and it says when a map was made.
                let _ = File::options()
                    .write(true)
                    .open(&target)
                    .and_then(|file| file.set_modified(modified));
                Ok(())
            },
        )
        .collect()
}

fn unzip(save: &Save, stage: &Path, changed: &HashSet<String>) -> Result<()> {
    (0..save.files.len())
        .into_par_iter()
        .map_init(
            || save.reader(),
            |reader, index| {
                let file = &save.files[index];
                if changed.contains(&file.path) {
                    return Ok(());
                }
                let bytes = reader
                    .read(index)
                    .map_err(|error| format!("world-changed: {}: {error}", file.path))?;
                store(stage, &file.path, &bytes)
            },
        )
        .collect()
}

/// The copy as a zip: the chosen zip's own members with the changed ones in
/// place, or the world folder packed.
fn archive_copy(
    save: &Save,
    stage: &Path,
    changed: &HashSet<String>,
    out: &Path,
    destination: &Path,
) -> io::Result<()> {
    // Unpacked beside the original, the folder must not be the original.
    let folder = destination
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let mut archive = None;
    let mut written = HashSet::new();
    let mut all = Vec::new();
    let prefix = match save.zip() {
        Some((path, prefix)) => {
            // Only the save's own folder is renamed, not what holds it.
            let above = prefix
                .trim_end_matches('/')
                .rfind('/')
                .map_or("", |at| &prefix[..=at]);
            let new = if prefix.is_empty() {
                String::new()
            } else {
                format!("{above}{folder}/")
            };
            let source = zip::ZipArchive::new(io::BufReader::new(File::open(path)?))?;
            all = members(archive.insert(source), &mut |name| {
                let Some(inside) = name.strip_prefix(prefix) else {
                    return (name.to_owned(), None);
                };
                let content = changed.contains(inside).then(|| {
                    written.insert(inside.to_owned());
                    Content::File(stage.join(inside))
                });
                (format!("{new}{inside}"), content)
            })?;
            new
        }
        None => format!("{folder}/"),
    };
    let mut writer = ZipWriter::new(io::BufWriter::new(File::create_new(out)?));
    if save.zip().is_none() {
        for folder in save.directories() {
            let name = format!("{prefix}{}/", folder.to_string_lossy().replace('\\', "/"));
            writer.add_directory(name, SimpleFileOptions::default())?;
        }
        all.extend(save.files.iter().enumerate().map(|(index, file)| {
            let content = if changed.contains(&file.path) {
                written.insert(file.path.clone());
                Content::File(stage.join(&file.path))
            } else {
                Content::Same(index)
            };
            Member::Fresh(Fresh {
                name: format!("{prefix}{}", file.path),
                content,
                options: options_for(&file.path),
            })
        }));
    }
    // Chunks that no longer fit their region file.
    let mut added: Vec<&String> = changed
        .iter()
        .filter(|path| !written.contains(*path))
        .collect();
    added.sort_unstable();
    all.extend(added.into_iter().map(|path| {
        Member::Fresh(Fresh {
            name: format!("{prefix}{path}"),
            content: Content::File(stage.join(path)),
            options: options_for(path),
        })
    }));

    // Compressed on every core, a few files at a time, and written in order.
    let mut all = all.into_iter().peekable();
    while all.peek().is_some() {
        let packed: Vec<Packed> = all
            .by_ref()
            .take(2 * rayon::current_num_threads())
            .collect::<Vec<_>>()
            .into_par_iter()
            .map_init(
                || save.reader(),
                |reader, member| match member {
                    Member::Kept(index, name) => Ok(Packed::Kept(index, name)),
                    Member::Fresh(fresh) => {
                        let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
                        fresh.write(&mut zip, |index| reader.read(index))?;
                        Ok(Packed::Zipped(zip.finish()?.into_inner()))
                    }
                },
            )
            .collect::<io::Result<_>>()?;
        for member in packed {
            match (member, &mut archive) {
                (Packed::Kept(index, name), Some(archive)) => {
                    keep(archive, &mut writer, index, name)?;
                }
                (Packed::Kept(..), None) => {}
                (Packed::Zipped(bytes), _) => {
                    let mut one = zip::ZipArchive::new(io::Cursor::new(bytes))?;
                    keep(&mut one, &mut writer, 0, None)?;
                }
            }
        }
    }
    writer.finish()?.flush()
}

enum Packed {
    Kept(usize, Option<String>),
    /// A zip of the one member.
    Zipped(Vec<u8>),
}

/// How a member is stored that no zip had before. Chunks are compressed
/// already, but not the space a region file keeps around them.
fn options_for(path: &str) -> SimpleFileOptions {
    let packed = [".mcc", ".zip", ".dat", ".nbt", ".png", ".ogg"]
        .iter()
        .any(|ext| path.ends_with(ext));
    SimpleFileOptions::default().compression_method(if packed {
        CompressionMethod::Stored
    } else {
        CompressionMethod::Deflated
    })
}
