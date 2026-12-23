//! From the pieces of a component to the texts a person would translate, and
//! back. A message in three colours is one sentence, so it is one row, with
//! marks where its pieces meet: `Find the <2>Golden Key<3> in %1$s!`

use std::borrow::Cow;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use super::text::{
    Answer, Board, Class, Refusal, Unit, check, fit_sign, same_lines, speaker, worded,
};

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

    pub fn text(&self) -> Option<&str> {
        match self {
            Part::Text { text, .. } => Some(text),
            Part::Value => None,
        }
    }
}

/// `<2>` begins the second piece with text, `<click:2>` one that does
/// something, and `%1$s` stands for a value.
static USUAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(?:(?:click|hover):)?\d+>|%\d+\$s").expect("a valid pattern"));
/// What marks a message that has such things in its own words, as a menu may:
/// `<1> Easy <2> Hard`.
static OTHER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<_(?:(?:click|hover|value):)?\d+>").expect("a valid pattern"));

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
}

/// How a line's text is spread over its parts.
struct Line {
    index: usize,
    /// What stays around it: white space, a speaker.
    lead: String,
    trail: String,
    /// The parts that have text, in the order the marks count them.
    places: Vec<usize>,
    /// Each letter has a colour of its own, so there are no marks and any
    /// text can be dealt out among them.
    letters: bool,
}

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
                    places: vec![part],
                    letters: false,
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
        self.values > 0
            || lines
                .iter()
                .any(|(line, _)| !line.letters && line.places.len() > 1)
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
            letters: false,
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
        let short = texts
            .iter()
            .filter(|text| text.chars().count() <= 2)
            .count();
        line.letters = skip == 0
            && texts.len() == shown.len()
            && texts.len() >= 4
            && short * 4 >= texts.len() * 3;
        let many = shown.len() > 1 && !line.letters;
        let mut text = String::new();
        let mut after_text = false;
        for (n, &at) in shown.iter().enumerate() {
            let Part::Text { event, .. } = &parts[at] else {
                text.push_str(&marks.value());
                after_text = false;
                continue;
            };
            marks.texts += 1;
            let apart = event.is_some() || after_text || (n == 0 && before_value && !whole);
            if many && apart {
                text.push_str(&marks.text(*event));
            }
            text.push_str(own(at).unwrap_or_default());
            line.places.push(at);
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

    /// What its parts become when its text `source` becomes `target`. `marks`
    /// are the ones its row has, when it has any.
    fn fill(
        &self,
        marks: Option<&Regex>,
        source: &str,
        target: &str,
    ) -> Result<Vec<(usize, String)>, Refusal> {
        if self.letters {
            let letters: Vec<char> = [&self.lead, target, &self.trail]
                .into_iter()
                .flat_map(str::chars)
                .collect();
            let dealt = |n: usize| n * letters.len() / self.places.len();
            return Ok(self
                .places
                .iter()
                .enumerate()
                .map(|(n, &part)| (part, letters[dealt(n)..dealt(n + 1)].iter().collect()))
                .collect());
        }
        let texts = match (self.places.as_slice(), marks) {
            (_, Some(marks)) => split(marks, source, target)?,
            ([], None) => Vec::new(),
            (_, None) => vec![Cow::Borrowed(target)],
        };
        let last = texts.len().saturating_sub(1);
        Ok(self
            .places
            .iter()
            .zip(texts)
            .enumerate()
            .map(|(n, (&part, text))| {
                let lead = if n == 0 { self.lead.as_str() } else { "" };
                let trail = if n == last { self.trail.as_str() } else { "" };
                (part, format!("{lead}{text}{trail}"))
            })
            .collect())
    }
}

/// The texts between the marks of `target`, for each piece `source` has.
/// `marks` are the kind the whole row has, which one line alone can't tell.
fn split<'t>(marks: &Regex, source: &str, target: &'t str) -> Result<Vec<Cow<'t, str>>, Refusal> {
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
    let value = |mark: &str| mark.starts_with('%') || mark.starts_with("<_value");
    let event = |mark: &str| mark.contains("click:") || mark.contains("hover:");
    let ((marks, own), (theirs, new)) = (between(marks, source), between(marks, target));
    if marks != theirs {
        return Err(Refusal::Order);
    }
    let mut texts = Vec::with_capacity(new.len());
    let mut before = "";
    for (at, (own, new)) in own.into_iter().zip(new).enumerate() {
        let mark = at.checked_sub(1).map(|at| marks[at]);
        if own.is_empty() && mark.is_none_or(value) {
            // Two values in a row, nothing before the first one, or a line
            // with nothing at all.
            if at == 0 && marks.first().is_some_and(|mark| !value(mark)) {
                before = new;
            } else if !new.trim().is_empty() {
                return Err(Refusal::NoPlace);
            }
            continue;
        }
        // Words before the mark of the first piece can only be that piece's.
        let new = match std::mem::take(&mut before) {
            "" => Cow::Borrowed(new),
            before => Cow::Owned(format!("{before}{new}")),
        };
        if mark.is_some_and(event) && new.trim().is_empty() && !own.trim().is_empty() {
            return Err(Refusal::Event);
        }
        texts.push(new);
    }
    Ok(texts)
}

/// `text` with quotes that end no string: a macro puts it into a command as
/// it is, inside either kind. Those the source has are fine there.
fn curled(source: &str, text: String) -> String {
    if !text.contains(['"', '\'']) {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        let opens = out
            .chars()
            .next_back()
            .is_none_or(|before| before.is_whitespace() || "([{<“‘".contains(before));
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
            said: None,
            form: Form::Lines(lines),
        }
    }

    /// Whether there is something to translate.
    pub fn worded(&self) -> bool {
        worded(&visible(&self.text))
    }

    pub fn speaker(&self) -> Option<&str> {
        self.said.as_ref().map(|said| said.name.as_str())
    }

    /// Put `target` where `source`, its row's text, was.
    pub fn fill(
        &self,
        unit: &Unit,
        source: &str,
        target: &str,
        answer: &mut Answer,
    ) -> Result<(), Refusal> {
        if let Some(refusal) = refuse(unit.class, self.styled, source, target) {
            return Err(refusal);
        }
        let mut new = Vec::new();
        match &self.form {
            Form::Face(face) => face.fill(unit, target, &mut new)?,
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
                    let filled = line.fill(marks, source, target)?;
                    new.extend(
                        filled
                            .into_iter()
                            .map(|(part, text)| (line.index, part, text)),
                    );
                }
            }
        }
        for (line, part, mut text) in new {
            let old = unit.lines[line][part].text().unwrap_or_default();
            if unit.class == Class::Kept {
                text = curled(old, text);
            }
            if old != text && !(old.trim().is_empty() && text.trim().is_empty()) {
                answer[line][part] = Some(text);
            }
        }
        Ok(())
    }

    /// Call the speaker `name`, whatever became of what is said.
    pub fn address(&self, unit: &Unit, name: &str, answer: &mut Answer) {
        let Some(said) = &self.said else { return };
        let old = unit.lines[0][said.part].text().unwrap_or_default();
        let new = &mut answer[0][said.part];
        let head = said.before.len() + said.name.len() + said.between.len();
        let line = &new.as_deref().unwrap_or(old)[head..];
        *new = Some(format!("{}{name}{}{line}", said.before, said.between));
    }
}

/// Why a row's translation can't go back where its source was.
pub(super) fn refuse(class: Class, styled: bool, source: &str, text: &str) -> Option<Refusal> {
    if !styled {
        return match class {
            Class::Sign(board) => check_face(board, source, text),
            class => check(class, source, text),
        };
    }
    let marks = marks_of(source);
    let (own, new) = (visible(source), marks.replace_all(text, ""));
    if !matches!(class, Class::Sign(_) | Class::Lore) {
        return split(marks, source, text)
            .err()
            .or_else(|| check(class, &own, &new));
    }
    if !same_lines(&own, &new) {
        return Some(Refusal::Lines(source.split('\n').count()));
    }
    let lines = source.split('\n').zip(text.split('\n'));
    let pieces = lines
        .clone()
        .find_map(|(source, text)| split(marks, source, text).err());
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
    if fit_sign(board, sources.len().max(4), &sources, text).is_none() {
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
        new: &mut Vec<(usize, usize, String)>,
    ) -> Result<(), Refusal> {
        let Class::Sign(board) = unit.class else {
            return Ok(());
        };
        let slots = unit.lines.len();
        let sources: Vec<&str> = (self.first..=self.last)
            .map(|index| self.line(unit, index))
            .collect();
        let lines = fit_sign(board, slots, &sources, target).ok_or(board.too_long())?;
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
