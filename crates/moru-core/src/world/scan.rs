//! Reading every file of a save that can hold text, on all cores, chunk by
//! chunk. What each file is follows from its path, before and after Java
//! 26.1 moved everything.
//! https://minecraft.wiki/w/Java_Edition_level_format

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{self, Cursor, Seek};
use std::sync::LazyLock;

use regex::{Regex, bytes};
use serde::Serialize;

use super::document::{Edits, Text};
use super::graph::{Graph, line};
use super::look::sketch::{Ask, Sketches};
use super::nbt::Tag;
use super::patch::mark;
use super::pictures::Framings;
use super::place::{Started, Step};
use super::plan::{FoundIn, Left, Plan, Reason, Settings, SiteRef, Source};
use super::region::{self, Slot, Unread};
use super::resources::{Resources, is_other_line};
use super::save::{Held, Reader, Save, SaveFile};
use super::scenes;
use super::scores::Sidebar;
use super::sentence::visible;
use super::slots::Slots;
use super::text::{Answers, Class, slug};
use super::typed;
use super::visit::{Around, Found, Lane, Role, SiteId, Visitor};
use crate::handlers::Handler;
use crate::parallel::*;
use crate::parsers::Entries;
use crate::progress::{ControlledScanError, CopyStep, Observer, ScanError, ScanPhase, Tally};
use crate::scene::Scene;
use crate::structured::datapack::command::{self, SourceMap};
use crate::structured::datapack::component;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::structure;
use crate::structured::datapack::value;

/// The world's own resource pack, before and since Java 26.1.
pub(super) const RESOURCES: [&str; 2] = ["resources.zip", "resourcepacks/resources.zip"];
const MOVED_RESOURCES: i32 = 4786;

/// How a file is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Level,
    Region {
        at: (i64, i64),
    },
    Scoreboard,
    Storage,
    BossBars,
    Map,
    Player,
    Structure,
    Function,
    /// Which functions run at once by one name.
    FunctionTag,
    Advancement,
    Loot,
    Predicate,
    Dialog,
    /// Data whose text is this field.
    Described(&'static str),
    /// How chat shows what somebody says.
    ChatType,
    /// Dimensions, biomes, and what is done to structures.
    Generation,
    /// JSON with items in it: recipes, trades, spawners.
    Items,
    /// Of the world's resource pack: what it says of itself, and the texts
    /// the game keeps in files.
    PackMeta,
    Ending,
    Splashes,
    Credits,
    Sounds,
}

/// A file to read: what it is, and the name its rows are listed under.
#[derive(Clone, Debug)]
pub(super) struct Document {
    /// Index into the save's files.
    pub file: usize,
    /// The member's name, for a zipped data pack, and its index there.
    pub member: Option<(usize, String)>,
    pub kind: Kind,
    pub area: String,
}

impl Document {
    pub fn id(&self) -> SiteId {
        SiteId {
            file: self.file,
            member: self.member.as_ref().map_or(0, |(index, _)| *index),
            ..SiteId::default()
        }
    }
}

/// A document with text or names in it.
pub(super) struct Touched {
    pub document: Document,
    /// The chunks that have some, for a region file.
    pub chunks: Vec<usize>,
}

/// Chunks and files moru can't read, and copies as they are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Unreadable {
    /// Chunks by compression, for schemes only a mod or a server knows.
    pub compressions: BTreeMap<u8, usize>,
    pub damaged_chunks: usize,
    pub files: Vec<String>,
}

impl Unreadable {
    pub fn chunks(&self) -> usize {
        self.damaged_chunks + self.compressions.values().sum::<usize>()
    }

    fn add(&mut self, other: Unreadable) {
        for (compression, count) in other.compressions {
            *self.compressions.entry(compression).or_default() += count;
        }
        self.damaged_chunks += other.damaged_chunks;
        self.files.extend(other.files);
    }
}

/// What is asked of a scan besides the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Rows,
    Scenes,
    /// The first places of each row.
    Places,
}

pub(super) struct Scanned {
    pub plan: Plan,
    pub resources: Resources,
    /// Empty unless they were asked for.
    pub scenes: Vec<Scene>,
    /// The first places of each row, when they were asked for.
    pub places: Vec<Vec<SiteId>>,
    /// Of its functions, commands and signs, which stay the same however long
    /// someone plays.
    pub marks: BTreeSet<u128>,
    pub touched: Vec<Touched>,
    pub unreadable: Unreadable,
    pub regions: usize,
    pub chunks: usize,
    pub documents: usize,
}

/// The dimension a region file belongs to, as its rows are listed.
pub(super) fn dimension(path: &str) -> Option<(String, (i64, i64))> {
    let (folder, name) = path.rsplit_once('/')?;
    let at = region::region_at(name)?;
    let (parent, kind) = folder.rsplit_once('/').unwrap_or(("", folder));
    if !matches!(kind, "region" | "entities") {
        return None;
    }
    let area = match parent {
        "" => "overworld".to_owned(),
        "DIM-1" => "the_nether".to_owned(),
        "DIM1" => "the_end".to_owned(),
        _ => {
            if let Some(custom) = parent.strip_prefix("dimensions/") {
                custom
                    .strip_prefix("minecraft/")
                    .map_or_else(|| custom.replace('/', "_"), str::to_owned)
            } else if parent
                .strip_prefix("DIM")
                .is_some_and(|n| n.parse::<i64>().is_ok())
            {
                parent.to_lowercase()
            } else {
                return None;
            }
        }
    };
    Some((area, at))
}

/// Java 1.21, whose data packs have `function` where there was `functions`,
/// and so for every folder. The game doesn't look into the old ones.
const NEW_FOLDERS: i32 = 3953;
/// Java 1.21.6, which doesn't load a file that isn't JSON to the letter.
const STRICT_JSON: i32 = 4435;

/// What a data pack's file is, by its registry.
fn registry(directory: &str, extension: &str) -> Option<Kind> {
    Some(match (directory, extension) {
        ("function" | "functions", "mcfunction") => Kind::Function,
        ("structure" | "structures", "nbt") => Kind::Structure,
        (_, extension) if extension != "json" => return None,
        ("tags", _) => Kind::FunctionTag,
        ("advancement" | "advancements", _) => Kind::Advancement,
        ("loot_table" | "loot_tables" | "item_modifier" | "item_modifiers", _) => Kind::Loot,
        (
            "predicate"
            | "predicates"
            | "context_int_provider"
            | "context_float_provider"
            | "slot_source",
            _,
        ) => Kind::Predicate,
        ("dialog", _) => Kind::Dialog,
        ("enchantment" | "jukebox_song" | "instrument" | "trim_material" | "trim_pattern", _) => {
            Kind::Described("description")
        }
        ("painting_variant", _) => Kind::Described("title"),
        ("chat_type", _) => Kind::ChatType,
        ("dimension_type" | "timeline" | "worldgen", _) => Kind::Generation,
        ("recipe" | "recipes" | "villager_trade" | "trial_spawner", _) => Kind::Items,
        _ => return None,
    })
}

/// A file of the data pack `pack`: `data/<namespace>/<registry>/<path>`,
/// maybe in an overlay's folder.
fn pack_file(pack: &str, inside: &str, version: i32) -> Option<(Kind, String)> {
    let inside = match inside.strip_prefix("data/") {
        Some(rest) => rest,
        None => &inside[inside.find("/data/")? + "/data/".len()..],
    };
    let mut parts = inside.splitn(3, '/');
    let (namespace, directory, path) = (parts.next()?, parts.next()?, parts.next()?);
    if directory == "tags" && !path.starts_with("function") {
        return None;
    }
    let old = match directory {
        "tags" => path.starts_with("functions/"),
        _ => directory.ends_with('s'),
    };
    if old && version >= NEW_FOLDERS {
        return None;
    }
    let (_, extension) = path.rsplit('/').next()?.rsplit_once('.')?;
    let kind = registry(directory, extension)?;
    Some((kind, format!("{}/{namespace}", slug(pack))))
}

/// What a data pack's file is called in commands: `quest:talk/intro` for
/// `data/quest/function/talk/intro.mcfunction`.
fn resource_id(path: &str) -> String {
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    let inside = match stem.rfind("/data/") {
        Some(at) => &stem[at + "/data/".len()..],
        None => stem.strip_prefix("data/").unwrap_or(stem),
    };
    let mut parts = inside.splitn(3, '/');
    let (Some(first), Some(second), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    // Java 1.12 had the registry first in the world's own folder.
    let namespace = match first {
        "functions" | "advancements" | "loot_tables" if stem.starts_with("data/") => second,
        _ => first,
    };
    let name = match second {
        "tags" => name.split_once('/').map_or(name, |(_, name)| name),
        _ => name,
    };
    format!("{namespace}:{name}")
}

/// What the file at `path` holds; `None` for one without text the game reads.
fn kind_of(path: &str, version: i32) -> Option<(Kind, String)> {
    if let Some((area, at)) = dimension(path) {
        return Some((Kind::Region { at }, area));
    }
    let plain = |kind| Some((kind, "world".to_owned()));
    match path {
        "level.dat" => return plain(Kind::Level),
        "data/scoreboard.dat" | "data/minecraft/scoreboard.dat" => {
            return plain(Kind::Scoreboard);
        }
        "data/minecraft/custom_boss_events.dat" => return plain(Kind::BossBars),
        _ => {}
    }
    let (folder, name) = path.rsplit_once('/')?;
    let (stem, extension) = name.rsplit_once('.')?;
    match (folder, extension) {
        ("data", "dat") if stem.starts_with("command_storage_") => return plain(Kind::Storage),
        ("data", "dat") if stem.starts_with("map_") => return plain(Kind::Map),
        ("data/minecraft/maps", "dat") if stem != "last_id" => return plain(Kind::Map),
        ("playerdata" | "players/data" | "players", "dat") => return plain(Kind::Player),
        (_, "nbt") if path.starts_with("structures/") => return plain(Kind::Structure),
        _ => {}
    }
    if name == "command_storage.dat" && folder.starts_with("data/") {
        return plain(Kind::Storage);
    }
    if let Some(rest) = path.strip_prefix("generated/") {
        let (_, rest) = rest.split_once('/')?;
        return (extension == "nbt" && rest.starts_with("structure"))
            .then_some((Kind::Structure, "world".to_owned()));
    }
    if let Some(rest) = path.strip_prefix("datapacks/") {
        let (pack, inside) = rest.split_once('/')?;
        return pack_file(pack, inside, version);
    }
    // Java 1.12 kept functions, advancements and loot tables in the world.
    let (directory, rest) = path.strip_prefix("data/")?.split_once('/')?;
    let (namespace, _) = rest.split_once('/')?;
    matches!(directory, "functions" | "advancements" | "loot_tables")
        .then(|| registry(directory, extension))
        .flatten()
        .map(|kind| (kind, format!("world/{namespace}")))
}

/// A function's or a file's name in its registry, as part of a key.
fn resource_key(path: &str) -> String {
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    let inside = match stem.rfind("/data/") {
        Some(at) => &stem[at + "/data/".len()..],
        None => stem.strip_prefix("data/").unwrap_or(stem),
    };
    slug(inside.splitn(3, '/').last().unwrap_or(inside))
}

fn namespaced(id: &str) -> String {
    let (tag, id) = match id.strip_prefix('#') {
        Some(id) => ("#", id),
        None => ("", id),
    };
    if id.contains(':') {
        format!("{tag}{id}")
    } else {
        format!("{tag}minecraft:{id}")
    }
}

/// The namespace of a command storage file, in its name or its folder.
fn storage_namespace(path: &str) -> String {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    match name.strip_prefix("command_storage_") {
        Some(rest) => rest.strip_suffix(".dat").unwrap_or(rest),
        None => folder.rsplit('/').next().unwrap_or(folder),
    }
    .to_owned()
}

fn storage_key(path: &str) -> String {
    slug(&storage_namespace(path))
}

/// One readable piece of a document: all of it, or one chunk.
pub(super) struct Piece<'d> {
    pub kind: Kind,
    /// Its path, for the keys of data pack files.
    pub path: &'d str,
    /// The version of the game the save is played in.
    pub version: i32,
    /// The document, and the chunk of it.
    pub id: SiteId,
    pub resources: &'d Resources,
    pub looks: Keeps,
}

/// What a visit keeps of how the places look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keeps {
    Nothing,
    /// [`Found::sketches`].
    Sketches,
    /// Only [`Found::asks`].
    Asks,
}

impl Keeps {
    fn of<O: Observer>() -> Self {
        match O::TRANSLATIONS {
            true => Keeps::Asks,
            false => Keeps::Nothing,
        }
    }

    fn sketches(self) -> Option<Sketches> {
        (self != Keeps::Nothing).then(Sketches::default)
    }
}

impl Piece<'_> {
    /// Look through `bytes`, putting in the translations `answers` has.
    pub fn visit(&self, bytes: &[u8], answers: Option<&Answers>) -> Result<(Found, Edits), String> {
        let (mut found, edits) = self.walk(bytes, answers)?;
        if self.looks == Keeps::Asks
            && let Some(sketches) = found.sketches.take()
        {
            found.asks = sketches.asks(self.id);
        }
        Ok((found, edits))
    }

    fn walk(&self, bytes: &[u8], answers: Option<&Answers>) -> Result<(Found, Edits), String> {
        let new = |version, lane, role| {
            let mut visitor = Visitor::new((answers, self.resources), version, lane, role);
            visitor.of_document(self.id);
            visitor.found.sketches = self.looks.sketches();
            visitor
        };
        match self.kind {
            Kind::Function => {
                let mut visitor = new(self.version, Lane::Functions, Role::Shown);
                let source = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
                let name = resource_key(self.path);
                visitor.of_function(&resource_id(self.path));
                command::lines(source, |number, text, map, whole| {
                    if text.starts_with('#') {
                        return Ok(());
                    }
                    visitor.at_key(&format!("{name}#{number}"));
                    if !whole {
                        visitor.unread(text);
                        return Ok(());
                    }
                    let number = u32::try_from(number).unwrap_or(u32::MAX);
                    visitor.function_line(number, Text { text, at: 0, map });
                    Ok(())
                })?;
                Ok(visitor.finish())
            }
            Kind::Ending | Kind::Splashes => {
                let mut visitor = new(self.version, Lane::Resources, Role::Shown);
                let source = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
                let name = resource_key(self.path);
                let mut at = 0;
                for (number, line) in (1..).zip(source.split_inclusive('\n')) {
                    visitor.at_key(&format!("{name}#{number}"));
                    let map = SourceMap::Direct(0);
                    visitor.file_line(Text {
                        text: line,
                        at,
                        map,
                    });
                    at += line.len();
                }
                Ok(visitor.finish())
            }
            // There are thousands of these, and hardly one with a text.
            Kind::Generation if !has_text(bytes) => Ok(<(Found, Edits)>::default()),
            Kind::PackMeta | Kind::Credits | Kind::Sounds => {
                self.json(bytes, new(self.version, Lane::Resources, Role::Shown))
            }
            Kind::FunctionTag
            | Kind::Advancement
            | Kind::Loot
            | Kind::Predicate
            | Kind::Dialog
            | Kind::Described(_)
            | Kind::ChatType
            | Kind::Generation
            | Kind::Items => self.json(bytes, new(self.version, Lane::Functions, Role::Shown)),
            _ => self.nbt(bytes, answers),
        }
    }

    fn json(&self, bytes: &[u8], mut visitor: Visitor<'_>) -> Result<(Found, Edits), String> {
        let source = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
        let input = source.strip_prefix('\u{feff}').unwrap_or(source);
        let document = Text {
            text: input,
            at: source.len() - input.len(),
            map: SourceMap::Direct(0),
        };
        visitor.at_key(&resource_key(self.path));
        let root = value::parse_json(document.text, document.at).ok();
        let lenient = || {
            let old = self.version < STRICT_JSON;
            old.then(|| value::parse_lenient(document.text, document.at).ok())?
        };
        let Some(root) = root.or_else(lenient) else {
            visitor.unread(source);
            return Ok(visitor.finish());
        };
        let root = document.value(root);
        let read = match self.kind {
            Kind::FunctionTag => (|| {
                let [values] = root.fields(["values"])?;
                values.map_or(Ok(()), |values| {
                    values.items(&mut |value| {
                        let [id] = value.fields(["id"])?;
                        if let Some(id) = id.unwrap_or(value).string()? {
                            visitor.start(Started::Function(namespaced(&id)), Some(0));
                        }
                        Ok(())
                    })
                })
            })(),
            Kind::Advancement => (|| {
                let [display, criteria, rewards] =
                    root.fields(["display", "criteria", "rewards"])?;
                if let Some(rewards) = rewards
                    && let [Some(function)] = rewards.fields(["function"])?
                    && let Some(id) = function.string()?
                {
                    visitor.start(Started::Function(namespaced(&id)), Some(0));
                }
                if let Some(display) = display {
                    let [title, description, icon] =
                        display.fields(["title", "description", "icon"])?;
                    visitor.advancement(root, title, description)?;
                    // No one sees what the icon's item is called.
                    if let Some(icon) = icon {
                        visitor.following(|visitor| visitor.predicate(icon))?;
                    }
                }
                if let Some(rewards) = rewards
                    && let [Some(loot)] = rewards.fields(["loot"])?
                {
                    visitor.loot(loot)?;
                }
                match criteria {
                    Some(criteria) => visitor.comparing(|visitor| visitor.predicate(criteria)),
                    None => Ok(()),
                }
            })(),
            Kind::PackMeta => root.fields(["pack"]).and_then(|[pack]| {
                let text = pack.map(|pack| pack.fields(["description"])).transpose()?;
                let text = text.and_then(|[text]| text);
                text.map_or(Ok(()), |text| {
                    visitor.described(text, Lane::Resources, "description")
                })
            }),
            Kind::Credits => visitor.credits(root),
            Kind::Loot => visitor.loot(root),
            Kind::Predicate => visitor.comparing(|visitor| visitor.predicate(root)),
            Kind::Dialog => visitor.dialog(root, Lane::Dialogs),
            Kind::ChatType => root.members(&mut |of, style| {
                let [text] = style.fields(["translation_key"])?;
                text.map_or(Ok(()), |text| {
                    visitor.looked_up(text, Lane::Descriptions, of)
                })
            }),
            Kind::Sounds => root.members(&mut |sound, about| {
                let [subtitle] = about.fields(["subtitle"])?;
                subtitle.map_or(Ok(()), |text| {
                    visitor.within(&slug(sound), |visitor| {
                        visitor.looked_up(text, Lane::Resources, "subtitle")
                    })
                })
            }),
            Kind::Generation => visitor.generation(root),
            Kind::Described(field) => root.fields([field, "author", "effects"]).and_then(|read| {
                let [text, author, effects] = read;
                text.map_or(Ok(()), |text| {
                    visitor.described(text, Lane::Descriptions, field)
                })?;
                author.map_or(Ok(()), |author| {
                    visitor.described(author, Lane::Descriptions, "author")
                })?;
                // What an enchantment asks of those it works on.
                effects.map_or(Ok(()), |effects| {
                    visitor.comparing(|visitor| visitor.predicate(effects))
                })
            }),
            _ => visitor.tree(root, Around::Other, None),
        };
        read.map_err(str::to_owned)?;
        Ok(visitor.finish())
    }

    fn nbt(&self, bytes: &[u8], answers: Option<&Answers>) -> Result<(Found, Edits), String> {
        let root = Tag::root(bytes)?;
        let version = [Some(root), root.get(b"Level"), root.get(b"Data")]
            .into_iter()
            .flatten()
            .find_map(|tag| tag.get(b"DataVersion").and_then(Tag::int))
            .unwrap_or(match self.kind {
                // Every chunk since 1.9 says its version.
                Kind::Region { .. } => 0,
                _ => self.version,
            });
        let (lane, role) = match self.kind {
            Kind::Player => (Lane::Commands, Role::Follows),
            Kind::Storage => (Lane::Storage, Role::Shown),
            _ => (Lane::Commands, Role::Shown),
        };
        let mut visitor = Visitor::new((answers, self.resources), version, lane, role);
        visitor.of_document(self.id);
        visitor.found.sketches = self.looks.sketches();
        visitor.commands_of(self.version);
        match self.kind {
            Kind::Region { .. } => {}
            Kind::Storage => visitor.at_key(&storage_key(self.path)),
            _ => visitor.at_key(&resource_key(self.path)),
        }
        let data = || root.get(b"data").unwrap_or(root);
        match self.kind {
            Kind::Region { .. } => visitor.chunk(root),
            Kind::Level => visitor.level(root.get(b"Data").unwrap_or(root)),
            Kind::Scoreboard => visitor.scoreboard_file(data()),
            Kind::Storage => {
                let contents = data();
                let contents = contents.get(b"contents").unwrap_or(contents);
                visitor.storage_file(&storage_namespace(self.path), contents)
            }
            Kind::BossBars => visitor.boss_bars(data()),
            Kind::Map => visitor.map(data()),
            Kind::Structure => visitor.template(root),
            _ => visitor.tree(root, Around::Entity, None),
        }
        .map_err(str::to_owned)?;
        Ok(visitor.finish())
    }
}

/// Whether a file on how a world is made has something to read in it.
fn has_text(bytes: &[u8]) -> bool {
    let source = String::from_utf8_lossy(bytes);
    let mut named = ["error_message", "append_static", "output_nbt"].iter();
    named.any(|name| source.contains(name))
}

type Unpacked<'b> = (Option<&'b [u8]>, Cow<'b, [u8]>);

/// The game has no limit of its own for these. A scoreboard keeps the scores
/// of every mob there ever was, near 100 MiB in a map of many.
const MAX_NBT: usize = 256 * 1024 * 1024;

/// A `.dat` or `.nbt` file's gzip header, when it has one, and its NBT.
pub(super) fn unpack(bytes: &[u8]) -> Result<Unpacked<'_>, String> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let (header, nbt) = structure::inflate(bytes, MAX_NBT)?;
        Ok((Some(header), Cow::Owned(nbt)))
    } else {
        Ok((None, Cow::Borrowed(bytes)))
    }
}

pub(super) fn is_nbt(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Level
            | Kind::Scoreboard
            | Kind::Storage
            | Kind::BossBars
            | Kind::Map
            | Kind::Player
            | Kind::Structure
    )
}

/// What one document gave.
#[derive(Default)]
struct Read {
    found: Vec<FoundIn>,
    /// Of the text play doesn't change: see [`Scanned::marks`].
    marks: BTreeSet<u128>,
    /// See [`Found::maps`] and [`Found::frames`].
    maps: BTreeSet<Option<i32>>,
    framings: Vec<Framings>,
    /// See [`Found::asks`], and the documents these are in.
    asks: Vec<Ask>,
    asking: Vec<Document>,
    touched: Vec<Touched>,
    unreadable: Unreadable,
    regions: usize,
    chunks: usize,
    documents: usize,
}

impl Read {
    fn add(&mut self, other: Read) {
        self.found.extend(other.found);
        self.marks.extend(other.marks);
        self.maps.extend(other.maps);
        self.framings.extend(other.framings);
        self.asks.extend(other.asks);
        self.asking.extend(other.asking);
        self.touched.extend(other.touched);
        self.unreadable.add(other.unreadable);
        self.regions += other.regions;
        self.chunks += other.chunks;
        self.documents += other.documents;
    }

    fn keep(&mut self, document: &Document, path: &str, mut found: Found, chunks: Vec<usize>) {
        self.maps.extend(&found.maps);
        if !found.frames.is_empty() {
            self.framings.push(Framings {
                all: std::mem::take(&mut found.frames),
                in_order: document.kind == Kind::Function,
            });
        }
        if !found.asks.is_empty() {
            self.asks.append(&mut found.asks);
            self.asking.push(document.clone());
        }
        if matches!(document.kind, Kind::Region { .. }) {
            let commands = found.commands.iter();
            let commands = commands.filter(|command| !command.says.is_empty());
            self.marks.extend(commands.map(|command| command.mark));
            let boards = found.sites.iter().filter(|site| {
                matches!(site.unit.class, Class::Sign(_)) && matches!(*site.trail, [Step::Thing(_)])
            });
            self.marks
                .extend(boards.map(|site| mark(b"sign", site.unit.plain().as_bytes())));
        }
        if found.changes() {
            self.touched.push(Touched {
                document: document.clone(),
                chunks,
            });
        }
        if !found.is_empty() {
            let in_pack = document.member.as_ref().map(|(_, member)| member.as_str());
            let own = in_pack.unwrap_or(path);
            let packed = matches!(
                document.kind,
                Kind::Function
                    | Kind::FunctionTag
                    | Kind::Advancement
                    | Kind::Loot
                    | Kind::Predicate
                    | Kind::Dialog
                    | Kind::Described(_)
                    | Kind::ChatType
                    | Kind::Generation
                    | Kind::Items
            );
            self.found.push(FoundIn {
                area: document.area.clone(),
                source: Source {
                    kind: document.kind,
                    id: if packed {
                        resource_id(own)
                    } else {
                        String::new()
                    },
                    path: match in_pack {
                        Some(member) => crate::archive::member_path(path, member),
                        None => path.to_owned(),
                    },
                },
                found,
            });
        }
    }
}

/// A member name of an opened zip, by index.
pub(super) type Packed = zip::ZipArchive<Cursor<Held>>;

pub(super) fn open_pack(bytes: Vec<u8>) -> io::Result<Packed> {
    Ok(zip::ZipArchive::new(Cursor::new(Held::from(bytes)))?)
}

/// A file to read.
struct Listed {
    /// Index into the save's files.
    file: usize,
    /// `None` for a zipped data pack, which holds many documents.
    kind: Option<(Kind, String)>,
    /// It is in a data pack the world has turned off.
    off: bool,
}

/// Every document of the save, in an order that stays the same.
fn documents(save: &Save) -> Vec<Listed> {
    save.files
        .iter()
        .enumerate()
        .filter_map(|(file, SaveFile { path, .. })| {
            let inside = path.strip_prefix("datapacks/");
            let pack = inside.map(|inside| inside.split('/').next().unwrap_or(inside));
            let zipped = pack == inside
                && pack.is_some_and(|pack| pack.to_ascii_lowercase().ends_with(".zip"));
            let kind = kind_of(path, save.version);
            (zipped || kind.is_some()).then(|| Listed {
                file,
                kind,
                off: pack.is_some_and(|pack| save.disabled_packs.iter().any(|off| off == pack)),
            })
        })
        .collect()
}

/// The rows of everything that was found, and with `scened` what is read
/// together.
fn planned(found: &[FoundIn], textures: &[Regex], blind: bool, scened: bool) -> (Plan, Vec<Scene>) {
    let functions = found
        .iter()
        .filter(|part| part.source.kind == Kind::Function)
        .map(|part| part.source.id.as_str())
        .collect();
    let unread = found.iter().flat_map(|part| &part.found.unread);
    let unread: Vec<&str> = unread.map(|lost| lost.text.as_str()).collect();
    let unread = unread.join("\n");
    let slots = Slots::new(found.iter().map(|part| &part.found), functions, &unread);
    let sidebar = Sidebar::of(found, &slots);
    let mut graph = Graph::new(found);
    let groups = scenes::groups(found, &graph, &slots, &sidebar);
    let settings = Settings::of(&groups);
    let typings = typed::typings(found, &groups, |site| {
        let kept = site.slot.as_ref().filter(|_| site.role == Role::Kept);
        kept.is_none_or(|slot| slots.shows(slot, &site.unit.plain()))
    });
    let spellings = typed::spellings(found, &groups, &slots);
    let typed = (typings.as_slice(), spellings.as_slice());
    let plan = Plan::build(found, textures, blind, &slots, &sidebar, &settings, typed);
    let scenes = match scened {
        true => scenes::scenes(found, &mut graph, &sidebar, &plan, &groups, &typings),
        false => Vec::new(),
    };
    (plan, scenes)
}

/// The texts of data packs the game doesn't load, by the file they are in.
fn turned_off(found: &[FoundIn]) -> Vec<Left> {
    let (plan, _) = planned(found, &[], false, false);
    let place = |(document, index): SiteRef| {
        let FoundIn { source, found, .. } = &found[document];
        match line(&found.sites[index].trail) {
            Some(line) => format!("{}#{line}", source.path),
            None => source.path.clone(),
        }
    };
    let rows = plan.places.iter().enumerate();
    let rows = rows.map(|(row, places)| Left {
        text: visible(plan.source(row).2).into_owned(),
        reason: Reason::Disabled,
        count: places.len(),
        place: places.first().map(|at| place(*at)).unwrap_or_default(),
    });
    let left = plan.left.iter().map(|left| Left {
        reason: Reason::Disabled,
        ..left.clone()
    });
    rows.chain(left).collect()
}

/// As many places of a row as [`Asked::Places`] gets.
pub(super) const FIRST: usize = 4;

pub(super) fn scan<O: Observer>(
    save: &Save,
    mut resources: Resources,
    asked: Asked,
    observer: &O,
) -> Result<Scanned, ControlledScanError> {
    let documents = documents(save);
    observer.begin(ScanPhase::Read, Some(documents.len()));
    let size = |listed: &Listed| save.files[listed.file].size;
    let tally = Tally::new(observer, CopyStep::Read, documents.iter().map(size).sum());
    let reads: Vec<Read> = documents
        .par_iter()
        .map_init(
            || save.reader(),
            |reader, listed| {
                let read = listed.read((save, &resources), reader, observer)?;
                observer.advance();
                tally.add(size(listed));
                Ok::<_, ControlledScanError>(read)
            },
        )
        .collect::<Result<_, _>>()?;
    let (mut all, mut off) = (Read::default(), Read::default());
    for (read, listed) in reads.into_iter().zip(&documents) {
        if listed.off { &mut off } else { &mut all }.add(read);
    }
    if let Some(file) = self::resources(save) {
        let path = &save.files[file].path;
        for member in &resources.texts {
            let document = Document {
                file,
                member: Some((member.index, member.name.clone())),
                kind: member.kind,
                area: "resources".to_owned(),
            };
            let around = (save, &resources);
            if !one(&mut all, &document, path, around, &member.bytes, observer) {
                let full = crate::archive::member_path(path, &member.name);
                all.unreadable.files.push(full);
            }
        }
    }
    all.unreadable.files.append(&mut resources.unreadable);
    observer.check()?;
    save.verify().map_err(ScanError)?;
    typed::settle(&mut all.found);
    typed::settle(&mut off.found);
    let blind = all.unreadable.chunks() > 0;
    let scened = asked == Asked::Scenes;
    let (mut plan, scenes) = planned(&all.found, &resources.textures, blind, scened);
    if !off.found.is_empty() {
        plan.left.extend(turned_off(&off.found));
    }
    let site = |(document, index): &SiteRef| all.found[*document].found.sites[*index].id;
    let places = plan.places.iter().filter(|_| asked == Asked::Places);
    let places = places.map(|places| places.iter().take(FIRST).map(site).collect());
    let places = places.collect();
    Ok(Scanned {
        plan,
        resources,
        scenes,
        places,
        marks: all.marks,
        touched: all.touched,
        unreadable: all.unreadable,
        regions: all.regions,
        chunks: all.chunks,
        documents: all.documents,
    })
}

/// A save and the resource pack in it.
pub(super) type World<'s> = (&'s Save, &'s Resources);

/// Looks only at what mentions a map item.
struct MapItems;

impl Observer for MapItems {
    const PAIR_ONLY: bool = false;

    fn wants(&self, bytes: &[u8]) -> bool {
        // By its ID, which was the number 358 before Java 1.8, or by the
        // number it has among map items, where an item is there already.
        static MENTION: LazyLock<bytes::Regex> = LazyLock::new(|| {
            let mention = r#"(?-u)filled_map|map_id|\bmap\\*["']?\s*:|\.map\b|\x02\x00\x02id\x01\x66|\b358\b"#;
            bytes::Regex::new(mention).expect("a valid regex")
        });
        MENTION.is_match(bytes)
    }
}

/// The map items a player can come by in a save: what lies in it, and what
/// its commands and data packs show or give out.
#[derive(Default)]
pub(super) struct Met {
    /// Their numbers. `None` stands for any, picked while the map is played.
    pub maps: BTreeSet<Option<i32>>,
    /// What the commands of each document do about frames.
    pub framings: Vec<Framings>,
}

pub(super) fn map_items(save: &Save) -> Result<Met, String> {
    let mut met = Met::default();
    // What a text says is nothing to this.
    for read in again((save, &Resources::default()), &MapItems)? {
        met.maps.extend(read.maps);
        met.framings.extend(read.framings);
    }
    Ok(met)
}

/// Read once more what the map is made of, for what `observer` wants to know.
fn again<O: Observer>((save, resources): World<'_>, observer: &O) -> Result<Vec<Read>, String> {
    let mut documents = documents(save);
    documents.retain(|listed| match listed.kind {
        // Players may have made what they have on them.
        Some((Kind::Level | Kind::Player | Kind::Map, _)) => false,
        _ => !listed.off,
    });
    documents
        .par_iter()
        .map_init(
            || save.reader(),
            |reader, listed| listed.read((save, resources), reader, observer),
        )
        .collect::<Result<_, _>>()
        .map_err(|error: ControlledScanError| error.to_string())
}

/// Looks only at what asks for the lines of a language file.
struct Translations;

impl Observer for Translations {
    const PAIR_ONLY: bool = false;
    const TRANSLATIONS: bool = true;

    fn wants(&self, bytes: &[u8]) -> bool {
        static ASKS: LazyLock<bytes::Regex> =
            LazyLock::new(|| bytes::Regex::new("translate").expect("a valid regex"));
        ASKS.is_match(bytes)
    }
}

/// Where the map asks for the lines of language files, and the documents that
/// is in.
pub(super) fn translations(world: World<'_>) -> Result<(Vec<Ask>, Vec<Document>), String> {
    let mut all = Read::default();
    for read in again(world, &Translations)? {
        all.asks.extend(read.asks);
        all.asking.extend(read.asking);
    }
    Ok((all.asks, all.asking))
}

impl Listed {
    fn read<O: Observer>(
        &self,
        world: World<'_>,
        reader: &mut Reader<'_>,
        observer: &O,
    ) -> Result<Read, ControlledScanError> {
        observer.check()?;
        match &self.kind {
            Some((kind, area)) => {
                let document = Document {
                    file: self.file,
                    member: None,
                    kind: *kind,
                    area: area.clone(),
                };
                file(world, reader, document, observer)
            }
            None => pack(world, reader, self.file, observer),
        }
    }
}

fn file<O: Observer>(
    (save, resources): World<'_>,
    reader: &mut Reader<'_>,
    document: Document,
    observer: &O,
) -> Result<Read, ControlledScanError> {
    let mut read = Read::default();
    let path = &save.files[document.file].path;
    let bytes = match reader.read(document.file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return Err(ScanError(format!("world-changed: {path}: {error}")).into());
        }
    };
    if let Kind::Region { at } = document.kind {
        return region_file((save, resources), reader, document, at, &bytes, observer);
    }
    read.documents = 1;
    if !one(
        &mut read,
        &document,
        path,
        (save, resources),
        &bytes,
        observer,
    ) {
        read.unreadable.files.push(path.clone());
    }
    Ok(read)
}

/// Read a document that isn't a region file; `false` when it can't be.
fn one<O: Observer>(
    read: &mut Read,
    document: &Document,
    path: &str,
    (save, resources): World<'_>,
    bytes: &[u8],
    observer: &O,
) -> bool {
    let own = document.member.as_ref().map(|(_, member)| member.as_str());
    let piece = Piece {
        kind: document.kind,
        path: own.unwrap_or(path),
        version: save.version,
        id: document.id(),
        resources,
        looks: Keeps::of::<O>(),
    };
    if document.kind == Kind::Function {
        read.marks.insert(mark(b"func", bytes));
    }
    let visit = |bytes: &[u8]| match observer.wants(bytes) {
        true => piece.visit(bytes, None).map(|(found, _)| found),
        false => Ok(Found::default()),
    };
    let visited = if is_nbt(document.kind) {
        unpack(bytes).and_then(|(_, nbt)| visit(&nbt))
    } else {
        visit(bytes)
    };
    match visited {
        Ok(found) => {
            read.keep(document, path, found, Vec::new());
            true
        }
        Err(_) => false,
    }
}

fn region_file<O: Observer>(
    (save, resources): World<'_>,
    reader: &mut Reader<'_>,
    document: Document,
    at: (i64, i64),
    bytes: &[u8],
    observer: &O,
) -> Result<Read, ControlledScanError> {
    let path = &save.files[document.file].path;
    let slots = region::slots(bytes);
    let chunks = chunks(reader, path, at, bytes, &slots, |chunk, nbt| {
        observer.check()?;
        let piece = Piece {
            kind: document.kind,
            path,
            version: save.version,
            id: SiteId {
                chunk,
                ..document.id()
            },
            resources,
            looks: Keeps::of::<O>(),
        };
        Ok::<_, ControlledScanError>(nbt.and_then(|nbt| {
            if !observer.wants(nbt) {
                return Ok((chunk, Found::default()));
            }
            match piece.visit(nbt, None) {
                Ok((found, _)) => Ok((chunk, found)),
                Err(_) => Err(Unread::Damaged),
            }
        }))
    })?;
    let mut read = Read {
        regions: 1,
        chunks: chunks.len(),
        documents: 1,
        ..Read::default()
    };
    let mut all = Found::default();
    let mut touched = Vec::new();
    for chunk in chunks {
        match chunk {
            Ok((index, found)) => {
                if found.changes() {
                    touched.push(index);
                }
                all.add(found);
            }
            Err(Unread::Damaged) => read.unreadable.damaged_chunks += 1,
            Err(Unread::Compression(compression)) => {
                *read.unreadable.compressions.entry(compression).or_default() += 1;
            }
        }
    }
    read.keep(&document, path, all, touched);
    Ok(read)
}

/// What `look` makes of each of these chunks of the region file at `path`: it
/// gets the chunk's number and its NBT, or why that can't be read.
pub(super) fn chunks<T: Send, E: Send>(
    reader: &mut Reader<'_>,
    path: &str,
    at: (i64, i64),
    bytes: &[u8],
    slots: &[Slot],
    look: impl Fn(usize, Result<&[u8], Unread>) -> Result<T, E> + Sync + Send,
) -> Result<Vec<T>, E> {
    // Chunks too large for a record have files of their own.
    let mut external = BTreeMap::new();
    for slot in slots {
        if slot.record(bytes).is_ok_and(|record| record.external) {
            let index = external_file(reader.save(), path, at, slot.index);
            if let Some(data) = index.and_then(|index| reader.read(index).ok()) {
                external.insert(slot.index, data);
            }
        }
    }
    slots
        .par_iter()
        .with_min_len(16)
        .map_init(Vec::new, |buffer, slot| {
            let nbt = slot.record(bytes).and_then(|record| {
                if record.external {
                    let data = external.get(&slot.index).ok_or(Unread::Damaged)?;
                    region::inflate(record.compression, data, buffer)
                } else {
                    record.nbt(buffer)
                }
            });
            look(slot.index, nbt)
        })
        .collect()
}

/// The `.mcc` file beside the region at `path`.
pub(super) fn external_file(save: &Save, path: &str, at: (i64, i64), slot: usize) -> Option<usize> {
    let wanted = beside(path, &region::external_name(at, slot));
    save.files
        .binary_search_by(|file| file.path.as_str().cmp(&wanted))
        .ok()
}

pub(super) fn beside(path: &str, name: &str) -> String {
    match path.rsplit_once('/') {
        Some((folder, _)) => format!("{folder}/{name}"),
        None => name.to_owned(),
    }
}

/// A zipped data pack.
fn pack<O: Observer>(
    (save, resources): World<'_>,
    reader: &mut Reader<'_>,
    index: usize,
    observer: &O,
) -> Result<Read, ControlledScanError> {
    let mut all = Read::default();
    let path = &save.files[index].path;
    let bytes = reader
        .read(index)
        .map_err(|error| ScanError(format!("world-changed: {path}: {error}")))?;
    let Ok(archive) = open_pack(bytes) else {
        all.unreadable.files.push(path.clone());
        return Ok(all);
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let members: Vec<(usize, String, Document)> = (0..archive.len())
        .filter_map(|member| {
            let name = archive.name_for_index(member)?.ok()?.into_owned();
            let (kind, area) = pack_file(stem, &name, save.version)?;
            let document = Document {
                file: index,
                member: Some((member, name.clone())),
                kind,
                area,
            };
            Some((member, name, document))
        })
        .collect();
    let reads: Vec<Read> = members
        .par_iter()
        .with_min_len(8)
        .map_init(
            || archive.clone(),
            |archive, (member, name, document)| {
                observer.check()?;
                let mut read = Read {
                    documents: 1,
                    ..Read::default()
                };
                let full = crate::archive::member_path(path, name);
                let world = (save, resources);
                let read_one =
                    |bytes: Vec<u8>| one(&mut read, document, path, world, &bytes, observer);
                if !read_member(archive, *member).is_ok_and(read_one) {
                    read.unreadable.files.push(full);
                }
                Ok::<_, ControlledScanError>(read)
            },
        )
        .collect::<Result<_, _>>()?;
    for read in reads {
        all.add(read);
    }
    Ok(all)
}

/// No text file of a pack comes near this.
const MAX_MEMBER: u64 = 256 * 1024 * 1024;

pub(super) fn read_member<R: io::Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    index: usize,
) -> io::Result<Vec<u8>> {
    use io::Read as _;
    let member = archive.by_index(index)?;
    if member.size() > MAX_MEMBER {
        return Err(io::Error::other("the file is too large"));
    }
    // The size is what the zip says, not what is there.
    let mut bytes = Vec::with_capacity(member.size().min(1 << 24) as usize);
    member.take(MAX_MEMBER + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether the file at `path` is in the world's own resource pack.
#[cfg(feature = "native")]
pub(crate) fn is_of_own_pack(path: &str) -> bool {
    let pack = crate::archive::split_member(path).map(|(pack, _)| pack);
    pack.is_some_and(|pack| RESOURCES.contains(&pack))
}

/// Where the world's own resource pack goes in a version.
pub(super) fn resources_path(version: i32) -> &'static str {
    RESOURCES[usize::from(version >= MOVED_RESOURCES)]
}

/// The world's own resource pack, when it has one.
pub(super) fn resources(save: &Save) -> Option<usize> {
    RESOURCES
        .iter()
        .find_map(|path| save.files.iter().position(|file| file.path == *path))
}

/// Names the pack gives a look of their own, with OptiFine's or CIT
/// Resewn's rules or since Java 1.21.5 with the game's: a translated item
/// would lose its texture.
pub(super) fn textured_names<R: io::Read + Seek>(archive: &mut zip::ZipArchive<R>) -> Vec<Regex> {
    let rules = |name: &str| {
        (name.ends_with(".properties") && name.contains("/cit/"))
            || (name.ends_with(".json") && name.contains("/items/"))
    };
    let members: Vec<usize> = (0..archive.len())
        .filter(|&index| {
            let name = archive.name_for_index(index).and_then(Result::ok);
            name.is_some_and(|name| rules(&name))
        })
        .collect();
    let mut names = Vec::new();
    for bytes in members
        .into_iter()
        .filter_map(|index| read_member(archive, index).ok())
    {
        let source = String::from_utf8_lossy(&bytes);
        if !source.trim_start().starts_with('{') {
            names.extend(source.lines().filter_map(name_rule));
        } else if NAMES.iter().any(|name| source.contains(name))
            && let Ok(model) = value::parse_json(&source, 0)
        {
            let mut models = Vec::new();
            // What a broken one says before its end still holds.
            let _ = named_models(model, &mut models);
            let exact = models.iter().map(|name| regex::escape(name));
            names.extend(exact.filter_map(|name| Regex::new(&format!(r"\A{name}\z")).ok()));
        }
    }
    names
}

/// The components an item is called by.
const NAMES: [&str; 2] = ["custom_name", "item_name"];

/// The names an item's model goes by: `{"property": "component", "component":
/// "custom_name", "cases": [{"when": "Golden Key", "model": …}]}`, which may
/// be inside another choice.
fn named_models(node: value::Value<'_>, names: &mut Vec<String>) -> value::Parse<()> {
    node.items(|item| named_models(item, names))?;
    let [component, cases] = node.fields(["component", "cases"])?;
    let component = component.map(value::Value::text).transpose()?.flatten();
    let by_name = component.is_some_and(|id| NAMES.iter().any(|name| id.ends_with(name)));
    node.members(|key, value| match key.as_ref() {
        "cases" if by_name => Ok(()),
        _ => named_models(value, names),
    })?;
    let Some(cases) = cases.filter(|_| by_name) else {
        return Ok(());
    };
    cases.items(|case| {
        let [when, model] = case.fields(["when", "model"])?;
        if let Some(when) = when {
            // A list is any of them, or one name in pieces.
            let mut whole = String::new();
            let mut add = |text: value::Value<'_>| {
                let mut name = String::new();
                component::visit(text, &mut |part| {
                    name.push_str(&part.text()?.unwrap_or_default());
                    Ok(())
                })?;
                whole.push_str(&name);
                names.push(name);
                Ok(())
            };
            match when.kind {
                value::Kind::List => when.items(add)?,
                _ => add(when)?,
            }
            names.push(whole);
        }
        model.map_or(Ok(()), |model| named_models(model, names))
    })
}

/// `nbt.display.Name=ipattern:*Golden Key*`.
fn name_rule(line: &str) -> Option<Regex> {
    let (key, rule) = line.split_once(['=', ':'])?;
    let key = key.trim();
    if !(key.ends_with("display.Name")
        || key.ends_with("custom_name")
        || key.ends_with("CustomName"))
    {
        return None;
    }
    let mut text = String::new();
    let mut chars = rule.trim().chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            // Property files write other alphabets as `\u00a7`.
            ('\\', Some('u')) => {
                chars.next();
                let digits: String = chars.by_ref().take(4).collect();
                text.extend(
                    u32::from_str_radix(&digits, 16)
                        .ok()
                        .and_then(char::from_u32),
                );
            }
            ('\\', Some(escaped)) => {
                chars.next();
                text.push('\\');
                text.push(escaped);
            }
            _ => text.push(c),
        }
    }
    let (ignores_case, pattern) = if let Some(regex) = text.strip_prefix("iregex:") {
        (true, regex.to_owned())
    } else if let Some(regex) = text.strip_prefix("regex:") {
        (false, regex.to_owned())
    } else {
        let (ignores_case, wild) = match text.strip_prefix("ipattern:") {
            Some(wild) => (true, wild),
            None => (false, text.strip_prefix("pattern:").unwrap_or(&text)),
        };
        let wild = regex::escape(wild).replace(r"\*", ".*").replace(r"\?", ".");
        (ignores_case, wild)
    };
    let case = if ignores_case { "(?i)" } else { "" };
    Regex::new(&format!(r"\A{case}(?:{pattern})\z")).ok()
}

/// Language files of the resource pack, as a scan lists them.
pub(super) fn languages<R: io::Read + Seek>(
    path: &str,
    archive: &zip::ZipArchive<R>,
) -> Vec<(usize, String)> {
    (0..archive.len())
        .filter_map(|index| {
            let name = archive.name_for_index(index)?.ok()?;
            let full = crate::archive::member_path(path, &name);
            (crate::archive::is_safe_name(&name)
                && crate::handlers::handler_for(&full) == Some(Handler::Language)
                && crate::handlers::lang_filename_locale(&full).is_some())
            .then_some((index, full))
        })
        .collect()
}

/// Take the game's own lines out of a language file of `locale`: a pack made
/// to change a few names often carries every line there is, and players read
/// the others in their language as it is. `games` has those of a language, as
/// one version of the game says them.
pub(crate) fn drop_games_lines(
    path: &str,
    locale: &str,
    lines: &mut Entries,
    games: &dyn Fn(&str) -> Option<Entries>,
) {
    let games = ["/minecraft/lang/", "/realms/lang/"]
        .iter()
        .find_map(|folder| path.rsplit_once(folder))
        .and_then(|(_, name)| name.split_once('.'))
        .filter(|(name, _)| name.eq_ignore_ascii_case(locale))
        .and_then(|_| games(locale));
    let Some(games) = games else { return };
    let texts: HashSet<&str> = games.values().map(String::as_str).collect();
    let known = lines.values().filter(|text| texts.contains(text.as_str()));
    // Other versions of the game call many lines otherwise, and say some.
    let copied = known.count() * 2 > lines.len().max(COPY_LINES);
    lines.retain(|key, text| {
        let same = match games.get(key) {
            Some(own) => own == text,
            None => copied && texts.contains(text.as_str()),
        };
        !same && !is_other_line(key, text)
    });
}

/// A file with fewer lines isn't a copy of the game's.
const COPY_LINES: usize = 1000;
