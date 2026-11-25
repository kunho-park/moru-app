//! Prompt-batch packing.
//!
//! [`pack_batches`] packs entries greedily in input order (30 entries /
//! 8,000 characters by default) while keeping numbered sibling runs
//! (`...tooltip2`, `...tooltip3`) whole and in ordinal order.
//! [`dedup_entries`] and [`expand_aliases`] bracket the packing: repeated
//! texts within ONE context (one file's translate wave) are dispatched once
//! and the result is handed back to every occurrence. Continuation-run
//! members are never merged.
//!
//! Entry maps keep insertion order, and that order decides packing.
//! Character limits count Unicode scalar values.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::text;

pub const DEFAULT_BATCH_SIZE: usize = 30;
pub const DEFAULT_MAX_BATCH_CHARS: usize = 8000;

// Only widen a batch of short labels. Budget for JSON syntax, repeated keys
// and up to 3× the source bytes for a translation (e.g. English to Hangul).
// This is headroom, not a prediction of the model's output or token usage.
const COMPACT_BATCH_BYTES: usize = 4096;
const SHORT_KEY_BYTES: usize = 96;
const SHORT_TEXT_BYTES: usize = 64;

/// Ordered `key -> text` entries.
pub type Entries = IndexMap<String, String>;

/// A key whose tail is an ordinal: `...tooltip2`, `...desc.3`,
/// `...description[4]`. The stem keeps the separator, so `tooltip2` and
/// `tooltip.2` never join the same run.
static NUMBERED_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?P<stem>.*?)(?:\[(?P<braced>\d+)\]|(?P<bare>\d+))\z")
        .expect("numbered key pattern compiles")
});

/// A trailing ordinal compared by value, at any length and in any digit
/// script.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ordinal(Vec<u32>);

impl Ordinal {
    fn parse(digits: &str) -> Ordinal {
        let values: Vec<u32> = digits
            .chars()
            .map(|c| text::digit_value(c).expect("matched a decimal digit"))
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
    groups_controlled(keys, &|| false).unwrap_or_default()
}

fn groups_controlled<'a>(
    keys: impl IntoIterator<Item = &'a str>,
    stop: &impl Fn() -> bool,
) -> Option<Vec<Vec<String>>> {
    let mut runs: IndexMap<&str, BTreeSet<(Ordinal, &str, usize)>> = IndexMap::new();
    for (i, key) in keys.into_iter().enumerate() {
        if stop() {
            return None;
        }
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
            .insert((Ordinal::parse(digits.as_str()), key, i));
    }
    let mut groups = Vec::new();
    for members in runs.into_values().filter(|members| members.len() > 1) {
        let mut group = Vec::with_capacity(members.len());
        for (_, key, _) in members {
            if stop() {
                return None;
            }
            group.push(key.to_owned());
        }
        groups.push(group);
    }
    Some(groups)
}

/// Collapse repeated texts onto their first key.
///
/// Returns `(unique, aliases)`: `unique` keeps the input order, `aliases`
/// maps every dropped key to its representative. One call must cover
/// exactly one context, and continuation-run members are never merged in
/// either direction.
pub fn dedup_entries(entries: &Entries) -> (Entries, IndexMap<String, String>) {
    let groups = continuation_groups(entries.keys().map(String::as_str));
    dedup_controlled(entries, &groups, &|| false).unwrap_or_default()
}

fn dedup_controlled(
    entries: &Entries,
    groups: &[Vec<String>],
    stop: &impl Fn() -> bool,
) -> Option<(Entries, IndexMap<String, String>)> {
    let mut grouped = HashSet::new();
    for key in groups.iter().flatten() {
        if stop() {
            return None;
        }
        grouped.insert(key.as_str());
    }
    let mut unique = Entries::new();
    let mut representative: IndexMap<&str, &str> = IndexMap::new();
    let mut aliases = IndexMap::new();
    for (key, text) in entries {
        if stop() {
            return None;
        }
        if grouped.contains(key.as_str()) {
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
    Some((unique, aliases))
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

/// UTF-8 bytes inside one JSON string, after escaping but without quotes.
fn escaped_bytes(text: &str) -> usize {
    text.bytes()
        .map(|b| match b {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
            0..=31 => 6,
            _ => 1,
        })
        .sum()
}

fn compact_cost(key: &str, text: &str, originals: &Entries) -> Option<usize> {
    if key.len() > SHORT_KEY_BYTES
        || text.len() > SHORT_TEXT_BYTES
        || originals.get(key)?.len() > SHORT_TEXT_BYTES
    {
        return None;
    }
    let key = escaped_bytes(key);
    let text = escaped_bytes(text);
    // Four quotes, ": " and ", " (the braces take the last separator's place).
    (key <= SHORT_KEY_BYTES && text <= SHORT_TEXT_BYTES).then_some(8 + key + 3 * text)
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
    pack_controlled(entries, batch_size, max_batch_chars, None, &runs, &|| false)
        .unwrap_or_default()
}

/// Plan one file wave. Numbered runs and duplicate aliases are file-wide;
/// index them once, but do not render a prompt for any queued work.
/// Supply the file's original sources to allow compact batches of short
/// individual rows; check both the raw and the protected text sent to the model.
pub fn plan_wave(
    entries: &Entries,
    batch_size: usize,
    max_batch_chars: usize,
    compact_sources: Option<&Entries>,
    stop: impl Fn() -> bool,
) -> Option<(Vec<Entries>, IndexMap<String, String>)> {
    let groups = groups_controlled(entries.keys().map(String::as_str), &stop)?;
    let (unique, aliases) = dedup_controlled(entries, &groups, &stop)?;
    Some((
        pack_controlled(
            &unique,
            batch_size,
            max_batch_chars,
            compact_sources.filter(|_| unique.len() > batch_size),
            &groups,
            &stop,
        )?,
        aliases,
    ))
}

fn pack_controlled(
    entries: &Entries,
    batch_size: usize,
    max_batch_chars: usize,
    compact_sources: Option<&Entries>,
    runs: &[Vec<String>],
    stop: &impl Fn() -> bool,
) -> Option<Vec<Entries>> {
    let mut run_of: IndexMap<&str, usize> = IndexMap::new();
    for (index, run) in runs.iter().enumerate() {
        for key in run {
            if stop() {
                return None;
            }
            run_of.insert(key, index);
        }
    }

    // Emit each packing unit directly into its batch. Individual entries
    // and ordinal slices borrow the same key storage; no vector per unit.

    let mut batches = Vec::new();
    let mut current = Entries::new();
    let mut current_chars = 0;
    let mut compact_left = Some(COMPACT_BATCH_BYTES);
    let expanded_size = batch_size.saturating_mul(2);
    let mut push_unit = |unit_keys: &[String], unit_chars: usize, cost: Option<usize>| {
        if stop() {
            return None;
        }
        let count_limit = match (compact_left, cost) {
            (Some(left), Some(bytes)) if bytes <= left => expanded_size,
            _ => batch_size,
        };
        if !current.is_empty()
            && (current.len() + unit_keys.len() > count_limit
                || current_chars + unit_chars > max_batch_chars)
        {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
            compact_left = Some(COMPACT_BATCH_BYTES);
        }
        for key in unit_keys {
            if stop() {
                return None;
            }
            current.insert(key.clone(), entries[key].clone());
        }
        current_chars += unit_chars;
        compact_left = compact_left.and_then(|left| left.checked_sub(cost?));
        Some(())
    };
    let mut packed = vec![false; runs.len()];
    for (key, text) in entries {
        if stop() {
            return None;
        }
        let Some(&index) = run_of.get(key.as_str()) else {
            let cost = compact_sources.and_then(|sources| compact_cost(key, text, sources));
            push_unit(std::slice::from_ref(key), char_len(text), cost)?;
            continue;
        };
        if std::mem::replace(&mut packed[index], true) {
            continue;
        }
        let run = &runs[index];
        let mut start = 0;
        let mut chars = 0;
        for (i, key) in run.iter().enumerate() {
            if stop() {
                return None;
            }
            let next = char_len(&entries[key]);
            if i > start && (i - start >= batch_size || chars + next > max_batch_chars) {
                push_unit(&run[start..i], chars, None)?;
                start = i;
                chars = 0;
            }
            chars += next;
        }
        push_unit(&run[start..], chars, None)?;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    Some(batches)
}

#[cfg(test)]
mod tests;
