//! Pictures drawn here, lettered here and read as well as can be, so that it
//! is known to the pixel what has to come out.

mod font;
mod picture;
mod set;

use crate::{Canvas, Face, Fonts, Image};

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
