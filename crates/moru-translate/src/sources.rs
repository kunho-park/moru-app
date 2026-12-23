//! The glossary and persistent translation memory used by one run.

use moru_core::batching::Entries;
pub use moru_core::glossary::filter::IndexedTerms as StaticTerms;
use moru_core::glossary::harvest::{Harvest, translated_term};
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{LangPair, TermRule};
use moru_core::tm::{LOCAL_ORIGIN, MANUAL_ORIGIN, REVIEWED_ORIGIN, Tm};
use sha2::{Digest, Sha256};

/// Only unanimous name translations in the installed pack become bindings.
/// The user's and the community's glossary aliases have first refusal.
pub fn harvest_into(rules: &mut Vec<TermRule>, files: &[crate::LaneFile], target_locale: &str) {
    rules.extend(harvested_rules(rules, files, target_locale, || false).expect("not stopped"));
}

/// No partial harvest is published on stop. Missing target keys can never
/// be reusable names, so only iterate installed translations.
pub fn harvested_rules<'a>(
    rules: &[TermRule],
    files: impl IntoIterator<Item = &'a crate::LaneFile>,
    target_locale: &str,
    stop: impl Fn() -> bool,
) -> Option<Vec<TermRule>> {
    let mut known = std::collections::HashSet::with_capacity(rules.len());
    for rule in rules {
        if stop() {
            return None;
        }
        known.extend(
            std::iter::once(&rule.source)
                .chain(&rule.aliases)
                .map(|s| s.to_lowercase()),
        );
    }
    let mut harvest = Harvest::new(known);
    for file in files {
        if stop() {
            return None;
        }
        for (key, target) in &file.existing {
            if stop() {
                return None;
            }
            if let Some(source) = file.source.get(key)
                && let Some(term) = translated_term(target_locale, key, source, target)
            {
                harvest.observe(term);
            }
        }
    }
    let mut harvested = harvest.finish(&stop)?;
    for term in &mut harvested {
        term.from_mod = true;
    }
    Some(harvested)
}

/// The rules a batch is prompted with and validated against.
pub trait TermSource: Send + Sync {
    fn index(&self, pair: &LangPair) -> Option<&StaticTerms>;

    /// Every rule of the pair, prompted or not: a run's own names never bind
    /// a surface one of them covers. The prompted rules unless a source
    /// keeps more.
    fn known(&self, pair: &LangPair) -> Option<&StaticTerms> {
        self.index(pair)
    }
}

impl TermSource for StaticTerms {
    fn index(&self, _: &LangPair) -> Option<&StaticTerms> {
        Some(self)
    }
}

impl TermSource for RunGlossary {
    fn index(&self, pair: &LangPair) -> Option<&StaticTerms> {
        (*pair == self.pair).then(|| self.index())
    }

    fn known(&self, pair: &LangPair) -> Option<&StaticTerms> {
        (*pair == self.pair).then(|| RunGlossary::known(self))
    }
}

/// Changes when rows are translated in another way, so that nobody gets a
/// text back that today's prompts and checks would not have made.
const TRANSLATED_BY: &str = "scenes 1";

/// The run glossary's fingerprint, the memory's `glossary_version`: a
/// glossary change invalidates the machine rows written under the old one.
pub fn glossary_version(rules: &[TermRule]) -> String {
    glossary_version_controlled(rules, || false).expect("not stopped")
}

fn glossary_version_controlled(rules: &[TermRule], stop: impl Fn() -> bool) -> Option<String> {
    let mut lines = Vec::with_capacity(rules.len());
    for rule in rules {
        if stop() {
            return None;
        }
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
        if let Some(note) = &rule.note {
            line.push('#');
            line.push_str(note);
        }
        lines.push(line);
    }
    lines.sort_unstable();
    let mut digest = Sha256::new();
    digest.update(TRANSLATED_BY);
    for (i, line) in lines.iter().enumerate() {
        if stop() {
            return None;
        }
        if i != 0 {
            digest.update(b"\x1e");
        }
        digest.update(line);
    }
    let hash = digest.finalize();
    Some(format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        hash[0], hash[1], hash[2], hash[3], hash[4], hash[5]
    ))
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
        Self::new_controlled(tm, rules, || false).expect("not stopped")
    }

    pub fn new_controlled(tm: Tm, rules: &[TermRule], stop: impl Fn() -> bool) -> Option<Self> {
        Some(TmMemory {
            tm,
            glossary_version: glossary_version_controlled(rules, stop)?,
        })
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

    /// [`TmMemory::remember`] for translations a reviewer read.
    pub(crate) fn remember_reviewed<'a>(
        &self,
        pair: &LangPair,
        translations: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Result<usize, moru_core::tm::TmError> {
        self.tm.store_many(
            pair,
            translations,
            &self.glossary_version,
            REVIEWED_ORIGIN,
            &[] as &[&str],
        )
    }

    /// Whether `translated` was read by a reviewer when it was stored, or
    /// written by a person. An unreadable memory remembers nothing.
    pub(crate) fn is_reviewed(&self, pair: &LangPair, source: &str, translated: &str) -> bool {
        self.tm
            .origin_of(pair, source, translated, &self.glossary_version)
            .is_ok_and(|origin| {
                origin.is_some_and(|origin| origin == REVIEWED_ORIGIN || origin == MANUAL_ORIGIN)
            })
    }
}

/// The rule `index` gives `term` as a whole at `key`: the per-key selection
/// prompts use, scope precedence included.
pub(crate) fn covering_rule(index: &StaticTerms, key: &str, term: &str) -> Option<TermRule> {
    let term = term.to_lowercase();
    index
        .select([(key, term.as_str())])
        .into_iter()
        .find(|rule| {
            rule.surfaces()
                .iter()
                .any(|surface| surface.to_lowercase() == term)
        })
}

/// Whether a rule of `index` covers `term` at `key` with a rendering that
/// `target` lacks: such a row keeps the rule's rendering.
pub(crate) fn ruled_otherwise(index: &StaticTerms, key: &str, term: &str, target: &str) -> bool {
    covering_rule(index, key, term).is_some_and(|rule| !target.contains(rule.target.as_str()))
}
