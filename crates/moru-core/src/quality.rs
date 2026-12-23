//! What a translation gives away about itself without a model: a name that
//! is not the agreed one, a number that changed, a half that is missing.
//!
//! A false alarm costs another call and may undo a good line, so whatever a
//! rule cannot be sure of it leaves alone.

mod korean;
mod letters;
mod lines;
mod names;
mod spacing;
#[cfg(test)]
mod tests;
mod values;

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::glossary::miner::{is_name_key, name_key_prefix};
use crate::glossary::{LangPair, TermRule};
use crate::placeholder::plain;

pub use names::{Mention, inflects, mention, says};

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
    /// Much longer than its source, or words are there twice: something is
    /// made up.
    Long,
    /// Changes its way of addressing the reader within one text.
    Register,
    /// A particle or a space the language does not write so.
    Grammar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flaw {
    pub kind: FlawKind,
    /// The words it is about; of a term, `the name → what it is called`, and
    /// of words said twice, `the words → what the line has in colour`.
    pub about: String,
}

/// For a person's log and for the model that puts it right.
impl fmt::Display for Flaw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let about = &self.about;
        match self.kind {
            FlawKind::Term => {
                let (source, target) = about.split_once(" → ").unwrap_or((about, about));
                write!(
                    f,
                    "Glossary term mismatch: source has '{source}' but translation doesn't contain '{target}'"
                )
            }
            FlawKind::Uneven => write!(f, "Translated another way elsewhere: '{about}'"),
            FlawKind::Untranslated => write!(f, "Left untranslated: '{about}'"),
            FlawKind::Script => write!(f, "Written in another language: '{about}'"),
            FlawKind::Value => write!(f, "Missing or changed value: '{about}'"),
            FlawKind::Short => write!(f, "Much shorter than its source: something is left out"),
            FlawKind::Long if about.is_empty() => {
                write!(f, "Much longer than its source: something is added")
            }
            FlawKind::Long => {
                let (twice, own) = about.split_once(" → ").unwrap_or((about, ""));
                write!(f, "'{twice}' is there twice and once in the source")?;
                match own {
                    "" => Ok(()),
                    _ => write!(f, ": what this line says in colour is '{own}'"),
                }
            }
            FlawKind::Register => write!(f, "Changes its tone within one text: {about}"),
            FlawKind::Grammar => write!(f, "Wrong particle: '{about}'"),
        }
    }
}

/// What is wrong with `translated` as far as rules can tell. Both are as a
/// file has them, codes and all. `terms` are the agreed ones that `source`
/// mentions; two rules for one source are two meanings, and either will do.
pub fn flaws(pair: &LangPair, source: &str, translated: &str, terms: &[TermRule]) -> Vec<Flaw> {
    let (seen, shown) = (plain(source), plain(translated));
    if shown.trim().is_empty() || !seen.chars().any(char::is_alphabetic) {
        return Vec::new();
    }
    let mut flaws = Vec::new();
    names::missing(pair, &seen, &shown, terms, &mut flaws);
    if copied(pair, source, translated) {
        flaws.push(Flaw {
            kind: FlawKind::Untranslated,
            about: shown.trim().to_owned(),
        });
        return flaws;
    }
    letters::foreign(pair, &seen, &shown, &mut flaws);
    values::changed(pair, &seen, &shown, &mut flaws);
    if let Some(kind) = odd_length(pair, &seen, &shown) {
        flaws.push(Flaw {
            kind,
            about: String::new(),
        });
    }
    if let Some((one, other)) = mixed_register(&pair.target, &shown) {
        flaws.push(Flaw {
            kind: FlawKind::Register,
            about: format!("'{one}' and '{other}'"),
        });
    }
    if pair.target == "ko_kr" {
        for (range, _) in korean::particles(translated) {
            let word = translated[..range.end].rsplit(char::is_whitespace).next();
            flaws.push(Flaw {
                kind: FlawKind::Grammar,
                about: word.unwrap_or_default().to_owned(),
            });
        }
    }
    flaws
}

/// [`flaws`] of a text that its file has in `lines`, source and translation,
/// each with the line it is about: another language may pause elsewhere, so
/// a name or a number is only missing when no line has it.
pub fn flaws_by_line(
    pair: &LangPair,
    lines: &[(&str, &str)],
    terms: &[TermRule],
) -> Vec<(usize, Flaw)> {
    let (sources, translations): (Vec<&str>, Vec<&str>) = lines.iter().copied().unzip();
    let found = flaws(pair, &sources.join(" "), &translations.join(" "), terms);
    let place = |flaw: &Flaw| {
        let about = flaw.about.split(" → ").next().unwrap_or_default();
        let about = about.to_lowercase();
        let has = |line: &&str| !about.is_empty() && plain(line).to_lowercase().contains(&about);
        let place = translations.iter().position(has);
        place.or_else(|| sources.iter().position(has)).unwrap_or(0)
    };
    let mut found: Vec<(usize, Flaw)> =
        found.into_iter().map(|flaw| (place(&flaw), flaw)).collect();
    // The sentence comes right only if all of its lines may change.
    if lines.len() > 1
        && let Some(about) = lines::said_twice(lines)
    {
        for (line, source) in sources.iter().enumerate() {
            let own = lines::styled(source).join(", ");
            let about = if own.is_empty() {
                about.clone()
            } else {
                format!("{about} → {own}")
            };
            let kind = FlawKind::Long;
            found.push((line, Flaw { kind, about }));
        }
    }
    found
}

/// Whether a whole sentence came back as it was. A name may stay as it is.
fn copied(pair: &LangPair, source: &str, translated: &str) -> bool {
    let small = |word: &&str| !word.chars().next().is_some_and(char::is_uppercase);
    pair.source != pair.target
        && source.split_whitespace().eq(translated.split_whitespace())
        && translated.split_whitespace().count() >= 3
        && translated.split_whitespace().filter(small).count() >= 2
}

/// How many letters of English one letter says as much as, in the middle of
/// what mods ship translated.
fn weight(locale: &str) -> f64 {
    match locale.split('_').next().unwrap_or(locale) {
        "ko" => 2.2,
        "ja" => 1.95,
        "zh" | "lzh" => 2.9,
        "de" | "fr" | "es" | "it" | "pt" => 0.86,
        _ => 1.0,
    }
}

/// Fewer letters than this may become a name of any length.
const MIN_LENGTH: f64 = 24.0;
/// From here on a text is a sentence, which has a length of its own.
const SENTENCE_LENGTH: f64 = 40.0;
const SHORTEST: f64 = 0.4;
const SHORTEST_SENTENCE: f64 = 0.5;
const LONGEST: f64 = 1.9;

fn odd_length(pair: &LangPair, source: &str, translated: &str) -> Option<FlawKind> {
    let length = |locale: &str, text: &str| {
        let letters = text.chars().filter(|c| c.is_alphanumeric());
        let own = weight(locale);
        // Latin letters in a Korean text weigh what they always do.
        letters
            .map(|c| if c.is_ascii() { 1.0 } else { own })
            .sum::<f64>()
    };
    let (had, has) = (
        length(&pair.source, source),
        length(&pair.target, translated),
    );
    if had < MIN_LENGTH {
        return None;
    }
    let shortest = if had < SENTENCE_LENGTH {
        SHORTEST
    } else {
        SHORTEST_SENTENCE
    };
    if has < had * shortest {
        Some(FlawKind::Short)
    } else if has > had * LONGEST {
        Some(FlawKind::Long)
    } else {
        None
    }
}

/// Two words of one text that address the reader differently.
fn mixed_register(locale: &str, text: &str) -> Option<(String, String)> {
    match locale {
        "ko_kr" => korean::mixed_register(text),
        "ja_jp" => mixed_japanese(text),
        "zh_cn" | "zh_tw" => {
            (text.contains('你') && text.contains('您')).then(|| ("你".to_owned(), "您".to_owned()))
        }
        _ => None,
    }
}

fn mixed_japanese(text: &str) -> Option<(String, String)> {
    const POLITE: [&str; 9] = [
        "です",
        "ます",
        "でした",
        "ました",
        "ません",
        "でしょう",
        "ましょう",
        "ください",
        "下さい",
    ];
    const PLAIN: [&str; 7] = [
        "である",
        "だった",
        "だろう",
        "のだ",
        "ている",
        "していた",
        "できる",
    ];
    if text.contains(['「', '『', '"', '“']) {
        return None;
    }
    let (mut polite, mut plain) = (None, None);
    for sentence in text.split(['。', '！', '？', '!', '?', '\n']) {
        let sentence = sentence
            .trim()
            .trim_end_matches(['ね', 'よ', 'か', 'ぞ', 'な']);
        if let Some(end) = POLITE.iter().find(|end| sentence.ends_with(*end)) {
            polite.get_or_insert(*end);
        } else if let Some(end) = PLAIN.iter().find(|end| sentence.ends_with(*end)) {
            plain.get_or_insert(*end);
        }
    }
    Some((polite?.to_owned(), plain?.to_owned()))
}

/// `translated` with what has only one right form put right: Korean
/// particles, full-width punctuation, doubled spaces, and a name's original
/// in brackets after it.
pub fn tidied(pair: &LangPair, source: &str, translated: String) -> String {
    let mut text = spacing::tidy(pair, source, translated);
    if pair.target == "ko_kr" {
        for (range, right) in korean::particles(&text).into_iter().rev() {
            text.replace_range(range, right);
        }
    }
    text
}

/// A row as [`uneven`] compares them.
#[derive(Debug, Clone, Copy)]
pub struct Line<'a> {
    pub key: &'a str,
    pub source: &'a str,
    pub translated: &'a str,
}

/// What a name key names. An item and the block it places are one thing.
/// `None` for a key that names nothing.
pub fn sense(key: &str) -> Option<String> {
    if !is_name_key(key) {
        return None;
    }
    let kind = name_key_prefix(key)?.to_lowercase();
    Some(if kind == "block" {
        "item".to_owned()
    } else {
        kind
    })
}

/// The rows that say the same as others and are translated another way than
/// most of those: names of the same kind of thing, and texts long enough to
/// mean one thing only. Rows of a map are for the caller to leave out, whose
/// scenes give the same words different meanings.
pub fn uneven<'a>(rows: impl IntoIterator<Item = Line<'a>>) -> Vec<(usize, Flaw)> {
    const MIN_WORDS: usize = 4;
    type Readings<'a> = Vec<(&'a str, Vec<usize>)>;
    let mut groups: HashMap<(String, Option<String>), Readings<'a>> = HashMap::new();
    for (index, row) in rows.into_iter().enumerate() {
        let sense = sense(row.key);
        if sense.is_none() && row.source.split_whitespace().count() < MIN_WORDS {
            continue;
        }
        let readings = groups.entry((row.source.to_owned(), sense)).or_default();
        match readings
            .iter_mut()
            .find(|(text, _)| *text == row.translated)
        {
            Some((_, rows)) => rows.push(index),
            None => readings.push((row.translated, vec![index])),
        }
    }
    let mut found = Vec::new();
    for readings in groups.into_values().filter(|readings| readings.len() > 1) {
        // The first of the most frequent ones.
        let most = readings.iter().map(|(_, rows)| rows.len()).max();
        let common = readings
            .iter()
            .position(|(_, rows)| Some(rows.len()) == most)
            .unwrap_or(0);
        for (at, (_, rows)) in readings.iter().enumerate() {
            if at != common {
                found.extend(rows.iter().map(|&row| {
                    let flaw = Flaw {
                        kind: FlawKind::Uneven,
                        about: readings[common].0.to_owned(),
                    };
                    (row, flaw)
                }));
            }
        }
    }
    found.sort_by_key(|(row, _)| *row);
    found
}
