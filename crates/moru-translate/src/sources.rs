//! The glossary and persistent translation memory used by one run.

use moru_core::batching::Entries;
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{LangPair, TermRule, select_terms};
use moru_core::tm::{LOCAL_ORIGIN, Tm};
use sha2::{Digest, Sha256};

/// Only unanimous name translations in the installed pack become bindings.
/// The user's and the community's glossary aliases have first refusal.
pub fn harvest_into(rules: &mut Vec<TermRule>, files: &[crate::LaneFile], target_locale: &str) {
    use moru_core::glossary::harvest::{build_term_rules, collect_translated_terms};
    let pairs = files
        .iter()
        .filter(|file| !file.existing.is_empty())
        .flat_map(|file| collect_translated_terms(target_locale, &file.source, &file.existing));
    let known = rules.iter().flat_map(|r| {
        std::iter::once(r.source.as_str()).chain(r.aliases.iter().map(String::as_str))
    });
    let harvested = build_term_rules(pairs, known);
    rules.extend(harvested.into_iter().map(|mut r| {
        r.from_mod = true;
        r
    }));
}

/// One entry of a batch, as the glossary filter sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchEntry {
    pub file: String,
    pub key: String,
    /// The raw source text (placeholders not protected).
    pub source: String,
}

/// The rules a batch is prompted with and validated against.
pub trait TermSource: Send + Sync {
    /// The rules relevant to `entries`, in glossary order.
    fn terms_for(&self, pair: &LangPair, entries: &[BatchEntry]) -> Vec<TermRule>;
}

/// A fixed rule list, filtered per batch the way v1 filtered its glossary.
#[derive(Debug, Clone, Default)]
pub struct StaticTerms {
    pub rules: Vec<TermRule>,
}

impl StaticTerms {
    pub fn new(rules: Vec<TermRule>) -> Self {
        StaticTerms { rules }
    }
}

impl TermSource for StaticTerms {
    fn terms_for(&self, _pair: &LangPair, entries: &[BatchEntry]) -> Vec<TermRule> {
        select_terms(
            &self.rules,
            entries.iter().map(|e| (e.key.as_str(), e.source.as_str())),
        )
    }
}

impl TermSource for RunGlossary {
    fn terms_for(&self, pair: &LangPair, entries: &[BatchEntry]) -> Vec<TermRule> {
        RunGlossary::terms_for(
            self,
            pair,
            entries.iter().map(|e| (e.key.as_str(), e.source.as_str())),
        )
    }
}

/// The run glossary's fingerprint, the memory's `glossary_version` (v1's
/// formula): a glossary change invalidates the machine rows written under
/// the old one.
pub fn glossary_version(rules: &[TermRule]) -> String {
    let mut lines: Vec<String> = rules
        .iter()
        .map(|rule| {
            let mut aliases: Vec<&str> = std::iter::once(rule.source.as_str())
                .chain(rule.aliases.iter().map(String::as_str))
                .collect();
            aliases.sort_unstable();
            aliases.dedup();
            let mut line = aliases.join("|");
            line.push('@');
            line.push_str(&rule.key_scope.join(","));
            line.push('=');
            line.push_str(&rule.target);
            line
        })
        .collect();
    lines.sort_unstable();
    let mut digest = Sha256::new();
    for (i, line) in lines.iter().enumerate() {
        if i != 0 {
            digest.update(b"\x1e");
        }
        digest.update(line);
    }
    let hash = digest.finalize();
    format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        hash[0], hash[1], hash[2], hash[3], hash[4], hash[5]
    )
}

/// The SQLite translation memory under one run's glossary version.
#[derive(Debug)]
pub struct TmMemory {
    tm: Tm,
    glossary_version: String,
}

impl TmMemory {
    /// `rules`: the run's base glossary, before this run's own bindings.
    pub fn new(tm: Tm, rules: &[TermRule]) -> Self {
        TmMemory {
            tm,
            glossary_version: glossary_version(rules),
        }
    }

    pub fn glossary_version(&self) -> &str {
        &self.glossary_version
    }

    pub fn tm(&self) -> &Tm {
        &self.tm
    }
    pub(crate) fn hits<'a>(
        &self,
        pair: &LangPair,
        entries: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Result<Entries, moru_core::tm::TmError> {
        self.tm.lookup_many(pair, entries, &self.glossary_version)
    }

    pub(crate) fn remember<'a>(
        &self,
        pair: &LangPair,
        translations: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Result<usize, moru_core::tm::TmError> {
        self.tm.store_many(
            pair,
            translations,
            &self.glossary_version,
            LOCAL_ORIGIN,
            &[] as &[&str],
        )
    }
}
