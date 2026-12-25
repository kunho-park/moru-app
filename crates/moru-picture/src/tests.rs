//! Pictures drawn here, lettered here and read as well as can be, so that it
//! is known to the pixel what has to come out.

mod font;
mod gone;
mod odd;
mod picture;
mod set;
mod settle;

use crate::set::{Boxes, olds};
use crate::{Canvas, Face, Fonts, Image, Outcome, Reading, fill, redraw};

fn fonts() -> Fonts {
    let mut fonts = Fonts::new(false);
    fonts.add(font::font(10), Face::Sans, None).unwrap();
    fonts.add(font::font(8), Face::Pixel, Some(8.0)).unwrap();
    fonts
}

fn plain(image: &Image) -> Canvas<'_> {
    Canvas {
        image,
        plate: None,
        nearest: None,
        coarse: false,
    }
}

/// `image` with all that `reading` tells of taken out and nothing set.
fn taken_out(image: &Image, reading: &Reading, plate: Option<&Image>) -> Image {
    let mut boxes = Boxes::of(image, &reading.pieces);
    boxes.goes.fill(true);
    let olds = olds(image, &reading.pieces, &boxes);
    assert_eq!(olds.len(), reading.pieces.len(), "letters found");
    let olds: Vec<_> = olds.iter().map(|(_, old)| old).collect();
    let mut out = image.clone();
    fill::clear(&mut out, &olds, plate);
    out
}

fn set(image: &Image, reading: &Reading, texts: &[&str]) -> (Image, Vec<Outcome>) {
    let texts: Vec<Option<&str>> = texts.iter().map(|text| Some(*text)).collect();
    redraw(&plain(image), reading, &texts, &mut fonts())
}
