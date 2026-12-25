//! From what a save holds to rows for translation, and back. Text that is
//! the same in many places is one row. A name that a command looks for is
//! translated in the command too, or, when one place can't follow, nowhere.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::place::brief;
use super::scan::Kind;
use super::scores::{Sidebar, one_word};
use super::sentence::{Sentence, curled, refuse, visible};
use super::slots::{Goes, Slot, Slots};
use super::text::{Answer, Answers, Board, Class, Named, NewLine, Refusal, Unit, check, worded};
use super::typed::{self, Spelling, Typing, is_word, letters_of};
use super::visit::{Found, Lane, Lost, Role, Site, SiteId};
use crate::parsers::Entries;
use crate::translated::RefusedRow;

/// Before the name of a list of rows: they are in the save, not in a file.
pub const ROWS_ROOT: &str = "level.dat!/";
/// The list whose rows are judged together: see [`conflicts`].
pub const NAMES: &str = "level.dat!/names";
/// The list of the words in pictures, which no scan has: whoever reads them
/// calls each `<picture>.<number>`, by [`MapPicture::id`].
///
/// [`MapPicture::id`]: super::pictures::MapPicture::id
pub const PICTURES: &str = "level.dat!/pictures";

/// Names the game itself gives a meaning to.
const GAME_NAMES: [&str; 5] = ["Dinnerbone", "Grumm", "jeb_", "Toast", "Johnny"];
/// Words that stand in more kinds of places than this mean the same in all
/// of them, as `Exit` does.
const MAX_MEANINGS: usize = 4;
/// How much of a command that can't be followed is told.
const TOLD_CHARS: usize = 200;

/// Why no translation is asked for a text.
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
    /// The map passes it on, and nothing says that it is only ever shown.
    Argument,
    /// It is in a data pack the world has turned off.
    Disabled,
    /// It is the name of whoever has a score, which commands go by.
    Score,
    /// Each of its letters is a picture of its own in the map's resource pack.
    Drawn,
}

impl From<Goes> for Reason {
    /// Why words that go there stay.
    fn from(goes: Goes) -> Self {
        match goes {
            Goes::Compared => Reason::Stored,
            _ => Reason::Argument,
        }
    }
}

/// A text a map keeps as it was, whatever is translated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub text: String,
    pub reason: Reason,
    /// How often it stands in the map.
    pub count: usize,
    /// One of the places, as rows are named. In a data pack that is off, the
    /// file and the line of a function.
    pub place: String,
}

/// Index into [`Plan::rows`].
pub(super) type RowId = usize;
/// A document that was read, and a text in it.
pub(super) type SiteRef = (usize, usize);

#[derive(Default)]
struct NameUse {
    /// By what has the name, in the order of [`Named`]; the same row unless
    /// a thing and someone only happen to be called the same.
    rows: [Option<RowId>; 3],
    compared: bool,
    count: usize,
}

/// One list of rows, in the order a player would meet them.
pub(super) struct LaneRows {
    pub path: String,
    pub rows: Entries,
    /// Keys taken, before a unit's own numbering.
    taken: HashSet<String>,
    /// The last number given to texts of one key.
    numbers: HashMap<String, usize>,
}

/// The texts of a unit, and the row of each that has words.
type UnitRows = Vec<(Sentence, Option<RowId>)>;

pub(super) struct Plan {
    pub lanes: Vec<LaneRows>,
    /// Each row's list and its place in it.
    rows: Vec<(usize, usize)>,
    /// Where each row is read, the first place first.
    pub places: Vec<Vec<SiteRef>>,
    names: IndexMap<String, NameUse>,
    /// The row of each name on the sidebar, and every name with a score that
    /// they have to stay apart from.
    scores: (IndexMap<String, RowId>, HashSet<String>),
    /// The rows of each unit, once for each meaning its places give it.
    units: IndexMap<Unit, Vec<UnitRows>>,
    /// The meaning of a place that doesn't have the first one.
    groups: HashMap<SiteId, usize>,
    typed: Vec<Steps>,
    spelled: Vec<Spelled>,
    /// Words that stay where they are, whatever is called like them.
    kept: Vec<SiteId>,
    /// Rows with IDs in their text, by the text without them, and those.
    shapes: HashMap<(Class, bool, String), (RowId, Vec<String>)>,
    pub left: Vec<Left>,
    /// Places with text, by what holds it.
    pub counts: BTreeMap<&'static str, usize>,
}

/// A line that commands type out, and the places that show a part of it.
struct Steps {
    unit: Unit,
    place: SiteId,
    loose: bool,
    steps: Vec<(SiteId, Unit)>,
}

/// A line that commands put together, and where each of its letters is.
struct Spelled {
    unit: Arc<Unit>,
    letters: Vec<SiteId>,
    quoted: bool,
}

/// The document something was found in.
#[derive(Debug)]
pub(super) struct Source {
    pub kind: Kind,
    /// Its name in its registry, `quest:intro`; empty outside data packs.
    pub id: String,
    /// Its path in the save, a zipped pack's member after `!/`.
    pub path: String,
}

/// What a document added, and the part of the save its rows are listed under.
pub(super) struct FoundIn {
    pub area: String,
    pub source: Source,
    pub found: Found,
}

/// Which texts are read together, for telling apart what the same words mean.
pub(super) struct Settings {
    /// The texts of each setting.
    pub members: Vec<Vec<SiteRef>>,
    pub of: HashMap<SiteRef, usize>,
}

#[derive(Clone, Copy)]
struct Placed<'f> {
    site: &'f Site,
    area: &'f str,
    /// Where in what was found.
    at: SiteRef,
}

fn lane_path(lane: Lane, area: &str) -> String {
    let name = match lane {
        Lane::Names => return NAMES.to_owned(),
        Lane::Items => return format!("{ROWS_ROOT}items"),
        Lane::Books => return format!("{ROWS_ROOT}books"),
        Lane::Level => return format!("{ROWS_ROOT}level"),
        Lane::Storage => return format!("{ROWS_ROOT}storage"),
        Lane::Resources => return format!("{ROWS_ROOT}resources"),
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
pub(super) fn source_kind(site: &Site) -> &'static str {
    match (site.unit.class, site.lane) {
        (Class::Sign(_), _) => "signs",
        (Class::Page | Class::Quill, _) => "book_pages",
        (Class::Title, Lane::Books) => "book_titles",
        (Class::Lore, _) => "item_lore",
        (Class::Name(Named::Item), _) => "item_names",
        (Class::Name(Named::Container), _) => "container_names",
        (Class::Name(Named::Entity), _) => "entity_names",
        (Class::Holder, _) => "level",
        (_, Lane::Displays) => "text_displays",
        (_, Lane::Functions) => "functions",
        (_, Lane::Advancements) => "advancements",
        (_, Lane::Dialogs) => "dialogs",
        (_, Lane::Descriptions) => "descriptions",
        (_, Lane::Level) => "level",
        (_, Lane::Storage) => "storage",
        (_, Lane::Resources) => "resources",
        _ => "command_blocks",
    }
}

/// Neighbours in the world become neighbours in the list: chunks along a
/// Z-order curve, then rows of blocks.
pub(super) fn spatial([x, y, z]: [i32; 3]) -> (u64, i32, i32, i32) {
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

/// `key`, `key~2`, `key~3`…
fn numbered(key: &str, number: usize) -> String {
    match number {
        1 => key.to_owned(),
        number => format!("{key}~{number}"),
    }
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

/// Whether a text says too little to mean the same wherever it stands: a
/// label of a word or two, a few words someone says, a name of one.
fn ambiguous(unit: &Unit) -> bool {
    let (most_words, most_letters, most_wide) = match unit.class {
        Class::Sign(_) => (2, 16, 4),
        Class::Text | Class::Chat => (4, 24, 8),
        Class::Name(_) => (1, 16, 3),
        _ => return false,
    };
    let shown = unit.shown();
    let text = visible(&shown);
    let words = text
        .split_whitespace()
        .filter(|word| word.contains(char::is_alphabetic))
        .count();
    let letters = text.chars().filter(|c| c.is_alphabetic());
    let most = if letters.clone().any(super::text::unspaced) {
        most_wide
    } else {
        most_letters
    };
    words <= most_words && letters.count() <= most
}

/// Whether a string reads as something for a person, and not as an ID.
pub(super) fn prose(text: &str) -> bool {
    let words = text.split_whitespace().filter(|word| worded(word));
    worded(text) && (words.count() > 1 || !text.is_ascii())
}

/// Whether a word looks like a name someone reads: `Mossling`, and neither
/// `intro` nor `SnowBlower`.
fn is_named(word: &str) -> bool {
    let mut chars = word.chars();
    let lower = |c: char| c.is_lowercase() || matches!(c, '\'' | '-');
    chars.next().is_some_and(char::is_uppercase) && chars.clone().count() > 1 && chars.all(lower)
}

impl Plan {
    /// `textures`: names the resource pack looks for. `blind`: some chunks
    /// can't be read.
    pub fn build(
        found: &[FoundIn],
        textures: &[Regex],
        blind: bool,
        slots: &Slots<'_>,
        sidebar: &Sidebar,
        settings: &Settings,
        (typings, spellings): (&[Typing], &[Spelling]),
    ) -> Plan {
        let mut plan = Plan {
            lanes: Vec::new(),
            rows: Vec::new(),
            places: Vec::new(),
            names: IndexMap::new(),
            scores: (IndexMap::new(), sidebar.holders.clone()),
            units: IndexMap::new(),
            groups: HashMap::new(),
            typed: Vec::new(),
            spelled: Vec::new(),
            kept: Vec::new(),
            shapes: HashMap::new(),
            left: Vec::new(),
            counts: BTreeMap::new(),
        };
        let site = |(document, index): SiteRef| &found[document].found.sites[index];
        let mut steps: HashSet<SiteRef> = HashSet::new();
        // Whose pieces can't change places, as they come one after the other.
        let mut in_order: HashSet<&Unit> = HashSet::new();
        for typing in typings {
            let whole = site(typing.whole);
            in_order.insert(&whole.unit);
            let own = typing.steps.iter().map(|at| site(*at));
            plan.typed.push(Steps {
                unit: whole.unit.clone(),
                place: whole.id,
                loose: matches!(whole.role, Role::Loose | Role::Kept),
                steps: own.map(|step| (step.id, step.unit.clone())).collect(),
            });
            steps.extend(&typing.steps);
        }
        // Words passed on that something else than a screen may get, and those
        // of them a person would miss.
        let mut unsure: Vec<Lost> = Vec::new();
        let mut told_of: Vec<(Lost, Reason)> = Vec::new();
        // What is no text of its own, as it is a part of a line.
        let mut parts: HashSet<SiteId> = HashSet::new();
        for spelling in spellings {
            for at in &spelling.letters {
                let Site { id, adds, .. } = site(*at);
                let letter = adds.as_ref().and_then(|added| added.letter.as_ref());
                let alone = letter.into_iter().flat_map(|letter| letter.alone.clone());
                parts.extend(alone.map(|number| SiteId { number, ..*id }));
            }
            let first = site(spelling.letters[0]);
            if let Some(reason) = spelling.stays {
                let lost = Lost {
                    text: spelling.unit.shown(),
                    lane: first.lane,
                    key: first.key.clone(),
                    area: found[spelling.letters[0].0].area.clone(),
                };
                told_of.push((lost, reason));
                continue;
            }
            plan.spelled.push(Spelled {
                unit: Arc::new(spelling.unit.clone()),
                letters: spelling.letters.iter().map(|at| site(*at).id).collect(),
                quoted: spelling.quoted,
            });
        }
        let mut placed: Vec<Placed<'_>> = Vec::new();
        for (document, part) in found.iter().enumerate() {
            for (index, site) in part.found.sites.iter().enumerate() {
                if matches!(site.role, Role::Scored | Role::Letter) {
                    continue;
                }
                if parts.contains(&site.id) {
                    plan.kept.push(site.id);
                    continue;
                }
                if steps.contains(&(document, index)) {
                    *plan.counts.entry(source_kind(site)).or_default() += 1;
                    continue;
                }
                if let Some(slot) = site.slot.as_ref().filter(|_| site.role == Role::Kept) {
                    let words = site.unit.plain();
                    let goes = slots.goes(slot, &words);
                    // One letter says nothing in any language.
                    let mute = letters_of(&words) == 1 && !words.contains(is_word);
                    if goes != Goes::Shown || mute {
                        plan.kept.push(site.id);
                        let lost = || Lost {
                            text: site.unit.shown(),
                            lane: site.lane,
                            key: site.key.clone(),
                            area: part.area.clone(),
                        };
                        let told = prose(&words) || (goes != Goes::Nowhere && is_named(&words));
                        if site.passed_on() && told {
                            told_of.push((lost(), goes.into()));
                        }
                        // Nothing takes a thing's data for the name of another.
                        if site.passed_on() && !matches!(slot, Slot::Own(_)) {
                            unsure.push(lost());
                        }
                        continue;
                    }
                }
                placed.push(Placed {
                    site,
                    area: &part.area,
                    at: (document, index),
                });
            }
        }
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
            .flat_map(|part| &part.found.strays)
            .chain(&unsure)
            .map(|stray| stray.text.as_str())
            .collect();
        let unread: String = found
            .iter()
            .flat_map(|part| &part.found.unread)
            .fold(String::new(), |all, one| all + &one.text + "\n");

        let heard = found.iter().flat_map(|part| &part.found.speakers);
        let heard: HashSet<&str> = heard.map(String::as_str).collect();
        // Every name, and what becomes of it.
        let mut shown: IndexMap<&str, Vec<(Placed<'_>, Named, String)>> = IndexMap::new();
        for place in &placed {
            let site = place.site;
            if let Class::Name(of) = site.unit.class
                && let Some(name) = site.unit.single()
            {
                let entry = plan.names.entry(name.to_owned()).or_default();
                entry.compared |= site.compared;
                if site.role != Role::Follows || heard.contains(name) {
                    entry.count += 1;
                    let key = site.key.clone();
                    shown.entry(name).or_default().push((*place, of, key));
                }
            }
        }
        let speakers: Vec<(Placed<'_>, String)> = placed
            .iter()
            .filter(|place| {
                matches!(place.site.unit.class, Class::Text | Class::Chat)
                    && place.site.role != Role::Follows
                    && place.site.unit.texts().any(|text| text.contains('<'))
            })
            .flat_map(|place| {
                let sentences = place.site.unit.sentences();
                let names = sentences
                    .into_iter()
                    .filter_map(|sentence| sentence.speaker().map(str::to_owned));
                names.map(|name| (*place, name)).collect::<Vec<_>>()
            })
            .collect();
        for (place, name) in &speakers {
            plan.names.entry(name.clone()).or_default().count += 1;
            let key = format!("entity.{}", super::text::slug(name));
            shown
                .entry(name)
                .or_default()
                .push((*place, Named::Entity, key));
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
        let is_name = |unit: &Unit| matches!(unit.class, Class::Name(_));
        let composite: HashSet<String> = placed
            .iter()
            .filter(|place| is_name(&place.site.unit) && place.site.unit.single().is_none())
            .map(|place| place.site.unit.plain())
            .collect();
        let looked_for: HashSet<&str> = wanted().map(|(name, _)| name.as_str()).collect();
        let reason = |name: &str, compared: bool| {
            if stuck.contains(name) || (composite.contains(name) && looked_for.contains(name)) {
                Some(Reason::Command)
            } else if mentions(&unread, name) {
                Some(Reason::UnreadCommand)
            } else if strays.contains(name) {
                Some(Reason::Stored)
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
        // A stored component or a passed word can be any of those that are
        // called so.
        let loose: HashSet<&str> = placed
            .iter()
            .filter(|place| matches!(place.site.role, Role::Loose | Role::Kept))
            .filter_map(|place| place.site.unit.single())
            .collect();
        let mut offered: Vec<(&str, String, Vec<Named>, Vec<SiteRef>)> = Vec::new();
        for (name, uses) in &shown {
            let entry = &plan.names[*name];
            if let Some(reason) = reason(name, entry.compared) {
                plan.left.push(Left {
                    text: (*name).to_owned(),
                    reason,
                    count: entry.count,
                    place: format!("{}#{}", lane_path(Lane::Names, ""), uses[0].2),
                });
                continue;
            }
            let apart = !entry.compared
                && !loose.contains(name)
                && ambiguous(&Unit::of(Class::Name(uses[0].1), name));
            // Whether it is someone, the key, and its places.
            let mut kinds: IndexMap<bool, (&str, Vec<SiteRef>)> = IndexMap::new();
            for (place, of, key) in uses {
                let kind = kinds.entry(apart && *of == Named::Entity);
                let kind = kind.or_insert_with(|| (key, Vec::new()));
                kind.1.push(place.at);
            }
            let alone = kinds.len() == 1;
            for (someone, (key, places)) in kinds {
                let mut of = Named::ALL.to_vec();
                of.retain(|of| alone || (*of == Named::Entity) == someone);
                offered.push((name, key.to_owned(), of, places));
            }
        }
        // Names that share words end up in one request.
        offered.sort_by_cached_key(|(name, ..)| (name.to_lowercase(), *name));
        for (name, key, kinds, places) in offered {
            // Commands tell these apart: two must not get one translation.
            let key = if plan.names[name].compared {
                format!("{key}{COMPARED}")
            } else {
                key
            };
            let key = plan.free_key(Lane::Names, "", &key);
            let row = plan.row(Lane::Names, "", key, name.to_owned(), &places);
            let rows = &mut plan.names[name].rows;
            for of in kinds {
                rows[of as usize] = Some(row);
            }
        }

        // Names on the sidebar, which every command has to go on using.
        for (name, line) in &sidebar.lines {
            *plan.counts.entry("level").or_default() += 1;
            let (document, index) = line.places[0];
            let site = &found[document].found.sites[index];
            let follows = line.made_up
                && !blind
                && !sidebar.is_completed(name)
                && !mentions(&unread, name)
                && !strays.iter().any(|stray| mentions(stray, name));
            if follows {
                let key = format!("{SCORE}{}{COMPARED}", super::text::slug(name));
                let key = plan.free_key(Lane::Names, "", &key);
                let words = name.replace('\u{a0}', " ");
                let row = plan.row(Lane::Names, "", key, words, &line.places);
                plan.scores.0.insert(name.clone(), row);
            } else {
                let area = &found[document].area;
                plan.left.push(Left {
                    text: name.clone(),
                    reason: Reason::Score,
                    count: line.places.len(),
                    place: format!("{}#{}", lane_path(site.lane, area), site.key),
                });
            }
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
                    && place.site.unit.class != Class::Typed
                    && !(is_name(&place.site.unit) && place.site.unit.single().is_some())
                    && !shown_units.contains(&place.site.unit)
            })
            .flat_map(|place| place.site.unit.texts())
            .filter(|text| worded(text))
            .collect();
        let mut everywhere: IndexMap<&Unit, Vec<Placed<'_>>> = IndexMap::new();
        for place in placed
            .iter()
            .filter(|place| place.site.role != Role::Follows)
        {
            let Site { unit, role, .. } = place.site;
            if let Some(name) = unit.single()
                && (is_name(unit)
                    || (matches!(role, Role::Loose | Role::Kept)
                        && plan.names.get(name).is_some_and(|name| name.count > 0)))
            {
                continue;
            }
            everywhere.entry(unit).or_default().push(*place);
        }
        for Spelling { unit, letters, .. } in spellings.iter().filter(|line| line.stays.is_none()) {
            let (document, index) = letters[0];
            let place = Placed {
                site: site(letters[0]),
                area: &found[document].area,
                at: (document, index),
            };
            *plan.counts.entry(source_kind(place.site)).or_default() += 1;
            everywhere.entry(unit).or_default().push(place);
        }
        // Two books with one title are two books.
        let mut books: HashMap<(String, SiteId), usize> = HashMap::new();
        let mut titles: HashMap<String, usize> = HashMap::new();
        let mut frozen = Vec::new();
        for (unit, places) in everywhere {
            let Site { lane, key, .. } = places[0].site;
            let texts = || unit.texts();
            let identity = matches!(unit.class, Class::Lore | Class::Title | Class::Name(_));
            // The pieces of a line in letters are no texts.
            let whole = unit.class != Class::Typed;
            let reason = if (whole && texts().any(|text| fixed.contains(text)))
                || (is_name(unit) && looked_for.contains(unit.plain().as_str()))
            {
                Some(Reason::Command)
            } else if unit.class == Class::Title && texts().any(|text| strays.contains(text)) {
                Some(Reason::Stored)
            } else if identity && texts().any(|text| worded(text) && mentions(&unread, text)) {
                Some(Reason::UnreadCommand)
            } else {
                None
            };
            if let Some(reason) = reason {
                frozen.push(Left {
                    text: unit.shown(),
                    reason,
                    count: places.len(),
                    place: format!("{}#{key}", lane_path(*lane, places[0].area)),
                });
                continue;
            }
            let groups = meanings(found, unit, &places, settings);
            let mut rows = Vec::new();
            for group in 0..=groups.iter().copied().max().unwrap_or(0) {
                let own = places.iter().zip(&groups).filter(|(_, of)| **of == group);
                let own: Vec<&Placed<'_>> = own.map(|(place, _)| place).collect();
                if group > 0 {
                    plan.groups
                        .extend(own.iter().map(|place| (place.site.id, group)));
                }
                let Site {
                    lane, key, book, ..
                } = own[0].site;
                let key = match key.split_once('.') {
                    Some((title, part)) if *lane == Lane::Books => {
                        let owner = SiteId {
                            number: *book,
                            ..own[0].site.id
                        };
                        let number = books.entry((title.to_owned(), owner)).or_insert_with(|| {
                            let last = titles.entry(title.to_owned()).or_insert(0);
                            *last += 1;
                            *last
                        });
                        format!("{}.{part}", numbered(title, *number))
                    }
                    _ => key.clone(),
                };
                let at: Vec<SiteRef> = own.iter().map(|place| place.at).collect();
                let moves = places.iter().all(|place| place.site.moves) && !in_order.contains(unit);
                rows.push(plan.unit_rows(unit, moves, *lane, own[0].area, &key, &at));
            }
            plan.units.insert(unit.clone(), rows);
        }
        plan.left.extend(frozen);
        plan.keep(&told_of, found);
        plan
    }

    /// List what stays as it is because the map does something with it that
    /// can't be followed.
    fn keep(&mut self, unsure: &[(Lost, Reason)], found: &[FoundIn]) {
        let listed: HashSet<String> = self.left.iter().map(|left| left.text.clone()).collect();
        let mut left: IndexMap<String, Left> = IndexMap::new();
        let mut keep = |text: String, reason, lost: &Lost, area: &str| {
            if listed.contains(&text) {
                return;
            }
            left.entry(text.clone())
                .or_insert_with(|| Left {
                    text,
                    reason,
                    count: 0,
                    place: format!("{}#{}", lane_path(lost.lane, area), lost.key),
                })
                .count += 1;
        };
        for (lost, reason) in unsure {
            keep(lost.text.clone(), *reason, lost, &lost.area);
        }
        for part in found {
            for (lost, reason) in &part.found.stays {
                keep(lost.text.clone(), *reason, lost, &part.area);
            }
            for lost in &part.found.strays {
                if prose(&lost.text) && !lost.text.trim_start().starts_with(['{', '[', '"']) {
                    keep(lost.text.clone(), Reason::Argument, lost, &part.area);
                }
            }
            for lost in &part.found.unread {
                let mut strings = lost.text.split('"').skip(1).step_by(2);
                if strings.any(prose) {
                    let text = brief(&lost.text, TOLD_CHARS);
                    keep(text, Reason::UnreadCommand, lost, &part.area);
                }
            }
        }
        self.left.extend(left.into_values());
    }

    /// The rows of a unit with one of its meanings. `moves`: its pieces can
    /// change places wherever it stands.
    fn unit_rows(
        &mut self,
        unit: &Unit,
        moves: bool,
        lane: Lane,
        area: &str,
        key: &str,
        places: &[SiteRef],
    ) -> UnitRows {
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
                sentence.fixed = !moves && sentence.rearranges();
                let styled = match (sentence.styled, sentence.fixed) {
                    (false, _) => "",
                    (true, false) => STYLED,
                    (true, true) => STYLED_FIXED,
                };
                let (shape, ids) = sentence.shape();
                let shape = (unit.class, sentence.fixed, shape);
                if let Some((row, theirs)) = self.shapes.get(&shape) {
                    self.places[*row].extend_from_slice(places);
                    sentence.share(theirs, ids);
                    return *row;
                }
                let text = std::mem::take(&mut sentence.text);
                let key = format!("{base}{number}{styled}");
                let row = self.row(lane, area, key, text, places);
                if !ids.is_empty() {
                    self.shapes.insert(shape, (row, ids));
                }
                row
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
            numbers: HashMap::new(),
        });
        self.lanes.len() - 1
    }

    /// `key`, or `key~2`… when another text has it already.
    fn free_key(&mut self, lane: Lane, area: &str, key: &str) -> String {
        let lane = self.lane(lane, area);
        let LaneRows { taken, numbers, .. } = &mut self.lanes[lane];
        let number = numbers.entry(key.to_owned()).or_insert(0);
        loop {
            *number += 1;
            let free = numbered(key, *number);
            if taken.insert(free.clone()) {
                return free;
            }
        }
    }

    fn row(
        &mut self,
        lane: Lane,
        area: &str,
        mut key: String,
        text: String,
        places: &[SiteRef],
    ) -> RowId {
        let lane = self.lane(lane, area);
        let rows = &mut self.lanes[lane].rows;
        while rows.contains_key(&key) {
            key.push('~');
        }
        rows.insert(key, text);
        self.rows.push((lane, rows.len() - 1));
        self.places.push(places.to_vec());
        self.rows.len() - 1
    }

    /// A row's list, key and text.
    pub fn source(&self, row: RowId) -> (&str, &str, &str) {
        let (lane, index) = self.rows[row];
        let lane = &self.lanes[lane];
        let (key, text) = lane.rows.get_index(index).expect("a planned row");
        (&lane.path, key, text)
    }

    /// The row of `key` in the list at `path`.
    pub fn row_of(&self, path: &str, key: &str) -> Option<RowId> {
        let lane = self.lanes.iter().position(|lane| lane.path == path)?;
        let index = self.lanes[lane].rows.get_index_of(key)?;
        self.rows.iter().position(|row| *row == (lane, index))
    }

    /// The row of a name on the sidebar.
    pub fn scored(&self, name: &str) -> Option<RowId> {
        self.scores.0.get(name).copied()
    }

    /// The row each piece of `unit` is from where it stands at `place`, line
    /// by line and in the order `answer` gives them. `loose` as in
    /// [`Answers::of`].
    pub fn origins(
        &self,
        unit: &Unit,
        place: SiteId,
        loose: bool,
        answer: Option<&Answer>,
    ) -> Vec<Vec<Option<RowId>>> {
        let mut rows: Vec<Vec<Option<RowId>>> = unit
            .lines
            .iter()
            .map(|line| vec![None; line.len()])
            .collect();
        let named = match unit.class {
            Class::Name(of) => Some(of),
            _ => loose.then_some(Named::Item),
        };
        let name = unit.single().and_then(|name| self.names.get(name));
        let name = name
            .zip(named)
            .and_then(|(name, of)| name.rows[of as usize]);
        let group = self.groups.get(&place).copied().unwrap_or(0);
        if name.is_some() {
            rows.iter_mut().flatten().for_each(|row| *row = name);
        } else if let Some(meanings) = self.units.get(unit)
            && let Some(own) = meanings.get(group).or(meanings.first())
        {
            for (sentence, row) in own {
                for (line, piece) in sentence.pieces(unit) {
                    rows[line][piece] = *row;
                }
            }
        }
        let Some(answer) = answer else { return rows };
        let moved = rows.iter().zip(answer).map(|(rows, new)| {
            let mut pieces = Vec::with_capacity(rows.len() + new.added.len());
            for at in 0..rows.len() {
                let row = rows[new.order.get(at).copied().unwrap_or(at)];
                pieces.push(row);
                let added = new.added.iter().filter(|(after, _)| *after == at);
                pieces.extend(added.map(|_| row));
            }
            pieces
        });
        moved.collect()
    }

    /// The translations as they go into a copy, and the rows whose
    /// translation it can't take. `unwritable` are units whose translation had
    /// no valid spelling in some place; the rest of their places keep the
    /// source with it. With `loose` those that are only too long are among
    /// both.
    pub fn answers<'t>(
        &self,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
        unwritable: &HashSet<Unit>,
        loose: bool,
    ) -> (Answers, Vec<RefusedRow>) {
        // A line with no spelling at one of its steps has none.
        let mut unwritable = Cow::Borrowed(unwritable);
        for typed in &self.typed {
            let refused = typed
                .steps
                .iter()
                .any(|(_, unit)| unwritable.contains(unit));
            if refused && !unwritable.contains(&typed.unit) {
                unwritable.to_mut().insert(typed.unit.clone());
            }
        }
        let given = |row: RowId| {
            let (path, key, source) = self.source(row);
            translated(path, key).filter(|text| *text != source)
        };
        let taken = |why: Option<Refusal>| why.is_none_or(|why| loose && why.is_length());
        let mut answers = Answers::default();
        let mut refused = Vec::new();
        let mut refuse = |row: RowId, why: Refusal| {
            let (path, key, _) = self.source(row);
            refused.push(RefusedRow {
                source_path: path.to_owned(),
                key: key.to_owned(),
                reasons: vec![why.to_string()],
            });
        };
        for (name, entry) in &self.names {
            let mut answer: [Option<String>; 3] = Default::default();
            for (kind, row) in Named::ALL.into_iter().zip(entry.rows) {
                let Some((row, text)) = row.and_then(|row| Some((row, given(row)?))) else {
                    continue;
                };
                let why = if unwritable.contains(&Unit::of(Class::Name(kind), name)) {
                    Some(Refusal::Unwritable)
                } else {
                    check(Class::Name(kind), self.source(row).2, text)
                };
                if let Some(why) = why {
                    refuse(row, why);
                }
                if taken(why) {
                    answer[kind as usize] = Some(text.to_owned());
                }
            }
            if answer.iter().any(Option::is_some) {
                answers.names.insert(name.clone(), answer);
            }
        }
        // Two names a command tells apart must stay two. Putting one back may
        // run into another, so look again until nothing collides.
        loop {
            let mut by_text: HashMap<&str, HashSet<&String>> = HashMap::new();
            for name in self.names.keys() {
                let answer = answers.names.get(name);
                for kind in Named::ALL {
                    let text = answer.and_then(|answer| answer[kind as usize].as_ref());
                    by_text
                        .entry(text.unwrap_or(name))
                        .or_default()
                        .insert(name);
                }
            }
            let collided: HashSet<String> = by_text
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
                for row in self.names[&name].rows.into_iter().flatten() {
                    refuse(row, Refusal::SameName);
                }
            }
        }
        let (rows, holders) = &self.scores;
        for (name, &row) in rows {
            let Some(text) = given(row) else { continue };
            let why = if unwritable.contains(&Unit::of(Class::Holder, name)) {
                Some(Refusal::Unwritable)
            } else {
                check(Class::Holder, self.source(row).2, text)
            };
            if let Some(why) = why {
                refuse(row, why);
            }
            if taken(why) {
                answers.holders.insert(name.clone(), one_word(text));
            }
        }
        // One name for two would add up their scores.
        while !answers.holders.is_empty() {
            let mut by_text: HashMap<&str, usize> = HashMap::new();
            for name in holders {
                let text = answers.holders.get(name).unwrap_or(name);
                *by_text.entry(text).or_default() += 1;
            }
            let shared = |text: &String| by_text.get(text.as_str()).is_some_and(|many| *many > 1);
            let collided = answers.holders.iter().filter(|(_, text)| shared(text));
            let collided: Vec<String> = collided.map(|(name, _)| name.clone()).collect();
            if collided.is_empty() {
                break;
            }
            for name in collided {
                answers.holders.remove(&name);
                refuse(rows[&name], Refusal::SameName);
            }
        }
        for (unit, meanings) in &self.units {
            let mut all = Vec::with_capacity(meanings.len());
            for sentences in meanings {
                if unwritable.contains(unit) {
                    for row in sentences.iter().filter_map(|(_, row)| *row) {
                        if given(row).is_some() {
                            refuse(row, Refusal::Unwritable);
                        }
                    }
                    continue;
                }
                let given = (&given as &dyn Fn(RowId) -> Option<&'t str>, loose);
                all.push(self.unit_answer(unit, sentences, given, &answers, &mut refuse));
            }
            if all.iter().any(Option::is_some) {
                answers.units.insert(unit.clone(), all);
            }
        }
        answers.groups.clone_from(&self.groups);
        let kept = self.kept.iter().map(|place| (*place, None));
        answers.apart.extend(kept);
        for typed in &self.typed {
            let whole = answers.of(&typed.unit, typed.place, typed.loose);
            let steps = typed::steps(&typed.unit, whole.as_ref(), &typed.steps);
            answers.apart.extend(steps);
        }
        for line in &self.spelled {
            let Some(whole) = answers.of(&line.unit, line.letters[0], false) else {
                continue;
            };
            let own = line.unit.lines.iter().flatten();
            let own = own.map(|part| part.text().unwrap_or_default());
            let texts = whole.into_iter().flat_map(|run| run.texts);
            let mut said = String::new();
            for ((at, own), text) in line.letters.iter().zip(own).zip(texts) {
                let text = match text {
                    Some(text) if line.quoted => Some(curled(&said, own, text)),
                    text => text,
                };
                said.push_str(text.as_deref().unwrap_or(own));
                if let Some(text) = text {
                    answers.letters.insert(*at, (line.unit.clone(), text));
                }
            }
        }
        refused.sort_by(|a, b| (&a.source_path, &a.key).cmp(&(&b.source_path, &b.key)));
        refused.dedup();
        (answers, refused)
    }

    /// How many rows have a translation a copy takes.
    pub fn used<'t>(
        &self,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
        refused: &[RefusedRow],
    ) -> usize {
        let refused = refused.iter().map(|row| (&*row.source_path, &*row.key));
        let refused: HashSet<(&str, &str)> = refused.collect();
        let rows = (0..self.rows.len()).map(|row| self.source(row));
        rows.filter(|&(path, key, source)| {
            translated(path, key).is_some_and(|text| text != source)
                && !refused.contains(&(path, key))
        })
        .count()
    }

    /// What a unit becomes, `None` when nothing in it changes. `refuse` hears
    /// of the rows that keep their source all the same, and with `loose` of
    /// those too long to.
    fn unit_answer<'t>(
        &self,
        unit: &Unit,
        sentences: &[(Sentence, Option<RowId>)],
        (given, loose): (&dyn Fn(RowId) -> Option<&'t str>, bool),
        answers: &Answers,
        refuse: &mut dyn FnMut(RowId, Refusal),
    ) -> Option<Answer> {
        let mut answer = unit.kept();
        for (sentence, row) in sentences {
            if let Some(row) = *row
                && let Some(text) = given(row)
            {
                let source = self.source(row).2;
                let mut fill = |loose| sentence.fill(unit, source, text, loose, &mut answer);
                if let Err(why) = fill(false) {
                    refuse(row, why);
                    if loose && why.is_length() {
                        // One that breaks more than the room keeps its source.
                        let _ = fill(true);
                    }
                }
            }
            let speaker = sentence.speaker();
            if let Some(name) = speaker.and_then(|name| answers.name(name, Named::Entity)) {
                sentence.address(unit, name, &mut answer);
            }
        }
        let kept = answer.iter().all(NewLine::is_kept);
        (!kept).then_some(answer)
    }
}

/// Which of the unit's places mean the same by it: a number for each, from 0
/// in the order they come. A few words mean something else where they stand
/// among others; whatever says more, or stands everywhere, is one text.
fn meanings(
    found: &[FoundIn],
    unit: &Unit,
    places: &[Placed<'_>],
    settings: &Settings,
) -> Vec<usize> {
    let one = vec![0; places.len()];
    if places.len() < 2 || !ambiguous(unit) {
        return one;
    }
    let mut known: IndexMap<Option<usize>, Vec<usize>> = IndexMap::new();
    for (index, place) in places.iter().enumerate() {
        let setting = settings.of.get(&place.at).copied();
        known.entry(setting).or_default().push(index);
    }
    // What is read beside it, and its places: those that share any of that
    // are one kind of place.
    let mut groups: Vec<(HashSet<&Unit>, Vec<usize>)> = Vec::new();
    let mut alone = Vec::new();
    for (setting, mut own) in known {
        let mut around: HashSet<&Unit> = setting
            .into_iter()
            .flat_map(|setting| &settings.members[setting])
            .map(|&(document, site)| &found[document].found.sites[site])
            .filter(|other| other.role != Role::Letter && other.unit != *unit)
            .map(|other| &other.unit)
            .collect();
        if around.is_empty() {
            alone.extend(own);
            continue;
        }
        let (joined, others): (Vec<_>, Vec<_>) = groups
            .into_iter()
            .partition(|(theirs, _)| !theirs.is_disjoint(&around));
        for (theirs, places) in joined {
            around.extend(theirs);
            own.extend(places);
        }
        groups = others;
        groups.push((around, own));
    }
    if groups.len() < 2 || groups.len() > MAX_MEANINGS {
        return one;
    }
    // On its own it says nothing about being another one.
    groups[0].1.extend(alone);
    groups.sort_by_key(|(_, own)| own.iter().copied().min());
    let mut of = one;
    for (number, (_, own)) in groups.into_iter().enumerate() {
        for place in own {
            of[place] = number;
        }
    }
    of
}

/// Ends the key of a row whose text has marks in it.
const STYLED: &str = ".styled";
/// Or this, when the pieces between them can't change places.
const STYLED_FIXED: &str = ".styled.fixed";
/// Ends the key of a name that commands tell apart from others.
const COMPARED: &str = ".compared";
/// Begins the key of a name on the sidebar.
const SCORE: &str = "score.";

/// Where a row stands, by its list and key, without the words the map has for
/// it: names, items and books are called by what they say.
pub(super) fn place_key<'k>(path: &str, key: &'k str) -> Cow<'k, str> {
    let lane = path.strip_prefix(ROWS_ROOT).unwrap_or_default();
    match lane {
        "names" => Cow::Borrowed(key.split('.').next().unwrap_or(key)),
        "items" | "books" => {
            let place = key.split_once('.').map_or(key, |(_, place)| place);
            // `lore~2.0001`: the second lore of a thing of this name.
            let parts = place
                .split('.')
                .map(|part| part.split('~').next().unwrap_or(part));
            Cow::Owned(parts.collect::<Vec<_>>().join("."))
        }
        _ => Cow::Borrowed(key),
    }
}

/// What a row holds, by its list and key.
pub(super) struct Holds {
    pub class: Class,
    /// It has marks.
    styled: bool,
    /// And they have to keep their order.
    fixed: bool,
}

pub(super) fn holds(path: &str, key: &str) -> Option<Holds> {
    let lane = path.strip_prefix(ROWS_ROOT)?.split('/').next()?;
    let key = key.trim_end_matches('~');
    let (key, styled, fixed) = match (key.strip_suffix(STYLED), key.strip_suffix(STYLED_FIXED)) {
        (Some(key), _) => (key, true, false),
        (None, Some(key)) => (key, true, true),
        (None, None) => (key, false, false),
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
        ("names", _) if key.starts_with(SCORE) => Class::Holder,
        ("names", _) => Class::Name(Named::Entity),
        ("items", _) => Class::Lore,
        ("books", _) => match book {
            Some("title") => Class::Title,
            Some("quill") => Class::Quill,
            _ => Class::Page,
        },
        ("signs", side) => Class::Sign(Board::of_key(side)),
        (_, "old_name") => Class::Title,
        (_, "old_prefix" | "old_suffix") => Class::Affix,
        (_, "say" | "me" | "tell" | "teammsg" | "tm" | "kick") => Class::Chat,
        (_, "words") => Class::Kept,
        (_, "typed") => Class::Typed,
        (_, "line") => Class::Line,
        _ => Class::Text,
    };
    Some(Holds {
        class,
        styled,
        fixed,
    })
}

/// Whether `path` lists rows of a map, not of a file.
pub fn is_rows(path: &str) -> bool {
    path.starts_with(ROWS_ROOT)
}

/// Why a copy of the map would keep the source instead of `text`. Rows of
/// anything else than a map are never refused here.
pub fn refusal(path: &str, key: &str, source: &str, text: &str) -> Option<Refusal> {
    let row = holds(path, key)?;
    refuse(row.class, row.styled, row.fixed, source, text)
}

/// The names in a map's list that a command could no longer tell apart, which
/// only shows with all of them. `rows` are the keys and sources of the whole
/// list, and `translated` gives each row's text, once it has one.
pub fn conflicts<'t>(
    path: &str,
    rows: impl Iterator<Item = (&'t str, &'t str)>,
    translated: impl Fn(&str) -> Option<&'t str>,
) -> Vec<(&'t str, Refusal)> {
    if path != NAMES {
        return Vec::new();
    }
    // Whoever has a score is never taken for a thing of the same name.
    let mut by_text: HashMap<(bool, &str), Vec<(&str, bool)>> = HashMap::new();
    for (key, source) in rows {
        let text = translated(key).unwrap_or(source);
        let names = by_text.entry((key.starts_with(SCORE), text)).or_default();
        names.push((key, text != source));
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
