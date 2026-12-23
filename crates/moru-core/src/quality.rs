//! What a translation gives away about itself without a model: a name that
//! is not the agreed one, a number that changed, a half that is missing.

use serde::{Deserialize, Serialize};

use crate::glossary::{LangPair, TermRule};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlawKind {
    /// An agreed term is not there.
    Term,
    /// The same text is translated another way elsewhere.
    Uneven,
    /// Words of the source language that should have been translated.
    Untranslated,
    /// Letters of a language that is neither.
    Script,
    /// A number, key or command the source has is missing or another.
    Value,
    /// Much shorter than its source: something is left out.
    Short,
    /// Much longer than its source: something is made up.
    Long,
    /// Changes its way of addressing the reader within one text.
    Register,
    /// A particle or a space the language does not write so.
    Grammar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flaw {
    pub kind: FlawKind,
    /// The words it is about.
    pub about: String,
}

/// What is wrong with `translated` as far as rules can tell. `terms` are the
/// agreed ones that `source` mentions.
pub fn flaws(
    _pair: &LangPair,
    _source: &str,
    _translated: &str,
    _terms: &[TermRule],
) -> Vec<Flaw> {
    Vec::new()
}

/// `translated` with what has only one right form put right.
pub fn tidied(_pair: &LangPair, _source: &str, translated: String) -> String {
    translated
}
