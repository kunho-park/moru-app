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
use moru_core::glossary::miner::{clean_text, name_key_prefix};
use moru_core::handlers::Handler;
use moru_core::placeholder::{Piece, pieces, plain};
use moru_core::scene::{RowRef, Scene, SceneKind};
use regex::Regex;

use crate::graph::is_name_entry;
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
    /// The mod's ID; empty when the path does not say.
    space: String,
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
        FileScenes {
            file,
            handler,
            space,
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
            SceneKind::Tooltip if is_name_entry(key, text) => "name".to_owned(),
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
            SceneKind::Quest => format!("Quests of the chapter {}", self.chapter()),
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

/// Whether the row names what the others are about.
fn is_title(key: &str, text: &str) -> bool {
    is_name_entry(key, text) || matches!(field(key).as_str(), "title" | "name")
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
const OPEN_ENDS: [&str; 34] = [
    "a", "an", "the", "of", "to", "and", "or", "in", "on", "at", "for", "with", "from", "by", "is",
    "are", "be", "can", "will", "that", "which", "your", "you", "this", "their", "its", "our",
    "my", "his", "her", "into", "as", "if", "but",
];
const SENTENCE_ENDS: [char; 8] = ['.', '!', '?', '…', '。', '！', '？', '"'];
/// Lines a text without a full stop is cut into at most.
const MAX_LINES: usize = 12;

/// Whether the text of each row (`key, text`, in reading order) goes on in
/// the next one, the next line of the same field. A list and whole sentences
/// are lines of their own, and so are lines that each have words in a colour
/// of their own: cut anew, the colours would end up on other words.
pub fn goes_on(rows: &[(&str, &str)]) -> Vec<bool> {
    let mut on = vec![false; rows.len()];
    let mut at = 0;
    while at < rows.len() {
        // The lines of one field.
        let mut end = at + 1;
        while end < rows.len() && follows(rows[end - 1].0, rows[end].0) {
            end += 1;
        }
        if end - at > 1 {
            let lines: Vec<String> = rows[at..end].iter().map(|row| clean_text(row.1)).collect();
            for line in 0..lines.len() - 1 {
                on[at + line] = is_piece(rows[at + line].0) && is_piece(rows[at + line + 1].0)
                    || is_open(&lines[line], &lines[line + 1])
                    || is_wrapped(&lines[line..]);
            }
            let mut from = at;
            for line in at..end {
                if on[line] {
                    continue;
                }
                let text = &rows[from..=line];
                let styled = text.iter().filter(|(_, text)| has_styled_words(text));
                if !is_piece(text[0].0) && styled.count() > 1 {
                    on[from..line].fill(false);
                }
                from = line + 1;
            }
        }
        at = end;
    }
    on
}

/// Whether `next` is the line after `key`, or the next piece of its line.
fn follows(key: &str, next: &str) -> bool {
    match (JSONSEG_RE.captures(key), JSONSEG_RE.captures(next)) {
        (Some(one), Some(other)) => {
            let part = |found: &regex::Captures<'_>| {
                let at = found.get(0).map(|all| all.start());
                (at, found[1].parse::<u64>().ok())
            };
            let ((line, at), (then, piece)) = (part(&one), part(&other));
            line.map(|line| &key[..line]) == then.map(|then| &next[..then])
                && at.is_some_and(|at| piece == Some(at + 1))
        }
        (None, None) => {
            let ((field, at), (other, then)) = (numbered(key), numbered(next));
            field == other && at.is_some_and(|at| then == Some(at + 1))
        }
        _ => false,
    }
}

/// Whether the style changes within `text`.
fn has_styled_words(text: &str) -> bool {
    let (mut worded, mut coded) = (false, false);
    for piece in pieces(text) {
        match piece {
            Piece::Text(words) if !words.trim().is_empty() => {
                if coded {
                    return true;
                }
                worded = true;
            }
            Piece::Code(_) => coded = worded,
            _ => {}
        }
    }
    false
}

/// A piece of a line in its own style.
fn is_piece(key: &str) -> bool {
    JSONSEG_RE.is_match(key)
}

/// Whether nobody would stop at the end of `line`.
fn is_open(line: &str, next: &str) -> bool {
    let (Some(last), Some(first)) = (line.chars().next_back(), next.chars().next()) else {
        return false;
    };
    if SENTENCE_ENDS.contains(&last) || "：:;；」』)）".contains(last) {
        return false;
    }
    let word = line.rsplit(' ').next().unwrap_or_default().to_lowercase();
    matches!(last, ',' | '、' | '，')
        || OPEN_ENDS.contains(&word.as_str())
        || first.is_lowercase()
        // Particles that lead on, where there is no case to tell.
        || line.chars().count() >= 8
            && "はがをにでとのもへ은는이가을를에의와과고며로的和与與在把".contains(last)
}

/// Whether the first of `lines` is part of a sentence that ends in a later
/// one: lines like it, none of them an item of a list, up to a full stop.
fn is_wrapped(lines: &[String]) -> bool {
    let runs_on = |line: &str| {
        let words: Vec<&str> = line.split(' ').collect();
        let small = |word: &&&str| word.chars().next().is_some_and(char::is_lowercase);
        !line.ends_with(SENTENCE_ENDS)
            && !line.contains([':', '：', '|', '='])
            && !line.starts_with(|c: char| !c.is_alphabetic() && c != '"' && c != '“')
            && words.len() >= 3
            && words.iter().filter(small).count() * 3 >= words.len()
    };
    if !lines.first().is_some_and(|line| runs_on(line)) {
        return false;
    }
    for line in lines.iter().skip(1).take(MAX_LINES) {
        if line.ends_with(SENTENCE_ENDS) {
            return true;
        }
        if !runs_on(line) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests;
