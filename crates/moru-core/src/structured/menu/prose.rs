//! Editable spans never include controls. In particular FancyMenu's nested
//! placeholders aren't JSON, and a Markdown URL can have balanced parentheses.

use std::{ops::Range, sync::LazyLock};

use regex::Regex;

use super::Style;
use crate::placeholder::JAVA_CONVERSIONS;

const LITERALS: &str = r#"(?x)
    (?i: (?: [a-z][a-z0-9+.-]*:// | mailto: | www\. ) [^\s<>\[\]{}()"']+ )
  | (?i: \b(?:[a-z0-9][a-z0-9_-]*\.)+[a-z]{2,}(?:[/?:\#][^\s<>\[\]{}()"']*)? )
  | \b[a-z0-9_.-]+:[a-z0-9_./-]+
  | \$\([^)]*\) | \$?\{ | \} | \[ | \]
  | \x60+
  | [§&](?:\#[0-9a-fA-F]{6}|(?i:[0-9a-fk-orx]))
  | \\[nrt\\"'{}\[\]()\x60*_\#+\-.!|>~^]?
  | </?[a-zA-Z][^<>\r\n]*>
  | [\p{Cc}\p{Cf}\p{Zl}\p{Zp}]
"#;

// v2's %placeholders% and v3's $$variables are not Java printf directives.
// Reference: https://docs.fancymenu.net/docs/en-US/placeholders
// Other tokens come from PropertyContainer and TextEditorWindowBody.
const FANCY: &str = r#"(?x)
    %%!serialized_property_newline!%% | %![ns]!%
  | \$prop_(?:line_break|brackets_open|brackets_close)\$
  | \$\$[\p{L}\p{N}_.:-]+
  | %(?:[a-zA-Z_][a-zA-Z0-9_-]*(?::[^%\r\n]*)?)%
  | %\#(?:[0-9a-fA-F]{6}|[A-Za-z]+)?% | %!![a-zA-Z0-9_.:/-]*%
"#;

const MARKDOWN: &str = r"(?x) \^{3} | \|+ | \*+ | _+ | \+{2} | ~+ | ;{2,} | -{3,} | !\[";

static LITERAL_TOKENS: LazyLock<Regex> = LazyLock::new(|| tokens(LITERALS));
static FANCY_TOKENS: LazyLock<Regex> = LazyLock::new(|| tokens(&format!("{FANCY} | {LITERALS}")));
static MARKDOWN_TOKENS: LazyLock<Regex> =
    LazyLock::new(|| tokens(&format!("{MARKDOWN} | {FANCY} | {LITERALS}")));

/// Every style also keeps Java's format specifiers.
fn tokens(syntax: &str) -> Regex {
    Regex::new(&format!(r"{syntax} | %(?:\d+\$)?[{JAVA_CONVERSIONS}%]")).expect("menu text syntax")
}
static LINE_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[ \t]*(?:#{1,3}|[>+*~\-]|[0-9]+[.)])[ \t]+")
        .expect("FancyMenu Markdown line prefix")
});

pub(super) struct Part {
    pub span: Range<usize>,
    /// It is what a link reads as.
    pub link: bool,
}

pub(super) fn parts(text: &str, style: Style) -> impl Iterator<Item = Part> + '_ {
    let trimmed = text.trim();
    let mut start = 0;
    let mut end = text.trim_end().len();
    if let Some(quote) = trimmed.chars().next()
        && matches!(quote, '\'' | '"')
        && trimmed.len() >= 2
        && trimmed.ends_with(quote)
    {
        start = end - trimmed.len() + 1;
        end -= 1;
    }
    let text = &text[..end];
    if start != 0 && verbatim(text[start..].trim()) {
        start = end;
    }
    let mut link = false;
    std::iter::from_fn(move || {
        while start < end {
            let control = next_control(text, start, style);
            let part = text[start..control.as_ref().map_or(end, |range| range.start)].trim();
            let within = link;
            match control.as_ref().map(|range| &text[range.clone()]) {
                Some("[") => link = names_link(text, control.as_ref().map_or(end, |c| c.start)),
                Some(address) if address.starts_with("](") => link = false,
                _ => {}
            }
            start = control.map_or(end, |range| range.end);
            if part.chars().any(char::is_alphabetic) {
                let offset = part.as_ptr().addr() - text.as_ptr().addr();
                return Some(Part {
                    span: offset..offset + part.len(),
                    link: within,
                });
            }
        }
        None
    })
}

/// The controls in `text` taken by itself, whole commands included. Marks a
/// script needs between its letters, and a `~` with no second one to strike
/// through to ("10~20"), read as text.
pub(super) fn controls(text: &str, style: Style) -> impl Iterator<Item = &str> {
    let range = text.matches('~').count() == 1;
    let mut from = 0;
    std::iter::from_fn(move || {
        let found = next_control(text, from, style)?;
        from = found.end;
        Some(&text[found])
    })
    .filter(move |control| {
        !(range && *control == "~")
            && !control.starts_with(['\u{200c}', '\u{200d}', '\u{200e}', '\u{200f}'])
    })
}

fn verbatim(text: &str) -> bool {
    // Displayed (as opposed to action) commands and embedded resource
    // source selectors are not prose, even in direct-text fields.
    text.starts_with("[source:")
        || text
            .strip_prefix('/')
            .is_some_and(|after| after.starts_with(|ch: char| ch.is_ascii_alphabetic()))
}

const SERIALIZED_NEWLINE: &str = "%%!serialized_property_newline!%%";

fn next_control(text: &str, from: usize, style: Style) -> Option<Range<usize>> {
    let before = &text[..from];
    let fancy = !matches!(style, Style::Literal);
    if before.is_empty()
        || before.ends_with(['\r', '\n'])
        || (fancy && (before.ends_with("%n%") || before.ends_with(SERIALIZED_NEWLINE)))
    {
        let tail = &text[from..];
        if verbatim(tail.trim_start()) {
            let end = if fancy {
                [
                    tail.find(['\r', '\n']),
                    tail.find("%n%"),
                    tail.find(SERIALIZED_NEWLINE),
                ]
                .into_iter()
                .flatten()
                .min()
            } else {
                tail.find(['\r', '\n'])
            }
            .unwrap_or(tail.len());
            if end != 0 {
                return Some(from..from + end);
            }
        }
        if matches!(style, Style::Markdown)
            && let Some(prefix) = LINE_PREFIX.find(tail)
        {
            return Some(from..from + prefix.end());
        }
    }
    let tokens = match style {
        Style::Literal => &*LITERAL_TOKENS,
        Style::Fancy => &*FANCY_TOKENS,
        Style::Markdown => &*MARKDOWN_TOKENS,
    };
    let matched = tokens.find_at(text, from)?;
    let start = matched.start();
    let mut end = matched.end();
    match matched.as_str() {
        "{" | "${" => end = balanced(text, end - 1, b'{', b'}', true).unwrap_or(text.len()),
        // The words of a link are text, its address isn't.
        "[" if names_link(text, start) => {}
        "]" if text[end..].starts_with('(') => {
            end = balanced(text, end, b'(', b')', false).unwrap_or(text.len());
        }
        "[" | "![" => {
            let inner = end;
            if let Some(close) = balanced(text, end - 1, b'[', b']', false) {
                if text[close..].starts_with('(') {
                    end = balanced(text, close, b'(', b')', false).unwrap_or(text.len());
                } else if text[inner..close].starts_with('!') {
                    end = close;
                }
            } else {
                end = text.len();
            }
        }
        fence if fence.starts_with('`') => {
            end += text[end..]
                .find(fence)
                .map_or(text.len() - end, |close| close + fence.len());
        }
        link if link.starts_with(|ch: char| ch.is_ascii_alphanumeric())
            && (link.contains('.') || link.contains("://") || link.starts_with("mailto:")) =>
        {
            end = link_end(text, start, style);
        }
        _ => {}
    }
    Some(start..end)
}

/// Whether the bracket at `start` holds the words of a link.
fn names_link(text: &str, start: usize) -> bool {
    balanced(text, start, b'[', b']', false).is_some_and(|close| text[close..].starts_with('('))
}

fn link_end(text: &str, start: usize, style: Style) -> usize {
    let mut parentheses = 0;
    let tail = &text[start..];
    for (offset, ch) in tail.char_indices() {
        match ch {
            '(' => parentheses += 1,
            ')' if parentheses == 0 => return start + offset,
            ')' => parentheses -= 1,
            ch if ch.is_whitespace()
                || matches!(ch, '<' | '>' | '[' | ']' | '{' | '}' | '"' | '\'') =>
            {
                return start + offset;
            }
            '%' if !matches!(style, Style::Literal)
                && (tail[offset..].starts_with("%n%")
                    || tail[offset..].starts_with(SERIALIZED_NEWLINE)) =>
            {
                return start + offset;
            }
            _ => {}
        }
    }
    text.len()
}

fn balanced(text: &str, start: usize, open: u8, close: u8, quoted_braces: bool) -> Option<usize> {
    let mut depth = 0;
    let mut quote = false;
    let mut escaped = false;
    for (offset, byte) in text.as_bytes()[start..].iter().copied().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if quoted_braces && byte == b'"' {
            quote = !quote;
        } else if !quote {
            if byte == open {
                depth += 1;
            } else if byte == close {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset + 1);
                }
            }
        }
    }
    None
}
