//! What letters stand on stays, and so do letters that can't be taken out or
//! set anew without harm.

use super::picture::*;
use super::{fonts, plain, set, surely_out};
use crate::doubt::is_cut;
use crate::frame::Frame;
use crate::label::all_off;
use crate::mask::Mask;
use crate::near::Near;
use crate::{Colour, Face, Image, Outcome, Piece, Role, redraw, settle};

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

/// Who reads may tell the colour of a label for that of the letters on it,
/// theirs for that of a line, and the turn of both the wrong way round.
#[test]
fn a_label_told_as_the_letters_stays() {
    for angle in [0.0, 9.0] {
        let one = Lettering {
            angle,
            soft: true,
            ..words("HOTEL", 56.0, 28.0, 2.0, WHITE)
        };
        let [left, top, right, bottom] = one.bounds();
        let middle = ((left + right) / 2.0, (top + bottom) / 2.0);
        for (ground, mut plate) in grounds() {
            plate.label(middle, (47.0, 18.0), angle, WHITE);
            plate.label(middle, (45.0, 16.0), angle, RED);
            let image = plate.clone().with(&[&one]);
            for (outline, turn) in [
                (Some(Colour(WHITE)), 1.0),
                (Some(Colour(WHITE)), -1.0),
                (None, 1.0),
            ] {
                let case = format!("{angle} degrees told {turn}, {outline:?}, on {ground}");
                let mut read = reading(&image, &[&one]);
                let piece = &mut read.pieces[0];
                piece.bounds = told([34.0, 12.0, 136.0, 60.0]);
                (piece.color, piece.outline) = (Colour(RED), outline);
                piece.angle *= turn;
                settle(&image, &mut read);
                assert_eq!(read.pieces[0].angle, angle, "{case}");
                let (out, outcomes) = set(&image, &read, &["나무"]);
                assert!(is_set(outcomes[0]), "{case}: {outcomes:?}");
                // All that is new is on the label and white or red.
                let is_red = |[r, g, b, _]: [u8; 4]| r > 180 && g.abs_diff(b) < 30;
                let odd = out
                    .unlike(&plate)
                    .find(|(x, y)| !is_red(out.at(*x, *y)) || !is_red(plate.at(*x, *y)));
                assert_eq!(odd, None, "{case}");
                let red = out
                    .pixels
                    .iter()
                    .filter(|pixel| apart(**pixel, RED) < 20)
                    .count();
                assert!(red > 2000, "{case}: {red} red pixels");
            }
        }
    }
}

/// A corner of the label is folded over, and its back is as white as the
/// letters below it.
#[test]
fn a_folded_corner_stays() {
    let one = Lettering {
        soft: true,
        angle: -9.0,
        ..words("HOTEL", 54.0, 28.0, 2.0, WHITE)
    };
    let [left, top, right, bottom] = one.bounds();
    let middle = ((left + right) / 2.0, (top + bottom) / 2.0);
    let (sin, cos) = one.angle.to_radians().sin_cos();
    let from_middle = |u: f32, v: f32| {
        let (x, y) = (u * cos + v * sin, v * cos - u * sin);
        (middle.0 + x, middle.1 + y)
    };
    let ground = Image::textured(SIZE.0, SIZE.1);
    let mut plate = ground.clone();
    plate.label(middle, (43.0, 18.0), one.angle, WHITE);
    plate.label(middle, (41.0, 16.0), one.angle, RED);
    // The picture shows where the corner was, and its back lies on the rest.
    let mut cut = ground.clone();
    cut.label(from_middle(-38.0, -15.0), (7.0, 4.0), one.angle, PINK);
    for (x, y) in cut.unlike(&ground) {
        *plate.at_mut(x, y) = ground.at(x, y);
    }
    let flat = plate.clone();
    plate.label(from_middle(-33.5, -13.0), (2.5, 2.0), one.angle, WHITE);
    let image = plate.clone().with(&[&one]);
    let read = reading(&image, &[&one]);
    let (out, outcomes) = set(&image, &read, &["나무"]);
    assert!(is_set(outcomes[0]), "{outcomes:?}");
    let mut folded = plate.unlike(&flat);
    assert!(folded.all(|(x, y)| out.at(x, y) == plate.at(x, y)));
    // Of all that is white, the letters alone are no part of the label.
    let (piece, base) = all_off(&image, &read.pieces).remove(0);
    let frame = Frame::of(&piece, SIZE.0, SIZE.1);
    let near = Near::of(&image, &frame, 14.0);
    let white = near.those(|at| {
        let (x, y) = near.place(at);
        apart(image.at(x, y), WHITE) < 40
    });
    let rim = base.unwrap().rim(&near, &frame, &white);
    let is_rim = |(x, y): (u32, u32)| rim.has(x.into(), y.into());
    assert!(plate.unlike(&flat).all(is_rim));
    let letters = white
        .pixels()
        .filter(|(x, y)| plate.at(*x, *y) != image.at(*x, *y));
    assert!(letters.clone().count() > 100);
    assert_eq!(letters.filter(|at| is_rim(*at)).count(), 0);
}

/// The tail of a letter may touch a line under the words.
#[test]
fn a_line_under_the_words_stays() {
    let plain = Image::flat(SIZE.0, SIZE.1, [250, 250, 250]);
    let one = words("HOpEL", 40.0, 20.0, 3.0, [20, 20, 24]);
    let bottom = one.bounds()[3] as u32;
    let mut plate = plain.clone();
    plate.block([30, bottom - 1, 140, bottom + 3], BLUE);
    let image = plain.with(&[&one]);
    let mut lined = image.clone();
    lined.block([30, bottom - 1, 140, bottom + 3], BLUE);
    let read = reading(&lined, &[&one]);
    let (out, outcomes) = set(&lined, &read, &["나무"]);
    assert!(is_set(outcomes[0]), "{outcomes:?}");
    let blue = |of: &Image| {
        of.pixels
            .iter()
            .filter(|pixel| apart(**pixel, BLUE) == 0)
            .count()
    };
    assert_eq!(blue(&out), blue(&plate));
}

/// A letter that is of a colour the picture has as well, and that ends beyond
/// its box, looks like a part of the picture but for the line around it.
#[test]
fn a_word_stays_when_one_letter_was_not_found() {
    let of = |text, x, colour| Lettering {
        outline: Some((BLACK, 2.0)),
        ..words(text, x, 20.0, 3.0, colour)
    };
    let (most, last) = (of("HOTE", 20.0, YELLOW), of("L", 92.0, BLUE));
    let mut plate = Image::textured(SIZE.0, SIZE.1);
    plate.block([104, 10, 150, 60], BLUE);
    let image = plate.with(&[&most, &last]);
    let mut read = reading(&image, &[&most]);
    read.pieces[0].text = "HOTEL".into();
    read.pieces[0].bounds = told([18.0, 18.0, 104.0, 43.0]);
    let (out, outcomes) = set(&image, &read, &["나무"]);
    assert!(!is_set(outcomes[0]), "{outcomes:?}");
    assert!(out == image);
}

#[test]
fn what_is_cut_through_shows() {
    let plate = Image::textured(SIZE.0, SIZE.1);
    let mut ribbon = plate.clone();
    ribbon.block([20, 20, 150, 50], RED);
    let went = |image: &Image, [left, top, right, bottom]: [u32; 4]| {
        let all = [0, 0, SIZE.0, SIZE.1];
        let is_in = |x, y| (left..right).contains(&x) && (top..bottom).contains(&y);
        let (mask, mut out) = (Mask::of(all, is_in), image.clone());
        for (x, y) in mask.pixels() {
            *out.at_mut(x, y) = plate.at(x, y);
        }
        is_cut(image, &out, &mask, 300)
    };
    assert!(went(&ribbon, [60, 20, 110, 50]), "the middle of a ribbon");
    assert!(!went(&ribbon, [20, 20, 150, 50]), "all of it");
    assert!(!went(&plate, [60, 20, 110, 50]), "nothing but the picture");
}

/// Lines that are read as one have one language: where one can't be set, or
/// nobody knows what it is in the other, none is.
#[test]
fn a_list_is_set_whole_or_not_at_all() {
    let list = [
        words("HOTEL", 12.0, 6.0, 2.0, WHITE),
        words("THE MILL", 12.0, 26.0, 2.0, WHITE),
        words("MOON", 12.0, 46.0, 2.0, WHITE),
    ];
    let apart = words("LINE", 128.0, 28.0, 2.0, WHITE);
    let all = [&list[0], &list[1], &list[2], &apart];
    let image = Image::flat(SIZE.0, SIZE.1, BLUE).with(&all);
    let read = reading(&image, &all);
    let one = Some("나무");
    let after = |read, texts: [Option<&str>; 4]| {
        let (out, outcomes) = redraw(&plain(&image), read, &texts, &mut fonts());
        assert!(is_set(outcomes[3]), "what is beside them: {outcomes:?}");
        let is_whole = !out.unlike(&image).any(|(x, _)| x < 120);
        assert_eq!(is_whole, !is_set(outcomes[0]), "{outcomes:?}");
        [outcomes[0], outcomes[1], outcomes[2]]
    };
    assert!(after(&read, [one; 4]).into_iter().all(is_set));
    let beside = |of| [Outcome::Beside, of, Outcome::Beside];
    // No font has the second, or it has no text, or nobody is sure of it.
    assert_eq!(
        after(&read, [one, Some("漢"), one, one]),
        beside(Outcome::NoFont)
    );
    assert_eq!(after(&read, [one, None, one, one]), beside(Outcome::Kept));
    let mut unsure = read.clone();
    unsure.pieces[1].role = Role::Unsure;
    assert_eq!(after(&unsure, [one; 4]), beside(Outcome::Kept));
    // Or it is not there.
    let mut lost = read.clone();
    lost.pieces[1].color = Colour([250, 40, 60]);
    assert_eq!(after(&lost, [one; 4]), beside(Outcome::NotFound));
    // A name is the same in both, with or without its signs.
    let same = after(&read, [one, Some("The Mill."), one, one]);
    assert!(
        is_set(same[0]) && same[1] == Outcome::Kept && is_set(same[2]),
        "{same:?}"
    );
}

/// A syllable of a few pixels is a spot, whatever its contrast.
#[test]
fn letters_too_small_to_read_stay() {
    let one = Lettering {
        soft: true,
        ..words("HOTEL", 30.0, 20.0, 0.6, WHITE)
    };
    let image = Image::flat(SIZE.0, SIZE.1, BLUE).with(&[&one]);
    let read = reading(&image, &[&one]);
    let (out, outcomes) = set(&image, &read, &["나무"]);
    assert_eq!(outcomes[0], Outcome::Faint);
    assert!(out == image);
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
    let beside = words("MILL", 112.0, 45.0, 2.0, WHITE);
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
        assert!(out.unlike(&image).all(|(x, _)| x > 104), "on {ground}");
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
