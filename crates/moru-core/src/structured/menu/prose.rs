//! Editable spans never include controls. In particular FancyMenu's nested
//! placeholders aren't JSON, and a Markdown URL can have balanced parentheses.

use std::{borrow::Cow, ops::Range, sync::LazyLock};

use regex::Regex;

use super::Style;
use crate::placeholder::JAVA_CONVERSIONS;
use crate::structured::inline;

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

/// `[words](target)` with nothing else among its words.
pub(super) struct Link {
    span: Range<usize>,
    words: Range<usize>,
    target: Range<usize>,
}

/// What is translated at once: the text between two controls. A link is none
/// of them, or its words and those around it would be translated each by
/// itself.
pub(super) struct Part {
    pub span: Range<usize>,
    links: Vec<Link>,
    /// It is only what a link reads as.
    pub link: bool,
    /// How many stretches of words there are, and how many links with words,
    /// if every link ends a stretch. Such parts were numbered one by one.
    pub stretches: usize,
    pub named: usize,
}

impl Part {
    fn plain(span: Range<usize>, link: bool) -> Self {
        Self {
            span,
            links: Vec::new(),
            link,
            stretches: usize::from(!link),
            named: usize::from(link),
        }
    }

    /// The part of `text` as a translator gets it.
    pub fn text<'t>(&self, text: &'t str) -> Cow<'t, str> {
        if self.links.is_empty() {
            return Cow::Borrowed(&text[self.span.clone()]);
        }
        let mut out = String::with_capacity(self.span.len() * 2);
        let mut at = self.span.start;
        for link in &self.links {
            out.push_str(&text[at..link.span.start]);
            let (words, target) = (&text[link.words.clone()], &text[link.target.clone()]);
            out.push_str(&inline::link(words, target));
            at = link.span.end;
        }
        out.push_str(&text[at..self.span.end]);
        Cow::Owned(out)
    }

    /// A translation as the menu has it.
    pub fn written<'t>(&self, translation: &'t str) -> Cow<'t, str> {
        if self.links.is_empty() {
            Cow::Borrowed(translation)
        } else {
            Cow::Owned(inline::restore(translation, String::push_str))
        }
    }
}

pub(super) fn parts(text: &str, style: Style) -> impl Iterator<Item = Part> {
    if matches!(style, Style::Whole) {
        return vec![Part::plain(0..text.len(), false)].into_iter();
    }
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
    let mut parts = Vec::new();
    let mut links = Vec::new();
    let mut at = start;
    // Between the brackets of a link that has more than words in them.
    let mut within = false;
    while start < end {
        let control = next_control(text, at, style).unwrap_or(end..end);
        if let Some(link) = plain_link(text, control.start, style) {
            at = link.span.end;
            links.push(link);
            continue;
        }
        stretch(
            text,
            start..control.start,
            std::mem::take(&mut links),
            within,
            &mut parts,
        );
        match &text[control.clone()] {
            "[" => within = names_link(text, control.start),
            address if address.starts_with("](") => within = false,
            _ => {}
        }
        start = control.end;
        at = start;
    }
    parts.into_iter()
}

/// The parts of the text at `span`, which has these links and no other
/// control.
fn stretch(
    text: &str,
    span: Range<usize>,
    mut links: Vec<Link>,
    within: bool,
    parts: &mut Vec<Part>,
) {
    let worded = |span: &Range<usize>| text[span.clone()].contains(char::is_alphabetic);
    let from = std::iter::once(span.start).chain(links.iter().map(|link| link.span.end));
    let to = links.iter().map(|link| link.span.start).chain([span.end]);
    let around: Vec<_> = from
        .zip(to)
        .map(|(from, to)| trimmed(text, from..to))
        .filter(worded)
        .collect();
    if around.is_empty() {
        let words = links.iter().map(|link| trimmed(text, link.words.clone()));
        parts.extend(words.filter(worded).map(|words| Part::plain(words, true)));
        return;
    }
    // A link without words is no part of the sentence at its ends.
    let mut span = trimmed(text, span);
    while links
        .first()
        .is_some_and(|link| link.span.start == span.start && !worded(&link.words))
    {
        span = trimmed(text, links.remove(0).span.end..span.end);
    }
    while links
        .last()
        .is_some_and(|link| link.span.end == span.end && !worded(&link.words))
    {
        span = trimmed(
            text,
            span.start..links.pop().map_or(span.end, |link| link.span.start),
        );
    }
    if links.is_empty() {
        parts.push(Part::plain(span, within));
        return;
    }
    parts.push(Part {
        span,
        stretches: around.len(),
        named: links.iter().filter(|link| worded(&link.words)).count(),
        links,
        link: false,
    });
}

/// `span` without the space at its ends.
fn trimmed(text: &str, span: Range<usize>) -> Range<usize> {
    let words = &text[span.clone()];
    let start = span.start + words.len() - words.trim_start().len();
    start..start + words.trim().len()
}

/// The link at `start`, if one is there.
fn plain_link(text: &str, start: usize, style: Style) -> Option<Link> {
    if !text[start..].starts_with('[') {
        return None;
    }
    let close = balanced(text, start, b'[', b']', false)?;
    if !text[close..].starts_with('(') {
        return None;
    }
    let end = balanced(text, close, b'(', b')', false)?;
    let words = start + 1..close - 1;
    let control = next_control(text, words.start, style)?;
    (control.start == words.end).then_some(Link {
        span: start..end,
        words,
        target: close + 1..end - 1,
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
    let fancy = matches!(style, Style::Fancy | Style::Markdown);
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
        Style::Whole | Style::Literal => &*LITERAL_TOKENS,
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
            '%' if matches!(style, Style::Fancy | Style::Markdown)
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
