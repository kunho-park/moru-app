//! Which rules reach one batch's prompt.
//!
//! A rule is relevant when one of its surfaces occurs in the batch text: a
//! single-word surface as a whole word, a multi-word one between word
//! boundaries. On top of that:
//!
//! 1. Origins: when several rules give the same source term (same key
//!    scope) different readings, only the highest [`TermOrigin::precedence`]
//!    survives — manual, then vanilla, then community, then extracted; list
//!    order breaks ties.
//! 2. Key scope, per key: a rule on a surface some scoped rule also claims
//!    must win the precedence contest of [`TermRule::scope_rank`] for at
//!    least one batch key whose text holds that surface. A scoped rule
//!    covering the key beats an unscoped one, the more specific scope beats
//!    the broader one, and on a full tie the rule listed first wins.
//!
//! [`TermOrigin::precedence`]: super::TermOrigin::precedence

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use indexmap::IndexMap;

use super::{TermOrigin, TermRule};
use crate::literal::LiteralMatcher;

/// Immutable vocabulary shared by every worker. The index is built only after
/// harvesting and belongs to exactly these rows (including their input order).
#[derive(Clone, Default)]
pub struct IndexedTerms {
    rules: Arc<Vec<TermRule>>,
    compiled: Arc<OnceLock<Compiled>>,
}

impl std::fmt::Debug for IndexedTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexedTerms")
            .field("rule_count", &self.rules.len())
            .finish()
    }
}

fn append_lowercase(out: &mut String, text: &str) {
    if text.is_ascii() {
        let start = out.len();
        out.push_str(text);
        out[start..].make_ascii_lowercase();
    } else {
        // str::to_lowercase, unlike per-char folding, handles final sigma.
        out.push_str(&text.to_lowercase());
    }
}

struct Group {
    first: usize,
    others: Vec<usize>,
    scoped: bool,
}

struct Compiled {
    matcher: LiteralMatcher,
    groups: IndexMap<String, Group>,
    // Vanilla has thousands of unscoped names and few homographs. When
    // testing keys individually, avoid enumerating unrelated overlaps.
    scoped: Option<(LiteralMatcher, Vec<usize>)>,
}

impl IndexedTerms {
    pub(crate) fn from_shared(rules: Arc<Vec<TermRule>>) -> Self {
        Self {
            rules,
            compiled: Arc::default(),
        }
    }

    pub fn new(rules: Vec<TermRule>) -> Self {
        Self::from_shared(Arc::new(rules))
    }

    pub fn new_controlled(rules: Vec<TermRule>, stop: impl Fn() -> bool) -> Option<Self> {
        let terms = Self::from_shared(Arc::new(rules));
        terms.prepare(stop).then_some(terms)
    }

    pub fn rules(&self) -> &[TermRule] {
        &self.rules
    }

    pub(crate) fn append(&mut self, rules: Vec<TermRule>) {
        if !rules.is_empty() {
            self.compiled = Arc::default();
            Arc::make_mut(&mut self.rules).extend(rules);
        }
    }

    pub fn prepare(&self, stop: impl Fn() -> bool) -> bool {
        self.compiled(&stop).is_some()
    }

    fn compiled(&self, stop: &impl Fn() -> bool) -> Option<&Compiled> {
        if stop() {
            return None;
        }
        if self.compiled.get().is_none() {
            let compiled = Compiled::build(&self.rules, stop)?;
            let _ = self.compiled.set(compiled);
        }
        self.compiled.get()
    }

    pub fn select<K: AsRef<str>, V: AsRef<str>>(
        &self,
        texts: impl IntoIterator<Item = (K, V)>,
    ) -> Vec<TermRule> {
        self.select_controlled(texts, || false)
            .expect("not stopped")
    }

    pub fn select_controlled<K: AsRef<str>, V: AsRef<str>>(
        &self,
        texts: impl IntoIterator<Item = (K, V)>,
        stop: impl Fn() -> bool,
    ) -> Option<Vec<TermRule>> {
        let compiled = self.compiled(&stop)?;
        compiled.select(&self.rules, texts, &stop)
    }

    /// A graph binding is a fallback for an installed name. A surface with
    /// an unscoped reading can veto it directly. For scoped homographs only
    /// reserve the aliases of rules that actually win for a key in this pack.
    /// Stream borrowed entries; never construct a whole-pack prompt.
    pub fn known_for_bindings<K: AsRef<str>, V: AsRef<str>>(
        &self,
        texts: impl IntoIterator<Item = (K, V)>,
        stop: impl Fn() -> bool,
    ) -> Option<HashSet<String>> {
        let compiled = self.compiled(&stop)?;
        let mut known = HashSet::with_capacity(compiled.groups.len());
        for (surface, group) in &compiled.groups {
            if stop() {
                return None;
            }
            if group
                .members()
                .any(|id| self.rules[id].key_scope.is_empty())
            {
                known.insert(surface.clone());
            }
        }
        if known.len() != compiled.groups.len() {
            let mut winners = HashSet::new();
            let mut matched = HashSet::new();
            let mut lowered = String::new();
            let mut seen = HashSet::new();
            for (key, text) in texts {
                if stop() {
                    return None;
                }
                seen.clear();
                lowered.clear();
                append_lowercase(&mut lowered, text.as_ref());
                if !compiled.visit_scoped(
                    &lowered,
                    |id| {
                        let group = &compiled.groups[id];
                        if group.scoped
                            && seen.insert(id)
                            && let Some(winner) = group.pick(&self.rules, key.as_ref())
                        {
                            winners.insert((id, winner));
                        }
                    },
                    &stop,
                ) {
                    return None;
                }
                // A shorter scoped phrase can occur yet never win against
                // a longer phrase. Only test overlap on entries containing
                // a scoped surface; collect matches independently of keys.
                if !seen.is_empty()
                    && !compiled.matcher.visit(
                        &lowered,
                        |id| {
                            if seen.contains(&id) {
                                matched.insert(id);
                            }
                        },
                        &stop,
                    )
                {
                    return None;
                }
            }
            for (surface_id, id) in winners {
                if stop() {
                    return None;
                }
                if !matched.contains(&surface_id) {
                    continue;
                }
                for surface in self.rules[id].surfaces() {
                    known.insert(surface.to_lowercase());
                }
            }
        }
        Some(known)
    }
}

impl Group {
    fn members(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.first).chain(self.others.iter().copied())
    }

    fn pick(&self, rules: &[TermRule], key: &str) -> Option<usize> {
        // Strict > retains the first listed member on a tie.
        let mut best = None;
        for id in self.members() {
            if let Some(rank) = rules[id].scope_rank(key)
                && best.is_none_or(|(prev, _)| rank > prev)
            {
                best = Some((rank, id));
            }
        }
        best.map(|(_, id)| id)
    }
}

impl Compiled {
    fn build(rules: &[TermRule], stop: &impl Fn() -> bool) -> Option<Self> {
        // Resolve origins once per run. Within the winning origin distinct
        // readings survive, but identical readings are not repeated.
        let mut identities = HashMap::new();
        for rule in rules {
            if stop() {
                return None;
            }
            let rank = rule.origin.precedence();
            identities
                .entry((rule.source.to_lowercase(), rule.key_scope.as_slice()))
                .and_modify(|best: &mut u8| *best = (*best).max(rank))
                .or_insert(rank);
        }
        let mut groups = IndexMap::new();
        let mut readings = HashSet::with_capacity(identities.len());
        for (id, rule) in rules.iter().enumerate() {
            if stop() {
                return None;
            }
            let source = rule.source.to_lowercase();
            let (identity, &best) =
                identities.get_key_value(&(source, rule.key_scope.as_slice()))?;
            if best != rule.origin.precedence()
                || !readings.insert((identity, rule.target.as_str()))
            {
                continue;
            }
            for surface in std::iter::once(&rule.source).chain(&rule.aliases) {
                if surface.trim().is_empty() {
                    continue;
                }
                let group = groups
                    .entry(surface.to_lowercase())
                    .or_insert_with(|| Group {
                        first: id,
                        others: Vec::new(),
                        scoped: false,
                    });
                if id != group.first && group.others.last() != Some(&id) {
                    group.others.push(id);
                }
                group.scoped |= !rule.key_scope.is_empty();
            }
        }
        drop(readings);
        drop(identities);
        let matcher = LiteralMatcher::build(groups.keys().map(String::as_str), stop)?;
        let ids: Vec<_> = groups
            .values()
            .enumerate()
            .filter_map(|(id, group)| group.scoped.then_some(id))
            .collect();
        let scoped = if ids.is_empty() || ids.len() == groups.len() {
            None
        } else {
            let patterns = ids
                .iter()
                .map(|&id| groups.get_index(id).unwrap().0.as_str());
            Some((LiteralMatcher::build(patterns, stop)?, ids))
        };
        Some(Self {
            matcher,
            groups,
            scoped,
        })
    }

    fn visit_scoped(
        &self,
        text: &str,
        mut hit: impl FnMut(usize),
        stop: &impl Fn() -> bool,
    ) -> bool {
        if let Some((matcher, ids)) = &self.scoped {
            matcher.visit_all(text, |id| hit(ids[id]), stop)
        } else {
            self.matcher.visit_all(text, hit, stop)
        }
    }

    fn select<K: AsRef<str>, V: AsRef<str>>(
        &self,
        rules: &[TermRule],
        texts: impl IntoIterator<Item = (K, V)>,
        stop: &impl Fn() -> bool,
    ) -> Option<Vec<TermRule>> {
        if self.groups.is_empty() {
            return Some(Vec::new());
        }
        // Preserve v1's space-joined batch matching, including phrases
        // spanning entry boundaries. Scoped terms still require a real key.
        let mut combined = String::new();
        let mut keys = Vec::new();
        for (key, text) in texts {
            if stop() {
                return None;
            }
            if !keys.is_empty() {
                combined.push(' ');
            }
            let start = combined.len();
            append_lowercase(&mut combined, text.as_ref());
            keys.push((key, start..combined.len()));
        }
        let mut hits = HashSet::new();
        if !self.matcher.visit(
            &combined,
            |id| {
                hits.insert(id);
            },
            stop,
        ) {
            return None;
        }
        let mut selected = BTreeSet::new();
        hits.retain(|&id| {
            let group = &self.groups[id];
            if !group.scoped {
                selected.extend(group.members());
            }
            group.scoped
        });
        if !hits.is_empty() {
            let mut seen = HashSet::new();
            for (key, range) in keys {
                seen.clear();
                if !self.visit_scoped(
                    &combined[range],
                    |id| {
                        if hits.contains(&id)
                            && seen.insert(id)
                            && let Some(winner) = self.groups[id].pick(rules, key.as_ref())
                        {
                            selected.insert(winner);
                        }
                    },
                    stop,
                ) {
                    return None;
                }
            }
        }
        Some(selected.into_iter().map(|id| rules[id].clone()).collect())
    }
}

/// The rules the batch `texts` (`key -> source text`) is prompted with, in
/// their input order.
pub fn select_terms<K, V>(
    rules: &[TermRule],
    texts: impl IntoIterator<Item = (K, V)>,
) -> Vec<TermRule>
where
    K: AsRef<str>,
    V: AsRef<str>,
{
    let stop = || false;
    Compiled::build(rules, &stop)
        .and_then(|compiled| compiled.select(rules, texts, &stop))
        .expect("not stopped")
}

/// How a prompt credits a saved rule: the mod's own translation, the game's
/// own name, or the user's glossary (v1's wording, which v1 also used for
/// the game's rules).
pub fn rule_note(rule: &TermRule) -> String {
    if rule.from_mod {
        "existing mod translation".to_owned()
    } else if rule.origin == TermOrigin::Vanilla {
        "Minecraft's own name".to_owned()
    } else {
        format!("user glossary ({})", rule.origin)
    }
}

/// The rules as the prompt's glossary section, in v1's wording, each line
/// credited by [`rule_note`].
pub fn render_terms(rules: &[TermRule]) -> String {
    render_terms_with(rules, rule_note)
}

/// [`render_terms`] with a caller-chosen note per rule (v1 noted harvested
/// mod terms `existing mod translation`); an empty note drops the suffix.
/// Scoped rules carry their key space and the header gains a one-line
/// instruction; a glossary without scopes renders as it always did.
pub fn render_terms_with(rules: &[TermRule], note: impl Fn(&TermRule) -> String) -> String {
    if rules.is_empty() {
        return String::new();
    }
    let mut lines = Vec::with_capacity(rules.len() + 1);
    let mut header = "## Term Rules (MUST follow these translations)".to_owned();
    if rules.iter().any(|rule| !rule.key_scope.is_empty()) {
        header.push_str(
            "\n(적용 키가 붙은 규칙은 그 키에만 적용하고, 나머지 키에는 적용 키 없는 규칙을 적용하세요)",
        );
    }
    lines.push(header);
    for rule in rules {
        // v1 kept aliases as a sorted set; its store rules were [source].
        let mut aliases: Vec<&str> = std::iter::once(rule.source.as_str())
            .chain(rule.aliases.iter().map(String::as_str))
            .collect();
        aliases.sort_unstable();
        aliases.dedup();
        let mut line = format!("- **{}** → **{}**", aliases.join(", "), rule.target);
        if !rule.key_scope.is_empty() {
            line.push_str(&format!(" (적용 키: {})", rule.key_scope.join(", ")));
        }
        line.push_str(" (스타일: 용어 고정)");
        let note = note(rule);
        if !note.is_empty() {
            line.push_str(&format!(" — {note}"));
        }
        lines.push(line);
    }
    lines.join("\n")
}
