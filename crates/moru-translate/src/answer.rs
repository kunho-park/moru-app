//! One row's answer: what the file gets of it, and what is wrong with it.

use indexmap::IndexMap;
use moru_core::entry::{TranslationFiller, translation_filler};
use moru_core::glossary::{LangPair, TermRule};
use moru_core::placeholder::{self, ProtectedText};
use moru_core::quality;

use crate::rules::LabelRules;
use crate::texts::Row;
use crate::translator::Verdict;

/// A row whose text a model translates.
#[derive(Debug, Clone)]
pub(crate) struct Subject<'a> {
    pub row: Row<'a>,
    /// Its source as a model sees it.
    pub text: ProtectedText,
}

impl<'a> Subject<'a> {
    pub fn new(row: Row<'a>) -> Self {
        Subject {
            row,
            text: row.shield(),
        }
    }
}

/// `answer` as the file gets it: the tokens restored, the label rules' heads
/// and what has only one right form put right, and what the source has
/// around it, or around each of its lines, around it. `Err` says why it
/// can't be used.
pub(crate) fn finished(
    pair: &LangPair,
    labels: &LabelRules,
    row: Row<'_>,
    text: &ProtectedText,
    answer: &str,
) -> Result<String, String> {
    let source = row.source;
    let restored = text
        .restore(answer.trim())
        .map_err(|error| error.to_string())?;
    let restored = placeholder::repaired(source, restored);
    if text.lines() > 1 {
        let lines = restored.split('\n');
        let tidied: Vec<String> = lines
            .map(|line| quality::tidied(pair, source, line.trim().to_owned()))
            .collect();
        return text.laid_out(&tidied.join("\n"));
    }
    let restored = labels.apply(&pair.target, row.key, source, restored);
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

/// What is wrong with the answer to a row. `terms` are the names its call
/// listed.
pub(crate) fn judge(
    pair: &LangPair,
    labels: &LabelRules,
    terms: &[TermRule],
    subject: &Subject<'_>,
    answer: &str,
) -> Verdict {
    let Subject { row, text } = subject;
    let refused = |errors: Vec<String>| Verdict {
        errors,
        ..Verdict::default()
    };
    if answer.trim().is_empty() {
        return refused(vec!["translation is empty".to_owned()]);
    }
    let translated = match finished(pair, labels, *row, text, answer) {
        Ok(translated) => translated,
        Err(why) => {
            let miscounted = miscounted(&text.protected, answer);
            return refused(match text.restore(answer.trim()) {
                // The codes are there; the lines are not the source's.
                Ok(_) => vec![why],
                Err(_) if miscounted.is_empty() => {
                    vec!["its percent signs do not match those of the source".to_owned()]
                }
                Err(_) => miscounted,
            });
        }
    };
    let mut errors = row.refusals(&translated);
    if let Some(sign) = placeholder::unreadable_format(row.source, &translated) {
        errors.push(format!(
            "`{sign}` breaks the line in the game: write it in words"
        ));
    }
    if let Some(value) = placeholder::added_value(row.source, &translated) {
        errors.push(format!(
            "`{value}` is not in the source, and the game would show it as it is written: leave it out"
        ));
    }
    if !errors.is_empty() {
        return refused(errors);
    }
    let copied = translation_filler(&pair.target, row.source, &translated)
        == Some(TranslationFiller::BlankOrCopied)
        && !quality::stays(row.source, terms);
    let flaws = if copied {
        vec!["still as it is in the source: translate it, unless it is a name that stays so".into()]
    } else {
        let flaws = row.flaws(pair, &translated, terms);
        flaws.iter().map(ToString::to_string).collect()
    };
    Verdict {
        errors,
        flaws,
        copied,
    }
}
