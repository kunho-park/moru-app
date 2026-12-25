//! Whatever a reading says, a picture comes back, and soon.

use super::picture::*;
use super::{fonts, plain};
use crate::{Canvas, Image, Outcome, Piece, Reading, redraw, room, settle};

fn piece(text: &str, bounds: [f32; 4], angle: f32) -> Piece {
    let one = words("HOTEL", 4.0, 4.0, 1.0, WHITE);
    Piece {
        text: text.into(),
        bounds,
        angle,
        ..one.piece(&Image::clear(1, 1))
    }
}

/// `image` settled and set with every way of looking at pixels.
fn through(image: &Image, pieces: &[Piece], texts: &[Option<&str>]) {
    let mut read = Reading {
        about: String::new(),
        pieces: pieces.to_vec(),
    };
    settle(image, &mut read);
    assert!(read.pieces.len() <= pieces.len());
    read.pieces = pieces.to_vec();
    for (coarse, mapped) in [(false, false), (true, false), (true, true)] {
        let same = |colour| colour;
        let canvas = Canvas {
            coarse,
            nearest: if mapped { Some(&same) } else { None },
            ..plain(image)
        };
        let (out, outcomes) = redraw(&canvas, &read, texts, &mut fonts());
        assert_eq!((out.width, out.height), (image.width, image.height));
        assert_eq!(out.pixels.len(), image.pixels.len());
        assert_eq!(outcomes.len(), pieces.len());
    }
}

#[test]
fn boxes_may_be_anywhere_and_of_any_size() {
    let one = words("HOTEL", 6.0, 6.0, 1.0, WHITE);
    let (nan, inf) = (f32::NAN, f32::INFINITY);
    let boxes = [
        [100.0, 100.0, 800.0, 500.0],
        // The other way round, as wide or high as nothing, and outside.
        [800.0, 500.0, 100.0, 100.0],
        [500.0, 100.0, 500.0, 900.0],
        [0.0; 4],
        [-900.0, -900.0, -100.0, -100.0],
        [1200.0, 0.0, 1900.0, 1000.0],
        [-1e30, -1e30, 1e30, 1e30],
        [nan; 4],
        [-inf, 0.0, inf, nan],
    ];
    let pieces: Vec<Piece> = boxes
        .into_iter()
        .zip([0.0, 9000.0, -45.0, nan, inf, 1e30, 90.0, 0.4, 180.0])
        .map(|(bounds, angle)| piece("HOTEL", bounds, angle))
        .collect();
    let texts = [Some("나무 다리"); 9];
    for (width, height) in [(0, 0), (1, 1), (1, 40), (48, 24)] {
        for plate in [
            Image::clear(width, height),
            Image::textured(width, height),
            Image::flat(width, height, BLUE),
        ] {
            let image = plate.with(&[&one]);
            through(&image, &pieces, &texts);
            for piece in &pieces {
                let (letters, lines) = room(width, height, piece, true);
                assert!(letters >= 1 && lines >= 1);
            }
        }
    }
}

#[test]
fn texts_may_be_anything() {
    let one = words("HOTEL", 10.0, 10.0, 2.0, WHITE);
    let image = Image::flat(80, 34, BLUE).with(&[&one]);
    let mut piece = one.piece(&image);
    let (long, lines) = ("나무 다리 ".repeat(3_000), "나\n".repeat(400));
    for text in [
        "",
        " ",
        "\n\n\n",
        "\0\u{1}\u{7f}",
        "\u{feff}",
        "\u{200d}\u{200d}",
        "나\0무",
        &long,
        &lines,
    ] {
        through(&image, std::slice::from_ref(&piece), &[Some(text)]);
        piece.text = text.into();
        through(&image, std::slice::from_ref(&piece), &[Some("나무")]);
        piece.text = "HOTEL".into();
    }
}

#[test]
fn a_box_may_be_told_hundreds_of_times() {
    let one = words("HOTEL", 4.0, 4.0, 1.0, WHITE);
    let image = Image::flat(40, 16, BLUE).with(&[&one]);
    let mut read = reading(&image, &[&one]);
    let twice = Piece {
        text: "MILL".into(),
        ..read.pieces[0].clone()
    };
    read.pieces.resize(300, twice);
    settle(&image, &mut read);
    let texts = vec![Some("나무"); read.pieces.len()];
    let (_, outcomes) = redraw(&plain(&image), &read, &texts, &mut fonts());
    assert!(
        matches!(outcomes[0], Outcome::Set { .. }),
        "{:?}",
        outcomes[0]
    );
}
