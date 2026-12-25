//! The box a piece of lettering fills, upright or tilted.

use crate::Piece;

/// In pixels: a middle, a size, and the turn as the cosine and sine of its
/// angle, clockwise on a picture whose rows count downwards.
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
        let [left, top, right, bottom] = piece.bounds;
        let (w, h) = (width as f32 / 1000.0, height as f32 / 1000.0);
        Frame {
            x: (left + right) / 2.0 * w,
            y: (top + bottom) / 2.0 * h,
            width: ((right - left) * w).max(1.0),
            height: ((bottom - top) * h).max(1.0),
            angle: 0.0,
            cos: 1.0,
            sin: 0.0,
        }
        .turned(-piece.angle)
    }

    fn turned(self, angle: f32) -> Self {
        let (sin, cos) = angle.to_radians().sin_cos();
        Frame {
            angle,
            sin,
            cos,
            ..self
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
        (
            self.x + u * self.cos - v * self.sin,
            self.y + v * self.cos + u * self.sin,
        )
    }

    /// Whether the middle of a pixel is in the box or `margin` around it.
    pub fn holds(&self, x: u32, y: u32, margin: f32) -> bool {
        let (x, y) = self.upright(x as f32 + 0.5, y as f32 + 0.5);
        x.abs() <= self.width / 2.0 + margin && y.abs() <= self.height / 2.0 + margin
    }

    /// The pixels the box and `margin` around it can touch: left, top, right
    /// and bottom, the last two not included.
    pub fn bounds(&self, margin: f32, width: u32, height: u32) -> [u32; 4] {
        let (w, h) = (self.width / 2.0 + margin, self.height / 2.0 + margin);
        let x = w * self.cos.abs() + h * self.sin.abs();
        let y = w * self.sin.abs() + h * self.cos.abs();
        let clip = |value: f32, most: u32| (value.max(0.0) as u32).min(most);
        [
            clip((self.x - x).floor(), width),
            clip((self.y - y).floor(), height),
            clip((self.x + x).ceil(), width),
            clip((self.y + y).ceil(), height),
        ]
    }
}
