//! A job's rows as scenes: what a player reads together goes to one
//! translator and one reviewer, in the order it is read, with what the rows
//! don't say themselves.
//!
//! A map's scan makes its own scenes. Here the rest is read from the keys of
//! a modpack's files: a quest is its title, its text and its tasks, an item
//! its name and its tooltip.

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;
use moru_core::glossary::miner::{clean_text, is_name_key, name_key_prefix};
use moru_core::handlers::Handler;
use moru_core::placeholder::plain;
use moru_core::scene::{RowRef, Scene, SceneKind};
use regex::Regex;

use crate::lane::LaneFile;

/// Rows that go into one scene, unless one quest or book entry has more.
const MAX_ROWS: usize = 30;
const MAX_NOTE_CHARS: usize = 40;

/// Every row of `files` in one scene: `known`, which a map's scan made, and
/// for the rest scenes read from the files.
pub fn scenes(files: &[LaneFile], known: &[Scene]) -> Vec<Scene> {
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
            FileScenes::of(file).read(&rows, &mut scenes);
        }
    }
    scenes
}

/// What a file is, as far as its path says.
struct FileScenes<'f> {
    file: &'f LaneFile,
    handler: Option<Handler>,
    /// `the mod create`, or the file.
    place: String,
}

/// Rows about one thing.
struct Subject<'f> {
    kind: SceneKind,
    /// The part of the key that names it.
    stem: String,
    rows: Vec<Placed<'f>>,
}

struct Placed<'f> {
    key: &'f str,
    text: &'f str,
    note: String,
}

impl<'f> FileScenes<'f> {
    fn of(file: &'f LaneFile) -> Self {
        let handler = Handler::REGISTRY
            .into_iter()
            .find(|handler| handler.name() == file.handler);
        let path = file.path.replace('\\', "/");
        let place = match path.split_once("assets/").map(|(_, rest)| rest) {
            Some(rest) => match rest.split('/').next() {
                Some(space) if space != "minecraft" => format!("the mod {space}"),
                _ => "the modpack".to_owned(),
            },
            None => format!("the file {path}"),
        };
        FileScenes {
            file,
            handler,
            place,
        }
    }

    fn read(&self, rows: &[(&'f str, &'f str)], scenes: &mut Vec<Scene>) {
        let mut subjects: IndexMap<(SceneKind, String), Vec<(&'f str, &'f str)>> = IndexMap::new();
        for &(key, text) in rows {
            let (kind, stem) = self.subject(key);
            subjects.entry((kind, stem)).or_default().push((key, text));
        }
        // A tooltip alone is the interface's, a name alone just a name.
        let mut subjects: Vec<Subject<'f>> = subjects
            .into_iter()
            .map(|((kind, stem), mut rows)| {
                let kind = match kind {
                    SceneKind::Tooltip if rows.iter().all(|(key, _)| is_name_key(key)) => {
                        SceneKind::Names
                    }
                    kind => kind,
                };
                if self.handler == Some(Handler::Language) {
                    // The mod's own order, its name first.
                    rows.sort_by_key(|(key, _)| !is_title(key));
                } else {
                    rows.sort_by_cached_key(|(key, _)| order(key));
                }
                let rows = rows
                    .into_iter()
                    .map(|(key, text)| Placed {
                        key,
                        text,
                        note: self.note(kind, key, text),
                    })
                    .collect();
                Subject { kind, stem, rows }
            })
            .collect();
        if self.handler != Some(Handler::Language) {
            subjects.sort_by_cached_key(|subject| order(&subject.stem));
        }
        let mut open: Vec<Subject<'f>> = Vec::new();
        for subject in subjects {
            let rows: usize = open.iter().map(|subject| subject.rows.len()).sum();
            let joins = open.last().is_some_and(|last| {
                last.kind == subject.kind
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

    /// The kind of the scene a key's row belongs to, and the part of the key
    /// that every row about the same thing has.
    fn subject(&self, key: &str) -> (SceneKind, String) {
        match self.handler {
            Some(Handler::World) => (SceneKind::World, stem(key)),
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
            _ if DIALOGUE_RE.is_match(key) => (SceneKind::Dialogue, stem(key)),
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
            SceneKind::Tooltip if is_name_key(key) => "name".to_owned(),
            SceneKind::Tooltip | SceneKind::Interface if words(text) <= 4 => tail(key),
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
                if let [kind] = kinds[..] {
                    let about = format!("Names of {}, each a {kind}", self.place);
                    notes.clear();
                    about
                } else {
                    format!("Names of {}", self.place)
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
            SceneKind::Quest => format!("Quests of the chapter {}", self.chapter()),
            SceneKind::Book => self.entry(&rows),
            SceneKind::Dialogue => format!(
                "What is said in {} at `{stem}`; one of these lines at a time",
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

    /// The chapter's title, or what its file is called.
    fn chapter(&self) -> String {
        let title = ["title", "name"]
            .iter()
            .find_map(|key| self.file.source.get(*key))
            .map(|title| clean_text(title));
        let name = title.unwrap_or_else(|| spoken(file_name(&self.file.path)));
        format!("\"{name}\"")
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

static ADVANCEMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[.:])advancements?[.:]").expect("advancement pattern"));
/// FTB Quests' own language tables, `quest.3A…F0.title`.
static QUEST_TABLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\.)(?:quest|task|chapter|reward|chapter_group|file)\.[0-9A-F]{8,16}\.")
        .expect("quest table pattern")
});
static DIALOGUE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)dialog(?:ue)?s?(?:[./_]|$)|conversation|(?:^|[._])(?:speech|chatter|greetings?|says?)[._]|/\d+$")
        .expect("dialogue pattern")
});
static JSONSEG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"::jsonseg\[(\d+)\]$").expect("jsonseg pattern"));
/// The number a key ends with, as `[3]`, `/3`, `.3`, `_3` or `tooltip3`.
static INDEX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*?)(?:\[|[/._:-])?(\d+)\]?$").expect("index pattern"));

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

/// `key` without its number, and the number.
fn numbered(key: &str) -> (&str, Option<u64>) {
    match INDEX_RE.captures(key) {
        Some(found) if !found[1].is_empty() => {
            let base = found.get(1).map_or(key, |base| base.as_str());
            (base, found[2].parse().ok())
        }
        _ => (key, None),
    }
}

/// The last segment without its number: `description` of
/// `quests[0].description[3]::jsonseg[1]`.
fn field(key: &str) -> String {
    let base = JSONSEG_RE.find(key).map_or(key, |seg| &key[..seg.start()]);
    let (base, _) = numbered(base);
    base.rsplit(['.', '/'])
        .next()
        .unwrap_or(base)
        .to_lowercase()
}

/// Whether the key's row names what the others are about.
fn is_title(key: &str) -> bool {
    is_name_key(key) || matches!(field(key).as_str(), "title" | "name")
}

/// What the rows of one thing have in common: the key without its number,
/// its fields and what tells `glyph_name.x` from `glyph_desc.x`.
fn stem(key: &str) -> String {
    let base = JSONSEG_RE.find(key).map_or(key, |seg| &key[..seg.start()]);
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
    // `create.item.goggles` begins with the mod.
    if thing
        .first()
        .is_some_and(|first| !is_name_kind(&format!("{first}.")))
    {
        thing.extend(segments.next());
    }
    let whole = thing.join(".");
    if thing.len() < 3 { stem(key) } else { whole }
}

/// The reading order of the keys of a structured file, whose own order is
/// often that of the alphabet: a title before its text, line 2 before 10.
fn order(key: &str) -> Vec<(u8, String, u64)> {
    let (base, segment) = match JSONSEG_RE.captures(key) {
        Some(found) => {
            let at = found.get(0).map_or(key.len(), |all| all.start());
            (&key[..at], found[1].parse().unwrap_or(0))
        }
        None => (key, 0),
    };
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

/// The end of a key, which says what a short text is for.
fn tail(key: &str) -> String {
    let mut segments: Vec<&str> = key.split('.').collect();
    while segments.len() > 2
        && matches!(
            segments[0],
            "gui" | "screen" | "text" | "tooltip" | "message" | "msg" | "container"
        )
    {
        segments.remove(0);
    }
    // The mod is in the heading.
    if segments.len() > 2 {
        segments.remove(0);
    }
    let from = segments.len().saturating_sub(3);
    let tail = segments[from..].join(".");
    match tail.char_indices().rev().nth(MAX_NOTE_CHARS) {
        Some((cut, _)) => tail[cut..].to_owned(),
        None => tail,
    }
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

// --- lines of one text --------------------------------------------------------

/// Words a line does not end with when its sentence does.
const OPEN_ENDS: [&str; 30] = [
    "a", "an", "the", "of", "to", "and", "or", "in", "on", "at", "for", "with", "from", "by", "is",
    "are", "be", "can", "will", "that", "which", "your", "you", "this", "their", "its", "into",
    "as", "if", "but",
];

/// Whether the text of `key` goes on at `next`: the next line of the same
/// field, with a sentence that one line did not have room for. A list and
/// whole sentences are lines of their own.
pub(crate) fn continues((key, text): (&str, &str), (next, more): (&str, &str)) -> bool {
    let part = |key: &'_ str| -> Option<(String, u64)> {
        let found = JSONSEG_RE.captures(key)?;
        let at = found.get(0)?.start();
        Some((key[..at].to_owned(), found[1].parse().ok()?))
    };
    // Pieces of one line in different styles.
    if let (Some((line, at)), Some((other, then))) = (part(key), part(next))
        && line == other
    {
        return then == at + 1;
    }
    let ((field, Some(at)), (other, Some(then))) = (numbered(key), numbered(next)) else {
        return false;
    };
    if field != other || then != at + 1 {
        return false;
    }
    let (text, more) = (clean_text(text), clean_text(more));
    let (Some(last), Some(first)) = (text.chars().next_back(), more.chars().next()) else {
        return false;
    };
    if matches!(
        last,
        '.' | '!' | '?' | '…' | ':' | ';' | '。' | '！' | '？' | '：' | '」' | '』' | ')' | '）'
    ) {
        return false;
    }
    let word = text.rsplit(' ').next().unwrap_or_default().to_lowercase();
    matches!(last, ',' | '、' | '，')
        || OPEN_ENDS.contains(&word.as_str())
        || first.is_lowercase()
        // Particles that lead on, where there is no case to tell.
        || text.chars().count() >= 8
            && "はがをにでとのもへ은는이가을를에의와과고며로的和与與在把".contains(last)
}

#[cfg(test)]
mod tests;
