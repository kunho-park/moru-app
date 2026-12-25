//! Letters with their widths, and the lines the game makes of them: broken at
//! the last space before the room ends, or inside a word that has the line to
//! itself. The space a line is broken at is on neither.

use std::ops::Range;
use std::sync::Arc;

use super::fonts::Fonts;
use super::runs::{COLORS, Style, Value, argument};
use super::said::LineAt;
use super::{Line, Span};
use crate::world::plan::RowId;

/// Where words are from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    Row(RowId),
    /// The map's resource pack.
    Line(LineAt),
}

/// How a letter looks, all told.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Paint {
    pub color: u32,
    pub bold: bool,
    pub italic: bool,
    pub underlined: bool,
    pub strikethrough: bool,
    pub obfuscated: bool,
    pub font: Option<Arc<str>>,
}

impl Paint {
    pub fn plain(color: u32) -> Self {
        Paint {
            color,
            bold: false,
            italic: false,
            underlined: false,
            strikethrough: false,
            obfuscated: false,
            font: None,
        }
    }

    pub fn italic(color: u32) -> Self {
        Paint {
            italic: true,
            ..Paint::plain(color)
        }
    }

    pub fn styled(&self, style: &Style) -> Self {
        Paint {
            color: style.color.unwrap_or(self.color),
            bold: style.bold.unwrap_or(self.bold),
            italic: style.italic.unwrap_or(self.italic),
            underlined: style.underlined.unwrap_or(self.underlined),
            strikethrough: style.strikethrough.unwrap_or(self.strikethrough),
            obfuscated: style.obfuscated.unwrap_or(self.obfuscated),
            font: style.font.clone().or_else(|| self.font.clone()),
        }
    }

    /// After the code `§` and `code`, where `own` is what `§r` goes back to.
    fn after(mut self, code: char, own: &Paint) -> Self {
        let code = code.to_ascii_lowercase();
        match code {
            'k' => self.obfuscated = true,
            'l' => self.bold = true,
            'm' => self.strikethrough = true,
            'n' => self.underlined = true,
            'o' => self.italic = true,
            'r' => return own.clone(),
            _ => {
                if let Some(color) = code.to_digit(16) {
                    let font = self.font;
                    self = Paint::plain(COLORS[color as usize].1);
                    self.font = font;
                }
            }
        }
        self
    }
}

/// What the letters of a piece have in common.
struct Piece {
    paint: Paint,
    row: Option<Origin>,
    value: Option<Value>,
    /// Nobody knows how wide its letters are: it is in a font of the map's
    /// that can't be measured.
    unknown: bool,
}

struct Letter {
    c: char,
    /// In a font that can't be measured, as wide as in the game's own.
    width: f32,
    piece: usize,
}

fn width_of(letters: &[Letter]) -> f32 {
    letters.iter().fold(0.0, |all, letter| all + letter.width)
}

/// A text on its way to being lines.
pub(super) struct Letters<'f> {
    fonts: &'f Fonts,
    letters: Vec<Letter>,
    pieces: Vec<Piece>,
}

impl<'f> Letters<'f> {
    pub fn new(fonts: &'f Fonts) -> Self {
        Letters {
            fonts,
            letters: Vec::new(),
            pieces: Vec::new(),
        }
    }

    /// Words of `row`, whose format codes start from `paint`. In a macro
    /// `$(name)` is what someone calls it with.
    pub fn words(&mut self, text: &str, paint: &Paint, row: Option<Origin>, in_macro: bool) {
        let mut now = paint.clone();
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest
                .find('§')
                .into_iter()
                .chain(rest.find("$(").filter(|_| in_macro))
                .min()
                .unwrap_or(rest.len());
            self.piece(&rest[..end], &now, row, None);
            rest = &rest[end..];
            if let Some(code) = rest.strip_prefix('§') {
                let mut code = code.chars();
                if let Some(code) = code.next() {
                    now = now.after(code, paint);
                }
                rest = code.as_str();
            } else if let Some(close) = rest.find(')') {
                let name = argument(&rest[..=close]).unwrap_or_default();
                let value = Value {
                    kind: super::ValueKind::Argument,
                    name: name.to_owned(),
                };
                self.piece(name, &now, row, Some(value));
                rest = &rest[close + 1..];
            } else {
                self.piece(rest, &now, row, None);
                rest = "";
            }
        }
    }

    /// `text` in one look: words of a row, or what stands for a value.
    pub fn piece(&mut self, text: &str, paint: &Paint, row: Option<Origin>, value: Option<Value>) {
        if text.is_empty() {
            return;
        }
        let piece = self.pieces.len();
        let mut unknown = false;
        for c in text.chars() {
            let (width, known) = self.fonts.width(paint.font.as_deref(), c, paint.bold);
            unknown |= !known;
            self.letters.push(Letter { c, width, piece });
        }
        self.pieces.push(Piece {
            paint: paint.clone(),
            row,
            value,
            unknown,
        });
    }

    /// Pixels the letters of `range` take on one line.
    pub fn width(&self, range: Range<usize>) -> f32 {
        width_of(&self.letters[range])
    }

    /// Whether all of `range` can be measured.
    pub fn is_known(&self, range: Range<usize>) -> bool {
        let mut letters = self.letters[range].iter();
        letters.all(|letter| !self.pieces[letter.piece].unknown)
    }

    /// Where each line of `room` pixels begins and ends, without the space or
    /// the break it ends with, and whether it goes on with the one before.
    pub fn split(&self, room: f32) -> Vec<(Range<usize>, bool)> {
        let mut lines = Vec::new();
        let mut start = 0;
        let mut goes_on = false;
        'lines: while start < self.letters.len() {
            let (mut width, mut space, mut begun) = (0.0, None, false);
            for (at, letter) in self.letters.iter().enumerate().skip(start) {
                if letter.c == '\n' {
                    lines.push((start..at, goes_on));
                    goes_on = false;
                    start = at + 1;
                    if start == self.letters.len() {
                        lines.push((start..start, goes_on));
                    }
                    continue 'lines;
                }
                if letter.c == ' ' {
                    space = Some(at);
                }
                width += letter.width;
                if begun && width > room {
                    let end = space.unwrap_or(at);
                    lines.push((start..end, goes_on));
                    goes_on = true;
                    start = end + usize::from(space.is_some());
                    continue 'lines;
                }
                begun |= letter.width != 0.0;
            }
            lines.push((start..self.letters.len(), goes_on));
            break;
        }
        lines
    }

    /// The letters of `range` as a line that begins at `x`. `row_of` gives a
    /// row its number in the look.
    pub fn line(
        &self,
        range: Range<usize>,
        x: Option<f32>,
        row_of: &mut dyn FnMut(Origin) -> usize,
    ) -> Line {
        let known = self.is_known(range.clone());
        Line {
            width: known.then(|| self.width(range.clone())),
            spans: self.spans(range, x, row_of),
            cut: Vec::new(),
        }
    }

    /// The spans of `range` from `x` on.
    pub fn spans(
        &self,
        range: Range<usize>,
        mut x: Option<f32>,
        row_of: &mut dyn FnMut(Origin) -> usize,
    ) -> Vec<Span> {
        let mut spans = Vec::new();
        for letters in self.letters[range].chunk_by(|a, b| a.piece == b.piece) {
            let Piece {
                paint,
                row,
                value,
                unknown,
            } = &self.pieces[letters[0].piece];
            let width = (!unknown).then(|| width_of(letters));
            spans.push(Span {
                text: letters.iter().map(|letter| letter.c).collect(),
                color: format!("#{:06x}", paint.color),
                bold: paint.bold,
                italic: paint.italic,
                underlined: paint.underlined,
                strikethrough: paint.strikethrough,
                obfuscated: paint.obfuscated,
                font: paint.font.as_deref().map(str::to_owned),
                x,
                width,
                row: row.map(&mut *row_of),
                value: value.clone(),
            });
            x = x.zip(width).map(|(x, width)| x + width);
        }
        spans
    }

    pub fn len(&self) -> usize {
        self.letters.len()
    }
}
