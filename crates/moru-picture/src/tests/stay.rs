//! What letters stand on stays, and so do letters that can't be taken out or
//! set anew without harm.

use super::picture::*;
use super::{fonts, plain, set, surely_out};
use crate::{Colour, Face, Image, Outcome, Piece, redraw, settle};

const SIZE: (u32, u32) = (170, 70);

/// A picture and one colour.
fn grounds() -> [(&'static str, Image); 2] {
    [
        ("a picture", Image::textured(SIZE.0, SIZE.1)),
        ("one colour", Image::flat(SIZE.0, SIZE.1, BLUE)),
    ]
}

/// The box between some pixels, as somebody tells it.
fn told([left, top, right, bottom]: [f32; 4]) -> [f32; 4] {
    let (w, h) = (SIZE.0 as f32 / 1000.0, SIZE.1 as f32 / 1000.0);
    [left / w, top / h, right / w, bottom / h]
}

fn is_set(outcome: Outcome) -> bool {
    matches!(outcome, Outcome::Set { .. })
}

/// Who reads may tell a ribbon as a line around the letters on it, and draw
/// the box around all of it.
#[test]
fn a_ribbon_is_no_part_of_the_letters_on_it() {
    let one = words("HOTEL", 52.0, 25.0, 2.0, WHITE);
    let ribbon = [34, 14, 130, 50];
    for (ground, mut plate) in grounds() {
        plate.block(ribbon, RED);
        let image = plate.clone().with(&[&one]);
        let boxes = [
            one.bounds(),
            [36.0, 16.0, 128.0, 48.0],
            [34.0, 14.0, 130.0, 50.0],
            [30.0, 10.0, 134.0, 54.0],
        ];
        for (bounds, line) in boxes
            .into_iter()
            .flat_map(|b| [(b, None), (b, Some(Colour(RED)))])
        {
            let mut read = reading(&image, &[&one]);
            read.pieces[0].bounds = told(bounds);
            read.pieces[0].outline = line;
            for is_settled in [false, true] {
                let case = format!("{bounds:?}, line {line:?}, settled {is_settled}, on {ground}");
                if is_settled {
                    settle(&image, &mut read);
                }
                assert!(surely_out(&image, &read) == Some(plate.clone()), "{case}");
                let (out, outcomes) = set(&image, &read, &["나무"]);
                assert!(is_set(outcomes[0]), "{case}: {outcomes:?}");
                // Only new letters are where there was the ribbon.
                let near = |(x, y): (u32, u32)| {
                    let [r, g, b, _] = out.at(x, y);
                    let [left, top, right, bottom] = ribbon;
                    let is_on = (left..right).contains(&x) && (top..bottom).contains(&y);
                    is_on && r > 180 && g.abs_diff(b) < 30
                };
                let far = out.unlike(&plate).find(|at| !near(*at));
                assert_eq!(far, None, "{case}");
            }
        }
    }
}

/// The same colour around letters is a line when it is as wide as one.
#[test]
fn a_line_as_red_as_a_ribbon_stays_a_line() {
    let one = Lettering {
        outline: Some((RED, 2.0)),
        ..words("HOTEL", 42.0, 22.0, 3.0, WHITE)
    };
    for (ground, plate) in grounds() {
        let image = plate.clone().with(&[&one]);
        let read = reading(&image, &[&one]);
        let (out, outcomes) = set(&image, &read, &["나무"]);
        assert!(is_set(outcomes[0]), "{outcomes:?} on {ground}");
        let [left, top, right, bottom] = one.bounds().map(|at| at as u32);
        let red = (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y)));
        let red = red.filter(|(x, y)| apart(out.at(*x, *y), RED) < 12);
        assert!(red.count() > 150, "on {ground}");
    }
}

#[test]
fn a_word_in_many_colours_stays() {
    let colours = [[60, 150, 40], YELLOW, ORANGE, [150, 60, 160], [40, 70, 200]];
    let letters = ["H", "O", "T", "E", "L"]
        .into_iter()
        .zip(colours)
        .enumerate();
    let letters: Vec<Lettering> = letters
        .map(|(at, (letter, colour))| words(letter, 12.0 + at as f32 * 18.0, 10.0, 3.0, colour))
        .collect();
    let beside = words("MILL", 12.0, 45.0, 2.0, WHITE);
    for (ground, plate) in [
        ("a picture", Image::textured(SIZE.0, SIZE.1)),
        ("one colour", Image::flat(SIZE.0, SIZE.1, [225, 225, 230])),
    ] {
        let beside = Lettering {
            fill: vec![if ground == "a picture" { WHITE } else { BLACK }],
            ..beside.clone()
        };
        let mut all: Vec<&Lettering> = letters.iter().collect();
        all.push(&beside);
        let image = plate.clone().with(&all);
        let mut read = reading(&image, &[&letters[0], &beside]);
        read.pieces[0].text = "HOTEL".into();
        read.pieces[0].bounds = told([12.0, 10.0, 99.0, 31.0]);
        let (alone, outcomes) = set(&image, &read, &["나무"]);
        assert_eq!(outcomes[0], Outcome::Colours, "on {ground}");
        assert!(alone == image, "on {ground}");
        // The piece beside it is set all the same.
        let (out, outcomes) = set(&image, &read, &["나무", "다리"]);
        assert_eq!(outcomes[0], Outcome::Colours, "on {ground}");
        assert!(is_set(outcomes[1]), "{outcomes:?} on {ground}");
        assert!(out.unlike(&image).all(|(_, y)| y > 38), "on {ground}");
    }
}

#[test]
fn letters_that_would_hardly_show_stay() {
    let one = words("HOTEL", 30.0, 20.0, 3.0, [66, 66, 66]);
    let image = Image::flat(SIZE.0, SIZE.1, [56, 56, 56]).with(&[&one]);
    let read = reading(&image, &[&one]);
    let (out, outcomes) = set(&image, &read, &["나무"]);
    assert!(!is_set(outcomes[0]), "{outcomes:?}");
    assert!(out == image);
}

/// However wrong somebody told the look of some letters, they go with all
/// that is drawn on them, or nothing is done to them.
#[test]
fn letters_go_whole_or_not_at_all() {
    type Wrong = (&'static str, fn(&mut Piece));
    let wrongs: [Wrong; 6] = [
        ("as it is", |_| {}),
        ("nothing around", |piece| {
            (piece.outline, piece.depth) = (None, None);
        }),
        ("the other way round", |piece| {
            std::mem::swap(&mut piece.outline, &mut piece.depth);
        }),
        ("the ground around", |piece| {
            piece.outline = Some(Colour(BLUE));
        }),
        ("dark around", |piece| {
            (piece.outline, piece.depth) = (Some(Colour([60, 60, 40])), None);
        }),
        ("a large box", |piece| {
            let [left, top, right, bottom] = piece.bounds;
            let (wide, high) = ((right - left) * 0.15, (bottom - top) * 0.3);
            piece.bounds = [left - wide, top - high, right + wide, bottom + high];
        }),
    ];
    let (mut sure, mut halves) = (0, Vec::new());
    for (ground, plate) in grounds() {
        let hard = |(look, _): &(&str, Lettering)| !look.starts_with("soft ");
        for (look, one) in looks("HOTEL", (50.0, 24.0)).into_iter().filter(hard) {
            let image = plate.clone().with(&[&one]);
            for (wrong, tell) in wrongs {
                let mut read = reading(&image, &[&one]);
                tell(&mut read.pieces[0]);
                let Some(out) = surely_out(&image, &read) else {
                    continue;
                };
                sure += 1;
                // Nearly black, white, red or yellow, unlike all of the ground.
                let of_letters = |(x, y): &(u32, u32)| {
                    let colours = one.colours();
                    colours
                        .iter()
                        .any(|colour| apart(out.at(*x, *y), *colour) < 25)
                };
                let left = image.unlike(&plate).filter(of_letters).count();
                let all = image.unlike(&plate).count();
                if left * 25 > all {
                    halves.push(format!("{left} of {all}: {look} on {ground}, told {wrong}"));
                }
            }
        }
    }
    assert!(halves.is_empty(), "{halves:#?}");
    assert!(sure > 60, "only {sure} were set at all");
}

/// A face fatter than the strokes are is not what the letters have.
#[test]
fn a_face_goes_by_the_strokes() {
    let mut fonts = fonts();
    fonts.add(super::font::font(12), Face::Block, None).unwrap();
    let one = words("HOTEL", 20.0, 20.0, 3.0, WHITE);
    let image = Image::flat(SIZE.0, SIZE.1, BLUE).with(&[&one]);
    let mut read = reading(&image, &[&one]);
    let sans = redraw(&plain(&image), &read, &[Some("나무")], &mut fonts);
    read.pieces[0].face = Face::Block;
    let block = redraw(&plain(&image), &read, &[Some("나무")], &mut fonts);
    assert_eq!(sans.1, block.1);
    assert!(sans.0 == block.0);
}
