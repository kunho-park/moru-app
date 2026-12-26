//! Terms a pack already settled in mods' own target-locale lang files.
//!
//! A mod shipping both locales has made its terminology choices; name-key
//! entries whose source reads like a short noun phrase become rules, so
//! quests, guidebooks and sibling mods reuse them. Safety over coverage: a
//! source term is promoted only when every occurrence agrees on one target,
//! and terms already covered by the store are skipped so curation wins.
//! Only the source side is checked for noun-phrase shape; the target
//! must pass the same localization test as other installed entries.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use super::miner::{clean_text, is_name_key, is_name_value, name_key_prefix};
use super::{TermOrigin, TermRule};
use crate::entry::{EntryAction, classify_entry};

/// Parameterised values are not stable names (`%s Ingot`, `{name} Core`).
static PLACEHOLDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"%(?:\d+\$)?[sdif%]|\{[^{}]*\}").expect("placeholder pattern"));

/// Translations may expand; a generous cap for target-side names.
const MAX_TARGET_CHARS: usize = 64;
/// What is shorter is an initial, the `i` on an iron coin, and would be looked
/// for in every sentence.
const MIN_LATIN_CHARS: usize = 3;

/// One name pair found in a mod's own lang files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslatedTerm {
    pub source: String,
    pub target: String,
    /// `item`, `block`, `entity`, `effect`, `biome` or `other`.
    pub category: &'static str,
}

fn category_of(prefix: &str) -> &'static str {
    match prefix.to_ascii_lowercase().as_str() {
        "item" => "item",
        "block" => "block",
        "entity" => "entity",
        "effect" => "effect",
        "biome" => "biome",
        _ => "other",
    }
}

/// Name-key pairs the mod itself translated. The shared lang key is the
/// anchor: it names the same game object by construction.
pub fn collect_translated_terms(
    target_locale: &str,
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
) -> Vec<TranslatedTerm> {
    source
        .iter()
        .filter_map(|(key, source)| {
            translated_term(target_locale, key, source, target.get(key)?.as_str())
        })
        .collect()
}

pub fn translated_term(
    target_locale: &str,
    key: &str,
    raw_source: &str,
    raw_target: &str,
) -> Option<TranslatedTerm> {
    // What explains a thing is short at times too.
    let prefix = name_key_prefix(key).filter(|_| is_name_key(key))?;
    let EntryAction::Reuse(target) =
        classify_entry(target_locale, key, raw_source, Some(raw_target))
    else {
        return None;
    };
    if PLACEHOLDER_RE.is_match(raw_source) || PLACEHOLDER_RE.is_match(target) {
        return None;
    }
    let source = clean_text(raw_source);
    if !is_name_value(&source) || source.is_ascii() && source.len() < MIN_LATIN_CHARS {
        return None;
    }
    let target = clean_text(target);
    (target.chars().count() <= MAX_TARGET_CHARS).then(|| TranslatedTerm {
        source,
        target,
        category: category_of(prefix),
    })
}

/// Fold harvested occurrences into unanimous [`TermOrigin::Extracted`]
/// rules, sorted by source. A source in `known` (store rules) never yields
/// a rule; one whose occurrences disagree is dropped.
pub fn build_term_rules<'a>(
    terms: impl IntoIterator<Item = TranslatedTerm>,
    known: impl IntoIterator<Item = &'a str>,
) -> Vec<TermRule> {
    let mut harvest = Harvest::new(known.into_iter().map(str::to_lowercase).collect());
    for term in terms {
        harvest.observe(term, "");
    }
    let names = harvest.finish(|| false).expect("not stopped");
    names.into_iter().map(|(rule, _)| rule).collect()
}

struct Reading {
    target: String,
    spelling: String,
    count: usize,
    variants: BTreeMap<String, usize>,
    homes: BTreeSet<String>,
}

/// Count distinct spellings, not every occurrence in every mod. `None` marks
/// a conflicting translation; further occurrences cannot resolve the conflict.
pub struct Harvest {
    known: HashSet<String>,
    sources: BTreeMap<String, Option<Reading>>,
}

impl Harvest {
    pub fn new(known: HashSet<String>) -> Self {
        Self {
            known,
            sources: BTreeMap::new(),
        }
    }

    /// `home`: the mod whose file has it, empty for a file of no mod.
    pub fn observe(&mut self, term: TranslatedTerm, home: &str) {
        let folded = term.source.to_lowercase();
        if self.known.contains(&folded) {
            return;
        }
        match self.sources.entry(folded) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Some(Reading {
                    spelling: term.source,
                    target: term.target,
                    count: 1,
                    variants: BTreeMap::new(),
                    homes: BTreeSet::from([home.to_owned()]),
                }));
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                if let Some(reading) = slot.get_mut() {
                    if reading.target != term.target {
                        slot.insert(None);
                    } else {
                        if !reading.homes.contains(home) {
                            reading.homes.insert(home.to_owned());
                        }
                        if reading.spelling == term.source {
                            reading.count += 1;
                        } else {
                            *reading.variants.entry(term.source).or_default() += 1;
                        }
                    }
                }
            }
        }
    }

    /// The names, each with the mods that have it.
    pub fn finish(self, stop: impl Fn() -> bool) -> Option<Vec<(TermRule, BTreeSet<String>)>> {
        let mut rules = Vec::new();
        for reading in self.sources.into_values() {
            if stop() {
                return None;
            }
            if let Some(mut reading) = reading {
                for (variant, count) in reading.variants {
                    if count > reading.count
                        || (count == reading.count && variant < reading.spelling)
                    {
                        reading.spelling = variant;
                        reading.count = count;
                    }
                }
                let rule = TermRule::new(reading.spelling, reading.target, TermOrigin::Extracted);
                rules.push((rule, reading.homes));
            }
        }
        Some(rules)
    }
}
