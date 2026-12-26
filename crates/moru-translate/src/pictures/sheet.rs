//! Pictures as a model gets them: large enough that small letters can be
//! read, on grey where they are see-through, and many on one numbered sheet.

use moru_picture::{Image, Piece};

/// Pictures on one sheet.
pub(super) const PICTURES: usize = 20;
const COLUMNS: u32 = 5;
const CELL: u32 = 240;
const GAP: u32 = 8;
const LABEL: u32 = 28;

/// The side a picture alone is blown up to at least, and cut down to at most.
const SMALL: u32 = 1024;
const LARGE: u32 = 2048;
const GREY: u8 = 112;

/// How often a pixel is repeated, or how many become one.
#[derive(Clone, Copy)]
enum Scale {
    Up(u32),
    Down(u32),
}

impl Scale {
    fn of(image: &Image) -> Self {
        let side = image.width.max(image.height).max(1);
        match side > LARGE {
            true => Scale::Down(side.div_ceil(LARGE)),
            false => Scale::Up(SMALL.div_ceil(side).min(8)),
        }
    }

    fn into(image: &Image, side: u32) -> Self {
        let own = image.width.max(image.height).max(1);
        match own > side {
            true => Scale::Down(own.div_ceil(side)),
            false => Scale::Up((side / own).clamp(1, 8)),
        }
    }

    fn size(self, image: &Image) -> (u32, u32) {
        let of = |length: u32| match self {
            Scale::Up(times) => length * times,
            Scale::Down(times) => length.div_ceil(times),
        };
        (of(image.width), of(image.height))
    }

    fn at(self, image: &Image, x: u32, y: u32) -> [u8; 3] {
        let pixel = |x: u32, y: u32| image.pixels[(y * image.width + x) as usize];
        match self {
            Scale::Up(times) => on_grey(pixel(x / times, y / times)),
            Scale::Down(times) => {
                let across = x * times..((x + 1) * times).min(image.width);
                let down = y * times..((y + 1) * times).min(image.height);
                let count = (across.len() * down.len()).max(1) as u32;
                let mut sum = [0u32; 3];
                for (x, y) in down.flat_map(|y| across.clone().map(move |x| (x, y))) {
                    let colour = on_grey(pixel(x, y));
                    (0..3).for_each(|c| sum[c] += u32::from(colour[c]));
                }
                sum.map(|c| (c / count) as u8)
            }
        }
    }
}

fn on_grey([r, g, b, a]: [u8; 4]) -> [u8; 3] {
    let a = u32::from(a);
    [r, g, b].map(|c| ((u32::from(c) * a + u32::from(GREY) * (255 - a)) / 255) as u8)
}

/// How large [`alone`] makes a picture.
pub(super) fn size(image: &Image) -> (u32, u32) {
    Scale::of(image).size(image)
}

pub(super) fn alone(image: &Image) -> Vec<u8> {
    let scale = Scale::of(image);
    let (width, height) = scale.size(image);
    let mut sheet = Sheet::new(width, height);
    sheet.put(image, scale, (0, 0));
    sheet.png()
}

/// How the pieces are cut out for one look.
#[derive(Clone, Copy)]
pub(super) struct Look {
    /// How high a line is.
    line: f32,
    /// -1 turns tilted lettering the other way round.
    pub turn: f32,
}

/// One after the other, until a text is sure. Models misread letters by their
/// size, and larger ones are not read better: Luna had 1 of 100 wrong at 48
/// pixels a line, 4 at 40 and 10 at 96, and never the same ones.
pub(super) const LOOKS: [Look; 3] = [
    Look {
        line: 48.0,
        turn: 1.0,
    },
    Look {
        line: 40.0,
        turn: -1.0,
    },
    Look {
        line: 56.0,
        turn: 1.0,
    },
];
/// The widest a cut-out gets.
const CUTOUT: f32 = 1000.0;
/// How high a sheet of them gets: a model sees a longer one smaller.
const SHEET: u32 = 1200;

/// The lettering of `pieces` upright and enlarged for `look`, on as few sheets
/// as hold them, and how many are on each.
pub(super) fn cutouts(image: &Image, pieces: &[&Piece], look: Look) -> Vec<(usize, Vec<u8>)> {
    let cuts: Vec<Sheet> = pieces
        .iter()
        .map(|piece| cut_out(image, piece, look))
        .collect();
    let mut sheets: Vec<Vec<Sheet>> = Vec::new();
    let mut left = 0;
    for cut in cuts {
        let height = cut.height() + LABEL + GAP;
        if height > left {
            sheets.push(Vec::new());
            left = SHEET;
        }
        left = left.saturating_sub(height);
        sheets.last_mut().expect("there is one").push(cut);
    }
    let sheet = |cuts: &Vec<Sheet>| {
        let width = cuts.iter().map(|cut| cut.width).max().unwrap_or(1);
        let height = cuts.iter().map(|cut| cut.height() + LABEL + GAP).sum();
        let mut sheet = Sheet::new(width + GAP, height);
        let mut top = 0;
        for (number, cut) in (1u32..).zip(cuts) {
            sheet.number(number, (0, top));
            sheet.paste(cut, top + LABEL);
            top += cut.height() + LABEL + GAP;
        }
        (cuts.len(), sheet.png())
    };
    sheets.iter().map(sheet).collect()
}

fn cut_out(image: &Image, piece: &Piece, look: Look) -> Sheet {
    let [left, top, right, bottom] = piece.bounds;
    let (across, down) = (image.width as f32 / 1000.0, image.height as f32 / 1000.0);
    let line = (bottom - top) * down / piece.text.lines().count().max(1) as f32;
    let around = 2.0 + line * 0.15;
    let width = ((right - left) * across + 2.0 * around).max(1.0);
    let height = ((bottom - top) * down + 2.0 * around).max(1.0);
    let scale = (look.line / line.max(1.0)).clamp(1.0, 12.0);
    let scale = scale.min(CUTOUT / width);
    let (sin, cos) = (piece.angle * look.turn).to_radians().sin_cos();
    let middle = ((left + right) / 2.0 * across, (top + bottom) / 2.0 * down);
    let size = |length: f32| (length * scale).round().max(1.0) as u32;
    // Made smaller, a pixel is the average of several.
    let each = (1.0 / scale).ceil().max(1.0) as u32;
    let pixel = |x: f32, y: f32| {
        let (dx, dy) = (x / scale - width / 2.0, y / scale - height / 2.0);
        let x = (middle.0 + dx * cos + dy * sin).floor();
        let y = (middle.1 - dx * sin + dy * cos).floor();
        let inside = x >= 0.0 && y >= 0.0 && x < image.width as f32 && y < image.height as f32;
        match inside {
            true => on_grey(image.pixels[(y as u32 * image.width + x as u32) as usize]),
            false => [GREY; 3],
        }
    };
    let (columns, rows) = (size(width), size(height));
    let mut pixels = Vec::with_capacity(columns as usize * rows as usize);
    for (x, y) in (0..rows).flat_map(|y| (0..columns).map(move |x| (x, y))) {
        let mut sum = [0u32; 3];
        for (dx, dy) in (0..each).flat_map(|dy| (0..each).map(move |dx| (dx, dy))) {
            let part = |at: u32, step: u32| at as f32 + (step as f32 + 0.5) / each as f32;
            let colour = pixel(part(x, dx), part(y, dy));
            (0..3).for_each(|c| sum[c] += u32::from(colour[c]));
        }
        pixels.push(sum.map(|c| (c / (each * each)) as u8));
    }
    Sheet {
        width: columns,
        pixels,
    }
}

/// `images` with their numbers from 1, row by row.
pub(super) fn numbered(images: &[Image]) -> Vec<u8> {
    let count = images.len() as u32;
    let columns = count.clamp(1, COLUMNS);
    let (across, down) = (CELL + GAP, CELL + LABEL + GAP);
    let mut sheet = Sheet::new(columns * across + GAP, count.div_ceil(columns) * down + GAP);
    for (at, image) in (0u32..).zip(images) {
        let (left, top) = (GAP + at % columns * across, GAP + at / columns * down);
        sheet.number(at + 1, (left, top));
        sheet.put(image, Scale::into(image, CELL), (left, top + LABEL));
    }
    sheet.png()
}

struct Sheet {
    width: u32,
    pixels: Vec<[u8; 3]>,
}

/// The rows of the digits, three pixels each.
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

impl Sheet {
    fn new(width: u32, height: u32) -> Self {
        Sheet {
            width,
            pixels: vec![[GREY; 3]; width as usize * height as usize],
        }
    }

    fn height(&self) -> u32 {
        (self.pixels.len() / self.width.max(1) as usize) as u32
    }

    fn set(&mut self, x: u32, y: u32, colour: [u8; 3]) {
        self.pixels[y as usize * self.width as usize + x as usize] = colour;
    }

    fn put(&mut self, image: &Image, scale: Scale, (left, top): (u32, u32)) {
        let (width, height) = scale.size(image);
        for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
            self.set(left + x, top + y, scale.at(image, x, y));
        }
    }

    /// `other` at the left, `top` down.
    fn paste(&mut self, other: &Sheet, top: u32) {
        let rows = other.pixels.chunks(other.width.max(1) as usize);
        for (y, row) in (top..).zip(rows) {
            let start = y as usize * self.width as usize;
            self.pixels[start..start + row.len()].copy_from_slice(row);
        }
    }

    fn number(&mut self, number: u32, (left, top): (u32, u32)) {
        const TIMES: u32 = 4;
        for (place, digit) in (0u32..).zip(number.to_string().bytes()) {
            let rows = DIGITS[usize::from(digit - b'0')];
            for (x, y) in (0..5 * TIMES).flat_map(|y| (0..3 * TIMES).map(move |x| (x, y))) {
                if rows[(y / TIMES) as usize] >> (2 - x / TIMES) & 1 == 1 {
                    self.set(left + place * 4 * TIMES + x, top + 2 + y, [255; 3]);
                }
            }
        }
    }

    fn png(self) -> Vec<u8> {
        let mut out = Vec::new();
        let height = self.height();
        let mut encoder = png::Encoder::new(&mut out, self.width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        encoder
            .write_header()
            .and_then(|mut writer| writer.write_image_data(self.pixels.as_flattened()))
            .expect("a picture of some size fits into memory");
        out
    }
}
