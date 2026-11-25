//! v1's translation graph: which entries define a game name, which entries
//! mention it, and which entries are siblings (`quests[0].title` and
//! `quests[0].description[*]`).
//!
//! It drives the name-first wave, turns settled name translations into
//! glossary bindings for everything after, and gives each batch the
//! already-translated lines of its siblings. Rebuilt per run; keeping
//! translations across runs is the memory's job.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use moru_core::glossary::harvest::is_untranslated_copy;
use moru_core::glossary::miner::{clean_text, is_name_value, name_key_prefix};
use moru_core::glossary::{TermOrigin, TermRule};
use regex::Regex;

/// The line above a sibling-context block in a batch context.
pub const SIBLING_CONTEXT_HEADER: &str =
    "Already-translated related entries (match their terminology and tone):";

/// Last key segments that name a field of an object rather than the object.
const SIBLING_FIELDS: [&str; 13] = [
    "title",
    "name",
    "subtitle",
    "description",
    "desc",
    "text",
    "tooltip",
    "lore",
    "info",
    "summary",
    "quest_desc",
    "quest_subtitle",
    "chapter_subtitle",
];

/// Shorter surfaces are too ambiguous to anchor a term.
const MIN_SURFACE_CHARS: usize = 3;
/// Translated names may run longer than their source.
const MAX_TARGET_CHARS: usize = 64;
const SIBLING_FIELD_CHARS: usize = 100;
const SIBLING_MAX_LINES: usize = 8;
const SIBLING_MAX_CHARS: usize = 800;

static JSONSEG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"::jsonseg\[\d+\]$").expect("jsonseg pattern"));
static TRAILING_INDEX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\[\d+\])+$").expect("index pattern"));
static SINGLE_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\w+$").expect("word pattern"));
static WORDS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w+").expect("words pattern"));

fn char_len(text: &str) -> usize {
    text.chars().count()
}

/// Whether `key: source` defines a game-content name: a name-key prefix
/// (`item.`, `block.`, …) and a short noun phrase of at least three
/// characters.
pub fn is_name_entry(key: &str, source: &str) -> bool {
    if name_key_prefix(key).is_none() {
        return false;
    }
    let cleaned = clean_text(source);
    char_len(&cleaned) >= MIN_SURFACE_CHARS && is_name_value(&cleaned)
}

/// The sibling-group stem of a key: the last segment goes when it names a
/// field of its parent (`title`, `description[2]`, …).
pub fn stem(key: &str) -> String {
    let base = JSONSEG_RE.replace(key, "");
    let Some((head, last)) = base.rsplit_once('.') else {
        return base.into_owned();
    };
    if head.is_empty() {
        return base.into_owned();
    }
    let field = TRAILING_INDEX_RE.replace(last, "").to_lowercase();
    if SIBLING_FIELDS.contains(&field.as_str()) {
        head.to_owned()
    } else {
        base.into_owned()
    }
}

/// Whitespace collapsed, cut to `limit` characters.
fn flatten(text: &str, limit: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

type NodeId = (String, String);

#[derive(Debug, Clone)]
struct Node {
    source: String,
    translated: Option<String>,
}

#[derive(Debug, Default)]
pub struct TranslationGraph {
    entries: IndexMap<NodeId, Node>,
    /// Lowercased surface → defining nodes.
    defines: IndexMap<String, Vec<NodeId>>,
    /// Lowercased surface → other nodes mentioning it.
    mentions: HashMap<String, Vec<NodeId>>,
    /// `(file, stem)` → members in source order, two or more only.
    sibling_groups: IndexMap<NodeId, Vec<NodeId>>,
    group_of: HashMap<NodeId, NodeId>,
}

/// One file of the graph: its path, source entries and the real
/// translations already settled for some keys.
pub struct GraphFile<'a> {
    pub file: &'a str,
    pub source: &'a IndexMap<String, String>,
    pub known: &'a IndexMap<String, String>,
}

impl TranslationGraph {
    pub fn build<'a>(files: impl IntoIterator<Item = GraphFile<'a>>) -> TranslationGraph {
        let mut graph = TranslationGraph::default();
        for file in files {
            for (key, source) in file.source {
                let node = (file.file.to_owned(), key.clone());
                let translated = file.known.get(key).filter(|t| !t.is_empty()).cloned();
                graph.entries.insert(
                    node.clone(),
                    Node {
                        source: source.clone(),
                        translated,
                    },
                );
                if is_name_entry(key, source) {
                    let surface = clean_text(source).to_lowercase();
                    graph.defines.entry(surface).or_default().push(node);
                }
            }
        }
        graph.index_siblings();
        graph.index_mentions();
        graph
    }

    fn index_siblings(&mut self) {
        let mut groups: IndexMap<NodeId, Vec<NodeId>> = IndexMap::new();
        for (file, key) in self.entries.keys() {
            groups
                .entry((file.clone(), stem(key)))
                .or_default()
                .push((file.clone(), key.clone()));
        }
        for (group, members) in groups {
            if members.len() < 2 {
                continue;
            }
            for member in &members {
                self.group_of.insert(member.clone(), group.clone());
            }
            self.sibling_groups.insert(group, members);
        }
    }

    /// One scan per entry: single-word surfaces by word lookup, multi-word
    /// ones by a single word-bounded alternation, longest first.
    fn index_mentions(&mut self) {
        if self.defines.is_empty() {
            return;
        }
        let mut single: HashSet<&str> = HashSet::new();
        let mut multi: Vec<&str> = Vec::new();
        for surface in self.defines.keys() {
            if SINGLE_WORD_RE.is_match(surface) {
                single.insert(surface);
            } else {
                multi.push(surface);
            }
        }
        multi.sort_by_key(|surface| std::cmp::Reverse(char_len(surface)));
        let pattern = (!multi.is_empty()).then(|| {
            let alternatives: Vec<String> = multi.iter().map(|s| regex::escape(s)).collect();
            Regex::new(&format!(r"\b(?:{})\b", alternatives.join("|"))).expect("surfaces compile")
        });
        let mut mentions: HashMap<String, Vec<NodeId>> = HashMap::new();
        for (node, entry) in &self.entries {
            let text = clean_text(&entry.source).to_lowercase();
            if text.is_empty() {
                continue;
            }
            let mut hits: HashSet<&str> = HashSet::new();
            for word in WORDS_RE.find_iter(&text) {
                if let Some(surface) = single.get(word.as_str()) {
                    hits.insert(surface);
                }
            }
            if let Some(pattern) = &pattern {
                for found in pattern.find_iter(&text) {
                    if let Some((surface, _)) = self.defines.get_key_value(found.as_str()) {
                        hits.insert(surface);
                    }
                }
            }
            for surface in hits {
                if self.defines[surface].contains(node) {
                    continue;
                }
                mentions
                    .entry(surface.to_owned())
                    .or_default()
                    .push(node.clone());
            }
        }
        self.mentions = mentions;
    }

    /// Settle a node's translation, freshly produced by this run.
    pub fn record_translation(&mut self, file: &str, key: &str, translated: &str) {
        if let Some(node) = self.entries.get_mut(&(file.to_owned(), key.to_owned())) {
            node.translated = Some(translated.to_owned());
        }
    }

    /// `(node, cleaned target)` for definers with a real translation.
    fn definition_candidates(&self, definers: &[NodeId]) -> Vec<(NodeId, String)> {
        definers
            .iter()
            .filter_map(|node| {
                let entry = &self.entries[node];
                let translated = entry.translated.as_deref().filter(|t| !t.is_empty())?;
                if is_untranslated_copy(&entry.source, translated) {
                    return None;
                }
                let target = clean_text(translated);
                (!target.is_empty() && char_len(&target) <= MAX_TARGET_CHARS)
                    .then(|| (node.clone(), target))
            })
            .collect()
    }

    /// The most frequent target; a tie goes to the smallest `(file, key)`.
    fn chosen_target(mut candidates: Vec<(NodeId, String)>) -> String {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for (_, value) in &candidates {
            *counts.entry(value).or_default() += 1;
        }
        let top = counts.values().copied().max().unwrap_or(0);
        let tied: HashSet<String> = counts
            .into_iter()
            .filter(|(_, count)| *count == top)
            .map(|(value, _)| value.to_owned())
            .collect();
        candidates.sort();
        candidates
            .into_iter()
            .map(|(_, value)| value)
            .find(|value| tied.contains(value))
            .unwrap_or_default()
    }

    /// Settled name translations as rules. A surface binds when some
    /// definer has a real translation, some other entry mentions it, and the
    /// base glossary does not cover it (`known` holds its lowercased
    /// surfaces; explicit rules win).
    pub fn bindings(&self, known: &HashSet<String>) -> Vec<TermRule> {
        let mut rules = Vec::new();
        for (surface, definers) in &self.defines {
            if known.contains(surface) || self.mentions.get(surface).is_none_or(Vec::is_empty) {
                continue;
            }
            let candidates = self.definition_candidates(definers);
            if candidates.is_empty() {
                continue;
            }
            let chosen = Self::chosen_target(candidates);
            let first = definers.iter().min().expect("a surface has a definer");
            let display = clean_text(&self.entries[first].source);
            rules.push(TermRule::new(display, chosen, TermOrigin::Extracted));
        }
        rules
    }

    /// Already-settled sibling lines for a batch, or `""`: the batch keys'
    /// translated siblings outside `exclude`, as `- key: "source" =>
    /// "translated"`, up to eight lines or 800 characters.
    pub fn sibling_context<'a>(
        &self,
        file: &str,
        keys: impl IntoIterator<Item = &'a str>,
        exclude: &HashSet<&str>,
    ) -> String {
        let mut lines: Vec<String> = Vec::new();
        let mut seen: HashSet<&NodeId> = HashSet::new();
        let mut total = 0;
        for key in keys {
            let Some(group) = self.group_of.get(&(file.to_owned(), key.to_owned())) else {
                continue;
            };
            for node in &self.sibling_groups[group] {
                if seen.contains(node) {
                    continue;
                }
                let sibling = &self.entries[node];
                let Some(translated) = sibling.translated.as_deref().filter(|t| !t.is_empty())
                else {
                    continue;
                };
                if exclude.contains(node.1.as_str()) {
                    continue;
                }
                seen.insert(node);
                let line = format!(
                    "- {}: \"{}\" => \"{}\"",
                    node.1,
                    flatten(&sibling.source, SIBLING_FIELD_CHARS),
                    flatten(translated, SIBLING_FIELD_CHARS)
                );
                let length = char_len(&line);
                if !lines.is_empty() && total + length > SIBLING_MAX_CHARS {
                    return lines.join("\n");
                }
                lines.push(line);
                total += length;
                if lines.len() >= SIBLING_MAX_LINES || total >= SIBLING_MAX_CHARS {
                    return lines.join("\n");
                }
            }
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use indexmap::IndexMap;

    use super::{GraphFile, TranslationGraph, is_name_entry, stem};

    fn entries(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn stems_drop_field_segments() {
        assert_eq!(stem("quests[0].title"), "quests[0]");
        assert_eq!(stem("quests[0].description[3]::jsonseg[1]"), "quests[0]");
        assert_eq!(stem("item.mod.x"), "item.mod.x");
        assert_eq!(stem("item.mod.x.tooltip"), "item.mod.x");
        assert_eq!(stem("title"), "title");
    }

    #[test]
    fn name_entries_need_a_name_key_and_a_noun_phrase() {
        assert!(is_name_entry("item.mod.storm_hammer", "Storm Hammer"));
        assert!(!is_name_entry(
            "item.mod.storm_hammer.tooltip",
            "Smashes things."
        ));
        assert!(!is_name_entry("gui.done", "Done"));
        assert!(!is_name_entry("item.mod.x", "Ax"));
    }

    #[test]
    fn mentioned_names_bind_and_siblings_give_context() {
        let source = entries(&[
            ("item.mod.storm_hammer", "Storm Hammer"),
            (
                "item.mod.storm_hammer.tooltip",
                "Hit things with the Storm Hammer",
            ),
            ("item.mod.unused", "Lonely Thing"),
        ]);
        let known = entries(&[("item.mod.storm_hammer", "폭풍 망치")]);
        let graph = TranslationGraph::build([GraphFile {
            file: "a.json",
            source: &source,
            known: &known,
        }]);
        let rules = graph.bindings(&HashSet::new());
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].source, "Storm Hammer");
        assert_eq!(rules[0].target, "폭풍 망치");
        assert!(
            graph
                .bindings(&HashSet::from(["storm hammer".to_owned()]))
                .is_empty()
        );

        let exclude = HashSet::from(["item.mod.storm_hammer.tooltip"]);
        let context = graph.sibling_context("a.json", ["item.mod.storm_hammer.tooltip"], &exclude);
        assert_eq!(
            context,
            "- item.mod.storm_hammer: \"Storm Hammer\" => \"폭풍 망치\""
        );
    }
}
