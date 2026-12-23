//! Who has a score. A map gives scores to names nobody has, to count with,
//! and to write on the sidebar: there the name stands beside its number.
//! https://minecraft.wiki/w/Scoreboard

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use super::place::order;
use super::plan::{FoundIn, SiteRef};
use super::scan::Kind;
use super::slots::Slots;
use super::text::worded;
use super::visit::Site;

/// What becomes of someone's score at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Does {
    /// It is given, which puts the name on the lists that show it.
    Gives,
    /// The lists get a text for the name.
    Covers,
    /// Whoever it is joins or leaves a team.
    Joins,
    /// It is read, or taken away.
    Asks,
}

/// Someone's score at a place in the map.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Score {
    /// Empty where nothing says which.
    pub objective: String,
    pub does: Does,
}

/// A name players read on the sidebar, or the macro that puts it together.
pub(super) struct Line {
    /// Every place that names it, the one that tells most about it first.
    pub places: Vec<SiteRef>,
    /// Whether it is no player's, as far as the map tells.
    pub made_up: bool,
}

#[derive(Default)]
pub(super) struct Sidebar {
    pub lines: IndexMap<String, Line>,
    /// Every name with a score, wherever it shows.
    pub holders: HashSet<String>,
    /// Names a macro completes: `Kills_$(team)`.
    completed: Vec<String>,
}

impl Sidebar {
    pub fn of(found: &[FoundIn], slots: &Slots<'_>) -> Self {
        let shown: HashSet<&str> = found
            .iter()
            .flat_map(|part| &part.found.sidebar)
            .map(String::as_str)
            .collect();
        if shown.is_empty() {
            return Self::default();
        }
        // Words that go somewhere a macro may take them from.
        let passed: HashSet<&str> = found
            .iter()
            .flat_map(|part| {
                let kept = part.found.sites.iter().filter(|site| site.passed_on());
                let strays = part.found.strays.iter().map(|stray| stray.text.as_str());
                kept.filter_map(|site| site.unit.single()).chain(strays)
            })
            .collect();
        let may_be = |pattern: &str, word: &str| {
            pattern == word
                || (pattern.contains("$(")
                    && completes(pattern, word).unwrap_or_else(|| passed.contains(word)))
        };
        let shows = |objective: &str| {
            shown.contains(objective)
                || shown
                    .iter()
                    .any(|shown| may_be(shown, objective) || may_be(objective, shown))
        };
        let mut uses: IndexMap<&str, Vec<(SiteRef, &Site, &Score)>> = IndexMap::new();
        let mut sidebar = Sidebar::default();
        // What only a macro gives a score, by a part of the name or as it is.
        let mut given: IndexMap<&str, Vec<SiteRef>> = IndexMap::new();
        for (document, part) in found.iter().enumerate() {
            for (index, site) in part.found.sites.iter().enumerate() {
                let at = (document, index);
                let Some(name) = site.unit.single() else {
                    continue;
                };
                if let Some(score) = &site.score {
                    if !name.contains("$(") {
                        uses.entry(name).or_default().push((at, site, score));
                        continue;
                    }
                    sidebar.completed.push(name.to_owned());
                    if score.does == Does::Gives && shows(&score.objective) {
                        given.entry(name).or_default().push(at);
                    }
                } else if let Some(slot) = &site.slot
                    && on_a_list(name)
                    && slots.holds_score(slot, shows)
                {
                    given.entry(name).or_default().push(at);
                }
            }
        }
        let mut known: HashMap<&str, bool> = HashMap::new();
        for (name, mut uses) in uses {
            sidebar.holders.insert(name.to_owned());
            let covered = |objective: &str| {
                uses.iter()
                    .any(|(_, _, score)| score.does == Does::Covers && score.objective == objective)
            };
            let on = uses.iter().any(|(_, _, score)| {
                let objective = score.objective.as_str();
                score.does == Does::Gives
                    && !covered(objective)
                    && *known.entry(objective).or_insert_with(|| shows(objective))
            });
            if !on {
                continue;
            }
            // Its team may have the rest of the line.
            uses.sort_by_key(|((document, _), _, score)| {
                let file = found[*document].source.kind == Kind::Scoreboard;
                match score.does {
                    Does::Joins if file => 0,
                    Does::Joins => 1,
                    Does::Gives if !file => 2,
                    Does::Gives => 3,
                    _ => 4,
                }
            });
            let said = |(_, site, _): &(SiteRef, &Site, &Score)| order(&site.trail).is_some();
            let line = Line {
                made_up: !could_be_a_player(name) || uses.iter().any(said),
                places: uses.into_iter().map(|(at, ..)| at).collect(),
            };
            sidebar.lines.insert(name.to_owned(), line);
        }
        for (name, places) in given {
            let line = Line {
                places,
                made_up: false,
            };
            sidebar.lines.entry(name.to_owned()).or_insert(line);
        }
        sidebar
    }

    /// Whether the name at `at` is told of there.
    pub fn stands_at(&self, at: SiteRef, site: &Site) -> bool {
        let line = site.unit.single().and_then(|name| self.lines.get(name));
        line.is_some_and(|line| line.places[0] == at)
    }

    /// Whether a command writes `name` in parts.
    pub fn is_completed(&self, name: &str) -> bool {
        let mut completed = self.completed.iter();
        completed.any(|pattern| completes(pattern, name) == Some(true))
    }
}

/// Whether a macro can make `word` from `pattern`; `None` when nothing of the
/// word is in the pattern.
fn completes(pattern: &str, word: &str) -> Option<bool> {
    let mut parts = pattern.split("$(");
    let first = parts.next().unwrap_or_default();
    let mut parts: Vec<&str> = parts
        .map(|part| part.split_once(')').map_or("", |(_, rest)| rest))
        .collect();
    let last = parts.pop()?;
    if first.is_empty() && last.is_empty() && parts.iter().all(|part| part.is_empty()) {
        return None;
    }
    let inside = word
        .strip_prefix(first)
        .and_then(|rest| rest.strip_suffix(last));
    let mut rest = match inside {
        Some(inside) => inside,
        None => return Some(false),
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return Some(false),
        }
    }
    Some(true)
}

/// Whether an account can have this name.
fn could_be_a_player(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Whether `name` is an account's by its looks, `miner_64` or `RedMiner`: one
/// that is the same in every language. A plain word can be anybody's.
pub(super) fn is_account(name: &str) -> bool {
    let capital = |b: u8| b.is_ascii_uppercase();
    could_be_a_player(name)
        && (name.bytes().any(|b| b.is_ascii_digit() || b == b'_')
            || (name.bytes().skip(1).any(capital) && !name.bytes().all(capital)))
}

/// Whether a list would show `name` as words: `#` keeps it off, and a mob is
/// there by its UUID.
pub(super) fn on_a_list(name: &str) -> bool {
    let is_uuid = name.len() == 36
        && name.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    !name.starts_with(['#', '@']) && !is_uuid && worded(name)
}

/// `name` as a command writes it, which ends a word at a space.
pub(super) fn one_word(name: &str) -> String {
    name.trim().replace(' ', "\u{a0}")
}
