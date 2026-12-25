//! From the pieces of a component to the texts a person would translate, and
//! back. A message in three colours is one sentence, so it is one row, with
//! marks where its pieces meet: `Find the <2>Golden Key<3> in %1$s!`

use std::borrow::Cow;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use unicode_segmentation::UnicodeSegmentation;

use super::text::{
    Answer, Board, Class, Refusal, Unit, check, fit_sign, hangul, picture, same_lines, speaker,
    spill_sign, unspaced, worded,
};
use super::typed;

/// A piece of a component.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Part {
    Text {
        text: String,
        /// `click` or `hover`, when its words do something.
        event: Option<&'static str>,
    },
    /// What the game puts there: a score, a name, a key.
    Value,
}

impl Part {
    pub fn plain(text: &str) -> Self {
        Part::Text {
            text: text.to_owned(),
            event: None,
        }
    }

    /// What the map acts on in a line it types out, and no one reads.
    pub fn signal() -> Self {
        Part::Text {
            text: String::new(),
            event: Some(SIGNAL),
        }
    }

    pub fn is_signal(&self) -> bool {
        matches!(self, Part::Text { event, .. } if *event == Some(SIGNAL))
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Part::Text { text, .. } => Some(text),
            Part::Value => None,
        }
    }
}

const SIGNAL: &str = "signal";

/// `<2>` begins the second piece with text, `<click:2>` one that does
/// something, and `%1$s` stands for a value.
static USUAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(?:(?:click|hover):)?\d+>|%\d+\$s").expect("a valid pattern"));
/// What marks a message that has such things in its own words, as a menu may:
/// `<1> Easy <2> Hard`.
static OTHER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<_(?:(?:click|hover|value):)?\d+>").expect("a valid pattern"));

/// The game's name for a function or a file: `quest:talk/intro`.
static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[a-z0-9_.-]+:[a-z0-9_./-]+").expect("a valid pattern"));

/// Words with a colon between them look like one, too.
fn is_file(id: &str) -> bool {
    id.contains(['_', '/'])
}

fn marks_of(source: &str) -> &'static Regex {
    if OTHER.is_match(source) {
        &OTHER
    } else {
        &USUAL
    }
}

/// A row's text without its marks.
pub(super) fn visible(text: &str) -> Cow<'_, str> {
    marks_of(text).replace_all(text, "")
}

/// A text of a unit: a message, one paragraph of it, or all the lines of a
/// sign.
pub(super) struct Sentence {
    pub text: String,
    /// Whether there are marks in it.
    pub styled: bool,
    /// Whether its pieces have to keep their order.
    pub fixed: bool,
    /// The IDs in it, by those the text of its row has in their place.
    swaps: Vec<(String, String)>,
    said: Option<Said>,
    form: Form,
}

/// `<Guide> ` before what the guide says, or in a piece of its own.
struct Said {
    part: usize,
    before: String,
    name: String,
    between: String,
}

enum Form {
    Face(Face),
    Lines(Vec<Line>),
    Typed(Typed),
}

/// A line in letters: its text is that of these runs, and what is blank
/// around it stays.
struct Typed {
    runs: Vec<usize>,
    lead: String,
    trail: String,
}

/// How a line's text is spread over its parts.
struct Line {
    index: usize,
    /// What stays around it: white space, a speaker.
    lead: String,
    trail: String,
    /// The parts that have text, in the order the marks count them. Letters
    /// that each have a colour of their own share a place, as they are one
    /// text, which another can be dealt out for.
    places: Vec<Vec<usize>>,
    /// The parts that are values.
    values: Vec<usize>,
}

/// So many pieces of a letter each are a text in many colours.
const LETTERS: usize = 4;

struct Marks {
    other: bool,
    texts: usize,
    values: usize,
}

impl Unit {
    pub fn sentences(&self) -> Vec<Sentence> {
        if matches!(self.class, Class::Sign(_) | Class::Lore) {
            return self.lined();
        }
        if self.class == Class::Typed {
            return vec![self.typed()];
        }
        let parts = self.lines[0].as_slice();
        paragraphs(parts, self.class == Class::Text)
            .into_iter()
            .map(|range| self.said(parts, range))
            .collect()
    }

    /// The lines of a sign or a lore, which are read as one text.
    fn lined(&self) -> Vec<Sentence> {
        if matches!(self.class, Class::Sign(_))
            && let Some(face) = Face::of(self)
        {
            return vec![Sentence {
                text: face.text(self),
                styled: false,
                fixed: false,
                swaps: Vec::new(),
                said: None,
                form: Form::Face(face),
            }];
        }
        let mut marks = Marks::among(self.lines.iter().flatten());
        let lines: Vec<(Line, String)> = self
            .lines
            .iter()
            .enumerate()
            .map(|(index, parts)| Line::of(index, parts, 0..parts.len(), 0, false, &mut marks))
            .collect();
        let styled = marks.any(&lines);
        // A break inside a line can't be told from the end of one.
        if lines.iter().any(|(_, text)| text.contains('\n')) {
            return lines
                .into_iter()
                .map(|line| Sentence::of(vec![line], styled))
                .collect();
        }
        let shown = |(_, text): &(Line, String)| !text.is_empty();
        let first = lines.iter().position(shown).unwrap_or(0);
        let last = lines.iter().rposition(shown).map_or(0, |last| last + 1);
        let lines = lines.into_iter().take(last).skip(first).collect();
        vec![Sentence::of(lines, styled)]
    }

    /// A line in letters, with a mark for what the map fills in and for the
    /// signals between its words.
    fn typed(&self) -> Sentence {
        let mut marks = Marks::among(self.lines.iter().flatten());
        let text_of = |run: &[Part]| match &run[0] {
            Part::Text { .. } if !run[0].is_signal() => Some(typed::said(run)),
            _ => None,
        };
        let said: Vec<Option<String>> = self.lines.iter().map(|run| text_of(run)).collect();
        let shown = |at: &usize| match &said[*at] {
            Some(said) => !said.trim().is_empty(),
            None => !self.lines[*at][0].is_signal(),
        };
        let first = (0..said.len()).find(shown).unwrap_or(0);
        let last = (0..said.len()).rfind(shown).map_or(0, |last| last + 1);
        let mut text = String::new();
        let mut runs = Vec::new();
        let mut before = None;
        for (index, said) in said.iter().enumerate().take(last).skip(first) {
            if said.as_ref().is_some_and(String::is_empty) {
                continue;
            }
            // Whether a text and a text, or a mark and a mark, meet.
            let meets = before.replace(said.is_some()) == Some(said.is_some());
            let Some(said) = said else {
                if !meets {
                    text.push_str(&marks.value());
                }
                continue;
            };
            marks.texts += 1;
            if meets {
                text.push_str(&marks.text(None));
            }
            text.push_str(said);
            runs.push(index);
        }
        let trail = text.split_off(text.trim_end().len());
        let lead = text[..text.len() - text.trim_start().len()].to_owned();
        text.drain(..lead.len());
        Sentence {
            text,
            styled: marks.values > 0 || runs.len() > 1,
            fixed: false,
            swaps: Vec::new(),
            said: None,
            form: Form::Typed(Typed { runs, lead, trail }),
        }
    }

    /// A message, and who says it.
    fn said(&self, parts: &[Part], range: Range<usize>) -> Sentence {
        let mut marks = Marks::among(&parts[range.clone()]);
        let first = range
            .clone()
            .find(|&at| parts[at].text().is_none_or(|text| !text.trim().is_empty()));
        if matches!(self.class, Class::Text | Class::Chat)
            && let Some(part) = first
            && let Some(text) = parts[part].text()
            && let Some(speaker) = speaker(text)
        {
            let more = parts[part + 1..range.end]
                .iter()
                .any(|part| part.text().is_none_or(worded));
            if !worded(speaker.line) && !more {
                // No one speaks: brackets around a text, like a button's.
                let line = Line {
                    index: 0,
                    lead: speaker.before.to_owned(),
                    trail: format!("{}{}", speaker.between, speaker.line),
                    places: vec![vec![part]],
                    values: Vec::new(),
                };
                return Sentence::of(vec![(line, speaker.name.to_owned())], false);
            }
            let (from, skip) = if speaker.line.is_empty() {
                (part + 1, 0)
            } else {
                (part, text.len() - speaker.line.len())
            };
            let line = Line::of(0, parts, from..range.end, skip, false, &mut marks);
            let styled = marks.any(std::slice::from_ref(&line));
            let mut sentence = Sentence::of(vec![line], styled);
            sentence.said = Some(Said {
                part,
                before: speaker.before.to_owned(),
                name: speaker.name.to_owned(),
                between: speaker.between.to_owned(),
            });
            return sentence;
        }
        let line = Line::of(0, parts, range, 0, whole(self.class), &mut marks);
        let styled = marks.any(std::slice::from_ref(&line));
        Sentence::of(vec![line], styled)
    }
}

/// Whether the white space around a text is part of it, as it takes some of
/// the room.
fn whole(class: Class) -> bool {
    matches!(
        class,
        Class::Page | Class::Quill | Class::Title | Class::Affix
    )
}

impl Marks {
    fn among<'p>(parts: impl IntoIterator<Item = &'p Part>) -> Self {
        Marks {
            other: parts
                .into_iter()
                .filter_map(Part::text)
                .any(|text| USUAL.is_match(text)),
            texts: 0,
            values: 0,
        }
    }

    fn value(&mut self) -> String {
        self.values += 1;
        if self.other {
            format!("<_value:{}>", self.values)
        } else {
            format!("%{}$s", self.values)
        }
    }

    /// The mark of the last text counted.
    fn text(&self, event: Option<&str>) -> String {
        let other = if self.other { "_" } else { "" };
        match event {
            Some(event) => format!("<{other}{event}:{}>", self.texts),
            None => format!("<{other}{}>", self.texts),
        }
    }

    fn any(&self, lines: &[(Line, String)]) -> bool {
        self.values > 0 || lines.iter().any(|(line, _)| line.places.len() > 1)
    }
}

/// A message written over several lines is several texts: it is cut where a
/// piece ends or begins with a line break. Anything else is one text.
fn paragraphs(parts: &[Part], message: bool) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for at in 1..parts.len() {
        let ends = parts[at - 1]
            .text()
            .is_some_and(|text| text.ends_with('\n'));
        let begins = parts[at].text().is_some_and(|text| text.starts_with('\n'));
        if message && (ends || begins) {
            ranges.push(start..at);
            start = at;
        }
    }
    ranges.push(start..parts.len());
    ranges
}

impl Line {
    /// The text of `parts` in `range`, the first one's from `skip` on, with
    /// its marks. `whole` keeps the white space around it in the text.
    fn of(
        index: usize,
        parts: &[Part],
        range: Range<usize>,
        skip: usize,
        whole: bool,
        marks: &mut Marks,
    ) -> (Line, String) {
        let mut line = Line {
            index,
            lead: String::new(),
            trail: String::new(),
            places: Vec::new(),
            values: Vec::new(),
        };
        // `None` is a value.
        let own = |at: usize| {
            parts[at].text().map(|text| {
                if at == range.start {
                    &text[skip..]
                } else {
                    text
                }
            })
        };
        let blank = |at: &usize| own(*at).is_some_and(|text| text.trim().is_empty());
        let mut shown: Vec<usize> = range.clone().collect();
        while shown.last().is_some_and(|at| {
            if whole {
                own(*at) == Some("")
            } else {
                blank(at)
            }
        }) {
            shown.pop();
        }
        // Blank pieces before the text stay out of it too, but one before a
        // value is the only place for words in front of that.
        let first = shown
            .iter()
            .position(|at| !blank(at))
            .unwrap_or(shown.len());
        let before_value = first > 0 && shown.get(first).is_some_and(|at| own(*at).is_none());
        if whole {
            shown.retain(|at| own(*at) != Some(""));
        } else {
            shown.drain(..first - usize::from(before_value));
        }
        let kept = range.start + first;
        shown.retain(|at| own(*at) != Some("") || (before_value && *at < kept));
        if skip > 0 {
            line.lead
                .push_str(&parts[range.start].text().unwrap_or_default()[..skip]);
        }

        let texts: Vec<&str> = shown.iter().filter_map(|at| own(*at)).collect();
        // Two syllables or characters are a word where each is so much.
        let wide = |c: char| unspaced(c) || hangul(c);
        let short = |text: &str| text.chars().count() <= if text.contains(wide) { 1 } else { 2 };
        let event = |at: usize| match &parts[at] {
            Part::Text { event, .. } => *event,
            Part::Value => None,
        };
        // Whether a piece is a letter, or the space between two.
        let letter = |at: usize| {
            let mut chars = own(at)?.trim().chars();
            match (chars.next(), chars.next()) {
                (None, _) => Some(false),
                (Some(c), None) => c.is_alphabetic().then_some(true),
                _ => None,
            }
        };
        // Where a word in many colours that begins with the n-th piece ends.
        let coloured = |n: usize| {
            let more = shown[n + 1..]
                .iter()
                .map_while(|&at| letter(at).filter(|_| event(at).is_none()))
                .collect::<Vec<bool>>();
            let last = more.iter().rposition(|letter| *letter)?;
            (last + 2 >= LETTERS && letter(shown[n]) == Some(true)).then_some(n + last + 2)
        };
        // Whether the n-th piece and the next cut a word in two, with a letter
        // or two in one of them.
        let torn = |n: usize| {
            let next = shown.get(n + 1).filter(|at| event(**at).is_none());
            let (Some(one), Some(next)) = (own(shown[n]), next.and_then(|at| own(*at))) else {
                return false;
            };
            let (Some(last), Some(first)) = (one.chars().next_back(), next.chars().next()) else {
                return false;
            };
            let inside = |c: char| (c.is_alphanumeric() && !wide(c)) || matches!(c, '\'' | '’');
            (short(one.trim()) || short(next.trim()))
                && ((inside(last) && inside(first))
                    || (last == first && last.is_ascii_punctuation()))
        };
        let spelled = |of_letters: bool| {
            let texts = texts.iter().filter(|text| short(text) == of_letters);
            let chars = texts.flat_map(|text| text.chars());
            chars.filter(|c| c.is_alphabetic()).count()
        };
        // Those that each do something are buttons, and one word in many
        // colours is a piece of the sentence it is in.
        let letters = skip == 0
            && texts.len() == shown.len()
            && texts.len() >= LETTERS
            && texts.iter().filter(|text| short(text)).count() * 4 >= texts.len() * 3
            && shown[1..].iter().all(|&at| event(at).is_none())
            && (spelled(false) <= spelled(true) || (0..shown.len()).all(|n| coloured(n).is_none()));
        // Where the place that begins with the n-th piece ends.
        let end = |n: usize| {
            if letters {
                return shown.len();
            }
            let end = coloured(n).unwrap_or(n + 1);
            end + (end - 1..shown.len()).take_while(|&n| torn(n)).count()
        };
        let many = shown.len() > 1 && !letters;
        let mut text = String::new();
        let mut after_text = false;
        let mut n = 0;
        while let Some(&at) = shown.get(n) {
            if own(at).is_none() {
                text.push_str(&marks.value());
                line.values.push(at);
                after_text = false;
                n += 1;
                continue;
            }
            marks.texts += 1;
            let apart = event(at).is_some() || after_text || (n == 0 && before_value && !whole);
            if many && apart {
                text.push_str(&marks.text(event(at)));
            }
            let place = shown[n..end(n)].to_vec();
            n += place.len();
            text.extend(place.iter().filter_map(|&at| own(at)));
            line.places.push(place);
            after_text = true;
        }
        if !whole {
            if after_text {
                let end = text.trim_end().len();
                line.trail = text.split_off(end);
            }
            let start = text.len() - text.trim_start().len();
            line.lead.push_str(&text[..start]);
            text.drain(..start);
        }
        (line, text)
    }

    /// What `parts`, its own among them, become when its text `source`
    /// becomes `target`. `marks` are the ones its row has, when it has any.
    fn fill(
        &self,
        parts: &[Part],
        marks: Option<&Regex>,
        fixed: bool,
        source: &str,
        target: &str,
    ) -> Result<Filled, Refusal> {
        let Some(marks) = marks else {
            let text = format!("{}{target}{}", self.lead, self.trail);
            let mut filled = Filled::default();
            if let Some(place) = self.places.first() {
                filled.deal(parts, place, text);
            }
            return Ok(filled);
        };
        let cuts = split(marks, source, target, fixed)?;
        // What each of the source's cuts is in: a value, a place or both.
        let (mut places, mut values) = (0..self.places.len(), self.values.iter());
        let (own_marks, own) = between(marks, source);
        let holds: Vec<(Option<usize>, Option<usize>)> = (0..own.len())
            .map(|cut| {
                let mark = cut.checked_sub(1).map(|at| own_marks[at]);
                let value = mark.filter(|mark| is_value(mark));
                let value = value.and_then(|_| values.next());
                let place = holds_text(&own_marks, &own, cut).then(|| places.next());
                (value.copied(), place.flatten())
            })
            .collect();
        let mut filled = Filled::default();
        let mut now = Vec::with_capacity(self.places.len() + self.values.len());
        let last = cuts.len().saturating_sub(1);
        for (n, cut) in cuts.into_iter().enumerate() {
            let (value, place) = holds[cut.from];
            let mut text = cut.text.into_owned();
            // The white space at the end stays there, whatever is last now.
            if n == last {
                text.push_str(&self.trail);
            }
            now.extend(value);
            if let Some(place) = place {
                if place == 0 {
                    text.insert_str(0, &self.lead);
                }
                now.extend(&self.places[place]);
                filled.deal(parts, &self.places[place], text);
            } else if let Some(value) = value
                && !text.is_empty()
            {
                filled.added.push((value, text));
            }
        }
        let mut places = now.clone();
        places.sort_unstable();
        for (part, _) in &mut filled.added {
            // After where its value stands now.
            if let Some(at) = now.iter().position(|now| now == part) {
                *part = places[at];
            }
        }
        let moved = places.into_iter().zip(now);
        filled.moved = moved.filter(|(place, now)| place != now).collect();
        Ok(filled)
    }
}

/// What the parts of a line become.
#[derive(Default)]
struct Filled {
    /// Each part's new text.
    texts: Vec<(usize, String)>,
    /// Places, by the part that is there, and the part that goes there.
    moved: Vec<(usize, usize)>,
    /// New words after places.
    added: Vec<(usize, String)>,
}

impl Filled {
    /// Give a place its text, letter by letter when it has many parts.
    fn deal(&mut self, parts: &[Part], place: &[usize], text: String) {
        if let [part] = place {
            self.texts.push((*part, text));
            return;
        }
        let old = place.iter().filter_map(|&at| parts[at].text());
        let new = dealt(&old.collect::<Vec<_>>(), &text);
        self.texts.extend(place.iter().copied().zip(new));
    }
}

/// `text` in pieces for those `old` was in. A line goes where the same line
/// was, and what both begin or end with stays in its piece, like a rule above
/// a title or the points behind it. The rest is dealt out by how much of it
/// each piece had.
pub(super) fn dealt(old: &[&str], text: &str) -> Vec<String> {
    let new = letters(text);
    let mut own = Vec::new();
    let mut ends = Vec::with_capacity(old.len());
    for piece in old {
        own.extend(letters(piece));
        ends.push(own.len());
    }
    let mut lines = vec![(0..own.len(), 0..new.len())];
    let (own_lines, new_lines) = (lines_of(&own), lines_of(&new));
    if own_lines.len() == new_lines.len() {
        lines = own_lines.into_iter().zip(new_lines).collect();
    }
    let mut cuts = Vec::with_capacity(old.len());
    for (was, now) in lines {
        let (was_line, now_line) = (&own[was.clone()], &new[now.clone()]);
        let same = was_line.iter().zip(now_line);
        let before = same.take_while(|(a, b)| a == b).count();
        let (was_rest, now_rest) = (&was_line[before..], &now_line[before..]);
        let same = was_rest.iter().rev().zip(now_rest.iter().rev());
        let after = same.take_while(|(a, b)| a == b).count();
        let (was_rest, now_rest) = (was_rest.len() - after, now_rest.len() - after);
        for end in ends[cuts.len()..].iter().take_while(|end| **end <= was.end) {
            let (into, left) = (end - was.start, was.end - end);
            cuts.push(if into <= before {
                now.start + into
            } else if left <= after {
                now.end - left
            } else {
                // Rounded up: the first piece may be the one that is clicked.
                now.start + before + ((into - before) * now_rest).div_ceil(was_rest)
            });
        }
    }
    // Words on a line the old text left empty are the last piece's.
    cuts.pop();
    cuts.push(new.len());
    let mut at = 0;
    let pieces = cuts.into_iter().map(|cut| {
        let piece = new[at..cut].concat();
        at = cut;
        piece
    });
    pieces.collect()
}

/// `text` in characters as they are drawn, a format code with the one it goes
/// before and an argument whole.
pub(super) fn letters(text: &str) -> Vec<&str> {
    let mut letters = Vec::new();
    let (mut start, mut in_code) = (0, false);
    let mut argument = 0;
    for (at, letter) in text.grapheme_indices(true) {
        if at < argument {
            continue;
        }
        if in_code || letter == "§" {
            in_code = !in_code;
            continue;
        }
        let mut end = at + letter.len();
        if letter == "$" && text[end..].starts_with('(') {
            end += text[end..].find(')').map_or(0, |close| close + 1);
            argument = end;
        }
        letters.push(&text[start..end]);
        start = end;
    }
    letters.extend((start < text.len()).then(|| &text[start..]));
    letters
}

/// The lines of a text in letters, each with its break.
fn lines_of(letters: &[&str]) -> Vec<Range<usize>> {
    let breaks = letters.iter().enumerate();
    let breaks = breaks.filter(|(_, letter)| letter.ends_with('\n'));
    let mut lines = Vec::new();
    let mut start = 0;
    for end in breaks.map(|(at, _)| at + 1).chain([letters.len()]) {
        lines.push(start..end);
        start = end;
    }
    lines
}

/// What stands between two marks of a line.
struct Cut<'t> {
    /// Which of the source's it is.
    from: usize,
    text: Cow<'t, str>,
}

/// The marks in a line, and what stands before, between and after them.
fn between<'t>(marks: &Regex, text: &'t str) -> (Vec<&'t str>, Vec<&'t str>) {
    let marks_in = marks.find_iter(text);
    let (mut marks, mut texts, mut at) = (Vec::new(), Vec::new(), 0);
    for mark in marks_in {
        texts.push(&text[at..mark.start()]);
        marks.push(mark.as_str());
        at = mark.end();
    }
    texts.push(&text[at..]);
    (marks, texts)
}

fn is_value(mark: &str) -> bool {
    mark.starts_with('%') || mark.starts_with("<_value")
}

/// Whether there is a piece with text after a mark, or before the first: a
/// value may have none, and its place may be the first.
fn holds_text(marks: &[&str], texts: &[&str], cut: usize) -> bool {
    let mark = cut.checked_sub(1).map(|at| marks[at]);
    !texts[cut].is_empty() || mark.is_some_and(|mark| !is_value(mark))
}

/// The texts between the marks of `target`, in its order. `marks` are the
/// kind the whole row has, which one line alone can't tell. All but the
/// first piece can change places unless the row is `fixed`.
fn split<'t>(
    marks: &Regex,
    source: &str,
    target: &'t str,
    fixed: bool,
) -> Result<Vec<Cut<'t>>, Refusal> {
    let event = |mark: &str| mark.contains("click:") || mark.contains("hover:");
    let ((marks, own), (theirs, new)) = (between(marks, source), between(marks, target));
    let mut from = Vec::with_capacity(new.len());
    from.push(0);
    for mark in &theirs {
        let known = marks.iter().enumerate();
        let mut same = known.filter(|(at, own)| *own == mark && !from.contains(&(at + 1)));
        from.push(same.next().ok_or(Refusal::Marks)?.0 + 1);
    }
    if from.len() != own.len() || (own[0].is_empty() && from.get(1).is_some_and(|at| *at != 1)) {
        return Err(Refusal::Marks);
    }
    if fixed && !from.is_sorted() {
        return Err(Refusal::Order);
    }
    let mut cuts = Vec::with_capacity(new.len());
    let mut before = "";
    for (cut, new) in from.into_iter().zip(new) {
        let mark = cut.checked_sub(1).map(|at| marks[at]);
        let blank = new.trim().is_empty();
        if !holds_text(&marks, &own, cut) {
            if cut > 0 {
                if fixed && !blank {
                    return Err(Refusal::NoPlace);
                }
                let text = Cow::Borrowed(if fixed { "" } else { new });
                cuts.push(Cut { from: cut, text });
            } else if marks.first().is_some_and(|mark| !is_value(mark)) {
                before = new;
            } else if !blank {
                return Err(Refusal::NoPlace);
            }
            continue;
        }
        // Words before the mark of the first piece can only be that piece's.
        let text = match std::mem::take(&mut before) {
            "" => Cow::Borrowed(new),
            before => Cow::Owned(format!("{before}{new}")),
        };
        if mark.is_some_and(event) && text.trim().is_empty() && !own[cut].trim().is_empty() {
            return Err(Refusal::Event);
        }
        cuts.push(Cut { from: cut, text });
    }
    Ok(cuts)
}

/// `text`, which goes on after `before`, with quotes that end no string: a
/// macro puts it into a command as it is, inside either kind. Those the source
/// has are fine there.
pub(super) fn curled(before: &str, source: &str, text: String) -> String {
    if !text.contains(['"', '\'']) {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        let last = out.chars().next_back().or(before.chars().next_back());
        let opens = last.is_none_or(|before| before.is_whitespace() || "([{<“‘".contains(before));
        out.push(match (c, opens) {
            ('"' | '\'', _) if source.contains(c) => c,
            ('"', true) => '“',
            ('"', false) => '”',
            ('\'', true) => '‘',
            ('\'', false) => '’',
            _ => c,
        });
    }
    out
}

impl Sentence {
    fn of(lines: Vec<(Line, String)>, styled: bool) -> Self {
        let (lines, texts): (Vec<Line>, Vec<String>) = lines.into_iter().unzip();
        Sentence {
            text: texts.join("\n"),
            styled,
            fixed: false,
            swaps: Vec::new(),
            said: None,
            form: Form::Lines(lines),
        }
    }

    /// Whether there is something to translate.
    pub fn worded(&self) -> bool {
        worded(&visible(&self.text))
    }

    /// Whether a translation could want its pieces in another order, or words
    /// after its last value.
    pub fn rearranges(&self) -> bool {
        let lines = match &self.form {
            Form::Lines(lines) => lines,
            Form::Typed(_) => return self.styled,
            Form::Face(_) => return false,
        };
        let marks = marks_of(&self.text);
        let line = |text: &str| {
            let (marks, texts) = between(marks, text);
            let free = marks.len() - usize::from(texts[0].is_empty() && !marks.is_empty());
            free > 1 || !holds_text(&marks, &texts, marks.len())
        };
        self.styled
            && if lines.len() > 1 {
                self.text.split('\n').any(line)
            } else {
                line(&self.text)
            }
    }

    /// The text with a number for each function or file it names, and what
    /// those are: a tool writes one message for hundreds of them.
    pub fn shape(&self) -> (String, Vec<String>) {
        let mut ids: Vec<String> = Vec::new();
        if !self.text.contains(':') {
            return (String::new(), ids);
        }
        let shape = ID.replace_all(&self.text, |id: &regex::Captures<'_>| {
            let id = &id[0];
            if !is_file(id) {
                return id.to_owned();
            }
            let known = ids.iter().position(|known| known == id);
            let number = known.unwrap_or_else(|| {
                ids.push(id.to_owned());
                ids.len() - 1
            });
            format!("\0{number}\0")
        });
        (shape.into_owned(), ids)
    }

    /// Take the row of a text of the same shape, whose IDs are `theirs`.
    pub fn share(&mut self, theirs: &[String], own: Vec<String>) {
        self.swaps = theirs.iter().cloned().zip(own).collect();
        // One may begin like another.
        self.swaps
            .sort_by_key(|(theirs, _)| std::cmp::Reverse(theirs.len()));
    }

    /// Its row's text, or a translation of that, with its own IDs.
    fn own<'t>(&self, text: &'t str) -> Cow<'t, str> {
        if self.swaps.is_empty() {
            return Cow::Borrowed(text);
        }
        let mut own = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let swap = self
                .swaps
                .iter()
                .find_map(|(theirs, id)| Some((rest.strip_prefix(theirs.as_str())?, id)));
            if let Some((after, id)) = swap {
                own.push_str(id);
                rest = after;
            } else {
                own.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
        Cow::Owned(own)
    }

    pub fn speaker(&self) -> Option<&str> {
        self.said.as_ref().map(|said| said.name.as_str())
    }

    /// The pieces of `unit` it is made of: their lines, and where in those.
    pub fn pieces(&self, unit: &Unit) -> Vec<(usize, usize)> {
        match &self.form {
            Form::Face(face) => face.places.iter().copied().enumerate().collect(),
            Form::Lines(lines) => {
                let own = |line: &Line| {
                    let pieces = line.places.concat().into_iter().chain(line.values.clone());
                    let index = line.index;
                    pieces.map(move |piece| (index, piece)).collect::<Vec<_>>()
                };
                lines.iter().flat_map(own).collect()
            }
            Form::Typed(typed) => {
                let runs = typed.runs.iter();
                runs.flat_map(|run| (0..unit.lines[*run].len()).map(|piece| (*run, piece)))
                    .collect()
            }
        }
    }

    /// Put `target` where `source`, its row's text, was. With `loose` also one
    /// that is too long there.
    pub fn fill(
        &self,
        unit: &Unit,
        source: &str,
        target: &str,
        loose: bool,
        answer: &mut Answer,
    ) -> Result<(), Refusal> {
        let (source, target) = (&*self.own(source), &*self.own(target));
        let refusal = refuse(unit.class, self.styled, self.fixed, source, target);
        if let Some(refusal) = refusal.filter(|why| !(loose && why.is_length())) {
            return Err(refusal);
        }
        let mut new = Vec::new();
        match &self.form {
            Form::Face(face) => face.fill(unit, target, loose, &mut new)?,
            Form::Typed(typed) => return typed.fill(unit, source, target, answer),
            Form::Lines(lines) => {
                let split = |text| -> Vec<&str> {
                    if lines.len() > 1 {
                        str::split(text, '\n').collect()
                    } else {
                        vec![text]
                    }
                };
                let (sources, targets) = (split(source), split(target));
                if targets.len() != lines.len() {
                    return Err(Refusal::Lines(lines.len()));
                }
                let marks = self.styled.then(|| marks_of(source));
                for ((line, source), target) in lines.iter().zip(sources).zip(targets) {
                    let target = if whole(unit.class) {
                        target
                    } else {
                        target.trim()
                    };
                    let parts = &unit.lines[line.index];
                    let filled = line.fill(parts, marks, self.fixed, source, target)?;
                    let texts = filled.texts.into_iter();
                    new.extend(texts.map(|(part, text)| (line.index, part, text)));
                    let answer = &mut answer[line.index];
                    if !filled.moved.is_empty() && answer.order.is_empty() {
                        answer.order = (0..answer.texts.len()).collect();
                    }
                    for (place, part) in filled.moved {
                        answer.order[place] = part;
                    }
                    answer.added.extend(filled.added);
                }
            }
        }
        for (line, part, mut text) in new {
            let old = unit.lines[line][part].text().unwrap_or_default();
            if unit.class == Class::Kept {
                text = curled("", old, text);
            }
            let answer = &mut answer[line];
            let blank = old.trim().is_empty() && text.trim().is_empty();
            // Among moved pieces a blank one is the space between two words.
            if old != text && !(blank && answer.order.is_empty()) {
                answer.texts[part] = Some(text);
            }
        }
        Ok(())
    }

    /// Call the speaker `name`, whatever became of what is said.
    pub fn address(&self, unit: &Unit, name: &str, answer: &mut Answer) {
        let Some(said) = &self.said else { return };
        let old = unit.lines[0][said.part].text().unwrap_or_default();
        let new = &mut answer[0].texts[said.part];
        let head = said.before.len() + said.name.len() + said.between.len();
        let line = &new.as_deref().unwrap_or(old)[head..];
        *new = Some(format!("{}{name}{}{line}", said.before, said.between));
    }
}

impl Typed {
    fn fill(
        &self,
        unit: &Unit,
        source: &str,
        target: &str,
        answer: &mut Answer,
    ) -> Result<(), Refusal> {
        let marks = marks_of(source);
        let (own_marks, own) = between(marks, source);
        // Which run each of the source's cuts is.
        let mut runs = self.runs.iter();
        let runs: Vec<Option<&usize>> = (0..own.len())
            .map(|cut| holds_text(&own_marks, &own, cut).then(|| runs.next()))
            .map(Option::flatten)
            .collect();
        for cut in split(marks, source, target.trim(), true)? {
            let Some(&run) = runs[cut.from] else { continue };
            let mut text = cut.text.into_owned();
            if self.runs.first() == Some(&run) {
                text.insert_str(0, &self.lead);
            }
            if self.runs.last() == Some(&run) {
                text.push_str(&self.trail);
            }
            let parts = &unit.lines[run];
            let new = typed::deal(parts, &text).ok_or(Refusal::NoPlace)?;
            let slots = answer[run].texts.iter_mut().zip(parts);
            for ((slot, old), new) in slots.zip(new) {
                *slot = (old.text() != Some(&new)).then_some(new);
            }
        }
        Ok(())
    }
}

/// Why a row's translation can't go back where its source was.
/// `fixed`: its pieces have to stay in their order.
pub(super) fn refuse(
    class: Class,
    styled: bool,
    fixed: bool,
    source: &str,
    text: &str,
) -> Option<Refusal> {
    let mut ids = ID.find_iter(source).map(|id| id.as_str());
    if source.contains(':') && ids.any(|id| is_file(id) && !text.contains(id)) {
        return Some(Refusal::Id);
    }
    if let Some(letter) = picture(source, text) {
        return Some(Refusal::Picture(letter));
    }
    if !styled {
        return match class {
            Class::Sign(board) => check_face(board, source, text),
            class => check(class, source, text),
        };
    }
    let marks = marks_of(source);
    let (own, new) = (visible(source), marks.replace_all(text, ""));
    if !matches!(class, Class::Sign(_) | Class::Lore) {
        return split(marks, source, text, fixed)
            .err()
            .or_else(|| check(class, &own, &new));
    }
    if !same_lines(&own, &new) {
        return Some(Refusal::Lines(source.split('\n').count()));
    }
    let lines = source.split('\n').zip(text.split('\n'));
    let pieces = lines
        .clone()
        .find_map(|(source, text)| split(marks, source, text, fixed).err());
    pieces.or_else(|| match class {
        Class::Sign(board) => lines
            .into_iter()
            .find_map(|(source, text)| {
                let bare = |text| marks.replace_all(text, "");
                board.check_line(&bare(source), &bare(text))
            })
            .or_else(|| check(class, &own, &new)),
        class => check(class, &own, &new),
    })
}

fn check_face(board: Board, source: &str, text: &str) -> Option<Refusal> {
    let sources: Vec<&str> = source.split('\n').collect();
    if fit_sign(board, &sources, text).is_none() {
        return Some(board.too_long());
    }
    check(Class::Sign(board), source, text)
}

/// A sign whose lines each hold one text: whoever wrote it broke a sentence
/// to fit, so a translation is broken anew.
struct Face {
    /// The text part of each line, blank ones included.
    places: Vec<usize>,
    first: usize,
    last: usize,
}

impl Face {
    fn of(unit: &Unit) -> Option<Self> {
        let mut places = Vec::with_capacity(unit.lines.len());
        let (mut first, mut last) = (None, 0);
        for (index, parts) in unit.lines.iter().enumerate() {
            let mut place = None;
            for (at, part) in parts.iter().enumerate() {
                let text = part.text()?;
                if text.contains('\n') || (!text.trim().is_empty() && place.replace(at).is_some()) {
                    return None;
                }
            }
            if parts.is_empty() {
                return None;
            }
            if place.is_some() {
                first.get_or_insert(index);
                last = index;
            }
            places.push(place.unwrap_or(0));
        }
        Some(Face {
            places,
            first: first?,
            last,
        })
    }

    fn line<'u>(&self, unit: &'u Unit, index: usize) -> &'u str {
        unit.lines[index][self.places[index]]
            .text()
            .unwrap_or_default()
            .trim()
    }

    fn text(&self, unit: &Unit) -> String {
        let lines: Vec<&str> = (self.first..=self.last)
            .map(|index| self.line(unit, index))
            .collect();
        lines.join("\n")
    }

    fn fill(
        &self,
        unit: &Unit,
        target: &str,
        loose: bool,
        new: &mut Vec<(usize, usize, String)>,
    ) -> Result<(), Refusal> {
        let Class::Sign(board) = unit.class else {
            return Ok(());
        };
        let sources: Vec<&str> = (self.first..=self.last)
            .map(|index| self.line(unit, index))
            .collect();
        let lines = match fit_sign(board, &sources, target) {
            Some(lines) => lines,
            None if loose => spill_sign(board, target),
            None => return Err(board.too_long()),
        };
        let slots = unit.lines.len();
        let first = self.first.min(slots - lines.len());
        for index in 0..slots {
            let line = index
                .checked_sub(first)
                .and_then(|at| lines.get(at))
                .map_or("", String::as_str);
            if self.line(unit, index) != line {
                new.push((index, self.places[index], line.to_owned()));
            }
        }
        Ok(())
    }
}
