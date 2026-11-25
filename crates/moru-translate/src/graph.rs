//! v1's translation graph: which entries define a game name, which entries
//! mention it, and which entries are siblings (`quests[0].title` and
//! `quests[0].description[*]`).
//!
//! It drives the name-first wave, turns settled name translations into
//! glossary bindings for everything after, and gives each batch the
//! already-translated lines of its siblings. Rebuilt per run; keeping
//! translations across runs is the memory's job.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use moru_core::glossary::miner::{clean_text, is_name_value, name_key_prefix};
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::literal::LiteralMatcher;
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

fn char_len(text: &str) -> usize {
    text.chars().count()
}

/// Whether `key: source` defines a game-content name: a name-key prefix
/// (`item.`, `block.`, …) and a short noun phrase of at least three
/// characters.
pub fn is_name_entry(key: &str, source: &str) -> bool {
    name_surface(key, source).is_some()
}

fn name_surface(key: &str, source: &str) -> Option<String> {
    name_key_prefix(key)?;
    let cleaned = clean_text(source);
    (cleaned.chars().take(MIN_SURFACE_CHARS).count() == MIN_SURFACE_CHARS
        && is_name_value(&cleaned))
    .then_some(cleaned)
}

/// The sibling-group stem of a key: the last segment goes when it names a
/// field of its parent (`title`, `description[2]`, …).
pub fn stem(key: &str) -> String {
    key_stem(key).to_owned()
}

fn key_stem(key: &str) -> &str {
    let base = JSONSEG_RE.find(key).map_or(key, |m| &key[..m.start()]);
    let Some((head, last)) = base.rsplit_once('.') else {
        return base;
    };
    let field = TRAILING_INDEX_RE
        .find(last)
        .map_or(last, |m| &last[..m.start()]);
    if !head.is_empty()
        && SIBLING_FIELDS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(field))
    {
        head
    } else {
        base
    }
}

/// Whitespace collapsed, cut to `limit` characters.
fn flatten(text: &str, limit: usize) -> String {
    text.split_whitespace()
        .flat_map(|word| std::iter::once(' ').chain(word.chars()))
        .skip(1)
        .take(limit)
        .collect()
}

/// Stable insertion indices into the nested file and entry maps.
type NodeId = (usize, usize);

#[derive(Debug, Clone)]
struct Node {
    source: String,
    translated: Option<String>,
    definition: Option<usize>,
    group: Option<usize>,
}

#[derive(Debug, Default)]
pub struct TranslationGraph {
    /// Only definitions and members of non-singleton sibling groups need to
    /// survive construction. Borrowed file/key lookups allocate nothing.
    files: IndexMap<String, IndexMap<String, Node>>,
    defines: IndexMap<String, Vec<NodeId>>,
    /// One bit per surface: no per-mention adjacency is ever consumed.
    mentioned: Vec<bool>,
    /// Settled members only, in original file order even after later updates.
    settled_siblings: Vec<BTreeSet<usize>>,
}

/// One file of the graph: its path, source entries and the real
/// translations already vetted by the lane.
pub struct GraphFile<'a> {
    pub file: &'a str,
    pub source: &'a IndexMap<String, String>,
    pub known: &'a IndexMap<String, String>,
}

impl TranslationGraph {
    pub fn build<'a>(files: impl IntoIterator<Item = GraphFile<'a>>) -> TranslationGraph {
        Self::build_controlled(files, || false).expect("uninterrupted graph build")
    }

    pub fn build_controlled<'a>(
        files: impl IntoIterator<Item = GraphFile<'a>>,
        mut should_stop: impl FnMut() -> bool,
    ) -> Option<Self> {
        let mut graph = Self::default();
        // A path normally arrives once: borrow its maps without copying.
        // If callers supply pieces of the same file, index one logical file
        // (later values replace earlier ones) so sibling IDs remain stable.
        let mut inputs = IndexMap::new();
        for file in files {
            if should_stop() {
                return None;
            }
            match inputs.entry(file.file) {
                indexmap::map::Entry::Vacant(slot) => {
                    slot.insert((Cow::Borrowed(file.source), Cow::Borrowed(file.known)));
                }
                indexmap::map::Entry::Occupied(mut slot) => {
                    let (source, known) = slot.get_mut();
                    let source = source.to_mut();
                    let known = known.to_mut();
                    for (i, (key, text)) in file.source.iter().enumerate() {
                        if i.is_multiple_of(128) && should_stop() {
                            return None;
                        }
                        source.insert(key.clone(), text.clone());
                        if let Some(value) = file.known.get(key) {
                            known.insert(key.clone(), value.clone());
                        } else {
                            known.swap_remove(key);
                        }
                    }
                }
            }
        }
        for (file_id, (&file, (source, known))) in inputs.iter().enumerate() {
            let mut entries = IndexMap::new();
            // Stems borrow keys from the source file. Only the second member
            // creates a group, so ordinary standalone keys own no group data.
            let mut first = HashMap::new();
            let mut groups = vec![None; source.len()];
            for (i, key) in source.keys().enumerate() {
                if i.is_multiple_of(128) && should_stop() {
                    return None;
                }
                let first = *first.entry(key_stem(key)).or_insert(i);
                if first != i {
                    let group = *groups[first].get_or_insert_with(|| {
                        graph.settled_siblings.push(BTreeSet::new());
                        graph.settled_siblings.len() - 1
                    });
                    groups[i] = Some(group);
                }
            }
            drop(first);
            for (i, ((key, source), group)) in source.iter().zip(groups).enumerate() {
                if i.is_multiple_of(128) && should_stop() {
                    return None;
                }
                let node = entries.len();
                let definition = name_surface(key, source).map(|surface| {
                    let entry = graph.defines.entry(surface.to_lowercase());
                    let id = entry.index();
                    entry.or_default().push((file_id, node));
                    id
                });
                if group.is_none() && definition.is_none() {
                    continue;
                }
                let translated = known.get(key).filter(|t| !t.is_empty()).cloned();
                if let Some(group) = group
                    && translated.is_some()
                {
                    graph.settled_siblings[group].insert(node);
                }
                entries.insert(
                    key.clone(),
                    Node {
                        source: source.clone(),
                        translated,
                        definition,
                        group,
                    },
                );
            }
            graph.files.insert(file.to_owned(), entries);
        }
        graph.mentioned.resize(graph.defines.len(), false);
        if graph.defines.is_empty() {
            return (!should_stop()).then_some(graph);
        }
        let matcher =
            LiteralMatcher::build(graph.defines.keys().map(String::as_str), &mut should_stop)?;
        for (file_id, (source, _)) in inputs.values().enumerate() {
            for (key, source) in source.iter() {
                let definition = graph.files[file_id]
                    .get(key)
                    .and_then(|node| node.definition);
                let cleaned;
                let text = if let Some(id) = definition {
                    graph
                        .defines
                        .get_index(id)
                        .expect("indexed surface")
                        .0
                        .as_str()
                } else {
                    cleaned = clean_text(source).to_lowercase();
                    &cleaned
                };
                if !matcher.visit(
                    text,
                    |id| {
                        if Some(id) != definition {
                            graph.mentioned[id] = true;
                        }
                    },
                    &mut should_stop,
                ) {
                    return None;
                }
            }
        }
        Some(graph)
    }

    /// Settle a node with a usable translation, freshly produced by this run.
    pub fn record_translation(&mut self, file: &str, key: &str, translated: &str) {
        let Some(entries) = self.files.get_mut(file) else {
            return;
        };
        if let Some((id, _, node)) = entries.get_full_mut(key) {
            if let Some(group) = node.group {
                if translated.is_empty() {
                    self.settled_siblings[group].remove(&id);
                } else if node.translated.is_none() {
                    self.settled_siblings[group].insert(id);
                }
            }
            node.translated = (!translated.is_empty()).then(|| translated.to_owned());
        }
    }

    /// Whether an entry defines `name` in any letter case, so its settled
    /// translation binds the name for the rest of the run.
    pub fn defines(&self, name: &str) -> bool {
        self.defines.contains_key(&clean_text(name).to_lowercase())
    }

    fn node_name(&self, (file, key): NodeId) -> (&str, &str) {
        let (file, entries) = self.files.get_index(file).expect("defining file");
        let (key, _) = entries.get_index(key).expect("defining entry");
        (file, key)
    }

    fn binding_target(&self, (file, key): NodeId) -> Option<String> {
        let translated = self.files[file][key].translated.as_deref()?;
        let target = clean_text(translated);
        (!target.is_empty() && char_len(&target) <= MAX_TARGET_CHARS).then_some(target)
    }

    /// Settled name translations as rules. A surface binds when some
    /// definer has a real translation, some other entry mentions it, and the
    /// base glossary does not cover it (`known` holds its lowercased
    /// surfaces; explicit rules win).
    pub fn bindings(&self, known: &HashSet<String>) -> Vec<TermRule> {
        self.bindings_controlled(known, || false)
            .expect("uninterrupted graph bindings")
    }

    pub fn bindings_controlled(
        &self,
        known: &HashSet<String>,
        mut should_stop: impl FnMut() -> bool,
    ) -> Option<Vec<TermRule>> {
        let mut rules = Vec::new();
        for (id, (surface, definers)) in self.defines.iter().enumerate() {
            if id.is_multiple_of(128) && should_stop() {
                return None;
            }
            if !self.mentioned[id] || known.contains(surface) {
                continue;
            }
            if let &[node] = definers.as_slice() {
                if let Some(target) = self.binding_target(node) {
                    let display = clean_text(&self.files[node.0][node.1].source);
                    rules.push(TermRule::new(display, target, TermOrigin::Extracted));
                }
                continue;
            }
            let mut targets = HashMap::<String, (usize, NodeId)>::new();
            let mut first = definers[0];
            for (i, &node) in definers.iter().enumerate() {
                if i.is_multiple_of(128) && should_stop() {
                    return None;
                }
                let name = self.node_name(node);
                if name < self.node_name(first) {
                    first = node;
                }
                let Some(target) = self.binding_target(node) else {
                    continue;
                };
                let (count, earliest) = targets.entry(target).or_insert((0, node));
                *count += 1;
                if name < self.node_name(*earliest) {
                    *earliest = node;
                }
            }
            // Most frequent translation wins, then the smallest (file, key)
            // among its definers. Hash iteration order never breaks a tie.
            let mut winner = None;
            for (i, (target, (count, earliest))) in targets.into_iter().enumerate() {
                if i.is_multiple_of(128) && should_stop() {
                    return None;
                }
                let rank = (count, std::cmp::Reverse(self.node_name(earliest)));
                if winner.as_ref().is_none_or(|(best, _)| rank > *best) {
                    winner = Some((rank, target));
                }
            }
            if let Some((_, target)) = winner {
                let display = clean_text(&self.files[first.0][first.1].source);
                rules.push(TermRule::new(display, target, TermOrigin::Extracted));
            }
        }
        (!should_stop()).then_some(rules)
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
        let Some(entries) = self.files.get(file) else {
            return String::new();
        };
        let mut seen = HashSet::new();
        let mut total = 0;
        for key in keys {
            let Some(group) = entries.get(key).and_then(|node| node.group) else {
                continue;
            };
            if !seen.insert(group) {
                continue;
            }
            for &index in &self.settled_siblings[group] {
                let (key, sibling) = entries.get_index(index).expect("settled sibling");
                let Some(translated) = sibling.translated.as_deref() else {
                    continue;
                };
                if exclude.contains(key.as_str()) {
                    continue;
                }
                let line = format!(
                    "- {}: \"{}\" => \"{}\"",
                    key,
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

    #[test]
    fn large_distinct_names_bind_even_at_the_end_of_the_dictionary() {
        // Long divergent literals (rather than an artificial common prefix)
        // are what made the former alternation exceed the regex program limit.
        let mut source = IndexMap::new();
        let mut known = IndexMap::new();
        let mut expected = Vec::new();
        for i in 0..18_000u64 {
            let hash = i.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let name = format!("Shard{hash:016x} of Realm{:016x}", hash.rotate_left(23));
            let key = format!("item.pack.shard_{i}");
            if i == 0 || i == 17_999 {
                known.insert(key.clone(), format!("조각 {i}"));
                expected.push(name.clone());
            }
            source.insert(key, name);
        }
        source.insert(
            "quest.text".into(),
            format!("Collect {} and {}.", expected[0], expected[1]),
        );
        let graph = TranslationGraph::build([GraphFile {
            file: "names",
            source: &source,
            known: &known,
        }]);
        let rules = graph.bindings(&HashSet::new());
        assert_eq!(
            rules.iter().map(|r| &r.source).collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
        assert_eq!(rules.last().unwrap().target, "조각 17999");
    }

    #[test]
    fn boundaries_and_leftmost_longest_phrases_keep_independent_words() {
        let source = entries(&[
            ("item.0", "Red"),
            ("item.1", "Red Rune"),
            ("item.2", "Red Rune Gate"),
            ("item.3", "Rune Gate"),
            ("item.4", "Blue Stone"),
            ("item.5", "Blue Stone Door"),
            ("item.6", "Glow Rod"),
            ("item.7", "Arc+"),
            (
                "quest",
                "Red Rune Gate! Blue Stone Doors. πGlow Rod; Glow Rod\u{301}; XGlow Rod; Glow Rod_tail; Arc+charged.",
            ),
        ]);
        let graph = TranslationGraph::build([GraphFile {
            file: "pack",
            source: &source,
            known: &source,
        }]);
        let names: Vec<_> = graph
            .bindings(&HashSet::new())
            .into_iter()
            .map(|r| r.source)
            .collect();
        assert_eq!(names, ["Red", "Red Rune Gate", "Blue Stone", "Arc+"]);
    }

    #[test]
    fn duplicate_names_are_not_external_mentions_and_ties_use_file_then_key() {
        let source = entries(&[
            ("item.b", "Storm Bow"),
            ("item.a", "STORM BOW"),
            ("item.c", "Other Thing"),
        ]);
        let known = entries(&[("item.b", "나"), ("item.a", "가"), ("item.c", "물건")]);
        let elsewhere = entries(&[("item.b", "Other Thing"), ("quest", "Use the Storm Bow.")]);
        let graph = TranslationGraph::build([
            GraphFile {
                file: "z",
                source: &elsewhere,
                known: &known,
            },
            GraphFile {
                file: "a",
                source: &source,
                known: &known,
            },
        ]);
        let bound = graph.bindings(&HashSet::new());
        assert_eq!(bound.len(), 1);
        assert_eq!((&*bound[0].source, &*bound[0].target), ("STORM BOW", "가"));
    }

    #[test]
    fn sparse_sibling_set_follows_source_order_not_settlement_order() {
        let source: IndexMap<_, _> = (0..4096)
            .map(|i| (format!("quest.description[{i}]"), i.to_string()))
            .collect();
        let mut graph = TranslationGraph::build([GraphFile {
            file: "quest",
            source: &source,
            known: &IndexMap::new(),
        }]);
        graph.record_translation("quest", "quest.description[4094]", "끝");
        graph.record_translation("quest", "quest.description[2]", "처음");
        graph.record_translation("quest", "quest.description[4]", "제외");
        let exclude = HashSet::from(["quest.description[4]"]);
        let keys = source.keys().map(String::as_str);
        assert_eq!(
            graph.sibling_context("quest", keys, &exclude),
            "- quest.description[2]: \"2\" => \"처음\"\n- quest.description[4094]: \"4094\" => \"끝\""
        );
        graph.record_translation("quest", "quest.description[2]", "");
        assert_eq!(
            graph.sibling_context("quest", ["quest.description[1]"], &exclude),
            "- quest.description[4094]: \"4094\" => \"끝\""
        );
    }

    #[test]
    fn graph_construction_and_bindings_can_be_interrupted_within_one_large_file() {
        let source: IndexMap<_, _> = (0..1024)
            .map(|i| (format!("item.{i}"), format!("Moon Stone {i}")))
            .collect();
        let file = || GraphFile {
            file: "pack",
            source: &source,
            known: &source,
        };
        let mut polls = 0;
        assert!(
            TranslationGraph::build_controlled([file()], || {
                polls += 1;
                polls == 4
            })
            .is_none()
        );
        assert_eq!(polls, 4);
        let graph = TranslationGraph::build([file()]);
        let mut polls = 0;
        assert!(
            graph
                .bindings_controlled(&HashSet::new(), || {
                    polls += 1;
                    polls == 3
                })
                .is_none()
        );
    }
}
