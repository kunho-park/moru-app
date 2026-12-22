//! Small text helpers shared by the scanner, parsers and export.

use std::sync::LazyLock;

use regex::Regex;
use unicode_segmentation::UnicodeSegmentation;

/// File bytes as text: a UTF-8 byte-order mark dropped, invalid sequences
/// replaced. Mod files come from every editor there is, and one stray byte
/// should not cost a whole lang file.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// Text as the one line a name is: runs of whitespace and controls become a
/// single space, and marks that only hide or reorder what is around them go.
/// Launcher files hold whatever a pack's author typed or pasted.
pub fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\u{61c}'
                | '\u{200b}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        ) {
            continue;
        }
        if !c.is_whitespace() && !c.is_control() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// The longest prefix within `units` UTF-16 units, which Windows and the site
/// count names in, and `bytes` UTF-8 bytes. It never ends inside what a person
/// sees as one character.
pub fn prefix(text: &str, units: usize, bytes: usize) -> &str {
    // No text has more units than bytes.
    if text.len() <= units.min(bytes) {
        return text;
    }
    let (mut end, mut used) = (0, 0);
    for cluster in text.graphemes(true) {
        used += cluster.encode_utf16().count();
        if used > units || end + cluster.len() > bytes {
            break;
        }
        end += cluster.len();
    }
    &text[..end]
}

static DIGIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A\d\z").expect("digit pattern compiles"));

fn is_digit(c: char) -> bool {
    DIGIT_RE.is_match(c.encode_utf8(&mut [0u8; 4]))
}

/// The value of a decimal digit in any script (`٣` is 3).
///
/// Unicode encodes every decimal digit set as a contiguous run from 0 to
/// 9, so the value is the distance from the start of the run, modulo 10.
pub fn digit_value(c: char) -> Option<u32> {
    if let Some(value) = c.to_digit(10) {
        return Some(value);
    }
    if !is_digit(c) {
        return None;
    }
    let code = u32::from(c);
    let mut start = code;
    while let Some(previous) = start.checked_sub(1).and_then(char::from_u32)
        && is_digit(previous)
    {
        start -= 1;
    }
    Some((code - start) % 10)
}

/// The Latin digraphs whose titlecase form (`ǅ`) differs from both their
/// upper (`Ǆ`) and lower (`ǆ`) case: `(upper, title, lower)`.
const DIGRAPHS: [(char, char, char); 4] = [
    ('\u{1C4}', '\u{1C5}', '\u{1C6}'),
    ('\u{1C7}', '\u{1C8}', '\u{1C9}'),
    ('\u{1CA}', '\u{1CB}', '\u{1CC}'),
    ('\u{1F1}', '\u{1F2}', '\u{1F3}'),
];

fn is_cased(c: char) -> bool {
    c.is_lowercase() || c.is_uppercase() || DIGRAPHS.iter().any(|&(_, t, _)| t == c)
}

fn push_titlecase(out: &mut String, c: char) {
    match DIGRAPHS
        .iter()
        .find(|&&(u, t, l)| c == u || c == t || c == l)
    {
        Some(&(_, title, _)) => out.push(title),
        None => out.extend(c.to_uppercase()),
    }
}

/// Each word capitalised, the rest lowercased (`my cool` → `My Cool`).
pub fn title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous_cased = false;
    for c in text.chars() {
        if previous_cased {
            out.extend(c.to_lowercase());
        } else {
            push_titlecase(&mut out, c);
        }
        previous_cased = is_cased(c);
    }
    out
}

/// Has letters, and none of them uppercase.
pub fn is_lower(text: &str) -> bool {
    text.chars().any(is_cased) && !text.chars().any(char::is_uppercase)
}

/// Has letters, and none of them lowercase.
pub fn is_upper(text: &str) -> bool {
    text.chars().any(is_cased) && !text.chars().any(char::is_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digit_values_follow_their_run() {
        assert_eq!(digit_value('7'), Some(7));
        assert_eq!(digit_value('\u{0663}'), Some(3));
        assert_eq!(digit_value('\u{1D7CE}'), Some(0));
        assert_eq!(digit_value('\u{1D7D9}'), Some(1));
        assert_eq!(digit_value('a'), None);
        assert_eq!(digit_value('²'), None);
    }

    #[test]
    fn decode_drops_the_bom_and_replaces_bad_bytes() {
        assert_eq!(decode(b"\xEF\xBB\xBF{}"), "{}");
        assert_eq!(decode(b"a\xFFb"), "a\u{FFFD}b");
    }

    #[test]
    fn one_line_keeps_what_shows_and_nothing_else() {
        for (text, line) in [
            ("The Last War  (Survival)", "The Last War (Survival)"),
            (" 'Remain'\t[Zombie]\r\n v2 ", "'Remain' [Zombie] v2"),
            ("\u{202e}gnp.exe\u{2069}\u{feff}", "gnp.exe"),
            ("\u{200b} \u{200f}\n", ""),
            (
                "मिनी\u{200d}क्राफ्ट 👩\u{200d}🚀",
                "मिनी\u{200d}क्राफ्ट 👩\u{200d}🚀",
            ),
        ] {
            assert_eq!(one_line(text), line);
        }
    }

    #[test]
    fn a_prefix_ends_between_characters_as_people_count_them() {
        assert_eq!(prefix("abc", 3, 3), "abc");
        assert_eq!(prefix("abc", 2, 9), "ab");
        // Two UTF-16 units each, then an emoji joined from two.
        assert_eq!(prefix("𠀀𠀀𠀀", 5, 99), "𠀀𠀀");
        assert_eq!(prefix("a👩\u{200d}🚀b", 5, 99), "a");
        assert_eq!(prefix("a👩\u{200d}🚀b", 6, 99), "a👩\u{200d}🚀");
        // A base letter goes with its marks, written apart or as Hangul jamo.
        assert_eq!(prefix("cafe\u{301}", 4, 99), "caf");
        assert_eq!(prefix("\u{1112}\u{1161}\u{11ab}", 2, 99), "");
        assert_eq!(prefix("가나다", 9, 8), "가나");
    }

    #[test]
    fn title_capitalises_words() {
        assert_eq!(title("my cool"), "My Cool");
        assert_eq!(title("JADE addons"), "Jade Addons");
        assert!(is_lower("en_us") && !is_lower("en_US") && !is_lower("__"));
        assert!(is_upper("EN_US") && !is_upper("en_US"));
    }
}
