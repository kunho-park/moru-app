//! The box a piece of lettering fills, upright or tilted.

use crate::{Image, Piece};

/// In pixels: a middle, a size, and the turn as an angle with its cosine and
/// sine, clockwise on a picture whose rows count downwards.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
    cos: f32,
    sin: f32,
}

impl Frame {
    pub fn of(piece: &Piece, width: u32, height: u32) -> Self {
        // A reader may say any number, and the right side before the left.
        let near = |at: f32| match at.is_nan() {
            true => 0.0,
            false => at.clamp(-1000.0, 2000.0),
        };
        let [left, top, right, bottom] = piece.bounds.map(near);
        let turn = -piece.angle % 360.0;
        let turn = turn - 360.0 * (turn / 360.0).round();
        let angle = if turn.is_finite() { turn } else { 0.0 };
        let (sin, cos) = angle.to_radians().sin_cos();
        let (w, h) = (width as f32 / 1000.0, height as f32 / 1000.0);
        Frame {
            x: (left + right) / 2.0 * w,
            y: (top + bottom) / 2.0 * h,
            width: ((right - left).abs() * w).max(1.0),
            height: ((bottom - top).abs() * h).max(1.0),
            angle,
            cos,
            sin,
        }
    }

    /// Whether its lines are level, as far as pixels show.
    pub fn is_level(&self) -> bool {
        self.angle.abs() < 1.0
    }

    /// How far below this box another one begins, or less than nothing how
    /// far above it one ends; both are level.
    pub fn below(&self, other: &Frame) -> f32 {
        let (down, high) = (other.y - self.y, (self.height + other.height) / 2.0);
        (down.abs() - high).max(0.0) * down.signum()
    }

    /// Whether another box can be less than `reach` away.
    pub fn is_near(&self, other: &Frame, reach: f32) -> bool {
        let ((w, h), (x, y)) = (self.half(0.0), other.half(0.0));
        (self.x - other.x).abs() < w + x + reach && (self.y - other.y).abs() < h + y + reach
    }

    /// The boxes up to `reach` around the one at `at`. More than some are none
    /// somebody read there.
    pub fn beside(frames: &[Frame], at: usize, reach: f32) -> impl Iterator<Item = usize> + '_ {
        let near = move |other: &usize| *other != at && frames[at].is_near(&frames[*other], reach);
        (0..frames.len()).filter(near).take(64)
    }

    /// How many pixels there are up to `margin` around it.
    pub fn area(&self, margin: f32, image: &Image) -> usize {
        let [left, top, right, bottom] = self.bounds(margin, image.width, image.height);
        (right - left) as usize * (bottom - top) as usize
    }

    /// How far it and `margin` around it go from its middle, to a side and
    /// up or down.
    fn half(&self, margin: f32) -> (f32, f32) {
        let (w, h) = (self.width / 2.0 + margin, self.height / 2.0 + margin);
        let (cos, sin) = (self.cos.abs(), self.sin.abs());
        (w * cos + h * sin, w * sin + h * cos)
    }

    /// The same box in a picture of what is right of `left` and below `top`,
    /// where `by` pixels are one.
    pub fn seen_from(&self, (left, top): (u32, u32), by: f32) -> Self {
        Frame {
            x: (self.x - left as f32) / by,
            y: (self.y - top as f32) / by,
            width: self.width / by,
            height: self.height / by,
            ..*self
        }
    }

    /// The same middle and turn with another size.
    pub fn sized(&self, width: f32, height: f32) -> Self {
        Frame {
            width,
            height,
            ..*self
        }
    }

    /// The same size and turn around another middle, told from this one's.
    pub fn moved(&self, u: f32, v: f32) -> Self {
        let (x, y) = self.outwards(u, v);
        Frame { x, y, ..*self }
    }

    /// A pixel's place from the box's middle, with the box upright.
    pub fn upright(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x - self.x, y - self.y);
        (x * self.cos + y * self.sin, y * self.cos - x * self.sin)
    }

    /// The other way: where a place in the upright box is in the picture.
    pub fn outwards(&self, u: f32, v: f32) -> (f32, f32) {
        let (x, y) = self.turned(u, v);
        (self.x + x, self.y + y)
    }

    /// A step in the upright box as one in the picture.
    pub fn turned(&self, u: f32, v: f32) -> (f32, f32) {
        (u * self.cos - v * self.sin, v * self.cos + u * self.sin)
    }

    /// How far the middle of a pixel is beyond the box's sides, less than
    /// nothing inside.
    pub fn beyond(&self, x: u32, y: u32) -> f32 {
        let (u, v) = self.upright(x as f32 + 0.5, y as f32 + 0.5);
        (u.abs() - self.width / 2.0).max(v.abs() - self.height / 2.0)
    }

    /// Whether the middle of a pixel is in the box or `margin` around it.
    pub fn holds(&self, x: u32, y: u32, margin: f32) -> bool {
        self.beyond(x, y) <= margin
    }

    /// To which side of the box's middle a pixel is: left, right, up or down.
    pub fn side(&self, x: u32, y: u32) -> usize {
        let (u, v) = self.upright(x as f32 + 0.5, y as f32 + 0.5);
        match u.abs() - self.width / 2.0 > v.abs() - self.height / 2.0 {
            true => usize::from(u > 0.0),
            false => 2 + usize::from(v > 0.0),
        }
    }

    /// The pixels the box and `margin` around it can touch: left, top, right
    /// and bottom, the last two not included.
    pub fn bounds(&self, margin: f32, width: u32, height: u32) -> [u32; 4] {
        let (x, y) = self.half(margin);
        let clip = |value: f32, most: u32| (value.max(0.0) as u32).min(most);
        [
            clip((self.x - x).floor(), width),
            clip((self.y - y).floor(), height),
            clip((self.x + x).ceil(), width),
            clip((self.y + y).ceil(), height),
        ]
    }
}
