//! One row's answer: what the file gets of it, and what is wrong with it.

use moru_core::entry::{TranslationFiller, translation_filler};
use moru_core::glossary::{LangPair, TermRule};
use moru_core::output::RowRule;
use moru_core::placeholder::{self, PlaceholderError, ProtectedText};
use moru_core::quality;
use moru_core::validator::check_protected;

use crate::rules::LabelRules;
use crate::translator::Verdict;

/// A row whose text a model translates.
#[derive(Debug, Clone)]
pub(crate) struct Subject<'a> {
    pub file: &'a str,
    pub key: &'a str,
    pub source: &'a str,
    /// The source as a model sees it ([`placeholder::shield`]).
    pub text: ProtectedText,
}

impl<'a> Subject<'a> {
    pub fn new(file: &'a str, key: &'a str, source: &'a str) -> Self {
        Subject {
            file,
            key,
            source,
            text: placeholder::shield(source),
        }
    }
}

/// `answer` as the file gets it: the tokens restored, the label rules' heads
/// and what has only one right form put right, and the spaces the source has
/// around it around it.
pub(crate) fn finished(
    pair: &LangPair,
    labels: &LabelRules,
    (key, source): (&str, &str),
    text: &ProtectedText,
    answer: &str,
) -> Result<String, PlaceholderError> {
    let restored = placeholder::repaired(source, text.restore(answer.trim())?);
    let restored = labels.apply(&pair.target, key, source, restored);
    let tidied = quality::tidied(pair, source, restored);
    let body = source.trim();
    if body.len() == source.len() || body.is_empty() {
        return Ok(tidied);
    }
    let start = source.len() - source.trim_start().len();
    Ok(format!(
        "{}{}{}",
        &source[..start],
        tidied.trim(),
        &source[start + body.len()..]
    ))
}

/// What is wrong with `answer`. `terms` are the names its call listed.
pub(crate) fn judge(
    pair: &LangPair,
    labels: &LabelRules,
    row: &Subject<'_>,
    terms: &[TermRule],
    answer: &str,
) -> Verdict {
    let refused = |errors: Vec<String>| Verdict {
        errors,
        ..Verdict::default()
    };
    if answer.trim().is_empty() {
        return refused(vec!["translation is empty".to_owned()]);
    }
    let Ok(text) = finished(pair, labels, (row.key, row.source), &row.text, answer) else {
        let mut errors = check_protected(&row.text.protected, Some(answer));
        if errors.is_empty() {
            errors.push("its percent signs do not match those of the source".to_owned());
        }
        return refused(errors);
    };
    let mut errors = RowRule::of(row.file).refusals(row.file, row.key, row.source, &text);
    if let Some(sign) = placeholder::unreadable_format(row.source, &text) {
        errors.push(format!(
            "`{sign}` breaks the line in the game: write it in words"
        ));
    }
    if !errors.is_empty() {
        return refused(errors);
    }
    let copied = translation_filler(&pair.target, row.source, &text)
        == Some(TranslationFiller::BlankOrCopied);
    let flaws = if copied {
        vec!["still as it is in the source: translate it, unless it is a name that stays so".into()]
    } else {
        quality::flaws(pair, row.source, &text, terms)
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    Verdict {
        errors,
        flaws,
        copied,
    }
}
