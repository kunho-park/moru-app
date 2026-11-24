//! Small text helpers shared by the scanner, parsers and export.

use std::sync::LazyLock;

use regex::Regex;

/// File bytes as text: a UTF-8 byte-order mark dropped, invalid sequences
/// replaced. Mod files come from every editor there is, and one stray byte
/// should not cost a whole lang file.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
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
    fn title_capitalises_words() {
        assert_eq!(title("my cool"), "My Cool");
        assert_eq!(title("JADE addons"), "Jade Addons");
        assert!(is_lower("en_us") && !is_lower("en_US") && !is_lower("__"));
        assert!(is_upper("EN_US") && !is_upper("en_US"));
    }
}
