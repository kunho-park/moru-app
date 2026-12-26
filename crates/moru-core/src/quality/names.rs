//! Whether a text mentions a name, and whether its translation uses the
//! agreed one.

use std::ops::Range;

use super::{Flaw, FlawKind};
use crate::glossary::filter::forms_of;
use crate::glossary::{LangPair, TermOrigin, TermRule, vanilla};
use crate::literal::{Class, class};

/// How sure it is that a text means the thing a rule is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mention {
    /// The word is there, and may just be the word.
    Loose,
    /// One word of the game's in a longer name: `Drowned` in `the Drowned
    /// Gate`, which that name may say in its own way.
    Part,
    /// One word of the game's, written like a name: `Mending` in a sentence.
    Likely,
    /// This is the thing.
    Firm,
}

/// How surely `text`, as its reader sees it, mentions what `rule` is about;
/// `None` when it does not have its words.
pub fn mention(source_locale: &str, text: &str, rule: &TermRule) -> Option<Mention> {
    let mut surest = None;
    for surface in rule.surfaces() {
        for range in places(text, surface) {
            surest = surest.max(Some(sureness(source_locale, text, &range, rule)));
        }
    }
    surest
}

/// Where `text` has `surface` as a word of its own, in any case, or another
/// form of it.
fn places(text: &str, surface: &str) -> Vec<Range<usize>> {
    let folded = |c: char| c.to_lowercase().next().unwrap_or(c);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let lowered: Vec<char> = chars.iter().map(|&(_, c)| folded(c)).collect();
    let surface = surface.to_lowercase();
    let mut found = Vec::new();
    for form in std::iter::once(surface.clone()).chain(forms_of(&surface)) {
        let form: Vec<char> = form.chars().map(folded).collect();
        let (Some(&first), Some(&last)) = (form.first(), form.last()) else {
            continue;
        };
        for (at, window) in lowered.windows(form.len()).enumerate() {
            if window != form {
                continue;
            }
            let end = at + form.len();
            let before = at.checked_sub(1).map(|at| chars[at].1);
            let after = chars.get(end).map(|&(_, c)| c);
            let apart = |own: char, next: Option<char>| {
                class(own) == Class::Gap || next.is_none_or(|next| class(next) != class(own))
            };
            // Particles follow a Korean noun without a space, and anything
            // does in a script that has none.
            let alone = form.len() == 1;
            let starts = class(first) == Class::Letter && !alone || apart(first, before);
            let stops = matches!(class(last), Class::Hangul | Class::Letter) && !alone
                || apart(last, after);
            if starts && stops {
                let to = chars.get(end).map_or(text.len(), |&(at, _)| at);
                found.push(chars[at].0..to);
            }
        }
    }
    found
}

fn sureness(source_locale: &str, text: &str, range: &Range<usize>, rule: &TermRule) -> Mention {
    if rule.hint {
        return Mention::Loose;
    }
    let found = &text[range.clone()];
    let whole = text.trim_matches(|c: char| !c.is_alphanumeric()).len() <= found.len();
    let game = rule.origin == TermOrigin::Vanilla;
    let everyday =
        || game && vanilla::game(source_locale).is_some_and(|game| game.is_everyday(&rule.source));
    if whole {
        // `Speed` alone is a setting as often as the effect.
        return if everyday() {
            Mention::Loose
        } else {
            Mention::Firm
        };
    }
    let words = found.split_whitespace().count();
    if !found.chars().any(|c| c.is_uppercase() || c.is_lowercase()) {
        // Without capitals only a longer word is hardly ever another one.
        return if (words >= 2 || found.chars().count() >= 3) && !everyday() {
            Mention::Firm
        } else {
            Mention::Loose
        };
    }
    if words >= 2 {
        // `dark forest` is a biome of the game or just dark.
        return if !game || is_titled(found) {
            Mention::Firm
        } else {
            Mention::Loose
        };
    }
    // `[Guide]: Come in!`
    if !game && text[..range.start].ends_with('[') && text[range.end..].starts_with(']') {
        return Mention::Firm;
    }
    if !has_capital(found) || begins_sentence(text, range.start) || is_titled(text) {
        Mention::Loose
    } else if !game {
        Mention::Firm
    } else if in_other_name(text, range) {
        Mention::Part
    } else {
        Mention::Likely
    }
}

/// Whether the word at `range` is one of several with a capital, `Drowned`
/// in `the Drowned Gate`.
fn in_other_name(text: &str, range: &Range<usize>) -> bool {
    let after = text[range.end..]
        .trim_start_matches("'s")
        .trim_start_matches("’s");
    let next = after
        .strip_prefix(' ')
        .and_then(|rest| rest.split(' ').next());
    let before = text[..range.start].strip_suffix(' ');
    let last = before.and_then(|rest| rest.rsplit(' ').next());
    let starts =
        before.is_some_and(|rest| begins_sentence(rest, rest.rfind(' ').map_or(0, |at| at + 1)));
    next.is_some_and(has_capital) || !starts && last.is_some_and(has_capital)
}

fn has_capital(word: &str) -> bool {
    word.chars().next().is_some_and(char::is_uppercase)
}

/// Whether the longer words of `text` begin with a capital, as in a title.
fn is_titled(text: &str) -> bool {
    let longer = || {
        text.split_whitespace()
            .map(|word| word.trim_start_matches(|c: char| !c.is_alphanumeric()))
            .filter(|word| word.chars().count() > 3)
    };
    longer().next().is_some() && longer().all(has_capital)
}

fn begins_sentence(text: &str, at: usize) -> bool {
    text[..at]
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '“' | '\'' | '(' | '['))
        .chars()
        .next_back()
        .is_none_or(|c| {
            matches!(
                c,
                '.' | '!' | '?' | ':' | ';' | '-' | '•' | '*' | '…' | '|' | '/'
            )
        })
}

/// Whether `text` in the language of `locale` has the name `rendering`,
/// inflected or not.
pub fn says(locale: &str, text: &str, rendering: &str) -> bool {
    let squeezed = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let wanted = squeezed(rendering);
    if wanted.is_empty() || squeezed(text).contains(&wanted) {
        return true;
    }
    if !inflects(locale) {
        return false;
    }
    let spoken: Vec<String> = words(text).collect();
    let mut names = words(rendering).peekable();
    let has = |name: &String| {
        // The stem stays; what follows it depends on the sentence.
        let length = name.chars().count();
        let stem = (length * 3).div_ceil(5).max(3).min(length);
        spoken.iter().any(|word| {
            let same = word.chars().zip(name.chars()).take_while(|(a, b)| a == b);
            same.count() >= stem
        })
    };
    names.peek().is_some() && names.all(|name| name.chars().count() <= 3 || has(&name))
}

/// Whether the language of `locale` writes a word another way in a sentence
/// than in a list.
pub fn inflects(locale: &str) -> bool {
    let language = locale.split('_').next().unwrap_or(locale);
    !matches!(
        language,
        "ko" | "ja" | "zh" | "lzh" | "th" | "vi" | "id" | "ms"
    )
}

/// Lower-case words without what a plural or a case does to their vowels.
fn words(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| {
            word.chars()
                .flat_map(char::to_lowercase)
                .map(|c| match c {
                    'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'ą' => 'a',
                    'é' | 'è' | 'ê' | 'ë' | 'ę' | 'ě' => 'e',
                    'í' | 'ì' | 'î' | 'ï' => 'i',
                    'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ő' => 'o',
                    'ú' | 'ù' | 'û' | 'ü' | 'ů' | 'ű' => 'u',
                    'ł' => 'l',
                    'ё' => 'е',
                    c => c,
                })
                .collect()
        })
}

/// The names `source` surely mentions and `translated` does not have, by the
/// agreed rendering or, for a word with more than one meaning, any of them.
pub(super) fn missing(
    pair: &LangPair,
    source: &str,
    translated: &str,
    terms: &[TermRule],
    flaws: &mut Vec<Flaw>,
) {
    let mut found: Vec<(Range<usize>, &TermRule, Mention)> = Vec::new();
    for rule in terms {
        for surface in rule.surfaces() {
            for range in places(source, surface) {
                let sure = sureness(&pair.source, source, &range, rule);
                found.push((range, rule, sure));
            }
        }
    }
    // `Ember` is not mentioned where `Ember Core` is.
    let covered = |range: &Range<usize>| {
        found.iter().any(|(other, _, _)| {
            other.len() > range.len() && other.start <= range.start && range.end <= other.end
        })
    };
    let mut seen: Vec<String> = Vec::new();
    for (range, rule, sure) in &found {
        let name = rule.source.to_lowercase();
        if *sure != Mention::Firm || covered(range) || seen.contains(&name) {
            continue;
        }
        let readings: Vec<&str> = terms
            .iter()
            .filter(|other| other.source.to_lowercase() == name)
            .map(|other| other.target.as_str())
            .collect();
        if !readings
            .iter()
            .any(|reading| says(&pair.target, translated, reading))
        {
            flaws.push(Flaw {
                kind: FlawKind::Term,
                about: format!("{} → {}", rule.source, readings.join(" / ")),
            });
        }
        seen.push(name);
    }
}
