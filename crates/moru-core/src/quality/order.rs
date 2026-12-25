//! Values that a Korean sentence has the wrong way round. English has `from`
//! and `by` in front of what they are about, Korean has 에서 and 에게 behind
//! it, and a value without a number is the next of the source.

use std::sync::LazyLock;

use regex::Regex;

use crate::placeholder::{Piece, pieces};

/// A value and the words around it, up to the ones next to it.
struct Slot<'t> {
    /// Which of the values the game has for the text, from 0.
    place: usize,
    before: String,
    literal: &'t str,
    after: String,
}

fn slots(text: &str) -> Vec<Slot<'_>> {
    let mut slots: Vec<Slot<'_>> = Vec::new();
    let mut words = String::new();
    let mut next = 0;
    for piece in pieces(text) {
        match piece {
            Piece::Value(literal) if literal.starts_with('%') => {
                if let Some(last) = slots.last_mut() {
                    last.after.clone_from(&words);
                }
                let numbered = literal[1..].split_once('$');
                let numbered = numbered.and_then(|(place, _)| place.parse::<usize>().ok());
                let place = numbered.unwrap_or_else(|| {
                    next += 1;
                    next
                });
                slots.push(Slot {
                    place: place.saturating_sub(1),
                    before: std::mem::take(&mut words),
                    literal,
                    after: String::new(),
                });
            }
            Piece::Text(text) | Piece::Value(text) => words.push_str(text),
            Piece::Break(_) => words.push('\n'),
            Piece::Code(_) => {}
        }
    }
    if let Some(last) = slots.last_mut() {
        last.after = words;
    }
    slots
}

/// What Korean says behind a value for a preposition of the source.
struct Role {
    word: &'static str,
    /// Others that are said the same.
    like: &'static [&'static str],
    behind: Regex,
}

static ROLES: LazyLock<[Role; 4]> = LazyLock::new(|| {
    let role = |word, like, behind| Role {
        word,
        like,
        behind: Regex::new(behind).expect("role pattern compiles"),
    };
    [
        role(
            "from",
            &[
                "in", "on", "at", "of", "into", "within", "inside", "through",
            ],
            r#"^['"”’]?(?:(?:개|명)?의 [^.,:()\n]{1,20}?|개체|개|명)?['"”’]?(?:에서|에게서|로부터)(?:[\s,.!]|$)"#,
        ),
        role(
            "by",
            &[
                "to", "for", "with", "from", "at", "on", "against", "using", "holding",
            ],
            r"^(?: ?님)?(?:에게|에 의해)(?:[\s,.!]|$)",
        ),
        role(
            "using",
            &["with"],
            r"^(?:을\(를\)|를\(을\)|을|를) (?:사용|이용)",
        ),
        role(
            "of",
            &["from", "in", "among", "between"],
            r"^[^.,:()\n]{0,12}?중(?:에서|에|의)?(?:\s|$)",
        ),
    ]
});

static SUBJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ ?(?:님)?(?:이\(가\)|가\(이\)|\(이\)가|이|가)(?:\s|$)")
        .expect("subject pattern compiles")
});

/// The preposition in front of a value: the last of the few words there.
fn preposition(before: &str) -> Option<&'static str> {
    const WORDS: [&str; 18] = [
        "from", "by", "of", "in", "on", "at", "to", "for", "with", "using", "holding", "into",
        "within", "inside", "through", "against", "among", "between",
    ];
    let words = before.rsplit(char::is_whitespace);
    let mut words = words
        .map(|word| word.trim_matches(|c: char| !c.is_alphabetic()))
        .filter(|word| !word.is_empty())
        .take(3);
    words.find_map(|word| {
        WORDS
            .into_iter()
            .find(|known| known.eq_ignore_ascii_case(word))
    })
}

/// The prepositions of the values of `slots` by their places. In `from %s, %s
/// and %s` and in `by %s's %s` the first has it for all.
fn prepositions(slots: &[Slot<'_>]) -> Vec<Option<&'static str>> {
    let mut given = vec![None; slots.len()];
    let mut last = None;
    for slot in slots {
        let mut words = slot.before.split(|c: char| !c.is_alphabetic());
        let is_listed = slot.before.starts_with(['\'', '’'])
            || words.all(|word| matches!(word, "" | "and" | "or"));
        if !is_listed || slot.before.is_empty() {
            last = preposition(&slot.before);
        }
        if let Some(given) = given.get_mut(slot.place) {
            *given = last;
        }
    }
    given
}

/// The words of `translated` that say of one value what `source` says of
/// another, as far as rules can tell.
pub(super) fn turned_round(source: &str, translated: &str) -> Option<String> {
    let (sources, said) = (slots(source), slots(translated));
    if sources.len() < 2 || sources.len() != said.len() {
        return None;
    }
    let given = prepositions(&sources);
    said.iter().enumerate().find_map(|(at, slot)| {
        let own = *given.get(slot.place)?;
        // `The %s of %s` is `%2$s의 %1$s`.
        let next = said.get(at + 1).map(|next| next.place);
        let owner = sources.iter().find(|source| Some(source.place) == next);
        let is_owned = next == Some(slot.place + 1)
            && owner.is_some_and(|owner| matches!(owner.before.trim(), "of" | "of the"));
        if is_owned && slot.after.starts_with("의 ") {
            return Some(format!("{}의", slot.literal));
        }
        ROLES.iter().find_map(|role| {
            let behind = role.behind.find(&slot.after)?;
            let is_its_own = own.is_some_and(|own| own == role.word || role.like.contains(&own));
            // The one it belongs to, unless that has its own word or, in the
            // active voice, is the one who does it.
            let theirs = said
                .iter()
                .find(|slot| given.get(slot.place) == Some(&Some(role.word)))?;
            let is_told = role.behind.is_match(&theirs.after)
                || role.word == "by" && SUBJECT_RE.is_match(&theirs.after);
            (!is_its_own && !is_told)
                .then(|| format!("{}{}", slot.literal, behind.as_str().trim_end()))
        })
    })
}
