//! What a job leaves out, and where the text a scan found belongs.
//!
//! A job translates everything the scan found, less the mods, kinds of text
//! and files the person leaves out. A scope names what is left out, so what
//! an updated pack adds is work again, and names a mod by the ids it
//! declares, so the mod stays out when its jar changes version.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use moru_core::archive;
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::handlers::{self, Handler, handler_for};
use moru_core::parsers::Entries;
use moru_core::scanner::{ModJar, PACK_ROOTS, ScanResult, normalize_mod_id};
use moru_core::textures::is_picture;
use moru_core::world::{self, MapWay};
use serde::{Deserialize, Serialize};

use crate::job::JobOptions;
use crate::lane::LaneFile;

/// What a file's text is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextKind {
    /// Language tables: names, tooltips, settings.
    Language,
    Quests,
    /// Guide books and guide pages.
    Books,
    Scripts,
    Menus,
    /// Advancements, loot, structures, functions and other data files.
    Data,
    /// What a map itself says: its signs, books, items and commands.
    World,
    /// Words drawn into pictures.
    Pictures,
}

impl TextKind {
    pub fn of(path: &str) -> Self {
        if is_picture(path) {
            return Self::Pictures;
        }
        handler_for(path).map_or(Self::Language, Self::read_by)
    }

    pub fn read_by(handler: Handler) -> Self {
        match handler {
            Handler::FtbQuests
            | Handler::TheVaultQuest
            | Handler::BetterQuesting
            | Handler::Heracles => Self::Quests,
            Handler::Patchouli | Handler::TConstruct | Handler::Guide => Self::Books,
            Handler::KubeJsDisplayName => Self::Scripts,
            Handler::Menu => Self::Menus,
            Handler::Datapack | Handler::Origins | Handler::PuffishSkills => Self::Data,
            Handler::World => Self::World,
            Handler::Language => Self::Language,
        }
    }
}

/// What the person left out of a job.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scope {
    /// Mods, by declared id as [`normalize_mod_id`] spells it.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub mods: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub kinds: BTreeSet<TextKind>,
    /// Scan paths; one ending in `/` is everything below it.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub files: BTreeSet<String>,
    /// How a map's translation gets to its players: a resource pack leaves
    /// out all that only a copy of the map can show.
    #[serde(skip_serializing_if = "MapWay::is_copy")]
    pub way: MapWay,
}

impl Scope {
    pub fn is_empty(&self) -> bool {
        self.mods.is_empty() && self.kinds.is_empty() && self.files.is_empty() && self.way.is_copy()
    }

    /// Ids spelled as the scan's are, whatever was typed.
    pub fn normalized(mut self) -> Self {
        self.mods = self
            .mods
            .iter()
            .map(|id| normalize_mod_id(id))
            .filter(|id| !id.is_empty())
            .collect();
        self.files.retain(|path| !path.trim().is_empty());
        self
    }

    /// Whether it leaves out all that `other` does, so it sends nothing
    /// `other` would not.
    pub fn within(&self, other: &Scope) -> bool {
        other.mods.is_subset(&self.mods)
            && other.kinds.is_subset(&self.kinds)
            && other.files.iter().all(|path| self.names(path))
            && (other.way.is_copy() || other.way == self.way)
    }

    fn names(&self, path: &str) -> bool {
        self.files.contains(path)
            || self
                .files
                .iter()
                .any(|out| out.ends_with('/') && path.starts_with(out.as_str()))
    }

    fn leaves_mod_out(&self, ids: &[String]) -> bool {
        !self.mods.is_empty()
            && ids
                .iter()
                .any(|id| self.mods.contains(&normalize_mod_id(id)))
    }
}

/// What the last scan found in the parts a job leaves out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftOut {
    /// The archives of the mods left out, as `mods/<file>.jar!/`.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub jars: BTreeSet<String>,
    pub files: usize,
    /// Every source line in them.
    pub entries: usize,
    /// The lines a run would translate.
    pub lines: usize,
}

impl LeftOut {
    pub fn is_empty(&self) -> bool {
        *self == LeftOut::default()
    }
}

impl JobOptions {
    /// How the translation of the job's map gets to its players.
    pub fn map_way(&self) -> MapWay {
        self.scope.as_ref().map_or(MapWay::Copy, |scope| scope.way)
    }

    /// Whether the job leaves the scan path `path` out, its mods as the last
    /// scan found them.
    pub fn leaves_out(&self, path: &str) -> bool {
        self.scope.as_ref().is_some_and(|scope| {
            scope.names(path)
                || (scope.way == MapWay::Pack && world::is_rows(path))
                || scope.kinds.contains(&TextKind::of(path))
                || jar_root(path).is_some_and(|root| self.left_out.jars.contains(root))
        })
    }
}

fn jar_root(path: &str) -> Option<&str> {
    let (_, member) = archive::split_member(path)?;
    Some(&path[..path.len() - member.len()])
}

/// A scan's lane input, parted by a job's scope.
#[derive(Debug, Default)]
pub struct Parted {
    pub files: Vec<LaneFile>,
    /// Files that cannot be read or installed.
    pub unsupported: Vec<String>,
    /// What the job leaves out of both. A file it takes only some lines of is
    /// here with all of them.
    pub left: Vec<LaneFile>,
    pub left_unsupported: Vec<String>,
}

/// Part `files` and `unsupported`, a scan's whole lane input, by the scope
/// in `options`, and note there what is left out. `mods` are the scan's.
pub fn part(
    mods: &[ModJar],
    target_locale: &str,
    options: &mut JobOptions,
    files: Vec<LaneFile>,
    unsupported: Vec<String>,
) -> Parted {
    options.left_out = LeftOut::default();
    let Some(scope) = options.scope.as_ref().filter(|scope| !scope.is_empty()) else {
        return Parted {
            files,
            unsupported,
            ..Parted::default()
        };
    };
    options.left_out.jars = mods
        .iter()
        .filter(|jar| scope.leaves_mod_out(&jar.ids))
        .map(|jar| archive::member_path(&jar.path, ""))
        .collect();
    let way = scope.way;
    let (mut left, mut files): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|file| options.leaves_out(&file.path));
    let (left_unsupported, unsupported): (Vec<_>, Vec<_>) = unsupported
        .into_iter()
        .partition(|path| options.leaves_out(path));
    let mut counted: Vec<FileWork> = left
        .iter()
        .map(|file| FileWork::of(file, target_locale))
        .collect();
    if way == MapWay::Pack {
        let chosen = options.map_pack.is_some();
        files.retain_mut(|file| {
            let Some(covered) = needs_copy(file, chosen) else {
                return true;
            };
            counted.push(FileWork::of(&covered, target_locale));
            let whole = file.clone();
            file.source
                .retain(|key, _| !covered.source.contains_key(key));
            left.push(whole);
            !file.source.is_empty()
        });
    }
    options.left_out.files = left.len() + left_unsupported.len();
    for work in counted {
        options.left_out.entries += work.entries;
        options.left_out.lines += work.lines;
    }
    Parted {
        files,
        unsupported,
        left,
        left_unsupported,
    }
}

/// The lines of `file` that only a copy of the map shows, when there are any.
/// `chosen`: the map's resource pack is one a person chose.
fn needs_copy(file: &LaneFile, chosen: bool) -> Option<LaneFile> {
    let needs = |(key, text): (&String, &String)| {
        let own = file.existing.get(key).map(String::as_str);
        world::needs_copy(&file.path, text, own, chosen).then(|| (key.clone(), text.clone()))
    };
    let source: Entries = file.source.iter().filter_map(needs).collect();
    (!source.is_empty()).then(|| LaneFile {
        path: file.path.clone(),
        handler: file.handler.clone(),
        namespace: file.namespace.clone(),
        source,
        existing: file.existing.clone(),
    })
}

/// What translating a map one way comes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WayWork {
    pub way: MapWay,
    /// Lines a run translates.
    pub lines: usize,
    /// Lines and pictures that stay in the source language, by their list
    /// ([`world::list_of`]).
    pub stays: BTreeMap<String, usize>,
    /// Why nobody can choose it: the code of the error that says so.
    pub blocked: Option<&'static str>,
}

/// The code of [`NOTHING_IN_A_PACK`].
const PACK_EMPTY: &str = "pack-empty";
pub const NOTHING_IN_A_PACK: &str =
    "pack-empty: A resource pack alone can change nothing this map says.";

/// The ways to translate a map with the lane input `files` and pictures whose
/// rows go into `pictures`. `chosen`: its resource pack is one a person chose.
pub fn ways<'f>(
    files: impl IntoIterator<Item = &'f LaneFile>,
    pictures: impl IntoIterator<Item = &'f str>,
    target_locale: &str,
    chosen: bool,
) -> [WayWork; 2] {
    let mut all = 0;
    let mut stays: BTreeMap<String, usize> = BTreeMap::new();
    for file in files {
        all += FileWork::of(file, target_locale).lines;
        if let Some(covered) = needs_copy(file, chosen) {
            let lines = FileWork::of(&covered, target_locale).lines;
            if lines > 0 {
                *stays
                    .entry(world::list_of(&file.path).to_owned())
                    .or_default() += lines;
            }
        }
    }
    let lines = all - stays.values().sum::<usize>();
    let mut empty = lines == 0;
    for file in pictures {
        match world::is_rows(file) {
            true => *stays.entry(world::list_of(file).to_owned()).or_default() += 1,
            false => empty = false,
        }
    }
    [
        WayWork {
            way: MapWay::Pack,
            lines,
            stays,
            blocked: empty.then_some(PACK_EMPTY),
        },
        WayWork {
            way: MapWay::Copy,
            lines: all,
            stays: BTreeMap::new(),
            blocked: None,
        },
    ]
}

/// The way a map is translated when nobody says: a resource pack where that
/// is enough for all of it.
pub fn usual_way([pack, _]: &[WayWork; 2]) -> MapWay {
    match pack.blocked.is_none() && pack.stays.is_empty() {
        true => MapWay::Pack,
        false => MapWay::Copy,
    }
}

/// How much of a file is work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FileWork {
    #[serde(skip)]
    pub entries: usize,
    /// Lines a run translates.
    pub lines: usize,
    /// Their keys and texts, in bytes.
    #[serde(skip)]
    pub bytes: usize,
    /// Lines in the target language already.
    pub existing: usize,
}

impl FileWork {
    pub fn of(file: &LaneFile, target_locale: &str) -> Self {
        Self::visit(file, target_locale, |_| {})
    }

    /// `reused` hears the index of each line in the target language already.
    fn visit(file: &LaneFile, target_locale: &str, mut reused: impl FnMut(usize)) -> Self {
        let mut work = FileWork {
            entries: file.source.len(),
            ..FileWork::default()
        };
        for (index, (key, text)) in file.source.iter().enumerate() {
            let existing = file.existing.get(key).map(String::as_str);
            match classify_entry(target_locale, key, text, existing) {
                EntryAction::Reuse(_) => {
                    work.existing += 1;
                    reused(index);
                }
                EntryAction::Translate => {
                    work.lines += 1;
                    work.bytes += key.len() + text.len();
                }
                EntryAction::Literal(_) => {}
            }
        }
        work
    }
}

/// Where a line already in the target language comes from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(tag = "from", content = "name", rename_all = "snake_case")]
pub enum Origin {
    /// The target file beside the source: the mod's or the pack's own.
    Shipped,
    /// A selected resource pack.
    Pack(String),
    /// A folder the game always loads, such as `kubejs`.
    Folder(String),
    /// The source file itself, translated in place.
    InPlace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Existing {
    #[serde(flatten)]
    pub origin: Origin,
    pub lines: usize,
}

/// One mod jar, one of the pack's own folders and archives, or one list of a
/// map's rows, with the text found in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unit {
    /// What a scope leaves the mod out by; empty for the pack's own places,
    /// which it leaves out by `root`.
    pub ids: Vec<String>,
    /// What the scan paths in it start with: `mods/<file>.jar!/`, `config/`,
    /// `level.dat!/signs/`. A list that is not parted is a whole path.
    pub root: String,
    /// The name the mod declares.
    pub name: Option<String>,
    pub files: Vec<UnitFile>,
    /// Where its lines in the target language come from, the most first.
    pub existing: Vec<Existing>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitFile {
    /// Below the unit's `root`.
    pub path: String,
    pub kind: TextKind,
    #[serde(flatten)]
    pub work: FileWork,
}

/// The folder or archive a scan path belongs to, as the start of the path: a
/// [`Unit`]'s `root`.
pub fn root(path: &str) -> &str {
    if let Some(list) = path.strip_prefix(world::ROWS_ROOT) {
        let below = list.find('/').map_or(0, |at| list.len() - at - 1);
        return &path[..path.len() - below];
    }
    if let Some(root) = jar_root(path) {
        return root;
    }
    // Each unpacked pack is a place of its own; so is the rest of `config`.
    let pack = PACK_ROOTS.iter().find_map(|(packs, _)| {
        let (at, _) = path
            .match_indices(packs)
            .find(|(at, _)| *at == 0 || path.as_bytes()[at - 1] == b'/')?;
        let below = at + packs.len();
        let name = path.get(below..)?.strip_prefix('/')?.find('/')?;
        Some(below + 1 + name)
    });
    match pack.or_else(|| path.find('/')) {
        Some(at) => &path[..=at],
        None => "",
    }
}

fn origin(source: &str, target: Option<&str>) -> Origin {
    let Some(target) = target else {
        return Origin::InPlace;
    };
    let place = root(target);
    if place == root(source) {
        return Origin::Shipped;
    }
    let place = place.trim_end_matches('/').trim_end_matches('!');
    if place.contains('/') {
        Origin::Pack(handlers::file_name(place).to_owned())
    } else {
        Origin::Folder(place.to_owned())
    }
}

/// The scan's text by the mod or place it is in, in scan order. `files` is
/// the scan's whole lane input; a file with nothing to translate or reuse is
/// not listed. `None` when stopped.
pub fn units(scan: &ScanResult, files: &[LaneFile], stop: &impl Fn() -> bool) -> Option<Vec<Unit>> {
    let pairs: HashMap<&str, _> = scan
        .all_translation_pairs()
        .map(|pair| (pair.source_path.as_str(), pair))
        .collect();
    let jars: HashMap<String, _> = scan
        .mods
        .iter()
        .map(|jar| (archive::member_path(&jar.path, ""), jar))
        .collect();
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut units: Vec<Unit> = Vec::new();
    let mut origins: Vec<HashMap<Origin, usize>> = Vec::new();
    for file in files {
        if stop() {
            return None;
        }
        let mut reused = Vec::new();
        let work = FileWork::visit(file, &scan.target_locale, |line| reused.push(line));
        if work.lines + work.existing == 0 {
            continue;
        }
        let root = root(&file.path);
        let index = *at.entry(root).or_insert_with(|| {
            let jar = jars.get(root);
            units.push(Unit {
                ids: jar.map_or_else(Vec::new, |jar| {
                    jar.ids.iter().map(|id| normalize_mod_id(id)).collect()
                }),
                root: root.to_owned(),
                name: jar.and_then(|jar| jar.name.clone()),
                files: Vec::new(),
                existing: Vec::new(),
            });
            origins.push(HashMap::new());
            units.len() - 1
        });
        if !reused.is_empty()
            && let Some(pair) = pairs.get(file.path.as_str())
        {
            let mut reused = reused.into_iter().peekable();
            for (line, target) in scan.target_paths(pair).enumerate() {
                if reused.next_if_eq(&line).is_some() {
                    *origins[index]
                        .entry(origin(&file.path, target))
                        .or_default() += 1;
                }
            }
        }
        units[index].files.push(UnitFile {
            path: file.path[root.len()..].to_owned(),
            kind: TextKind::of(&file.path),
            work,
        });
    }
    for (unit, found) in units.iter_mut().zip(origins) {
        unit.existing = found
            .into_iter()
            .map(|(origin, lines)| Existing { origin, lines })
            .collect();
        unit.existing
            .sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.origin.cmp(&b.origin)));
    }
    Some(units)
}
