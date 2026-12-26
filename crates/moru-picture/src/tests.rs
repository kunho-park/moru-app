//! Pictures drawn here, lettered here and read as well as can be, so that it
//! is known to the pixel what has to come out.

mod around;
mod block;
mod font;
mod gone;
mod odd;
mod picture;
mod set;
mod settle;
mod stay;

use crate::set::{Boxes, olds};
use crate::{Canvas, Face, Fonts, Image, Outcome, Reading, fill, find, label, redraw};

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

/// The same when there is no doubt about any of it.
fn surely_out(image: &Image, reading: &Reading) -> Option<Image> {
    let (pieces, labels): (Vec<_>, Vec<_>) =
        label::all_off(image, &reading.pieces).into_iter().unzip();
    let mut boxes = Boxes::of(image, &pieces, labels);
    boxes.goes.fill(true);
    let olds = olds(image, &pieces, &boxes);
    let olds: Vec<_> = olds.iter().map(|(_, old)| old).collect();
    let mut out = image.clone();
    fill::clear(&mut out, &olds, None, true);
    let is_sure = |old: &&find::Old| old.doubt.is_none() && !old.is_in(&out);
    (olds.len() == pieces.len() && olds.iter().all(is_sure)).then_some(out)
}

/// `image` with all that `reading` tells of taken out and nothing set.
fn taken_out(image: &Image, reading: &Reading, plate: Option<&Image>) -> Image {
    let mut boxes = Boxes::of(image, &reading.pieces, vec![None; reading.pieces.len()]);
    boxes.goes.fill(true);
    let olds = olds(image, &reading.pieces, &boxes);
    assert_eq!(olds.len(), reading.pieces.len(), "letters found");
    let olds: Vec<_> = olds.iter().map(|(_, old)| old).collect();
    let mut out = image.clone();
    fill::clear(&mut out, &olds, plate, true);
    out
}

fn set(image: &Image, reading: &Reading, texts: &[&str]) -> (Image, Vec<Outcome>) {
    let texts: Vec<Option<&str>> = texts.iter().map(|text| Some(*text)).collect();
    redraw(&plain(image), reading, &texts, &mut fonts())
}
