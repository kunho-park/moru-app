//! Boxes put right. Who reads a picture well may still say a little wrongly
//! where a piece is; its letters are where they are.

use crate::colour::{Lab, main_colour};
use crate::find::line_height;
use crate::frame::Frame;
use crate::mask::Mask;
use crate::{Image, Piece, Reading};

/// Draw each box round the letters it means, and leave out the pieces whose
/// colour is nowhere near: there is nothing of them to set anew.
pub(crate) fn settle(image: &Image, reading: &mut Reading) {
    // Once more with the others where they belong.
    once(image, reading);
    once(image, reading);
}

fn once(image: &Image, reading: &mut Reading) {
    let frames: Vec<Frame> = reading
        .pieces
        .iter()
        .map(|piece| Frame::of(piece, image.width, image.height))
        .collect();
    let mut at = 0;
    reading.pieces.retain_mut(|piece| {
        let own = at;
        at += 1;
        // Another piece's letters are its own.
        let taken = |x: u32, y: u32| {
            !frames[own].holds(x, y, 0.0) && frames.iter().any(|frame| frame.holds(x, y, 0.0))
        };
        match letters(image, piece, &frames[own], taken) {
            Some(Letters::Here(to)) => {
                bound(piece, &frames[own], to, image);
                true
            }
            Some(Letters::Unclear) => true,
            None => false,
        }
    });
}

enum Letters {
    /// From left to right and top to bottom, from the middle of the box.
    Here([f32; 4]),
    /// The colour is there, but not as letters that stand by themselves.
    Unclear,
}

/// A connected part of the letters' colour, by its ends in the upright box.
struct Part {
    ends: [f32; 4],
    /// How far down each of its pixels is.
    rows: Vec<f32>,
    size: usize,
    /// How much of it the box holds.
    inside: usize,
    /// It goes on where nobody looked.
    cut: bool,
}

fn letters(
    image: &Image,
    piece: &Piece,
    frame: &Frame,
    taken: impl Fn(u32, u32) -> bool,
) -> Option<Letters> {
    let line = line_height(piece, frame);
    let margin = (line * 0.9).max(3.0);
    let near = Mask::of(frame.bounds(margin, image.width, image.height), |x, y| {
        frame.holds(x, y, margin) && image.at(x, y)[3] >= 128 && !taken(x, y)
    });
    let wanted = Lab::of(piece.color.0);
    let labs: Vec<Lab> = (0..near.on.len())
        .map(|at| {
            let [r, g, b, _] = image.at(
                near.left + (at % near.width) as u32,
                near.top + (at / near.width) as u32,
            );
            Lab::of([r, g, b])
        })
        .collect();
    let rgb = |at: usize| {
        let [r, g, b, _] = image.at(
            near.left + (at % near.width) as u32,
            near.top + (at / near.width) as u32,
        );
        [r, g, b]
    };
    let close = |reach: f32| -> Vec<usize> {
        (0..near.on.len())
            .filter(|at| near.on[*at] && labs[*at].distance(wanted) < reach)
            .collect()
    };
    let least = (frame.width * frame.height / 40.0).max(4.0) as usize;
    let some = [0.08, 0.14, 0.2, 0.3]
        .into_iter()
        .map(close)
        .find(|close| close.len() >= least)?;
    let letter = Lab::of(main_colour(some.iter().map(|at| rgb(*at)))?.0);
    // Where most of the rest is one colour, a letter ends halfway to it.
    let rest = (0..near.on.len()).filter(|at| near.on[*at] && labs[*at].distance(letter) > 0.05);
    let reach = match main_colour(rest.map(rgb)) {
        Some((colour, share)) if share > 0.3 => {
            (Lab::of(colour).distance(letter) * 0.5).clamp(0.04, 0.2)
        }
        _ => 0.1,
    };
    let like = near.with(
        (0..near.on.len())
            .map(|at| near.on[at] && labs[at].distance(letter) < reach)
            .collect(),
    );
    let mut parts = Vec::new();
    like.each(|pixels| {
        let mut part = Part {
            ends: [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            rows: Vec::with_capacity(pixels.len()),
            size: pixels.len(),
            inside: 0,
            cut: false,
        };
        for at in pixels {
            let (x, y) = (
                near.left + (at % near.width) as u32,
                near.top + (at / near.width) as u32,
            );
            let (u, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
            part.rows.push(v);
            let [left, top, right, bottom] = part.ends;
            part.ends = [
                left.min(u - 0.5),
                top.min(v - 0.5),
                right.max(u + 0.5),
                bottom.max(v + 0.5),
            ];
            part.inside += usize::from(frame.holds(x, y, 0.0));
            part.cut |= !frame.holds(x, y, margin - 1.5);
        }
        parts.push(part);
    });
    let letter = |part: &Part| {
        let [left, top, right, bottom] = part.ends;
        let (width, height) = (right - left, bottom - top);
        // A line drawn under words is as wide as they are and no letter.
        !part.cut && height <= line * 1.7 && (width <= line * 5.0 || height >= line * 0.5)
    };
    let (mut kept, mut rest): (Vec<Part>, Vec<Part>) = parts
        .into_iter()
        .filter(letter)
        .partition(|part| part.inside * 2 >= part.size);
    let count: usize = kept.iter().map(|part| part.size).sum();
    if count < least / 2 {
        return Some(Letters::Unclear);
    }
    let around = |parts: &[Part]| {
        parts.iter().fold(
            [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            |[l, t, r, b], part| {
                let [left, top, right, bottom] = part.ends;
                [l.min(left), t.min(top), r.max(right), b.max(bottom)]
            },
        )
    };
    // A letter next to the ones in the box belongs to the word.
    loop {
        let [left, top, right, bottom] = around(&kept);
        let next = rest.iter().position(|part| {
            let [l, t, r, b] = part.ends;
            let over = (b.min(bottom) - t.max(top)) / (b - t).max(1.0);
            let beside = l - right < line * 0.45 && left - r < line * 0.45 && over > 0.6;
            let along = (r.min(right) - l.max(left)) / (r - l).max(1.0);
            // The upper or lower half of a line the box cuts through.
            let across = t - bottom < line * 0.1 && top - b < line * 0.1 && along > 0.6;
            (beside || across && bottom - top < frame.height * 0.8) && part.size >= 2
        });
        match next {
            Some(next) => kept.push(rest.swap_remove(next)),
            None => break,
        }
    }
    let [left, top, right, bottom] = around(&kept);
    let rows = kept.iter().flat_map(|part| &part.rows).copied();
    let (top, bottom) = filled(rows, top, bottom);
    let ends = [left, top, right, bottom];
    let (width, height) = (right - left, bottom - top);
    let likely = (0.45..1.7).contains(&(width / frame.width))
        && (0.45..1.7).contains(&(height / frame.height));
    Some(match likely {
        true => Letters::Here(ends),
        false => Letters::Unclear,
    })
}

/// The first and the last row with about as much in it as a row of letters
/// has; what sticks out of them is a part of something else.
fn filled(rows: impl Iterator<Item = f32>, top: f32, bottom: f32) -> (f32, f32) {
    let mut counts = vec![0usize; (bottom - top).ceil().max(1.0) as usize];
    let last = counts.len() - 1;
    let mut all = 0;
    for row in rows {
        counts[((row - top) as usize).min(last)] += 1;
        all += 1;
    }
    let enough = |count: &usize| count * counts.len() * 10 >= all;
    let first = counts.iter().position(enough).unwrap_or(0);
    let last = counts.iter().rposition(enough).unwrap_or(last);
    (top + first as f32, top + last as f32 + 1.0)
}

/// Whether the picture is one colour, or nothing, between `ends`.
fn empty(image: &Image, frame: &Frame, [left, top, right, bottom]: [f32; 4]) -> bool {
    let strip = frame.moved((left + right) / 2.0, (top + bottom) / 2.0);
    let strip = strip.sized(right - left, bottom - top);
    let place = strip.bounds(0.0, image.width, image.height);
    let mask = Mask::of(place, |x, y| strip.holds(x, y, 0.0));
    let colour = |(x, y)| {
        let [r, g, b, a] = image.at(x, y);
        (a >= 128).then_some([r, g, b])
    };
    let solid = mask.pixels().filter_map(colour);
    let count = solid.clone().count();
    count * 20 <= mask.count() || main_colour(solid).is_some_and(|(_, share)| share > 0.93)
}

/// Give `piece` the box between `to`, counted from the middle of `frame`.
/// What was right stays: a box may have its outline and shadow in it.
fn bound(piece: &mut Piece, frame: &Frame, to: [f32; 4], image: &Image) {
    let line = line_height(piece, frame);
    let old = [
        -frame.width / 2.0,
        -frame.height / 2.0,
        frame.width / 2.0,
        frame.height / 2.0,
    ];
    let more: [f32; 4] = std::array::from_fn(|side| match side < 2 {
        true => old[side] - to[side],
        false => to[side] - old[side],
    });
    // Outwards at once, inwards only where nothing is, as letters may be of
    // several colours. A box that misses some of them lies wrong as a whole;
    // else one with a little room to spare is as good.
    let slack = match more.iter().any(|more| *more > line * 0.1) {
        true => 0.5,
        false => (line * 0.3).max(3.0),
    };
    let [left, top, right, bottom] = std::array::from_fn(|side| {
        let (old_end, new, more) = (old[side], to[side], more[side]);
        let mut between = old;
        between[side ^ 2] = new;
        match more > 0.5 || more < -slack && empty(image, frame, between) {
            true => new,
            false => old_end,
        }
    });
    if [left, top, right, bottom] == old {
        return;
    }
    let (x, y) = frame.outwards((left + right) / 2.0, (top + bottom) / 2.0);
    let (w, h) = (image.width as f32 / 1000.0, image.height as f32 / 1000.0);
    let (width, height) = ((right - left) / 2.0, (bottom - top) / 2.0);
    piece.bounds = [
        (x - width) / w,
        (y - height) / h,
        (x + width) / w,
        (y + height) / h,
    ];
}
