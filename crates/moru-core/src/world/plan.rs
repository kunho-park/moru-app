//! From what a save holds to rows for translation, and back. Text that is
//! the same in many places is one row. A name that a command looks for is
//! translated in the command too, or, when one place can't follow, nowhere.

use std::collections::{BTreeMap, HashMap, HashSet};

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::sentence::{Sentence, refuse, visible};
use super::text::{Answer, Answers, Board, Class, Refusal, Unit, check, worded};
use super::visit::{Found, Lane, Role, Site};
use crate::parsers::Entries;

/// Before the name of a list of rows: they are in the save, not in a file.
pub const ROWS_ROOT: &str = "level.dat!/";

/// Names the game itself gives a meaning to.
const GAME_NAMES: [&str; 5] = ["Dinnerbone", "Grumm", "jeb_", "Toast", "Johnny"];

/// Why text stays in the source language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A command looks for it where the other language can't be written.
    Command,
    /// A command that can't be followed mentions it.
    UnreadCommand,
    /// The map stores or passes the same words, maybe to compare them.
    Stored,
    /// The map's resource pack gives things with this name another look.
    Texture,
    /// Part of the map can't be read, and it may be there too.
    UnreadChunks,
    /// The game does something of its own for this name.
    Game,
    /// The translation can't be used: it doesn't fit, or breaks something.
    Refused,
    /// There is no translation yet.
    Untranslated,
}

/// A text a translated map keeps as it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub text: String,
    pub reason: Reason,
    /// The translation's faults, a line each, for [`Reason::Refused`].
    pub detail: Option<String>,
    /// How often it stands in the map.
    pub count: usize,
    /// One of the places, as rows are named.
    pub place: String,
}

/// Index into [`Plan::rows`].
type RowId = usize;

struct UnitUse {
    /// Its texts, and the row of each that has words.
    sentences: Vec<(Sentence, Option<RowId>)>,
    count: usize,
}

#[derive(Default)]
struct NameUse {
    row: Option<RowId>,
    compared: bool,
    count: usize,
}

/// One list of rows, in the order a player would meet them.
pub(super) struct LaneRows {
    pub path: String,
    pub rows: Entries,
    /// Keys taken, before a unit's own numbering.
    taken: HashSet<String>,
}

pub(super) struct Plan {
    pub lanes: Vec<LaneRows>,
    /// Each row's list and its place in it.
    rows: Vec<(usize, usize)>,
    names: IndexMap<String, NameUse>,
    units: IndexMap<Unit, UnitUse>,
    pub left: Vec<Left>,
    /// Places with text, by what holds it.
    pub counts: BTreeMap<&'static str, usize>,
}

/// What a document added, and the part of the save its rows are listed under.
pub(super) struct FoundIn {
    pub area: String,
    pub found: Found,
}

struct Placed<'f> {
    site: &'f Site,
    area: &'f str,
    /// The document, so its books stay apart from another's.
    document: usize,
}

fn lane_path(lane: Lane, area: &str) -> String {
    let name = match lane {
        Lane::Names => return format!("{ROWS_ROOT}names"),
        Lane::Items => return format!("{ROWS_ROOT}items"),
        Lane::Books => return format!("{ROWS_ROOT}books"),
        Lane::Level => return format!("{ROWS_ROOT}level"),
        Lane::Storage => return format!("{ROWS_ROOT}storage"),
        Lane::Signs => "signs",
        Lane::Displays => "displays",
        Lane::Commands => "commands",
        Lane::Functions => "functions",
        Lane::Advancements => "advancements",
        Lane::Dialogs => "dialogs",
        Lane::Descriptions => "descriptions",
    };
    format!("{ROWS_ROOT}{name}/{area}")
}

/// What a report counts a place as.
fn source_kind(site: &Site) -> &'static str {
    match (site.unit.class, site.lane) {
        (Class::Sign(_), _) => "signs",
        (Class::Page | Class::Quill, _) => "book_pages",
        (Class::Title, Lane::Books) => "book_titles",
        (Class::Lore, _) => "item_lore",
        (Class::Name, _) if site.key.starts_with("item.") => "item_names",
        (Class::Name, _) if site.key.starts_with("container.") => "container_names",
        (Class::Name, _) => "entity_names",
        (_, Lane::Displays) => "text_displays",
        (_, Lane::Functions) => "functions",
        (_, Lane::Advancements) => "advancements",
        (_, Lane::Dialogs) => "dialogs",
        (_, Lane::Descriptions) => "descriptions",
        (_, Lane::Level) => "level",
        (_, Lane::Storage) => "storage",
        _ => "command_blocks",
    }
}

/// Neighbours in the world become neighbours in the list: chunks along a
/// Z-order curve, then rows of blocks.
fn spatial([x, y, z]: [i32; 3]) -> (u64, i32, i32, i32) {
    let spread = |value: i32| {
        let mut bits = u64::from((value >> 4) as u32 ^ 0x8000_0000);
        for (shift, mask) in [
            (16, 0x0000_FFFF_0000_FFFF),
            (8, 0x00FF_00FF_00FF_00FF),
            (4, 0x0F0F_0F0F_0F0F_0F0F),
            (2, 0x3333_3333_3333_3333),
            (1, 0x5555_5555_5555_5555u64),
        ] {
            bits = (bits | (bits << shift)) & mask;
        }
        bits
    };
    (spread(x) | (spread(z) << 1), y, z, x)
}

/// Whether `text` stands in `among` as words of its own.
fn mentions(among: &str, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    among.match_indices(text).any(|(at, _)| {
        edge(among[..at].chars().next_back()) && edge(among[at + text.len()..].chars().next())
    })
}

impl Plan {
    /// `textures`: names the resource pack looks for. `blind`: some chunks
    /// can't be read.
    pub fn build(found: &[FoundIn], textures: &[Regex], blind: bool) -> Plan {
        let mut plan = Plan {
            lanes: Vec::new(),
            rows: Vec::new(),
            names: IndexMap::new(),
            units: IndexMap::new(),
            left: Vec::new(),
            counts: BTreeMap::new(),
        };
        let mut placed: Vec<Placed<'_>> = found
            .iter()
            .enumerate()
            .flat_map(|(document, part)| {
                part.found.sites.iter().map(move |site| Placed {
                    site,
                    area: &part.area,
                    document,
                })
            })
            .collect();
        placed
            .sort_by_cached_key(|place| (place.site.lane, place.area, place.site.at.map(spatial)));
        for place in placed
            .iter()
            .filter(|place| place.site.role != Role::Follows)
        {
            *plan.counts.entry(source_kind(place.site)).or_default() += 1;
        }

        let wanted = || found.iter().flat_map(|part| &part.found.wanted);
        let strays: HashSet<&str> = found
            .iter()
            .flat_map(|part| part.found.strays.iter().map(String::as_str))
            .collect();
        let unread: String = found
            .iter()
            .flat_map(|part| &part.found.unread)
            .fold(String::new(), |all, one| all + one + "\n");

        // Every name, and what becomes of it.
        let mut shown: IndexMap<String, (&Placed<'_>, String)> = IndexMap::new();
        for place in &placed {
            let site = place.site;
            if site.unit.class == Class::Name
                && let Some(name) = site.unit.single()
            {
                let entry = plan.names.entry(name.to_owned()).or_default();
                entry.compared |= site.compared;
                if site.role != Role::Follows {
                    entry.count += 1;
                    if !shown.contains_key(name) {
                        shown.insert(name.to_owned(), (place, site.key.clone()));
                    }
                }
            }
        }
        for place in &placed {
            let Site { unit, role, .. } = place.site;
            if !matches!(unit.class, Class::Text | Class::Chat)
                || *role == Role::Follows
                || !unit.texts().any(|text| text.contains('<'))
            {
                continue;
            }
            for sentence in unit.sentences() {
                if let Some(name) = sentence.speaker() {
                    plan.names.entry(name.to_owned()).or_default().count += 1;
                    let key = || (place, format!("entity.{}", super::text::slug(name)));
                    shown.entry(name.to_owned()).or_insert_with(key);
                }
            }
        }
        let mut stuck: HashSet<&str> = HashSet::new();
        for (name, writable) in wanted() {
            match plan.names.get_mut(name.as_str()) {
                Some(entry) if *writable => entry.compared = true,
                _ if !writable => {
                    stuck.insert(name);
                }
                _ => {}
            }
        }
        // A name in more than one piece can't be put into a selector.
        let composite: HashSet<String> = placed
            .iter()
            .filter(|place| {
                place.site.unit.class == Class::Name && place.site.unit.single().is_none()
            })
            .map(|place| place.site.unit.plain())
            .collect();
        let looked_for: HashSet<&str> = wanted().map(|(name, _)| name.as_str()).collect();
        let reason = |name: &str, compared: bool| {
            if stuck.contains(name) || (composite.contains(name) && looked_for.contains(name)) {
                Some(Reason::Command)
            } else if strays.contains(name) {
                Some(Reason::Stored)
            } else if mentions(&unread, name) {
                Some(Reason::UnreadCommand)
            } else if textures.iter().any(|texture| texture.is_match(name)) {
                Some(Reason::Texture)
            } else if blind && compared {
                Some(Reason::UnreadChunks)
            } else if GAME_NAMES.contains(&name) {
                Some(Reason::Game)
            } else {
                None
            }
        };
        let mut offered: Vec<(&str, String)> = Vec::new();
        for (name, (_, key)) in &shown {
            let entry = &plan.names[name.as_str()];
            match reason(name, entry.compared) {
                Some(reason) => plan.left.push(Left {
                    text: name.clone(),
                    reason,
                    detail: None,
                    count: entry.count,
                    place: format!("{}#{key}", lane_path(Lane::Names, "")),
                }),
                None => offered.push((name, key.clone())),
            }
        }
        // Names that share words end up in one request.
        offered.sort_by_cached_key(|(name, _)| (name.to_lowercase(), *name));
        for (name, key) in offered {
            // Commands tell these apart: two must not get one translation.
            let key = if plan.names[name].compared {
                format!("{key}{COMPARED}")
            } else {
                key
            };
            let key = plan.free_key(Lane::Names, "", &key);
            let row = plan.row(Lane::Names, "", key, name.to_owned());
            plan.names[name].row = Some(row);
        }

        // Text a command compares and never shows stays, wherever it stands.
        let shown_units: HashSet<&Unit> = placed
            .iter()
            .filter(|place| place.site.role != Role::Follows)
            .map(|place| &place.site.unit)
            .collect();
        let fixed: HashSet<&str> = placed
            .iter()
            .filter(|place| {
                place.site.compared
                    && place.site.role == Role::Follows
                    && !(place.site.unit.class == Class::Name && place.site.unit.single().is_some())
                    && !shown_units.contains(&place.site.unit)
            })
            .flat_map(|place| place.site.unit.texts())
            .filter(|text| worded(text))
            .collect();
        let mut frozen: IndexMap<&Unit, (Reason, usize, String)> = IndexMap::new();
        let mut books: HashMap<String, (usize, usize)> = HashMap::new();
        for place in placed
            .iter()
            .filter(|place| place.site.role != Role::Follows)
        {
            let Site {
                unit,
                lane,
                key,
                role,
                book,
                ..
            } = place.site;
            if let Some(name) = unit.single()
                && (unit.class == Class::Name
                    || (*role == Role::Loose
                        && plan.names.get(name).is_some_and(|name| name.count > 0)))
            {
                continue;
            }
            if let Some(known) = plan.units.get_mut(unit) {
                known.count += 1;
                continue;
            }
            if let Some((_, count, _)) = frozen.get_mut(unit) {
                *count += 1;
                continue;
            }
            let texts = || unit.texts();
            let identity = matches!(unit.class, Class::Lore | Class::Title | Class::Name);
            let reason = if texts().any(|text| fixed.contains(text))
                || (unit.class == Class::Name && looked_for.contains(unit.plain().as_str()))
            {
                Some(Reason::Command)
            } else if unit.class == Class::Title && texts().any(|text| strays.contains(text)) {
                Some(Reason::Stored)
            } else if identity && texts().any(|text| worded(text) && mentions(&unread, text)) {
                Some(Reason::UnreadCommand)
            } else {
                None
            };
            let path = lane_path(*lane, place.area);
            if let Some(reason) = reason {
                frozen.insert(unit, (reason, 1, format!("{path}#{key}")));
                continue;
            }
            // Two books with one title are two books.
            let key = match key.split_once('.') {
                Some((title, part)) if *lane == Lane::Books => {
                    let owner = (place.document, *book);
                    let mut name = title.to_owned();
                    let mut number = 1;
                    while *books.entry(name.clone()).or_insert(owner) != owner {
                        number += 1;
                        name = format!("{title}~{number}");
                    }
                    format!("{name}.{part}")
                }
                _ => key.clone(),
            };
            let sentences = plan.unit_rows(unit, *lane, place.area, &key);
            plan.units.insert(
                unit.clone(),
                UnitUse {
                    sentences,
                    count: 1,
                },
            );
        }
        plan.left.extend(
            frozen
                .into_iter()
                .map(|(unit, (reason, count, place))| Left {
                    text: unit.shown(),
                    reason,
                    detail: None,
                    count,
                    place,
                }),
        );
        plan
    }

    /// The rows of a unit met for the first time.
    fn unit_rows(
        &mut self,
        unit: &Unit,
        lane: Lane,
        area: &str,
        key: &str,
    ) -> Vec<(Sentence, Option<RowId>)> {
        let base = self.free_key(lane, area, key);
        let sentences = unit.sentences();
        let many = sentences
            .iter()
            .filter(|sentence| sentence.worded())
            .count()
            > 1;
        let mut number = 0;
        let mut rows = Vec::with_capacity(sentences.len());
        for mut sentence in sentences {
            let row = sentence.worded().then(|| {
                number += 1;
                let number = if many {
                    format!(".{number:04}")
                } else {
                    String::new()
                };
                let styled = if sentence.styled { STYLED } else { "" };
                let text = std::mem::take(&mut sentence.text);
                self.row(lane, area, format!("{base}{number}{styled}"), text)
            });
            rows.push((sentence, row));
        }
        rows
    }

    fn lane(&mut self, lane: Lane, area: &str) -> usize {
        let path = lane_path(lane, area);
        // Rows come lane by lane, so the last one is nearly always it.
        if let Some(index) = self.lanes.iter().rposition(|lane| lane.path == path) {
            return index;
        }
        self.lanes.push(LaneRows {
            path,
            rows: Entries::new(),
            taken: HashSet::new(),
        });
        self.lanes.len() - 1
    }

    /// `key`, or `key~2`… when another text has it already.
    fn free_key(&mut self, lane: Lane, area: &str, key: &str) -> String {
        let lane = self.lane(lane, area);
        let taken = &mut self.lanes[lane].taken;
        let mut free = key.to_owned();
        let mut number = 1;
        while !taken.insert(free.clone()) {
            number += 1;
            free = format!("{key}~{number}");
        }
        free
    }

    fn row(&mut self, lane: Lane, area: &str, mut key: String, text: String) -> RowId {
        let lane = self.lane(lane, area);
        let rows = &mut self.lanes[lane].rows;
        while rows.contains_key(&key) {
            key.push('~');
        }
        rows.insert(key, text);
        self.rows.push((lane, rows.len() - 1));
        self.rows.len() - 1
    }

    fn source(&self, row: RowId) -> (&str, &str, &str) {
        let (lane, index) = self.rows[row];
        let lane = &self.lanes[lane];
        let (key, text) = lane.rows.get_index(index).expect("a planned row");
        (&lane.path, key, text)
    }

    /// The translations as they go into a copy, and what stays out of it.
    /// `refused` are units whose translation had no valid spelling in some
    /// place; the rest of their places keep the source with it.
    pub fn answers<'t>(
        &self,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
        refused: &HashSet<Unit>,
    ) -> (Answers, Vec<Left>) {
        let mut answers = Answers::default();
        let mut left = Vec::new();
        let mut leave = |row: RowId, text: String, why: Option<Refusal>, count: usize| {
            let (path, key, _) = self.source(row);
            left.push(Left {
                text,
                reason: if why.is_some() {
                    Reason::Refused
                } else {
                    Reason::Untranslated
                },
                detail: why.map(|why| why.to_string()),
                count,
                place: format!("{path}#{key}"),
            });
        };
        for (name, entry) in &self.names {
            let Some(row) = entry.row else { continue };
            let (path, key, source) = self.source(row);
            let Some(text) = translated(path, key) else {
                leave(row, name.clone(), None, entry.count);
                continue;
            };
            let why = if refused.contains(&Unit::of(Class::Name, name)) {
                Some(Refusal::Unwritable)
            } else {
                check(Class::Name, source, text)
            };
            if why.is_some() {
                leave(row, name.clone(), why, entry.count);
            } else if text != source {
                answers.names.insert(name.clone(), text.to_owned());
            }
        }
        // Two names a command tells apart must stay two. Putting one back may
        // run into another, so look again until nothing collides.
        loop {
            let mut by_text: HashMap<&str, Vec<&String>> = HashMap::new();
            for name in self.names.keys() {
                let text = answers.names.get(name).unwrap_or(name);
                by_text.entry(text).or_default().push(name);
            }
            let collided: Vec<String> = by_text
                .into_values()
                .filter(|names| {
                    names.len() > 1 && names.iter().any(|name| self.names[*name].compared)
                })
                .flatten()
                .filter(|name| answers.names.contains_key(*name))
                .cloned()
                .collect();
            if collided.is_empty() {
                break;
            }
            for name in collided {
                answers.names.remove(&name);
                let entry = &self.names[&name];
                if let Some(row) = entry.row {
                    leave(row, name, Some(Refusal::SameName), entry.count);
                }
            }
        }
        for (unit, UnitUse { sentences, count }) in &self.units {
            if refused.contains(unit) {
                if let Some(row) = sentences.iter().find_map(|(_, row)| *row) {
                    leave(row, unit.shown(), Some(Refusal::Unwritable), *count);
                }
                continue;
            }
            let (answer, kept) = self.unit_answer(unit, sentences, translated, &answers);
            if let Some(answer) = answer {
                answers.units.insert(unit.clone(), answer);
            }
            for (row, why) in kept {
                let text = visible(self.source(row).2).into_owned();
                leave(row, text, why, *count);
            }
        }
        left.sort_by(|a, b| a.place.cmp(&b.place));
        (answers, left)
    }

    /// What a unit becomes, `None` when nothing in it changes, and the rows
    /// that keep their source with the reason.
    #[allow(clippy::type_complexity)]
    fn unit_answer<'t>(
        &self,
        unit: &Unit,
        sentences: &[(Sentence, Option<RowId>)],
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
        answers: &Answers,
    ) -> (Option<Answer>, Vec<(RowId, Option<Refusal>)>) {
        let mut answer = unit.kept();
        let mut kept = Vec::new();
        for (sentence, row) in sentences {
            if let Some(row) = *row {
                let (path, key, source) = self.source(row);
                match translated(path, key) {
                    Some(text) => {
                        if let Err(why) = sentence.fill(unit, source, text, &mut answer) {
                            kept.push((row, Some(why)));
                        }
                    }
                    None => kept.push((row, None)),
                }
            }
            if let Some(name) = sentence.speaker().and_then(|name| answers.name(name)) {
                sentence.address(unit, name, &mut answer);
            }
        }
        let changed = answer.iter().flatten().any(Option::is_some);
        (changed.then_some(answer), kept)
    }
}

/// Ends the key of a row whose text has marks in it.
const STYLED: &str = ".styled";
/// Ends the key of a name that commands tell apart from others.
const COMPARED: &str = ".compared";

/// What a row holds, by its list and key, and whether it has marks.
fn class_of(path: &str, key: &str) -> Option<(Class, bool)> {
    let lane = path.strip_prefix(ROWS_ROOT)?.split('/').next()?;
    let key = key.trim_end_matches('~');
    let (key, styled) = match key.strip_suffix(STYLED) {
        Some(key) => (key, true),
        None => (key, false),
    };
    let key = match key.rsplit_once('.') {
        Some((base, number)) if number.len() == 4 && number.bytes().all(|b| b.is_ascii_digit()) => {
            base
        }
        _ => key,
    };
    // Everything before is what the map calls it.
    let mut parts = key
        .split('.')
        .map(|part| part.split('~').next().unwrap_or(part));
    let book = parts.clone().nth(1);
    let class = match (lane, parts.next_back()?) {
        (_, "hover") => Class::Text,
        ("names", _) => Class::Name,
        ("items", _) => Class::Lore,
        ("books", _) => match book {
            Some("title") => Class::Title,
            Some("quill") => Class::Quill,
            _ => Class::Page,
        },
        ("signs", side) => Class::Sign(Board::of_key(side)),
        (_, "old_name") => Class::Title,
        (_, "old_prefix" | "old_suffix") => Class::Affix,
        (_, "say" | "me" | "tell" | "teammsg" | "tm") => Class::Chat,
        _ => Class::Text,
    };
    Some((class, styled))
}

/// Whether `path` lists rows of a map, not of a file.
pub fn is_rows(path: &str) -> bool {
    path.starts_with(ROWS_ROOT)
}

/// Why a copy of the map would keep the source instead of `text`. Rows of
/// anything else than a map are never refused here.
pub fn refusal(path: &str, key: &str, source: &str, text: &str) -> Option<Refusal> {
    let (class, styled) = class_of(path, key)?;
    refuse(class, styled, source, text)
}

/// The names in a map's list that a command could no longer tell apart, which
/// only shows with all of them. `rows` are the keys and sources of the whole
/// list, and `translated` gives each row's text, once it has one.
pub fn conflicts<'t>(
    path: &str,
    rows: impl Iterator<Item = (&'t str, &'t str)>,
    translated: impl Fn(&str) -> Option<&'t str>,
) -> Vec<(&'t str, Refusal)> {
    if path.strip_prefix(ROWS_ROOT) != Some("names") {
        return Vec::new();
    }
    let mut by_text: HashMap<&str, Vec<(&str, bool)>> = HashMap::new();
    for (key, source) in rows {
        let text = translated(key).unwrap_or(source);
        by_text.entry(text).or_default().push((key, text != source));
    }
    let compared = |(key, _): &(&str, bool)| {
        key.split('~')
            .next()
            .is_some_and(|key| key.ends_with(COMPARED))
    };
    let mut same: Vec<&str> = by_text
        .into_values()
        .filter(|names| names.len() > 1 && names.iter().any(compared))
        .flatten()
        .filter_map(|(key, changed)| changed.then_some(key))
        .collect();
    same.sort_unstable();
    same.into_iter()
        .map(|key| (key, Refusal::SameName))
        .collect()
}
