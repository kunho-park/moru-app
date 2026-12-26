//! New letters: what they look like, where they are, and when there are none.

use super::font::BLANK;
use super::picture::*;
use super::{fonts, plain, set, taken_out};
use crate::find::find;
use crate::frame::Frame;
use crate::set::with_signs;
use crate::{Align, Canvas, Colour, Face, Fonts, Image, Outcome, redacted, redraw};

const SIZE: (u32, u32) = (170, 70);

fn grounds() -> [(&'static str, Image); 2] {
    [
        ("one colour", Image::flat(SIZE.0, SIZE.1, BLUE)),
        ("nothing", Image::clear(SIZE.0, SIZE.1)),
    ]
}

/// How many pixels of two pictures are plainly not alike. What is hardly to
/// be seen through has no colour to compare.
fn unlike(one: &Image, other: &Image) -> usize {
    let shown = |[r, g, b, a]: [u8; 4]| [r, g, b, 255].map(|c| u32::from(c) * u32::from(a) / 255);
    let far = |(x, y): &(u32, u32)| {
        let both = shown(one.at(*x, *y))
            .into_iter()
            .zip(shown(other.at(*x, *y)));
        both.map(|(a, b)| a.abs_diff(b)).max() > Some(60)
    };
    one.unlike(other).filter(far).count()
}

fn height(outcome: Outcome) -> f32 {
    match outcome {
        Outcome::Set { height, .. } => height,
        other => panic!("{other:?}"),
    }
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
                height(outcomes[1]);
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

#[test]
fn a_piece_nothing_is_asked_for_stays_byte_for_byte() {
    let one = words("HOTEL", 20.0, 20.0, 2.0, WHITE);
    let image = Image::textured(SIZE.0, SIZE.1).with(&[&one]);
    let mut read = reading(&image, &[&one]);
    read.pieces[0].text = "HOTEL ".into();
    for text in [None, Some(""), Some(" \n"), Some("HOTEL"), Some("\u{200b}")] {
        let (out, outcomes) = redraw(&plain(&image), &read, &[text], &mut fonts());
        assert_eq!(outcomes, [Outcome::Kept], "{text:?}");
        assert!(out == image, "{text:?}");
    }
    // Fewer texts than pieces ask for nothing either.
    assert_eq!(
        redraw(&plain(&image), &read, &[], &mut fonts()).1,
        [Outcome::Kept]
    );

    read.pieces[0].color = Colour(PINK);
    let (out, outcomes) = set(&image, &read, &["나무"]);
    assert_eq!(outcomes, [Outcome::NotFound], "a colour that is nowhere");
    assert!(out == image);
}

#[test]
fn characters_without_a_shape_change_nothing() {
    let one = words("HOTEL", 20.0, 20.0, 2.0, WHITE);
    let image = Image::flat(SIZE.0, SIZE.1, BLUE).with(&[&one]);
    let read = reading(&image, &[&one]);
    for coarse in [false, true] {
        let canvas = Canvas {
            coarse,
            ..plain(&image)
        };
        let set = |text: &str| redraw(&canvas, &read, &[Some(text)], &mut fonts());
        let (truth, outcome) = set("나무 다리");
        for text in [
            "나무\t다리\r",
            "나\u{200b}무 \u{7}다리",
            " 나무 다리\u{feff}\n",
        ] {
            let (out, its) = set(text);
            assert_eq!(its, outcome, "{text:?}");
            assert!(out == truth, "{text:?}");
        }
    }
}

/// Whoever draws may not know what was written there.
#[test]
fn letters_nobody_tells_of_are_set_all_the_same() {
    for (ground, plate) in grounds() {
        for (look, one) in looks("HOTEL\nMOON", (20.0, 12.0)) {
            let image = plate.clone().with(&[&one]);
            let read = reading(&image, &[&one]);
            let mut hidden = read.clone();
            hidden.pieces[0].text = redacted(&read.pieces[0].text);
            assert_eq!(hidden.pieces[0].text, "xxxxx\nxxxx");
            for coarse in [false, true] {
                let canvas = Canvas {
                    coarse,
                    ..plain(&image)
                };
                let set = |read| redraw(&canvas, read, &[Some("나무 다리")], &mut fonts());
                assert!(set(&read) == set(&hidden), "{look} on {ground}");
            }
        }
    }
}

/// Set in the font it was drawn in, a text comes out as if it had been drawn
/// there from the start.
#[test]
fn the_same_letters_come_out_as_they_were_drawn() {
    let of = |text: &'static str, one: &Lettering| Lettering {
        text,
        ..one.clone()
    };
    for (ground, plate) in grounds() {
        for square in [2.0, 3.0] {
            let one = words("HOTEL", 20.0, 12.0, square, WHITE);
            let looks = looks("HOTEL", one.at).into_iter();
            let mut cases: Vec<(String, Lettering, &str)> = looks
                .filter(|(look, _)| !look.contains("soft") && *look != "tilted")
                .map(|(look, one)| (look.into(), Lettering { square, ..one }, "MELON"))
                .collect();
            for align in [Align::Left, Align::Center, Align::Right] {
                let two = Lettering {
                    align,
                    ..of("HOTEL\nMOON", &one)
                };
                cases.push((format!("{align:?}"), two, "MILL\nHELLO"));
            }
            cases.push(("tail".into(), of("Tp MOON", &one), "MELON"));
            cases.push(("to a tail".into(), one, "Tp LI"));
            for (case, old, text) in cases {
                let image = plate.clone().with(&[&old]);
                let mut new = of(text, &old);
                let ([left, _, right, _], [l, _, r, _]) = (old.bounds(), new.bounds());
                new.at.0 += match old.align {
                    Align::Left => 0.0,
                    Align::Center => (left + right - l - r) / 2.0,
                    Align::Right => right - r,
                };
                let truth = plate.clone().with(&[&new]);
                let (out, outcomes) = set(&image, &reading(&image, &[&old]), &[text]);
                assert!((height(outcomes[0]) - 10.0 * square).abs() < 0.1, "{case}");
                // Where a shadow turns a corner there are ways to draw it.
                let off = unlike(&out, &truth);
                let corners = match old.depth.is_some() || old.outline.is_some() {
                    true => truth.unlike(&plate).count() / 10,
                    false => 0,
                };
                assert!(off <= corners, "{case} on {ground}: {off} pixels");
            }
        }
    }
}

#[test]
fn a_line_and_a_shadow_are_measured() {
    for (ground, plate) in grounds() {
        for (square, soft) in [(2.0, false), (3.0, false), (1.7, true), (2.4, true)] {
            let one = Lettering {
                soft,
                ..words("HOTEL", 20.0, 20.0, square, WHITE)
            };
            for (line, by) in [
                (0.0, (0.0, 0.0)),
                (square * 0.6, (0.0, 0.0)),
                (0.0, (square, square)),
                (0.0, (-square, -square)),
                (1.0, (0.0, square + 1.0)),
                (1.0, (square * 0.7, 0.0)),
            ] {
                let one = Lettering {
                    outline: (line > 0.0).then_some((BLACK, line)),
                    depth: (by != (0.0, 0.0)).then_some((RED, by)),
                    ..one.clone()
                };
                let image = plate.clone().with(&[&one]);
                let piece = one.piece(&image);
                let frame = Frame::of(&piece, image.width, image.height);
                let look = find(&image, &piece, None, &frame, &[], &[]).unwrap().look;
                let case = format!("{line} and {by:?} at {square} on {ground}: {look:?}");

                let (colour, width) = look.outline.unwrap_or((BLACK, 0.0));
                assert!((width - line).abs() < 0.6, "{case}");
                assert!(apart([0, 0, 0, 255], colour) < 30, "{case}");
                let (colour, (dx, dy)) = look.depth.unwrap_or((RED, (0.0, 0.0)));
                assert!((dx - by.0).abs() < 0.9 && (dy - by.1).abs() < 0.9, "{case}");
                let [r, g, b] = RED;
                assert!(apart([r, g, b, 255], colour) < 40, "{case}");
            }
        }
    }
}

/// Letters hundreds of pixels high are looked at with some pixels as one.
#[test]
fn letters_of_any_size_are_measured_and_go() {
    for (ground, plate) in [
        ("one colour", Image::flat(1100, 420, BLUE)),
        ("nothing", Image::clear(1100, 420)),
    ] {
        let one = Lettering {
            outline: Some((BLACK, 8.0)),
            depth: Some((RED, (0.0, 24.0))),
            ..words("HOTEL", 40.0, 40.0, 35.0, WHITE)
        };
        let image = plate.clone().with(&[&one]);
        let mut read = reading(&image, &[&one]);
        // Told a little too narrow and too low.
        for (end, by) in read.pieces[0]
            .bounds
            .iter_mut()
            .zip([20.0, 9.0, -15.0, 12.0])
        {
            *end += by;
        }
        assert_eq!(crate::settle(&image, &mut read), 1);
        let [left, top, right, bottom] = one.bounds();
        let found = read.pieces[0].bounds;
        for (end, due) in
            found
                .into_iter()
                .zip([left / 1.1, top / 0.42, right / 1.1, bottom / 0.42])
        {
            assert!((end - due).abs() < 12.0, "{found:?} on {ground}");
        }
        let frame = Frame::of(&read.pieces[0], image.width, image.height);
        let old = find(&image, &read.pieces[0], None, &frame, &[], &[]).unwrap();
        assert!(
            (old.capital - 245.0).abs() < 8.0,
            "{} on {ground}",
            old.capital
        );
        let (_, width) = old.look.outline.unwrap();
        let (_, (dx, dy)) = old.look.depth.unwrap();
        assert!((width - 8.0).abs() < 3.0 && dx == 0.0 && (dy - 24.0).abs() < 4.0);
        let out = taken_out(&image, &read, None);
        assert_eq!(out.unlike(&plate).count(), 0, "still on {ground}");
        let (_, outcomes) = set(&image, &read, &["나무"]);
        assert!(height(outcomes[0]) > 240.0);
    }
}

#[test]
fn new_words_stay_off_a_drawing_beside_them() {
    for (look, one, line) in on_a_button("MOON") {
        let [_, top, _, bottom] = one.bounds().map(|at| at as u32);
        let mut plate = Image::button();
        plate.tool(bottom + 1, line);
        let image = plate.with(&[&one]);
        let read = reading(&image, &[&one]);
        for coarse in [true, false] {
            let canvas = Canvas {
                coarse,
                ..plain(&image)
            };
            for text in ["나무", "마을 다리", "나무 다리 마을 나무"] {
                let (out, outcomes) = redraw(&canvas, &read, &[Some(text)], &mut fonts());
                if outcomes[0] == Outcome::Faint {
                    // A line around letters as small as these is all of them.
                    assert!(text.len() > 20 && out == image, "{look} {text:?}");
                    continue;
                }
                height(outcomes[0]);
                let rows = out.unlike(&image).map(|(_, y)| y);
                let rows = rows.fold((u32::MAX, 0), |(low, high), y| (low.min(y), high.max(y)));
                assert!(
                    rows.0 + 3 >= top && rows.1 <= bottom,
                    "{look} {text:?}: {rows:?}"
                );
            }
        }
    }
}

/// Letters whose shadow is a darker shade of them, on a ground that is nearly
/// as dark, have it as well.
#[test]
fn a_dark_shadow_on_a_dark_ground_goes_and_comes_along() {
    let night = [27, 12, 27];
    let plate = Image::flat(SIZE.0, SIZE.1, night);
    for (colour, shade) in [
        ([168, 168, 168], [42, 42, 42]),
        ([84, 84, 252], [21, 21, 63]),
        ([252, 168, 0], [63, 42, 0]),
    ] {
        let of = |text| Lettering {
            depth: Some((shade, (2.0, 2.0))),
            ..words(text, 20.0, 20.0, 2.0, colour)
        };
        let image = plate.clone().with(&[&of("HOTEL")]);
        let (out, _) = set(&image, &reading(&image, &[&of("HOTEL")]), &["MELON"]);
        let truth = plate.clone().with(&[&of("MELON")]);
        let off = out.unlike(&truth).count();
        // Where a shadow turns a corner there are ways to draw it.
        assert!(off < truth.unlike(&plate).count() / 10, "{colour:?}: {off}");
    }
}

#[test]
fn a_line_under_the_letters_is_no_part_of_their_height() {
    for (ground, plate) in grounds() {
        for (text, line) in [("HOTEL", true), ("HOTEL", false), ("L", false)] {
            let one = words(text, 20.0, 20.0, 2.0, WHITE);
            let [left, _, right, bottom] = one.bounds().map(|at| at as u32);
            let mut image = plate.clone().with(&[&one]);
            let mut read = reading(&image, &[&one]);
            if line {
                image.block([left, bottom + 2, right, bottom + 4], WHITE);
                read.pieces[0].bounds[3] += 4000.0 / SIZE.1 as f32;
            }
            let frame = Frame::of(&read.pieces[0], image.width, image.height);
            let old = find(&image, &read.pieces[0], None, &frame, &[], &[]).unwrap();
            assert_eq!(old.capital, 14.0, "{text} on {ground}, underlined: {line}");
        }
    }
}

/// Which of the fonts made of squares it is depends on how many of them the
/// letters need, and one list has letters of one kind.
#[test]
fn squares_are_as_many_as_letters_need() {
    // Beside those of eight.
    let with = |size: f32| {
        let mut fonts = fonts();
        let font = super::font::font(8);
        fonts.add(font, Face::Pixel, Some(size)).unwrap();
        fonts
    };
    let plate = Image::flat(SIZE.0, SIZE.1, BLUE);
    let canvas = |image| Canvas {
        coarse: true,
        nearest: Some(&|colour| colour),
        ..plain(image)
    };
    // Room for eight squares twice as large, or for twelve.
    let one = words("HOTEL", 20.0, 20.0, 2.0, WHITE);
    let image = plate.clone().with(&[&one]);
    let mut read = reading(&image, &[&one]);
    read.pieces[0].face = Face::Pixel;
    for (text, size) in [("나무", 12.0), ("MOON", 16.0)] {
        let outcomes = redraw(&canvas(&image), &read, &[Some(text)], &mut with(12.0)).1;
        assert_eq!(height(outcomes[0]), size, "{text}");
    }

    // A drawn letter would do for all lines but one.
    let lines = [8.0, 24.0, 40.0].map(|y| words("HOTEL", 20.0, y, 1.2, WHITE));
    let all: Vec<&Lettering> = lines.iter().collect();
    let image = plate.clone().with(&all);
    let read = reading(&image, &all);
    let one = [Some("MOON"); 3];
    let smooth = redraw(&canvas(&image), &read, &one, &mut with(9.0)).1;
    assert_eq!(smooth, [smooth[0]; 3]);
    assert!(height(smooth[0]) > 11.5, "{smooth:?}");
    let mut texts = one;
    texts[1] = Some("MOON HOTEL MILL MILL");
    let squares = redraw(&canvas(&image), &read, &texts, &mut with(9.0)).1;
    assert_eq!(squares, [squares[0]; 3]);
    assert_eq!(height(squares[0]), 9.0);
}

#[test]
fn colours_go_from_the_top_to_the_bottom() {
    let one = Lettering {
        fill: vec![YELLOW, RED],
        ..words("HOTEL", 20.0, 15.0, 3.0, WHITE)
    };
    let image = Image::textured(SIZE.0, SIZE.1).with(&[&one]);
    for coarse in [false, true] {
        let canvas = Canvas {
            coarse,
            ..plain(&image)
        };
        let read = reading(&image, &[&one]);
        let (out, _) = redraw(&canvas, &read, &[Some("나무 다리")], &mut fonts());
        let rows = |colour: Rgb| -> Vec<u32> {
            let all = (0..SIZE.1).flat_map(|y| (0..SIZE.0).map(move |x| (x, y)));
            let like = all.filter(|(x, y)| apart(out.at(*x, *y), colour) < 12);
            like.map(|(_, y)| y).collect()
        };
        let (yellow, red) = (rows(YELLOW), rows(RED));
        assert!(
            yellow.len() > 60 && red.len() > 60,
            "{} {}",
            yellow.len(),
            red.len()
        );
        assert!(yellow.iter().max() < red.iter().min());
    }
}

#[test]
fn a_text_may_have_more_or_fewer_lines_than_before() {
    let plate = Image::flat(SIZE.0, SIZE.1, BLUE);
    let (one, two) = (
        words("THE MOON HOTEL", 10.0, 25.0, 1.5, WHITE),
        words("THE MOON\nHOTEL", 10.0, 10.0, 2.0, WHITE),
    );
    let long = &"나무 다리 마을 ".repeat(4);
    // How many rows of letters there are, one after the other.
    let lines = |image: &Image| {
        let rows: Vec<u32> = image.unlike(&plate).map(|(_, y)| y).collect();
        let empty = (0..SIZE.1).filter(|y| rows.contains(&y.wrapping_sub(1)));
        empty.filter(|y| !rows.contains(y)).count()
    };
    for (old, text, count) in [
        // Two lines in the place of one would be smaller.
        (&one, "나무 다리\n마을", 1),
        (&one, long, 2),
        (&two, "나무", 1),
        (&two, "나무 다리\n마을", 2),
    ] {
        let image = plate.clone().with(&[old]);
        let canvas = Canvas {
            coarse: true,
            nearest: Some(&|colour| colour),
            ..plain(&image)
        };
        let read = reading(&image, &[old]);
        let (out, outcomes) = redraw(&canvas, &read, &[Some(text)], &mut fonts());
        assert!(height(outcomes[0]) >= 9.0, "{text:?}: {outcomes:?}");
        assert_eq!(lines(&out), count, "{text:?}");
    }
}

/// Words of a title that are far shorter than before stand side by side where
/// one above the other they would leave most of its place empty.
#[test]
fn a_title_fills_the_place_it_had() {
    let one = Lettering {
        align: Align::Center,
        ..words("HOTEL\nMELON", 41.0, 9.0, 2.0, WHITE)
    };
    let [left, _, right, _] = one.bounds().map(|at| at as u32);
    let plate = Image::flat(SIZE.0, SIZE.1, BLUE);
    let image = plate.clone().with(&[&one]);
    let mut read = reading(&image, &[&one]);
    // The first and the last column with letters, and how many rows of them
    // there are one below the other.
    let look = |out: &Image| {
        let (all, rows): (Vec<u32>, Vec<u32>) = out.unlike(&plate).unzip();
        let ends = (0..SIZE.1).filter(|y| rows.contains(y) && !rows.contains(&(y + 1)));
        let (first, last) = (*all.iter().min().unwrap(), *all.iter().max().unwrap());
        (first, last, ends.count())
    };
    read.pieces[0].face = Face::Block;
    let (title, _) = set(&image, &read, &["나\n다"]);
    let (first, last, lines) = look(&title);
    assert!(first >= left && last < right, "{first} to {last}");
    assert!(
        (last - first) * 10 > (right - left) * 9,
        "{first} to {last}"
    );
    assert_eq!(lines, 1);
    // Longer ones fill it as they are.
    let (title, _) = set(&image, &read, &["나무 다리\n마을 다리"]);
    assert_eq!(look(&title).2, 2);
    // Lettering that is no title stays as large as it was.
    read.pieces[0].face = Face::Sans;
    let (sign, outcomes) = set(&image, &read, &["나\n다"]);
    assert_eq!(look(&sign).2, 2);
    assert!(height(outcomes[0]) < 14.0 * 1.3 / 0.7);
}

/// Strokes of squares get as wide as the old ones were, unless many of the
/// gaps in the letters would close.
#[test]
fn strokes_get_wider_where_letters_stay_open() {
    // Squares of two pixels for strokes of three, and of one for two.
    for (square, width, stroke) in [(3.0, 112, 3), (2.0, 76, 1)] {
        let plate = Image::flat(width, 40, BLUE);
        let one = words("HOTEL", 4.0, 8.0, square, WHITE);
        let image = plate.clone().with(&[&one]);
        let mut read = reading(&image, &[&one]);
        read.pieces[0].face = Face::Pixel;
        let canvas = Canvas {
            coarse: true,
            ..plain(&image)
        };
        // A third of its gaps are one square wide.
        let texts = [Some("마을 나무 마을")];
        let (out, outcomes) = redraw(&canvas, &read, &texts, &mut fonts());
        assert_eq!(height(outcomes[0]), 8.0 * (square - 1.0));
        let rows = (0..40).map(|y| (0..width).map(move |x| (x, y)).collect::<Vec<_>>());
        let strokes = rows.flat_map(|row| {
            let runs = row.chunk_by(|a, b| out.at(a.0, a.1) == out.at(b.0, b.1));
            let white = runs.filter(|run| out.at(run[0].0, run[0].1) == [255; 4]);
            white.map(<[_]>::len).collect::<Vec<_>>()
        });
        assert_eq!(strokes.min(), Some(stroke));
    }
}

/// Letters of thin squares fall apart for whoever is far from a map, so a
/// list gets wide ones, though there is only just room for them.
#[test]
fn a_bold_list_on_a_map_stays_bold() {
    let mut fonts = fonts();
    let font = super::font::font(8);
    fonts.add(font, Face::Pixel, Some(16.0)).unwrap();
    let list = [("HOTEL", 9.0), ("MELON", 39.0), ("LINE", 69.0)]
        .map(|(text, y)| words(text, 20.0, y, 3.0, WHITE));
    let all: Vec<&Lettering> = list.iter().collect();
    for (ground, plate) in [
        ("one colour", Image::flat(SIZE.0, 100, BLUE)),
        ("nothing", Image::clear(SIZE.0, 100)),
    ] {
        let image = plate.clone().with(&all);
        let mut read = reading(&image, &all);
        read.pieces
            .iter_mut()
            .for_each(|piece| piece.face = Face::Pixel);
        let nearest = |colour| colour;
        let mut set = |on_a_map: bool| {
            let canvas = Canvas {
                coarse: true,
                nearest: if on_a_map { Some(&nearest) } else { None },
                ..plain(&image)
            };
            let texts = [Some("나무"), Some("다리"), Some("마을")];
            let (out, outcomes) = redraw(&canvas, &read, &texts, &mut fonts);
            let heights: Vec<f32> = outcomes.into_iter().map(height).collect();
            (out, heights)
        };
        let (out, heights) = set(true);
        assert_eq!(heights, [32.0; 3], "{ground}");
        let rows: Vec<u32> = out.unlike(&plate).map(|(_, y)| y).collect();
        let tops: Vec<u32> = (1..100)
            .filter(|y| rows.contains(y) && !rows.contains(&(y - 1)))
            .collect();
        assert_eq!(tops, [tops[0], tops[0] + 30, tops[0] + 60], "{ground}");
        // Nobody is far from a button.
        assert_eq!(set(false).1, [16.0; 3], "{ground}");
    }
}

#[test]
fn no_letter_is_cut_at_the_edge() {
    let plate = Image::flat(SIZE.0, SIZE.1, BLUE);
    let ink = |at: (f32, f32), angle: f32| {
        let one = Lettering {
            angle,
            ..words("HOTEL", at.0, at.1, 2.0, WHITE)
        };
        let image = plate.clone().with(&[&one]);
        let (out, outcomes) = set(&image, &reading(&image, &[&one]), &["나무"]);
        let light = |(x, y): (u32, u32)| f32::from(out.at(x, y)[0] - BLUE[0]);
        // Where there is less room they may be smaller.
        out.unlike(&plate).map(light).sum::<f32>() / height(outcomes[0]).powi(2)
    };
    let (wide, high) = (SIZE.0 as f32 - 58.0, SIZE.1 as f32 - 14.0);
    for angle in [0.0, 15.0] {
        let whole = ink((55.0, 30.0), angle);
        for at in [(0.0, 0.0), (wide, 0.0), (0.0, high), (wide, high)] {
            let share = ink(at, angle) / whole;
            assert!(
                (0.98..1.02).contains(&share),
                "{share} of it at {at:?}, {angle}"
            );
        }
    }
}

#[test]
fn lines_of_a_list_stay_alike() {
    let plate = Image::flat(SIZE.0, 100, BLUE);
    let line = |text, y| Lettering {
        soft: true,
        outline: Some((BLACK, 0.6)),
        depth: Some((BLACK, (0.0, 1.5))),
        ..words(text, 12.3, y, 1.7, WHITE)
    };
    // One has a tail, and each is at another part of a pixel.
    let list = [
        line("THE MILL", 8.0),
        line("Tp MOON", 28.3),
        line("HOTEL", 48.6),
        line("LINE", 68.9),
    ];
    let all: Vec<&Lettering> = list.iter().collect();
    let image = plate.clone().with(&all);
    let read = reading(&image, &all);
    for coarse in [false, true] {
        let mut read = read.clone();
        if coarse {
            read.pieces
                .iter_mut()
                .for_each(|piece| piece.face = Face::Pixel);
        }
        let canvas = Canvas {
            coarse,
            ..plain(&image)
        };
        let texts = [Some("나무 다리"); 4];
        let (out, outcomes) = redraw(&canvas, &read, &texts, &mut fonts());
        assert_eq!(outcomes, [outcomes[0]; 4], "one size");
        let row = |y: u32| -> Vec<[u8; 4]> { (0..SIZE.0).map(|x| out.at(x, y)).collect() };
        let empty = plate.pixels[..SIZE.0 as usize].to_vec();
        let tops: Vec<u32> = (1..100)
            .filter(|y| row(*y) != empty && row(*y - 1) == empty)
            .collect();
        assert_eq!(tops.len(), 4, "{tops:?}");
        for (at, top) in tops.iter().enumerate() {
            let due = tops[0] as f32 + 20.3 * at as f32;
            assert!((*top as f32 - due).abs() <= 1.0, "{tops:?}");
        }
        // Made of squares, not one of them differs.
        for (y, top) in (0..18).flat_map(|y| tops.iter().map(move |top| (y, top))) {
            assert!(
                !coarse || row(top + y) == row(tops[0] + y),
                "row {y} of {top}"
            );
        }
    }

    // A text too long for its place makes no other small.
    let long = "나무 다리 마을 ".repeat(3);
    let alone = set(&image, &read, &["나무"; 4]).1;
    let beside = set(&image, &read, &["나무", &long, "나무", "나무"]).1;
    assert!(height(beside[1]) < height(alone[1]) * 0.6);
    assert_eq!(beside[0], alone[0]);
    assert_eq!(beside[2], alone[2]);
}

#[test]
fn signs_get_no_line_of_their_own() {
    for (text, one) in [
        ("64% 더\n!!!", "64% 더!!!"),
        ("나무\n - \n다리\n?", "나무-\n다리?"),
        ("- 나무\n- 다리", "- 나무\n- 다리"),
        ("!!!\n나무\n\n5", "!!!\n나무\n\n5"),
    ] {
        assert_eq!(with_signs(text), one);
    }
}

#[test]
fn a_picture_of_few_colours_gets_no_others() {
    let few = [WHITE, BLACK, RED, BLUE];
    let nearest = |[r, g, b]: Rgb| {
        let far = |colour: &&Rgb| apart([r, g, b, 255], **colour);
        *few.iter().min_by_key(far).unwrap()
    };
    let one = Lettering {
        depth: Some((BLACK, (0.0, 2.0))),
        ..words("HOTEL", 20.0, 20.0, 2.0, WHITE)
    };
    for (ground, plate) in grounds() {
        for (face, angle) in [(Face::Pixel, 0.0), (Face::Sans, 0.0), (Face::Sans, 15.0)] {
            let one = Lettering {
                angle,
                ..one.clone()
            };
            let image = plate.clone().with(&[&one]);
            let mut read = reading(&image, &[&one]);
            read.pieces[0].face = face;
            let canvas = Canvas {
                nearest: Some(&nearest),
                coarse: true,
                ..plain(&image)
            };
            let (out, outcomes) = redraw(&canvas, &read, &[Some("나무 다리")], &mut fonts());
            height(outcomes[0]);
            let allowed = |[r, g, b, a]: &[u8; 4]| match a {
                0 => true,
                255 => few.contains(&[*r, *g, *b]),
                _ => false,
            };
            let odd = out.pixels.iter().find(|pixel| !allowed(pixel));
            assert_eq!(odd, None, "{face:?} at {angle} on {ground}");
            // In a picture whose pixels somebody put there one by one, no
            // letter ends with half of one either.
            let canvas = Canvas {
                nearest: None,
                ..canvas
            };
            let (out, _) = redraw(&canvas, &read, &[Some("나무 다리")], &mut fonts());
            let odd = out.pixels.iter().find(|pixel| !allowed(pixel));
            assert_eq!(odd, None, "{face:?} at {angle} on {ground}, by hand");
        }
    }
}
