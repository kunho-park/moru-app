//! Markdown guide pages: GuideME guides (AE2 and its addons, `.md`) and
//! Oracle Index books (Oritech, `.mdx`, with `_meta.json` folder titles).
//!
//! A translation is a copy of the page in the guide's language folder.
//! Only prose and titles change; tags, link targets, code, ids and the rest
//! of the front matter are copied byte for byte. Inline markup reaches the
//! model as tags the placeholder pass protects, and is turned back into
//! Markdown on the way out.

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::fmt::Write;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::Picks;
use crate::parsers::Entries;
use crate::parsers::json::{self, Object};
use crate::placeholder;

/// Pages outside any language folder are in the guide's default language.
const DEFAULT_LOCALE: &str = "en_us";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guide {
    /// GuideME: `assets/<ns>/ae2guide/…` or `assets/<ns>/guides/<ns>/<id>/…`,
    /// with translations under `_<locale>/`.
    Known,
    /// GuideME too, in a folder a mod has given a name of its own:
    /// `assets/modern_industrialization/mi_guidebook/…`. Other Markdown can
    /// lie at such a place, so a page also has to begin like one.
    Named,
    /// `assets/oracle_index/books/<book>/…`, with translations under
    /// `translated/<locale>/`, or `.translated/` for books without
    /// `content/` and `docs/`.
    Oracle,
}

/// Where a page sits in its guide.
struct Page<'a> {
    guide: Guide,
    /// From `assets` through the guide's root folder.
    root: Range<usize>,
    locale: Option<&'a str>,
    /// The page below the root and any language folder.
    rel: &'a str,
}

fn locate(path: &str) -> Option<Page<'_>> {
    let mut segments = Vec::new();
    let mut start = 0;
    for part in path.split('/') {
        segments.push((start, part));
        start += part.len() + 1;
    }
    let is = |index: usize, name: &str| {
        segments
            .get(index)
            .is_some_and(|(_, part)| part.eq_ignore_ascii_case(name))
    };
    for at in 0..segments.len() {
        if !is(at, "assets") {
            continue;
        }
        let (guide, root_end) = if is(at + 2, "ae2guide") {
            (Guide::Known, at + 2)
        } else if is(at + 2, "guides") {
            (Guide::Known, at + 4)
        } else if is(at + 1, "oracle_index") && is(at + 2, "books") {
            (Guide::Oracle, at + 3)
        } else if is_resource(&path[segments[at].0..]) {
            (Guide::Named, at + 2)
        } else {
            continue;
        };
        if root_end + 1 >= segments.len()
            || segments[at + 1..=root_end]
                .iter()
                .any(|(_, part)| part.is_empty())
        {
            continue;
        }
        let mut first = root_end + 1;
        let mut locale = None;
        let folder = segments[first].1;
        match guide {
            Guide::Known | Guide::Named => {
                if let Some(code) = folder.strip_prefix('_')
                    && first + 1 < segments.len()
                {
                    locale = Some(code);
                    first += 1;
                }
            }
            Guide::Oracle => {
                if (folder.eq_ignore_ascii_case("translated")
                    || folder.eq_ignore_ascii_case(".translated"))
                    && first + 2 < segments.len()
                {
                    locale = Some(segments[first + 1].1);
                    first += 2;
                }
            }
        }
        let rel = &path[segments[first].0..];
        if !is_page(guide, rel) {
            return None;
        }
        let (root_start, _) = segments[at];
        let (last, name) = segments[root_end];
        return Some(Page {
            guide,
            root: root_start..last + name.len(),
            locale,
            rel,
        });
    }
    None
}

/// Whether the game can load it: a `README.md` it cannot.
fn is_resource(path: &str) -> bool {
    path.bytes()
        .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'))
}

fn is_page(guide: Guide, rel: &str) -> bool {
    let lowered = rel.to_ascii_lowercase();
    match guide {
        Guide::Known | Guide::Named => lowered.ends_with(".md"),
        Guide::Oracle => {
            let top = lowered.split('/').next().unwrap_or_default();
            !matches!(top, "assets" | ".assets" | "data")
                && (lowered.ends_with(".mdx") || is_meta(&lowered))
        }
    }
}

fn is_meta(path: &str) -> bool {
    crate::handlers::file_name(path).eq_ignore_ascii_case("_meta.json")
}

/// Whether `path` is a guide page or an Oracle Index folder-title file.
pub(crate) fn accepts(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    (lowered.ends_with(".md") || lowered.contains("oracle_index"))
        && locate(&path.replace('\\', "/")).is_some()
}

/// The page's identity across languages (lowercased, from `assets/`) and
/// the language it is written in.
pub(crate) fn locale_slot(path: &str) -> Option<(String, String)> {
    let path = path.replace('\\', "/");
    let page = locate(&path)?;
    let base = format!("{}/{}", &path[page.root.clone()], page.rel).to_lowercase();
    let locale = page.locale.unwrap_or(DEFAULT_LOCALE).to_lowercase();
    Some((base, locale))
}

/// `path` moved into the guide's folder for `locale`.
pub(crate) fn target_path(path: &str, locale: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let page = locate(&path)?;
    let folder = match page.guide {
        Guide::Known | Guide::Named => format!("_{locale}"),
        Guide::Oracle => {
            let top = page.rel.split('/').next().unwrap_or_default();
            let dir = if top.eq_ignore_ascii_case("content") || top.eq_ignore_ascii_case("docs") {
                "translated"
            } else {
                ".translated"
            };
            format!("{dir}/{locale}")
        }
    };
    Some(format!("{}/{folder}/{}", &path[..page.root.end], page.rel))
}

pub(super) fn extract(path: &str, bytes: &[u8]) -> Result<Entries, String> {
    if is_meta(path) {
        return meta_extract(path, bytes);
    }
    if !has_place(bytes)
        && locate(&path.replace('\\', "/")).is_some_and(|page| page.guide == Guide::Named)
    {
        return Ok(Entries::new());
    }
    let text = utf8(path, bytes)?;
    Ok(slots(text)
        .into_iter()
        .map(|slot| (slot.key, slot.source))
        .collect())
}

pub(super) fn apply(path: &str, original: &[u8], picks: &mut Picks<'_>) -> Result<Vec<u8>, String> {
    if is_meta(path) {
        return meta_apply(path, original, picks);
    }
    let text = utf8(path, original)?;
    let mut out = String::with_capacity(text.len() + text.len() / 2);
    let mut last = 0;
    for slot in slots(text) {
        // Untouched prose keeps its original line breaks.
        let Some(value) = picks.take(&slot.key, &slot.source) else {
            continue;
        };
        out.push_str(&text[last..slot.range.start]);
        out.push_str(&slot.render(value));
        last = slot.range.end;
    }
    out.push_str(&text[last..]);
    Ok(out.into_bytes())
}

/// Whether a page says at its top where in the guide it is, as those of
/// GuideME do.
fn has_place(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut lines = bytes
        .split(|&byte| byte == b'\n')
        .map(<[u8]>::trim_ascii_end);
    lines.next() == Some(b"---")
        && lines
            .take_while(|&line| line != b"---")
            .any(|line| line == b"navigation:")
}

fn utf8<'a>(path: &str, bytes: &'a [u8]) -> Result<&'a str, String> {
    std::str::from_utf8(bytes).map_err(|error| format!("{path}: {error}"))
}

// ---- `_meta.json`: file or folder name → title, or {"name": title, …}

fn meta_load(path: &str, bytes: &[u8]) -> Result<Object, String> {
    let text = utf8(path, bytes)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    serde_json::from_str(text).map_err(|error| format!("{path}: {error}"))
}

fn meta_extract(path: &str, bytes: &[u8]) -> Result<Entries, String> {
    let mut entries = Entries::new();
    for (key, value) in meta_load(path, bytes)? {
        match value {
            Value::String(title) if readable(&title) => {
                entries.insert(key, title);
            }
            Value::Object(folder) => {
                if let Some(Value::String(title)) = folder.get("name")
                    && readable(title)
                {
                    entries.insert(format!("{key}/name"), title.clone());
                }
            }
            _ => {}
        }
    }
    Ok(entries)
}

fn meta_apply(path: &str, bytes: &[u8], picks: &mut Picks<'_>) -> Result<Vec<u8>, String> {
    let mut document = meta_load(path, bytes)?;
    for (key, value) in document.iter_mut() {
        match value {
            Value::String(title) => {
                if let Some(text) = picks.take(key, title) {
                    text.clone_into(title);
                }
            }
            Value::Object(folder) => {
                if let Some(Value::String(title)) = folder.get_mut("name")
                    && let Some(text) = picks.take(&format!("{key}/name"), title)
                {
                    text.clone_into(title);
                }
            }
            _ => {}
        }
    }
    let mut out = json::to_pretty(&Value::Object(document), 2);
    out.push('\n');
    Ok(out.into_bytes())
}

// ---- Pages

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Title,
    Heading,
    Text,
    Cell,
}

/// How a front matter title was quoted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Plain,
    Single,
    Double,
}

struct Slot {
    key: String,
    /// The bytes a translation replaces.
    range: Range<usize>,
    source: String,
    kind: Kind,
    style: Style,
}

impl Slot {
    fn render(&self, translated: &str) -> String {
        match self.kind {
            Kind::Title => yaml_scalar(translated, self.style),
            Kind::Cell => restore_inline(translated, true),
            Kind::Heading | Kind::Text => restore_inline(translated, false),
        }
    }
}

#[derive(Default)]
struct Slots {
    found: Vec<Slot>,
    headings: usize,
    texts: usize,
    cells: usize,
}

impl Slots {
    fn title(&mut self, key: &str, range: Range<usize>, raw: &str) {
        let Some((source, style)) = yaml_value(raw) else {
            return;
        };
        if readable(&source) {
            self.found.push(Slot {
                key: key.to_owned(),
                range,
                source,
                kind: Kind::Title,
                style,
            });
        }
    }

    fn body(&mut self, kind: Kind, range: Range<usize>, markdown: &str) {
        let source = protect_inline(markdown, 0);
        if !readable(&source) {
            return;
        }
        let (count, name) = match kind {
            Kind::Heading => (&mut self.headings, "heading"),
            Kind::Cell => (&mut self.cells, "cell"),
            Kind::Text | Kind::Title => (&mut self.texts, "text"),
        };
        *count += 1;
        self.found.push(Slot {
            key: format!("{name}.{count}"),
            range,
            source,
            kind,
            style: Style::Plain,
        });
    }

    fn row(&mut self, text: &str, line: Range<usize>) {
        let row = &text[line.clone()];
        let bytes = row.as_bytes();
        let mut bounds = vec![0];
        let mut code = false;
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 1,
                b'`' => code = !code,
                b'|' if !code => {
                    bounds.push(at);
                    bounds.push(at + 1);
                }
                _ => {}
            }
            at += 1;
        }
        bounds.push(bytes.len());
        for &[from, to] in bounds.as_chunks::<2>().0 {
            let raw = &row[from..to];
            let lead = raw.len() - raw.trim_start().len();
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let start = line.start + from + lead;
                self.body(Kind::Cell, start..start + trimmed.len(), trimmed);
            }
        }
    }
}

fn readable(text: &str) -> bool {
    placeholder::visible_text(text)
        .chars()
        .any(char::is_alphabetic)
}

static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ {0,3}#{1,6}(?:[ \t]+(.*?))??(?:[ \t]+#+)?[ \t]*$").expect("heading pattern")
});
static LIST_ITEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*(?:[-*+]|\d{1,9}[.)])(?:[ \t]+|$)").expect("list item pattern")
});
static QUOTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[ \t]{0,3}>[ \t]?)+").expect("quote pattern"));
static ALERT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[![A-Za-z]+\][ \t]*$").expect("alert pattern"));
static BREAK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ {0,3}(?:(?:-[ \t]*){3,}|(?:\*[ \t]*){3,}|(?:_[ \t]*){3,}|=+[ \t]*)$")
        .expect("thematic break pattern")
});
static DELIMITER_ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*\|?[ \t]*:?-+:?[ \t]*(?:\|[ \t]*:?-+:?[ \t]*)*\|?[ \t]*$")
        .expect("table delimiter pattern")
});
static YAML_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*([A-Za-z0-9_.-]+)[ \t]*:(?:[ \t]+(.*?))?[ \t]*$")
        .expect("front matter pattern")
});

/// Line contents, without their terminators.
fn lines(text: &str, from: usize) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = from;
    while start < text.len() {
        let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
        let content = if text[start..end].ends_with('\r') {
            end - 1
        } else {
            end
        };
        lines.push(start..content);
        start = end + 1;
    }
    lines
}

fn slots(text: &str) -> Vec<Slot> {
    let mut slots = Slots::default();
    let start = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let lines = lines(text, start);
    let mut at = front_matter(text, &lines, &mut slots);
    while at < lines.len() {
        let line = lines[at].clone();
        let content = &text[line.clone()];
        let trimmed = content.trim_start();
        if trimmed.is_empty() {
            at += 1;
            continue;
        }
        if let Some(fence) = fence(trimmed) {
            at += 1;
            while at < lines.len() && !closes_fence(fence, text[lines[at].clone()].trim_start()) {
                at += 1;
            }
            at += 1;
            continue;
        }
        if let Some(end) = markup_end(text, line.clone()) {
            at = line_after(&lines, at, end);
            continue;
        }
        if BREAK.is_match(content) {
            at += 1;
            continue;
        }
        if table_at(text, &lines, at) {
            slots.row(text, line);
            at += 2;
            while let Some(row) = lines.get(at)
                && text[row.clone()].contains('|')
                && !text[row.clone()].trim().is_empty()
            {
                slots.row(text, row.clone());
                at += 1;
            }
            continue;
        }
        if let Some(caps) = HEADING.captures(content) {
            if let Some(title) = caps.get(1) {
                let range = line.start + title.start()..line.start + title.end();
                slots.body(Kind::Heading, range, title.as_str());
            }
            at += 1;
            continue;
        }
        let (prefix, quoted) = if let Some(item) = LIST_ITEM.find(content) {
            (item.end(), false)
        } else if let Some(quote) = QUOTE.find(content) {
            (quote.end(), true)
        } else {
            (content.len() - trimmed.len(), false)
        };
        // A GitHub alert marker, or a list marker with its text on the next line.
        if (quoted && ALERT.is_match(&content[prefix..])) || content[prefix..].trim().is_empty() {
            at += 1;
            continue;
        }
        let start = line.start + prefix;
        let mut pieces = vec![content[prefix..].trim()];
        let mut end = line.end;
        at += 1;
        while let Some(next) = lines.get(at) {
            let content = &text[next.clone()];
            let trimmed = content.trim_start();
            if trimmed.is_empty()
                || fence(trimmed).is_some()
                || BREAK.is_match(content)
                || HEADING.is_match(content)
                || LIST_ITEM.is_match(content)
                || markup_end(text, next.clone()).is_some()
                || table_at(text, &lines, at)
            {
                break;
            }
            let piece = match QUOTE.find(content) {
                Some(quote) if quoted && !ALERT.is_match(&content[quote.end()..]) => {
                    &content[quote.end()..]
                }
                Some(_) => break,
                None if quoted => break,
                None => content,
            };
            pieces.push(piece.trim());
            end = next.end;
            at += 1;
        }
        let end = start + text[start..end].trim_end().len();
        slots.body(Kind::Text, start..end, &pieces.join(" "));
    }
    slots.found
}

/// Reads the `---` block a page may open with and returns the first body
/// line. Only titles are text; ids, categories and the rest are data.
fn front_matter(text: &str, lines: &[Range<usize>], slots: &mut Slots) -> usize {
    let Some(first) = lines.first() else {
        return 0;
    };
    if text[first.clone()].trim_end() != "---" {
        return 0;
    }
    let Some(close) = lines
        .iter()
        .skip(1)
        .position(|line| matches!(text[line.clone()].trim_end(), "---" | "..."))
        .map(|at| at + 1)
    else {
        return 0;
    };
    let mut navigation = false;
    for line in &lines[1..close] {
        let content = &text[line.clone()];
        let Some(caps) = YAML_PAIR.captures(content) else {
            continue;
        };
        let key = &caps[1];
        let value = caps.get(2);
        let nested = content.starts_with([' ', '\t']);
        if !nested {
            // GuideME keeps its title under `navigation:`; Oracle Index at the top.
            navigation = key == "navigation" && value.is_none();
        }
        let name = match (nested, navigation, key) {
            (false, _, "title") => "title",
            (true, true, "title") => "navigation.title",
            _ => continue,
        };
        if let Some(value) = value {
            let range = line.start + value.start()..line.start + value.end();
            slots.title(name, range, value.as_str());
        }
    }
    close + 1
}

/// The unquoted text of a one-line YAML scalar, and how it was quoted.
fn yaml_value(raw: &str) -> Option<(String, Style)> {
    if raw.is_empty() || raw.starts_with(['|', '>']) {
        return None;
    }
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let mut text = String::new();
        let mut chars = raw[1..raw.len() - 1].chars();
        while let Some(c) = chars.next() {
            match (c, chars.clone().next()) {
                ('\\', Some(next @ ('"' | '\\'))) => {
                    text.push(next);
                    chars.next();
                }
                _ => text.push(c),
            }
        }
        return Some((text, Style::Double));
    }
    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        return Some((raw[1..raw.len() - 1].replace("''", "'"), Style::Single));
    }
    Some((raw.to_owned(), Style::Plain))
}

/// Oracle Index reads front matter with commonmark, which unquotes only
/// `\"` and `\\`; GuideME uses full YAML. Both read these the same way.
fn yaml_scalar(text: &str, style: Style) -> String {
    let text = text.replace(['\r', '\n'], " ");
    let text = text.trim();
    let plain = !text.is_empty()
        && !text.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`',
        ])
        && !text.contains(": ")
        && !text.contains(" #")
        && !text.ends_with(':');
    match style {
        Style::Plain if plain => text.to_owned(),
        Style::Single => format!("'{}'", text.replace('\'', "''")),
        _ => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

fn fence(line: &str) -> Option<(u8, usize)> {
    let mark = *line.as_bytes().first()?;
    if mark != b'`' && mark != b'~' {
        return None;
    }
    let count = line.bytes().take_while(|&b| b == mark).count();
    (count >= 3).then_some((mark, count))
}

fn closes_fence((mark, count): (u8, usize), line: &str) -> bool {
    let run = line.bytes().take_while(|&b| b == mark).count();
    run >= count && line[run..].trim().is_empty()
}

fn table_at(text: &str, lines: &[Range<usize>], at: usize) -> bool {
    text[lines[at].clone()].contains('|')
        && lines.get(at + 1).is_some_and(|next| {
            let row = &text[next.clone()];
            row.contains('|') && DELIMITER_ROW.is_match(row)
        })
}

/// The index of the first line after byte `end`.
fn line_after(lines: &[Range<usize>], at: usize, end: usize) -> usize {
    let mut next = at + 1;
    while lines.get(next).is_some_and(|line| line.start <= end) {
        next += 1;
    }
    next
}

/// When a line holds nothing but tags, `{…}` expressions and comments, the
/// end of the last line they reach: a JSX tag can span lines.
fn markup_end(text: &str, line: Range<usize>) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = line.start;
    let mut end = line.end;
    let mut found = false;
    loop {
        while at < end && matches!(bytes[at], b' ' | b'\t') {
            at += 1;
        }
        if at >= end {
            return found.then_some(end);
        }
        let close = match bytes[at] {
            b'<' => tag_end(text, at)?,
            b'{' => brace_end(text, at)?,
            _ => return None,
        };
        if close > end {
            let next = text[close..].find('\n').map_or(text.len(), |n| close + n);
            end = if text[..next].ends_with('\r') {
                next - 1
            } else {
                next
            };
        }
        at = close;
        found = true;
    }
}

/// The end of the tag or comment opening at `start`, if one does.
fn tag_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if text[start..].starts_with("<!--") {
        return text[start + 4..].find("-->").map(|at| start + 4 + at + 3);
    }
    let next = *bytes.get(start + 1)?;
    if !(next.is_ascii_alphabetic() || next == b'/' || next == b'>') {
        return None;
    }
    let mut depth = 0usize;
    let mut quote = None;
    let mut at = start + 1;
    while at < bytes.len() {
        let c = bytes[at];
        match quote {
            Some(q) => {
                if c == b'\\' && depth > 0 {
                    at += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                b'"' | b'\'' => quote = Some(c),
                b'`' if depth > 0 => quote = Some(c),
                b'{' => depth += 1,
                b'}' => depth = depth.saturating_sub(1),
                b'>' if depth == 0 => return Some(at + 1),
                // `a <b <c>` in prose: the first is not a tag.
                b'<' if depth == 0 => return None,
                _ => {}
            },
        }
        at += 1;
    }
    None
}

/// The end of the `{…}` expression opening at `start`.
fn brace_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut quote = None;
    let mut at = start;
    while at < bytes.len() {
        let c = bytes[at];
        match quote {
            Some(q) => {
                if c == b'\\' {
                    at += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                b'"' | b'\'' | b'`' => quote = Some(c),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(at + 1);
                    }
                }
                _ => {}
            },
        }
        at += 1;
    }
    None
}

// ---- Inline markup

const KEEP_OPEN: &str = "<md-keep raw=\"";
const LINK_OPEN: &str = "<md-link to=\"";
const LINK_CLOSE: &str = "</md-link>";

static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<md-keep raw="([^"]*)"/>|<md-link to="([^"]*)">|</md-link>"#)
        .expect("inline markup pattern")
});
static ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&#(\d{1,7});").expect("entity pattern"));

/// A link in the text of a link is none in Markdown, and more of them than
/// this are no one's text.
const MAX_LINKS: usize = 8;

/// Markdown prose with code, images, tags and expressions as single
/// protected tags, and links as `<md-link>` around their translatable text.
/// `links`: how many links this is the text of.
fn protect_inline(markdown: &str, links: usize) -> String {
    let bytes = markdown.as_bytes();
    let mut out = String::with_capacity(markdown.len());
    let mut plain = 0;
    let mut at = 0;
    while at < bytes.len() {
        let found = match bytes[at] {
            b'\\' => {
                at += 2;
                continue;
            }
            b'`' => {
                let run = markdown[at..].bytes().take_while(|&b| b == b'`').count();
                match code_end(markdown, at, run) {
                    Some(end) => Some((end, keep(&markdown[at..end]))),
                    None => {
                        at += run;
                        continue;
                    }
                }
            }
            b'!' if bytes.get(at + 1) == Some(&b'[') => {
                link_end(markdown, at + 1).map(|(_, end)| (end, keep(&markdown[at..end])))
            }
            b'[' => link_end(markdown, at).map(|(label, end)| {
                if links == MAX_LINKS {
                    return (end, keep(&markdown[at..end]));
                }
                let target = &markdown[label.end + 2..end - 1];
                let text = protect_inline(&markdown[label], links + 1);
                let link = format!("{LINK_OPEN}{}\">{text}{LINK_CLOSE}", escape(target));
                (end, Cow::Owned(link))
            }),
            b'<' => tag_end(markdown, at).map(|end| (end, guarded(&markdown[at..end]))),
            b'{' => brace_end(markdown, at).map(|end| (end, guarded(&markdown[at..end]))),
            _ => None,
        };
        match found {
            Some((end, replacement)) => {
                out.push_str(&markdown[plain..at]);
                out.push_str(&replacement);
                at = end;
                plain = end;
            }
            None => at += 1,
        }
    }
    out.push_str(&markdown[plain.min(markdown.len())..]);
    out
}

/// The end of a code span whose opening run of `run` backticks is at `start`.
fn code_end(text: &str, start: usize, run: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = start + run;
    while at < bytes.len() {
        if bytes[at] == b'`' {
            let close = text[at..].bytes().take_while(|&b| b == b'`').count();
            if close == run {
                return Some(at + close);
            }
            at += close;
        } else {
            at += 1;
        }
    }
    None
}

/// `[label](target)` opening at `start`: the label's range and the end.
fn link_end(text: &str, start: usize) -> Option<(Range<usize>, usize)> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut at = start;
    let label_end = loop {
        match bytes.get(at)? {
            b'\\' => at += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break at;
                }
            }
            _ => {}
        }
        at += 1;
    };
    if bytes.get(label_end + 1) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    at = label_end + 1;
    loop {
        match bytes.get(at)? {
            b'\\' => at += 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((start + 1..label_end, at + 1));
                }
            }
            _ => {}
        }
        at += 1;
    }
}

/// A tag or expression as is when the placeholder pass protects it whole,
/// wrapped otherwise (an attribute such as `width={640}` would split it).
fn guarded(raw: &str) -> Cow<'_, str> {
    let protected = placeholder::protect(raw);
    match protected.placeholders.as_slice() {
        [only] if only.original == raw => Cow::Borrowed(raw),
        _ => keep(raw),
    }
}

fn keep(raw: &str) -> Cow<'static, str> {
    Cow::Owned(format!("{KEEP_OPEN}{}\"/>", escape(raw)))
}

/// Numeric references for every character another placeholder pattern
/// reacts to, so the tag stays one token.
fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if matches!(
            c,
            '&' | '"' | '<' | '>' | '{' | '}' | '%' | '§' | '$' | '\\'
        ) {
            let _ = write!(out, "&#{};", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

fn unescape(text: &str) -> Cow<'_, str> {
    ENTITY.replace_all(text, |caps: &regex::Captures<'_>| {
        caps[1]
            .parse()
            .ok()
            .and_then(char::from_u32)
            .map_or_else(|| caps[0].to_owned(), String::from)
    })
}

/// Translated text back to Markdown on one line. Links whose tags came back
/// out of order lose the link, never the words.
fn restore_inline(text: &str, cell: bool) -> String {
    let mut depth = 0i32;
    let mut ordered = true;
    for caps in MARKUP.captures_iter(text) {
        if caps.get(2).is_some() {
            depth += 1;
            ordered &= depth == 1;
        } else if caps.get(1).is_none() {
            depth -= 1;
            ordered &= depth == 0;
        }
    }
    ordered &= depth == 0;
    let mut out = String::with_capacity(text.len());
    let mut target = None;
    let mut last = 0;
    for caps in MARKUP.captures_iter(text) {
        let whole = caps.get(0).expect("a match has a whole");
        push_prose(&mut out, &text[last..whole.start()], cell);
        if let Some(raw) = caps.get(1) {
            out.push_str(&unescape(raw.as_str()));
        } else if let Some(to) = caps.get(2) {
            if ordered {
                out.push('[');
                target = Some(unescape(to.as_str()).into_owned());
            }
        } else if ordered && let Some(to) = target.take() {
            let _ = write!(out, "]({to})");
        }
        last = whole.end();
    }
    push_prose(&mut out, &text[last..], cell);
    out
}

fn push_prose(out: &mut String, text: &str, cell: bool) {
    for c in text.chars() {
        match c {
            '\r' => {}
            '\n' => out.push(' '),
            '|' if cell && !out.ends_with('\\') => out.push_str("\\|"),
            _ => out.push(c),
        }
    }
}
