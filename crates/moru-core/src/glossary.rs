//! Glossary: the term rules a translation batch must follow.
//!
//! A rule maps one source term to its target reading for one language pair.
//! `key_scope` narrows a rule to the lang keys it may fire on, which keeps
//! homographs apart: vanilla "Wither" is the boss 위더 under `entity.*` but
//! the status effect 시듦 under `effect.*`.
//!
//! [`filter`] picks the rules one batch is prompted with, [`store`] keeps
//! the per-pair user glossary on disk, [`harvest`] and [`miner`] mine terms
//! from a pack's own translations, [`one_word`] keeps the short ones to the
//! mod they are from, [`vanilla`] derives rules from the game's lang files
//! and [`community`] pulls moru.gg's published snapshots.

#[cfg(feature = "native")]
pub mod community;
pub mod csv;
pub mod filter;
pub mod harvest;
pub mod miner;
pub mod one_word;
#[cfg(feature = "native")]
pub mod store;
#[cfg(feature = "native")]
pub mod vanilla;

#[cfg(all(test, feature = "native"))]
mod tests;

use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

pub use filter::select_terms;
#[cfg(feature = "native")]
pub use store::GlossaryStore;

/// A source → target language pair, as Minecraft locale codes (`en_us`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LangPair {
    pub source: String,
    pub target: String,
}

impl LangPair {
    pub fn new(source: impl Into<String>, target: impl Into<String>) -> Self {
        LangPair {
            source: source.into(),
            target: target.into(),
        }
    }
}

impl fmt::Display for LangPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}→{}", self.source, self.target)
    }
}

/// Where a rule came from. `Vanilla` and `Community` are owned by the
/// server and replaced wholesale on every sync; `Manual` and `Extracted`
/// are the user's and survive it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TermOrigin {
    Vanilla,
    Community,
    Manual,
    Extracted,
}

impl TermOrigin {
    pub const ALL: [TermOrigin; 4] = [
        TermOrigin::Vanilla,
        TermOrigin::Community,
        TermOrigin::Manual,
        TermOrigin::Extracted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TermOrigin::Vanilla => "vanilla",
            TermOrigin::Community => "community",
            TermOrigin::Manual => "manual",
            TermOrigin::Extracted => "extracted",
        }
    }

    /// Lenient parse for CSV cells and old documents: anything unknown is
    /// a hand-written row, so it imports as `Manual` instead of failing.
    pub fn parse_lenient(value: &str) -> TermOrigin {
        let value = value.trim().to_ascii_lowercase();
        TermOrigin::ALL
            .into_iter()
            .find(|origin| origin.as_str() == value)
            .unwrap_or(TermOrigin::Manual)
    }

    /// Rows the community sync owns.
    pub fn is_server_owned(self) -> bool {
        matches!(self, TermOrigin::Vanilla | TermOrigin::Community)
    }

    /// Which reading wins when two origins disagree on the same source term
    /// and key scope: the user's own edit (anything else would silently
    /// ignore it), then the game's translation, then what the community
    /// settled, then mined guesses.
    pub fn precedence(self) -> u8 {
        match self {
            TermOrigin::Manual => 3,
            TermOrigin::Vanilla => 2,
            TermOrigin::Community => 1,
            TermOrigin::Extracted => 0,
        }
    }
}

impl fmt::Display for TermOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One terminology rule. `source` is the primary surface form; `aliases`
/// are further forms that also trigger it. An empty `key_scope` applies the
/// rule to every key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TermRule {
    pub source: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub origin: TermOrigin,
    /// From the paired language files in this run's modpack, not a saved rule.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_mod: bool,
    /// Told where a row may mean the thing, and no line is held to it: the
    /// name of one word that another mod of the pack has for something.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hint: bool,
    #[serde(default)]
    pub key_scope: Vec<String>,
    /// Which meaning of the word this is, where it has more than one: `an
    /// electric charge` beside `running at someone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Rank of a rule without a `key_scope`: it applies to every key, and any
/// scoped rule covering that key outranks it.
pub const UNSCOPED_RANK: (usize, usize) = (0, 0);

impl TermRule {
    /// A rule with no aliases and no scope.
    pub fn new(source: impl Into<String>, target: impl Into<String>, origin: TermOrigin) -> Self {
        TermRule {
            source: source.into(),
            target: target.into(),
            aliases: Vec::new(),
            origin,
            from_mod: false,
            hint: false,
            key_scope: Vec::new(),
            note: None,
        }
    }

    pub fn with_scope<S: AsRef<str>>(mut self, scope: impl IntoIterator<Item = S>) -> Self {
        self.key_scope = normalize_key_scope(scope);
        self
    }

    /// Every surface form that triggers the rule: `source`, then aliases,
    /// without repeats (case-insensitive).
    pub fn surfaces(&self) -> Vec<&str> {
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for surface in std::iter::once(&self.source).chain(&self.aliases) {
            let lowered = surface.to_lowercase();
            if surface.trim().is_empty() || seen.contains(&lowered) {
                continue;
            }
            seen.push(lowered);
            out.push(surface.as_str());
        }
        out
    }

    /// Precedence rank of this rule for `key`: [`UNSCOPED_RANK`] without a
    /// scope, the most specific matching pattern's rank with one, `None`
    /// when the rule is scoped away from `key`. Higher wins.
    pub fn scope_rank(&self, key: &str) -> Option<(usize, usize)> {
        if self.key_scope.is_empty() {
            return Some(UNSCOPED_RANK);
        }
        self.key_scope
            .iter()
            .filter_map(|pattern| pattern_rank(pattern, key))
            .max()
    }
}

/// Drop blank patterns, trim, dedup and sort, so two spellings of one scope
/// compare equal.
pub fn normalize_key_scope<S: AsRef<str>>(scope: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut patterns: Vec<String> = scope
        .into_iter()
        .map(|pattern| pattern.as_ref().trim().to_owned())
        .filter(|pattern| !pattern.is_empty())
        .collect();
    patterns.sort();
    patterns.dedup();
    patterns
}

/// One dotted-glob segment is `*` or a literal of the characters lang keys
/// use (mixed case, dashes). Identical to moru-web's glossary key-scope
/// grammar: a scope one end accepts and the other rejects is stored but dead.
static KEY_SCOPE_PATTERN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:\*|[A-Za-z0-9_-]+)(?:\.(?:\*|[A-Za-z0-9_-]+))*\z")
        .expect("key scope grammar compiles")
});

/// Whether `value` is a well-formed `key_scope` glob. A malformed one (a
/// CSV separator mismatch gives `effect.*;status_effect.*`) never matches
/// any key, which [`TermRule::scope_rank`] cannot tell from an honest miss.
pub fn is_key_scope_pattern(value: &str) -> bool {
    KEY_SCOPE_PATTERN_RE.is_match(value)
}

/// `(literal segments, pattern segments)` when `pattern` covers the key.
fn pattern_rank(pattern: &str, key: &str) -> Option<(usize, usize)> {
    let mut parts = pattern.split('.').peekable();
    let mut segments = key.split('.');
    let mut literals = 0;
    let mut depth = 0;
    while let Some(part) = parts.next() {
        depth += 1;
        if part == "*" && parts.peek().is_none() {
            return Some((literals, depth));
        }
        let segment = segments.next()?;
        if part != "*" {
            if part != segment {
                return None;
            }
            literals += 1;
        }
    }
    segments.next().is_none().then_some((literals, depth))
}

/// Whether a `key_scope` list covers `key`; an empty list covers every key.
pub fn key_scope_covers<S: AsRef<str>>(key_scope: &[S], key: &str) -> bool {
    if key_scope.is_empty() {
        return true;
    }
    key_scope
        .iter()
        .any(|pattern| pattern_rank(pattern.as_ref(), key).is_some())
}
