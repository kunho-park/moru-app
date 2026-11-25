//! Terms a pack already settled in mods' own target-locale lang files.
//!
//! A mod shipping both locales has made its terminology choices; name-key
//! entries whose source reads like a short noun phrase become rules, so
//! quests, guidebooks and sibling mods reuse them. Safety over coverage: a
//! source term is promoted only when every occurrence agrees on one target,
//! and terms already covered by the store are skipped so curation wins.
//! Only the source side is checked for Latin noun-phrase shape; the target
//! side is checked script-agnostically.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use super::miner::{clean_text, is_name_value, name_key_prefix};
use super::{TermOrigin, TermRule};

/// Parameterised values are not stable names (`%s Ingot`, `{name} Core`).
static PLACEHOLDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"%(?:\d+\$)?[sdif%]|\{[^{}]*\}").expect("placeholder pattern"));

/// Translations may expand; a generous cap for target-side names.
const MAX_TARGET_CHARS: usize = 64;

/// One name pair found in a mod's own lang files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslatedTerm {
    pub source: String,
    pub target: String,
    /// `item`, `block`, `entity`, `effect`, `biome` or `other`.
    pub category: &'static str,
}

/// A target that is source-locale filler rather than a translation: empty
/// after cleanup, or equal to the source after formatting-code cleanup and
/// case folding ("§6Iron Ingot" vs "iron ingot" is still a copy).
pub fn is_untranslated_copy(source: &str, target: &str) -> bool {
    let cleaned = clean_text(target);
    cleaned.is_empty() || cleaned.to_lowercase() == clean_text(source).to_lowercase()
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
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
) -> Vec<TranslatedTerm> {
    let mut terms = Vec::new();
    for (key, raw_source) in source {
        let Some(prefix) = name_key_prefix(key) else {
            continue;
        };
        let Some(raw_target) = target.get(key).filter(|value| !value.is_empty()) else {
            continue;
        };
        if PLACEHOLDER_RE.is_match(raw_source) || PLACEHOLDER_RE.is_match(raw_target) {
            continue;
        }
        if is_untranslated_copy(raw_source, raw_target) {
            continue;
        }
        let source_text = clean_text(raw_source);
        if !is_name_value(&source_text) {
            continue;
        }
        let target_text = clean_text(raw_target);
        if target_text.chars().count() > MAX_TARGET_CHARS {
            continue;
        }
        terms.push(TranslatedTerm {
            source: source_text,
            target: target_text,
            category: category_of(prefix),
        });
    }
    terms
}

/// Fold harvested occurrences into unanimous [`TermOrigin::Extracted`]
/// rules, sorted by source. A source in `known` (store rules) never yields
/// a rule; one whose occurrences disagree is dropped.
pub fn build_term_rules<'a>(
    terms: impl IntoIterator<Item = TranslatedTerm>,
    known: impl IntoIterator<Item = &'a str>,
) -> Vec<TermRule> {
    let known: HashSet<String> = known.into_iter().map(str::to_lowercase).collect();
    let mut by_source: IndexMap<String, Vec<TranslatedTerm>> = IndexMap::new();
    for term in terms {
        let folded = term.source.to_lowercase();
        if !known.contains(&folded) {
            by_source.entry(folded).or_default().push(term);
        }
    }
    let mut rules: Vec<TermRule> = by_source
        .into_values()
        .filter(|occurrences| {
            let first = &occurrences[0].target;
            occurrences.iter().all(|term| &term.target == first)
        })
        .map(|occurrences| {
            // Ties break by value, not scan order, so the casing (and the
            // glossary fingerprint downstream) never depends on scan order.
            let source = most_common(occurrences.iter().map(|term| term.source.as_str()));
            TermRule::new(source, occurrences[0].target.clone(), TermOrigin::Extracted)
        })
        .collect();
    rules.sort_by_cached_key(|rule| rule.source.to_lowercase());
    rules
}

/// Highest-count value; ties resolved lexicographically.
fn most_common<'a>(values: impl Iterator<Item = &'a str>) -> &'a str {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for value in values {
        *counts.entry(value).or_default() += 1;
    }
    let mut best: Option<(&str, usize)> = None;
    for (value, count) in counts {
        // BTreeMap iterates ascending, so `>` keeps the smallest on a tie.
        if best.is_none_or(|(_, top)| count > top) {
            best = Some((value, count));
        }
    }
    best.map_or("", |(value, _)| value)
}
