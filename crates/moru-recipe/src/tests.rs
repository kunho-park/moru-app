#[path = "../../moru-picture/src/tests/font.rs"]
mod squares;

use moru_picture::{Align, Colour, Face, Role, Weight};

use super::*;

const FACES: [Face; 9] = [
    Face::Pixel,
    Face::Sans,
    Face::Condensed,
    Face::Rounded,
    Face::Serif,
    Face::Blackletter,
    Face::Hand,
    Face::Brush,
    Face::Block,
];

fn look(face: Face, weight: Weight) -> Look {
    Look {
        face,
        weight,
        coarse: true,
    }
}

fn names(locale: &str, look: Look) -> Vec<(&'static str, Face, Option<f32>)> {
    Catalogue::of(locale)
        .fonts(look)
        .map(|(font, face, size)| (font.name, face, size))
        .collect()
}

#[test]
fn a_look_takes_its_own_font_and_the_sans_of_its_language() {
    let smooth = |locale: &str, face: Face| {
        let look = Look {
            coarse: false,
            ..look(face, Weight::Black)
        };
        names(locale, look)
    };
    assert_eq!(
        smooth("ko_kr", Face::Block),
        [
            ("Do Hyeon", Face::Block, None),
            ("Pretendard", Face::Sans, None)
        ]
    );
    // Korean has no blackletter and Tamil no squares.
    let [closest, _] = smooth("ko_kr", Face::Blackletter)[..] else {
        panic!("a font and the sans behind it");
    };
    assert_eq!(closest, ("Nanum Myeongjo", Face::Serif, None));
    for face in FACES {
        let sans = [("Noto Sans Tamil", Face::Sans, None); 2];
        assert_eq!(smooth("ta_in", face), sans);
        assert_eq!(names("ta_in", look(face, Weight::Bold)), sans);
        // A language nobody chose fonts for.
        let sans = ("Noto Sans", Face::Sans, None);
        assert_eq!(smooth("tlh_aa", face).last(), Some(&sans));
    }
}

#[test]
fn only_letters_of_squares_need_the_largest_squares() {
    let small = [
        ("Galmuri7", Face::Pixel, Some(8.0)),
        ("Galmuri9", Face::Pixel, Some(10.0)),
        ("Galmuri11", Face::Pixel, Some(12.0)),
    ];
    let brush = names("ko_kr", look(Face::Brush, Weight::Regular));
    assert_eq!(brush[0], ("East Sea Dokdo", Face::Brush, None));
    assert_eq!(brush[2..], small);
    let pixel = names("ko_kr", look(Face::Pixel, Weight::Regular));
    // As it is for tilted lettering, which is drawn like any other.
    assert_eq!(pixel[0], ("Galmuri14", Face::Pixel, None));
    // And for letters that are none of squares after all.
    assert_eq!(pixel[2], ("Do Hyeon", Face::Block, None));
    assert_eq!(pixel[3..6], small);
    assert_eq!(pixel[6..], [("Galmuri14", Face::Pixel, Some(15.0))]);
    // Where it is the only one it has to do for small letters too.
    let thai = names("th_th", look(Face::Brush, Weight::Regular));
    assert_eq!(thai[2..], [("Unifont", Face::Pixel, Some(16.0))]);
}

#[test]
fn a_file_is_wanted_once_for_all_it_is_for() {
    let looks = [Face::Block, Face::Condensed, Face::Block].map(|face| Look {
        coarse: false,
        ..look(face, Weight::Bold)
    });
    let wanted = Wanted::all(Catalogue::of("ko_kr"), looks);
    let uses: Vec<_> = wanted
        .iter()
        .map(|file| (file.font.name, &file.uses[..]))
        .collect();
    assert_eq!(
        uses,
        [
            (
                "Do Hyeon",
                &[(Face::Block, None), (Face::Condensed, None)][..]
            ),
            ("Pretendard", &[(Face::Sans, None)])
        ]
    );
}

#[test]
fn a_bold_look_takes_the_bold_file() {
    let file = |weight| Catalogue::of("ja_jp").smooth(Face::Serif, weight).1.sha256;
    assert_ne!(file(Weight::Regular), file(Weight::Bold));
    assert_eq!(file(Weight::Bold), file(Weight::Black));
}

#[test]
fn the_ways_to_write_chinese_and_serbian_have_their_own_fonts() {
    let name = |locale, face| Catalogue::of(locale).smooth(face, Weight::Black).1.name;
    assert_eq!(name("zh_cn", Face::Sans), "Noto Sans SC");
    for locale in ["zh_tw", "zh_HK", "lzh"] {
        assert_eq!(name(locale, Face::Sans), "Noto Sans TC");
    }
    assert_eq!(name("sr_sp", Face::Block), "Russo One");
    assert_eq!(name("sr_cs", Face::Block), "Bungee");
}

/// "HELLO" in squares of three pixels on one colour.
fn sign() -> (Image, Reading) {
    let mut image = Image {
        width: 120,
        height: 40,
        pixels: vec![[30, 50, 90, 255]; 120 * 40],
    };
    let mut left = 16;
    for letter in "HELLO".chars() {
        let (squares, wide) = squares::squares(letter);
        for (column, row) in squares {
            for (x, y) in (0..9).map(|at| (at % 3, at / 3)) {
                let (x, y) = (left + column * 3 + x, 9 + row * 3 + y);
                image.pixels[y * 120 + x] = [250, 250, 250, 255];
            }
        }
        left += wide * 3;
    }
    let piece = Piece {
        text: "HELLO".into(),
        bounds: [
            16.0 / 0.12,
            9.0 / 0.04,
            (left - 3) as f32 / 0.12,
            30.0 / 0.04,
        ],
        angle: 0.0,
        align: Align::Center,
        role: Role::Words,
        face: Face::Sans,
        weight: Weight::Regular,
        color: Colour([250; 3]),
        outline: None,
        depth: None,
    };
    let reading = Reading {
        about: "a sign".into(),
        pieces: vec![piece],
    };
    (image, reading)
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::new(false);
    fonts.add(squares::font(10), Face::Sans, None).unwrap();
    fonts
}

/// Whoever gets the recipe as a file draws the same as who made it, and as one
/// who still knows what was written there.
#[test]
fn a_recipe_draws_what_the_reading_would() {
    let (image, reading) = sign();
    let png = png_of(image.clone());
    let texts = [Some("나무 다리")];
    let recipe = Recipe::new(&png, false, &reading, &texts);
    let file = serde_json::to_vec(&recipe).unwrap();
    let passed_on: Recipe = serde_json::from_slice(&file).unwrap();
    assert_eq!(passed_on, recipe);
    assert!(!String::from_utf8(file).unwrap().contains("HELLO"));

    let canvas = Canvas {
        image: &image,
        plate: None,
        nearest: None,
        coarse: false,
    };
    let known = redraw(&canvas, &reading, &texts, &mut fonts());
    let drawn = passed_on.draw(&open(&png).unwrap(), &mut fonts());
    assert!(is_whole(&drawn.1) && drawn.0 != image);
    assert!(drawn == known);
}

#[test]
fn a_piece_stays_without_a_text_and_with_the_same_one() {
    let (image, reading) = sign();
    let png = png_of(image.clone());
    for (text, new) in [(None, ""), (Some("Hello!"), "xxxxx")] {
        let recipe = Recipe::new(&png, false, &reading, &[text]);
        assert_eq!(
            (&*recipe.pieces[0].was, &*recipe.pieces[0].new.text),
            ("xxxxx", new)
        );
        assert!(recipe.fonts(Catalogue::of("ko_kr")).is_empty());
        let nowhere = Path::new("no fonts");
        let drawn = draw("ko_kr", &png, &recipe, nowhere).unwrap();
        assert!(open(&drawn).unwrap() == image);
    }
}

#[test]
fn a_picture_waits_for_its_fonts_and_is_the_one_that_was_read() {
    let (image, reading) = sign();
    let png = png_of(image);
    let recipe = Recipe::new(&png, false, &reading, &[Some("나무 다리")]);
    let folder = tempfile::tempdir().unwrap();
    let sans = Catalogue::of("ko_kr").smooth(Face::Sans, Weight::Regular).1;
    let missing = |png: &[u8]| match draw("ko_kr", png, &recipe, folder.path()) {
        Err(Undrawn::Fonts(fonts)) => fonts.iter().map(|font| font.sha256).collect(),
        Err(Undrawn::Stays(_)) => Vec::new(),
        Ok(_) => panic!("it has no font"),
    };
    assert_eq!(missing(&png), [sans.sha256]);
    // Half of one is none.
    let file = folder.path().join(format!("{}.ttf", sans.sha256));
    fs::write(file, "half a font").unwrap();
    assert_eq!(missing(&png), [sans.sha256]);
    assert!(missing(b"another file").is_empty());
}
