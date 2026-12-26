//! Pieces that are read as one: the lines of a list, a heading and what is
//! said right below it.

use crate::frame::Frame;
use crate::{Piece, Role};

/// The room between two lines of a block, in the height of the larger one.
const GAP: f32 = 1.1;
/// How much larger one line of a block may be than another.
const LARGER: f32 = 2.2;
/// How much of the shorter line the other one is above or below.
const BELOW: f32 = 0.3;
const DEGREES: f32 = 3.0;

/// A piece in pixels, seen along its lines.
struct Lines {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    line: f32,
}

impl Lines {
    /// `piece` turned upright by `angle` about the corner of the picture.
    fn of(piece: &Piece, (width, height): (u32, u32), angle: f32) -> Self {
        let [left, top, right, bottom] = piece.bounds;
        let (across, down) = (width as f32 / 1000.0, height as f32 / 1000.0);
        let half = ((right - left) * across / 2.0, (bottom - top) * down / 2.0);
        let (x, y) = ((left + right) / 2.0 * across, (top + bottom) / 2.0 * down);
        let (sin, cos) = angle.to_radians().sin_cos();
        let (x, y) = (x * cos - y * sin, x * sin + y * cos);
        Lines {
            left: x - half.0,
            top: y - half.1,
            right: x + half.0,
            bottom: y + half.1,
            line: half.1 * 2.0 / piece.text.lines().count().max(1) as f32,
        }
    }

    fn goes_on_in(&self, other: &Lines) -> bool {
        let shared = self.right.min(other.right) - self.left.max(other.left);
        let shorter = (self.right - self.left).min(other.right - other.left);
        let gap = self.top.max(other.top) - self.bottom.min(other.bottom);
        let (small, large) = (self.line.min(other.line), self.line.max(other.line));
        shared >= shorter * BELOW && gap <= large * GAP && large <= small * LARGER
    }
}

/// Whether two boxes hold parts of one line: side by side with no more room
/// between them than between two words.
pub(crate) fn in_line(one: &Frame, other: &Frame) -> bool {
    let high = one.height.min(other.height);
    let shared = (one.height + other.height) / 2.0 - (one.y - other.y).abs();
    let gap = (one.x - other.x).abs() - (one.width + other.width) / 2.0;
    let is_level = one.is_level() && other.is_level();
    is_level && shared > high * 0.6 && (-high * 0.3..high).contains(&gap)
}

/// A number for each of `pieces`, the same for those of one block.
pub(crate) fn blocks(size: (u32, u32), pieces: &[Piece]) -> Vec<usize> {
    let reads = |piece: &Piece| matches!(piece.role, Role::Words | Role::Unsure);
    let mut blocks: Vec<usize> = (0..pieces.len()).collect();
    for (at, piece) in pieces.iter().enumerate() {
        for (before, other) in pieces[..at].iter().enumerate() {
            let one = blocks[at] != blocks[before]
                && reads(piece)
                && reads(other)
                && (piece.angle - other.angle).abs() <= DEGREES
                && Lines::of(piece, size, piece.angle).goes_on_in(&Lines::of(
                    other,
                    size,
                    piece.angle,
                ));
            if one {
                let (from, to) = (blocks[at], blocks[before]);
                let joined = blocks.iter_mut().filter(|block| **block == from);
                joined.for_each(|block| *block = to);
            }
        }
    }
    blocks
}
