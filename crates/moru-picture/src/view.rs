//! A part of a large picture with some pixels as one. Letters hundreds of
//! pixels high show all of what they are in far fewer.

use crate::Image;
use crate::find::{Look, Old};
use crate::frame::Frame;
use crate::mask::Mask;

/// How many pixels are looked at for one piece at the most.
const MOST: f32 = 4_000_000.0;

pub(crate) struct View {
    pub image: Image,
    /// What it shows of the whole picture: left, top, right and bottom.
    bounds: [u32; 4],
    /// How many pixels are one, each way.
    pub by: u32,
}

impl View {
    /// `None` where every pixel is to be looked at: the part is not too large,
    /// and lines `line` pixels high are not either.
    pub fn of(image: &Image, bounds: [u32; 4], line: f32) -> Option<Self> {
        let [left, top, right, bottom] = bounds;
        let area = (right - left) as f32 * (bottom - top) as f32;
        let by = (line / 96.0).min(64.0).max((area / MOST).sqrt().ceil()) as u32;
        if by < 2 {
            return None;
        }
        let (width, height) = ((right - left).div_ceil(by), (bottom - top).div_ceil(by));
        let places = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let pixels = places.map(|(x, y)| {
            let (x, y) = (left + x * by, top + y * by);
            let (mut sum, mut count) = ([0u32; 4], 0);
            for y in y..(y + by).min(bottom) {
                for x in x..(x + by).min(right) {
                    let [r, g, b, a] = image.at(x, y).map(u32::from);
                    let new = [r * a, g * a, b * a, a];
                    sum = std::array::from_fn(|at| sum[at] + new[at]);
                    count += 1;
                }
            }
            let [r, g, b, a] = sum;
            match a {
                0 => [0; 4],
                _ => [r / a, g / a, b / a, a / count].map(|c| c as u8),
            }
        });
        Some(View {
            image: Image {
                width,
                height,
                pixels: pixels.collect(),
            },
            bounds,
            by,
        })
    }

    pub fn frame(&self, frame: &Frame) -> Frame {
        let [left, top, ..] = self.bounds;
        frame.seen_from((left, top), self.by as f32)
    }

    pub fn frames(&self, frames: &[Frame]) -> Vec<Frame> {
        frames.iter().map(|frame| self.frame(frame)).collect()
    }

    /// What was found here as it is in the whole picture.
    pub fn whole(&self, old: Old) -> Old {
        let by = self.by as f32;
        let Look {
            fill,
            outline,
            depth,
        } = old.look;
        Old {
            mask: self.mask(&old.mask),
            drawing: self.mask(&old.drawing),
            letters: self.mask(&old.letters),
            doubt: old.doubt,
            ground: old.ground,
            label: old.label,
            look: Look {
                fill,
                outline: outline.map(|(colour, width)| (colour, width * by)),
                depth: depth.map(|(colour, (dx, dy))| (colour, (dx * by, dy * by))),
            },
            capital: old.capital * by,
            whole: old.whole * by,
            middle: old.middle * by,
            stroke: old.stroke * by,
            tall: old.tall * by,
            is_squared: old.is_squared,
            is_alone: old.is_alone,
        }
    }

    fn mask(&self, mask: &Mask) -> Mask {
        let ([left, top, right, bottom], by) = (self.bounds, self.by);
        let part = [
            left + mask.left * by,
            top + mask.top * by,
            (left + (mask.left + mask.width as u32) * by).min(right),
            (top + (mask.top + mask.height as u32) * by).min(bottom),
        ];
        Mask::of(part, |x, y| {
            mask.has(((x - left) / by).into(), ((y - top) / by).into())
        })
    }
}
