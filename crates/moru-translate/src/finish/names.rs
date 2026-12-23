//! One name for one thing: what the job's rows call the things they name,
//! which of those reviewers want called something else or the rows do not
//! agree on, and how a line takes the name that was decided.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use moru_core::glossary::miner::{clean_text, name_key_prefix};
use moru_core::glossary::{TermOrigin, TermRule};

use super::agreed::Agreed;
use super::pass::Renaming;
use super::prompts::{Choice, Question};
use super::sheet::Sheet;
use crate::review::together::Names;
use crate::sources::StaticTerms;
use crate::terms::curate::rendering;

/// Lines a question quotes, and how much of each.
const EXAMPLES: usize = 3;
const EXAMPLE_CHARS: usize = 160;

/// What the rows call one thing, by its name in lower case.
#[derive(Debug, Default)]
pub(super) struct Naming {
    /// As the pack spells it first.
    pub name: String,
    /// Each rendering with the rows that have it, first seen first.
    pub renderings: IndexMap<String, Vec<usize>>,
}

impl Naming {
    /// The rendering most rows have, the first seen of equals.
    pub fn most(&self) -> Option<&str> {
        self.renderings
            .iter()
            .enumerate()
            .max_by_key(|(index, (_, rows))| (rows.len(), std::cmp::Reverse(*index)))
            .map(|(_, (rendering, _))| rendering.as_str())
    }
}

/// The names of the job's own rows.
#[derive(Debug, Default)]
pub(super) struct Book(IndexMap<String, Naming>);

impl Book {
    /// `text` gives what a row says now, if the game would show it.
    pub fn read<'t>(sheet: &Sheet<'_>, text: impl Fn(usize) -> Option<&'t str>) -> Book {
        let mut book = Book::default();
        for (index, row) in sheet.rows.iter().enumerate() {
            let Some(name) = &row.name else {
                continue;
            };
            let Some(called) = text(index).map(clean_text).filter(|text| !text.is_empty()) else {
                continue;
            };
            // Left as it was, a name says nothing about its translation.
            if called.eq_ignore_ascii_case(name) {
                continue;
            }
            let naming = book.0.entry(name.to_lowercase()).or_default();
            if naming.name.is_empty() {
                naming.name.clone_from(name);
            }
            naming.renderings.entry(called).or_default().push(index);
        }
        book
    }

    pub fn get(&self, name: &str) -> Option<&Naming> {
        self.0.get(&name.to_lowercase())
    }

    /// The names as rules, where nothing else covers them yet.
    pub fn rules(&self, covered: &HashSet<String>) -> Vec<TermRule> {
        self.0
            .iter()
            .filter(|(name, _)| !covered.contains(*name))
            .filter_map(|(_, naming)| {
                let target = rendering(naming.most()?)?;
                Some(TermRule::new(&naming.name, target, TermOrigin::Extracted))
            })
            .collect()
    }

    /// Names the rows themselves do not agree on.
    fn uneven(&self) -> impl Iterator<Item = &Naming> {
        self.0.values().filter(|naming| naming.renderings.len() > 1)
    }

    /// Those of them nothing else covers, and what most rows call them.
    pub fn uneven_names(&self, covered: &HashSet<String>) -> Vec<(String, String)> {
        self.uneven()
            .filter(|naming| !covered.contains(&naming.name.to_lowercase()))
            .filter_map(|naming| Some((naming.name.clone(), rendering(naming.most()?)?)))
            .collect()
    }
}

/// The names somebody has to decide: those of `wanted` that would change
/// something, and those the rows call by several names. Not the ones that
/// are settled elsewhere or were `asked` about before. What a map could not
/// tell from its other names (`together`) is no choice.
pub(super) fn questions(
    sheet: &Sheet<'_>,
    book: &Book,
    agreed: &Agreed<'_>,
    together: &Names,
    wanted: &[Renaming],
    asked: &HashSet<String>,
) -> Vec<Question> {
    struct Open {
        name: String,
        options: IndexMap<String, Vec<String>>,
    }
    let mut open: IndexMap<String, Open> = IndexMap::new();
    for renaming in wanted {
        let name = clean_text(&renaming.name);
        let (Some(wanted), false) = (rendering(&renaming.rendering), name.is_empty()) else {
            continue;
        };
        let slot = open.entry(name.to_lowercase()).or_insert_with(|| Open {
            name,
            options: IndexMap::new(),
        });
        let reasons = slot.options.entry(wanted).or_default();
        reasons.extend(renaming.reason.clone());
    }
    // A map gives equal names to different things on purpose.
    if !sheet.map {
        for naming in book.uneven() {
            open.entry(naming.name.to_lowercase())
                .or_insert_with(|| Open {
                    name: naming.name.clone(),
                    options: IndexMap::new(),
                });
        }
    }
    open.retain(|name, _| !asked.contains(name));
    if open.is_empty() {
        return Vec::new();
    }
    let mentions = mentions(sheet, open.values().map(|open| open.name.as_str()));
    open.into_iter()
        .filter_map(|(lowered, Open { name, options })| {
            let rows = mentions.get(&lowered)?;
            let naming = book.get(&lowered);
            let first = naming
                .and_then(|naming| naming.renderings.values().flatten().min())
                .or(rows.first())?;
            let key = sheet.rows[*first].key;
            if agreed.is_fixed(key, &name) {
                return None;
            }
            let mut choices: IndexMap<String, Choice> = IndexMap::new();
            let used = |rendering: &str| {
                rows.iter()
                    .filter(|&&row| {
                        let row = &sheet.rows[row];
                        row.delivered().is_some_and(|text| text.contains(rendering))
                    })
                    .count()
            };
            let now = naming
                .into_iter()
                .flat_map(|naming| naming.renderings.keys().cloned())
                .chain(agreed.settled(key, &name));
            for rendering in now {
                choices.entry(rendering.clone()).or_insert_with(|| Choice {
                    lines: used(&rendering),
                    rendering,
                    reasons: Vec::new(),
                });
            }
            let row = &sheet.rows[*first];
            let id = row.name.is_some().then(|| row.id());
            for (rendering, reasons) in options {
                if id.as_ref().is_some_and(|id| {
                    let named = std::iter::once((id, rendering.as_str()));
                    !together.conflicts(named).is_empty()
                }) {
                    continue;
                }
                choices
                    .entry(rendering.clone())
                    .or_insert_with(|| Choice {
                        lines: used(&rendering),
                        rendering,
                        reasons: Vec::new(),
                    })
                    .reasons
                    .extend(reasons);
            }
            // Everybody says the same already.
            if choices.len() < 2 {
                return None;
            }
            let examples = rows
                .iter()
                .map(|&row| &sheet.rows[row])
                .filter(|row| row.name.is_none())
                .take(EXAMPLES)
                .map(|row| {
                    let source: String = row.source().chars().take(EXAMPLE_CHARS).collect();
                    let text = row.delivered().unwrap_or("");
                    let text: String = text.chars().take(EXAMPLE_CHARS).collect();
                    format!("{source} → {text}")
                })
                .collect();
            Some(Question {
                kind: name_key_prefix(key).unwrap_or("name").to_lowercase(),
                name,
                options: choices.into_values().collect(),
                examples,
            })
        })
        .collect()
}

/// The rows whose source mentions each of `names`, by the name in lower case.
fn mentions<'n>(
    sheet: &Sheet<'_>,
    names: impl Iterator<Item = &'n str>,
) -> HashMap<String, Vec<usize>> {
    let index = StaticTerms::new(
        names
            .map(|name| TermRule::new(name, name, TermOrigin::Manual))
            .collect(),
    );
    let mut found: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, row) in sheet.rows.iter().enumerate() {
        for rule in index.select([(row.key, row.source())]) {
            found
                .entry(rule.source.to_lowercase())
                .or_default()
                .push(at);
        }
    }
    found
}

/// A name that is called something else from now on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Renamed {
    pub name: String,
    /// What lines may call it so far, the longest first.
    pub from: Vec<String>,
    pub to: String,
}

/// The renamed things a line can mention, found by its source.
pub(super) struct Renames {
    index: StaticTerms,
    by_name: HashMap<String, Renamed>,
}

impl Renames {
    pub fn new(renamed: Vec<Renamed>) -> Self {
        Renames {
            index: StaticTerms::new(
                renamed
                    .iter()
                    .map(|renamed| TermRule::new(&renamed.name, &renamed.to, TermOrigin::Extracted))
                    .collect(),
            ),
            by_name: renamed
                .into_iter()
                .map(|renamed| (renamed.name.to_lowercase(), renamed))
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// The renamed things `source` mentions.
    pub fn in_line(&self, key: &str, source: &str) -> Vec<&Renamed> {
        if self.is_empty() {
            return Vec::new();
        }
        self.index
            .select([(key, source)])
            .iter()
            .filter_map(|rule| self.by_name.get(&rule.source.to_lowercase()))
            .collect()
    }
}

/// `text` with every old rendering of `renamed` replaced, when it is clear
/// where they are. `None` when the line has none of them, or when what looks
/// like one may be something else.
pub(super) fn renamed(source: &str, text: &str, renamed: &Renamed) -> Option<String> {
    let mentioned = count(&source.to_lowercase(), &renamed.name.to_lowercase());
    for from in &renamed.from {
        // One syllable is part of too many words, and a rendering inside the
        // new one would be doubled.
        if from.chars().count() < 2 || renamed.to.contains(from.as_str()) {
            continue;
        }
        let places: Vec<usize> = text
            .match_indices(from.as_str())
            .map(|(at, _)| at)
            .filter(|&at| begins_word(text, at))
            .collect();
        if places.is_empty() || places.len() > mentioned.max(1) {
            continue;
        }
        let mut out = String::with_capacity(text.len() + renamed.to.len());
        let mut done = 0;
        for at in places {
            out.push_str(&text[done..at]);
            out.push_str(&renamed.to);
            done = at + from.len();
        }
        out.push_str(&text[done..]);
        return Some(out);
    }
    None
}

fn count(text: &str, needle: &str) -> usize {
    text.match_indices(needle).count()
}

/// Whether nothing of the same word stands before `at`.
fn begins_word(text: &str, at: usize) -> bool {
    let before = text[..at].chars().next_back();
    // A colour code's letter is no part of the word after it.
    let coded = text[..at]
        .chars()
        .rev()
        .nth(1)
        .is_some_and(|c| matches!(c, '§' | '&'));
    coded || before.is_none_or(|c| !c.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ember(from: &[&str]) -> Renamed {
        Renamed {
            name: "Ember Core".into(),
            from: from.iter().map(|from| (*from).to_owned()).collect(),
            to: "불씨 코어".into(),
        }
    }

    #[test]
    fn a_renamed_thing_is_only_replaced_where_it_surely_is() {
        let core = ember(&["잉걸불 핵", "핵"]);
        assert_eq!(
            renamed(
                "Bring me an §6Ember Core§r.",
                "§6잉걸불 핵§r을 가져오세요.",
                &core
            )
            .as_deref(),
            Some("§6불씨 코어§r을 가져오세요.")
        );
        // Twice in the line, twice in its source.
        assert_eq!(
            renamed("Ember Core? Ember Core!", "잉걸불 핵? 잉걸불 핵!", &core).as_deref(),
            Some("불씨 코어? 불씨 코어!")
        );
        // The line may say it for something else as well.
        assert_eq!(
            renamed("Ember Core", "잉걸불 핵은 잉걸불 핵이다", &core),
            None
        );
        // One syllable, inside a word, or nowhere.
        assert_eq!(renamed("Ember Core", "핵", &core), None);
        assert_eq!(renamed("Ember Core", "대잉걸불 핵", &core), None);
        assert_eq!(renamed("Ember Core", "중심부", &core), None);
        // Replacing a part of the new name would double the rest.
        assert_eq!(renamed("Ember Core", "불씨", &ember(&["불씨"])), None);
    }

    #[test]
    fn the_rendering_most_rows_have_names_a_thing() {
        let mut naming = Naming::default();
        for (row, rendering) in ["핵", "코어", "코어", "핵"].into_iter().enumerate() {
            naming
                .renderings
                .entry(rendering.to_owned())
                .or_default()
                .push(row);
        }
        assert_eq!(naming.most(), Some("핵"));
        naming.renderings["코어"].push(9);
        assert_eq!(naming.most(), Some("코어"));
    }
}
