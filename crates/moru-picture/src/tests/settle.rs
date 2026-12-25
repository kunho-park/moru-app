//! Boxes that were read a little wrongly.

use super::picture::*;
use crate::{Image, Reading, settle};

const SIZE: (u32, u32) = (240, 110);

fn grounds() -> [(&'static str, Image); 3] {
    [
        ("one colour", Image::flat(SIZE.0, SIZE.1, BLUE)),
        ("nothing", Image::clear(SIZE.0, SIZE.1)),
        ("a texture", Image::textured(SIZE.0, SIZE.1)),
    ]
}

/// `reading` with each side of its boxes moved by some pixels.
fn moved(reading: &Reading, by: [f32; 4]) -> Reading {
    let mut reading = reading.clone();
    for piece in &mut reading.pieces {
        for (at, (end, by)) in piece.bounds.iter_mut().zip(by).enumerate() {
            *end += by * 1000.0 / if at % 2 == 0 { SIZE.0 } else { SIZE.1 } as f32;
        }
    }
    reading
}

/// How far any side of any box is from where it belongs, in pixels.
fn off(found: &Reading, truth: &Reading) -> f32 {
    let texts = |reading: &Reading| -> Vec<String> {
        let pieces = reading.pieces.iter();
        pieces.map(|piece| piece.text.clone()).collect()
    };
    assert_eq!(texts(found), texts(truth));
    let both = found.pieces.iter().zip(&truth.pieces);
    let sides = both.flat_map(|(found, truth)| {
        let sides = found.bounds.into_iter().zip(truth.bounds).enumerate();
        sides.map(|(at, (found, truth))| {
            (found - truth).abs() * if at % 2 == 0 { SIZE.0 } else { SIZE.1 } as f32 / 1000.0
        })
    });
    sides.fold(0.0, f32::max)
}

#[test]
fn a_box_a_little_wrong_is_put_right() {
    let plain = words("THE OLD MILL", 40.0, 40.0, 2.0, WHITE);
    let two = Lettering {
        text: "THE OLD MILL\nHOTEL",
        ..plain.clone()
    };
    let soft = Lettering {
        soft: true,
        square: 1.7,
        ..plain.clone()
    };
    let tilted = Lettering {
        soft: true,
        angle: 15.0,
        ..plain.clone()
    };
    let outlined = Lettering {
        outline: Some((BLACK, 2.0)),
        ..plain.clone()
    };
    let shadowed = Lettering {
        depth: Some((BLACK, (2.0, 2.0))),
        ..plain.clone()
    };
    for (ground, plate) in grounds() {
        for (look, one) in [
            ("plain", &plain),
            ("two lines", &two),
            ("soft", &soft),
            ("tilted", &tilted),
            ("outlined", &outlined),
            ("shadowed", &shadowed),
        ] {
            let image = plate.clone().with(&[one]);
            let truth = reading(&image, &[one]);
            let line = 7.0 * one.square;
            for (how, by) in [
                ("right", [0.0; 4]),
                ("too high", [0.0, -0.5, 0.0, -0.5]),
                ("too low", [0.0, 0.5, 0.0, 0.5]),
                ("too far left", [-0.5, 0.0, -0.5, 0.0]),
                ("too far right", [0.5, 0.0, 0.5, 0.0]),
                ("off both ways", [0.35; 4]),
                ("too small", [0.15, 0.15, -0.15, -0.15]),
                ("too large", [-0.4, -0.4, 0.4, 0.4]),
            ] {
                let mut read = moved(&truth, by.map(|share| share * line));
                settle(&image, &mut read);
                let off = off(&read, &truth);
                assert!(off <= 1.8, "{look} on {ground}, {how}: off by {off}");
            }
        }
    }
}

/// A box far too narrow, too high and to one side of the letters, as when it
/// was told in another order: all of them are found or it stays as it was.
#[test]
fn a_box_is_never_moved_by_half() {
    let one = words("HOTEL", 40.0, 40.0, 3.0, WHITE);
    for (ground, plate) in grounds() {
        let image = plate.clone().with(&[&one]);
        let truth = reading(&image, &[&one]);
        for by in [
            [40.0, -20.0, 4.0, -2.0],
            [55.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, -55.0, 0.0],
        ] {
            let told = moved(&truth, by);
            let mut found = told.clone();
            settle(&image, &mut found);
            assert!(
                off(&found, &truth) < 2.0 || found == told,
                "{by:?} on {ground}: {:?} is {} off",
                found.pieces[0].bounds,
                off(&found, &truth)
            );
        }
    }
}

#[test]
fn every_line_of_a_list_finds_its_own_letters() {
    for (ground, plate) in grounds() {
        for (outline, depth) in [
            (None, None),
            (None, Some((BLACK, (2.0, 2.0)))),
            (Some((BLACK, 1.0)), Some((BLACK, (0.0, 2.0)))),
        ] {
            let line = |text, y| Lettering {
                outline,
                depth,
                ..words(text, 30.0, y, 2.0, WHITE)
            };
            let list = [
                line("THE OLD MILL", 12.0),
                line("HOTEL MOON", 34.0),
                line("Tp MOON", 56.0),
                line("LINE", 78.0),
            ];
            let all: Vec<&Lettering> = list.iter().collect();
            let image = plate.clone().with(&all);
            let truth = reading(&image, &all);
            for by in [
                [0.0, -7.0, 0.0, -7.0],
                [0.0, 7.0, 0.0, 7.0],
                [-7.0, 5.0, -7.0, 5.0],
            ] {
                let mut read = moved(&truth, by);
                settle(&image, &mut read);
                let off = off(&read, &truth);
                assert!(
                    off <= 1.8,
                    "{outline:?} {depth:?} on {ground}, {by:?}: {off}"
                );
            }
        }
    }
}

#[test]
fn a_piece_that_is_not_there_goes() {
    let one = words("HOTEL", 20.0, 20.0, 2.0, WHITE);
    let elsewhere = words("MILL", 150.0, 80.0, 2.0, WHITE);
    let other = words("MILL", 20.0, 20.0, 2.0, PINK);
    for (ground, plate) in grounds() {
        let image = plate.clone().with(&[&one]);
        let truth = reading(&image, &[&one]);
        // Read where nothing is, in a colour nothing has, and twice.
        for more in [&elsewhere, &other, &one] {
            let mut read = reading(&image, &[&one, more]);
            let twice = read.pieces[1] == read.pieces[0];
            let right = settle(&image, &mut read);
            assert_eq!(right, 1 + usize::from(twice), "{} on {ground}", more.text);
            assert_eq!(read.pieces, truth.pieces, "{} on {ground}", more.text);
        }
    }
}
