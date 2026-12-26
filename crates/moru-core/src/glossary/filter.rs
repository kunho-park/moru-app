//! Which rules reach one batch's prompt.
//!
//! A rule is relevant when one of its surfaces, or another of its [forms](forms_of),
//! occurs in what a player reads of the batch, whatever codes colour it: a
//! single-word surface as a whole word, a multi-word one between word
//! boundaries. On top of that:
//!
//! 1. Origins: when several rules give the same source term (same key
//!    scope) different readings, only the highest [`TermOrigin::precedence`]
//!    survives — manual, then vanilla, then community, then extracted; list
//!    order breaks ties. Two readings of one origin both survive: they are
//!    two meanings, and [`TermRule::note`] tells them apart.
//! 2. Key scope, per key: a rule on a surface some scoped rule also claims
//!    must win the precedence contest of [`TermRule::scope_rank`] for at
//!    least one batch key whose text holds that surface. A scoped rule
//!    covering the key beats an unscoped one, the more specific scope beats
//!    the broader one, and on a full tie the rule listed first wins.
//!
//! [`TermOrigin::precedence`]: super::TermOrigin::precedence

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use indexmap::IndexMap;

use super::TermRule;
use crate::literal::LiteralMatcher;
use crate::placeholder::plain;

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

/// What a player reads of `text`, in lower case. A name may go on in the
/// next line.
fn append_read(out: &mut String, text: &str) {
    let seen = plain(text);
    if !seen.contains('\n') {
        return append_lowercase(out, &seen);
    }
    for (at, line) in seen.split('\n').enumerate() {
        if at > 0 {
            out.push(' ');
        }
        append_lowercase(out, line.trim());
    }
}

struct Group {
    first: usize,
    others: Vec<usize>,
    scoped: bool,
}

/// Finds groups by their surfaces and the other forms of those.
struct Surfaces {
    matcher: LiteralMatcher,
    /// The group of each pattern.
    groups: Vec<usize>,
}

impl Surfaces {
    fn build(
        groups: &IndexMap<String, Group>,
        ids: impl Iterator<Item = usize> + Clone,
        stop: &impl Fn() -> bool,
    ) -> Option<Self> {
        let mut forms: IndexMap<Cow<'_, str>, usize> = IndexMap::new();
        for id in ids.clone() {
            forms.insert(Cow::Borrowed(groups.get_index(id)?.0), id);
        }
        for id in ids {
            if stop() {
                return None;
            }
            for form in forms_of(groups.get_index(id)?.0) {
                // What another rule is about stays that rule's.
                if !groups.contains_key(&form) {
                    forms.entry(Cow::Owned(form)).or_insert(id);
                }
            }
        }
        Some(Self {
            matcher: LiteralMatcher::build(forms.keys().map(|form| &**form), stop)?,
            groups: forms.into_values().collect(),
        })
    }
}

/// What else a text may call the thing `surface` names. One word is told from
/// another by its ending: a family of blocks called `Reds` says nothing about
/// `red`, nor `Holds` about `hold`, so it is found in its plural alone.
pub(crate) fn forms_of(surface: &str) -> Vec<String> {
    let mut forms = inflected(surface);
    if !surface.contains(' ') {
        forms.retain(|form| form.len() > surface.len());
    }
    forms
}

/// The plural of an English name, or its singular, as running text has them:
/// `sky berries` for `sky berry`. `surface` is lower case.
pub(crate) fn inflected(surface: &str) -> Vec<String> {
    let word = surface.rsplit(' ').next().unwrap_or(surface);
    if word.len() < 3 || !word.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Vec::new();
    }
    let with = |cut: usize, end: &str| format!("{}{end}", &surface[..surface.len() - cut]);
    let hisses = |stem: &str| {
        ["s", "x", "z", "ch", "sh"]
            .iter()
            .any(|end| stem.ends_with(end))
    };
    let consonant_y = |stem: &str| {
        stem.ends_with('y')
            && !["ay", "ey", "oy", "uy"]
                .iter()
                .any(|end| stem.ends_with(end))
    };
    let mut forms = Vec::new();
    if let Some(stem) = word.strip_suffix("ies") {
        if stem.len() >= 2 {
            forms.push(with(3, "y"));
        }
    } else if let Some(stem) = word.strip_suffix("ves") {
        forms.extend([with(3, "f"), with(3, "fe")]);
        forms.extend((stem.len() >= 2).then(|| with(1, "")));
    } else if let Some(stem) = word.strip_suffix("es").filter(|stem| hisses(stem)) {
        forms.push(with(2, ""));
        forms.extend(stem.ends_with(['s', 'z']).then(|| with(1, "")));
    } else if word.ends_with('s') && !["ss", "us", "is"].iter().any(|end| word.ends_with(end)) {
        forms.push(with(1, ""));
    } else if consonant_y(word) {
        forms.push(with(1, "ies"));
    } else if hisses(word) {
        forms.push(with(0, "es"));
    } else {
        forms.push(with(0, "s"));
        if word.ends_with('f') {
            forms.push(with(1, "ves"));
        } else if word.ends_with("fe") {
            forms.push(with(2, "ves"));
        }
    }
    forms
}

struct Compiled {
    all: Surfaces,
    groups: IndexMap<String, Group>,
    // Vanilla has thousands of unscoped names and few homographs. When
    // testing keys individually, avoid enumerating unrelated overlaps.
    scoped: Option<Surfaces>,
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

    /// The rules that `text`, the row of `key`, mentions.
    pub fn rules_in(&self, key: &str, text: &str) -> Vec<&TermRule> {
        let go_on = || false;
        self.compiled(&go_on)
            .and_then(|compiled| compiled.picked(&self.rules, [(key, text)], &go_on))
            .expect("not stopped")
            .into_iter()
            .map(|id| &self.rules[id])
            .collect()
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
                append_read(&mut lowered, text.as_ref());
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
                    && !compiled.visit(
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
        let all = Surfaces::build(&groups, 0..groups.len(), stop)?;
        let ids: Vec<_> = groups
            .values()
            .enumerate()
            .filter_map(|(id, group)| group.scoped.then_some(id))
            .collect();
        let scoped = if ids.is_empty() || ids.len() == groups.len() {
            None
        } else {
            Some(Surfaces::build(&groups, ids.iter().copied(), stop)?)
        };
        Some(Self {
            all,
            groups,
            scoped,
        })
    }

    fn visit(&self, text: &str, mut hit: impl FnMut(usize), stop: &impl Fn() -> bool) -> bool {
        self.all
            .matcher
            .visit(text, |id| hit(self.all.groups[id]), stop)
    }

    fn visit_scoped(
        &self,
        text: &str,
        mut hit: impl FnMut(usize),
        stop: &impl Fn() -> bool,
    ) -> bool {
        let surfaces = self.scoped.as_ref().unwrap_or(&self.all);
        surfaces
            .matcher
            .visit_all(text, |id| hit(surfaces.groups[id]), stop)
    }

    fn select<K: AsRef<str>, V: AsRef<str>>(
        &self,
        rules: &[TermRule],
        texts: impl IntoIterator<Item = (K, V)>,
        stop: &impl Fn() -> bool,
    ) -> Option<Vec<TermRule>> {
        let picked = self.picked(rules, texts, stop)?;
        Some(picked.into_iter().map(|id| rules[id].clone()).collect())
    }

    fn picked<K: AsRef<str>, V: AsRef<str>>(
        &self,
        rules: &[TermRule],
        texts: impl IntoIterator<Item = (K, V)>,
        stop: &impl Fn() -> bool,
    ) -> Option<BTreeSet<usize>> {
        if self.groups.is_empty() {
            return Some(BTreeSet::new());
        }
        // One text of a line per row: no name has a line break, so none is
        // found across two rows.
        let mut combined = String::new();
        let mut keys = Vec::new();
        for (key, text) in texts {
            if stop() {
                return None;
            }
            if !keys.is_empty() {
                combined.push('\n');
            }
            let start = combined.len();
            append_read(&mut combined, text.as_ref());
            keys.push((key, start..combined.len()));
        }
        let mut hits = HashSet::new();
        if !self.visit(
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
        Some(selected)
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
