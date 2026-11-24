//! Prompt-batch packing — port of `engine/src/moru_engine/batching.py`.
//!
//! [`pack_batches`] packs entries greedily in input order (30 entries /
//! 8,000 characters by default) while keeping numbered sibling runs
//! (`...tooltip2`, `...tooltip3`) whole and in ordinal order.
//! [`dedup_entries`] and [`expand_aliases`] bracket the packing: repeated
//! texts within ONE context (one file's translate wave) are dispatched once
//! and the result is handed back to every occurrence. Continuation-run
//! members are never merged.
//!
//! Entry maps are [`IndexMap`]s: like Python dicts they keep insertion
//! order, and that order decides packing. Character limits count Unicode
//! scalar values, as Python's `len()` does.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::pyre;

pub const DEFAULT_BATCH_SIZE: usize = 30;
pub const DEFAULT_MAX_BATCH_CHARS: usize = 8000;

/// Ordered `key -> text` entries, like the engine's `dict[str, str]`.
pub type Entries = IndexMap<String, String>;

/// A key whose tail is an ordinal: `...tooltip2`, `...desc.3`,
/// `...description[4]`. The stem keeps the separator, so `tooltip2` and
/// `tooltip.2` never join the same run. `\n?\z` reproduces Python's `$`,
/// which also matches before a final newline.
static NUMBERED_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    let digit = pyre::digit_class();
    Regex::new(&format!(
        r"\A(?P<stem>.*?)(?:\[(?P<braced>{digit}+)\]|(?P<bare>{digit}+))\n?\z"
    ))
    .expect("numbered key pattern compiles")
});

/// A trailing ordinal compared by value like Python's `int()`, at any
/// length and in any `Nd` script.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ordinal(Vec<u8>);

impl Ordinal {
    fn parse(digits: &str) -> Ordinal {
        let values: Vec<u8> = digits
            .chars()
            .map(|c| pyre::digit_value(c).expect("matched a Python digit"))
            .skip_while(|&value| value == 0)
            .collect();
        Ordinal(values)
    }
}

impl Ord for Ordinal {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for Ordinal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Numbered sibling runs of two or more keys, each ordered by its trailing
/// ordinal (ties by key), in order of each run's first key.
pub fn continuation_groups<'a>(keys: impl IntoIterator<Item = &'a str>) -> Vec<Vec<String>> {
    let mut runs: IndexMap<&str, Vec<(Ordinal, &str)>> = IndexMap::new();
    for key in keys {
        let Some(found) = NUMBERED_KEY_RE.captures(key) else {
            continue;
        };
        let digits = found
            .name("braced")
            .or_else(|| found.name("bare"))
            .expect("one ordinal group matched");
        let stem = found.name("stem").expect("stem group").as_str();
        runs.entry(stem)
            .or_default()
            .push((Ordinal::parse(digits.as_str()), key));
    }
    runs.into_values()
        .filter(|members| members.len() > 1)
        .map(|mut members| {
            members.sort();
            members.into_iter().map(|(_, key)| key.to_owned()).collect()
        })
        .collect()
}

/// Collapse repeated texts onto their first key.
///
/// Returns `(unique, aliases)`: `unique` keeps the input order, `aliases`
/// maps every dropped key to its representative. One call must cover
/// exactly one context, and continuation-run members are never merged in
/// either direction.
pub fn dedup_entries(entries: &Entries) -> (Entries, IndexMap<String, String>) {
    let grouped: HashSet<String> = continuation_groups(entries.keys().map(String::as_str))
        .into_iter()
        .flatten()
        .collect();
    let mut unique = Entries::new();
    let mut representative: IndexMap<&str, &str> = IndexMap::new();
    let mut aliases = IndexMap::new();
    for (key, text) in entries {
        if grouped.contains(key) {
            unique.insert(key.clone(), text.clone());
            continue;
        }
        match representative.get(text.as_str()) {
            Some(first) => {
                aliases.insert(key.clone(), (*first).to_owned());
            }
            None => {
                representative.insert(text, key);
                unique.insert(key.clone(), text.clone());
            }
        }
    }
    (unique, aliases)
}

/// Give every alias the result its representative received; an alias of
/// an absent representative stays absent.
pub fn expand_aliases<T: Clone>(
    results: &IndexMap<String, T>,
    aliases: &IndexMap<String, String>,
) -> IndexMap<String, T> {
    let mut expanded = results.clone();
    for (alias, source) in aliases {
        if let Some(result) = results.get(source) {
            expanded.insert(alias.clone(), result.clone());
        }
    }
    expanded
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

/// Split one continuation run into `(keys, chars)` packing units: one unit
/// when it fits, else key-order chunks so at most one seam falls inside.
fn chunk_run<'a>(
    run: &'a [String],
    entries: &Entries,
    batch_size: usize,
    max_batch_chars: usize,
) -> Vec<(Vec<&'a str>, usize)> {
    let mut chunks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut current_chars = 0;
    for key in run {
        let text_chars = char_len(&entries[key.as_str()]);
        if !current.is_empty()
            && (current.len() >= batch_size || current_chars + text_chars > max_batch_chars)
        {
            chunks.push((std::mem::take(&mut current), current_chars));
            current_chars = 0;
        }
        current.push(key);
        current_chars += text_chars;
    }
    if !current.is_empty() {
        chunks.push((current, current_chars));
    }
    chunks
}

/// Greedy in-order packing that keeps continuation runs whole.
///
/// The unit is one entry, or one continuation run emitted at its first
/// member's position in ordinal order. A batch closes when the next unit
/// would exceed `batch_size` entries or `max_batch_chars` characters; a
/// single oversized unit still forms its own batch. Every key lands in
/// exactly one batch.
pub fn pack_batches(entries: &Entries, batch_size: usize, max_batch_chars: usize) -> Vec<Entries> {
    let runs = continuation_groups(entries.keys().map(String::as_str));
    let mut run_of: IndexMap<&str, usize> = IndexMap::new();
    for (index, run) in runs.iter().enumerate() {
        for key in run {
            run_of.insert(key, index);
        }
    }

    let mut units: Vec<(Vec<&str>, usize)> = Vec::new();
    let mut packed = vec![false; runs.len()];
    for (key, text) in entries {
        match run_of.get(key.as_str()) {
            None => units.push((vec![key.as_str()], char_len(text))),
            Some(&index) if !packed[index] => {
                packed[index] = true;
                units.extend(chunk_run(
                    &runs[index],
                    entries,
                    batch_size,
                    max_batch_chars,
                ));
            }
            Some(_) => {}
        }
    }

    let mut batches = Vec::new();
    let mut current = Entries::new();
    let mut current_chars = 0;
    for (unit_keys, unit_chars) in units {
        if !current.is_empty()
            && (current.len() + unit_keys.len() > batch_size
                || current_chars + unit_chars > max_batch_chars)
        {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        for key in unit_keys {
            current.insert(key.to_owned(), entries[key].clone());
        }
        current_chars += unit_chars;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

#[cfg(test)]
mod tests;
