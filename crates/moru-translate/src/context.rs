//! A job's rows as scenes: what a player reads together goes to one
//! translator and one reviewer, in the order it is read, with what the rows
//! don't say themselves.
//!
//! A map's scan makes its own scenes. Here the rest is read from the keys of
//! a modpack's files: a quest is its title, its text and its tasks, an item
//! its name and its tooltip.

mod quests;

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use moru_core::glossary::miner::{clean_text, name_key_prefix};
use moru_core::handlers::Handler;
use moru_core::lines::{is_spoken, numbered};
use moru_core::placeholder::plain;
use moru_core::scene::{RowRef, SAID_BY, Scene, SceneKind};
use regex::Regex;

pub use quests::QuestOrder;

use crate::graph::is_name_entry;
use crate::lane::LaneFile;

/// Rows that go into one scene, unless one quest or book entry has more.
pub(crate) const MAX_ROWS: usize = 30;
const MAX_NOTE_CHARS: usize = 40;
/// Things that two parts of a file have to share to be read side by side.
const MIN_SHARED: usize = 3;
/// Parts of a file that one thing is in at most.
const MAX_PARTS: usize = 6;

/// Every row of `files` in one scene: `known`, which a map's scan made, and
/// for the rest scenes read from the files, quests in the `order` they have
/// in their book.
pub fn scenes(files: &[LaneFile], known: &[Scene], order: &QuestOrder) -> Vec<Scene> {
    let mut scenes = known.to_vec();
    let taken: HashSet<(&str, &str)> = known
        .iter()
        .flat_map(|scene| &scene.rows)
        .map(|row| (row.file.as_str(), row.key.as_str()))
        .collect();
    for file in files {
        let rows: Vec<(&str, &str)> = file
            .source
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()))
            .filter(|(key, _)| !taken.contains(&(file.path.as_str(), *key)))
            .collect();
        if !rows.is_empty() {
            FileScenes::of(file, order).read(&rows, &mut scenes);
        }
    }
    scenes
}

/// What a file is, as far as its path says.
struct FileScenes<'f> {
    file: &'f LaneFile,
    handler: Option<Handler>,
    /// The mod's ID; empty when the path does not say.
    space: String,
    /// `the mod create`, or the file.
    place: String,
    /// Where its quests stand, when they are in files of their own.
    order: Option<&'f QuestOrder>,
    quests: &'f QuestOrder,
    /// Who talks in it, as far as its keys say.
    speakers: HashSet<&'f str>,
}

/// Rows about one thing.
struct Subject<'f> {
    kind: SceneKind,
    /// The part of the key that names it.
    stem: String,
    /// Its chapter in the book and its place there, for a quest whose text
    /// stands apart; the last for any other.
    place: (usize, usize),
    rows: Vec<Placed<'f>>,
}

struct Placed<'f> {
    key: &'f str,
    text: &'f str,
    note: String,
}

impl<'f> FileScenes<'f> {
    fn of(file: &'f LaneFile, order: &'f QuestOrder) -> Self {
        let handler = Handler::REGISTRY
            .into_iter()
            .find(|handler| handler.name() == file.handler);
        let path = file.path.replace('\\', "/");
        let space = path
            .split_once("assets/")
            .and_then(|(_, rest)| rest.split('/').next())
            .unwrap_or_default()
            .to_owned();
        let place = match space.as_str() {
            "" => format!("the file {path}"),
            "minecraft" => "the modpack".to_owned(),
            space => format!("the mod {space}"),
        };
        let apart = handler == Some(Handler::FtbQuests) && quests::has_texts_apart(&path);
        let spoken = file.source.keys().filter(|key| is_spoken(key));
        let speakers = spoken.filter_map(|key| speaker(key, &space)).collect();
        FileScenes {
            file,
            handler,
            space,
            place,
            order: apart.then_some(order),
            quests: order,
            speakers,
        }
    }

    fn read(&self, rows: &[(&'f str, &'f str)], scenes: &mut Vec<Scene>) {
        // A line of several styles is a row for each of its pieces.
        let mut pieces: HashMap<&str, u64> = HashMap::new();
        for (line, piece) in rows.iter().filter_map(|(key, _)| piece(key)) {
            let last = pieces.entry(line).or_default();
            *last = piece.max(*last);
        }
        let place = |key| {
            let (line, piece) = piece(key)?;
            let last = pieces.get(line).filter(|last| **last > 0)?;
            Some(format!("piece {} of {}", piece + 1, last + 1))
        };
        let found: Vec<(SceneKind, String)> =
            rows.iter().map(|(key, _)| self.subject(key)).collect();
        let stems = found
            .iter()
            .filter(|(kind, _)| *kind == SceneKind::Interface)
            .map(|(_, stem)| stem.as_str());
        let beside = match self.handler {
            Some(Handler::Language) => beside(stems),
            _ => HashMap::new(),
        };
        let mut subjects: IndexMap<(SceneKind, String), Vec<(&'f str, &'f str)>> = IndexMap::new();
        for ((kind, stem), &row) in found.iter().zip(rows) {
            let stem = match stem.rsplit_once('.') {
                Some((part, id)) if let Some(with) = beside.get(part) => format!("{with}.{id}"),
                _ => stem.clone(),
            };
            subjects.entry((*kind, stem)).or_default().push(row);
        }
        // A tooltip alone is the interface's, a name alone just a name.
        let mut subjects: Vec<Subject<'f>> = subjects
            .into_iter()
            .map(|((kind, stem), mut rows)| {
                let kind = match kind {
                    SceneKind::Tooltip
                        if rows.iter().all(|(key, text)| is_name_entry(key, text)) =>
                    {
                        SceneKind::Names
                    }
                    kind => kind,
                };
                if self.handler == Some(Handler::Language) {
                    // The mod's own order, its name first.
                    rows.sort_by_key(|(key, text)| !is_title(key, text));
                } else {
                    // A quest's own text, then its tasks, as its file has them.
                    rows.sort_by_cached_key(|(key, _)| {
                        let read = order(key);
                        (read[0].0, self.placed(key).1, read)
                    });
                }
                let mut rows: Vec<Placed<'f>> = rows
                    .into_iter()
                    .map(|(key, text)| {
                        let note = self.note(kind, key, text);
                        let note = match place(key) {
                            Some(place) if note.is_empty() => place,
                            Some(place) => format!("{note}, {place}"),
                            None => note,
                        };
                        Placed { key, text, note }
                    })
                    .collect();
                // What stands beside a quest in the book tells what its title
                // is about.
                if kind == SceneKind::Quest
                    && let Some(about) = self.quests.about(&self.file.path, &stem)
                    && let Some(first) = rows.first_mut()
                {
                    let note = std::mem::take(&mut first.note);
                    let parts = [note.as_str(), about].into_iter();
                    let parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
                    first.note = parts.join("; ");
                }
                Subject {
                    kind,
                    place: self.placed(&stem),
                    stem,
                    rows,
                }
            })
            .collect();
        if self.handler != Some(Handler::Language) {
            subjects.sort_by_cached_key(|subject| (subject.place, order(&subject.stem)));
        }
        let mut open: Vec<Subject<'f>> = Vec::new();
        for subject in subjects {
            let rows: usize = open.iter().map(|subject| subject.rows.len()).sum();
            let joins = open.last().is_some_and(|last| {
                last.kind == subject.kind
                    && last.place.0 == subject.place.0
                    && subject.kind != SceneKind::Dialogue
                    && rows + subject.rows.len() <= MAX_ROWS
            });
            if !joins && !open.is_empty() {
                scenes.push(self.scene(std::mem::take(&mut open)));
            }
            open.push(subject);
        }
        if !open.is_empty() {
            scenes.push(self.scene(open));
        }
    }

    fn placed(&self, key: &str) -> (usize, usize) {
        self.order
            .and_then(|order| order.place(key))
            .map_or((usize::MAX, usize::MAX), |place| (place.chapter, place.at))
    }

    /// The kind of the scene a key's row belongs to, and the part of the key
    /// that every row about the same thing has.
    fn subject(&self, key: &str) -> (SceneKind, String) {
        match self.handler {
            Some(Handler::World) => (SceneKind::World, stem(key)),
            Some(Handler::FtbQuests) if let Some(order) = self.order => {
                let quest = order.place(key).and_then(|place| place.quest.as_ref());
                let stem = match quest {
                    Some(quest) => format!("quest.{quest}"),
                    None => key.splitn(3, '.').take(2).collect::<Vec<_>>().join("."),
                };
                (SceneKind::Quest, stem)
            }
            Some(
                Handler::FtbQuests
                | Handler::TheVaultQuest
                | Handler::BetterQuesting
                | Handler::Heracles,
            ) => (SceneKind::Quest, quest(key)),
            Some(Handler::Guide | Handler::Patchouli | Handler::TConstruct) => {
                (SceneKind::Book, String::new())
            }
            _ if is_name_kind(key) => (SceneKind::Tooltip, thing(key)),
            _ if ADVANCEMENT_RE.is_match(key) => (SceneKind::Advancement, stem(key)),
            _ if QUEST_TABLE_RE.is_match(key) => (SceneKind::Quest, stem(key)),
            _ if is_spoken(key) => (SceneKind::Dialogue, stem(key)),
            _ => (SceneKind::Interface, stem(key)),
        }
    }

    /// What is particular to a row, in a word or two.
    fn note(&self, kind: SceneKind, key: &str, text: &str) -> String {
        let field = field(key);
        match kind {
            SceneKind::Names => match name_key_prefix(key).map(str::to_lowercase) {
                Some(kind) if kind == "entity" => "mob".to_owned(),
                kind => kind.unwrap_or_default(),
            },
            SceneKind::Quest => {
                if key.contains("tasks") || key.starts_with("task.") {
                    "task".to_owned()
                } else if key.contains("rewards") || key.starts_with("reward") {
                    "reward".to_owned()
                } else if key.contains("hover") {
                    "hover text".to_owned()
                } else {
                    match field.as_str() {
                        "title" | "name" => "title".to_owned(),
                        "subtitle" | "quest_subtitle" | "chapter_subtitle" => "subtitle".to_owned(),
                        _ => String::new(),
                    }
                }
            }
            SceneKind::Book => match field.as_str() {
                "name" => "title".to_owned(),
                "title" => "heading".to_owned(),
                _ => String::new(),
            },
            SceneKind::Advancement if field == "title" || field == "name" => "title".to_owned(),
            SceneKind::Tooltip if is_name_entry(key, text) => "name".to_owned(),
            SceneKind::Dialogue => {
                let own = speaker(key, &self.space);
                // `spouse.farewell/2`, who has a dialogue elsewhere.
                let first = || key.split(['.', '/']).next();
                own.or_else(|| first().filter(|first| self.speakers.contains(first)))
                    .map_or_else(
                        // Together these are one voice of the brief.
                        || format!("{SAID_BY}somebody"),
                        |who| format!("{SAID_BY}{}", spoken(who)),
                    )
            }
            // The line above it says what the thing is.
            SceneKind::Tooltip if words(text) > 4 => String::new(),
            SceneKind::Tooltip | SceneKind::Interface => self.tail(key),
            _ => String::new(),
        }
    }

    fn scene(&self, subjects: Vec<Subject<'f>>) -> Scene {
        let kind = subjects[0].kind;
        let stem = &subjects[0].stem;
        let rows: Vec<&Placed<'f>> = subjects.iter().flat_map(|subject| &subject.rows).collect();
        let mut notes: Vec<String> = rows.iter().map(|row| row.note.clone()).collect();
        let about = match kind {
            SceneKind::Names => {
                let mut kinds: Vec<&str> = notes.iter().map(String::as_str).collect();
                kinds.sort_unstable();
                kinds.dedup();
                match kinds[..] {
                    [kind] if !kind.is_empty() => {
                        let about = format!("Names of {}, all of the kind {kind}", self.place);
                        notes.clear();
                        about
                    }
                    _ => format!("Names of {}", self.place),
                }
            }
            SceneKind::Tooltip => format!(
                "Things of {}, each with the lines that explain it",
                self.place
            ),
            SceneKind::Advancement => format!(
                "Advancements of {}: a title, then what to do for it",
                self.place
            ),
            SceneKind::Quest => match self.chapter(subjects[0].place.0) {
                Some(chapter) => format!("Quests of the chapter \"{chapter}\""),
                None => "Quests".to_owned(),
            },
            SceneKind::Book => self.entry(&rows),
            SceneKind::Dialogue => format!(
                "Dialogue `{stem}` of {}, one of these lines at a time",
                self.place
            ),
            SceneKind::World => "Text in a map's world".to_owned(),
            SceneKind::Interface => match self.handler {
                Some(Handler::KubeJsDisplayName) => {
                    format!("Names and tooltips from a script, {}", self.place)
                }
                Some(Handler::Menu) => "The menus of the modpack".to_owned(),
                Some(Handler::Origins) => {
                    "Origins a player chooses from, and their powers".to_owned()
                }
                Some(Handler::PuffishSkills) => "Skills a player learns".to_owned(),
                _ => format!("Interface and messages of {}", self.place),
            },
        };
        if notes.iter().all(String::is_empty) {
            notes.clear();
        }
        Scene {
            id: format!("{}#{}", self.file.path, rows[0].key),
            kind,
            rows: rows
                .iter()
                .map(|row| RowRef {
                    file: self.file.path.clone(),
                    key: row.key.to_owned(),
                })
                .collect(),
            about,
            notes,
            shown: Vec::new(),
        }
    }

    /// The end of a key, which says what its text is for or about.
    fn tail(&self, key: &str) -> String {
        // The mod is in the heading.
        let own = format!("{}:", self.space);
        let mut segments: Vec<&str> = key
            .split('.')
            .map(|segment| segment.strip_prefix(&own).unwrap_or(segment))
            .filter(|segment| *segment != self.space)
            .collect();
        while segments.len() > 2
            && matches!(
                segments[0],
                "gui" | "screen" | "text" | "tooltip" | "message" | "msg" | "container"
            )
        {
            segments.remove(0);
        }
        let from = segments.len().saturating_sub(3);
        let tail = segments[from..].join(".");
        match tail.char_indices().rev().nth(MAX_NOTE_CHARS) {
            Some((cut, _)) => tail[cut..].to_owned(),
            None => tail,
        }
    }

    /// The title of the chapter with `number` in a book, or of the one that
    /// the file is, which else is called what its file is.
    fn chapter(&self, number: usize) -> Option<String> {
        let title = |key: &str| self.file.source.get(key).map(|title| clean_text(title));
        match self.order {
            Some(order) => title(&format!("chapter.{}.title", order.chapter(number)?)),
            None => Some(
                title("title")
                    .or_else(|| title("name"))
                    .unwrap_or_else(|| spoken(file_name(&self.file.path))),
            ),
        }
    }

    /// `Guide book "black book", entry "Soul Energy"`.
    fn entry(&self, rows: &[&Placed<'f>]) -> String {
        let path = self.file.path.replace('\\', "/");
        let book = path
            .split_once("patchouli_books/")
            .and_then(|(_, rest)| rest.split('/').next())
            .map(|book| format!("Guide book \"{}\"", spoken(book)))
            .unwrap_or_else(|| format!("Guide book of {}", self.place));
        let titled = rows.iter().find(|row| row.note == "title");
        match titled {
            Some(title) => format!("{book}, entry \"{}\"", clean_text(title.text)),
            None => format!("{book}, {}", spoken(file_name(&path))),
        }
    }
}

// --- keys ---------------------------------------------------------------------

/// Who says the line at `key`: `guard` of `guard.dialogue.main/3`, `miller` of
/// `dialogue.mill.miller.2` in the mod `mill`.
fn speaker<'k>(key: &'k str, space: &str) -> Option<&'k str> {
    let segments: Vec<&str> = key.split(['.', '/']).collect();
    let at = segments.iter().position(|part| SPEECH_RE.is_match(part))?;
    let after = |steps: usize| segments.get(at + steps).copied();
    let who = match at.checked_sub(1).map(|at| segments[at]) {
        Some(who) if who != space => Some(who),
        Some(_) => after(1),
        None if after(1) == Some(space) => after(2),
        None => None,
    };
    who.filter(|who| !who.chars().all(|c| c.is_ascii_digit()))
}

static SPEECH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:dialog(?:ue)?s?|conversations?|speech|chatter)$").expect("speech pattern")
});
static ADVANCEMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[.:])advancements?[.:]").expect("advancement pattern"));
/// FTB Quests' own language tables, `quest.3A…F0.title`.
static QUEST_TABLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\.)(?:quest|task|chapter|reward|chapter_group|file)\.[0-9A-F]{8,16}\.")
        .expect("quest table pattern")
});
static JSONSEG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"::jsonseg\[(\d+)\]$").expect("jsonseg pattern"));
/// Last key segments that name a field of a thing rather than a thing.
const FIELDS: [&str; 29] = [
    "title",
    "name",
    "subtitle",
    "description",
    "desc",
    "text",
    "tooltip",
    "tooltips",
    "lore",
    "info",
    "summary",
    "header",
    "hint",
    "usage",
    "flavor",
    "flavour",
    "details",
    "condition",
    "behaviour",
    "behavior",
    "control",
    "action",
    "landing_text",
    "quest_desc",
    "quest_subtitle",
    "chapter_subtitle",
    "hover",
    "message",
    "line",
];

/// The line a key's row is a piece of, and which one: `description[3]` and
/// 1 of `description[3]::jsonseg[1]`.
fn piece(key: &str) -> Option<(&str, u64)> {
    let found = JSONSEG_RE.captures(key)?;
    let line = &key[..found.get(0)?.start()];
    Some((line, found[1].parse().ok()?))
}

/// The last segment without its number: `description` of
/// `quests[0].description[3]::jsonseg[1]`.
fn field(key: &str) -> String {
    let base = piece(key).map_or(key, |(line, _)| line);
    let (base, _) = numbered(base);
    base.rsplit(['.', '/'])
        .next()
        .unwrap_or(base)
        .to_lowercase()
}

/// Whether the row names what the others are about.
fn is_title(key: &str, text: &str) -> bool {
    is_name_entry(key, text) || matches!(field(key).as_str(), "title" | "name")
}

/// What the rows of one thing have in common: the key without its number,
/// its fields and what tells `glyph_name.x` from `glyph_desc.x`.
fn stem(key: &str) -> String {
    let base = piece(key).map_or(key, |(line, _)| line);
    let (base, _) = numbered(base);
    let mut segments: Vec<&str> = base.split('.').collect();
    while segments.len() > 1
        && segments
            .last()
            .is_some_and(|last| FIELDS.contains(&numbered(last).0.to_lowercase().as_str()))
    {
        segments.pop();
    }
    let bare = segments.iter().map(|segment| {
        [
            "_name",
            "_desc",
            "_description",
            "_title",
            "_tooltip",
            "_text",
        ]
        .iter()
        .find_map(|suffix| segment.strip_suffix(suffix))
        .unwrap_or(segment)
    });
    bare.collect::<Vec<_>>().join(".")
}

/// Parts of a file that are about the same things, each with the first of
/// them: `guide.entry` for `guide.page.text` when most of `guide.entry.mill`,
/// `guide.entry.dam` and so on have a `guide.page.text.mill` too.
fn beside<'s>(stems: impl Iterator<Item = &'s str>) -> HashMap<&'s str, &'s str> {
    let mut parts: IndexMap<&str, usize> = IndexMap::new();
    let mut things: IndexMap<&str, Vec<usize>> = IndexMap::new();
    let mut seen = HashSet::new();
    for (part, thing) in stems.filter_map(|stem| stem.rsplit_once('.')) {
        if seen.insert((part, thing)) {
            let entry = parts.entry(part);
            let at = entry.index();
            *entry.or_default() += 1;
            things.entry(thing).or_default().push(at);
        }
    }
    let mut shared: HashMap<(usize, usize), usize> = HashMap::new();
    // What stands in more places is a word like `title`.
    for places in things.values().filter(|places| places.len() <= MAX_PARTS) {
        for (at, &part) in places.iter().enumerate() {
            for &with in &places[..at] {
                *shared.entry((part, with)).or_default() += 1;
            }
        }
    }
    let mut together: Vec<(usize, usize)> = shared
        .into_iter()
        .filter(|((part, with), both)| {
            *both >= MIN_SHARED && both * 2 >= parts[*part].min(parts[*with])
        })
        .map(|(pair, _)| pair)
        .collect();
    together.sort_unstable();
    let mut first: Vec<usize> = (0..parts.len()).collect();
    for (part, with) in together {
        if first[part] == part {
            first[part] = first[with];
        }
    }
    let of = |at: usize| *parts.get_index(at).expect("a part").0;
    let others = first
        .iter()
        .enumerate()
        .filter(|(part, with)| part != *with);
    others.map(|(part, &with)| (of(part), of(with))).collect()
}

/// What the keys of texts like the one at `key` have in common:
/// `quests.description` of `quests[3].description[0]`, `guide.page.text` of
/// `guide.page.text.old_mill.2`.
pub(crate) fn family(key: &str) -> String {
    let base = piece(key).map_or(key, |(line, _)| line);
    let segments = base.split(['.', '/', ':']).map(|part| numbered(part).0);
    let named = |part: &&str| !part.is_empty() && !part.chars().any(|c| c.is_ascii_digit());
    let mut segments: Vec<&str> = segments.filter(named).collect();
    match (segments.first(), segments.last()) {
        (Some(first), Some(last)) if FIELDS.contains(&last.to_lowercase().as_str()) => {
            format!("{first}.{last}")
        }
        _ => {
            segments.pop();
            segments.join(".")
        }
    }
}

/// The quest a row is of: `quests[3]` of `quests[3].tasks[0].title`, nothing
/// for the chapter's own rows.
fn quest(key: &str) -> String {
    let mut stem = String::new();
    for segment in key.split('.') {
        if !stem.is_empty() {
            stem.push('.');
        }
        stem.push_str(segment);
        // The first thing that is one of many.
        if numbered(segment).1.is_some() && !FIELDS.contains(&numbered(segment).0) {
            return stem;
        }
    }
    String::new()
}

/// Whether `key` is under a kind of thing, its name or not.
fn is_name_kind(key: &str) -> bool {
    name_key_prefix(key).is_some()
}

/// `item.create.goggles` of `item.create.goggles.tooltip.condition1`.
fn thing(key: &str) -> String {
    let mut segments = key.split('.');
    let mut thing: Vec<&str> = segments.by_ref().take(3).collect();
    // `create.item.goggles` begins with the mod, and the game's own way is
    // `attribute.name.create.reach`.
    if thing
        .first()
        .is_some_and(|first| !is_name_kind(&format!("{first}.")))
        || thing.get(1) == Some(&"name")
    {
        thing.extend(segments.next());
    }
    let whole = thing.join(".");
    if thing.len() < 3 { stem(key) } else { whole }
}

/// The reading order of the keys of a structured file, whose own order is
/// often that of the alphabet: a title before its text, line 2 before 10.
fn order(key: &str) -> Vec<(u8, String, u64)> {
    let (base, segment) = piece(key).unwrap_or((key, 0));
    let mut parts: Vec<(u8, String, u64)> = base
        .split('.')
        .map(|part| {
            let (name, index) = numbered(part);
            let rank = match name.split(':').next().unwrap_or(name) {
                "title" | "name" => 0,
                "subtitle" | "quest_subtitle" | "chapter_subtitle" => 1,
                "description" | "desc" | "quest_desc" | "text" | "landing_text" => 2,
                "tasks" | "task" => 5,
                "rewards" | "reward" => 6,
                _ => 4,
            };
            (rank, name.to_owned(), index.unwrap_or(0))
        })
        .collect();
    if segment > 0 {
        parts.push((3, String::new(), segment));
    }
    parts
}

fn file_name(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// `farmers_delight` as `farmers delight`.
fn spoken(name: &str) -> String {
    name.replace(['_', '-'], " ")
}

fn words(text: &str) -> usize {
    let seen = plain(text);
    seen.split_whitespace().count()
}

#[cfg(test)]
mod tests;
