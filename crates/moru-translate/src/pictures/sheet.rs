//! Pictures as a model gets them: large enough that small letters can be
//! read, on grey where they are see-through, and many on one numbered sheet.

use moru_picture::Image;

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
            false => Scale::Up((SMALL / side).clamp(1, 8)),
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

    fn set(&mut self, x: u32, y: u32, colour: [u8; 3]) {
        self.pixels[y as usize * self.width as usize + x as usize] = colour;
    }

    fn put(&mut self, image: &Image, scale: Scale, (left, top): (u32, u32)) {
        let (width, height) = scale.size(image);
        for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
            self.set(left + x, top + y, scale.at(image, x, y));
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
        let height = (self.pixels.len() / self.width.max(1) as usize) as u32;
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
