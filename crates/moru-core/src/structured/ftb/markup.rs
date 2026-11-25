use regex::Regex;
use std::{ops::Range, sync::LazyLock};

// The quest renderer interprets `{some.i18n.key}`, brace directives and
// `&#RRGGBB` as markup rather than prose. Preserve byte spelling and count.
static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{[^{}\r\n]+\}|[&§]#[0-9A-Fa-f]{6}").expect("FTB markup pattern compiles")
});
static FORMATTING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:\s|[&§](?:#[0-9a-fA-F]{6}|(?i:[0-9a-fk-or]))|\\[nrt])*\z")
        .expect("FTB formatting pattern compiles")
});

fn spans(text: &str) -> impl Iterator<Item = Range<usize>> {
    MARKUP.find_iter(text).filter_map(|m| {
        let slashes = text.as_bytes()[..m.start()]
            .iter()
            .rev()
            .take_while(|&&byte| byte == b'\\')
            .count();
        (slashes % 2 == 0).then(|| m.range())
    })
}

pub(super) fn has_prose(text: &str) -> bool {
    let mut offset = 0;
    for range in spans(text) {
        if !FORMATTING.is_match(&text[offset..range.start]) {
            return true;
        }
        offset = range.end;
    }
    !FORMATTING.is_match(&text[offset..])
}

pub(super) fn check(source: &str, translated: &str, key: &str) -> Result<(), String> {
    fn tokens(text: &str) -> impl Iterator<Item = &str> {
        spans(text).map(|range| &text[range])
    }
    if tokens(source).eq(tokens(translated)) {
        return Ok(());
    }
    // Translated word order can move unchanged references around the sentence.
    let mut expected: Vec<_> = tokens(source).collect();
    let mut actual: Vec<_> = tokens(translated).collect();
    expected.sort_unstable();
    actual.sort_unstable();
    if expected == actual {
        Ok(())
    } else {
        Err(format!("FTB Quests markup changed in {key}"))
    }
}
