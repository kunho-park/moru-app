//! The translated copy of a save, as a folder or a zip. It is put together
//! beside its place and moved there whole, so nothing is ever replaced and a
//! copy that fails leaves nothing behind.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rayon::prelude::*;
use serde::Serialize;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::plan::{self, Left};
use super::region;
use super::resources::{is_own_font, with_letters};
use super::save::{Reader, Save};
use super::scan::{self, Kind, Piece, Scanned, Touched, beside, external_file, is_nbt};
use super::text::{Answers, Unit};
use super::visit::Found;
use crate::archive;
use crate::cause::at;
use crate::output::{FileOutput, RefusedRow};
use crate::parsers::json;
use crate::structured::datapack::structure;

type Result<T, E = String> = std::result::Result<T, E>;
/// New contents, by their path in the save.
type Files = Vec<(String, Vec<u8>)>;

/// A file larger than this goes into a zip as it is read.
const LARGE: u64 = if cfg!(test) { 1 } else { 64 } * 1024 * 1024;

/// What [`super::translate`] made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Copied {
    pub path: PathBuf,
    /// Files that differ from the source's.
    pub changed: usize,
    /// Rows whose translation is in it.
    pub translated: usize,
    /// Rows whose translation has no place in the copy: they keep their source.
    pub refused: Vec<RefusedRow>,
    /// Texts the map keeps whatever is translated.
    pub left: Vec<Left>,
    /// Files of the zip that aren't in the copy: unpacked, their names would
    /// lead out of its folder, or they are damaged and beside the map.
    pub dropped: Vec<String>,
}

/// Is told each file that has its translation.
pub(super) type Wrote<'a> = &'a (dyn Fn(&str) + Sync);

/// Where changed files wait for the rest of the copy.
pub(super) enum Stage<'a> {
    Folder(PathBuf, Wrote<'a>),
    Memory(Mutex<BTreeMap<String, Vec<u8>>>),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

impl Stage<'_> {
    fn store(&self, path: &str, bytes: Vec<u8>) -> Result<()> {
        match self {
            Stage::Folder(root, wrote) => {
                let target = create_parent(root, path)?;
                fs::write(&target, bytes).map_err(failed(&target))?;
                wrote(path);
                Ok(())
            }
            Stage::Memory(files) => {
                lock(files).insert(path.to_owned(), bytes);
                Ok(())
            }
        }
    }

    fn content(&self, path: &str) -> Content {
        match self {
            Stage::Folder(root, _) => Content::File(root.join(path)),
            Stage::Memory(files) => Content::Bytes(lock(files).remove(path).unwrap_or_default()),
        }
    }

    fn clear(&self) -> Result<()> {
        match self {
            Stage::Folder(root, _) => fs::remove_dir_all(root)
                .and_then(|()| fs::create_dir(root))
                .map_err(failed(root)),
            Stage::Memory(files) => {
                lock(files).clear();
                Ok(())
            }
        }
    }
}

/// Where `path` goes below `root`, its folder made.
fn create_parent(root: &Path, path: &str) -> Result<PathBuf> {
    let target = root.join(path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(failed(&target))?;
    }
    Ok(target)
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
    wrote: Wrote<'_>,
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
    let folder = stage.tempdir_in(parent).map_err(failed(parent))?;
    // A folder deeper than the worlds beside it, where the game doesn't list
    // what may be half of one.
    let root = folder.path().join("copy");
    fs::create_dir(&root).map_err(failed(parent))?;
    let stage = Stage::Folder(root.clone(), wrote);
    let mut done = translated(save, scanned, files, &stage, locales)?;

    if zipped {
        // Unpacked beside the original, the folder must not be the original.
        let name = destination.file_stem().unwrap_or_default();
        let name = name.to_string_lossy();
        let mut path = folder.path().join("copy.zip");
        let create = |path: &Path| File::create_new(path).map(io::BufWriter::new);
        let out = create(&path).map_err(failed(&destination))?;
        archive_copy(save, &stage, &done.changed, &name, out).map_err(failed(&destination))?;
        if save.outer().is_some() {
            let around = folder.path().join("outer.zip");
            let out = create(&around).map_err(failed(&destination))?;
            let dropped = wrap(save, Content::File(path), out).map_err(failed(&destination))?;
            done.dropped.extend(dropped);
            path = around;
        }
        save.verify()?;
        File::open(&path)
            .and_then(|zip| zip.sync_all())
            .and_then(|()| tempfile::TempPath::try_from_path(path))
            .and_then(|zip| {
                zip.persist_noclobber(&destination)
                    .map_err(|error| error.error)
            })
            .map_err(failed(&destination))?;
    } else {
        folder_copy(save, &root, &done.changed)?;
        save.verify()?;
        crate::output::publish_new_directory(&root, &destination).map_err(failed(&destination))?;
    }
    Ok(done.copied(destination, save, scanned))
}

/// The translated copy of a save in memory, as the zip it was.
pub(super) fn write_bytes(
    save: &Save,
    scanned: &Scanned,
    files: &[FileOutput],
    name: &str,
    locales: (&str, &str),
) -> Result<(Vec<u8>, Copied)> {
    let unwritable = |error: io::Error| format!("world-destination: {error}");
    let stage = Stage::Memory(Mutex::default());
    let mut done = translated(save, scanned, files, &stage, locales)?;
    let mut out = Cursor::new(Vec::new());
    archive_copy(save, &stage, &done.changed, name, &mut out).map_err(unwritable)?;
    if save.outer().is_some() {
        let inner = Content::Bytes(out.into_inner());
        out = Cursor::new(Vec::new());
        let dropped = wrap(save, inner, &mut out).map_err(unwritable)?;
        done.dropped.extend(dropped);
    }
    let copied = done.copied(PathBuf::from(name), save, scanned);
    Ok((out.into_inner(), copied))
}

/// What [`translated`] left in its stage.
struct Done {
    changed: HashSet<String>,
    translated: usize,
    refused: Vec<RefusedRow>,
    dropped: BTreeSet<String>,
}

impl Done {
    fn copied(mut self, path: PathBuf, save: &Save, scanned: &Scanned) -> Copied {
        self.dropped.extend(save.unsafe_names.iter().cloned());
        Copied {
            path,
            changed: self.changed.len(),
            translated: self.translated,
            refused: self.refused,
            left: scanned.plan.left.clone(),
            dropped: self.dropped.into_iter().collect(),
        }
    }
}

/// Put every file that changes into `stage`.
fn translated(
    save: &Save,
    scanned: &Scanned,
    files: &[FileOutput],
    stage: &Stage,
    locales: (&str, &str),
) -> Result<Done> {
    let rows: BTreeMap<&str, &FileOutput> = files
        .iter()
        .filter(|file| plan::is_rows(&file.source_path))
        .map(|file| (file.source_path.as_str(), file))
        .collect();
    let translated = |path: &str, key: &str| rows.get(path)?.full.get(key).map(String::as_str);
    // A translation with no spelling in one place stays out of all of them,
    // which is only known once the place is written.
    let mut unwritable = HashSet::new();
    loop {
        let (answers, refused) = scanned.plan.answers(&translated, &unwritable);
        let mut written = rewrite(save, scanned, &answers, stage)?;
        let texts = texts(save, scanned, &answers, &mut written.refused)?;
        let before = unwritable.len();
        unwritable.extend(written.refused);
        if unwritable.len() > before {
            stage.clear()?;
            continue;
        }
        let language = resource_pack(save, files, texts, stage, locales, &mut written.dropped)?;
        return Ok(Done {
            changed: written.changed.into_iter().chain(language).collect(),
            translated: scanned.plan.used(&translated, &refused),
            refused,
            dropped: written.dropped,
        });
    }
}

struct Written {
    changed: Vec<String>,
    refused: Vec<Unit>,
    dropped: BTreeSet<String>,
}

/// Write every file with translated text into `stage`.
fn rewrite(save: &Save, scanned: &Scanned, answers: &Answers, stage: &Stage) -> Result<Written> {
    // A zipped data pack is one file with many documents. The world's resource
    // pack has more to be put into it.
    let own = scan::resources(save);
    let mut files: BTreeMap<usize, Vec<&Touched>> = BTreeMap::new();
    for touched in &scanned.touched {
        if own == Some(touched.document.file) {
            continue;
        }
        files
            .entry(touched.document.file)
            .or_default()
            .push(touched);
    }
    let files: Vec<(usize, Vec<&Touched>)> = files.into_iter().collect();
    let refused = Mutex::new(Vec::new());
    let dropped = Mutex::new(BTreeSet::new());
    let changed: Vec<Vec<String>> = files
        .par_iter()
        .map_init(
            || save.reader(),
            |reader, (index, touched)| {
                let path = &save.files[*index].path;
                let bytes = reader
                    .read(*index)
                    .map_err(|error| format!("world-changed: {path}: {error}"))?;
                let mut refuse = |found: Found| lock(&refused).extend(found.refused);
                let written = match (touched.as_slice(), touched[0].document.kind) {
                    (documents, _) if documents[0].document.member.is_some() => {
                        pack(save, path, bytes, documents, answers, &mut refuse)?.map(
                            |(bytes, names)| {
                                lock(&dropped).extend(names);
                                vec![(path.clone(), bytes)]
                            },
                        )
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
                    stage.store(&path, bytes)?;
                    changed.push(path);
                }
                Ok::<_, String>(changed)
            },
        )
        .collect::<Result<_>>()?;
    Ok(Written {
        changed: changed.into_iter().flatten().collect(),
        refused: std::mem::take(&mut *lock(&refused)),
        dropped: std::mem::take(&mut *lock(&dropped)),
    })
}

/// The files of the resource pack with text in them that changes, by name.
fn texts(
    save: &Save,
    scanned: &Scanned,
    answers: &Answers,
    refused: &mut Vec<Unit>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let own = scan::resources(save);
    let mut texts = BTreeMap::new();
    for touched in &scanned.touched {
        let Some((index, name)) = &touched.document.member else {
            continue;
        };
        let members = &scanned.resources.texts;
        let member = members.iter().find(|member| member.index == *index);
        let Some(member) = member.filter(|_| own == Some(touched.document.file)) else {
            continue;
        };
        let mut refuse = |found: Found| refused.extend(found.refused);
        let new = document(save, name, &member.bytes, touched, answers, &mut refuse)?;
        texts.extend(new.map(|new| (name.clone(), new)));
    }
    Ok(texts)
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

/// A zipped data pack with its changed members in their places, and the
/// members it can't keep.
fn pack(
    save: &Save,
    path: &str,
    bytes: Vec<u8>,
    documents: &[&Touched],
    answers: &Answers,
    refuse: &mut dyn FnMut(Found),
) -> Result<Option<(Vec<u8>, Vec<String>)>> {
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
    let (bytes, dropped) = with_members(archive, members).map_err(unreadable)?;
    let dropped = dropped.iter().map(|name| archive::member_path(path, name));
    Ok(Some((bytes, dropped.collect())))
}

/// `pack` with `new` in place of its members of those names or after them all,
/// and the names of the members it can't keep.
fn with_members(
    mut pack: scan::Packed,
    mut new: BTreeMap<String, Vec<u8>>,
) -> io::Result<(Vec<u8>, Vec<String>)> {
    let mut dropped = Vec::new();
    let mut writer = if (0..pack.len()).all(|index| pack.by_index_raw(index).is_ok()) {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        dropped = copy_members(&mut pack, &mut writer, &mut |_, name| {
            (name.to_owned(), new.remove(name).map(Content::Bytes))
        })?;
        writer
    } else {
        // The game does without a damaged member, but nothing can copy one. So
        // all of them stay where they are, and what is new goes behind them.
        let bytes = pack.into_inner().into_inner().to_vec();
        let mut writer = ZipWriter::new_append(Cursor::new(bytes))?;
        for name in new.keys() {
            match writer.hide_file(name) {
                Ok(()) | Err(ZipError::FileNotFound) => {}
                Err(error) => return Err(error.into()),
            }
        }
        writer
    };
    for (name, bytes) in new {
        writer.start_file(&name, options_for(&name))?;
        writer.write_all(&bytes)?;
    }
    Ok((writer.finish()?.into_inner(), dropped))
}

enum Content {
    Bytes(Vec<u8>),
    File(PathBuf),
    /// A file of the save, by its index.
    Same(usize),
}

impl Content {
    fn size(&self, save: Option<&Save>) -> io::Result<u64> {
        Ok(match self {
            Content::Bytes(bytes) => bytes.len() as u64,
            Content::File(path) => fs::metadata(path)?.len(),
            Content::Same(index) => save.map_or(0, |save| save.files[*index].size),
        })
    }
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

/// What becomes of a member, by its number and its name: the name it gets,
/// and its new content.
type Change<'c> = dyn FnMut(usize, &str) -> (String, Option<Content>) + 'c;

/// Every member of `archive` as `change` has it, and the names of those no
/// copy should have: a zip can name a file anywhere on the disk. What is too
/// damaged to copy is an error, or one of those when it is not `needed`.
fn members<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    needed: bool,
    change: &mut Change<'_>,
) -> io::Result<(Vec<Member>, Vec<String>)> {
    let mut members = Vec::with_capacity(archive.len());
    let mut dropped = Vec::new();
    for index in 0..archive.len() {
        let damaged = !needed
            && matches!(
                archive.by_index_raw(index),
                Err(ZipError::InvalidArchive(_))
            );
        if damaged {
            let name = archive.file_names_raw().nth(index).unwrap_or_default();
            dropped.push(String::from_utf8_lossy(name).into_owned());
            continue;
        }
        let member = archive.by_index_raw(index)?;
        let old = match member.name() {
            Ok(name) if archive::is_safe_name(&name) => name.into_owned(),
            _ => {
                dropped.push(String::from_utf8_lossy(member.name_raw()).into_owned());
                continue;
            }
        };
        let (name, content) = change(index, &old);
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
    Ok((members, dropped))
}

/// Copy a zip, its members' bytes, times and order kept but for what
/// `change` changes. The answer is what has no place in the copy.
fn copy_members<R: Read + Seek, W: Write + Seek>(
    archive: &mut zip::ZipArchive<R>,
    writer: &mut ZipWriter<W>,
    change: &mut Change<'_>,
) -> io::Result<Vec<String>> {
    let (members, dropped) = members(archive, false, change)?;
    for member in members {
        match member {
            Member::Kept(index, name) => keep(archive, writer, index, name)?,
            Member::Fresh(fresh) => fresh.write(writer, None)?,
        }
    }
    Ok(dropped)
}

/// The zip that was chosen, with `inner` in place of the save's own in it. The
/// answer is what of it has no place in the copy.
fn wrap(save: &Save, inner: Content, out: impl Write + Seek) -> io::Result<Vec<String>> {
    let Some((outer, member)) = save.outer() else {
        return Ok(Vec::new());
    };
    let mut inner = Some(inner);
    let mut writer = ZipWriter::new(out);
    let dropped = copy_members(&mut outer.open()?, &mut writer, &mut |index, name| {
        let content = inner.take_if(|_| index == member);
        (name.to_owned(), content)
    })?;
    writer.finish()?.flush()?;
    Ok(dropped)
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
        reader: Option<&mut Reader<'_>>,
    ) -> io::Result<()> {
        let size = self
            .content
            .size(reader.as_ref().map(|reader| reader.save()))?;
        let options = self.options.large_file(size >= u64::from(u32::MAX));
        writer.start_file(&self.name, options)?;
        match (self.content, reader) {
            (Content::Bytes(bytes), _) => writer.write_all(&bytes),
            (Content::File(path), _) => io::copy(&mut File::open(path)?, writer).map(drop),
            (Content::Same(index), Some(reader)) => reader.copy(index, writer),
            (Content::Same(_), None) => Err(io::Error::other("a file of no save")),
        }
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", self.name)))
    }
}

/// The world's resource pack with the target language's files in it, next to
/// everything it had, and `texts` in place of its own. The answer is its path
/// in the save.
fn resource_pack(
    save: &Save,
    files: &[FileOutput],
    texts: BTreeMap<String, Vec<u8>>,
    stage: &Stage,
    (source, target): (&str, &str),
    dropped: &mut BTreeSet<String>,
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
    let letters = letters(files);
    if outputs.is_empty() && texts.is_empty() && letters.is_empty() {
        return Ok(None);
    }
    let bytes = save.reader().read(index).map_err(unreadable)?;
    // The game goes on without a pack it can't open.
    let Ok(mut pack) = scan::open_pack(bytes) else {
        return Ok(None);
    };
    let mut contents = texts;
    let fonts: Vec<(usize, String)> = (0..pack.len())
        .filter_map(|index| {
            let name = pack.name_for_index(index)?.ok()?;
            is_own_font(&name).then(|| (index, name.into_owned()))
        })
        .collect();
    // A font or a language file nobody can read is one the game does without.
    for (index, name) in fonts {
        let font = scan::read_member(&mut pack, index).ok();
        let font = font.and_then(|font| String::from_utf8(font).ok());
        let new = font.and_then(|font| with_letters(&font, &letters, save.version));
        contents.extend(new.map(|new| (name, new.into_bytes())));
    }
    for (file, member) in outputs {
        let mut text = |name: &str| {
            let index = pack.index_for_name(name)?;
            let bytes = scan::read_member(&mut pack, index).ok()?;
            Some(crate::text::decode(&bytes))
        };
        let original = text(member).ok_or_else(|| format!("world-changed: {member}"))?;
        let name = crate::output::replace_locale_in_path(member, source, target, true);
        let existing = text(&name);
        let written = if name.ends_with(".json") {
            // Only what is translated: a line in the source language would
            // cover the game's own in the target's.
            let lines = existing.and_then(|text| json::load_json_content(&text).ok());
            let mut lines = lines.unwrap_or_default();
            let translated = file.full.iter();
            lines.extend(translated.map(|(key, text)| (key.clone(), text.as_str().into())));
            json::to_pretty(&lines.into(), 4)
        } else {
            crate::output::language_file(&name, &original, existing.as_deref(), &file.full)
                .ok_or_else(|| format!("{member}: not a language file"))?
        };
        contents.insert(name, written.into_bytes());
    }
    if contents.is_empty() {
        return Ok(None);
    }
    let (bytes, names) = with_members(pack, contents).map_err(unreadable)?;
    dropped.extend(names.iter().map(|name| archive::member_path(path, name)));
    stage.store(path, bytes)?;
    Ok(Some(path.clone()))
}

/// The letters of everything that is translated.
fn letters(files: &[FileOutput]) -> HashSet<char> {
    let new = files.iter().flat_map(|file| {
        let new = file.full.iter();
        new.filter(|(key, text)| file.source.get(*key) != Some(text))
    });
    let letters = new.flat_map(|(_, text)| text.chars());
    letters.filter(|c| c.is_alphanumeric()).collect()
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
                let target = create_parent(stage, &file.path)?;
                let mut out = File::create(&target).map_err(failed(&target))?;
                reader
                    .copy(index, &mut out)
                    .map_err(|error| format!("world-changed: {}: {error}", file.path))
            },
        )
        .collect()
}

/// The copy as a zip: the save's own members with the changed ones in place,
/// or the world folder packed. The world in it is the folder `folder`.
fn archive_copy(
    save: &Save,
    stage: &Stage,
    changed: &HashSet<String>,
    folder: &str,
    out: impl Write + Seek,
) -> io::Result<()> {
    let mut archive = None;
    let mut written = HashSet::new();
    let mut all = Vec::new();
    let prefix = match save.zip() {
        Some((zip, prefix)) => {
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
            (all, _) = members(archive.insert(zip.open()?), true, &mut |_, name| {
                let Some(inside) = name.strip_prefix(prefix) else {
                    return (name.to_owned(), None);
                };
                let content = changed.contains(inside).then(|| {
                    written.insert(inside.to_owned());
                    stage.content(inside)
                });
                (format!("{new}{inside}"), content)
            })?;
            new
        }
        None => format!("{folder}/"),
    };
    let mut writer = ZipWriter::new(out);
    if save.zip().is_none() {
        for folder in save.directories() {
            let name = format!("{prefix}{}/", folder.to_string_lossy().replace('\\', "/"));
            writer.add_directory(name, SimpleFileOptions::default())?;
        }
        all.extend(save.files.iter().enumerate().map(|(index, file)| {
            let content = if changed.contains(&file.path) {
                written.insert(file.path.clone());
                stage.content(&file.path)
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
            content: stage.content(path),
            options: options_for(path),
        })
    }));

    // Compressed on every core, a few files at a time, and written in order;
    // what is too large to hold goes in as it is read.
    let mut reader = save.reader();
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
                    Member::Fresh(fresh) if fresh.content.size(Some(save))? > LARGE => {
                        Ok(Packed::Large(fresh))
                    }
                    Member::Fresh(fresh) => {
                        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
                        fresh.write(&mut zip, Some(reader))?;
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
                (Packed::Large(fresh), _) => fresh.write(&mut writer, Some(&mut reader))?,
                (Packed::Zipped(bytes), _) => {
                    let mut one = zip::ZipArchive::new(Cursor::new(bytes))?;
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
    Large(Fresh),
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
