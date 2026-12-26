//! The glossary and persistent translation memory used by one run.

use std::collections::{BTreeSet, HashSet};

use moru_core::batching::Entries;
pub use moru_core::glossary::filter::IndexedTerms as StaticTerms;
use moru_core::glossary::harvest::{Harvest, translated_term};
use moru_core::glossary::one_word::confined;
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{LangPair, TermOrigin, TermRule};
use moru_core::quality::says_all;
use moru_core::tm::{
    LOCAL_ORIGIN, MANUAL_ORIGIN, REVIEWED_ORIGIN, SHARED_VERSION, Tm, TmError, TmRow,
};
use sha2::{Digest, Sha256};

/// Only unanimous name translations in the installed pack become bindings.
/// The user's and the community's glossary aliases have first refusal.
pub fn harvest_into(rules: &mut Vec<TermRule>, files: &[crate::LaneFile], target_locale: &str) {
    let harvested = harvested_rules(rules, Vec::new(), files, target_locale, || false);
    rules.extend(harvested.expect("not stopped"));
}

/// The rules the pack's own translations give, and what `learned`, words the
/// person's other packs have a name for, may say in this one. The pack's own
/// word for something comes first.
///
/// No partial harvest is published on stop. Missing target keys can never
/// be reusable names, so only iterate installed translations.
pub fn harvested_rules<'a>(
    rules: &[TermRule],
    learned: Vec<TermRule>,
    files: impl IntoIterator<Item = &'a crate::LaneFile>,
    target_locale: &str,
    stop: impl Fn() -> bool,
) -> Option<Vec<TermRule>> {
    let files: Vec<&crate::LaneFile> = files.into_iter().collect();
    let mut known = HashSet::with_capacity(rules.len());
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
    let learned: Vec<TermRule> = learned
        .into_iter()
        .filter(|rule| !known.contains(&rule.source.to_lowercase()))
        .collect();
    let mut harvest = Harvest::new(known);
    for file in &files {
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
                harvest.observe(term, &file.namespace);
            }
        }
    }
    let mut names = harvest.finish(&stop)?;
    for (rule, _) in &mut names {
        rule.from_mod = true;
    }
    if !learned.is_empty() {
        let own: HashSet<String> = names.iter().map(|(r, _)| r.source.to_lowercase()).collect();
        let theirs = learned.into_iter();
        let theirs = theirs.filter(|rule| !own.contains(&rule.source.to_lowercase()));
        names.extend(theirs.map(|rule| (rule, BTreeSet::new())));
    }
    let texts = files.iter().flat_map(|file| {
        let user = match file.namespace.as_str() {
            "" => file.path.as_str(),
            namespace => namespace,
        };
        file.source.values().map(move |text| (user, text.as_str()))
    });
    confined(names, texts, stop)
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

/// The fingerprint of a whole glossary, as `moru.lock` has it.
pub fn glossary_version(rules: &[TermRule]) -> String {
    let mut lines = Vec::with_capacity(rules.len());
    for rule in rules {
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
    fingerprint(TRANSLATED_BY, &lines)
}

fn fingerprint(first: &str, lines: &[String]) -> String {
    let mut digest = Sha256::new();
    digest.update(first);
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

/// The translation memory as one run uses it.
///
/// A line is remembered under how it was asked for, which is one for the
/// whole job, and under the names of the glossary that it mentions. Another
/// job with the same names in it finds it whatever else its glossary has.
/// With other names the line still answers when it says all of them.
#[derive(Debug)]
pub struct TmMemory {
    tm: Tm,
    terms: StaticTerms,
    /// How every version of this job begins.
    asked: String,
}

/// Ends the version of a line that has a name the person decided: once it is
/// taken back, the line is no good.
pub const PERSONS: char = '!';

impl TmMemory {
    /// `terms`: the run's glossary, without this run's own bindings.
    /// `style`: what the person set for the whole job
    /// ([`crate::prompt::style_directives`]).
    pub fn new(tm: Tm, terms: StaticTerms, style: &str) -> Self {
        TmMemory {
            tm,
            terms,
            asked: asked(style),
        }
    }

    /// The same for a glossary that has grown.
    pub(crate) fn with_terms(self, terms: StaticTerms) -> Self {
        TmMemory { terms, ..self }
    }

    pub fn tm(&self) -> &Tm {
        &self.tm
    }

    /// What the row `source` of `key` is remembered under.
    pub fn version(&self, key: &str, source: &str) -> String {
        self.version_of(&self.held_to(key, source))
    }

    /// The names the row `source` of `key` has to have.
    fn held_to(&self, key: &str, source: &str) -> Vec<&TermRule> {
        let mut rules = self.terms.rules_in(key, source);
        rules.retain(|rule| !rule.hint);
        rules
    }

    fn version_of(&self, rules: &[&TermRule]) -> String {
        let mut names: Vec<String> = rules
            .iter()
            .map(|rule| format!("{}={}", rule.source.to_lowercase(), rule.target))
            .collect();
        names.sort_unstable();
        names.dedup();
        let mut version = format!("{}{}", self.asked, fingerprint("", &names));
        if rules.iter().any(|rule| rule.origin == TermOrigin::Manual) {
            version.push(PERSONS);
        }
        version
    }

    /// The translation of `source` as the row of `key`.
    pub fn answer(
        &self,
        pair: &LangPair,
        key: &str,
        source: &str,
    ) -> Result<Option<String>, TmError> {
        let mut rows = self.tm.rows_of(pair, source, &self.asked)?;
        rows.retain(|row| row.covers(key));
        if rows.is_empty() {
            return Ok(None);
        }
        let rules = self.held_to(key, source);
        let version = self.version_of(&rules);
        // An equal rank is the job's own row's, and then the newest one's.
        let of_job = |row: &TmRow| {
            if row.glossary_version == SHARED_VERSION {
                Some(0)
            } else if row.glossary_version == version {
                Some(2)
            } else {
                let holds = !row.glossary_version.ends_with(PERSONS)
                    && says_all(&pair.target, &row.target, &rules);
                holds.then_some(1)
            }
        };
        let best = rows
            .into_iter()
            .filter_map(|row| Some(((row.rank(), of_job(&row)?), row)))
            .max_by_key(|(rank, _)| *rank);
        Ok(best.map(|(_, row)| row.target))
    }

    /// The rows among `entries` (`key, source`) it has a translation of.
    pub(crate) fn hits<'a>(
        &self,
        pair: &LangPair,
        entries: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Result<Entries, TmError> {
        entries
            .filter_map(|(key, source)| {
                let found = self.answer(pair, key, source).transpose()?;
                Some(found.map(|text| (key.to_owned(), text)))
            })
            .collect()
    }

    /// Keep `translations` (`key, source, translated`) for the next job.
    pub(crate) fn remember<'a>(
        &self,
        pair: &LangPair,
        translations: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Result<usize, TmError> {
        self.keep(pair, translations, LOCAL_ORIGIN)
    }

    /// [`TmMemory::remember`] for translations a reviewer read.
    pub(crate) fn remember_reviewed<'a>(
        &self,
        pair: &LangPair,
        translations: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Result<usize, TmError> {
        self.keep(pair, translations, REVIEWED_ORIGIN)
    }

    fn keep<'a>(
        &self,
        pair: &LangPair,
        translations: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
        origin: &str,
    ) -> Result<usize, TmError> {
        let rows =
            translations.map(|(key, source, text)| (source, text, self.version(key, source)));
        self.tm.store_each(pair, rows, origin, &[] as &[&str])
    }

    /// Whether `translated` was read by a reviewer when it was stored, or
    /// written by a person. An unreadable memory remembers nothing.
    pub(crate) fn is_reviewed(&self, pair: &LangPair, source: &str, translated: &str) -> bool {
        let read = |row: &TmRow| {
            row.target == translated
                && (row.origin == REVIEWED_ORIGIN || row.origin == MANUAL_ORIGIN)
        };
        let rows = self.tm.rows_of(pair, source, &self.asked);
        rows.is_ok_and(|rows| rows.iter().any(read))
    }
}

/// How every version of a job with `style` begins.
pub fn asked(style: &str) -> String {
    let mut begins = fingerprint(TRANSLATED_BY, &[style.to_owned()]);
    begins.push('.');
    begins
}

/// The rule `index` gives `term` as a whole at `key`: the per-key selection
/// prompts use, scope precedence included.
pub(crate) fn covering_rule(index: &StaticTerms, key: &str, term: &str) -> Option<TermRule> {
    let term = term.to_lowercase();
    index
        .select([(key, term.as_str())])
        .into_iter()
        .find(|rule| {
            let mut surfaces = rule.surfaces().into_iter();
            !rule.hint && surfaces.any(|surface| surface.to_lowercase() == term)
        })
}

/// Whether a rule of `index` covers `term` at `key` with a rendering that
/// `target` lacks: such a row keeps the rule's rendering.
pub(crate) fn ruled_otherwise(index: &StaticTerms, key: &str, term: &str, target: &str) -> bool {
    covering_rule(index, key, term).is_some_and(|rule| !target.contains(rule.target.as_str()))
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;

    use super::*;
    use crate::LaneFile;

    /// `rows`: key, source, and what the mod's own file says, if anything.
    fn file(namespace: &str, rows: &[(&str, &str, &str)]) -> LaneFile {
        let entries = |text: fn(&(&str, &str, &str)) -> String| {
            let rows = rows.iter().map(|row| (row.0.to_owned(), text(row)));
            rows.filter(|(_, text)| !text.is_empty())
                .collect::<IndexMap<_, _>>()
        };
        LaneFile {
            path: format!("mods/{namespace}.jar!/assets/{namespace}/lang/en_us.json"),
            handler: "language".into(),
            namespace: namespace.into(),
            source: entries(|row| row.1.to_owned()),
            existing: entries(|row| row.2.to_owned()),
        }
    }

    fn pack() -> Vec<LaneFile> {
        vec![
            file("brewery", &[("item.brewery.stock", "Stock", "육수")]),
            file("xtones", &[("block.xtones.reds", "Reds", "레즈")]),
            file(
                "waystones",
                &[("block.waystones.waystone", "Waystone", "차원석")],
            ),
            file(
                "ae2",
                &[("gui.ae2.a", "Keep this item in stock always", "")],
            ),
            file(
                "rails",
                &[("gui.rails.a", "No rails are left in stock", "")],
            ),
            file("shops", &[("gui.shops.a", "How many are in stock now", "")]),
        ]
    }

    /// What the row is told, a hint with a question mark.
    fn told(rules: &StaticTerms, key: &str, text: &str) -> Vec<String> {
        let rules = rules.rules_in(key, text).into_iter();
        rules
            .map(|rule| format!("{}{}", rule.target, if rule.hint { "?" } else { "" }))
            .collect()
    }

    #[test]
    fn a_word_of_one_mod_is_no_rule_for_the_others() {
        let rules = harvested_rules(&[], Vec::new(), &pack(), "ko_kr", || false).unwrap();
        assert!(rules.iter().all(|rule| rule.from_mod));
        let rules = StaticTerms::new(rules);
        assert_eq!(
            told(&rules, "item.brewery.stock_pot", "Stock Pot"),
            ["육수"]
        );
        assert!(told(&rules, "gui.ae2.stock", "Stock").is_empty());
        assert!(told(&rules, "gui.ae2.wire", "Red wire").is_empty());
        assert_eq!(told(&rules, "quests[0].title", "Waystones"), ["차원석?"]);
    }

    #[test]
    fn words_from_other_packs_are_hints_and_the_packs_own_come_first() {
        let rule =
            |source: &str, target: &str| TermRule::new(source, target, TermOrigin::Extracted);
        let learned = vec![
            rule("A", "알파"),
            rule("Stocks", "주식"),
            rule("Hastur", "하스터"),
            rule("Waystone", "웨이스톤"),
        ];
        let rules = harvested_rules(&[], learned, &pack(), "ko_kr", || false).unwrap();
        let rules = StaticTerms::new(rules);
        assert!(told(&rules, "quests[0].text", "A deal with stocks").is_empty());
        assert_eq!(told(&rules, "quests[0].text", "Hastur waits"), ["하스터?"]);
        assert_eq!(told(&rules, "quests[0].text", "One waystone"), ["차원석?"]);
    }

    #[test]
    fn a_line_is_remembered_by_the_names_it_has_to_have() {
        let hint = TermRule {
            hint: true,
            ..TermRule::new("Hastur", "하스터", TermOrigin::Extracted)
        };
        let memory = |terms: Vec<TermRule>| {
            let tm = Tm::open_in_memory().unwrap();
            TmMemory::new(tm, StaticTerms::new(terms), "").version("a", "Hastur waits")
        };
        assert_eq!(memory(vec![hint.clone()]), memory(Vec::new()));
        let rule = TermRule {
            hint: false,
            ..hint
        };
        assert_ne!(memory(vec![rule]), memory(Vec::new()));
    }
}
