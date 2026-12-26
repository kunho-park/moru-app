//! One name for one thing: what the job's rows call the things they name,
//! which of those reviewers want called something else or the rows do not
//! agree on, and how a line takes the name that was decided.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use moru_core::glossary::miner::clean_text;
use moru_core::glossary::one_word::confined;
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::quality::{self, Mention, says};

use super::agreed::Agreed;
use super::pass::{Declined, Renaming};
use super::sheet::{Sheet, Thing};
use crate::review::together::Names;
use crate::sources::StaticTerms;
use crate::terms::curate::rendering;
use crate::terms::desk::kind_scope;
use crate::terms::propose::namespace;

/// Lines a question quotes, and how much of each.
const EXAMPLES: usize = 3;
const EXAMPLE_CHARS: usize = 160;

/// A thing as the job tells it from others: its name in lower case and what
/// kind of thing it is.
pub(super) type Key = (String, String);

pub(super) fn key(thing: &Thing) -> Key {
    (thing.name.to_lowercase(), thing.kind.clone())
}

/// What the rows call one thing.
#[derive(Debug)]
pub(super) struct Naming {
    pub thing: Thing,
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
pub(super) struct Book {
    things: IndexMap<Key, Naming>,
    /// The kinds of thing each name names.
    kinds: HashMap<String, Vec<String>>,
}

impl Book {
    /// `text` gives what a row says now, if the game would show it.
    pub fn read<'t>(sheet: &Sheet<'_>, text: impl Fn(usize) -> Option<&'t str>) -> Book {
        let mut book = Book::default();
        for (index, row) in sheet.rows.iter().enumerate() {
            let Some(thing) = &row.name else {
                continue;
            };
            let key = key(thing);
            let kinds = book.kinds.entry(key.0.clone()).or_default();
            if !kinds.contains(&key.1) {
                kinds.push(key.1.clone());
            }
            let Some(called) = text(index).map(clean_text).filter(|text| !text.is_empty()) else {
                continue;
            };
            // Left as it was, a name says nothing about its translation.
            if called.eq_ignore_ascii_case(&thing.name) {
                continue;
            }
            let naming = book.things.entry(key).or_insert_with(|| Naming {
                thing: thing.clone(),
                renderings: IndexMap::new(),
            });
            naming.renderings.entry(called).or_default().push(index);
        }
        book
    }

    pub fn get(&self, thing: &Thing) -> Option<&Naming> {
        self.things.get(&key(thing))
    }

    /// The one thing called `name`, `None` when several kinds of things are.
    pub fn thing(&self, name: &str) -> Option<Thing> {
        let lowered = name.to_lowercase();
        let kind = match self.kinds.get(&lowered).map(Vec::as_slice) {
            None => String::new(),
            Some([kind]) => kind.clone(),
            Some(_) => return None,
        };
        Some(match self.things.get(&(lowered, kind.clone())) {
            Some(naming) => naming.thing.clone(),
            None => Thing {
                name: name.to_owned(),
                kind,
            },
        })
    }

    /// Where a name for `thing` holds: everywhere, or only on the keys of
    /// its kind when other things are called the same.
    pub fn scope(&self, thing: &Thing) -> Vec<String> {
        match self.kinds.get(&thing.name.to_lowercase()) {
            Some(kinds) if kinds.len() > 1 => kind_scope(&thing.kind, std::iter::empty()),
            _ => Vec::new(),
        }
    }

    /// The names as rules for the rows of `sheet`, where nothing else covers
    /// them yet.
    pub fn rules(&self, sheet: &Sheet<'_>, covered: &HashSet<String>) -> Vec<TermRule> {
        let home = |row: &usize| match namespace(sheet.rows[*row].at.file) {
            Some(namespace) if !sheet.map => namespace.to_owned(),
            _ => String::new(),
        };
        let names = self
            .things
            .iter()
            .filter(|((name, _), _)| !covered.contains(name))
            .filter_map(|(_, naming)| {
                let most = naming.most()?;
                let rule =
                    TermRule::new(&naming.thing.name, rendering(most)?, TermOrigin::Extracted);
                let homes = naming.renderings[most].iter().map(home).collect();
                Some((rule.with_scope(self.scope(&naming.thing)), homes))
            })
            .collect();
        let texts = sheet.rows.iter().map(|row| {
            let user = namespace(row.at.file).unwrap_or(row.at.file);
            (user, row.at.source)
        });
        confined(names, texts, || false).expect("not stopped")
    }

    /// Things the rows themselves do not agree on.
    fn uneven(&self) -> impl Iterator<Item = &Naming> {
        self.things
            .values()
            .filter(|naming| naming.renderings.len() > 1)
    }

    /// Those of them, and what each is called: as it was `agreed`, or as most
    /// rows have it.
    pub fn uneven_names(
        &self,
        agreed: impl Fn(usize, &Thing) -> Vec<String>,
    ) -> Vec<(Thing, String)> {
        self.uneven()
            .filter_map(|naming| {
                let first = *naming.renderings.values().flatten().min()?;
                let to = match &agreed(first, &naming.thing)[..] {
                    [] => rendering(naming.most()?)?,
                    [name] => name.clone(),
                    // One for each of its meanings.
                    _ => return None,
                };
                Some((naming.thing.clone(), to))
            })
            .collect()
    }
}

/// A name somebody wants a thing to have.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Wanted {
    pub thing: Thing,
    pub rendering: String,
    pub reason: Option<String>,
}

/// One thing whose name has to be settled.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Question {
    pub thing: Thing,
    pub scope: Vec<String>,
    /// What it is called now comes before what was only suggested.
    pub options: Vec<Choice>,
    /// Lines that mention it, each with its translation.
    pub examples: Vec<(String, String)>,
}

impl Question {
    /// The name most lines use as it is, the first of equals.
    pub fn standing(&self) -> Option<&str> {
        let most = self.options.iter().map(|option| option.lines).max()?;
        self.options
            .iter()
            .find(|option| option.lines == most)
            .map(|option| option.rendering.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Choice {
    pub rendering: String,
    /// How many lines use it.
    pub lines: usize,
    /// Why reviewers suggested it.
    pub reasons: Vec<String>,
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
    wanted: Vec<Wanted>,
    asked: &HashSet<Key>,
) -> Vec<Question> {
    struct Open {
        thing: Thing,
        options: IndexMap<String, Vec<String>>,
    }
    let open_for = |thing: &Thing| Open {
        thing: thing.clone(),
        options: IndexMap::new(),
    };
    let mut open: IndexMap<Key, Open> = IndexMap::new();
    for wanted in wanted {
        let Some(rendering) = rendering(&wanted.rendering) else {
            continue;
        };
        let slot = open
            .entry(key(&wanted.thing))
            .or_insert_with(|| open_for(&wanted.thing));
        let reasons = slot.options.entry(rendering).or_default();
        reasons.extend(wanted.reason);
    }
    // A map gives equal names to different things on purpose.
    if !sheet.map {
        for naming in book.uneven() {
            open.entry(key(&naming.thing))
                .or_insert_with(|| open_for(&naming.thing));
        }
    }
    open.retain(|key, _| !asked.contains(key));
    if open.is_empty() {
        return Vec::new();
    }
    let rules: Vec<TermRule> = open
        .values()
        .map(|open| {
            TermRule::new(&open.thing.name, &open.thing.name, TermOrigin::Extracted)
                .with_scope(book.scope(&open.thing))
        })
        .collect();
    let mut mentions = mentions(sheet, &rules);
    open.into_values()
        .zip(rules)
        .filter_map(|(Open { thing, options }, rule)| {
            let rows = mentions.remove(&(rule.source.to_lowercase(), rule.key_scope.clone()))?;
            let naming = book.get(&thing);
            let first = naming
                .and_then(|naming| naming.renderings.values().flatten().min())
                .or(rows.first())?;
            let row = &sheet.rows[*first];
            let settled = agreed.settled(row.at.key, &thing.name);
            // Someone else's word stands, and so does one for each meaning.
            if settled.len() > 1 || agreed.fixed(row.at.key, &thing.name).is_some() {
                return None;
            }
            // Rows that only left what was agreed go back to it.
            if options.is_empty() && !settled.is_empty() {
                return None;
            }
            let used = |rendering: &str| {
                let rows = rows.iter().map(|&row| &sheet.rows[row]);
                rows.filter_map(|row| row.delivered())
                    .filter(|text| says(&sheet.pair.target, text, rendering))
                    .count()
            };
            let choice = |rendering: &str| Choice {
                lines: used(rendering),
                rendering: rendering.to_owned(),
                reasons: Vec::new(),
            };
            let mut choices: IndexMap<String, Choice> = IndexMap::new();
            let now = naming
                .into_iter()
                .flat_map(|naming| naming.renderings.keys());
            for rendering in now.chain(&settled) {
                choices
                    .entry(rendering.clone())
                    .or_insert_with(|| choice(rendering));
            }
            let id = row.name.is_some().then(|| row.id());
            for (rendering, reasons) in options {
                let named = id.iter().map(|id| (id, rendering.as_str()));
                if !together.conflicts(named).is_empty() {
                    continue;
                }
                choices
                    .entry(rendering.clone())
                    .or_insert_with(|| choice(&rendering))
                    .reasons
                    .extend(reasons);
            }
            // Everybody says the same already.
            let says_it = |choice: &Choice| {
                let rows = rows.iter().map(|&row| &sheet.rows[row]);
                choice.lines == rows.filter(|row| row.delivered().is_some()).count()
            };
            if choices.len() < 2 && choices.values().all(says_it) {
                return None;
            }
            let examples = rows.iter().map(|&row| &sheet.rows[row]);
            let examples = examples
                .filter(|row| row.name.is_none())
                .filter_map(|row| Some((short(row.at.source), short(row.delivered()?))))
                .take(EXAMPLES)
                .collect();
            Some(Question {
                scope: rule.key_scope,
                thing,
                options: choices.into_values().collect(),
                examples,
            })
        })
        .collect()
}

/// What of `wishes` did not come true: names reviewers asked for that lines
/// still don't have, each with why. `text` gives what a row says in the end.
pub(super) fn unmet<'t>(
    sheet: &Sheet<'_>,
    book: &Book,
    agreed: &Agreed<'_>,
    wishes: &[Renaming],
    text: impl Fn(usize) -> Option<&'t str>,
) -> Vec<Declined> {
    let rules: Vec<Option<TermRule>> = wishes
        .iter()
        .map(|wish| {
            let thing = book.thing(&clean_text(&wish.name))?;
            let rule = TermRule::new(&thing.name, &wish.rendering, TermOrigin::Extracted);
            Some(rule.with_scope(book.scope(&thing)))
        })
        .collect();
    let known: Vec<TermRule> = rules.iter().flatten().cloned().collect();
    let mentions = mentions(sheet, &known);
    let why = |rule: Option<&TermRule>| -> Option<String> {
        let Some(rule) = rule else {
            return Some("several things have this name".to_owned());
        };
        let rows = mentions.get(&(rule.source.to_lowercase(), rule.key_scope.clone()));
        let rows = rows.map_or(&[][..], Vec::as_slice);
        let Some(&first) = rows.first() else {
            return Some("no line surely means it".to_owned());
        };
        let lacks = |text: &str| !says(&sheet.pair.target, text, &rule.target);
        let lacking = rows.iter().filter(|&&row| text(row).is_some_and(lacks));
        let lacking = lacking.count();
        if lacking == 0 {
            return None;
        }
        let key = sheet.rows[first].at.key;
        let called = match agreed.fixed(key, &rule.source) {
            Some(name) => vec![name],
            None => agreed.settled(key, &rule.source),
        };
        Some(if called.is_empty() || called.contains(&rule.target) {
            format!("{lacking} of {} lines call it something else", rows.len())
        } else {
            format!("it is called {}", called.join(" / "))
        })
    };
    let wishes = wishes.iter().zip(&rules).filter_map(|(wish, rule)| {
        Some(Declined {
            name: Some(wish.name.clone()),
            wanted: wish.rendering.clone(),
            reason: wish.reason.clone(),
            why: vec![why(rule.as_ref())?],
            ..Declined::default()
        })
    });
    wishes.collect()
}

fn short(text: &str) -> String {
    clean_text(text).chars().take(EXAMPLE_CHARS).collect()
}

/// The rows that surely mean the thing each of `rules` is about, by its name
/// in lower case and where it holds.
pub(super) fn mentions(
    sheet: &Sheet<'_>,
    rules: &[TermRule],
) -> HashMap<(String, Vec<String>), Vec<usize>> {
    let index = StaticTerms::new(rules.to_vec());
    let mut found: HashMap<(String, Vec<String>), Vec<usize>> = HashMap::new();
    for (at, row) in sheet.rows.iter().enumerate() {
        for rule in index.select([(row.at.key, row.at.source)]) {
            if means(sheet.pair.source.as_str(), row.at.source, &rule) {
                found
                    .entry((rule.source.to_lowercase(), rule.key_scope))
                    .or_default()
                    .push(at);
            }
        }
    }
    found
}

/// Whether `source` surely means the thing `rule` is about, and not only a
/// word of its name.
fn means(source_locale: &str, source: &str, rule: &TermRule) -> bool {
    quality::mention(source_locale, &clean_text(source), rule) == Some(Mention::Firm)
}

/// A thing that is called something else from now on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Renamed {
    pub name: String,
    /// The keys it is called so on; everywhere when empty.
    pub scope: Vec<String>,
    /// What lines may call it so far, the longest first.
    pub from: Vec<String>,
    pub to: String,
}

/// The renamed things a line can mention, found by its source.
#[derive(Default)]
pub(super) struct Renames {
    source_locale: String,
    index: StaticTerms,
    by_name: HashMap<(String, Vec<String>), Renamed>,
}

impl Renames {
    pub fn new(source_locale: &str, renamed: Vec<Renamed>) -> Self {
        let rules = renamed.iter().map(|thing| {
            TermRule::new(&thing.name, &thing.to, TermOrigin::Extracted).with_scope(&thing.scope)
        });
        Renames {
            source_locale: source_locale.to_owned(),
            index: StaticTerms::new(rules.collect()),
            by_name: renamed
                .into_iter()
                .map(|thing| ((thing.name.to_lowercase(), thing.scope.clone()), thing))
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// The renamed things `source` surely means.
    pub fn in_line(&self, key: &str, source: &str) -> Vec<&Renamed> {
        if self.is_empty() {
            return Vec::new();
        }
        self.index
            .select([(key, source)])
            .into_iter()
            .filter(|rule| means(&self.source_locale, source, rule))
            .filter_map(|rule| {
                self.by_name
                    .get(&(rule.source.to_lowercase(), rule.key_scope))
            })
            .collect()
    }
}

/// `text` in the language of `target` with every old rendering of `thing`
/// replaced, when it is clear where they are. `None` when the line has none
/// of them, or when what looks like one may be something else.
pub(super) fn renamed(target: &str, source: &str, text: &str, thing: &Renamed) -> Option<String> {
    let mentioned = count(&source.to_lowercase(), &thing.name.to_lowercase());
    for from in &thing.from {
        if text == from.as_str() {
            return Some(thing.to.clone());
        }
        // One syllable is part of too many words, a rendering inside the new
        // one would be doubled, and in some languages the sentence bends
        // the word.
        if from.chars().count() < 2 || thing.to.contains(from.as_str()) || quality::inflects(target)
        {
            continue;
        }
        let places: Vec<usize> = text
            .match_indices(from.as_str())
            .map(|(at, _)| at)
            .filter(|&at| begins_word(target, text, at))
            .collect();
        if places.is_empty() || places.len() > mentioned.max(1) {
            continue;
        }
        let mut out = String::with_capacity(text.len() + thing.to.len());
        let mut done = 0;
        for at in places {
            out.push_str(&text[done..at]);
            out.push_str(&thing.to);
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

/// Whether nothing of the same word stands before `at`, as far as the
/// language of `target` lets one tell.
fn begins_word(target: &str, text: &str, at: usize) -> bool {
    if !target.starts_with("ko") {
        // No spaces between words to go by.
        return true;
    }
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
            scope: Vec::new(),
            from: from.iter().map(|from| (*from).to_owned()).collect(),
            to: "불씨 코어".into(),
        }
    }

    #[test]
    fn a_renamed_thing_is_only_replaced_where_it_surely_is() {
        let core = ember(&["잉걸불 핵", "핵"]);
        let renamed =
            |source: &str, text: &str, thing: &Renamed| renamed("ko_kr", source, text, thing);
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
        // One syllable in a sentence, inside a word, or nowhere.
        assert_eq!(renamed("Ember Core", "핵 하나", &core), None);
        assert_eq!(renamed("Ember Core", "대잉걸불 핵", &core), None);
        assert_eq!(renamed("Ember Core", "중심부", &core), None);
        // Replacing a part of the new name would double the rest.
        assert_eq!(renamed("Ember Core", "불씨 하나", &ember(&["불씨"])), None);
    }

    #[test]
    fn a_language_that_bends_its_words_only_has_whole_rows_replaced() {
        let core = Renamed {
            name: "Ember Core".into(),
            scope: Vec::new(),
            from: vec!["Glutherz".into()],
            to: "Glutkern".into(),
        };
        let renamed = |target, text| renamed(target, "Ember Core", text, &core);
        assert_eq!(renamed("de_de", "Glutherz").as_deref(), Some("Glutkern"));
        assert_eq!(renamed("de_de", "Hole des Glutherzens Asche"), None);
        // Without spaces nothing tells where a word begins, and nothing in
        // it changes.
        let core = Renamed {
            from: vec!["残り火の心".into()],
            to: "残り火の核".into(),
            ..core
        };
        let text = super::renamed("ja_jp", "the Ember Core", "その残り火の心を運べ", &core);
        assert_eq!(text.as_deref(), Some("その残り火の核を運べ"));
    }

    #[test]
    fn the_rendering_most_rows_have_names_a_thing() {
        let thing = Thing {
            name: "Ember Core".into(),
            kind: "object".into(),
        };
        let mut naming = Naming {
            thing,
            renderings: IndexMap::new(),
        };
        for (row, rendering) in ["핵", "코어", "코어", "핵"].into_iter().enumerate() {
            let rows = naming.renderings.entry(rendering.to_owned()).or_default();
            rows.push(row);
        }
        assert_eq!(naming.most(), Some("핵"));
        naming.renderings["코어"].push(9);
        assert_eq!(naming.most(), Some("코어"));
    }
}
