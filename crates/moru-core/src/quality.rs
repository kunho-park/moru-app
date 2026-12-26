//! What a translation gives away about itself without a model: a name that
//! is not the agreed one, a number that changed, a half that is missing.
//!
//! A false alarm costs another call and may undo a good line, so whatever a
//! rule cannot be sure of it leaves alone.

mod korean;
mod left_out;
mod letters;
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
use crate::order;
use crate::placeholder::plain;

pub use left_out::left_out;
pub use letters::is_mixed;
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
    /// The words it is about; of a term, `the name → what it is called`.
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
            FlawKind::Long => write!(f, "Much longer than its source: something is added"),
            FlawKind::Register => write!(f, "Changes its tone within one text: {about}"),
            FlawKind::Grammar => write!(f, "Wrong particle: '{about}'"),
        }
    }
}

/// Whether `translated` has every one of `terms`, those its source only seems
/// to mention too. Of several readings of a name one is enough.
pub fn says_all(target_locale: &str, translated: &str, terms: &[&TermRule]) -> bool {
    let shown = plain(translated);
    terms.iter().all(|rule| {
        let name = rule.source.to_lowercase();
        terms
            .iter()
            .filter(|other| other.source.to_lowercase() == name)
            .any(|reading| names::says(target_locale, &shown, &reading.target))
    })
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
    if let (Some(one), Some(other)) = registers(&pair.target, &shown) {
        flaws.push(Flaw {
            kind: FlawKind::Register,
            about: format!("'{one}' and '{other}'"),
        });
    }
    if pair.target == "ko_kr" {
        if let Some(turned) = order::turned_round(source, translated) {
            flaws.push(Flaw {
                kind: FlawKind::Value,
                about: format!("{turned} (the values stand the wrong way round)"),
            });
        }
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

/// Whether a whole sentence came back as it was. A name may stay as it is.
fn copied(pair: &LangPair, source: &str, translated: &str) -> bool {
    let small = |word: &&str| !word.chars().next().is_some_and(char::is_uppercase);
    pair.source != pair.target
        && source.split_whitespace().eq(translated.split_whitespace())
        && translated.split_whitespace().count() >= 3
        && translated.split_whitespace().filter(small).count() >= 2
}

/// Whether `source` reads the same in every language: codes, addresses,
/// numbers, and names that `terms` keep as they are.
pub fn stays(source: &str, terms: &[TermRule]) -> bool {
    let mut rest = plain(source).into_owned();
    // A command with what it is about.
    let first = rest.split_whitespace().next();
    if first.is_some_and(|word| word.starts_with('/') && values::is_literal(word)) {
        return true;
    }
    let kept = terms.iter().filter(|rule| rule.source == rule.target);
    for name in kept.flat_map(TermRule::surfaces) {
        for (at, found) in rest.clone().match_indices(name) {
            let around = [
                rest[..at].chars().next_back(),
                rest[at + found.len()..].chars().next(),
            ];
            if around.iter().flatten().all(|c| !c.is_alphanumeric()) {
                rest.replace_range(at..at + found.len(), &" ".repeat(found.len()));
            }
        }
    }
    rest.split_whitespace().all(|word| {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let letters = bare.chars().filter(|c| c.is_alphabetic()).count();
        // `F102-O`, and a room called `C`.
        let code = !bare.chars().any(char::is_lowercase)
            && (letters < 2 || bare.contains(|c: char| c.is_ascii_digit()));
        code || values::is_literal(word)
    })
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

/// A polite word of a text and a plain one, as far as it has them.
type Registers<'t> = (Option<&'t str>, Option<&'t str>);

/// How `text` talks to its reader, where that shows in its words.
fn registers<'t>(locale: &str, text: &'t str) -> Registers<'t> {
    let word = |word: &'static str| text.contains(word).then_some(word);
    match locale {
        "ko_kr" => korean::registers(text),
        "ja_jp" => japanese_registers(text),
        "zh_cn" | "zh_tw" => (word("您"), word("你")),
        _ => (None, None),
    }
}

/// Whether `text`, as a file has it, is polite to its reader. `None` when it
/// doesn't say, or is now one and now the other.
pub fn is_polite(locale: &str, text: &str) -> Option<bool> {
    match registers(locale, &plain(text)) {
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        _ => None,
    }
}

fn japanese_registers(text: &str) -> Registers<'_> {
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
        return (None, None);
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
    (polite, plain)
}

/// `translated` with what has only one right form put right: Korean
/// particles, full-width punctuation, doubled spaces, and a name's original
/// in brackets after it.
pub fn tidied(pair: &LangPair, source: &str, translated: String) -> String {
    let mut text = spacing::tidy(pair, source, translated);
    if pair.target == "ko_kr" {
        text = korean::mended(text);
        for (range, right) in korean::particles(&text).into_iter().rev() {
            text.replace_range(range, right);
        }
        if let Some(at) = korean::lost_stop(source, &text) {
            text.insert(at, '.');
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
/// most of those: names of the same kind of thing, texts long enough to mean
/// one thing only, and rows of a series, `Row 1` and `Row 2`. In a `map` only
/// the last ones, since its scenes give the same words different meanings.
pub fn uneven<'a>(
    locale: &str,
    map: bool,
    rows: impl IntoIterator<Item = Line<'a>>,
) -> Vec<(usize, Flaw)> {
    const MIN_WORDS: usize = 4;
    /// What is said, without its numbers, and those of each row that says it.
    type Readings = Vec<(String, Vec<(usize, Vec<String>)>)>;
    let mut groups: HashMap<(String, Option<String>), Readings> = HashMap::new();
    for (index, row) in rows.into_iter().enumerate() {
        // Another number bends the word behind it in some languages.
        let series = !inflects(locale) && row.source.chars().any(|c| c.is_ascii_digit());
        let sense = sense(row.key);
        let long = row.source.split_whitespace().count() >= MIN_WORDS;
        if !series && (map || sense.is_none() && !long) {
            continue;
        }
        let (source, _) = numberless(row.source, series);
        if series && !source.chars().any(char::is_alphabetic) {
            continue;
        }
        let (mut said, numbers) = numberless(row.translated, series);
        if series && locale == "ko_kr" {
            said = korean::either(&said, NUMBER);
        }
        let readings = groups.entry((source, sense)).or_default();
        match readings.iter_mut().find(|(text, _)| *text == said) {
            Some((_, rows)) => rows.push((index, numbers)),
            None => readings.push((said, vec![(index, numbers)])),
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
                found.extend(rows.iter().map(|(row, numbers)| {
                    let mut numbers = numbers.iter();
                    let as_most = readings[common].0.split(NUMBER).collect::<Vec<_>>();
                    let mut about = as_most[0].to_owned();
                    for rest in &as_most[1..] {
                        about.push_str(numbers.next().map_or("…", String::as_str));
                        about.push_str(rest);
                    }
                    if locale == "ko_kr" {
                        for (range, right) in korean::particles(&about).into_iter().rev() {
                            about.replace_range(range, right);
                        }
                    }
                    let flaw = Flaw {
                        kind: FlawKind::Uneven,
                        about,
                    };
                    (*row, flaw)
                }));
            }
        }
    }
    found.sort_by_key(|(row, _)| *row);
    found
}

const NUMBER: char = '\u{1}';

/// `text` with a mark for each of its numbers if it is one of a `series`, and
/// those numbers.
fn numberless(text: &str, series: bool) -> (String, Vec<String>) {
    if !series {
        return (text.to_owned(), Vec::new());
    }
    let (mut out, mut numbers) = (String::with_capacity(text.len()), Vec::new());
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
        let digits = rest[at..].find(|c: char| !c.is_ascii_digit());
        let end = digits.map_or(rest.len(), |digits| at + digits);
        out.push_str(&rest[..at]);
        out.push(NUMBER);
        numbers.push(rest[at..end].to_owned());
        rest = &rest[end..];
    }
    out.push_str(rest);
    (out, numbers)
}
