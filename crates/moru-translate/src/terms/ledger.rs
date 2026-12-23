//! The ledger: a job's term decisions, each stamped with the version it made.
//!
//! Curation makes version 1; every answer the term agent gives makes the
//! next. The journal keeps each change as a `ledger` record, so a resumed
//! run starts from the same decisions and never decides again.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use moru_core::glossary::filter::IndexedTerms;
use moru_core::glossary::{TermOrigin, TermRule, normalize_key_scope};
use serde::{Deserialize, Serialize};

use crate::rules::LabelRule;

/// Where a decision came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LedgerOrigin {
    /// Accepted by curation before the first wave.
    Curated,
    /// A label rule; these keep their own prompts and repair, and count
    /// here only to show the job's vocabulary whole.
    Rule,
    /// The term agent's answer to a question.
    Answer,
    /// The person's own glossary already settled the question.
    User,
}

/// One decision: a source term and the rendering every line must use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    /// The term as the pack spells it.
    pub source: String,
    /// `None` keeps the source term as it is.
    pub rendering: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_scope: Vec<String>,
    /// Which meaning of the term this is, when it has more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub origin: LedgerOrigin,
    /// The ledger version this decision made.
    pub version: u64,
}

/// What a question is about: the lowercased term and its key scope.
pub(crate) type TermKey = (String, Vec<String>);
/// A decision's identity: the same, and the meaning it is for.
type EntryKey = (String, Vec<String>, Option<String>);

impl LedgerEntry {
    /// What a translation of a line with the term must contain.
    pub fn target(&self) -> &str {
        self.rendering.as_deref().unwrap_or(&self.source)
    }

    /// The decision as a glossary rule: uncredited in prompts, like the
    /// run's other own rules.
    pub fn rule(&self) -> TermRule {
        let mut rule = TermRule::new(&self.source, self.target(), TermOrigin::Extracted)
            .with_scope(&self.key_scope);
        rule.note.clone_from(&self.note);
        rule
    }

    pub(crate) fn key(&self) -> EntryKey {
        (
            self.source.to_lowercase(),
            self.key_scope.clone(),
            self.note.clone(),
        )
    }
}

/// A job's decisions, the latest one per term, scope and meaning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger {
    entries: IndexMap<EntryKey, LedgerEntry>,
    version: u64,
}

impl Ledger {
    /// The version of the latest decision; 0 before any.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn entries(&self) -> impl Iterator<Item = &LedgerEntry> {
        self.entries.values()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The decision for `term` in `key_scope`, in any letter case; the first
    /// of a term with several meanings.
    pub fn get(&self, term: &str, key_scope: &[String]) -> Option<&LedgerEntry> {
        let (term, scope) = (term.to_lowercase(), normalize_key_scope(key_scope));
        let plain = (term, scope, None);
        self.entries.get(&plain).or_else(|| {
            self.entries
                .iter()
                .find(|(key, _)| key.0 == plain.0 && key.1 == plain.1)
                .map(|(_, entry)| entry)
        })
    }

    /// Decisions made before, from the journal or a finished curation: each
    /// replaces the one for its term and scope, and the version follows.
    pub fn apply(&mut self, entries: impl IntoIterator<Item = LedgerEntry>) {
        for entry in entries {
            self.version = self.version.max(entry.version);
            self.entries.insert(entry.key(), entry);
        }
    }

    /// A new decision, made the next version.
    pub fn decide(
        &mut self,
        source: &str,
        rendering: Option<String>,
        key_scope: &[String],
        origin: LedgerOrigin,
    ) -> LedgerEntry {
        self.version += 1;
        let entry = LedgerEntry {
            source: source.to_owned(),
            rendering,
            key_scope: normalize_key_scope(key_scope),
            note: None,
            origin,
            version: self.version,
        };
        self.entries.insert(entry.key(), entry.clone());
        entry
    }

    /// Show the job's label rules with the rest, without a new version.
    pub fn note_label_rules(&mut self, rules: &[LabelRule]) {
        for rule in rules {
            let entry = LedgerEntry {
                source: rule.source.clone(),
                rendering: Some(rule.target.clone()),
                key_scope: Vec::new(),
                note: None,
                origin: LedgerOrigin::Rule,
                version: self.version,
            };
            self.entries.entry(entry.key()).or_insert(entry);
        }
    }

    /// The decisions prompts carry and translations are checked against:
    /// every one but the label rules.
    pub fn rules(&self) -> Vec<TermRule> {
        self.entries
            .values()
            .filter(|entry| entry.origin != LedgerOrigin::Rule)
            .map(LedgerEntry::rule)
            .collect()
    }

    /// What the curation of a job accepted, as its saved glossary keeps it.
    pub fn curated_rules(&self) -> Vec<TermRule> {
        self.entries
            .values()
            .filter(|entry| entry.origin == LedgerOrigin::Curated)
            .map(LedgerEntry::rule)
            .collect()
    }
}

/// One version of the ledger, indexed for batch selection.
#[derive(Debug, Default)]
pub(crate) struct LedgerView {
    pub version: u64,
    index: IndexedTerms,
    /// Version and origin per decided term.
    decided: HashMap<TermKey, (u64, LedgerOrigin)>,
    surfaces: HashSet<String>,
}

impl LedgerView {
    pub fn of(ledger: &Ledger) -> LedgerView {
        let mut decided = HashMap::new();
        let mut surfaces = HashSet::new();
        for entry in ledger.entries() {
            if entry.origin == LedgerOrigin::Rule {
                continue;
            }
            decided.insert(
                (entry.source.to_lowercase(), entry.key_scope.clone()),
                (entry.version, entry.origin),
            );
            surfaces.insert(entry.source.to_lowercase());
        }
        LedgerView {
            version: ledger.version(),
            index: IndexedTerms::new(ledger.rules()),
            decided,
            surfaces,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.decided.is_empty()
    }

    /// The decisions `texts` (`key -> source`) mention, as rules, by the
    /// same selection the saved glossary uses. `None` when stopped.
    pub fn select<K: AsRef<str>, V: AsRef<str>>(
        &self,
        texts: impl IntoIterator<Item = (K, V)>,
        stop: impl Fn() -> bool,
    ) -> Option<Vec<TermRule>> {
        if self.is_empty() {
            return Some(Vec::new());
        }
        self.index.select_controlled(texts, stop)
    }

    fn decision(&self, rule: &TermRule) -> Option<(u64, LedgerOrigin)> {
        self.decided
            .get(&(rule.source.to_lowercase(), rule.key_scope.clone()))
            .copied()
    }

    /// The version a selected rule was decided in.
    pub fn version_of(&self, rule: &TermRule) -> u64 {
        self.decision(rule).map_or(0, |(version, _)| version)
    }

    pub fn origin_of(&self, rule: &TermRule) -> Option<LedgerOrigin> {
        self.decision(rule).map(|(_, origin)| origin)
    }

    /// Whether a selected rule reaches prompts from the ledger. Curated and
    /// the person's decisions are rules of the job's saved glossary already.
    pub fn prompts(&self, rule: &TermRule) -> bool {
        self.origin_of(rule) == Some(LedgerOrigin::Answer)
    }

    /// Whether some decision covers `surface`, in any letter case.
    pub fn decides(&self, surface: &str) -> bool {
        self.surfaces.contains(&surface.to_lowercase())
    }

    /// Every decided term, lowercased.
    pub fn surfaces(&self) -> impl Iterator<Item = &String> {
        self.surfaces.iter()
    }

    /// A saved rule an answer has decided again: a curated rule in the job's
    /// glossary gives way to the ledger's latest reading.
    pub fn supersedes(&self, rule: &TermRule) -> bool {
        rule.origin == TermOrigin::Extracted
            && !rule.from_mod
            && self
                .decision(rule)
                .is_some_and(|(_, origin)| origin == LedgerOrigin::Answer)
    }
}
