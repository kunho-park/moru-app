//! Taking the old letters out: nothing of them stays, and nothing else goes.

use super::picture::*;
use super::{fonts, plain, taken_out};
use crate::{Image, Outcome, Role, redraw, settle};

const SIZE: (u32, u32) = (170, 70);

/// `plate` with lettering drawn on it and taken out of it again.
fn cleaned(plate: &Image, lettering: &[&Lettering]) -> Image {
    let image = plate.clone().with(lettering);
    taken_out(&image, &reading(&image, lettering), None)
}

/// `plate` with a label that has `room` around its words.
fn label(mut plate: Image, one: &Lettering, room: f32) -> Image {
    let [left, top, right, bottom] = one.bounds();
    let around = [left - room, top - room, right + room, bottom + room];
    plate.block(around.map(|at| at as u32), GREEN);
    plate
}

#[test]
fn nothing_stays_on_one_colour_or_none() {
    let glass = Image::painted(SIZE.0, SIZE.1, |_, _| [40, 70, 180, 120]);
    let (flat, leaves) = (
        Image::flat(SIZE.0, SIZE.1, BLUE),
        Image::textured(SIZE.0, SIZE.1),
    );
    for (look, one) in looks("HOTEL", (40.0, 22.0)) {
        for (ground, plate) in [
            ("one colour", flat.clone()),
            ("nothing", Image::clear(SIZE.0, SIZE.1)),
            ("a label", label(leaves.clone(), &one, 4.0)),
            ("a small label", label(flat.clone(), &one, 2.0)),
        ] {
            // A turned box has corners beyond a label this small.
            if one.angle != 0.0 && ground.ends_with("label") {
                continue;
            }
            let out = cleaned(&plate, &[&one]);
            let left = out.unlike(&plate).count();
            assert_eq!(left, 0, "pixels unlike {ground} where {look} letters were");
        }
    }
    let one = words("HOTEL", 40.0, 22.0, 2.0, WHITE);
    let left = cleaned(&glass, &[&one]).unlike(&glass).count();
    assert_eq!(left, 0, "pixels unlike the glass");
}

/// The line around letters reaches as far as their label, and no further.
#[test]
fn what_is_beside_a_tight_label_stays() {
    let one = Lettering {
        outline: Some((BLACK, 1.0)),
        ..words("HOTEL", 40.0, 22.0, 2.0, WHITE)
    };
    for room in [0.0, 1.0] {
        let plate = label(Image::flat(SIZE.0, SIZE.1, BLUE), &one, room);
        let out = cleaned(&plate, &[&one]);
        let left: Vec<(u32, u32)> = out.unlike(&plate).collect();
        assert_eq!(left, [], "unlike a label {room} pixels wider");
    }
}

/// A board only the last letter stands on is no drawing beside the word.
#[test]
fn a_second_board_behind_a_word_comes_back() {
    let one = Lettering {
        soft: true,
        ..words("HOTEL", 40.0, 22.0, 2.0, WHITE)
    };
    let plate = Image::painted(SIZE.0, SIZE.1, |x, y| {
        let board = match x >= 87 && y < 30 {
            true => [95, 75, 47],
            false => [134, 99, 58],
        };
        let [r, g, b] = board.map(|c| c + ((x / 6 * 7 + y / 6 * 5) % 8) as u8);
        [r, g, b, 255]
    });
    let drawn = plate.clone().with(&[&one]);
    let out = cleaned(&plate, &[&one]);
    let far = |(x, y): &(u32, u32)| {
        let [r, g, b, _] = plate.at(*x, *y);
        apart(out.at(*x, *y), [r, g, b]) > 40
    };
    let gone: Vec<(u32, u32)> = drawn.unlike(&plate).collect();
    let wrong = gone.iter().copied().filter(far).count();
    assert!(wrong * 20 < gone.len(), "{wrong} of {}", gone.len());
}

#[test]
fn a_texture_goes_on_where_letters_were() {
    let plate = Image::textured(SIZE.0, SIZE.1);
    let some = ["soft raised", "outlined", "banded"];
    let looks = looks("HOTEL", (40.0, 22.0)).into_iter();
    for (look, one) in looks.filter(|(look, _)| some.contains(look)) {
        let drawn = plate.clone().with(&[&one]);
        let out = cleaned(&plate, &[&one]);
        let colours = one.colours();
        for (x, y) in drawn.unlike(&plate) {
            let like = colours
                .iter()
                .find(|colour| apart(out.at(x, y), **colour) < 40);
            assert_eq!(like, None, "{look} letters are still at {x}, {y}");
        }
        // No grain comes back as it was, but it is as light and as brown.
        let (mut far, mut count) = (0, 0);
        for (x, y) in out.unlike(&plate) {
            let [r, g, b, _] = plate.at(x, y);
            far += apart(out.at(x, y), [r, g, b]);
            count += 1;
        }
        assert!(
            far / count < 45,
            "{look}: {} off in the middle",
            far / count
        );
        let drawn = drawn.unlike(&plate).count() as u32;
        assert!(
            count < drawn * 5,
            "{look}: {count} pixels changed for {drawn}"
        );
    }
}

#[test]
fn a_picture_without_its_lettering_is_put_back() {
    let plate = Image::textured(SIZE.0, SIZE.1);
    for (look, one) in looks("HOTEL", (40.0, 22.0)) {
        let image = plate.clone().with(&[&one]);
        let out = taken_out(&image, &reading(&image, &[&one]), Some(&plate));
        assert_eq!(out.unlike(&plate).count(), 0, "after {look} letters");
    }
}

/// Lettering in a picture of a few colours, some of them nearly its own, with
/// a drawing in one of its colours right below.
#[test]
fn a_drawing_on_a_button_stays_when_its_words_go() {
    const LIGHT: Rgb = [196, 36, 48];
    const DARK: Rgb = [137, 30, 43];
    let planks = |x: u32, y: u32| {
        let grain = [[122, 86, 50], [134, 96, 56], [108, 74, 42], [92, 60, 34]];
        let [r, g, b] = match y % 13 {
            0 => [70, 44, 26],
            _ => grain[((x / 5 + y * 3) % 7 % 4) as usize],
        };
        [r, g, b, 255]
    };
    let one = Lettering {
        fill: vec![LIGHT, DARK],
        ..words("MOON", 9.0, 8.0, 2.0, LIGHT)
    };
    let [left, _, right, bottom] = one.bounds().map(|at| at as u32);
    for below in [1, 2, 3] {
        let mut plate = Image::painted(64, 64, planks);
        let top = bottom + below;
        plate.block([left + 8, top, right - 8, 60], DARK);
        plate.block([left + 11, top + 3, right - 11, 60], LIGHT);
        let image = plate.clone().with(&[&one]);
        let out = taken_out(&image, &reading(&image, &[&one]), None);
        let drawn = |(x, y): &(u32, u32)| (left + 8..right - 8).contains(x) && *y >= top;
        let lost = out.unlike(&plate).filter(drawn).count();
        assert_eq!(lost, 0, "of a drawing {below} below");
        let red = |(x, y): &(u32, u32)| [LIGHT, DARK].iter().any(|c| apart(out.at(*x, *y), *c) < 9);
        let left = image.unlike(&plate).filter(red).count();
        assert_eq!(left, 0, "of the letters {below} above it");
    }
}

#[test]
fn words_on_a_button_go_and_the_rest_stays() {
    for (look, one, line) in on_a_button("MOON") {
        for below in [0, 1, 3] {
            let mut plate = Image::button();
            let top = one.bounds()[3] as u32 + below;
            plate.tool(top, line);
            let image = plate.clone().with(&[&one]);
            // Told as it is, too large, and to one side.
            for by in [[0.0; 4], [-2.0, -2.0, 2.0, 2.0], [1.5, -1.0, 2.0, 1.5]] {
                let mut read = reading(&image, &[&one]);
                let bounds = read.pieces[0].bounds.iter_mut();
                bounds
                    .zip(by)
                    .for_each(|(end, by)| *end += by * 1000.0 / 64.0);
                settle(&image, &mut read);
                let out = taken_out(&image, &read, None);
                let case = format!("{look} letters {below} above a drawing, told {by:?} off");

                let drawn = |(x, y): &(u32, u32)| (24..40).contains(x) && *y >= top;
                let lost = out.unlike(&plate).filter(drawn).count();
                assert_eq!(lost, 0, "of the drawing, {case}");
                let letters: Vec<_> = image.unlike(&plate).collect();
                let still = letters
                    .iter()
                    .filter(|(x, y)| out.at(*x, *y) == image.at(*x, *y));
                assert_eq!(still.count(), 0, "of the letters, {case}");
                // The light of the boards ends somewhere behind them.
                let unlike = out.unlike(&plate).count();
                assert!(unlike * 5 < letters.len(), "{unlike} of the boards, {case}");
            }
        }
    }
}

#[test]
fn a_drawing_that_reaches_into_the_box_stays() {
    let one = words("HOTEL", 40.0, 22.0, 2.0, WHITE);
    let [_, top, right, bottom] = one.bounds().map(|at| at as u32);
    for (ground, plate) in [
        ("one colour", Image::flat(SIZE.0, SIZE.1, BLUE)),
        ("nothing", Image::clear(SIZE.0, SIZE.1)),
        ("a texture", Image::textured(SIZE.0, SIZE.1)),
    ] {
        for (colour, soft) in [(WHITE, false), (YELLOW, false), (YELLOW, true)] {
            for into in [0, 2] {
                // An arrow under the last letter that ends beside it.
                let mut plate = plate.clone();
                plate.block([right - into, bottom - 3, right + 40, bottom + 2], colour);
                plate.block([right + 20, top, right + 28, bottom + 10], colour);
                // Between pixels, the last letter ends where the arrow begins.
                let one = Lettering {
                    soft,
                    at: (one.at.0 + if soft { 0.4 } else { 0.0 }, one.at.1),
                    ..one.clone()
                };
                let out = cleaned(&plate, &[&one]);
                let shown =
                    |x: u32, y: u32| plate.at(x, y) == [colour[0], colour[1], colour[2], 255];
                let gone: Vec<_> = out.unlike(&plate).filter(|(x, y)| shown(*x, *y)).collect();
                let name = format!("{colour:?} arrow {into} pixels into the box on {ground}");
                // Nothing tells where a letter ends that touches its like.
                assert!(gone.iter().all(|(x, _)| *x <= right + 2), "a {name}");
                assert!(gone.len() <= 25, "{} pixels of a {name}", gone.len());
                let still = out.unlike(&plate).filter(|(x, _)| *x < right - into);
                let still = still.count();
                assert!(
                    ground == "a texture" || still == 0,
                    "{still} pixels of letters beside a {name}, soft: {soft}"
                );
            }
        }
    }
}

#[test]
fn lettering_beside_it_that_stays_is_left_alone() {
    let one = words("HOTEL", 30.0, 12.0, 2.0, WHITE);
    let two = words("MILL", 30.0, 30.0, 2.0, WHITE);
    for plate in [
        Image::flat(SIZE.0, SIZE.1, BLUE),
        Image::clear(SIZE.0, SIZE.1),
    ] {
        let image = plate.clone().with(&[&one, &two]);
        let mut read = reading(&image, &[&one, &two]);
        // The first box reaches over the tops of the second line.
        read.pieces[0].bounds[3] += 7.0 * 1000.0 / SIZE.1 as f32;
        // A name is no part of the block above it.
        read.pieces[1].role = Role::Title;
        for (other, why) in [(None, Outcome::Kept), (Some("漢"), Outcome::NoFont)] {
            let texts = [Some("LINE"), other];
            let (out, outcomes) = redraw(&plain(&image), &read, &texts, &mut fonts());
            assert!(matches!(outcomes[0], Outcome::Set { .. }));
            assert_eq!(outcomes[1], why);
            let below = |image: &Image| image.pixels[30 * SIZE.0 as usize..].to_vec();
            assert!(below(&out) == below(&image), "{why:?}");
        }
    }
}
