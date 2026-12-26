//! How the lettering of a picture is drawn in another language, for whoever
//! has the picture. moru makes a [`Recipe`] of what was read in it and of the
//! translation. With that and the same fonts anybody gets the picture moru
//! made, and nothing of it has to be passed on.

mod catalogue;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use moru_core::textures::Rgba;
use moru_picture::{Canvas, Fonts, Image, Outcome, Piece, Reading, is_same, redacted, redraw};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use catalogue::{Catalogue, Font, Look, Wanted};

/// No picture that is wider or higher has a recipe: a game draws it while
/// somebody plays.
pub const MAX_SIDE: u32 = 4096;
pub const MAX_PIECES: usize = 200;

/// What to draw into one picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    /// The [`hash`] of the only file it is for.
    pub of: String,
    /// Whether single pixels show.
    #[serde(default)]
    pub coarse: bool,
    pub pieces: Vec<Step>,
}

/// A piece of lettering as it will be.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// The old text without its letters, see [`redacted`].
    pub was: String,
    /// Its `text` is the new one: none for a piece that stays, and the same as
    /// `was` where the translation is the same as the original.
    #[serde(flatten)]
    pub new: Piece,
}

impl Step {
    /// The text it gets, if any.
    fn text(&self) -> Option<&str> {
        Some(self.new.text.as_str()).filter(|text| !text.is_empty())
    }
}

impl Recipe {
    /// For the file `png`: what was read in it, and the new text of each piece
    /// that gets one.
    pub fn new(png: &[u8], coarse: bool, reading: &Reading, texts: &[Option<&str>]) -> Self {
        let step = |(piece, text): (&Piece, &Option<&str>)| {
            let was = redacted(&piece.text);
            let text = match text {
                Some(text) if is_same(text, &piece.text) => was.clone(),
                Some(text) => (*text).to_owned(),
                None => String::new(),
            };
            let new = Piece {
                text,
                ..piece.clone()
            };
            Step { was, new }
        };
        Recipe {
            of: hash(png),
            coarse,
            pieces: reading.pieces.iter().zip(texts).map(step).collect(),
        }
    }

    /// The fonts for its new texts.
    pub fn fonts(&self, catalogue: &'static Catalogue) -> Vec<Wanted> {
        let is_set = |step: &&Step| step.text().is_some_and(|text| text != step.was);
        let set = self.pieces.iter().filter(is_set);
        let looks = set.map(|step| Look::of(&step.new, self.coarse));
        Wanted::all(catalogue, looks)
    }

    /// `old` with the new texts, and what became of each piece.
    pub fn draw(&self, old: &Image, fonts: &mut Fonts) -> (Image, Vec<Outcome>) {
        let old_piece = |Step { was, new }: &Step| Piece {
            text: was.clone(),
            ..new.clone()
        };
        let reading = Reading {
            about: String::new(),
            pieces: self.pieces.iter().map(old_piece).collect(),
        };
        let texts: Vec<_> = self.pieces.iter().map(Step::text).collect();
        let canvas = Canvas {
            image: old,
            plate: None,
            nearest: None,
            coarse: self.coarse,
        };
        redraw(&canvas, &reading, &texts, fonts)
    }
}

/// Whether all new texts are in the picture.
pub fn is_whole(outcomes: &[Outcome]) -> bool {
    let is_done = |outcome: &Outcome| matches!(outcome, Outcome::Set { .. } | Outcome::Kept);
    outcomes.iter().all(is_done)
}

/// Why a picture is not drawn.
#[derive(Debug)]
pub enum Undrawn {
    /// These fonts are not at hand, or damaged.
    Fonts(Vec<&'static Font>),
    /// It stays as it is.
    Stays(&'static str),
}

/// The file `png` with all that `recipe` has for it, in the language of a
/// Minecraft locale. `fonts` is a folder with a `<sha256>.ttf` for each font.
pub fn draw(language: &str, png: &[u8], recipe: &Recipe, fonts: &Path) -> Result<Vec<u8>, Undrawn> {
    if hash(png) != recipe.of {
        return Err(Undrawn::Stays("this is another picture"));
    }
    if recipe.pieces.len() > MAX_PIECES {
        return Err(Undrawn::Stays("too much is written in it"));
    }
    let (mut ready, mut missing) = (Fonts::new(false), Vec::new());
    for wanted in recipe.fonts(Catalogue::of(language)) {
        let file = fonts.join(wanted.font.sha256).with_extension("ttf");
        let file = fs::read(file).ok();
        match file.filter(|file| hash(file) == wanted.font.sha256) {
            Some(file) => wanted.add_to(&mut ready, &Arc::new(file)),
            None => missing.push(wanted.font),
        }
    }
    if !missing.is_empty() {
        return Err(Undrawn::Fonts(missing));
    }
    let old = open(png).ok_or(Undrawn::Stays("it can't be read"))?;
    if old.width.max(old.height) > MAX_SIDE {
        return Err(Undrawn::Stays("it is too large"));
    }
    let (new, outcomes) = recipe.draw(&old, &mut ready);
    if !is_whole(&outcomes) {
        return Err(Undrawn::Stays("some of its words can't be drawn"));
    }
    Ok(png_of(new))
}

/// The SHA-256 of a file, in hex.
pub fn hash(file: &[u8]) -> String {
    let digest = Sha256::digest(file);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a PNG file shows. `None` for one that is broken, moves or is too large.
pub fn open(png: &[u8]) -> Option<Image> {
    let Rgba {
        width,
        height,
        pixels,
    } = Rgba::read(png)?;
    Some(Image {
        width,
        height,
        pixels,
    })
}

pub fn png_of(image: Image) -> Vec<u8> {
    let image = Rgba {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
    };
    image.png()
}
