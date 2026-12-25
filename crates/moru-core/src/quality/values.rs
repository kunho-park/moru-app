//! What a translation has to repeat to the letter: numbers, commands, IDs,
//! addresses and keys.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::{Flaw, FlawKind};
use crate::glossary::LangPair;

static NUMBER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d+(?:[.,]\d+)*").expect("number pattern compiles"));

/// `/home`, `minecraft:stone`, `https://…`, `example.gg`, `@p`, `F3`.
static LITERAL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?x)
        https?://[^\s"'<>)\]，。、]+
        | (?-u:\b)[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.(?:com|net|org|gg|io|dev|me)(?-u:\b)(?:/[^\s"'<>)\]，。、]*)?
        | (?-u:\b)[a-z_][a-z0-9_.-]*:[a-z_][a-z0-9_/.-]*
        | (?:^|[\s"'“‘(\[`>])/[a-z][a-z0-9_:-]+
        | @[aeprs](?-u:\b)
        | (?-u:\b)F(?:1[0-2]|[1-9])(?-u:\b)
        "#,
    )
    .expect("literal pattern compiles")
});

/// Whether `word` is an address, an ID or a command and nothing else.
pub(super) fn is_literal(word: &str) -> bool {
    let bare = word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '/' | '@'));
    LITERAL_RE
        .find(bare)
        .is_some_and(|found| found.as_str() == bare)
}

/// `_Rotates_ it`, `**bold**`: marks that a mod's tooltips and guides colour
/// the words between.
static EMPHASIS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^\w*_])(_|\*{1,2})[^\s*_](?:[^*_\n]*[^\s*_])?(_|\*{1,2})(?:[^\d*_]|$)")
        .expect("emphasis pattern compiles")
});

/// English words for amounts, with the amount where it is exact.
static ENGLISH_AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|(?:thir|four|fif|six|seven|eigh|nine)teen|twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety|hundreds?|thousands?|millions?|billions?|dozens?|decades?|century|centuries|half|halves|halved|quarters?|thirds?|double[ds]?|triple[ds]?|quadruple[ds]?|twice|thrice|once|both|pairs?|couple|single|first|second|fourth|fifth|sixth|seventh|eighth|ninth|tenth|zero|[ivx]{2,})\b",
    )
    .expect("amount pattern compiles")
});

/// How a language says the small numbers, from one up.
fn spoken(locale: &str) -> Option<[&'static str; 12]> {
    Some(match locale.split('_').next()? {
        "ko" => [
            "한 하나 일 첫 단",
            "두 둘 이 쌍",
            "세 셋 삼",
            "네 넷 사",
            "다섯 오",
            "여섯 육",
            "일곱 칠",
            "여덟 팔",
            "아홉 구",
            "열 십",
            "열한 열하나 십일",
            "열두 열둘 십이",
        ],
        "ja" => [
            "一 ひと 単 初",
            "二 ふた 両",
            "三 み",
            "四 よ",
            "五 いつ",
            "六 む",
            "七 なな",
            "八 や",
            "九 ここの",
            "十 とお",
            "十一",
            "十二 ダース",
        ],
        "zh" | "lzh" => [
            "一 单 單 首",
            "二 两 兩 双 雙",
            "三",
            "四",
            "五",
            "六",
            "七",
            "八",
            "九",
            "十",
            "十一",
            "十二",
        ],
        "en" => [
            "one a an single first once",
            "two second twice double both pair",
            "three third triple",
            "four fourth",
            "five fifth",
            "six sixth",
            "seven seventh",
            "eight eighth",
            "nine ninth",
            "ten tenth",
            "eleven",
            "twelve dozen",
        ],
        "de" => [
            "ein erst",
            "zwei zweit beide doppelt",
            "drei dritt",
            "vier",
            "fünf",
            "sechs",
            "sieb",
            "acht",
            "neun",
            "zehn",
            "elf",
            "zwölf",
        ],
        "fr" => [
            "un une premi",
            "deux second double",
            "trois",
            "quatre quatri",
            "cinq",
            "six sixi",
            "sept",
            "huit",
            "neuf neuvi",
            "dix",
            "onze",
            "douze",
        ],
        "es" => [
            "un una prim",
            "dos segund doble",
            "tres tercer",
            "cuatro cuart",
            "cinco quint",
            "seis",
            "siete",
            "ocho",
            "nueve",
            "diez",
            "once",
            "doce",
        ],
        _ => return None,
    })
}

/// Their first three letters are the short ones.
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Whether `text` may name the month that Korean, Japanese and Chinese give
/// a number: `Nov. 2037`, `11월`.
fn names_month(locale: &str, text: &str, month: &str) -> bool {
    match locale.split('_').next().unwrap_or(locale) {
        "en" => {
            let month = month.parse().ok();
            let name = month.and_then(|month: usize| MONTHS.get(month.checked_sub(1)?));
            name.is_some_and(|name| {
                text.split(|c: char| !c.is_alphabetic())
                    .map(str::to_lowercase)
                    .any(|word| {
                        word == *name
                            || word == name[..3]
                            || word == "sept" && name.starts_with(&word)
                    })
            })
        }
        "ko" | "ja" | "zh" | "lzh" => false,
        _ => month.len() < 3,
    }
}

/// A number as a text writes it, and the digits it may stand for.
struct Number<'t> {
    text: &'t str,
    digits: Vec<String>,
    /// It says which month.
    month: bool,
}

/// Digits without separators, so that `1,000`, `1.000` and `1000` are one,
/// and without the zeros that say nothing: `1.0`, `05`.
fn squeezed(number: &str) -> String {
    let fraction = number
        .rsplit_once(['.', ','])
        .is_some_and(|(_, tail)| tail.len() != 3);
    let number = if fraction {
        number.trim_end_matches('0')
    } else {
        number
    };
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    let short = digits.trim_start_matches('0');
    if short.is_empty() { "0" } else { short }.to_owned()
}

fn numbers(text: &str) -> Vec<Number<'_>> {
    NUMBER_RE
        .find_iter(text)
        .map(|found| {
            let digits = squeezed(found.as_str());
            let fraction = found
                .as_str()
                .rsplit_once(['.', ','])
                .map_or(0, |(_, tail)| if tail.len() == 3 { 0 } else { tail.len() });
            let mut readings = vec![digits.clone()];
            // `10k` and `1万` are the same amount.
            let zeros: usize = text[found.end()..]
                .trim_start_matches(' ')
                .chars()
                .map_while(|c| match c {
                    'k' | 'K' | '천' | '千' => Some(3),
                    'M' => Some(6),
                    '백' | '百' => Some(2),
                    '십' | '十' => Some(1),
                    '만' | '万' | '萬' => Some(4),
                    '억' | '亿' | '億' => Some(8),
                    _ => None,
                })
                .sum();
            if zeros > fraction {
                readings.push(format!("{digits}{}", "0".repeat(zeros - fraction)));
            }
            Number {
                text: found.as_str(),
                digits: readings,
                month: text[found.end()..].starts_with(['월', '月']),
            }
        })
        .collect()
}

/// The zero of every script the game is played in, each with its other digits
/// right behind it.
const ZEROS: [char; 19] = [
    '٠', '۰', '߀', '०', '০', '੦', '૦', '୦', '௦', '౦', '೦', '൦', '๐', '໐', '༠', '၀', '០', '᠐', '０',
];

/// Digits of any script as ASCII ones.
fn arabic(text: &str) -> String {
    let ascii = |c: char| {
        let value = |zero: char| {
            (c as u32)
                .checked_sub(zero as u32)
                .filter(|value| *value < 10)
        };
        let value = ZEROS.into_iter().find_map(value);
        value.and_then(|value| char::from_digit(value, 10))
    };
    let shown = text.chars().map(|c| match c.is_ascii() {
        true => c,
        false => ascii(c).unwrap_or(c),
    });
    shown.collect()
}

/// `text` with `25 000` as one number, the way Russian and French write it,
/// where `other` has that number.
fn grouped(text: &str, other: &str) -> String {
    static GROUPS_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b\d{1,3}(?:[ \x{a0}\x{2009}\x{202f}]\d{3})+\b")
            .expect("group pattern compiles")
    });
    let there = numbers(other);
    GROUPS_RE
        .replace_all(text, |found: &Captures<'_>| {
            let whole: String = found[0].chars().filter(char::is_ascii_digit).collect();
            let known = there.iter().any(|number| number.digits.contains(&whole));
            if known { whole } else { found[0].to_owned() }
        })
        .into_owned()
}

pub(super) fn changed(pair: &LangPair, source: &str, translated: &str, flaws: &mut Vec<Flaw>) {
    let mut flaw = |about: &str| {
        flaws.push(Flaw {
            kind: FlawKind::Value,
            about: about.to_owned(),
        });
    };
    let marks = |text: &str| text.chars().filter(|c| matches!(c, '_' | '*')).count();
    if EMPHASIS_RE.is_match(source) && marks(translated) < marks(source) {
        let mark = if source.contains('_') {
            "_…_"
        } else {
            "*…*"
        };
        flaw(&format!("{mark} around the words"));
    }
    let mut literals = Vec::new();
    for found in LITERAL_RE.find_iter(source) {
        let literal = found
            .as_str()
            .trim_start_matches(|c: char| c.is_whitespace() || "\"'“‘([`>".contains(c))
            .trim_end_matches(['.', ':', '-']);
        if !translated.contains(literal) {
            flaw(literal);
        }
        literals.push(literal);
    }
    let without = |text: &str| {
        literals
            .iter()
            .fold(arabic(text), |text, literal| text.replace(literal, " "))
    };
    let (source, translated) = (without(source), without(translated));
    let translated = grouped(&translated, &source);
    let source = grouped(&source, &translated);
    let (had, has) = (numbers(&source), numbers(&translated));
    let all: String = has.iter().map(|number| number.digits[0].as_str()).collect();
    let small = spoken(&pair.target);
    let mut lost = false;
    for number in &had {
        let kept = number
            .digits
            .iter()
            .any(|digits| has.iter().any(|other| other.digits.contains(digits)))
            // `1,2,3` read as one number, or `1.20.1`.
            || number.text.len() > 3 && all.contains(&number.digits[0])
            || number.month && names_month(&pair.target, &translated, &number.digits[0]);
        if kept {
            continue;
        }
        let said = match (number.digits[0].parse::<usize>(), small) {
            (Ok(value @ 1..=12), Some(small)) => small[value - 1]
                .split(' ')
                .any(|word| translated.to_lowercase().contains(word)),
            (Ok(value), _) => value <= 12,
            _ => false,
        };
        if !said {
            flaw(number.text);
            lost = true;
        }
    }
    // One wrong number is both missing and new.
    if lost || worded_amount(&pair.source, &source) {
        return;
    }
    let all: String = had.iter().map(|number| number.digits[0].as_str()).collect();
    for number in &has {
        let given = number
            .digits
            .iter()
            .any(|digits| had.iter().any(|other| other.digits.contains(digits)))
            || number.text.len() > 3 && all.contains(&number.digits[0])
            || number.month && names_month(&pair.source, &source, &number.digits[0])
            || number.digits[0] == "1";
        if !given {
            flaw(number.text);
        }
    }
}

/// Whether `text` says an amount in words, which a translation may well
/// write as a number.
fn worded_amount(locale: &str, text: &str) -> bool {
    match locale.split('_').next().unwrap_or(locale) {
        "en" => ENGLISH_AMOUNT_RE.is_match(text),
        "ko" => text.contains([
            '한', '두', '세', '네', '셋', '넷', '섯', '곱', '덟', '홉', '열', '반', '첫', '백',
            '천', '만', '배',
        ]),
        "ja" | "zh" | "lzh" => text.contains([
            '一', '二', '三', '四', '五', '六', '七', '八', '九', '十', '百', '千', '万', '萬',
            '半', '两', '兩', '双', '雙', '倍',
        ]),
        _ => true,
    }
}
