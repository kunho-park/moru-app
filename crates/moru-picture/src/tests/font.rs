//! Letters of a few squares, as fonts and for whoever draws lettering here.

use write_fonts::FontBuilder;
use write_fonts::read::tables::glyf::CurvePoint;
use write_fonts::tables::glyf::{Contour, GlyfLocaBuilder, Glyph, SimpleGlyph};
use write_fonts::tables::{
    cmap::Cmap,
    head::Head,
    hhea::Hhea,
    hmtx::{Hmtx, LongMetric},
    maxp::Maxp,
    name::{Name, NameRecord},
};
use write_fonts::types::{FWord, GlyphId, NameId, UfWord};

/// How many squares high a capital is.
pub const HIGH: usize = 7;

/// A letter the font knows by name and has no shape for.
pub const BLANK: char = '\u{e000}';

/// From the top of a capital down, what hangs below a line at the end.
#[rustfmt::skip]
const LETTERS: [(char, &[&str]); 17] = [
    ('D', &["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####."]),
    ('E', &["#####", "#....", "#....", "####.", "#....", "#....", "#####"]),
    ('H', &["#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"]),
    ('I', &["#", "#", "#", "#", "#", "#", "#"]),
    ('L', &["#....", "#....", "#....", "#....", "#....", "#....", "#####"]),
    ('M', &["#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#"]),
    ('N', &["#...#", "##..#", "##..#", "#.#.#", "#..##", "#..##", "#...#"]),
    ('O', &[".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."]),
    ('T', &["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."]),
    ('W', &["#...#", "#...#", "#...#", "#.#.#", "#.#.#", "##.##", "#...#"]),
    ('p', &["....", "....", "###.", "#..#", "#..#", "###.", "#...", "#...", "#..."]),
    ('나', &["#...#.", "#...#.", "#...##", "#...#.", "###.#.", "....#.", "....#."]),
    ('다', &["###.#.", "#...#.", "#...##", "#...#.", "###.#.", "....#.", "....#."]),
    ('리', &["###.#", "..#.#", "###.#", "#...#", "###.#", "....#", "....#"]),
    ('마', &["###.#.", "#.#.#.", "#.#.##", "#.#.#.", "###.#.", "....#.", "....#."]),
    ('무', &[".####.", ".#..#.", ".####.", "......", "######", "..#...", "..#..."]),
    ('을', &[".####.", ".####.", "......", "######", ".####.", "...#..", ".####."]),
];

/// The squares of a letter, by their column and their row from the top of a
/// capital, and how many columns it takes with the gap behind it.
pub fn squares(letter: char) -> (impl Iterator<Item = (usize, usize)>, usize) {
    let rows = LETTERS
        .iter()
        .find(|(of, _)| *of == letter)
        .map_or(&["", "", ""] as &[&str], |(_, rows)| rows);
    let squares = rows.iter().enumerate().flat_map(|(y, row)| {
        let on = row.bytes().enumerate().filter(|(_, c)| *c == b'#');
        on.map(move |(x, _)| (x, y))
    });
    (squares, rows[0].len().max(3) + 1)
}

/// The font: `em` squares make its size, and each of them a box.
pub fn font(em: u16) -> Vec<u8> {
    const SQUARE: i16 = 100;
    let mut shapes = GlyfLocaBuilder::new();
    let mut widths = vec![LongMetric::new(4 * SQUARE as u16, 0)];
    shapes.add_glyph(&Glyph::Empty).unwrap();
    let letters = || {
        LETTERS
            .map(|(letter, _)| letter)
            .into_iter()
            .chain([' ', BLANK])
    };
    for letter in letters() {
        let (squares, wide) = squares(letter);
        let contours = squares.map(|(x, y)| {
            let (left, top) = (x as i16 * SQUARE, (HIGH as i16 - y as i16) * SQUARE);
            let (right, bottom) = (left + SQUARE, top - SQUARE);
            let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
            Contour::from(corners.map(|(x, y)| CurvePoint::on_curve(x, y)).to_vec())
        });
        let mut shape = SimpleGlyph {
            contours: contours.collect(),
            ..SimpleGlyph::default()
        };
        shape.recompute_bounding_box();
        match shape.contours.is_empty() {
            true => shapes.add_glyph(&Glyph::Empty).unwrap(),
            false => shapes.add_glyph(&shape).unwrap(),
        };
        widths.push(LongMetric::new(wide as u16 * SQUARE as u16, 0));
    }
    let (glyf, loca, format) = shapes.build();
    let mappings = letters()
        .zip(1..)
        .map(|(letter, id)| (letter, GlyphId::new(id)));
    let family = NameRecord::new(
        3,
        1,
        0x409,
        NameId::FAMILY_NAME,
        "Squares".to_owned().into(),
    );
    let count = widths.len() as u16;
    let mut font = FontBuilder::new();
    font.add_table(&Head {
        units_per_em: em * SQUARE as u16,
        index_to_loc_format: format as i16,
        ..Head::default()
    })
    .unwrap()
    .add_table(&Hhea {
        ascender: FWord::new(HIGH as i16 * SQUARE),
        descender: FWord::new(-2 * SQUARE),
        advance_width_max: UfWord::new(em * SQUARE as u16),
        number_of_h_metrics: count,
        ..Hhea::default()
    })
    .unwrap()
    .add_table(&Hmtx::new(widths, Vec::new()))
    .unwrap()
    .add_table(&Maxp::new(count))
    .unwrap()
    .add_table(&Cmap::from_mappings(mappings).unwrap())
    .unwrap()
    .add_table(&Name::new(vec![family]))
    .unwrap()
    .add_table(&glyf)
    .unwrap()
    .add_table(&loca)
    .unwrap();
    font.build()
}
