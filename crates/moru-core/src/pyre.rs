//! Python `re` character classes, reproduced exactly for the `regex` crate.
//!
//! The engine's patterns are Python regular expressions over `str`, and
//! three of Python's classes differ from the `regex` crate's:
//!
//! * `\d` is Unicode `Nd` in both, but the `regex` crate follows a newer
//!   Unicode version (Python 3.13 ships 15.1). The class is spelled out
//!   from [`DIGIT_RANGES`], which also gives every digit its value — Python's
//!   `int()` accepts any `Nd` digit ("tooltip٣" has ordinal 3).
//! * `\s` is `str.isspace()`: Unicode `White_Space` plus the information
//!   separators U+001C..U+001F.
//! * `\w` is `str.isalnum()` or `_`, which is exactly the `L` and `N`
//!   general categories — no combining marks or connector punctuation as in
//!   the `regex` crate's `\w` — limited to code points assigned by
//!   Unicode 15.1.
//!
//! `golden/unicode_classes.json` holds the code points Python matches for
//! each class; the golden check proves these fragments match the same set.

/// Unicode version of the Python the golden files were dumped with.
pub const PYTHON_UNICODE_VERSION: &str = "15.1";

/// Python's `\d` (Unicode 15.1 `Nd`). Every range is a run of whole
/// 0..=9 sequences, so a digit's value is its offset from the range start
/// modulo 10.
pub const DIGIT_RANGES: &[(u32, u32)] = &[
    (0x0030, 0x0039),
    (0x0660, 0x0669),
    (0x06F0, 0x06F9),
    (0x07C0, 0x07C9),
    (0x0966, 0x096F),
    (0x09E6, 0x09EF),
    (0x0A66, 0x0A6F),
    (0x0AE6, 0x0AEF),
    (0x0B66, 0x0B6F),
    (0x0BE6, 0x0BEF),
    (0x0C66, 0x0C6F),
    (0x0CE6, 0x0CEF),
    (0x0D66, 0x0D6F),
    (0x0DE6, 0x0DEF),
    (0x0E50, 0x0E59),
    (0x0ED0, 0x0ED9),
    (0x0F20, 0x0F29),
    (0x1040, 0x1049),
    (0x1090, 0x1099),
    (0x17E0, 0x17E9),
    (0x1810, 0x1819),
    (0x1946, 0x194F),
    (0x19D0, 0x19D9),
    (0x1A80, 0x1A89),
    (0x1A90, 0x1A99),
    (0x1B50, 0x1B59),
    (0x1BB0, 0x1BB9),
    (0x1C40, 0x1C49),
    (0x1C50, 0x1C59),
    (0xA620, 0xA629),
    (0xA8D0, 0xA8D9),
    (0xA900, 0xA909),
    (0xA9D0, 0xA9D9),
    (0xA9F0, 0xA9F9),
    (0xAA50, 0xAA59),
    (0xABF0, 0xABF9),
    (0xFF10, 0xFF19),
    (0x104A0, 0x104A9),
    (0x10D30, 0x10D39),
    (0x11066, 0x1106F),
    (0x110F0, 0x110F9),
    (0x11136, 0x1113F),
    (0x111D0, 0x111D9),
    (0x112F0, 0x112F9),
    (0x11450, 0x11459),
    (0x114D0, 0x114D9),
    (0x11650, 0x11659),
    (0x116C0, 0x116C9),
    (0x11730, 0x11739),
    (0x118E0, 0x118E9),
    (0x11950, 0x11959),
    (0x11C50, 0x11C59),
    (0x11D50, 0x11D59),
    (0x11DA0, 0x11DA9),
    (0x11F50, 0x11F59),
    (0x16A60, 0x16A69),
    (0x16AC0, 0x16AC9),
    (0x16B50, 0x16B59),
    (0x1D7CE, 0x1D7FF),
    (0x1E140, 0x1E149),
    (0x1E2F0, 0x1E2F9),
    (0x1E4F0, 0x1E4F9),
    (0x1E950, 0x1E959),
    (0x1FBF0, 0x1FBF9),
];

/// Python's `\s` as a bracket-class body (no surrounding brackets).
pub const SPACE: &str = r"\s\x1C-\x1F";

/// Python's `\w` as a bracket class.
pub const WORD: &str = r"[[\p{L}\p{N}_]&&\p{Age=V15_1}]";

/// The engine's IGNORECASE colour-code class `[0-9a-fk-or]`. Python and the
/// `regex` crate both fold U+212A KELVIN SIGN onto `k`.
pub const MC_COLOR_CODE: &str = r"(?i:[0-9a-fk-or])";

/// Python's `\d` as a bracket class.
pub fn digit_class() -> String {
    let mut class = String::from("[");
    for &(start, end) in DIGIT_RANGES {
        class.push_str(&format!(r"\x{{{start:X}}}-\x{{{end:X}}}"));
    }
    class.push(']');
    class
}

/// The decimal value of a Python `\d` character, as `int()` reads it.
pub fn digit_value(c: char) -> Option<u8> {
    let code = u32::from(c);
    DIGIT_RANGES
        .iter()
        .find(|&&(start, end)| (start..=end).contains(&code))
        .map(|&(start, _)| ((code - start) % 10) as u8)
}

/// `str.isspace()` — what Python's `str.strip()` removes.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | '\x1C'..='\x1F'
            | ' '
            | '\u{85}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Python's `str.strip()` with no arguments.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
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
    fn strip_removes_python_whitespace_only() {
        assert_eq!(strip("\x1C a \u{3000}"), "a");
        assert_eq!(strip("\u{200B}a"), "\u{200B}a");
    }
}
