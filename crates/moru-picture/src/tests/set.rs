//! New letters: what they look like, where they are, and when there are none.

use super::font::BLANK;
use super::picture::*;
use super::{fonts, plain};
use crate::{Canvas, Fonts, Image, Outcome, redraw};

const SIZE: (u32, u32) = (170, 70);

fn grounds() -> [(&'static str, Image); 2] {
    [
        ("one colour", Image::flat(SIZE.0, SIZE.1, BLUE)),
        ("nothing", Image::clear(SIZE.0, SIZE.1)),
    ]
}

#[test]
fn letters_no_font_can_draw_leave_the_picture_as_it_is() {
    let one = words("HOTEL", 20.0, 10.0, 2.0, WHITE);
    let two = words("MILL", 20.0, 40.0, 2.0, WHITE);
    let (nameless, known) = (BLANK.to_string(), format!("나무{BLANK}"));
    for (ground, plate) in grounds() {
        let image = plate.clone().with(&[&one, &two]);
        let read = reading(&image, &[&one, &two]);
        for coarse in [false, true] {
            let canvas = Canvas {
                coarse,
                ..plain(&image)
            };
            // Not at hand, one of them not at hand, and known by name alone.
            for text in ["漢字", "나무 漢", &nameless, &known] {
                let (out, outcomes) = redraw(&canvas, &read, &[Some(text), None], &mut fonts());
                assert_eq!(outcomes, [Outcome::NoFont, Outcome::Kept], "{text:?}");
                assert!(out == image, "{text:?} on {ground}");

                let texts = [Some(text), Some("다리")];
                let (out, outcomes) = redraw(&canvas, &read, &texts, &mut fonts());
                assert_eq!(outcomes[0], Outcome::NoFont, "{text:?}");
                assert!(matches!(outcomes[1], Outcome::Set { .. }), "{text:?}");
                let alone = [None, texts[1]];
                let (beside, _) = redraw(&canvas, &read, &alone, &mut fonts());
                assert!(
                    out == beside,
                    "{text:?} on {ground}, beside one that is set"
                );
            }
            // No font at all.
            let texts = [Some("나무"), Some("다리")];
            let (out, outcomes) = redraw(&canvas, &read, &texts, &mut Fonts::new(false));
            assert_eq!(outcomes, [Outcome::NoFont; 2]);
            assert!(out == image, "without any font on {ground}");
        }
    }
}
