//! What a translation may have left out. None of it is sure enough to ask a
//! translator again; whoever reads the row looks twice.

use std::sync::LazyLock;

use regex::Regex;

use super::letters::KEPT;
use super::names::{Mention, mention, says};
use crate::glossary::{LangPair, TermOrigin, TermRule};
use crate::placeholder::{Piece, pieces, plain};
use crate::script::Script;

fn compiled(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern compiles")
}

/// Words that say no in the languages packs are written in.
static NO: LazyLock<[(&str, Regex); 4]> = LazyLock::new(|| {
    [
        (
            "en",
            compiled(
                r"(?i)\b(?:not|never|cannot|without|neither|nor|none|nothing|nobody|no)\b|n['’]t\b",
            ),
        ),
        (
            "ko",
            compiled(r"않|없|아니|못[하한할합했해 ]|(?:^|\s)안 |말(?:고|아|라)|마세요|금지|불가"),
        ),
        (
            "ja",
            compiled(r"ない|なく|なかっ|なけれ|ません|ずに|禁止|不可|なし"),
        ),
        ("zh", compiled(r"不|没|沒|無|无|别|別|勿|禁止")),
    ]
});

/// Everything that can say as much in a translation: `부족하다` for `not
/// enough`.
static DENIED: LazyLock<[(&str, Regex); 4]> = LazyLock::new(|| {
    [
        (
            "en",
            compiled(
                r"(?i)\b(?:not|never|cannot|without|neither|nor|none|nothing|nobody|no|only|un\w{3,}|im\w{3,}|in\w{3,}|fail\w*|lack\w*|avoid\w*|stop\w*|prevent\w*|except|lost|lose\w*|out of|far from|hardly)\b|n['’]t\b|less\b",
            ),
        ),
        (
            "ko",
            compiled(
                r"않|없|아니|아닌|못|(?:^|\s)안 |말(?:고|아|라|지|자)|마세요|마십|마라|금지|지 마|불|무[가-힣]|미[가-힣]|비[가-힣]|부족|모자|실패|거부|제외|빼|잃|다르|다른|뿐|밖에|막|싫|외에|더는|그만|어렵|힘들|처음|너무",
            ),
        ),
        (
            "ja",
            compiled(
                r"ない|なく|なかっ|なけれ|なし|ません|まい|ず|ぬ|無|不|未|非|禁|るな|だめ|ダメ|駄目|除|以外|足り|しか|違|失|嫌",
            ),
        ),
        (
            "zh",
            compiled(r"不|没|沒|無|无|非|别|別|勿|禁|未|莫|否|除|缺|免|失|难|難|只|仅|僅"),
        ),
    ]
});

/// `a helmet, a chestplate, leggings and boots`.
static LIST: LazyLock<Regex> = LazyLock::new(|| {
    compiled(r"[\w'’-]+(?: [\w'’-]+){0,2}(?:, [\w'’-]+(?: [\w'’-]+){0,2})+,? (?:and|or) [\w'’-]+")
});

/// What stands between the things of a list, by language.
static BETWEEN: LazyLock<[(&str, Regex); 4]> = LazyLock::new(|| {
    [
        ("en", compiled(r"[,;/]|\b(?:and|or)\b")),
        (
            "ko",
            compiled(r"[,;/·]|[가-힣](?:와|과|나|랑|하고|거나|고|며) | 및 | 또는 | 혹은 | 그리고 "),
        ),
        ("ja", compiled(r"[、，,;/・]|と|や|か|および|または")),
        ("zh", compiled(r"[、，,;/]|和|与|與|及|或|跟")),
    ]
});

fn of<'r>(table: &'r [(&str, Regex); 4], locale: &str) -> Option<&'r Regex> {
    let code = locale.split('_').next().unwrap_or(locale);
    table
        .iter()
        .find(|(own, _)| *own == code)
        .map(|(_, regex)| regex)
}

/// Words that no thing of a list has in its name: `with an anvil, you can
/// create and use` lists nothing.
static CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
    compiled(
        r"(?i)\b(?:i|you|he|she|it|we|they|this|that|which|who|is|are|was|were|be|can|could|will|would|may|should|must|has|have|do|does|to|if|when|as|then|so|but|not)\b",
    )
});

/// How many words of `text` stand in a colour, an article alone or a single
/// letter of a rainbow not.
fn coloured(text: &str) -> usize {
    let mut colour = false;
    let words = pieces(text).into_iter().filter(|piece| match piece {
        Piece::Code(code) => {
            colour = !matches!(*code, "&r" | "§r" | "&R" | "§R" | "$()") && !code.starts_with("</");
            false
        }
        Piece::Text(text) => {
            let bare = text.trim().to_lowercase();
            let letters = || text.chars().filter(|c| c.is_alphanumeric());
            colour
                && (letters().count() > 1 || letters().any(|c| !c.is_ascii()))
                && !["an", "the"].contains(&bare.as_str())
        }
        Piece::Value(_) | Piece::Break(_) => false,
    });
    words.count()
}

/// Words of `source` with a capital that a translation in other letters still
/// has, such as somebody's name. What `terms` keep as it is may stay.
fn as_written(pair: &LangPair, source: &str, shown: &str, terms: &[TermRule]) -> Vec<String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| compiled(r"\b[A-Z][a-z]{2,}\b"));
    if Script::of(&pair.target).is_none() || Script::of(&pair.source).is_some() {
        return Vec::new();
    }
    let kept: Vec<&str> = terms
        .iter()
        .filter(|rule| rule.source == rule.target)
        .map(|rule| rule.source.as_str())
        .collect();
    let is_word = |text: &str, word: &str| {
        let mut words = text.split(|c: char| !c.is_alphanumeric());
        words.any(|other| other == word)
    };
    let mut left: Vec<String> = Vec::new();
    for word in NAME.find_iter(shown).map(|word| word.as_str()) {
        let stays = KEPT.contains(&word.to_lowercase().as_str())
            || kept.iter().any(|name| is_word(name, word));
        if !stays && is_word(source, word) && !left.iter().any(|known| known == word) {
            left.push(word.to_owned());
        }
    }
    left
}

/// What of `source` its translation may lack, each in a few words for whoever
/// reads the row. Both are as a file has them; `terms` are the names that
/// `source` mentions.
pub fn left_out(
    pair: &LangPair,
    source: &str,
    translated: &str,
    terms: &[TermRule],
) -> Vec<String> {
    let mut left = Vec::new();
    let (seen, shown) = (plain(source), plain(translated));
    if let Some(no) = of(&NO, &pair.source).and_then(|no| no.find(&seen))
        && of(&DENIED, &pair.target).is_some_and(|denied| !denied.is_match(&shown))
    {
        left.push(format!("\"{}\"", no.as_str().trim()));
    }
    if pair.source.starts_with("en")
        && let Some(between) = of(&BETWEEN, &pair.target)
    {
        let count = |text: &str| BETWEEN[0].1.find_iter(text).count();
        // `a, b, and c` has two marks for one place.
        let places = LIST
            .find_iter(&seen)
            .filter(|list| !CLAUSE.is_match(list.as_str()))
            .map(|list| count(&list.as_str().replace(", and ", ", ").replace(", or ", ", ")))
            .max();
        if let Some(places) = places
            && between.find_iter(&shown).count() < places
        {
            left.push(format!("one of the {} things it lists", places + 1));
        }
    }
    let (had, has) = (coloured(source), coloured(translated));
    if has < had {
        left.push(format!("a coloured word ({had} there, {has} here)"));
    }
    let asks = |text: &str| text.contains(['?', '？']);
    if asks(&seen) && !asks(&shown) && !shown.contains("か。") {
        left.push("that it is a question".to_owned());
    }
    let named = terms.iter().filter(|rule| {
        rule.origin == TermOrigin::Vanilla
            && mention(&pair.source, &seen, rule) == Some(Mention::Likely)
    });
    for rule in named {
        let mut readings = terms.iter().filter(|other| other.source == rule.source);
        if !readings.any(|reading| says(&pair.target, &shown, &reading.target)) {
            left.push(format!("{}, in Minecraft {}", rule.source, rule.target));
        }
    }
    let mut said: Vec<String> = left
        .into_iter()
        .map(|what| format!("maybe left out: {what}"))
        .collect();
    let written = as_written(pair, &seen, &shown, terms);
    if !written.is_empty() {
        said.push(format!("maybe not translated: {}", written.join(", ")));
    }
    said
}
