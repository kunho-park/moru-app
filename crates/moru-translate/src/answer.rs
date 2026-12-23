//! One row's answer: what the file gets of it, and what is wrong with it.

use indexmap::IndexMap;
use moru_core::entry::{TranslationFiller, translation_filler};
use moru_core::glossary::{LangPair, TermRule};
use moru_core::output::RowRule;
use moru_core::placeholder::{self, PlaceholderError, ProtectedText};
use moru_core::quality;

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

/// The tokens an answer has too often or too rarely, for whoever puts it
/// right.
fn miscounted(source: &str, answer: &str) -> Vec<String> {
    let mut counts: IndexMap<&str, (usize, usize)> = IndexMap::new();
    for token in placeholder::tokens(source) {
        counts.entry(token).or_default().0 += 1;
    }
    for token in placeholder::tokens(answer) {
        counts.entry(token).or_default().1 += 1;
    }
    counts
        .into_iter()
        .filter(|(_, (wanted, there))| wanted != there)
        .map(|(token, (wanted, there))| {
            let how = match wanted {
                0 => "leave it out",
                _ if there > wanted => "write the words without it where the source does",
                _ => "put it around the words it was around",
            };
            format!("{token} is there {there} times and has to be there {wanted} times: {how}")
        })
        .collect()
}

/// What is wrong with the answer to line `at` of `text`: a row, or all rows
/// that are lines of one text, each with its answer. `terms` are the names
/// its call listed.
pub(crate) fn judge(
    pair: &LangPair,
    labels: &LabelRules,
    terms: &[TermRule],
    text: &[(&Subject<'_>, &str)],
    at: usize,
) -> Verdict {
    let refused = |errors: Vec<String>| Verdict {
        errors,
        ..Verdict::default()
    };
    let (row, answer) = text[at];
    if answer.trim().is_empty() {
        return refused(vec!["translation is empty".to_owned()]);
    }
    let done = |(row, answer): &(&Subject<'_>, &str)| {
        finished(pair, labels, (row.key, row.source), &row.text, answer)
    };
    let Ok(translated) = done(&text[at]) else {
        let mut errors = miscounted(&row.text.protected, answer);
        if errors.is_empty() {
            errors.push("its percent signs do not match those of the source".to_owned());
        }
        return refused(errors);
    };
    let mut errors = RowRule::of(row.file).refusals(row.file, row.key, row.source, &translated);
    if let Some(sign) = placeholder::unreadable_format(row.source, &translated) {
        errors.push(format!(
            "`{sign}` breaks the line in the game: write it in words"
        ));
    }
    if !errors.is_empty() {
        return refused(errors);
    }
    let copied = translation_filler(&pair.target, row.source, &translated)
        == Some(TranslationFiller::BlankOrCopied);
    let flaws = if copied {
        vec!["still as it is in the source: translate it, unless it is a name that stays so".into()]
    } else {
        // A line that can't be read yet is put right first.
        let lines: Result<Vec<String>, _> = text.iter().map(done).collect();
        let lines = lines.unwrap_or_default();
        let lines: Vec<(&str, &str)> = text
            .iter()
            .zip(&lines)
            .map(|((row, _), translated)| (row.source, translated.as_str()))
            .collect();
        quality::flaws_by_line(pair, &lines, terms)
            .into_iter()
            .filter(|(line, _)| *line == at)
            .map(|(_, flaw)| flaw.to_string())
            .collect()
    };
    Verdict {
        errors,
        flaws,
        copied,
    }
}
