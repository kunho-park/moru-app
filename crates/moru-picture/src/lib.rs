//! Lettering in pictures. Somebody read a picture and told where its words
//! are and how they look; here the old letters go, what was behind them comes
//! back, and the same words in another language take their place and look.
//!
//! Nothing here knows what the picture is for, reads a file or asks a model.

mod alone;
mod art;
mod block;
mod colour;
mod doubt;
mod draw;
mod fill;
mod find;
mod fonts;
mod frame;
mod label;
mod line;
mod mask;
mod near;
mod set;
mod settle;
#[cfg(test)]
mod tests;
mod view;

use serde::{Deserialize, Serialize};

pub use colour::Colour;
pub use fonts::{BadFont, Fonts};

/// Straight RGBA, row by row from the top left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

impl Image {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        self.pixels[(y * self.width + x) as usize]
    }

    fn at_mut(&mut self, x: u32, y: u32) -> &mut [u8; 4] {
        &mut self.pixels[(y * self.width + x) as usize]
    }

    /// The part something is to be seen in: left, top, right and bottom, the
    /// last two not included.
    pub fn seen(&self) -> [u32; 4] {
        let mut seen = [self.width, self.height, 0, 0];
        for (y, row) in (0..).zip(self.pixels.chunks(self.width.max(1) as usize)) {
            let solid = |pixel: &[u8; 4]| pixel[3] > 0;
            if let (Some(first), Some(last)) =
                (row.iter().position(solid), row.iter().rposition(solid))
            {
                let [left, top, right, _] = seen;
                seen = [
                    left.min(first as u32),
                    top.min(y),
                    right.max(last as u32 + 1),
                    y + 1,
                ];
            }
        }
        seen
    }
}

/// What somebody read in a picture.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// What the picture shows, in a few words.
    #[serde(default)]
    pub about: String,
    pub pieces: Vec<Piece>,
}

/// Lettering of one look: a heading, a paragraph, a name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    /// As written, with the picture's own line breaks.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Left, top, right and bottom in thousandths of the picture. A tilted
    /// piece is measured upright, turned about its middle.
    #[serde(rename = "box")]
    pub bounds: [f32; 4],
    /// Degrees counter-clockwise.
    #[serde(default)]
    pub angle: f32,
    #[serde(default)]
    pub align: Align,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub face: Face,
    #[serde(default)]
    pub weight: Weight,
    pub color: Colour,
    /// A line around the letters.
    #[serde(default)]
    pub outline: Option<Colour>,
    /// A shadow, or the side of raised letters.
    #[serde(default)]
    pub depth: Option<Colour>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// What a piece is, which decides whether it is translated at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Words,
    /// A title as a logo.
    Title,
    /// Somebody's or something's name.
    Name,
    /// Something to type or to look up as it is.
    Code,
    Number,
    /// Nobody is sure what it says, so it stays.
    Unsure,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Face {
    /// Letters made of visible squares.
    Pixel,
    #[default]
    Sans,
    Condensed,
    Rounded,
    Serif,
    Blackletter,
    /// Thin handwriting.
    Hand,
    Brush,
    /// Fat display letters.
    Block,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weight {
    #[default]
    Regular,
    Bold,
    Black,
}

/// The closest colour a picture may have to one it should.
pub type Nearest<'a> = &'a dyn Fn([u8; 3]) -> [u8; 3];

/// The picture somebody read, and what it may become.
pub struct Canvas<'a> {
    pub image: &'a Image,
    /// The same picture without its lettering, when there is one: it knows
    /// better what is behind the letters.
    pub plate: Option<&'a Image>,
    /// For a picture of few colours, where a pixel is also seen or not.
    pub nearest: Option<Nearest<'a>>,
    /// Whether single pixels show, as on a map in the game.
    pub coarse: bool,
}

/// What became of a piece.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// Nothing was asked for it.
    Kept,
    /// Set `height` pixels high; `tight` when that is hard to read.
    Set { height: f32, tight: bool },
    /// Its letters were not where it was said to be.
    NotFound,
    /// No font at hand has its letters.
    NoFont,
    /// Its letters have more colours than new ones could.
    Colours,
    /// Its letters can't be told from what they stand on, and some of either
    /// would go or stay with the other.
    Unclear,
    /// New letters would hardly be seen.
    Faint,
    /// It could be set, but a line it is read with stays as it was.
    Beside,
}

/// The picture with each piece that has a text in `texts` set anew, and what
/// became of every piece.
pub fn redraw(
    canvas: &Canvas<'_>,
    reading: &Reading,
    texts: &[Option<&str>],
    fonts: &mut Fonts,
) -> (Image, Vec<Outcome>) {
    set::redraw(canvas, reading, texts, fonts)
}

/// All that [`redraw`] needs to know of an old text, how many lines and letters
/// it has: every letter is an `x`.
pub fn redacted(text: &str) -> String {
    let hidden = |c: char| if c.is_alphanumeric() { 'x' } else { c };
    text.chars().map(hidden).collect()
}

/// Whether two texts have the same letters, whatever signs, spaces and capitals
/// they have. A new text that is the same as the old one is not set: the old
/// letters look best.
pub fn is_same(one: &str, other: &str) -> bool {
    fn letters(text: &str) -> impl Iterator<Item = char> {
        let letters = text.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase)
    }
    letters(one).eq(letters(other))
}

/// A number for each of `pieces` in a picture of that size, the same for those
/// of one block: the lines of a list, a heading and what is right below it.
/// Half of it in another language would look broken.
pub fn blocks(width: u32, height: u32, pieces: &[Piece]) -> Vec<usize> {
    block::blocks((width, height), pieces)
}

/// Put right where `reading` says its pieces are, by the letters that are
/// there. A piece without any goes. Tells how many had theirs about where it
/// said and as large: only a few do when it counts its boxes in another way.
pub fn settle(image: &Image, reading: &mut Reading) -> usize {
    settle::settle(image, reading)
}

/// About how many letters of a full-width script fit into a piece's lines
/// before they get hard to read, and how many lines.
pub fn room(width: u32, height: u32, piece: &Piece, coarse: bool) -> (usize, usize) {
    set::room(width, height, piece, coarse)
}
