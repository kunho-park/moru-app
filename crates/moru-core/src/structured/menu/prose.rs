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

/// What stands within a sentence and doesn't end it.
struct Mark {
    span: Range<usize>,
    kind: Kind,
}

enum Kind {
    /// The bracket before a link's words, and where it leads.
    Link(Range<usize>),
    LinkEnd,
    /// A colour or an emphasis from here on.
    Style,
    StyleEnd,
}

impl Mark {
    fn is_style(&self) -> bool {
        matches!(self.kind, Kind::Style | Kind::StyleEnd)
    }
}

/// What is translated at once. Values, new lines and other controls are
/// between two of them. Links and colours are not, or the words on either
/// side of them would be translated each by itself.
pub(super) struct Part {
    pub span: Range<usize>,
    marks: Vec<Mark>,
    /// It is only what a link reads as.
    pub link: bool,
    /// How many stretches of words it has outside and inside of links. Each
    /// was a part when every mark still ended one.
    pub stretches: usize,
    pub named: usize,
}

impl Part {
    /// The part of `text` as a translator gets it.
    pub fn text<'t>(&self, text: &'t str) -> Cow<'t, str> {
        if self.marks.is_empty() {
            return Cow::Borrowed(&text[self.span.clone()]);
        }
        let mut out = String::with_capacity(self.span.len() * 2);
        let mut at = self.span.start;
        for mark in &self.marks {
            out.push_str(&text[at..mark.span.start]);
            let raw = &text[mark.span.clone()];
            match &mark.kind {
                Kind::Link(target) => out.push_str(&inline::link_open(&text[target.clone()])),
                Kind::LinkEnd => out.push_str(inline::LINK_CLOSE),
                // The placeholder pass knows the game's own codes.
                _ if raw.starts_with(['&', '§']) && !raw.ends_with(['x', 'X']) => {
                    out.push_str(raw);
                }
                _ => out.push_str(&inline::keep(raw)),
            }
            at = mark.span.end;
        }
        out.push_str(&text[at..self.span.end]);
        Cow::Owned(out)
    }

    /// A translation as the menu has it.
    pub fn written<'t>(&self, translation: &'t str) -> Cow<'t, str> {
        if self.marks.is_empty() {
            Cow::Borrowed(translation)
        } else {
            Cow::Owned(inline::restore(translation, String::push_str))
        }
    }
}

pub(super) fn parts(text: &str, style: Style) -> impl Iterator<Item = Part> {
    let mut parts = Vec::new();
    if matches!(style, Style::Whole) {
        part(text, 0..text.len(), Vec::new(), false, &mut parts);
        return parts.into_iter();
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
    let mut marks = Vec::new();
    let mut emphasis = Vec::new();
    let mut at = start;
    // Between the brackets of a link that has more than words in them.
    let mut within = false;
    while start < end {
        let control = next_control(text, at, style).unwrap_or(end..end);
        if let Some(mark) = style_mark(text, control.clone(), &mut emphasis) {
            at = control.end;
            marks.push(mark);
            continue;
        }
        if let Some(link) = link_marks(text, control.start, style) {
            at = link.last().map_or(end, |close| close.span.end);
            marks.extend(link);
            continue;
        }
        stretch(
            text,
            start..control.start,
            std::mem::take(&mut marks),
            within,
            &mut parts,
        );
        emphasis.clear();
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

/// The parts of the text at `span`, which has these marks and no other
/// control.
fn stretch(
    text: &str,
    span: Range<usize>,
    mut marks: Vec<Mark>,
    link: bool,
    parts: &mut Vec<Part>,
) {
    if words(text, &span, &marks).any(|(_, is_named)| !is_named) {
        part(text, span, marks, link, parts);
        return;
    }
    // Links with nothing around them, one beside the other.
    while let Some(open) = marks
        .iter()
        .position(|mark| matches!(mark.kind, Kind::Link(_)))
    {
        let mut inner: Vec<Mark> = marks.drain(..).skip(open).collect();
        let close = inner
            .iter()
            .position(|mark| matches!(mark.kind, Kind::LinkEnd))
            .expect("a link that ends");
        marks = inner.split_off(close + 1);
        let span = inner[0].span.end..inner[close].span.start;
        inner.truncate(close);
        inner.remove(0);
        if words(text, &span, &inner).next().is_some() {
            part(text, span, inner, true, parts);
        }
    }
}

/// The words of the text at `span`, cut at every mark, and whether they are
/// in a link.
fn words<'t>(
    text: &'t str,
    span: &Range<usize>,
    marks: &'t [Mark],
) -> impl Iterator<Item = (Range<usize>, bool)> + 't {
    let (mut at, end) = (span.start, span.end);
    let mut within = false;
    let ends = marks.iter().map(Some).chain([None]);
    ends.filter_map(move |mark| {
        let words = at..mark.map_or(end, |mark| mark.span.start);
        let is_named = within;
        if let Some(mark) = mark {
            at = mark.span.end;
            match mark.kind {
                Kind::Link(_) => within = true,
                Kind::LinkEnd => within = false,
                Kind::Style | Kind::StyleEnd => {}
            }
        }
        text[words.clone()]
            .contains(char::is_alphabetic)
            .then_some((words, is_named))
    })
}

/// The sentence at `span`, without the marks at its ends that are not its own.
fn part(text: &str, span: Range<usize>, mut marks: Vec<Mark>, link: bool, parts: &mut Vec<Part>) {
    let (mut outside, mut inside) = (0, 0);
    let mut only = None;
    for (words, is_named) in words(text, &span, &marks) {
        *(if is_named { &mut inside } else { &mut outside }) += 1;
        only = (outside + inside == 1).then_some(words);
    }
    let (span, range) = match only {
        // Nothing for a mark to come between.
        Some(words) => (trimmed(text, words), 0..0),
        None => own(text, trimmed(text, span), &marks),
    };
    marks.truncate(range.end);
    marks.drain(..range.start);
    parts.push(Part {
        span,
        marks,
        link,
        stretches: if link { 0 } else { outside },
        named: if link { outside } else { inside },
    });
}

/// What of the text at `span` is the sentence, and which of `marks` are in it.
fn own(text: &str, span: Range<usize>, marks: &[Mark]) -> (Range<usize>, Range<usize>) {
    let is_end = |mark: &Mark| matches!(mark.kind, Kind::StyleEnd);
    let is_begin = |mark: &Mark| matches!(mark.kind, Kind::Style);
    // What ends the colour before it and begins the one behind it.
    let own = stripped(text, (span, 0..marks.len()), marks, is_end, is_begin);
    // One colour for all of it is no matter of the sentence. More than one
    // are, with those at its ends: they go where their words go.
    let plain = stripped(text, own.clone(), marks, Mark::is_style, Mark::is_style);
    if marks[plain.1.clone()].iter().any(Mark::is_style) {
        own
    } else {
        plain
    }
}

/// `span`, and which of `marks` are in it, without those at its ends.
fn stripped(
    text: &str,
    (mut span, mut range): (Range<usize>, Range<usize>),
    marks: &[Mark],
    first: impl Fn(&Mark) -> bool,
    last: impl Fn(&Mark) -> bool,
) -> (Range<usize>, Range<usize>) {
    while let Some(mark) = marks[range.clone()].first()
        && mark.span.start == span.start
        && first(mark)
    {
        span = trimmed(text, mark.span.end..span.end);
        range.start += 1;
    }
    while let Some(mark) = marks[range.clone()].last()
        && mark.span.end == span.end
        && last(mark)
    {
        span = trimmed(text, span.start..mark.span.start);
        range.end -= 1;
    }
    (span, range)
}

/// `span` without the space at its ends.
fn trimmed(text: &str, span: Range<usize>) -> Range<usize> {
    let words = &text[span.clone()];
    let start = span.start + words.len() - words.trim_start().len();
    start..start + words.trim().len()
}

/// The colour or emphasis that the control at `span` is. `emphasis` has those
/// that have begun.
fn style_mark<'t>(text: &'t str, span: Range<usize>, emphasis: &mut Vec<&'t str>) -> Option<Mark> {
    let raw = &text[span.clone()];
    let kind = if raw.starts_with(['&', '§']) || raw.starts_with("%#") {
        if matches!(raw, "&r" | "&R" | "§r" | "§R" | "%#%") {
            Kind::StyleEnd
        } else {
            Kind::Style
        }
    } else if !raw.is_empty() && raw.chars().all(|c| matches!(c, '*' | '_' | '~' | '+')) {
        match emphasis.iter().position(|begun| *begun == raw) {
            Some(begun) => {
                emphasis.remove(begun);
                Kind::StyleEnd
            }
            None => {
                emphasis.push(raw);
                Kind::Style
            }
        }
    } else {
        return None;
    };
    Some(Mark { span, kind })
}

/// The marks of the link at `start`, if one is there and nothing but words and
/// their colours is between its brackets.
fn link_marks(text: &str, start: usize, style: Style) -> Option<Vec<Mark>> {
    if !text[start..].starts_with('[') || !names_link(text, start) {
        return None;
    }
    let mut marks = Vec::new();
    let mut emphasis = Vec::new();
    let mut at = start + 1;
    loop {
        let control = next_control(text, at, style)?;
        at = control.end;
        if let Some(mark) = style_mark(text, control.clone(), &mut emphasis) {
            marks.push(mark);
        } else if text[control.clone()].starts_with("](") && text[..at].ends_with(')') {
            let target = control.start + 2..control.end - 1;
            marks.insert(
                0,
                Mark {
                    span: start..start + 1,
                    kind: Kind::Link(target),
                },
            );
            marks.push(Mark {
                span: control,
                kind: Kind::LinkEnd,
            });
            return Some(marks);
        } else {
            return None;
        }
    }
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
