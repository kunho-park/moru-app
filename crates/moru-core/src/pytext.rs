//! Python `str` semantics and text-mode file I/O, reproduced exactly.
//!
//! The engine treats paths, lang files and jar names as Python `str`, and
//! several of its decisions hinge on what `str.lower()`, `str.title()`,
//! `str.splitlines()` or `open(..., encoding="utf-8", errors="replace")`
//! return. The `std` equivalents differ in small ways:
//!
//! * Python 3.13 follows Unicode 15.1; `std` and the `regex` crate follow a
//!   newer version. Case mappings and properties are limited to code points
//!   Unicode 15.1 assigned, the way [`crate::pyre`] limits `\w`.
//! * `str.title()` uses the Unicode titlecase mapping (`ǆ` → `ǅ`, `ß` →
//!   `Ss`), which `std` does not expose: [`TITLE_EXCEPTIONS`] lists every
//!   code point whose Python titlecase differs from its uppercase.
//! * Text-mode reads translate `\r\n` and `\r` to `\n` (universal newlines)
//!   on every platform, and text-mode writes turn `\n` into `os.linesep`.
//!
//! `golden/scan.json` `case_maps` and `classes` hold Python's mappings and
//! property sets, and the golden check proves these functions match them.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

/// The property classes behind the predicates below, as `regex` class
/// bodies, limited to Unicode 15.1 by [`unicode_class`].
pub const CLASSES: [(&str, &str); 6] = [
    ("alpha", r"\p{L}"),
    ("cased", r"\p{Cased}"),
    // U+1171E became a spacing mark (not case-ignorable) in Unicode 16.
    ("case_ignorable", r"\p{Case_Ignorable}\x{1171E}"),
    ("lowercase", r"\p{Lowercase}"),
    ("uppercase", r"\p{Uppercase}"),
    ("titlecase", r"\p{Lt}"),
];

/// A bracket class matching `body` within Unicode 15.1.
pub fn unicode_class(body: &str) -> String {
    format!(r"[{body}&&\p{{Age=V15_1}}]")
}

fn class(body: &str) -> Regex {
    Regex::new(&format!(r"\A{}\z", unicode_class(body))).expect("unicode class compiles")
}

static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| class(r"\p{Any}"));
static ALPHA: LazyLock<Regex> = LazyLock::new(|| class(CLASSES[0].1));
static CASED: LazyLock<Regex> = LazyLock::new(|| class(CLASSES[1].1));
static CASE_IGNORABLE: LazyLock<Regex> = LazyLock::new(|| class(CLASSES[2].1));
static LOWERCASE: LazyLock<Regex> = LazyLock::new(|| class(CLASSES[3].1));
static UPPERCASE: LazyLock<Regex> = LazyLock::new(|| class(CLASSES[4].1));
static TITLECASE: LazyLock<Regex> = LazyLock::new(|| class(CLASSES[5].1));

fn has(regex: &Regex, c: char) -> bool {
    let mut buf = [0u8; 4];
    regex.is_match(c.encode_utf8(&mut buf))
}

/// Assigned by Unicode 15.1, the version Python 3.13 ships.
pub fn is_assigned(c: char) -> bool {
    c.is_ascii() || has(&ASSIGNED, c)
}

/// Unicode `Cased` (Python's `CASED_MASK`).
pub fn is_cased(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    has(&CASED, c)
}

/// Unicode `Case_Ignorable` (Python's `CASE_IGNORABLE_MASK`).
pub fn is_case_ignorable(c: char) -> bool {
    if c.is_ascii() {
        return matches!(c, '\'' | '.' | ':' | '^' | '`');
    }
    has(&CASE_IGNORABLE, c)
}

/// Python `Py_UNICODE_ISLOWER` (Unicode `Lowercase`).
pub fn is_lowercase(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_lowercase();
    }
    has(&LOWERCASE, c)
}

/// Python `Py_UNICODE_ISUPPER` (Unicode `Uppercase`).
pub fn is_uppercase(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_uppercase();
    }
    has(&UPPERCASE, c)
}

/// Python `Py_UNICODE_ISTITLE` (general category `Lt`).
pub fn is_titlecase(c: char) -> bool {
    !c.is_ascii() && has(&TITLECASE, c)
}

/// `str.isalpha()` for one character: general category `L`.
pub fn is_alpha(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    has(&ALPHA, c)
}

/// `str.islower()`.
pub fn is_lower_str(text: &str) -> bool {
    let mut cased = false;
    for c in text.chars() {
        if is_uppercase(c) || is_titlecase(c) {
            return false;
        }
        cased |= is_lowercase(c);
    }
    cased
}

/// `str.isupper()`.
pub fn is_upper_str(text: &str) -> bool {
    let mut cased = false;
    for c in text.chars() {
        if is_lowercase(c) || is_titlecase(c) {
            return false;
        }
        cased |= is_uppercase(c);
    }
    cased
}

/// Push `mapped` for `c` unless either side is outside Unicode 15.1, in
/// which case Python leaves the character as it is.
fn push_mapped(out: &mut String, c: char, mapped: impl Iterator<Item = char> + Clone) {
    if is_assigned(c) && mapped.clone().all(is_assigned) {
        out.extend(mapped);
    } else {
        out.push(c);
    }
}

fn push_lower(out: &mut String, c: char) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
    } else {
        push_mapped(out, c, c.to_lowercase());
    }
}

fn push_upper(out: &mut String, c: char) {
    if c.is_ascii() {
        out.push(c.to_ascii_uppercase());
    } else {
        push_mapped(out, c, c.to_uppercase());
    }
}

fn push_title(out: &mut String, c: char) {
    match TITLE_EXCEPTIONS.binary_search_by_key(&c, |&(from, _)| from) {
        Ok(index) => out.push_str(TITLE_EXCEPTIONS[index].1),
        Err(_) => push_upper(out, c),
    }
}

/// CPython `handle_capital_sigma`: `Σ` lowercases to `ς` at a word end.
fn final_sigma(chars: &[char], index: usize) -> char {
    let before = chars[..index]
        .iter()
        .rev()
        .find(|&&c| !is_case_ignorable(c));
    let mut is_final = before.is_some_and(|&c| is_cased(c));
    if is_final {
        let after = chars[index + 1..].iter().find(|&&c| !is_case_ignorable(c));
        is_final = after.is_none_or(|&c| !is_cased(c));
    }
    if is_final { 'ς' } else { 'σ' }
}

fn push_lower_at(out: &mut String, chars: &[char], index: usize) {
    if chars[index] == 'Σ' {
        out.push(final_sigma(chars, index));
    } else {
        push_lower(out, chars[index]);
    }
}

/// `str.lower()`.
pub fn lower(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for index in 0..chars.len() {
        push_lower_at(&mut out, &chars, index);
    }
    out
}

/// `str.upper()`.
pub fn upper(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_uppercase();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        push_upper(&mut out, c);
    }
    out
}

/// `str.title()`: a cased character after another cased one lowercases,
/// every other character titlecases.
pub fn title(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut previous_is_cased = false;
    for (index, &c) in chars.iter().enumerate() {
        if previous_is_cased {
            push_lower_at(&mut out, &chars, index);
        } else {
            push_title(&mut out, c);
        }
        previous_is_cased = is_cased(c);
    }
    out
}

/// `str.splitlines()`: every Unicode line boundary, `\r\n` as one, no
/// trailing empty line.
pub fn splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        let boundary = matches!(
            c,
            '\n' | '\r'
                | '\x0B'
                | '\x0C'
                | '\x1C'
                | '\x1D'
                | '\x1E'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !boundary {
            continue;
        }
        lines.push(&text[start..index]);
        start = index + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|&(_, next)| next == '\n') {
            chars.next();
            start += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `bytes.decode("utf-8", errors="replace")`.
pub fn decode_replace(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `bytes.decode("utf-8-sig", errors="replace")`.
pub fn decode_sig_replace(bytes: &[u8]) -> String {
    decode_replace(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes))
}

/// Text-mode universal newlines: `\r\n` and lone `\r` read as `\n`.
pub fn universal_newlines(text: String) -> String {
    if !text.contains('\r') {
        return text;
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// `open(path, encoding="utf-8", errors="replace").read()`.
pub fn read_text(path: &Path) -> io::Result<String> {
    Ok(universal_newlines(decode_replace(&fs::read(path)?)))
}

/// `open(path, "w", encoding="utf-8").write(text)`: `\n` becomes the
/// platform line separator, as Python's text mode writes it.
pub fn write_text(path: &Path, text: &str) -> io::Result<()> {
    if cfg!(windows) {
        fs::write(path, text.replace('\n', "\r\n"))
    } else {
        fs::write(path, text)
    }
}

/// Code points whose Python titlecase differs from their uppercase,
/// sorted (Unicode 15.1 `SpecialCasing` title column and `Lt` mappings).
const TITLE_EXCEPTIONS: &[(char, &str)] = &[
    ('\u{DF}', "\u{53}\u{73}"),
    ('\u{1C4}', "\u{1C5}"),
    ('\u{1C5}', "\u{1C5}"),
    ('\u{1C6}', "\u{1C5}"),
    ('\u{1C7}', "\u{1C8}"),
    ('\u{1C8}', "\u{1C8}"),
    ('\u{1C9}', "\u{1C8}"),
    ('\u{1CA}', "\u{1CB}"),
    ('\u{1CB}', "\u{1CB}"),
    ('\u{1CC}', "\u{1CB}"),
    ('\u{1F1}', "\u{1F2}"),
    ('\u{1F2}', "\u{1F2}"),
    ('\u{1F3}', "\u{1F2}"),
    ('\u{587}', "\u{535}\u{582}"),
    ('\u{10D0}', "\u{10D0}"),
    ('\u{10D1}', "\u{10D1}"),
    ('\u{10D2}', "\u{10D2}"),
    ('\u{10D3}', "\u{10D3}"),
    ('\u{10D4}', "\u{10D4}"),
    ('\u{10D5}', "\u{10D5}"),
    ('\u{10D6}', "\u{10D6}"),
    ('\u{10D7}', "\u{10D7}"),
    ('\u{10D8}', "\u{10D8}"),
    ('\u{10D9}', "\u{10D9}"),
    ('\u{10DA}', "\u{10DA}"),
    ('\u{10DB}', "\u{10DB}"),
    ('\u{10DC}', "\u{10DC}"),
    ('\u{10DD}', "\u{10DD}"),
    ('\u{10DE}', "\u{10DE}"),
    ('\u{10DF}', "\u{10DF}"),
    ('\u{10E0}', "\u{10E0}"),
    ('\u{10E1}', "\u{10E1}"),
    ('\u{10E2}', "\u{10E2}"),
    ('\u{10E3}', "\u{10E3}"),
    ('\u{10E4}', "\u{10E4}"),
    ('\u{10E5}', "\u{10E5}"),
    ('\u{10E6}', "\u{10E6}"),
    ('\u{10E7}', "\u{10E7}"),
    ('\u{10E8}', "\u{10E8}"),
    ('\u{10E9}', "\u{10E9}"),
    ('\u{10EA}', "\u{10EA}"),
    ('\u{10EB}', "\u{10EB}"),
    ('\u{10EC}', "\u{10EC}"),
    ('\u{10ED}', "\u{10ED}"),
    ('\u{10EE}', "\u{10EE}"),
    ('\u{10EF}', "\u{10EF}"),
    ('\u{10F0}', "\u{10F0}"),
    ('\u{10F1}', "\u{10F1}"),
    ('\u{10F2}', "\u{10F2}"),
    ('\u{10F3}', "\u{10F3}"),
    ('\u{10F4}', "\u{10F4}"),
    ('\u{10F5}', "\u{10F5}"),
    ('\u{10F6}', "\u{10F6}"),
    ('\u{10F7}', "\u{10F7}"),
    ('\u{10F8}', "\u{10F8}"),
    ('\u{10F9}', "\u{10F9}"),
    ('\u{10FA}', "\u{10FA}"),
    ('\u{10FD}', "\u{10FD}"),
    ('\u{10FE}', "\u{10FE}"),
    ('\u{10FF}', "\u{10FF}"),
    ('\u{1F80}', "\u{1F88}"),
    ('\u{1F81}', "\u{1F89}"),
    ('\u{1F82}', "\u{1F8A}"),
    ('\u{1F83}', "\u{1F8B}"),
    ('\u{1F84}', "\u{1F8C}"),
    ('\u{1F85}', "\u{1F8D}"),
    ('\u{1F86}', "\u{1F8E}"),
    ('\u{1F87}', "\u{1F8F}"),
    ('\u{1F88}', "\u{1F88}"),
    ('\u{1F89}', "\u{1F89}"),
    ('\u{1F8A}', "\u{1F8A}"),
    ('\u{1F8B}', "\u{1F8B}"),
    ('\u{1F8C}', "\u{1F8C}"),
    ('\u{1F8D}', "\u{1F8D}"),
    ('\u{1F8E}', "\u{1F8E}"),
    ('\u{1F8F}', "\u{1F8F}"),
    ('\u{1F90}', "\u{1F98}"),
    ('\u{1F91}', "\u{1F99}"),
    ('\u{1F92}', "\u{1F9A}"),
    ('\u{1F93}', "\u{1F9B}"),
    ('\u{1F94}', "\u{1F9C}"),
    ('\u{1F95}', "\u{1F9D}"),
    ('\u{1F96}', "\u{1F9E}"),
    ('\u{1F97}', "\u{1F9F}"),
    ('\u{1F98}', "\u{1F98}"),
    ('\u{1F99}', "\u{1F99}"),
    ('\u{1F9A}', "\u{1F9A}"),
    ('\u{1F9B}', "\u{1F9B}"),
    ('\u{1F9C}', "\u{1F9C}"),
    ('\u{1F9D}', "\u{1F9D}"),
    ('\u{1F9E}', "\u{1F9E}"),
    ('\u{1F9F}', "\u{1F9F}"),
    ('\u{1FA0}', "\u{1FA8}"),
    ('\u{1FA1}', "\u{1FA9}"),
    ('\u{1FA2}', "\u{1FAA}"),
    ('\u{1FA3}', "\u{1FAB}"),
    ('\u{1FA4}', "\u{1FAC}"),
    ('\u{1FA5}', "\u{1FAD}"),
    ('\u{1FA6}', "\u{1FAE}"),
    ('\u{1FA7}', "\u{1FAF}"),
    ('\u{1FA8}', "\u{1FA8}"),
    ('\u{1FA9}', "\u{1FA9}"),
    ('\u{1FAA}', "\u{1FAA}"),
    ('\u{1FAB}', "\u{1FAB}"),
    ('\u{1FAC}', "\u{1FAC}"),
    ('\u{1FAD}', "\u{1FAD}"),
    ('\u{1FAE}', "\u{1FAE}"),
    ('\u{1FAF}', "\u{1FAF}"),
    ('\u{1FB2}', "\u{1FBA}\u{345}"),
    ('\u{1FB3}', "\u{1FBC}"),
    ('\u{1FB4}', "\u{386}\u{345}"),
    ('\u{1FB7}', "\u{391}\u{342}\u{345}"),
    ('\u{1FBC}', "\u{1FBC}"),
    ('\u{1FC2}', "\u{1FCA}\u{345}"),
    ('\u{1FC3}', "\u{1FCC}"),
    ('\u{1FC4}', "\u{389}\u{345}"),
    ('\u{1FC7}', "\u{397}\u{342}\u{345}"),
    ('\u{1FCC}', "\u{1FCC}"),
    ('\u{1FF2}', "\u{1FFA}\u{345}"),
    ('\u{1FF3}', "\u{1FFC}"),
    ('\u{1FF4}', "\u{38F}\u{345}"),
    ('\u{1FF7}', "\u{3A9}\u{342}\u{345}"),
    ('\u{1FFC}', "\u{1FFC}"),
    ('\u{FB00}', "\u{46}\u{66}"),
    ('\u{FB01}', "\u{46}\u{69}"),
    ('\u{FB02}', "\u{46}\u{6C}"),
    ('\u{FB03}', "\u{46}\u{66}\u{69}"),
    ('\u{FB04}', "\u{46}\u{66}\u{6C}"),
    ('\u{FB05}', "\u{53}\u{74}"),
    ('\u{FB06}', "\u{53}\u{74}"),
    ('\u{FB13}', "\u{544}\u{576}"),
    ('\u{FB14}', "\u{544}\u{565}"),
    ('\u{FB15}', "\u{544}\u{56B}"),
    ('\u{FB16}', "\u{54E}\u{576}"),
    ('\u{FB17}', "\u{544}\u{56D}"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_follows_python() {
        assert_eq!(title("testmod"), "Testmod");
        assert_eq!(title("my cool mod"), "My Cool Mod");
        assert_eq!(title("x2y ab'cd"), "X2Y Ab'Cd");
        assert_eq!(title("ǆemal straße"), "ǅemal Straße");
        assert_eq!(title("ﬁx"), "Fix");
        assert_eq!(title("ΑΣ"), "Ας");
    }

    #[test]
    fn lower_handles_final_sigma_and_dotted_i() {
        assert_eq!(lower("ΑΣ ΑΣΑ Σ"), "ας ασα σ");
        assert_eq!(lower("İ"), "i\u{307}");
        assert_eq!(upper("ß"), "SS");
    }

    #[test]
    fn splitlines_matches_python() {
        assert_eq!(
            splitlines("a\r\nb\rc\nd\u{85}e\x0C"),
            ["a", "b", "c", "d", "e"]
        );
        assert_eq!(splitlines("a\n\nb"), ["a", "", "b"]);
        assert!(splitlines("").is_empty());
        assert_eq!(splitlines("\n"), [""]);
    }

    #[test]
    fn case_predicates() {
        assert!(is_lower_str("en_us"));
        assert!(!is_lower_str("en_US"));
        assert!(is_upper_str("EN_US"));
        assert!(!is_upper_str("12_34"));
    }

    #[test]
    fn universal_newlines_translate_cr() {
        assert_eq!(universal_newlines("a\r\nb\rc".to_owned()), "a\nb\nc");
    }
}
