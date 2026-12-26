//! What stands around new words: their shadow, a frame, a name that stays.

use super::picture::{BLACK, BLUE, Lettering, Rgb, WHITE, reading, words};
use super::{fonts, plain, set, taken_out};
use crate::{Image, Outcome, Role, redraw};

/// The first and the last column that is not like `plate`.
fn ends(image: &Image, plate: &Image) -> (u32, u32) {
    let columns = image.unlike(plate).map(|(x, _)| x);
    columns.fold((u32::MAX, 0), |(from, to), x| (from.min(x), to.max(x)))
}

#[test]
fn the_games_shadow_goes_whoever_missed_it() {
    // Hardly anything tells it from what it falls on.
    let dark: Rgb = [45, 45, 45];
    let plate = Image::flat(160, 60, dark);
    let shadow: Rgb = [63, 63, 63];
    let one = Lettering {
        depth: Some((shadow, (2.0, 2.0))),
        ..words("HOTEL", 30.0, 20.0, 2.0, WHITE)
    };
    let image = plate.clone().with(&[&one]);
    let mut read = reading(&image, &[&one]);
    read.pieces[0].depth = None;
    let out = taken_out(&image, &read, None);
    assert_eq!(out.unlike(&plate).count(), 0);
    // And the new words have it.
    let (out, _) = set(&image, &read, &["나무"]);
    assert!(out.pixels.contains(&[63, 63, 63, 255]));
}

#[test]
fn a_name_that_stays_moves_up_to_the_new_words() {
    let new = words("HOTEL", 20.0, 20.0, 2.0, WHITE);
    let name = words("MOON", new.bounds()[2] + 8.0, 20.0, 2.0, WHITE);
    let [left, _, right, _] = name.bounds().map(|end| end as u32);
    let width = right + 20;
    let written = |plate: &Image| {
        let image = plate.clone().with(&[&new, &name]);
        let mut read = reading(&image, &[&new, &name]);
        read.pieces[1].role = Role::Title;
        let texts = [Some("나무"), None];
        let (out, outcomes) = redraw(&plain(&image), &read, &texts, &mut fonts());
        (image, out, outcomes)
    };
    for plate in [Image::flat(width, 60, BLUE), Image::clear(width, 60)] {
        let (image, out, outcomes) = written(&plate);
        assert!(matches!(outcomes[..], [Outcome::Set { .. }, Outcome::Kept]));
        let (was, now) = (ends(&image, &plate), ends(&out, &plate));
        assert!(now.1 - now.0 + 8 < was.1 - was.0, "{was:?} {now:?}");
        // In the middle, as it was.
        assert!((now.0 + now.1).abs_diff(was.0 + was.1) < 6, "{now:?}");
        let by = was.1 - now.1;
        for (x, y) in (0..60).flat_map(|y| (left..right).map(move |x| (x, y))) {
            assert_eq!(out.at(x - by, y), image.at(x, y), "the name at {x} {y}");
        }
    }
    // Nobody knows what was behind it on a picture.
    let (image, out, outcomes) = written(&Image::textured(width, 60));
    assert!(out == image && outcomes[1] == Outcome::Kept);
}

#[test]
fn lines_that_are_read_as_one_have_one_size() {
    let first = words("HOTEL", 8.0, 10.0, 3.0, WHITE);
    let [_, _, right, bottom] = first.bounds();
    let second = words("HOTEL", 8.0, bottom + 9.0, 3.0, WHITE);
    let plate = Image::flat(right as u32 + 8, second.bounds()[3] as u32 + 10, BLUE);
    let image = plate.with(&[&first, &second]);
    let read = reading(&image, &[&first, &second]);
    let (_, outcomes) = set(&image, &read, &["나무 다리 마을 나무 다리 마을", "나무"]);
    let height = |outcome: Outcome| match outcome {
        Outcome::Set { height, .. } => height,
        other => panic!("{other:?}"),
    };
    let (one, other) = (height(outcomes[0]), height(outcomes[1]));
    assert!((one - other).abs() < 0.5, "{one} {other}");
}

#[test]
fn a_frame_that_was_taken_into_the_box_stays() {
    let mut plate = Image::textured(200, 80);
    let field = [26, 22, 174, 58];
    plate.block([20, 16, 180, 64], BLACK);
    plate.block([23, 19, 177, 61], WHITE);
    plate.block(field, BLACK);
    let one = words("HOTEL", 40.0, 32.0, 2.0, WHITE);
    let image = plate.with(&[&one]);
    let mut read = reading(&image, &[&one]);
    read.pieces[0].bounds = [100.0, 200.0, 900.0, 800.0];
    let (out, outcomes) = set(&image, &read, &["나무"]);
    assert!(matches!(outcomes[0], Outcome::Set { .. }), "{outcomes:?}");
    let [left, top, right, bottom] = field;
    for (x, y) in out.unlike(&image) {
        assert!((left..right).contains(&x) && (top..bottom).contains(&y));
    }
}
