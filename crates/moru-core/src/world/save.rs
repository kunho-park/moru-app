//! A Java save as it was chosen: a world folder, or the zip a map is shared
//! as, with the save in a folder of it or in a zip of its own. Reading it
//! never writes into it, and nothing is taken from files that change
//! meanwhile. What only a disk has is in [`disk`].
//! https://minecraft.wiki/w/Java_Edition_level_format

use std::{
    io::{self, Cursor, Read, Seek, Write},
    path::Path,
    sync::Arc,
};

use flate2::read::MultiGzDecoder;

use super::{
    nbt::Tag,
    region,
    scan::{self, RESOURCES},
};
use crate::archive::is_safe_name;

#[cfg(feature = "native")]
pub(super) mod disk;

const LEVEL: &str = "level.dat";
const MAX_ENTRIES: usize = 200_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;
/// One file of a save in memory; a region file at its largest is far below.
pub(super) const MAX_FILE: u64 = if cfg!(test) {
    4 * 1024 * 1024
} else {
    2 * 1024 * 1024 * 1024
};
/// Memory set aside for a file before any of it is there: a zip can claim any
/// size. A larger file gets what so many times its packed bytes may be.
const MAX_RESERVED: u64 = 16 * 1024 * 1024;
const RESERVED_RATIO: u64 = 4;
/// A member this large that unpacks to more than so many times its size was
/// made to fill a disk. Region files with nothing but padding stay below.
const LARGE: u64 = 64 * 1024 * 1024;
const MAX_RATIO: u64 = 400;
/// Zips in a zip that may hold the save, and folders above it in one.
const MAX_INNER: usize = 4;
const MAX_ABOVE: usize = 5;

const CHANGED: &str =
    "world-changed: The save changed while it was read. Close Minecraft and try again.";
const NOT_A_SAVE: &str =
    "world-invalid: This is not a Minecraft Java world: its level.dat can't be read.";
const BEDROCK: &str =
    "world-bedrock: This is a Bedrock world. moru translates Java Edition worlds.";
const TOO_LARGE: &str = "world-limit: A world can have at most 200,000 files and 64 GiB.";

type Result<T, E = String> = std::result::Result<T, E>;

/// One file, by its path inside the save.
#[derive(Debug)]
pub(super) struct SaveFile {
    pub path: String,
    pub size: u64,
    /// Its size in the zip.
    packed: u64,
    from: usize,
}

/// Where the bytes of a zip are: in a file, in memory, or wherever a caller
/// can read them from, such as the file a browser was given.
pub trait Storage: Send + Sync {
    /// A reader of its own for each thread.
    fn open(&self) -> io::Result<Box<dyn Stream>>;

    /// Put the `size` bytes of a zip that is in this one where this one is.
    fn keep(&self, inner: &mut dyn Read, size: u64) -> io::Result<Arc<dyn Storage>> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(usize::try_from(size).map_err(io::Error::other)?)?;
        inner.read_to_end(&mut bytes)?;
        Ok(Arc::new(Held::from(bytes)))
    }

    /// Whether the bytes are still the ones that were chosen.
    fn unchanged(&self) -> bool {
        true
    }
}

/// What a zip is read from.
pub trait Stream: Read + Seek + Send {}

impl<T: Read + Seek + Send> Stream for T {}

impl Storage for Arc<[u8]> {
    fn open(&self) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(Cursor::new(self.clone())))
    }
}

/// Bytes in memory, once for all their readers.
#[derive(Clone)]
pub(super) struct Held(Arc<Vec<u8>>);

impl From<Vec<u8>> for Held {
    fn from(bytes: Vec<u8>) -> Self {
        Held(Arc::new(bytes))
    }
}

impl From<Held> for Vec<u8> {
    fn from(held: Held) -> Self {
        Arc::unwrap_or_clone(held.0)
    }
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Storage for Held {
    fn open(&self) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(Cursor::new(self.clone())))
    }
}

pub(super) type Archive = zip::ZipArchive<Box<dyn Stream>>;

impl dyn Storage + '_ {
    pub(super) fn archive(&self) -> io::Result<Archive> {
        Ok(zip::ZipArchive::new(self.open()?)?)
    }
}

/// The zip with a save in it.
#[derive(Clone)]
struct Zipped {
    zip: Arc<dyn Storage>,
    /// The folder the save lies in, with its slash; empty at the top.
    prefix: String,
    /// The zip that was chosen, when the save's own is in it.
    outer: Option<Outer>,
}

#[derive(Clone)]
struct Outer {
    zip: Arc<dyn Storage>,
    /// The number and the name of the save's own zip in it.
    member: usize,
    name: String,
}

enum Origin {
    #[cfg(feature = "native")]
    Folder(disk::Folder),
    Zip(Zipped),
}

/// A resource pack a person chose for the save.
struct Chosen {
    name: String,
    zip: Held,
    /// Which of `files` it is.
    at: usize,
    /// The save's own, which it stands in for.
    own: Option<SaveFile>,
}

pub(super) struct Save {
    origin: Origin,
    chosen: Option<Chosen>,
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

/// The way back to a save someone looks into now and then. A world folder is
/// let go of in between: Minecraft can't open one that is held, and neither
/// can anyone here.
pub(super) struct Resting(Left);

enum Left {
    #[cfg(feature = "native")]
    Folder(disk::Left),
    Zip(Zipped),
}

impl Resting {
    pub fn new(save: Save) -> Self {
        Resting(match save.origin {
            #[cfg(feature = "native")]
            Origin::Folder(folder) => Left::Folder(folder.leave()),
            Origin::Zip(zipped) => Left::Zip(zipped),
        })
    }

    /// The save, as long as it is still what it was.
    pub fn open(&self) -> Result<Save> {
        match &self.0 {
            #[cfg(feature = "native")]
            Left::Folder(folder) => folder.open(),
            Left::Zip(zipped) => {
                let save = Save::open_zip(zipped.clone(), Path::new(""))?;
                save.verify()?;
                Ok(save)
            }
        }
    }
}

impl Zipped {
    /// The save's folder name, or that of the zip at `path` when it has no
    /// folder.
    fn name(&self, path: &Path) -> String {
        match self.prefix.trim_end_matches('/').rsplit('/').next() {
            Some(folder) if !folder.is_empty() => folder.to_owned(),
            _ => self
                .outer
                .as_ref()
                .map_or(path, |outer| Path::new(&outer.name))
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        }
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

fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

/// `None` when the zip is none, or holds no save.
fn locate_zipped(zip: Arc<dyn Storage>) -> Result<Option<Zipped>> {
    let Ok(mut archive) = zip.archive() else {
        return Ok(None);
    };
    if let Some(prefix) = locate_among(&archive)? {
        return Ok(Some(Zipped {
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
        let Ok(unpacked) = unpack(&*zip, &mut archive, member) else {
            continue;
        };
        let Ok(own) = unpacked.archive() else {
            continue;
        };
        if let Some(prefix) = locate_among(&own)? {
            found.push(Zipped {
                zip: unpacked,
                prefix,
                outer: Some(Outer {
                    zip: zip.clone(),
                    member,
                    name,
                }),
            });
        }
    }
    if found.len() > 1 {
        return Err(several(
            found.iter().map(|zipped| zipped.name(Path::new(""))),
        ));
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
    outer: &dyn Storage,
    archive: &mut Archive,
    member: usize,
) -> io::Result<Arc<dyn Storage>> {
    let member = archive.by_index(member)?;
    let size = member.size();
    if size > MAX_BYTES || absurd(size, member.compressed_size()) {
        return Err(io::Error::other("the zip in it is too large"));
    }
    let mut source = member.take(size + 1);
    let unpacked = outer.keep(&mut source, size)?;
    match source.limit() {
        1 => Ok(unpacked),
        _ => Err(io::Error::other("the zip in it is damaged")),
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
    /// The save in a zip that is no file.
    pub fn from_zip(zip: Arc<dyn Storage>) -> Result<Self> {
        let zipped = locate_zipped(zip)?.ok_or(NOT_A_SAVE)?;
        Self::open_zip(zipped, Path::new(""))
    }

    /// `path` is what the chosen zip is called.
    fn open_zip(zipped: Zipped, path: &Path) -> Result<Self> {
        let name = zipped.name(path);
        let unreadable = |error: io::Error| format!("world-invalid: {name}: {error}");
        let mut archive = zipped.zip.archive().map_err(unreadable)?;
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
            let Some(inside) = name.strip_prefix(zipped.prefix.as_str()) else {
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
                packed: member.compressed_size(),
                from,
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        // Of two members with one name the later is the file.
        files.dedup_by(|later, kept| {
            let same = later.path == kept.path;
            if same {
                (kept.size, kept.packed, kept.from) = (later.size, later.packed, later.from);
            }
            same
        });
        Self::with_level(Origin::Zip(zipped), files, name, unsafe_names)
    }

    fn with_level(
        origin: Origin,
        files: Vec<SaveFile>,
        name: String,
        unsafe_names: Vec<String>,
    ) -> Result<Self> {
        let mut save = Save {
            origin,
            chosen: None,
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

    /// Have the resource pack in `zip` where the game looks for the save's
    /// own, instead of that one.
    fn choose(&mut self, name: String, zip: Held) {
        let own = scan::resources(self).map(|at| self.files.remove(at));
        let path = scan::resources_path(self.version);
        let at = self.files.partition_point(|file| file.path.as_str() < path);
        let size = zip.0.len() as u64;
        let file = SaveFile {
            path: path.to_owned(),
            size,
            packed: size,
            from: 0,
        };
        self.files.insert(at, file);
        self.chosen = Some(Chosen { name, zip, at, own });
    }

    /// What the resource pack is called that was chosen for the save.
    pub fn chosen_pack(&self) -> Option<&str> {
        self.chosen.as_ref().map(|chosen| chosen.name.as_str())
    }

    /// The zips that were shared with the save, by their names: beside its
    /// folder, or in it where the game doesn't look. One can be the resource
    /// pack a player is to put into the game, unless they chose another.
    pub fn beside(&self) -> Vec<(String, Archive)> {
        if self.chosen.is_some() {
            return Vec::new();
        }
        let loose = |path: &str| is_zip(Path::new(path)) && !path.contains('/');
        let inside = self.files.iter().enumerate();
        let inside = inside.filter(|(_, file)| loose(&file.path) && file.path != RESOURCES[0]);
        let mut reader = self.reader();
        let mut found: Vec<(String, Archive)> = inside
            .take(MAX_INNER)
            .filter_map(|(index, file)| {
                let zip = Held::from(reader.read(index).ok()?);
                Some((file.path.clone(), (&zip as &dyn Storage).archive().ok()?))
            })
            .collect();
        let (shared, own, folder) = match &self.origin {
            #[cfg(feature = "native")]
            Origin::Folder(_) => return found,
            Origin::Zip(Zipped { zip, prefix, outer }) => match outer {
                Some(outer) => (&outer.zip, Some(outer.member), None),
                None if prefix.is_empty() => return found,
                None => (zip, None, Some(prefix.as_str())),
            },
        };
        let Ok(mut archive) = shared.archive() else {
            return found;
        };
        let names = (0..archive.len()).filter(|member| Some(*member) != own);
        let names = names.filter_map(|member| {
            let name = archive.name_for_index(member)?.ok()?;
            let own = folder.is_some_and(|folder| name.starts_with(folder));
            let pack = !own && is_zip(Path::new(&*name)) && is_safe_name(&name);
            pack.then(|| (member, name.into_owned()))
        });
        let names: Vec<(usize, String)> = names.take(MAX_INNER).collect();
        found.extend(names.into_iter().filter_map(|(member, name)| {
            let zip = unpack(&**shared, &mut archive, member).ok()?;
            Some((name, zip.archive().ok()?))
        }));
        found
    }

    pub fn reader(&self) -> Reader<'_> {
        Reader {
            save: self,
            archive: None,
        }
    }

    /// Whether every file is still the one that was listed.
    pub fn verify(&self) -> Result<()> {
        let unchanged = match &self.origin {
            #[cfg(feature = "native")]
            Origin::Folder(folder) => folder.unchanged(),
            Origin::Zip(Zipped { zip, outer, .. }) => {
                outer.as_ref().map_or(zip, |outer| &outer.zip).unchanged()
            }
        };
        match unchanged {
            true => Ok(()),
            false => Err(CHANGED.into()),
        }
    }

    /// The zip with the save and the folder in it that is the save.
    pub fn zip(&self) -> Option<(&dyn Storage, &str)> {
        match &self.origin {
            #[cfg(feature = "native")]
            Origin::Folder(_) => None,
            Origin::Zip(Zipped { zip, prefix, .. }) => Some((&**zip, prefix)),
        }
    }

    /// How much of its zip its files take.
    pub fn packed(&self) -> u64 {
        let sizes = self.files.iter().map(|file| file.packed);
        sizes.fold(0, u64::saturating_add)
    }

    /// The folders of a save that has any, for an exact copy.
    pub fn directories(&self) -> Vec<&Path> {
        match &self.origin {
            #[cfg(feature = "native")]
            Origin::Folder(folder) => folder.directories().collect(),
            Origin::Zip(_) => Vec::new(),
        }
    }

    /// The zip around the save's own, and which of its members that is.
    pub fn outer(&self) -> Option<(&dyn Storage, usize)> {
        match &self.origin {
            #[cfg(feature = "native")]
            Origin::Folder(_) => None,
            Origin::Zip(Zipped { outer, .. }) => {
                let outer = outer.as_ref()?;
                Some((&*outer.zip, outer.member))
            }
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
        match self.chosen(index) {
            Some(chosen) => Ok(chosen.zip.0.to_vec()),
            None => self.read_file(&self.save.files[index]),
        }
    }

    /// The bytes of a resource pack, which can be large.
    pub fn pack(&mut self, index: usize) -> io::Result<Held> {
        match self.chosen(index) {
            Some(chosen) => Ok(chosen.zip.clone()),
            None => self.read(index).map(Held::from),
        }
    }

    /// Those of the save's own, where another was chosen instead.
    pub fn own_pack(&mut self) -> Option<io::Result<Held>> {
        let own = self.save.chosen.as_ref()?.own.as_ref()?;
        Some(self.read_file(own).map(Held::from))
    }

    fn chosen(&self, index: usize) -> Option<&'s Chosen> {
        self.save
            .chosen
            .as_ref()
            .filter(|chosen| chosen.at == index)
    }

    fn read_file(&mut self, file: &SaveFile) -> io::Result<Vec<u8>> {
        let SaveFile { size, packed, .. } = *file;
        if size > MAX_FILE {
            return Err(io::Error::other("the file is too large"));
        }
        let reserved = MAX_RESERVED.max(packed.saturating_mul(RESERVED_RATIO));
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size.min(reserved) as usize)?;
        self.copy_file(file, &mut bytes)?;
        Ok(bytes)
    }

    /// A file's bytes to `out`, exactly as many as it was listed with.
    pub fn copy(&mut self, index: usize, out: &mut impl Write) -> io::Result<()> {
        match self.chosen(index) {
            Some(chosen) => out.write_all(chosen.zip.as_ref()),
            None => self.copy_file(&self.save.files[index], out),
        }
    }

    fn copy_file(&mut self, file: &SaveFile, out: &mut impl Write) -> io::Result<()> {
        let written = match &self.save.origin {
            #[cfg(feature = "native")]
            Origin::Folder(folder) => folder.copy(file, out)?,
            Origin::Zip(Zipped { zip, .. }) => {
                let archive = match &mut self.archive {
                    Some(archive) => archive,
                    none => none.insert(zip.archive()?),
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
