//! Pictures with lettering, of which it is known what is behind the letters.

use super::font::{HIGH, squares};
use crate::{Align, Colour, Face, Image, Piece, Reading, Role, Weight};

pub type Rgb = [u8; 3];

pub const WHITE: Rgb = [255; 3];
pub const BLACK: Rgb = [0; 3];
pub const RED: Rgb = [200, 30, 30];
pub const BLUE: Rgb = [40, 70, 180];
pub const GREEN: Rgb = [40, 110, 60];
pub const YELLOW: Rgb = [240, 230, 40];
pub const ORANGE: Rgb = [250, 160, 30];
/// Nothing here has it but what is drawn in it.
pub const PINK: Rgb = [230, 20, 220];
/// What is around a button.
pub const FRAME: Rgb = [215, 110, 60];

impl Image {
    pub fn painted(width: u32, height: u32, colour: impl Fn(u32, u32) -> [u8; 4]) -> Self {
        let places = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        Image {
            width,
            height,
            pixels: places.map(|(x, y)| colour(x, y)).collect(),
        }
    }

    pub fn flat(width: u32, height: u32, [r, g, b]: Rgb) -> Self {
        Self::painted(width, height, |_, _| [r, g, b, 255])
    }

    pub fn clear(width: u32, height: u32) -> Self {
        Self::painted(width, height, |_, _| [0; 4])
    }

    /// Leaves and earth: no two pixels are alike, and none is like a letter.
    pub fn textured(width: u32, height: u32) -> Self {
        Self::painted(width, height, |x, y| {
            let wave = |a: f32, b: f32| ((x as f32 * a).sin() + (y as f32 * b).cos()) * 0.25 + 0.5;
            let grain = f32::from(noise(x, y)) / 255.0;
            let light = wave(0.11, 0.17) * 0.6 + grain * 0.4;
            let [r, g, b] = [70.0, 90.0, 40.0].map(|c| (c * (0.5 + light)) as u8);
            [r + (wave(0.05, 0.03) * 60.0) as u8, g, b, 255]
        })
    }

    /// Boards in a frame, lighter in the middle and with a line between two of
    /// them, as somebody draws a button pixel by pixel.
    pub fn button() -> Self {
        Self::painted(64, 64, |x, y| {
            let far = (x as f32 - 32.0).hypot((y as f32 - 32.0) * 1.4);
            let [r, g, b] = match () {
                () if !(6..58).contains(&x) || !(8..56).contains(&y) => FRAME,
                () if (y == 20 || y == 44) && far > 26.0 => [200, 80, 40],
                () if y == 20 || y == 44 || far > 30.0 => [235, 170, 75],
                () if far > 22.0 => [240, 190, 120],
                () => [250, 210, 160],
            };
            [r, g, b, 255]
        })
    }

    /// Something with a line around it, on a button from `top` down.
    pub fn tool(&mut self, top: u32, line: Rgb) {
        self.block([24, top, 40, top + 18], line);
        self.block([25, top + 1, 39, top + 14], YELLOW);
        self.block([25, top + 14, 39, top + 17], [215, 70, 0]);
    }

    /// Fill the part from `left` and `top` up to `right` and `bottom`.
    pub fn block(&mut self, [left, top, right, bottom]: [u32; 4], [r, g, b]: Rgb) {
        for (x, y) in (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y))) {
            *self.at_mut(x, y) = [r, g, b, 255];
        }
    }

    /// Fill what is up to `half` its width and height around a middle, turned
    /// like lettering.
    pub fn label(&mut self, (x0, y0): (f32, f32), half: (f32, f32), angle: f32, colour: Rgb) {
        let (sin, cos) = angle.to_radians().sin_cos();
        let ([r, g, b], wide, high) = (colour, self.width, self.height);
        for (x, y) in (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))) {
            let (u, v) = (x as f32 + 0.5 - x0, y as f32 + 0.5 - y0);
            let (u, v) = (u * cos - v * sin, u * sin + v * cos);
            if u.abs() <= half.0 && v.abs() <= half.1 {
                *self.at_mut(x, y) = [r, g, b, 255];
            }
        }
    }

    pub fn with(mut self, lettering: &[&Lettering]) -> Self {
        lettering.iter().for_each(|one| one.draw(&mut self));
        self
    }

    /// Where it is not like another picture.
    pub fn unlike<'a>(&'a self, other: &'a Image) -> impl Iterator<Item = (u32, u32)> + 'a {
        let places = (0..self.height).flat_map(|y| (0..self.width).map(move |x| (x, y)));
        places.filter(|(x, y)| self.at(*x, *y) != other.at(*x, *y))
    }
}

/// How much the channel two colours are least alike in differs.
pub fn apart([r, g, b, _]: [u8; 4], other: Rgb) -> u32 {
    let channels = [r, g, b].into_iter().zip(other);
    channels.map(|(a, b)| a.abs_diff(b).into()).max().unwrap()
}

/// The same at the same place on every run.
fn noise(x: u32, y: u32) -> u8 {
    let mixed =
        (x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77)).wrapping_mul(0xc2b2_ae3d);
    (mixed ^ mixed >> 15).to_be_bytes()[1]
}

/// Lettering as somebody drew it.
#[derive(Clone)]
pub struct Lettering {
    pub text: &'static str,
    /// Where its letters begin, before they are turned about the middle of
    /// their box.
    pub at: (f32, f32),
    /// How many pixels one of a letter's squares is wide and high.
    pub square: f32,
    pub angle: f32,
    pub align: Align,
    /// From the top of its box to the bottom.
    pub fill: Vec<Rgb>,
    pub outline: Option<(Rgb, f32)>,
    pub depth: Option<(Rgb, (f32, f32))>,
    /// Whether a pixel at its edge can be half letter.
    pub soft: bool,
}

/// Words without anything around them, their squares `square` pixels large.
pub fn words(text: &'static str, x: f32, y: f32, square: f32, colour: Rgb) -> Lettering {
    Lettering {
        text,
        at: (x, y),
        square,
        angle: 0.0,
        align: Align::Left,
        fill: vec![colour],
        outline: None,
        depth: None,
        soft: false,
    }
}

/// Words on a button, with a shadow in the colour of its frame or in two
/// colours, and the line around a drawing that goes with each.
pub fn on_a_button(text: &'static str) -> [(&'static str, Lettering, Rgb); 2] {
    let plain = words(text, 9.0, 17.0, 2.0, WHITE);
    let raised = Lettering {
        depth: Some((FRAME, (0.0, 1.0))),
        ..plain.clone()
    };
    let halved = Lettering {
        fill: vec![[137, 30, 43], [196, 36, 48]],
        ..plain
    };
    [("raised", raised, WHITE), ("halved", halved, [93, 44, 40])]
}

/// A word in every look there is.
pub fn looks(text: &'static str, (x, y): (f32, f32)) -> Vec<(&'static str, Lettering)> {
    let plain = words(text, x, y, 2.0, WHITE);
    let raised = Lettering {
        outline: Some((BLACK, 1.0)),
        depth: Some((RED, (0.0, 3.0))),
        ..plain.clone()
    };
    let outlined = Lettering {
        outline: Some((BLACK, 2.0)),
        ..plain.clone()
    };
    let shadowed = Lettering {
        depth: Some((BLACK, (2.0, 2.0))),
        ..plain.clone()
    };
    let banded = Lettering {
        fill: vec![YELLOW, ORANGE, RED],
        ..plain.clone()
    };
    let tilted = Lettering {
        angle: 12.0,
        ..plain.clone()
    };
    // Between pixels.
    let soft = |one: &Lettering| Lettering {
        soft: true,
        square: 2.4,
        ..one.clone()
    };
    vec![
        ("soft", soft(&plain)),
        ("soft outlined", soft(&outlined)),
        ("soft shadowed", soft(&shadowed)),
        ("soft raised", soft(&raised)),
        ("soft banded", soft(&banded)),
        ("soft tilted", soft(&tilted)),
        ("plain", plain),
        ("outlined", outlined),
        ("shadowed", shadowed),
        ("raised", raised),
        ("banded", banded),
        ("tilted", tilted),
    ]
}

impl Lettering {
    /// All it is drawn in.
    pub fn colours(&self) -> Vec<Rgb> {
        let sides = [self.outline.map(|(c, _)| c), self.depth.map(|(c, _)| c)];
        let sides = sides.into_iter().flatten();
        self.fill.iter().copied().chain(sides).collect()
    }

    /// Every square of its letters, by column and row, and how many there
    /// are of both.
    fn squares(&self) -> (Vec<(usize, usize)>, usize, usize) {
        let line = |line: &str| line.chars().map(|c| squares(c).1).sum::<usize>() - 1;
        let wide = self.text.lines().map(line).max().unwrap();
        let mut all = Vec::new();
        for (row, text) in self.text.lines().enumerate() {
            let mut column = match self.align {
                Align::Left => 0,
                Align::Center => (wide - line(text)) / 2,
                Align::Right => wide - line(text),
            };
            for letter in text.chars() {
                let (squares, width) = squares(letter);
                all.extend(squares.map(|(x, y)| (column + x, row * (HIGH + 3) + y)));
                column += width;
            }
        }
        let high = all.iter().map(|(_, y)| y + 1).max().unwrap();
        (all, wide, high)
    }

    /// The box round all of it, in pixels.
    pub fn bounds(&self) -> [f32; 4] {
        let (_, wide, high) = self.squares();
        let line = self.outline.map_or(0.0, |(_, width)| width);
        let (dx, dy) = self.depth.map_or((0.0, 0.0), |(_, by)| by);
        let (x, y) = self.at;
        [
            x - line + dx.min(0.0),
            y - line + dy.min(0.0),
            x + wide as f32 * self.square + line + dx.max(0.0),
            y + high as f32 * self.square + line + dy.max(0.0),
        ]
    }

    /// What somebody who reads it well says about it.
    pub fn piece(&self, image: &Image) -> Piece {
        let [left, top, right, bottom] = self.bounds();
        let (w, h) = (image.width as f32 / 1000.0, image.height as f32 / 1000.0);
        Piece {
            text: self.text.to_owned(),
            bounds: [left / w, top / h, right / w, bottom / h],
            angle: self.angle,
            align: self.align,
            role: Role::Words,
            face: Face::Sans,
            weight: Weight::Regular,
            color: Colour(self.fill[self.fill.len() / 2]),
            outline: self.outline.map(|(colour, _)| Colour(colour)),
            depth: self.depth.map(|(colour, _)| Colour(colour)),
        }
    }

    fn draw(&self, image: &mut Image) {
        let (squares, ..) = self.squares();
        let [left, top, right, bottom] = self.bounds();
        let (x0, y0) = ((left + right) / 2.0, (top + bottom) / 2.0);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        // How far a place is from the nearest letter.
        let far = |x: f32, y: f32| {
            let (x, y) = ((x - self.at.0) / self.square, (y - self.at.1) / self.square);
            let away = |at: f32, low: usize| (low as f32 - at).max(at - low as f32 - 1.0).max(0.0);
            let each = squares.iter().map(|(u, v)| away(x, *u).hypot(away(y, *v)));
            each.fold(f32::MAX, f32::min) * self.square
        };
        let colour = |x: f32, y: f32| -> Option<Rgb> {
            // Counter-clockwise as people see it, where rows count down.
            let (x, y) = (x - x0, y - y0);
            let (x, y) = (x0 + x * cos - y * sin, y0 + x * sin + y * cos);
            if far(x, y) <= 0.0 {
                let band = (y - top) / (bottom - top) * self.fill.len() as f32;
                return Some(self.fill[(band as usize).min(self.fill.len() - 1)]);
            }
            let line = self.outline.map_or(0.0, |(_, width)| width);
            if let Some((colour, _)) = self.outline
                && far(x, y) <= line
            {
                return Some(colour);
            }
            let (colour, (dx, dy)) = self.depth?;
            let steps = dx.abs().max(dy.abs()).ceil();
            (1..=steps as usize)
                .map(|step| step as f32 / steps)
                .any(|share| far(x - dx * share, y - dy * share) <= line)
                .then_some(colour)
        };
        let fine = if self.soft { 4 } else { 1 };
        let reach = (right - left).hypot(bottom - top) / 2.0 + 2.0;
        let (wide, high) = (image.width, image.height);
        for (x, y) in (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))) {
            if (x as f32 - x0).abs() > reach || (y as f32 - y0).abs() > reach {
                continue;
            }
            let part = |at: u32, sub: u32| at as f32 + (sub as f32 + 0.5) / fine as f32;
            let seen: Vec<Rgb> = (0..fine * fine)
                .filter_map(|sub| colour(part(x, sub % fine), part(y, sub / fine)))
                .collect();
            if seen.is_empty() {
                continue;
            }
            let all = (fine * fine) as f32;
            let pixel = image.at_mut(x, y);
            let behind = f32::from(pixel[3]) / 255.0 * (1.0 - seen.len() as f32 / all);
            let solid = behind + seen.len() as f32 / all;
            let mix = |channel: usize| {
                let new: f32 = seen.iter().map(|c| f32::from(c[channel])).sum();
                ((new / all + f32::from(pixel[channel]) * behind) / solid).round() as u8
            };
            *pixel = [mix(0), mix(1), mix(2), (solid * 255.0).round() as u8];
        }
    }
}

pub fn reading(image: &Image, lettering: &[&Lettering]) -> Reading {
    Reading {
        about: String::new(),
        pieces: lettering.iter().map(|one| one.piece(image)).collect(),
    }
}
