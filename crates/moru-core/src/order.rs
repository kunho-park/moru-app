//! Values that a Korean sentence has the wrong way round. English has `from`
//! and `by` in front of what they are about, Korean has 에서 and 에게 behind
//! it, and a value without a number is the next of the source.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use crate::glossary::LangPair;
use crate::placeholder::{Piece, has_same_values, pieces, unreadable_format};

/// A value and the words around it, up to the ones next to it.
struct Slot<'t> {
    /// Which of the values the game has for the text, from 0.
    place: usize,
    before: String,
    literal: &'t str,
    after: String,
}

impl Slot<'_> {
    /// Whether the value in front of it belongs to it: `%s of %s`.
    fn is_owner(&self) -> bool {
        matches!(self.before.trim(), "of" | "of the")
    }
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

static ROLES: LazyLock<[Role; 6]> = LazyLock::new(|| {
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
            r"^(?: ?님)?(?:에게|(?:의 [가-힣]{1,8})?에 의해)(?:[\s,.!]|$)",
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
        // `instead of`.
        role(
            "of",
            &["than", "for"],
            r"^(?:을\(를\)|를\(을\)|을|를)? ?대신(?:[\s,.]|$)",
        ),
        role(
            "for",
            &[
                "about", "of", "on", "to", "against", "in", "with", "at", "from", "into",
            ],
            r"^에 대(?:해|한)(?:\s|$)",
        ),
    ]
});

static SUBJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    let particles = r"이\(가\)|가\(이\)|\(이\)가|이/가|이|가|은\(는\)|는\(은\)|은|는|께서";
    Regex::new(&format!(r"^ ?(?:님)?(?:{particles})(?:\s|$)")).expect("subject pattern compiles")
});

/// What can stand before `중` when that means something is being done.
const GOING_ON: [&str; 16] = [
    "표시", "접속", "진행", "로드", "로딩", "처리", "사용", "대기", "실행", "작동", "이동", "연결",
    "재생", "검색", "생성", "하는",
];

/// Whoever stands in front of this did it: `에 의해 죽었습니다`, `에게 저격당했습니다`.
static DOER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?: ?님)?(?:의 [가-힣]{1,8})?(?:에 의해|에게 [^.,!\n]{0,12}당(?:했|하|함|한))")
        .expect("doer pattern compiles")
});

/// Behind a number of things: ` players`, ` block(s)`.
static COUNTED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ [A-Za-z]{2,}(?:[^s\W]s|\(s\))(?:[\s,.!:]|$)").expect("counted pattern compiles")
});

/// Words in front of an amount in the source, and what Korean has in front of
/// it for them.
static AMOUNTS: LazyLock<[[Regex; 2]; 3]> = LazyLock::new(|| {
    let ends = |words| Regex::new(&format!(r"(?i)\b(?:{words})\s*$"));
    [
        ["at least|a min(?:imum)? of", "최소|최소한|적어도"],
        ["at most|up to|a max(?:imum)? of", "최대|최대로"],
        ["exactly", "정확히"],
    ]
    .map(|pair| pair.map(|words| ends(words).expect("amount pattern compiles")))
});

/// Behind a number of different things. Of these Korean may say 최대 where the
/// source has no word.
static KINDS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:개의|가지| ?종)? ?(?:(?:서로 )?다른|종류)").expect("kinds pattern compiles")
});

/// In front of a number that has no word in Korean.
static NUMBER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:only|about|than|showing|page)\s*$").expect("number pattern compiles")
});

impl Role {
    /// The words that give the value at `at` this role.
    fn behind<'t>(&self, said: &'t [Slot<'_>], at: usize) -> Option<&'t str> {
        let after = &said[at].after;
        let found = self.behind.find(after)?;
        let said_so = found.as_str().trim_end();
        // `표시 중` is what is being done, and no part of anything.
        let is_going_on = said_so.strip_suffix('중').is_some_and(|done| {
            let is_last = at + 1 == said.len();
            let rest = after[found.end()..].chars().find(|c| !c.is_whitespace());
            GOING_ON.iter().any(|verb| done.trim_end().ends_with(verb))
                || rest.map_or(is_last, |c| !c.is_alphanumeric() && !"'\"%§[<".contains(c))
        });
        (!is_going_on).then_some(said_so)
    }

    fn is_said_by(&self, preposition: Option<&'static str>) -> bool {
        preposition.is_some_and(|own| own == self.word || self.like.contains(&own))
    }
}

/// The preposition in front of a value: the last of the few words there.
fn preposition(before: &str) -> Option<&'static str> {
    const WORDS: [&str; 20] = [
        "from", "by", "of", "in", "on", "at", "to", "for", "with", "using", "holding", "into",
        "within", "inside", "through", "against", "among", "between", "about", "than",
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

/// Whether the value at `at` has the one it belongs to behind it, `%s의 %s`,
/// where the source has them the other way round: `%s of %s`.
fn is_owned(sources: &[Slot<'_>], said: &[Slot<'_>], at: usize) -> bool {
    let Some(next) = said.get(at + 1) else {
        return false;
    };
    let owner = sources.iter().find(|source| source.place == next.place);
    next.place == said[at].place + 1
        && owner.is_some_and(Slot::is_owner)
        && said[at].after.trim_start().starts_with("의 ")
}

/// The words of an amount in front of the value at `at`, and the value of the
/// source that has them: `최소 %s` is `at least %s`. Where Korean says them of
/// two values, neither tells anything.
fn amount<'t>(sources: &[Slot<'_>], said: &'t [Slot<'_>], at: usize) -> Option<(&'t str, usize)> {
    if KINDS_RE.is_match(&said[at].after) {
        return None;
    }
    AMOUNTS.iter().find_map(|[source, words]| {
        let found = words.find(&said[at].before)?;
        only(said, |slot| words.is_match(&slot.before))?;
        let place = only(sources, |slot| source.is_match(&slot.before))?;
        Some((found.as_str(), sources[place].place))
    })
}

/// Whether the values from `first` to `last` stand together as they do in the
/// source: what is behind `%s의 %s`, `%s~%s` or `%s %s 방향=%s` is about all.
fn is_one_phrase(said: &[Slot<'_>], first: usize, last: usize) -> bool {
    first < last
        && said[first..=last].windows(2).all(|pair| {
            let after = pair[0].after.chars().next();
            let is_free = after.is_none_or(|c| c != '(' && !('가'..='힣').contains(&c));
            pair[1].place == pair[0].place + 1 && (is_free || pair[0].after.starts_with("의 "))
        })
}

/// The words of `translated` that say of one value what `source` says of
/// another, as far as rules can tell.
pub(crate) fn turned_round(source: &str, translated: &str) -> Option<String> {
    let (sources, said) = (slots(source), slots(translated));
    if sources.len() < 2 || sources.len() != said.len() {
        return None;
    }
    let given = prepositions(&sources);
    let given_to = |slot: &Slot<'_>| given.get(slot.place).copied().flatten();
    said.iter().enumerate().find_map(|(at, slot)| {
        if is_owned(&sources, &said, at) {
            return Some(format!("{}의", slot.literal));
        }
        if let Some((words, place)) = amount(&sources, &said, at)
            && place != slot.place
        {
            return Some(format!("{words}{}", slot.literal));
        }
        ROLES.iter().find_map(|role| {
            let behind = role.behind(&said, at)?;
            // The one it belongs to, unless that has its own word or, in the
            // active voice, is the one who does it.
            let theirs = said
                .iter()
                .position(|slot| given_to(slot) == Some(role.word))?;
            let is_told = role.behind(&said, theirs).is_some()
                || role.word == "by"
                    && SUBJECT_RE.is_match(&said[theirs].after)
                    && !DOER_RE.is_match(&slot.after);
            let is_its_own = role.is_said_by(given_to(slot))
                || (0..at).any(|first| {
                    role.is_said_by(given_to(&said[first])) && is_one_phrase(&said, first, at)
                });
            (!is_its_own && !is_told).then(|| format!("{}{behind}", slot.literal))
        })
    })
}

/// `translated` as the game may show it for `source`, if at all. Values that
/// surely stand the wrong way round get the numbers they have in the source,
/// by the words around them or, where the game couldn't fill them in, by their
/// kind. Where nobody can be sure there is no line: another translation or the
/// source itself says it better.
pub fn set_right<'t>(pair: &LangPair, source: &str, translated: &'t str) -> Option<Cow<'t, str>> {
    let is_readable = unreadable_format(source, translated).is_none();
    let is_turned = pair.target == "ko_kr" && turned_round(source, translated).is_some();
    if is_readable && !is_turned {
        return Some(Cow::Borrowed(translated));
    }
    let (sources, said) = (slots(source), slots(translated));
    if sources
        .iter()
        .enumerate()
        .any(|(at, source)| source.place != at)
    {
        return None;
    }
    let is_numbered = said.iter().any(|slot| slot.literal.contains('$'));
    let places = match (is_readable, is_numbered) {
        (true, false) => by_role(&sources, &said)?,
        (true, true) => by_doer(&sources, &said)?,
        (false, false) => by_kind(&sources, &said)?,
        (false, true) => return None,
    };
    let line = numbered(translated, &places);
    let is_right = has_same_values(source, &line)
        && unreadable_format(source, &line).is_none()
        && (pair.target != "ko_kr" || turned_round(source, &line).is_none());
    is_right.then_some(Cow::Owned(line))
}

/// Whoever wrote numbers has thought about the order. But nobody is shot by
/// his victim, so in `%2$s이(가) %1$s에게 저격당했습니다` the two change places.
fn by_doer(sources: &[Slot<'_>], said: &[Slot<'_>]) -> Option<Vec<usize>> {
    let given = prepositions(sources);
    let mut places: Vec<usize> = said.iter().map(|slot| slot.place).collect();
    let doer = said.iter().position(|slot| DOER_RE.is_match(&slot.after))?;
    let victim = said
        .iter()
        .position(|slot| SUBJECT_RE.is_match(&slot.after))?;
    let is_turned =
        places[doer] == 0 && given[0].is_none() && given.get(places[victim]) == Some(&Some("by"));
    places.swap(doer, victim);
    is_turned.then_some(places)
}

fn is_with_owner(said: &[Slot<'_>], but: usize) -> bool {
    let mut others = said.iter().enumerate().filter(|(at, _)| *at != but);
    others.any(|(_, slot)| slot.after.starts_with("의 "))
}

/// Which value each of `said` is, by the words behind it.
fn by_role(sources: &[Slot<'_>], said: &[Slot<'_>]) -> Option<Vec<usize>> {
    let given = prepositions(sources);
    let mut places: Vec<Option<usize>> = vec![None; said.len()];
    for at in 0..said.len() {
        let role = ROLES
            .iter()
            .find_map(|role| Some((role, role.behind(said, at)?)));
        let place = if let Some((_, place)) = amount(sources, said, at) {
            place
        } else if let Some((role, behind)) = role {
            let place = only(&given, |own| *own == Some(role.word))?;
            // `for %s entities` is a number, and one has 개 or 명 behind it.
            let is_one = COUNTED_RE.is_match(&sources[place].after)
                && ["에 대", "에서", "에게", "로부터"]
                    .iter()
                    .any(|word| behind.starts_with(word));
            // `%s의` may be who it is from as well, and `에 대해` nearly anything.
            let is_vague = match role.word {
                "from" => is_with_owner(said, at),
                "for" => {
                    let is_like =
                        |own: &Option<&str>| own.is_some_and(|own| role.like.contains(&own));
                    is_with_owner(said, at) || given.iter().any(is_like)
                }
                _ => false,
            };
            if is_one || is_vague {
                return None;
            }
            place
        } else if at + 1 < said.len() && said[at].after.trim() == "의" {
            // `3 of 10` is no `10의 3`, and `%s of %s` alone may be that.
            let owner = only(sources, Slot::is_owner)?;
            let owned = sources.get(owner.checked_sub(1)?)?;
            let around = [&owned.before, &sources[owner].after];
            let is_number = owned.literal != "%s"
                || sources[owner].literal != "%s"
                || NUMBER_RE.is_match(&owned.before)
                || AMOUNTS
                    .iter()
                    .any(|[words, _]| words.is_match(&owned.before))
                || COUNTED_RE.is_match(&sources[owner].after)
                || !around
                    .iter()
                    .any(|words| words.contains(char::is_alphabetic));
            if is_number || places.contains(&Some(owned.place)) || places[at + 1].is_some() {
                return None;
            }
            places[at + 1] = Some(owned.place);
            owner
        } else {
            continue;
        };
        if places.contains(&Some(place)) || places[at].is_some() {
            return None;
        }
        places[at] = Some(place);
    }
    // One more has the place that is left. Of several nobody knows, unless
    // they stand together as in the source: `%s / %s`.
    let others: Vec<usize> = (0..sources.len())
        .filter(|place| !places.contains(&Some(*place)))
        .collect();
    let unsaid: Vec<usize> = (0..said.len()).filter(|at| places[*at].is_none()).collect();
    let is_joined = others.windows(2).zip(unsaid.windows(2)).all(|(other, at)| {
        other[0] + 1 == other[1]
            && at[0] + 1 == at[1]
            && sources[other[1]].before == said[at[1]].before
            && !sources[other[1]].before.trim().is_empty()
    });
    if !is_joined {
        return None;
    }
    for (at, place) in unsaid.into_iter().zip(others) {
        places[at] = Some(place);
    }
    places.into_iter().collect()
}

/// Which value each of `said` is, when no two are of one kind: a number is no
/// name.
fn by_kind(sources: &[Slot<'_>], said: &[Slot<'_>]) -> Option<Vec<usize>> {
    let places: Option<Vec<usize>> = said
        .iter()
        .map(|slot| only(sources, |source| source.literal == slot.literal))
        .collect();
    let is_each = |places: &Vec<usize>| {
        places.len() == sources.len() && (0..sources.len()).all(|place| places.contains(&place))
    };
    places.filter(is_each)
}

/// The place of the one `of` that `is` it, if there is just one.
fn only<T>(of: &[T], is: impl Fn(&T) -> bool) -> Option<usize> {
    let mut found = of.iter().enumerate().filter(|(_, one)| is(one));
    let place = found.next()?.0;
    found.next().is_none().then_some(place)
}

/// `text` with the numbers of its values, in the order they stand there.
fn numbered(text: &str, places: &[usize]) -> String {
    let mut places = places.iter();
    let mut line = String::with_capacity(text.len() + 2 * places.len());
    for piece in pieces(text) {
        match piece {
            Piece::Value(literal) if literal.starts_with('%') => {
                let place = places.next().expect("a place for every value") + 1;
                let form = literal
                    .split_once('$')
                    .map_or(&literal[1..], |(_, form)| form);
                line.push_str(&format!("%{place}${form}"));
            }
            Piece::Text(text) | Piece::Value(text) | Piece::Break(text) | Piece::Code(text) => {
                line.push_str(text);
            }
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn right<'t>(source: &str, translated: &'t str) -> Option<Cow<'t, str>> {
        set_right(&LangPair::new("en_us", "ko_kr"), source, translated)
    }

    #[test]
    fn values_the_wrong_way_round_get_numbers() {
        for (source, translated, expected) in [
            ("Page %s of %s", "페이지 %s 중 %s", "페이지 %2$s 중 %1$s"),
            (
                "Showing %d of %d",
                "%d개 중 %d개 표시 중",
                "%2$d개 중 %1$d개 표시 중",
            ),
            (
                "Kicked %s from %s!",
                "%s에서 %s님을 추방했습니다!",
                "%2$s에서 %1$s님을 추방했습니다!",
            ),
            (
                "%s was executed by %s using %s",
                "%s이(가) %s을(를) 사용하여 %s에 의해 처형 당했습니다.",
                "%1$s이(가) %3$s을(를) 사용하여 %2$s에 의해 처형 당했습니다.",
            ),
            (
                "Exported %s / %s items from '%s'",
                "'%s'에서 %s / %s개의 아이템을 내보냈습니다.",
                "'%3$s'에서 %1$s / %2$s개의 아이템을 내보냈습니다.",
            ),
            (
                "Found dimensions %s, while exactly %s was expected.",
                "크기가 정확히 %s이어야 하지만, %s(으)로 확인되었습니다.",
                "크기가 정확히 %2$s이어야 하지만, %1$s(으)로 확인되었습니다.",
            ),
            (
                "Mysterious warriors have been spotted %s of %s!",
                "수상한 전사들이 %s의 %s 방향에서 발견되었습니다!",
                "수상한 전사들이 %2$s의 %1$s 방향에서 발견되었습니다!",
            ),
        ] {
            assert_eq!(right(source, translated).as_deref(), Some(expected));
            assert_eq!(right(source, expected).as_deref(), Some(expected));
        }
    }

    #[test]
    fn nobody_is_shot_by_his_victim() {
        let line = right(
            "%1$s was shot by %2$s using %3$s",
            "%2$s이(가) %3$s을(를) 사용한 %1$s에게 저격당했습니다.",
        );
        let expected = "%1$s이(가) %3$s을(를) 사용한 %2$s에게 저격당했습니다.";
        assert_eq!(line.as_deref(), Some(expected));
    }

    #[test]
    fn a_line_is_left_out_where_nobody_can_be_sure() {
        for (source, translated) in [
            // Which of the other two is the number and which the list?
            (
                "There are %s of a max of %s players online: %s",
                "최대 %s명 중 %s명의 플레이어가 온라인 상태입니다: %s",
            ),
            (
                "Removed modifier %s from attribute %s for entity %s",
                "특성 %s에 대한 개체 %s에서 수정자 %s을(를) 제거했습니다.",
            ),
            (
                "Reset %s for %s entities",
                "%s에 대해 %s 개체들의 점수를 초기화했습니다",
            ),
            (
                "%s will now accept work orders from %s",
                "%s에서 %s의 작업 지시를 받습니다.",
            ),
            (
                "Expected at least %s of %s, while %s were found.",
                "%s 블록은 최소 %s개여야 하지만, %s개가 확인되었습니다.",
            ),
            // Numbers, or a name and its owner?
            ("%s of %s", "%s의 %s"),
            ("Page %s of %s", "%s의 %s쪽"),
            // Somebody has thought about the order.
            ("%1$d of %2$d Channels", "%1$d의 %2$d 채널"),
        ] {
            assert_eq!(right(source, translated), None, "{translated}");
        }
    }

    #[test]
    fn values_the_game_cannot_fill_in_get_numbers_by_their_kind() {
        let ago = "Last modified %d days ago by %s";
        let line = right(ago, "%s님이 %d일 전에 수정함");
        assert_eq!(line.as_deref(), Some("%2$s님이 %1$d일 전에 수정함"));
        let japanese = LangPair::new("en_us", "ja_jp");
        let line = set_right(&japanese, ago, "%sが%d日前に変更");
        assert_eq!(line.as_deref(), Some("%2$sが%1$d日前に変更"));
        for (source, translated) in [
            // Two names: which is which?
            (
                "Only %dx %s can be used in %s",
                "%s에서는 %dx %s만 쓸 수 있습니다",
            ),
            // The words say the opposite.
            (ago, "%s일 전 %d에 의해 수정됨"),
            ("Set position %d (%s)", "위치 %d를 (%d)로 설정했습니다."),
            // `%2d` would be left without a number.
            ("%2d of %s", "%s 중 %2d"),
            ("%s of %s (%2d)", "%s 중 %s (%2d)"),
            ("Speed: %s%%", "속도: %s%"),
        ] {
            assert_eq!(right(source, translated), None, "{translated}");
        }
    }

    #[test]
    fn a_right_line_stays_as_it_is() {
        for (source, translated) in [
            ("Page %s of %s", "%2$s쪽 중 %1$s쪽"),
            ("Page %s of %s", "%s / %s쪽"),
            ("Moved from %s to %s", "%s에서 %s(으)로 옮겼습니다"),
            ("%s was slain by %s", "%s이(가) %s에게 살해당했습니다"),
            ("Showing %d of %d", "%d개 표시 중 (전체 %d개)"),
            ("Holds up to %s of %s", "최대 %s개의 %s을(를) 담아요"),
            (
                "Holds %s different items, up to %s of each.",
                "최대 %s 종류의 아이템을 각각 %s개까지 보관합니다.",
            ),
            ("Up to %s within %s blocks", "%2$s블록 안에서 최대 %1$s"),
            (
                "Up to %1$s blocks forward, for 1 of %2$s units",
                "최대 %2$s인 충전량을 1 써서 최대 %1$s블록 앞으로",
            ),
            ("Most common from %s to %s", "%s~%s에서 가장 흔함"),
            (
                "Received an empty result for %s %s direction=%s",
                "%s %s 방향=%s에 대한 빈 결과를 받았습니다",
            ),
            ("Shaft", "축"),
        ] {
            let line = right(source, translated);
            assert!(matches!(line, Some(Cow::Borrowed(_))), "{translated}");
        }
        let japanese = LangPair::new("en_us", "ja_jp");
        let line = set_right(&japanese, "Page %s of %s", "%s ページ中 %s");
        assert_eq!(line.as_deref(), Some("%s ページ中 %s"));
    }
}
