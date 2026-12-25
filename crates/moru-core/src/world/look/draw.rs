//! From what a visitor kept of a place to its look. The numbers here and in
//! the files beside are the game's own, read off its screens and renderers.

use std::collections::HashMap;
use std::ops::Range;

use super::fonts::Fonts;
use super::layout::{Letters, Origin, Paint};
use super::runs::{Run, Said, Style, Value, ValueKind};
use super::said::{Languages, LineAt};
use super::sketch::{Asked, Frame, Sketch, Sketches, Stands, Words};
use super::{Align, Document, Line, Look, Named, is_loose};
use crate::world::plan::Plan;
use crate::world::text::Answers;

pub(super) const BLACK: u32 = 0;
pub(super) const WHITE: u32 = 0xff_ffff;
pub(super) const GRAY: u32 = 0xaa_aaaa;
/// What a container is called in its window.
const WINDOW: u32 = 0x40_4040;
/// Half of a screen that is 1920 pixels wide, as the game scales it: a
/// tooltip over words takes no more.
const TOOLTIP: u32 = 240;
pub(super) const TOOLTIP_LINE: u32 = 10;

/// One place of a document that is to be seen.
pub(super) struct Drawing<'d> {
    pub plan: &'d Plan,
    pub languages: &'d Languages,
    pub fonts: &'d Fonts,
    /// As the map has it.
    pub document: &'d Document,
    /// Of the game the map is played in.
    pub version: i32,
    /// It is a chunk.
    pub region: bool,
    pub in_macro: bool,
    /// Which text was asked for, and by which number it was met; `None` for
    /// one that only asks for a translation.
    pub asked: Asked,
    pub number: Option<usize>,
    /// The language the map's own lines are read in.
    pub locale: &'d str,
    /// Translations of such lines.
    pub lines: Vec<(LineAt, String)>,
    /// Those with words in the look, in the order they were met.
    pub rows: Vec<Origin>,
}

/// A place in the document that is drawn, which may be a copy's, and the same
/// one in the map's.
#[derive(Clone, Copy)]
pub(super) struct Scene<'s> {
    place: usize,
    all: &'s [Sketch],
    own: &'s [Sketch],
    /// What the copy has instead of the map's own.
    pub answers: Option<&'s Answers>,
}

impl<'s> Scene<'s> {
    pub fn sketch(self) -> &'s Sketch {
        &self.all[self.place]
    }

    pub fn own(self) -> &'s Sketch {
        &self.own[self.place]
    }

    /// The one this is in.
    pub fn around(self) -> Option<&'s Sketch> {
        self.sketch().inside.map(|inside| &self.all[inside])
    }

    /// Every text of the place, and the map's own there.
    pub fn texts(self) -> impl Iterator<Item = (&'s Words, &'s Words)> {
        self.sketch().words.iter().zip(&self.own().words)
    }

    pub fn words(self, stands: Stands) -> Option<(&'s Words, &'s Words)> {
        self.texts().find(|(words, _)| words.stands == stands)
    }

    /// The words whose component starts at `at`, here or in a place inside.
    pub fn starting(self, at: usize) -> Option<(&'s Words, &'s Words)> {
        let mut places = self.all.iter().zip(self.own).skip(self.place);
        places.find_map(|(new, own)| {
            let mut words = new.words.iter().zip(&own.words);
            words.find(|(words, _)| words.at == at)
        })
    }

    /// Another place of the document.
    pub fn at(self, place: usize) -> Self {
        Scene { place, ..self }
    }
}

impl<'d> Drawing<'d> {
    /// The place that was asked for in a document with these `sketches` and
    /// `bytes`.
    pub fn look(&mut self, sketches: &Sketches, bytes: &[u8], answers: Option<&Answers>) -> Look {
        let own = &self.document.sketches().all;
        let Asked {
            place,
            words,
            hover,
        } = self.asked;
        // A translation may take a text away, and then no two are the same.
        let same = sketches.all.len() == own.len()
            && sketches.all[place].words.len() == own[place].words.len();
        let scene = Scene {
            place,
            all: if same { &sketches.all } else { own },
            own,
            answers,
        };
        let (words, own_words) = (&scene.sketch().words[words], &scene.own().words[words]);
        if let Some(runs) = hover.and_then(|hover| words.runs.hovers.get(hover)) {
            let origins = self.origins(words, own_words, answers);
            let mut letters = Letters::new(self.fonts);
            self.write(&mut letters, runs, &Paint::plain(WHITE), &origins, answers);
            return Look::Tooltip {
                width: TOOLTIP,
                line_height: TOOLTIP_LINE,
                lines: self.lines(&letters, TOOLTIP as f32),
            };
        }
        let white = Paint::plain(WHITE);
        match (&scene.sketch().frame, words.stands) {
            (Frame::Sign { id, back, dye }, _) => {
                let block = self.block(scene, bytes).unwrap_or_else(|| id.clone());
                self.sign(scene, &block, *back, dye)
            }
            (
                Frame::Book {
                    signed,
                    generation,
                    pages,
                },
                stands @ (Stands::Page(_) | Stands::Title | Stands::Author),
            ) => self.book(scene, stands, (*signed, *generation, *pages)),
            (
                Frame::Item {
                    id,
                    rarity,
                    enchanted,
                },
                Stands::Name
                | Stands::ItemName
                | Stands::Owner
                | Stands::Description
                | Stands::Modifier
                | Stands::Line(_),
            ) => self.item(scene, id, (rarity.as_deref(), *enchanted)),
            // A mannequin has another line below its name.
            (
                Frame::Thing { id, .. },
                stands @ (Stands::Name | Stands::Window | Stands::Display),
            ) if stands != Stands::Display || id == "mannequin" => {
                let (of, color) = match stands {
                    Stands::Window => (Named::Container, WINDOW),
                    _ => (Named::Entity, WHITE),
                };
                let letters = self.letters(words, own_words, &Paint::plain(color), answers);
                Look::Name {
                    of,
                    id: some(id),
                    line: self.line(&letters),
                }
            }
            (Frame::Map, _) => {
                let letters = self.letters(words, own_words, &white, answers);
                Look::Name {
                    of: Named::Map,
                    id: some("filled_map"),
                    line: self.line(&letters),
                }
            }
            (Frame::Thing { panel, .. }, Stands::Display) => {
                let letters = self.letters(words, own_words, &white, answers);
                self.display(&letters, panel)
            }
            (Frame::Message { .. }, _) => self.message(scene, (words, own_words), bytes),
            (Frame::Bar { color, overlay }, _) => {
                let letters = self.letters(words, own_words, &white, answers);
                self.boss_bar(&letters, color.clone(), overlay.clone())
            }
            (Frame::Board(board), _) => match &scene.own().frame {
                Frame::Board(own) => self.board(scene, (board, own), words.at),
                _ => unreachable!("the same place of the same file"),
            },
            (Frame::Dialog(dialog), _) => self.dialog(scene, dialog, words.at),
            (Frame::Advancement(shown), _) => self.advancement(scene, shown),
            (Frame::Alone, _) => {
                let mut letters = Letters::new(self.fonts);
                for (words, own) in scene.texts() {
                    let origins = self.origins(words, own, answers);
                    self.write(&mut letters, &words.runs.shown, &white, &origins, answers);
                }
                self.text(&letters)
            }
            _ => {
                let letters = self.letters(words, own_words, &white, answers);
                self.text(&letters)
            }
        }
    }

    pub(super) fn text(&mut self, letters: &Letters<'_>) -> Look {
        Look::Text {
            lines: self.lines(letters, f32::INFINITY),
        }
    }

    // --- words --------------------------------------------------------------------

    /// The row of each piece, by where it starts.
    pub(super) fn origins(
        &self,
        words: &Words,
        own: &Words,
        answers: Option<&Answers>,
    ) -> HashMap<usize, Origin> {
        let mut origins = HashMap::new();
        for (flow, (pieces, number)) in words.pieces.iter().zip(&own.sites).enumerate() {
            let Some(site) = number.and_then(|number| self.document.site(number)) else {
                continue;
            };
            let loose = is_loose(site);
            let answer = answers.and_then(|answers| answers.of(&site.unit, site.id, loose));
            let line = match own.stands {
                Stands::Line(line) if flow == 0 => line,
                _ => 0,
            };
            let rows = self
                .plan
                .origins(&site.unit, site.id, loose, answer.as_ref());
            let rows = rows.into_iter().nth(line).unwrap_or_default();
            // Who has a score is in no unit, but in a row all the same.
            let asked = (*number == self.number).then_some(self.rows[0]);
            let asked = asked.filter(|_| rows.iter().all(Option::is_none));
            for (start, row) in pieces.iter().zip(rows) {
                let row = row.map(Origin::Row).or(asked);
                origins.extend(row.map(|row| (*start, row)));
            }
        }
        origins
    }

    /// The words on their way to being lines, as they look on `paint`.
    pub(super) fn letters(
        &self,
        words: &Words,
        own: &Words,
        paint: &Paint,
        answers: Option<&Answers>,
    ) -> Letters<'d> {
        let mut letters = Letters::new(self.fonts);
        let origins = self.origins(words, own, answers);
        self.write(&mut letters, &words.runs.shown, paint, &origins, answers);
        letters
    }

    /// The words that start at `at`, when there are any, after `letters`.
    pub(super) fn put(
        &self,
        letters: &mut Letters<'_>,
        scene: Scene<'_>,
        at: Option<usize>,
        paint: &Paint,
    ) {
        if let Some((words, own)) = at.and_then(|at| scene.starting(at)) {
            let origins = self.origins(words, own, scene.answers);
            self.write(letters, &words.runs.shown, paint, &origins, scene.answers);
        }
    }

    pub(super) fn write(
        &self,
        letters: &mut Letters<'_>,
        runs: &[Run],
        around: &Paint,
        origins: &HashMap<usize, Origin>,
        answers: Option<&Answers>,
    ) {
        for run in runs {
            let paint = around.styled(&run.style);
            let row = origins.get(&run.at).copied();
            match &run.said {
                Said::Words(text) => letters.words(text, &paint, row, self.in_macro),
                Said::Value(value) => {
                    letters.piece(stand_in(value), &paint, row, Some(value.clone()));
                }
                Said::Translation {
                    key,
                    fallback,
                    with,
                } => {
                    let value = Value {
                        kind: ValueKind::Translation,
                        name: key.clone(),
                    };
                    let (pattern, row, value) = match (self.said(key, answers.is_some()), fallback)
                    {
                        (Some((text, Some(line))), _) => (text, Some(line), None),
                        (Some((text, None)), _) => (text, row, Some(value)),
                        (None, Some((text, at))) => (text.as_str(), origins.get(at).copied(), None),
                        (None, None) => (key.as_str(), row, Some(value)),
                    };
                    for part in filled(pattern, with.len()) {
                        match part {
                            Filled::Text(text) if value.is_some() => {
                                letters.piece(text, &paint, row, value.clone());
                            }
                            Filled::Text(text) => {
                                letters.words(text, &paint, row, self.in_macro);
                            }
                            Filled::Argument(n) => {
                                self.write(letters, &with[n], around, origins, answers);
                            }
                        }
                    }
                }
            }
        }
    }

    /// What the game puts there for `key`, and the line of the map's that is,
    /// when it is one: in the language of the map, or as it is `translated`.
    pub(super) fn said(&self, key: &str, translated: bool) -> Option<(&str, Option<Origin>)> {
        let Languages { target, .. } = self.languages;
        let own = self.languages.find(self.locale, key);
        let line = own.map(Origin::Line);
        if translated {
            let mut lines = self.lines.iter();
            if let Some((_, text)) = lines.find(|(line, _)| Some(*line) == own) {
                return Some((text.as_str(), line));
            }
            if let Some(theirs) = self.languages.find(target, key) {
                return Some((self.languages.line(theirs).2, line));
            }
        }
        if let Some(own) = own {
            return Some((self.languages.line(own).2, line));
        }
        let locale = if translated { target } else { self.locale };
        let games = self.languages.games(locale, key)?;
        Some((games, None))
    }

    /// The game's own words for `key`, or the map's instead.
    pub(super) fn translation(
        &self,
        letters: &mut Letters<'_>,
        key: &str,
        paint: &Paint,
        answers: Option<&Answers>,
    ) {
        let run = Run {
            said: Said::Translation {
                key: key.to_owned(),
                fallback: None,
                with: Vec::new(),
            },
            style: Style::default(),
            at: usize::MAX,
        };
        self.write(letters, &[run], paint, &HashMap::new(), answers);
    }

    // --- lines --------------------------------------------------------------------

    /// All the lines `letters` take in a room, from its left end.
    pub(super) fn lines(&mut self, letters: &Letters<'_>, room: f32) -> Vec<Line> {
        self.lines_from(letters, room, |_, _| Some(0.0))
    }

    /// [`Self::lines`], each from where `start` puts it by its letters and
    /// whether it goes on with the one before.
    pub(super) fn lines_from(
        &mut self,
        letters: &Letters<'_>,
        room: f32,
        start: impl Fn(Range<usize>, bool) -> Option<f32>,
    ) -> Vec<Line> {
        let lines = letters.split(room).into_iter();
        let rows = &mut self.rows;
        let line = |(range, goes_on): (Range<usize>, bool)| {
            let x = start(range.clone(), goes_on);
            letters.line(range, x, &mut |row| index(rows, row))
        };
        lines.map(line).collect()
    }

    /// [`Self::lines`] in a box as wide as the widest of them.
    pub(super) fn aligned(&mut self, letters: &Letters<'_>, room: u32, align: Align) -> Vec<Line> {
        let room = room as f32;
        let lines = letters.split(room).into_iter();
        let widths = lines.map(|(range, _)| letters.width(range).ceil());
        let widest = widths.fold(0.0, f32::max);
        let known = letters.is_known(0..letters.len());
        self.lines_from(letters, room, |range, _| {
            let free = widest - letters.width(range).ceil();
            match align {
                Align::Left => Some(0.0),
                Align::Center => known.then_some(free / 2.0),
                Align::Right => known.then_some(free),
            }
        })
    }

    /// `letters` on one line, whatever they take.
    pub(super) fn line(&mut self, letters: &Letters<'_>) -> Line {
        self.line_at(letters, Some(0.0))
    }

    /// [`Self::line`] from `x` on.
    pub(super) fn line_at(&mut self, letters: &Letters<'_>, x: Option<f32>) -> Line {
        let rows = &mut self.rows;
        letters.line(0..letters.len(), x, &mut |row| index(rows, row))
    }
}

/// A piece of what a translation says.
pub(super) enum Filled<'p> {
    Text(&'p str),
    /// The argument that goes there.
    Argument(usize),
}

/// `pattern` with its `%s` and `%1$s` for one of `count` arguments each.
/// Anything else after a `%` makes the game show it as it is.
pub(super) fn filled(pattern: &str, count: usize) -> Vec<Filled<'_>> {
    let mut parts = Vec::new();
    let (mut start, mut next) = (0, 0);
    let mut chars = pattern.char_indices();
    while let Some((at, c)) = chars.next() {
        if c != '%' {
            continue;
        }
        let rest = &pattern[at + 1..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let numbered = rest[digits..].strip_prefix('$').filter(|_| digits > 0);
        let (kind, argument) = match numbered {
            Some(kind) => (kind, rest[..digits].parse().unwrap_or(0)),
            None => {
                next += usize::from(rest.starts_with('s'));
                (rest, next)
            }
        };
        let end = at + 1 + (rest.len() - kind.len()) + 1;
        let text = &pattern[start..at];
        match kind.chars().next() {
            Some('%') => parts.extend([Filled::Text(text), Filled::Text("%")]),
            Some('s') if (1..=count).contains(&argument) => {
                parts.extend([Filled::Text(text), Filled::Argument(argument - 1)]);
            }
            _ => return vec![Filled::Text(pattern)],
        }
        start = end;
        while chars.clone().next().is_some_and(|(at, _)| at < end) {
            chars.next();
        }
    }
    parts.push(Filled::Text(&pattern[start..]));
    parts
}

/// `id`, when anything says it.
pub(super) fn some(id: &str) -> Option<String> {
    (!id.is_empty()).then(|| id.to_owned())
}

/// The number of `row` in the look, which it gets when it is new.
pub(super) fn index(rows: &mut Vec<Origin>, row: Origin) -> usize {
    let known = rows.iter().position(|known| *known == row);
    known.unwrap_or_else(|| {
        rows.push(row);
        rows.len() - 1
    })
}

/// The keys of a player who never changed them.
const KEYS: [(&str, &str); 20] = [
    ("key.advancements", "L"),
    ("key.attack", "Left Button"),
    ("key.back", "S"),
    ("key.chat", "T"),
    ("key.command", "/"),
    ("key.drop", "Q"),
    ("key.forward", "W"),
    ("key.inventory", "E"),
    ("key.jump", "Space"),
    ("key.left", "A"),
    ("key.pickItem", "Middle Button"),
    ("key.playerlist", "Tab"),
    ("key.right", "D"),
    ("key.screenshot", "F2"),
    ("key.sneak", "Left Shift"),
    ("key.socialInteractions", "P"),
    ("key.sprint", "Left Control"),
    ("key.swapOffhand", "F"),
    ("key.togglePerspective", "F5"),
    ("key.use", "Right Button"),
];

/// What stands for a value, as wide as it often is.
fn stand_in(value: &Value) -> &str {
    let name = value.name.as_str();
    match value.kind {
        ValueKind::Score => "0",
        ValueKind::Nbt => {
            let last = name.rsplit('.').next().unwrap_or(name);
            last.split('[').next().unwrap_or(last)
        }
        ValueKind::Key => {
            let usual = KEYS.iter().find(|(key, _)| *key == name);
            usual.map_or_else(
                || name.strip_prefix("key.hotbar.").unwrap_or(name),
                |(_, usual)| usual,
            )
        }
        _ => name,
    }
}
