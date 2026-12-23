//! Texts that their files have in several rows: the description of a quest, a
//! tooltip, the lore of an item, a row for each line on the screen. Another
//! language has its words in another order, so such a text is translated,
//! checked and remembered as one and only then cut into its lines again.
//!
//! Every place that reads rows finds the same texts, by the keys and sources
//! of a file alone ([`texts`]). Of a text only its words and their colours
//! move between the lines: what the game fills into a line, and a link in it,
//! belongs to that line.

use std::borrow::Cow;
use std::fmt;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::handlers::{Handler, handler_for};
use crate::placeholder::{self, Piece, ProtectedText, pieces, plain};
use crate::script::Script;

/// Lines a sentence without a full stop at their ends runs on for at most.
const MAX_WRAPPED: usize = 12;
/// More lines than this are a page, whose order matters.
const MAX_LINES: usize = 40;
/// Words a line needs before the next one may just go on with it.
const MIN_WORDS: usize = 3;

/// Words a line does not end with when its sentence does.
const OPEN_ENDS: [&str; 34] = [
    "a", "an", "the", "of", "to", "and", "or", "in", "on", "at", "for", "with", "from", "by", "is",
    "are", "be", "can", "will", "that", "which", "your", "you", "this", "their", "its", "our",
    "my", "his", "her", "into", "as", "if", "but",
];
const SENTENCE_ENDS: [char; 8] = ['.', '!', '?', '…', '。', '！', '？', '"'];

/// The number a key ends with, as `[3]`, `/3`, `.3`, `_3` or `tooltip3`.
static INDEX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.*?)(?:\[|[/._:-])?(\d+)\]?$").expect("index pattern compiles")
});
static SPOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)dialog(?:ue)?s?(?:[./_]|$)|conversation|(?:^|[._])(?:speech|chatter|greetings?|says?)[._]|/\d+$")
        .expect("dialogue pattern compiles")
});
/// One of the styled pieces of a line, a row of its own.
const PIECE: &str = "::jsonseg[";

/// `key` without the number it ends with, and the number.
pub fn numbered(key: &str) -> (&str, Option<u64>) {
    match INDEX_RE.captures(key) {
        Some(found) if !found[1].is_empty() => {
            let field = found.get(1).map_or(key, |field| field.as_str());
            (field, found[2].parse().ok())
        }
        _ => (key, None),
    }
}

/// Whether what is at `key` is said by somebody, one line at a time.
pub fn is_spoken(key: &str) -> bool {
    SPOKEN_RE.is_match(key)
}

/// The texts of more than one line in the file at `path`, each as the places
/// of its lines among `rows` (`key, source`), in reading order. A map's scan
/// has joined its lines already.
pub fn texts<'r>(
    path: &str,
    rows: impl IntoIterator<Item = (&'r str, &'r str)>,
) -> Vec<Vec<usize>> {
    if handler_for(path) == Some(Handler::World) {
        return Vec::new();
    }
    let mut fields: IndexMap<&str, Vec<(u64, usize, &str)>> = IndexMap::new();
    for (at, (key, source)) in rows.into_iter().enumerate() {
        if key.contains(PIECE) {
            continue;
        }
        if let (field, Some(line)) = numbered(key) {
            fields.entry(field).or_default().push((line, at, source));
        }
    }
    let mut texts = Vec::new();
    for (field, mut lines) in fields {
        if lines.len() < 2 || is_spoken(&format!("{field}.0")) {
            continue;
        }
        lines.sort_unstable();
        for lines in lines.chunk_by(|one, next| one.0 + 1 == next.0) {
            if lines.len() < 2 {
                continue;
            }
            let seen: Vec<String> = lines.iter().map(|line| clean(line.2)).collect();
            let mut from = 0;
            for at in 0..lines.len() {
                let on = at + 1 < lines.len()
                    && (is_open(&seen[at], &seen[at + 1]) || is_wrapped(&seen[at..]));
                if on {
                    continue;
                }
                let text = &lines[from..=at];
                if (2..=MAX_LINES).contains(&text.len())
                    && text.iter().all(|line| is_separable(line.2))
                {
                    texts.push(text.iter().map(|line| line.1).collect());
                }
                from = at + 1;
            }
        }
    }
    texts
}

fn clean(text: &str) -> String {
    let seen = plain(text);
    seen.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether nobody would stop at the end of `line`.
fn is_open(line: &str, next: &str) -> bool {
    let (Some(last), Some(first)) = (line.chars().next_back(), next.chars().next()) else {
        return false;
    };
    if SENTENCE_ENDS.contains(&last) || "：:;；」』)）".contains(last) {
        return false;
    }
    let words = line.split(' ').count();
    let word = line.rsplit(' ').next().unwrap_or_default().to_lowercase();
    words > 1 && OPEN_ENDS.contains(&word.as_str())
        || words >= MIN_WORDS && (matches!(last, ',') || first.is_lowercase())
        // Particles that lead on, where there is no case to tell.
        || line.chars().count() >= 8
            && "、，はがをにでとのもへ은는이가을를에의와과고며로的和与與在把".contains(last)
}

/// Whether the first of `lines` is part of a sentence that ends in a later
/// one: lines like it, none of them an item of a list, up to a full stop.
fn is_wrapped(lines: &[String]) -> bool {
    let runs_on = |line: &str| {
        let words: Vec<&str> = line.split(' ').collect();
        let small = |word: &&&str| word.chars().next().is_some_and(char::is_lowercase);
        !line.ends_with(SENTENCE_ENDS)
            && !line.contains([':', '：', '|', '='])
            && !line.starts_with(|c: char| !c.is_alphabetic() && c != '"' && c != '“')
            && words.len() >= MIN_WORDS
            && words.iter().filter(small).count() * 3 >= words.len()
    };
    if !lines.first().is_some_and(|line| runs_on(line)) {
        return false;
    }
    for line in lines.iter().skip(1).take(MAX_WRAPPED) {
        if line.ends_with(SENTENCE_ENDS) {
            return true;
        }
        if !runs_on(line) {
            return false;
        }
    }
    false
}

/// Whether a line can be told apart again after its text was one. One that
/// breaks itself can't, nor one with a word whose letters each have a colour,
/// and of two values in a line nobody could tell which of them moved.
fn is_separable(line: &str) -> bool {
    if line.contains(['\n', '\r']) {
        return false;
    }
    let (mut values, mut letters) = (0, 0);
    let mut coded = false;
    for piece in pieces(line) {
        match piece {
            Piece::Break(_) => return false,
            Piece::Value(value) if !value.contains('$') && value.starts_with('%') => values += 1,
            Piece::Text(text) if coded => {
                letters = match text.trim().chars().count() {
                    0 => letters,
                    1 | 2 => letters + 1,
                    _ => 0,
                };
            }
            _ => {}
        }
        if values > 1 || letters > 2 {
            return false;
        }
        coded = matches!(piece, Piece::Code(code) if is_style(code));
    }
    true
}

/// The lines of a text as one.
pub fn joined<'l>(lines: impl IntoIterator<Item = &'l str>) -> String {
    let mut text = String::new();
    for (at, line) in lines.into_iter().enumerate() {
        if at > 0 {
            text.push('\n');
        }
        text.push_str(line);
    }
    text
}

/// A [`joined`] text as its lines, when it has as many as it should.
pub fn split(text: &str, lines: usize) -> Option<Vec<&str>> {
    let found: Vec<&str> = text.split('\n').collect();
    (found.len() == lines).then_some(found)
}

/// A [`joined`] text of `locale` as it reads without its breaks.
pub fn flowing(locale: &str, text: &str) -> String {
    let spaced = !["ja", "zh", "lzh"]
        .iter()
        .any(|own| locale.starts_with(own));
    text.split('\n')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(if spaced { " " } else { "" })
}

/// Whether `code` is a colour or a style, which goes where its words go.
fn is_style(code: &str) -> bool {
    code.starts_with(['§', '&'])
}

/// `text` without its colours and styles.
pub fn unstyled(text: &str) -> Cow<'_, str> {
    if !text.contains(['§', '&']) {
        return Cow::Borrowed(text);
    }
    let left = pieces(text).into_iter().map(|piece| match piece {
        Piece::Code(code) if is_style(code) => "",
        Piece::Text(text) | Piece::Code(text) | Piece::Value(text) | Piece::Break(text) => text,
    });
    // One of the two signs of `%%` is a piece of its own, so nothing is lost.
    Cow::Owned(left.collect())
}

/// What of `line` the game fills in or links to there.
fn bound(line: &str) -> Vec<String> {
    let mut bound: Vec<String> = pieces(line)
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Value(value) => Some(value),
            Piece::Code(code) if !is_style(code) && code != "%" => Some(code),
            _ => None,
        })
        .map(str::to_owned)
        .collect();
    bound.sort_unstable();
    bound
}

/// The styles that are on somewhere in a line.
#[derive(Clone, Default)]
struct Styles<'t> {
    /// The one every line of the text begins with.
    base: Option<&'t str>,
    on: Vec<&'t str>,
}

impl<'t> Styles<'t> {
    /// Whether `code` ends what is on: a reset, the line's own colour again,
    /// or white, which is what a quest book writes in.
    fn ends(&self, code: &str) -> bool {
        let letter = code.chars().nth(1).map(|c| c.to_ascii_lowercase());
        let whole = code.chars().count() == 2;
        whole && letter == Some('r')
            || match self.base {
                Some(base) => code == base,
                None => whole && letter == Some('f'),
            }
    }

    fn pass(&mut self, code: &'t str) {
        if self.ends(code) {
            self.on.clear();
        } else {
            self.on.push(code);
        }
    }
}

/// What stands around the text in its lines, and what stays in them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Frame {
    lines: Vec<Edges>,
    /// The style every line begins with, its last code.
    base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Edges {
    before: String,
    after: String,
    bound: Vec<String>,
    /// Its letters, for a text that has to be cut anew.
    width: usize,
}

/// A line without the spaces and styles around it.
struct Cut<'t> {
    line: &'t str,
    body: std::ops::Range<usize>,
    before: Vec<&'t str>,
    after: Vec<&'t str>,
}

impl<'t> Cut<'t> {
    fn of(line: &'t str) -> Self {
        let pieces = pieces(line);
        let blank =
            |piece: &Piece<'_>| matches!(piece, Piece::Text(text) if text.trim().is_empty());
        let style = |piece: &Piece<'t>| match piece {
            Piece::Code(code) if is_style(code) => Some(*code),
            _ => None,
        };
        let length = |piece: &Piece<'_>| {
            let (Piece::Text(text) | Piece::Code(text) | Piece::Value(text) | Piece::Break(text)) =
                piece;
            text.len()
        };
        let edge = |piece: &&Piece<'t>| blank(piece) || style(piece).is_some();
        let first = pieces.iter().take_while(edge).count();
        let last = pieces[first..].iter().rev().take_while(edge).count();
        let mut start: usize = pieces[..first].iter().map(length).sum();
        let behind: usize = pieces[pieces.len() - last..].iter().map(length).sum();
        let mut end = line.len() - behind;
        if let Some(Piece::Text(text)) = pieces.get(first) {
            start += text.len() - text.trim_start().len();
        }
        if let Some(Piece::Text(text)) = pieces[..pieces.len() - last].last() {
            end -= text.len() - text.trim_end().len();
        }
        Cut {
            line,
            body: start..end.max(start),
            before: pieces[..first].iter().filter_map(style).collect(),
            after: pieces[pieces.len() - last..]
                .iter()
                .filter_map(style)
                .collect(),
        }
    }
}

/// `codes` when all lines have the same, and any at all.
fn shared<'c, 't>(mut codes: impl Iterator<Item = &'c Vec<&'t str>>) -> Option<&'c Vec<&'t str>> {
    let first = codes.next().filter(|first| !first.is_empty())?;
    codes.all(|other| other == first).then_some(first)
}

impl Frame {
    /// The frame of `lines`, and what is in it.
    fn of<'t>(lines: &[&'t str]) -> (Frame, Vec<&'t str>) {
        let cuts: Vec<Cut<'t>> = lines.iter().map(|line| Cut::of(line)).collect();
        let base = shared(cuts.iter().map(|cut| &cut.before)).and_then(|codes| codes.last());
        let base = base.copied();
        // The end of a line may also end a style within it.
        let closed = |cut: &Cut<'t>| {
            let mut styles = Styles {
                base,
                ..Styles::default()
            };
            for piece in pieces(&cut.line[cut.body.clone()]) {
                if let Piece::Code(code) = piece
                    && is_style(code)
                {
                    styles.pass(code);
                }
            }
            styles.on.is_empty()
        };
        let ends_alike = base.is_some()
            && shared(cuts.iter().map(|cut| &cut.after)).is_some()
            && cuts.iter().all(closed);
        let mut bodies = Vec::with_capacity(lines.len());
        let edges = cuts.iter().map(|cut| {
            let line = cut.line;
            let start = match base {
                Some(_) => cut.body.start,
                None => line.len() - line.trim_start().len(),
            };
            let end = match ends_alike {
                true => cut.body.end,
                false => line.trim_end().len().max(start),
            };
            bodies.push(&line[start..end]);
            Edges {
                before: line[..start].to_owned(),
                after: line[end..].to_owned(),
                bound: bound(line),
                width: plain(line).trim().chars().count(),
            }
        });
        let lines = edges.collect();
        let base = base.map(str::to_owned);
        (Frame { lines, base }, bodies)
    }

    fn styles<'t>(&'t self) -> Styles<'t> {
        Styles {
            base: self.base.as_deref(),
            on: Vec::new(),
        }
    }

    /// `lines`, which are in this frame, without it. `Err` names one that is
    /// not.
    fn bodies<'t>(&self, lines: &[&'t str]) -> Result<Vec<&'t str>, Unlike> {
        let codes = |edge: &str| -> String {
            let codes = pieces(edge).into_iter().filter_map(|piece| match piece {
                Piece::Code(code) => Some(code.to_owned()),
                _ => None,
            });
            codes.collect()
        };
        let mut bodies = Vec::with_capacity(lines.len());
        for (at, (line, edges)) in lines.iter().zip(&self.lines).enumerate() {
            let cut = Cut::of(line);
            if cut.body.is_empty() {
                return Err(Unlike::Empty(at));
            }
            let (mut start, mut end) =
                (line.len() - line.trim_start().len(), line.trim_end().len());
            let wanted = codes(&edges.before);
            if !wanted.is_empty() {
                // It may have a style of its own right behind the common one.
                let mut seen = String::new();
                for piece in pieces(line) {
                    if seen == wanted {
                        break;
                    }
                    match piece {
                        Piece::Code(code) => {
                            seen.push_str(code);
                            start = code.as_ptr() as usize - line.as_ptr() as usize + code.len();
                        }
                        Piece::Text(text) if text.trim().is_empty() => {}
                        _ => return Err(Unlike::Style(at, wanted)),
                    }
                }
                if seen != wanted {
                    return Err(Unlike::Style(at, wanted));
                }
                start += line[start..].len() - line[start..].trim_start().len();
            }
            let wanted = codes(&edges.after);
            if !wanted.is_empty() {
                match line[..end].strip_suffix(wanted.as_str()) {
                    Some(rest) => end = rest.trim_end().len(),
                    None => return Err(Unlike::Style(at, wanted)),
                }
            }
            bodies.push(&line[start..end.max(start)]);
        }
        Ok(bodies)
    }

    /// The lines as one text. A style that ends with a line and begins again
    /// in the next was one all along.
    fn text(&self, mut bodies: Vec<&str>) -> String {
        let mut kept: Vec<&str> = Vec::new();
        for at in 0..bodies.len() {
            let mut styles = self.styles();
            // What of the line before went on.
            styles.on = std::mem::take(&mut kept);
            let found = pieces(bodies[at]);
            let codes = |piece: &Piece<'_>| matches!(piece, Piece::Code(code) if is_style(code));
            for piece in &found[..found.len() - 1] {
                if let Piece::Code(code) = piece
                    && is_style(code)
                {
                    styles.pass(code);
                }
            }
            let Some(Piece::Code(last)) = found.last().filter(|piece| codes(piece)) else {
                continue;
            };
            let Some(next) = bodies.get(at + 1) else {
                continue;
            };
            let on: String = styles.on.concat();
            if !on.is_empty()
                && styles.ends(last)
                && let Some(rest) = next.strip_prefix(on.as_str())
            {
                let body = bodies[at];
                let rest = rest.trim_start();
                kept = styles.on.clone();
                bodies[at] = body[..body.len() - last.len()].trim_end();
                bodies[at + 1] = rest;
            }
        }
        joined(bodies)
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    /// `text`, a translation of what is in the frame, in lines like the
    /// source's: as many, each in its place, each with the styles its words
    /// have and nothing open at its end that the next one ends.
    pub(crate) fn laid_out(&self, text: &str) -> Result<String, Unlike> {
        let mut lines: Vec<String> = text
            .split('\n')
            .map(|line| line.trim().to_owned())
            .collect();
        if lines.len() != self.lines.len() {
            lines.retain(|line| !line.is_empty());
        }
        if lines.len() != self.lines.len() {
            let free = self.lines.iter().all(|line| line.bound.is_empty());
            let widths: Vec<usize> = self.lines.iter().map(|line| line.width).collect();
            let wrapped = free.then(|| rewrapped(&lines, &widths, self.base.as_deref()));
            let wrapped = wrapped.flatten();
            lines = wrapped.ok_or(Unlike::Lines(lines.len(), self.lines.len()))?;
        }
        self.reopen(&mut lines);
        for (at, (line, edges)) in lines.iter().zip(&self.lines).enumerate() {
            if Cut::of(line).body.is_empty() {
                return Err(Unlike::Empty(at));
            }
            unmoved(at, &edges.bound, &bound(line))?;
        }
        let framed = lines
            .iter()
            .zip(&self.lines)
            .map(|(line, edges)| format!("{}{line}{}", edges.before, edges.after));
        Ok(framed.collect::<Vec<_>>().join("\n"))
    }

    /// End a style with its line, and begin it again in the next, where the
    /// text ends it only later.
    fn reopen(&self, lines: &mut [String]) {
        let style = |piece: Piece<'_>| match piece {
            Piece::Code(code) if is_style(code) => Some(code.to_owned()),
            _ => None,
        };
        for at in 0..lines.len().saturating_sub(1) {
            let mut styles = self.styles();
            let codes: Vec<String> = pieces(&lines[at]).into_iter().filter_map(style).collect();
            codes.iter().for_each(|code| styles.pass(code));
            let on = styles.on.concat();
            if on.is_empty() {
                continue;
            }
            let next = lines[at + 1..]
                .iter()
                .flat_map(|line| pieces(line))
                .find_map(style);
            let Some(end) = next.filter(|code| styles.ends(code)) else {
                continue;
            };
            lines[at].push_str(&end);
            lines[at + 1] = match lines[at + 1].strip_prefix(end.as_str()) {
                Some(rest) => rest.trim_start().to_owned(),
                None => format!("{on}{}", lines[at + 1]),
            };
        }
    }
}

/// Why lines do not have what the ones they translate have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unlike {
    /// So many lines, and how many there have to be.
    Lines(usize, usize),
    Empty(usize),
    /// The line has not the style that every line begins or ends with.
    Style(usize, String),
    /// A value or a link is not in its line.
    Bound(usize, String),
}

impl fmt::Display for Unlike {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unlike::Lines(has, wants) => write!(f, "it has {has} lines and has to have {wants}"),
            Unlike::Empty(at) => write!(f, "line {} has no words", at + 1),
            Unlike::Style(at, codes) => write!(f, "line {} has lost its {codes}", at + 1),
            Unlike::Bound(at, value) => {
                write!(f, "{value} belongs in line {} and in no other", at + 1)
            }
        }
    }
}

/// Whether line `at` has what is bound to it.
fn unmoved(at: usize, wanted: &[String], has: &[String]) -> Result<(), Unlike> {
    if wanted == has {
        return Ok(());
    }
    let count = |of: &[String], value: &String| of.iter().filter(|other| *other == value).count();
    let other = wanted
        .iter()
        .chain(has)
        .find(|value| count(wanted, value) != count(has, value));
    match other {
        Some(value) => Err(Unlike::Bound(at, value.clone())),
        None => Ok(()),
    }
}

/// `sources`, the lines of one text, and `targets`, its translation, each as
/// one row without what every line has around it: what has to hold for a row
/// can be asked of the two. `Err` when a line is not like its source.
pub fn as_rows(sources: &[&str], targets: &[&str]) -> Result<(String, String), Unlike> {
    if sources.len() != targets.len() {
        return Err(Unlike::Lines(targets.len(), sources.len()));
    }
    let (frame, bodies) = Frame::of(sources);
    let translated = frame.bodies(targets)?;
    for (at, (edges, target)) in frame.lines.iter().zip(targets).enumerate() {
        unmoved(at, &edges.bound, &bound(target))?;
    }
    Ok((frame.text(bodies), frame.text(translated)))
}

/// The lines of a text as a model sees them: one text without what every
/// line has around it ([`placeholder::shield`]).
pub fn shield(lines: &[&str]) -> ProtectedText {
    let (frame, bodies) = Frame::of(lines);
    placeholder::framed(joined(lines.iter().copied()), &frame.text(bodies), frame)
}

/// `text`, which is in the lines of `shielded`, as a model sees it, codes and
/// all. As it is when its lines are not like those of the source.
pub fn unframed(shielded: &ProtectedText, text: &str) -> String {
    let Some(frame) = shielded.frame() else {
        return text.to_owned();
    };
    let lines: Vec<&str> = text.split('\n').collect();
    match frame.bodies(&lines) {
        Ok(bodies) if lines.len() == frame.lines.len() => frame.text(bodies),
        _ => text.to_owned(),
    }
}

// --- cutting anew -------------------------------------------------------------

/// Marks that stay with the word before them.
const CLOSING: &str =
    "、。，．！？：；,.!?:;…‥)）」』】〕》〉”’ーゝ々ぁぃぅぇぉっゃゅょァィゥェォッャュョ";
/// Marks that stay with the word behind them.
const OPENING: &str = "(（「『【〔《〈“‘";

fn is_unspaced(c: char) -> bool {
    matches!(Script::of_char(c), Some(Script::Han | Script::Kana))
        || "、。，！？「」『』".contains(c)
}

/// Somewhere a line may end and the next begin.
struct Place {
    end: usize,
    begin: usize,
    /// Letters before it.
    before: usize,
    /// It is in the middle of words of one colour, a name more often than not.
    within: bool,
}

/// How many letters a line may be off to keep such words together.
const KEPT_TOGETHER: usize = 6;

/// `lines` cut anew into as many as there are `widths`, each about as wide in
/// proportion. `None` when the text has too few places to do so.
fn rewrapped(lines: &[String], widths: &[usize], base: Option<&str>) -> Option<Vec<String>> {
    let mut text = String::new();
    for line in lines {
        let ends = text.chars().next_back();
        let begins = line.chars().next();
        if ends.is_some_and(|c| !is_unspaced(c)) || begins.is_some_and(|c| !is_unspaced(c)) {
            text.push_str(if text.is_empty() { "" } else { " " });
        }
        text.push_str(line);
    }
    let mut places: Vec<Place> = Vec::new();
    let mut styles = Styles {
        base,
        ..Styles::default()
    };
    let (mut at, mut width) = (0, 0);
    let mut last: Option<char> = None;
    for piece in pieces(&text) {
        match piece {
            Piece::Text(words) => {
                for (from, c) in words.char_indices() {
                    let end = at + from;
                    let unspaced = last.is_some_and(|last| {
                        is_unspaced(last)
                            && is_unspaced(c)
                            && !OPENING.contains(last)
                            && !CLOSING.contains(c)
                    });
                    if c.is_whitespace() || unspaced {
                        places.push(Place {
                            end,
                            begin: if c.is_whitespace() {
                                end + c.len_utf8()
                            } else {
                                end
                            },
                            before: width,
                            within: !styles.on.is_empty(),
                        });
                    }
                    width += usize::from(!c.is_whitespace());
                    last = Some(c);
                }
                at += words.len();
            }
            Piece::Code(literal) | Piece::Break(literal) => {
                if is_style(literal) {
                    styles.pass(literal);
                }
                at += literal.len();
            }
            Piece::Value(literal) => {
                at += literal.len();
                width += 2;
                last = None;
            }
        }
    }
    places.retain(|place| place.before > 0 && place.before < width);
    places.dedup_by_key(|place| place.before);
    let cuts = widths.len() - 1;
    if places.len() < cuts {
        return None;
    }
    let whole: usize = widths.iter().sum::<usize>().max(1);
    let (mut out, mut from) = (Vec::with_capacity(widths.len()), 0);
    let (mut next, mut wanted) = (0, 0);
    for (cut, line) in widths[..cuts].iter().enumerate() {
        wanted += line;
        let off = |place: &Place| {
            let apart = if place.within { KEPT_TOGETHER } else { 0 };
            (place.before * whole).abs_diff(wanted * width) + apart * whole
        };
        // Enough places have to be left for the cuts to come.
        let open = &places[next..=places.len() - (cuts - cut)];
        let (best, place) = open
            .iter()
            .enumerate()
            .min_by_key(|(_, place)| off(place))?;
        next += best + 1;
        out.push(text[from..place.end].trim().to_owned());
        from = place.begin;
    }
    out.push(text[from..].trim().to_owned());
    Some(out)
}

#[cfg(test)]
mod tests;
