//! What a finished job offers moru.gg's shared glossary
//! (`POST /api/glossary/proposals`).
//!
//! Picks ([`pick`]) are decisions curation or the term agent made
//! ([`LedgerOrigin::Curated`], [`LedgerOrigin::Answer`]) that the job's source
//! text uses in at least [`MIN_FILES`] files or [`MIN_KEYS`] keys, most keys
//! first. Left out: a term the game, moru.gg or the person's own glossary
//! already gives a reading, since that reading was not the model's; a
//! decision that keeps the source term; and anything moru.gg refuses on
//! sight ([`refusal`]), so no batch carries a term it is sure to drop.
//!
//! Fixes ([`review_fix`]) are readings the person set while reviewing the
//! job. They go before picks and are left out only when moru.gg would refuse
//! them, the game has the term, or moru.gg already ships the same reading.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use moru_core::glossary::filter::IndexedTerms;
use moru_core::glossary::{TermOrigin, TermRule, is_key_scope_pattern, normalize_key_scope};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{Ledger, LedgerOrigin};

/// Terms one batch carries at most (contract).
pub const MAX_BATCH: usize = 200;
/// A pick is used in at least this many files ...
pub const MIN_FILES: usize = 2;
/// ... or this many keys.
pub const MIN_KEYS: usize = 3;
/// Longest source or target moru.gg takes, in UTF-16 units as it counts.
pub const MAX_TERM_UNITS: usize = 64;
/// Keys a proposal carries as evidence.
pub const MAX_EVIDENCE_KEYS: usize = 5;
const MAX_EVIDENCE_KEY_UNITS: usize = 200;
const MAX_SCOPE_PATTERNS: usize = 20;
const MAX_PATTERN_UNITS: usize = 200;
const MAX_MOD_ID_UNITS: usize = 100;

/// Who stands behind a proposal: the term model, or the person in review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalOrigin {
    Model,
    Review,
}

/// One term for moru.gg, with where the job's source text uses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub source: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_scope: Vec<String>,
    pub origin: ProposalOrigin,
    /// Keys that use the term: in the source text for a pick, the rows the
    /// person fixed for a fix.
    #[serde(default)]
    pub uses: usize,
    /// Files those keys are in.
    #[serde(default)]
    pub files: usize,
    /// The first few of those keys.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    /// The namespace most of them are in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mod_id: Option<String>,
}

impl Proposal {
    /// One proposal per term and scope: the server's candidate group.
    pub fn same_term(&self, other: &Proposal) -> bool {
        self.is_term(&other.source, &other.key_scope)
    }

    /// Whether this proposes `source` in `key_scope`, both as a person typed
    /// them.
    pub fn is_term(&self, source: &str, key_scope: &[String]) -> bool {
        self.key_scope == normalize_key_scope(key_scope)
            && self.source.to_lowercase() == trimmed(source).to_lowercase()
    }
}

/// One row of a job's source text.
#[derive(Debug, Clone, Copy)]
pub struct SourceRow<'a> {
    pub file: &'a str,
    pub key: &'a str,
    pub text: &'a str,
}

/// Why moru.gg would skip a term (`GlossaryProposalResult.error`). Profanity,
/// vanilla conflicts and hidden terms need its lists and are left to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    TooLong,
    ControlChars,
    Url,
    FormatCode,
    Placeholder,
    SameAsSource,
    WrongScript,
    InvalidKeyScope,
}

/// Why moru.gg would skip `source` → `target` for `target_lang`, checked as
/// it checks: both trimmed, in its order.
pub fn refusal(
    source: &str,
    target: &str,
    key_scope: &[String],
    target_lang: &str,
) -> Option<Refusal> {
    let (source, target) = (trimmed(source), trimmed(target));
    let both = |check: &dyn Fn(&str) -> bool| check(source) || check(target);
    let refusal = if source.is_empty() || target.is_empty() {
        Refusal::Empty
    } else if both(&|text| units(text) > MAX_TERM_UNITS) {
        Refusal::TooLong
    } else if both(&|text| CONTROL.is_match(text)) {
        Refusal::ControlChars
    } else if both(&|text| URL.is_match(text)) {
        Refusal::Url
    } else if both(&|text| text.contains('§')) {
        Refusal::FormatCode
    } else if both(&|text| PLACEHOLDER.is_match(text)) {
        Refusal::Placeholder
    } else if source.to_lowercase() == target.to_lowercase() {
        Refusal::SameAsSource
    } else if !has_script(target, target_lang) {
        Refusal::WrongScript
    } else if key_scope.len() > MAX_SCOPE_PATTERNS
        || key_scope
            .iter()
            .map(|pattern| pattern.trim())
            .filter(|pattern| !pattern.is_empty())
            .any(|pattern| units(pattern) > MAX_PATTERN_UNITS || !is_key_scope_pattern(pattern))
    {
        Refusal::InvalidKeyScope
    } else {
        return None;
    };
    Some(refusal)
}

/// The job's decisions worth proposing, most used first. `glossary` is the
/// job's saved glossary; `None` when stopped.
pub fn pick<'a>(
    ledger: &Ledger,
    rows: impl IntoIterator<Item = SourceRow<'a>>,
    glossary: &[TermRule],
    target_lang: &str,
    stop: impl Fn() -> bool,
) -> Option<Vec<Proposal>> {
    let given = surfaces(glossary, |rule| {
        matches!(
            rule.origin,
            TermOrigin::Vanilla | TermOrigin::Community | TermOrigin::Manual
        )
    });
    let decided: Vec<TermRule> = ledger
        .entries()
        .filter(|entry| matches!(entry.origin, LedgerOrigin::Curated | LedgerOrigin::Answer))
        .filter_map(|entry| {
            // No rendering keeps the source term: nothing to propose.
            let (source, target) = (trimmed(&entry.source), trimmed(entry.rendering.as_deref()?));
            let scope = normalize_key_scope(&entry.key_scope);
            (!given.contains(&source.to_lowercase())
                && refusal(source, target, &scope, target_lang).is_none())
            .then(|| TermRule::new(source, target, TermOrigin::Extracted).with_scope(scope))
        })
        .collect();
    if decided.is_empty() {
        return Some(Vec::new());
    }
    let at: HashMap<(String, Vec<String>), usize> = decided
        .iter()
        .enumerate()
        .map(|(at, rule)| ((rule.source.to_lowercase(), rule.key_scope.clone()), at))
        .collect();
    let index = IndexedTerms::new(decided.clone());
    let mut seen: Vec<Seen<'a>> = std::iter::repeat_with(Seen::default)
        .take(decided.len())
        .collect();
    // The selection prompts use: a term counts where a batch of this one
    // row would have been told to use its rendering.
    for row in rows {
        for rule in index.select_controlled([(row.key, row.text)], &stop)? {
            if let Some(&found) = at.get(&(rule.source.to_lowercase(), rule.key_scope)) {
                seen[found].add(row.file, row.key);
            }
        }
    }
    let mut picked: Vec<Proposal> = decided
        .into_iter()
        .zip(seen)
        .filter(|(_, seen)| seen.files.len() >= MIN_FILES || seen.uses >= MIN_KEYS)
        .map(|(rule, seen)| {
            seen.proposal(
                rule.source,
                rule.target,
                rule.key_scope,
                ProposalOrigin::Model,
            )
        })
        .collect();
    picked.sort_by(|a, b| {
        b.uses
            .cmp(&a.uses)
            .then(b.files.cmp(&a.files))
            .then_with(|| a.source.to_lowercase().cmp(&b.source.to_lowercase()))
    });
    Some(picked)
}

/// A reading the person set while reviewing the job, on `rows` (`file, key`)
/// of it, as moru.gg takes it. `None` when moru.gg would refuse it, the game
/// has the term, or moru.gg already ships this very reading.
pub fn review_fix<'a>(
    source: &str,
    target: &str,
    key_scope: &[String],
    rows: impl IntoIterator<Item = (&'a str, &'a str)>,
    glossary: &[TermRule],
    target_lang: &str,
) -> Option<Proposal> {
    let (source, target) = (trimmed(source), trimmed(target));
    let scope = normalize_key_scope(key_scope);
    if refusal(source, target, &scope, target_lang).is_some()
        || surfaces(glossary, |rule| rule.origin == TermOrigin::Vanilla)
            .contains(&source.to_lowercase())
    {
        return None;
    }
    let shipped = glossary.iter().any(|rule| {
        rule.origin == TermOrigin::Community
            && rule.key_scope == scope
            && rule.target == target
            && rule
                .surfaces()
                .iter()
                .any(|surface| surface.to_lowercase() == source.to_lowercase())
    });
    if shipped {
        return None;
    }
    let mut seen = Seen::default();
    for (file, key) in rows {
        seen.add(file, key);
    }
    Some(seen.proposal(
        source.to_owned(),
        target.to_owned(),
        scope,
        ProposalOrigin::Review,
    ))
}

/// One batch: the person's fixes, then the picks, one proposal per term and
/// scope — a fix wins over a pick, as the person corrected the model — and
/// at most [`MAX_BATCH`].
pub fn batch(
    fixes: impl IntoIterator<Item = Proposal>,
    picks: impl IntoIterator<Item = Proposal>,
) -> Vec<Proposal> {
    let mut terms: Vec<Proposal> = Vec::new();
    for proposal in fixes.into_iter().chain(picks) {
        if terms.len() == MAX_BATCH {
            break;
        }
        if !terms.iter().any(|kept| kept.same_term(&proposal)) {
            terms.push(proposal);
        }
    }
    terms
}

/// Where a term was seen.
#[derive(Default)]
struct Seen<'a> {
    uses: usize,
    files: HashSet<&'a str>,
    keys: Vec<&'a str>,
    /// Uses per namespace, first seen first.
    spaces: IndexMap<&'a str, usize>,
}

impl<'a> Seen<'a> {
    fn add(&mut self, file: &'a str, key: &'a str) {
        self.uses += 1;
        self.files.insert(file);
        if self.keys.len() < MAX_EVIDENCE_KEYS
            && !key.is_empty()
            && units(key) <= MAX_EVIDENCE_KEY_UNITS
            && !self.keys.contains(&key)
        {
            self.keys.push(key);
        }
        if let Some(space) = namespace(file) {
            *self.spaces.entry(space).or_default() += 1;
        }
    }

    fn proposal(
        self,
        source: String,
        target: String,
        key_scope: Vec<String>,
        origin: ProposalOrigin,
    ) -> Proposal {
        // The first namespace with the most uses.
        let mod_id = self
            .spaces
            .iter()
            .rev()
            .max_by_key(|(_, uses)| **uses)
            .map(|(space, _)| (*space).to_owned());
        Proposal {
            source,
            target,
            key_scope,
            origin,
            uses: self.uses,
            files: self.files.len(),
            keys: self.keys.into_iter().map(str::to_owned).collect(),
            mod_id,
        }
    }
}

/// The namespace a pack file belongs to: the folder after its last
/// `assets/` or `data/`, as `mods/create.jar!/assets/create/lang/en_us.json`
/// belongs to `create`.
pub(crate) fn namespace(file: &str) -> Option<&str> {
    let parts: Vec<&str> = file.split(['/', '\\']).collect();
    let at = parts
        .iter()
        .rposition(|part| *part == "assets" || *part == "data")?;
    // A namespace is a folder, never the file itself.
    let space = *parts.get(at + 1).filter(|_| at + 2 < parts.len())?;
    let valid = !space.is_empty()
        && space.len() <= MAX_MOD_ID_UNITS
        && space.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.-".contains(&byte)
        });
    valid.then_some(space)
}

/// Lowercased sources and aliases of the rules `keep` takes.
fn surfaces(rules: &[TermRule], keep: impl Fn(&TermRule) -> bool) -> HashSet<String> {
    rules
        .iter()
        .filter(|rule| keep(rule))
        .flat_map(|rule| {
            rule.surfaces()
                .into_iter()
                .map(|surface| trimmed(surface).to_lowercase())
        })
        .collect()
}

/// Trimmed as moru.gg trims: JavaScript's `trim`, which also drops a byte
/// order mark but keeps U+0085.
fn trimmed(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// Length as JavaScript counts it.
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

// moru.gg's patterns (`glossaryProposalInput.ts`). Its URL and placeholder
// patterns carry no Unicode flag, so their classes, word boundaries and
// case folding stay ASCII here too.
static CONTROL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").expect("control pattern"));
static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u)https?://|www\.|\b[a-z0-9-]+\.(?:com|net|org|gg|io|me|xyz|ru|cn|kr|jp)\b")
        .expect("URL pattern")
});
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u)%(?:[0-9]+\$)?[-#+0,(]*[0-9]*(?:\.[0-9]+)?[sdifxXcboeEgGn]|\{[\w.-]*\}|\$\{")
        .expect("placeholder pattern")
});
static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{L}").expect("letter pattern"));
static SCRIPTS: LazyLock<HashMap<&'static str, Regex>> = LazyLock::new(|| {
    [
        "Latin",
        "Cyrillic",
        "Arabic",
        "Greek",
        "Hebrew",
        "Devanagari",
        "Tamil",
        "Han",
        "Hiragana",
        "Katakana",
        "Hangul",
        "Kannada",
        "Thai",
        "Lao",
        "Georgian",
        "Armenian",
        "Gothic",
    ]
    .into_iter()
    .map(|name| {
        let pattern = Regex::new(&format!(r"\p{{Script={name}}}")).expect("a Unicode script");
        (name, pattern)
    })
    .collect()
});

/// Whether `text` has a letter of `target_lang`'s script, as moru.gg asks.
fn has_script(text: &str, target_lang: &str) -> bool {
    match target_scripts(target_lang) {
        Some(scripts) => scripts.iter().any(|name| {
            SCRIPTS
                .get(name)
                .is_some_and(|script| script.is_match(text))
        }),
        None => LETTER.is_match(text),
    }
}

/// The scripts a translation into `lang` must use: a script subtag decides,
/// else the language; `None` accepts any letter.
fn target_scripts(lang: &str) -> Option<&'static [&'static str]> {
    match lang {
        "sr_cs" => return Some(&["Latin"]),
        "sr_sp" => return Some(&["Cyrillic"]),
        // Upside-down English is mostly symbols.
        "en_ud" => return None,
        _ => {}
    }
    let mut parts = lang.split('_');
    let language = parts.next().unwrap_or_default();
    parts
        .find_map(subtag_scripts)
        .or_else(|| language_scripts(language))
}

fn subtag_scripts(subtag: &str) -> Option<&'static [&'static str]> {
    Some(match subtag {
        "latn" => &["Latin"],
        "cyrl" => &["Cyrillic"],
        "arab" => &["Arabic"],
        "grek" => &["Greek"],
        "hebr" => &["Hebrew"],
        "deva" => &["Devanagari"],
        "taml" => &["Tamil"],
        "hans" | "hant" => &["Han"],
        "jpan" => &["Hiragana", "Katakana", "Han"],
        "kore" => &["Hangul"],
        _ => return None,
    })
}

fn language_scripts(language: &str) -> Option<&'static [&'static str]> {
    const LATIN: [&str; 89] = [
        "af", "ast", "az", "bar", "br", "brb", "bs", "ca", "cbk", "cs", "cy", "da", "de", "en",
        "enp", "enws", "eo", "es", "esan", "et", "eu", "fi", "fil", "fo", "fr", "fra", "fur", "fy",
        "ga", "gd", "gl", "go", "haw", "hn", "hr", "hu", "id", "ig", "io", "is", "isv", "it",
        "jbo", "jv", "ksh", "kw", "la", "lb", "li", "lmo", "lol", "lt", "lv", "ms", "mt", "nah",
        "nds", "nl", "nn", "no", "oc", "ovd", "pl", "pls", "pt", "qcb", "qid", "qya", "ro", "se",
        "sk", "sl", "so", "sq", "sv", "sxu", "szl", "tl", "tlh", "tok", "tr", "tzo", "uz", "val",
        "vec", "vi", "vp", "vro", "yo",
    ];
    const CYRILLIC: [&str; 15] = [
        "ru", "uk", "be", "bg", "mk", "kk", "ky", "mn", "tt", "ba", "sah", "cv", "hal", "ry", "rpr",
    ];
    if LATIN.contains(&language) {
        return Some(&["Latin"]);
    }
    if CYRILLIC.contains(&language) {
        return Some(&["Cyrillic"]);
    }
    Some(match language {
        "sr" => &["Cyrillic", "Latin"],
        "el" => &["Greek"],
        "he" | "yi" => &["Hebrew"],
        "ar" | "fa" => &["Arabic"],
        "zlm" => &["Arabic", "Latin"],
        "hi" => &["Devanagari"],
        "ta" => &["Tamil"],
        "kn" => &["Kannada"],
        "th" => &["Thai"],
        "lo" => &["Lao"],
        "ka" => &["Georgian"],
        "hy" => &["Armenian"],
        "got" => &["Gothic"],
        "zh" | "lzh" => &["Han"],
        "ja" => &["Hiragana", "Katakana", "Han"],
        "ko" => &["Hangul"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
