//! The names a job defines and who mentions them: which rows give a thing
//! its name, and which of those names stand in other rows.
//!
//! It says which names are translated before everything else, and turns their
//! translations into bindings for the rest. Rebuilt per run; keeping
//! translations across runs is the memory's job.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use moru_core::glossary::miner::{clean_text, is_name_key, is_name_value};
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::literal::LiteralMatcher;

/// Shorter surfaces are too ambiguous to anchor a term.
const MIN_SURFACE_CHARS: usize = 3;
/// The same for a name without Latin letters, where two say as much.
const MIN_WIDE_CHARS: usize = 2;
/// Translated names may run longer than their source.
const MAX_TARGET_CHARS: usize = 64;

/// Whether `key: source` defines a game-content name: a name key (`item.`,
/// `block.`, …) and a short noun phrase long enough to be told from others.
pub fn is_name_entry(key: &str, source: &str) -> bool {
    name_surface(key, source).is_some()
}

fn name_surface(key: &str, source: &str) -> Option<String> {
    if !is_name_key(key) {
        return None;
    }
    let cleaned = clean_text(source);
    let least = if cleaned.is_ascii() {
        MIN_SURFACE_CHARS
    } else {
        MIN_WIDE_CHARS
    };
    (cleaned.chars().take(least).count() == least && is_name_value(&cleaned)).then_some(cleaned)
}

/// A row that defines a name: its file's and its own place in the input.
type NodeId = (usize, usize);

#[derive(Debug, Clone)]
struct Node {
    source: String,
    translated: Option<String>,
}

#[derive(Debug, Default)]
pub struct TranslationGraph {
    /// Only the rows that define a name.
    files: IndexMap<String, IndexMap<String, Node>>,
    /// By lower-case surface.
    defines: IndexMap<String, Vec<NodeId>>,
    /// One bit per surface: whether another row has it.
    mentioned: Vec<bool>,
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
        let files: Vec<GraphFile<'a>> = files.into_iter().collect();
        for file in &files {
            // Pieces of one file are one file.
            let at = graph.files.entry(file.file.to_owned());
            let file_id = at.index();
            at.or_default();
            for (i, (key, source)) in file.source.iter().enumerate() {
                if i.is_multiple_of(128) && should_stop() {
                    return None;
                }
                let Some(surface) = name_surface(key, source) else {
                    continue;
                };
                let entries = &mut graph.files[file_id];
                let translated = file.known.get(key).filter(|text| !text.is_empty());
                let (node, _) = entries.insert_full(
                    key.clone(),
                    Node {
                        source: source.clone(),
                        translated: translated.cloned(),
                    },
                );
                let definers = graph.defines.entry(surface.to_lowercase()).or_default();
                if !definers.contains(&(file_id, node)) {
                    definers.push((file_id, node));
                }
            }
        }
        graph.mentioned.resize(graph.defines.len(), false);
        if graph.defines.is_empty() {
            return (!should_stop()).then_some(graph);
        }
        let matcher =
            LiteralMatcher::build(graph.defines.keys().map(String::as_str), &mut should_stop)?;
        for file in &files {
            for (key, source) in file.source {
                let own = name_surface(key, source).map(|surface| surface.to_lowercase());
                let own_id = own
                    .as_deref()
                    .and_then(|surface| graph.defines.get_index_of(surface));
                let text = own.unwrap_or_else(|| clean_text(source).to_lowercase());
                let mentioned = &mut graph.mentioned;
                if !matcher.visit(
                    &text,
                    |id| {
                        if Some(id) != own_id {
                            mentioned[id] = true;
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

    /// Settle a row with a usable translation, freshly produced by this run.
    pub fn record_translation(&mut self, file: &str, key: &str, translated: &str) {
        if let Some(node) = self
            .files
            .get_mut(file)
            .and_then(|entries| entries.get_mut(key))
        {
            node.translated = (!translated.is_empty()).then(|| translated.to_owned());
        }
    }

    /// Whether an entry defines `name` in any letter case, so its settled
    /// translation binds the name for the rest of the run.
    pub fn defines(&self, name: &str) -> bool {
        self.defines.contains_key(&clean_text(name).to_lowercase())
    }

    /// Whether `name` is defined and other rows have it.
    pub fn is_mentioned(&self, name: &str) -> bool {
        self.defines
            .get_index_of(&clean_text(name).to_lowercase())
            .is_some_and(|id| self.mentioned[id])
    }

    fn node_name(&self, (file, key): NodeId) -> (&str, &str) {
        let (file, entries) = self.files.get_index(file).expect("defining file");
        let (key, _) = entries.get_index(key).expect("defining entry");
        (file, key)
    }

    fn binding_target(&self, (file, key): NodeId) -> Option<String> {
        let translated = self.files[file][key].translated.as_deref()?;
        let target = clean_text(translated);
        (!target.is_empty() && target.chars().count() <= MAX_TARGET_CHARS).then_some(target)
    }

    /// Settled name translations as rules. A surface binds when some
    /// definer has a real translation, some other entry mentions it, and the
    /// base glossary does not cover it (`known` holds its lowercased
    /// surfaces; explicit rules win).
    pub fn bindings(&self, known: &HashSet<String>) -> Vec<TermRule> {
        let names = self.bindings_controlled(known, || false);
        let names = names.expect("uninterrupted graph bindings");
        names.into_iter().map(|(rule, _)| rule).collect()
    }

    /// [`TranslationGraph::bindings`], each with the files that call it so.
    pub fn bindings_controlled(
        &self,
        known: &HashSet<String>,
        mut should_stop: impl FnMut() -> bool,
    ) -> Option<Vec<(TermRule, Vec<&str>)>> {
        let mut rules = Vec::new();
        for (id, (surface, definers)) in self.defines.iter().enumerate() {
            if id.is_multiple_of(128) && should_stop() {
                return None;
            }
            if !self.mentioned[id] || known.contains(surface) {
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
            let winner = targets.into_iter().max_by_key(|(_, (count, earliest))| {
                (*count, std::cmp::Reverse(self.node_name(*earliest)))
            });
            if let Some((target, _)) = winner {
                let display = clean_text(&self.files[first.0][first.1].source);
                let agree = definers
                    .iter()
                    .filter(|&&node| self.binding_target(node).as_ref() == Some(&target))
                    .map(|&node| self.node_name(node).0)
                    .collect();
                rules.push((TermRule::new(display, target, TermOrigin::Extracted), agree));
            }
        }
        (!should_stop()).then_some(rules)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use indexmap::IndexMap;

    use super::{GraphFile, TranslationGraph, is_name_entry};

    fn entries(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn name_entries_need_a_name_key_and_a_noun_phrase() {
        assert!(is_name_entry("item.mod.storm_hammer", "Storm Hammer"));
        assert!(is_name_entry("item.mod.core", "잉걸불 핵"));
        assert!(is_name_entry("item.mod.bow", "長弓"));
        assert!(!is_name_entry(
            "item.mod.storm_hammer.tooltip",
            "Smashes things"
        ));
        assert!(!is_name_entry("gui.done", "Done"));
        assert!(!is_name_entry("item.mod.x", "Ax"));
    }

    #[test]
    fn a_mentioned_name_binds_wherever_and_however_it_is_mentioned() {
        let source = entries(&[
            ("item.mod.storm_hammer", "Storm Hammer"),
            ("item.mod.lamp", "Pale Lamp"),
            ("item.mod.unused", "Lonely Thing"),
        ]);
        let elsewhere = entries(&[
            (
                "quests[0].description[0]",
                "Swing the &6Storm Hammer&r at it.",
            ),
            ("quests[0].description[1]", "Take a $(item)Pale Lamp$(0)."),
        ]);
        let known = entries(&[("item.mod.storm_hammer", "폭풍 망치")]);
        let mut graph = TranslationGraph::build([
            GraphFile {
                file: "a.json",
                source: &source,
                known: &known,
            },
            GraphFile {
                file: "quests.snbt",
                source: &elsewhere,
                known: &IndexMap::new(),
            },
        ]);
        assert!(graph.is_mentioned("Storm Hammer") && graph.is_mentioned("pale lamp"));
        assert!(!graph.is_mentioned("Lonely Thing") && !graph.is_mentioned("Nothing"));
        graph.record_translation("a.json", "item.mod.lamp", "창백한 등");
        let rules: Vec<_> = graph
            .bindings(&HashSet::new())
            .into_iter()
            .map(|rule| (rule.source, rule.target))
            .collect();
        assert_eq!(
            rules,
            [
                ("Storm Hammer".to_owned(), "폭풍 망치".to_owned()),
                ("Pale Lamp".to_owned(), "창백한 등".to_owned())
            ]
        );
        let known = HashSet::from(["storm hammer".to_owned(), "pale lamp".to_owned()]);
        assert!(graph.bindings(&known).is_empty());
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
                polls == 3
            })
            .is_none()
        );
        let graph = TranslationGraph::build([file()]);
        let known = HashSet::new();
        let mut polls = 0;
        assert!(
            graph
                .bindings_controlled(&known, || {
                    polls += 1;
                    polls == 1
                })
                .is_none()
        );
    }
}
