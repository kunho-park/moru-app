//! Taking the old letters out: nothing of them stays, and nothing else goes.

use super::picture::*;
use super::{fonts, plain, taken_out};
use crate::{Image, Outcome, redraw};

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

#[test]
fn a_drawing_that_reaches_into_the_box_stays() {
    let one = words("HOTEL", 40.0, 22.0, 2.0, WHITE);
    let [_, top, right, bottom] = one.bounds().map(|at| at as u32);
    for (ground, plate) in [
        ("one colour", Image::flat(SIZE.0, SIZE.1, BLUE)),
        ("nothing", Image::clear(SIZE.0, SIZE.1)),
        ("a texture", Image::textured(SIZE.0, SIZE.1)),
    ] {
        for colour in [WHITE, YELLOW] {
            for into in [0, 2] {
                // An arrow under the last letter that ends beside it.
                let mut plate = plate.clone();
                plate.block([right - into, bottom - 3, right + 40, bottom + 2], colour);
                plate.block([right + 20, top, right + 28, bottom + 10], colour);
                let out = cleaned(&plate, &[&one]);
                let shown =
                    |x: u32, y: u32| plate.at(x, y) == [colour[0], colour[1], colour[2], 255];
                let gone: Vec<_> = out.unlike(&plate).filter(|(x, y)| shown(*x, *y)).collect();
                let name = format!("{colour:?} arrow {into} pixels into the box on {ground}");
                // Nothing tells where a letter ends that touches its like.
                assert!(gone.iter().all(|(x, _)| *x <= right + 2), "a {name}");
                assert!(gone.len() <= 25, "{} pixels of a {name}", gone.len());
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
