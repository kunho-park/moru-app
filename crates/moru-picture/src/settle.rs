//! Boxes put right. Who reads a picture well may still say a little wrongly
//! where a piece is; its letters are where they are.

use crate::art::{Colours, Drawn};
use crate::colour::Lab;
use crate::find::{enough, find, line_height, reach};
use crate::frame::Frame;
use crate::label::{self, Base};
use crate::near::{Ground, Near};
use crate::view::View;
use crate::{Image, Piece, Reading};

/// Draw each box round the letters it means, and leave out the pieces whose
/// letters are nowhere near: there is nothing of them to set anew. Tells how
/// many were about right.
pub(crate) fn settle(image: &Image, reading: &mut Reading) -> usize {
    struct Told {
        bounds: [f32; 4],
        piece: Piece,
        /// What its letters stand on.
        label: Option<Base>,
        /// Whether there may be more of its letters further on.
        grows: bool,
    }
    let told = label::all_off(image, &std::mem::take(&mut reading.pieces));
    let mut told: Vec<Told> = told
        .into_iter()
        .map(|(piece, label)| Told {
            bounds: piece.bounds,
            piece,
            label,
            grows: true,
        })
        .collect();
    let mut right = 0;
    for round in 0..6 {
        let frame = |told: &Told| Frame::of(&told.piece, image.width, image.height);
        let frames: Vec<Frame> = told.iter().map(frame).collect();
        let mut left = enough(image);
        let mut at = 0;
        told.retain_mut(|one| {
            let Told {
                piece,
                label,
                grows,
                ..
            } = one;
            let own = at;
            at += 1;
            // Once more with the others where they belong.
            if round > 1 && !*grows {
                return true;
            }
            *grows = false;
            let frame = &frames[own];
            let Some(rest) = left.checked_sub(frame.area(reach(line_height(piece, frame)), image))
            else {
                return true;
            };
            left = rest;
            let others = Frame::beside(&frames, own, frame.height * 3.0);
            let others: Vec<Frame> = others.map(|other| frames[other]).collect();
            let found = letters(image, piece, label.as_ref(), frame, &others);
            match found {
                Letters::Here(ends) if is_likely(ends, frame) => {
                    right += usize::from(round == 0);
                    let out = (ends[2] - frame.width / 2.0).max(-frame.width / 2.0 - ends[0]);
                    *grows = out > line_height(piece, frame) * 0.3;
                    bound(piece, frame, ends, image);
                    true
                }
                Letters::Here(_) | Letters::Unclear => true,
                Letters::Nowhere => false,
            }
        });
    }
    for told in told {
        // What goes on and on is no word, and half of one is worse than a box
        // that is a little wrong.
        let piece = match told.grows {
            true => Piece {
                bounds: told.bounds,
                ..told.piece
            },
            false => told.piece,
        };
        // Read twice, it still is there once.
        let twin = |other: &Piece| other.text == piece.text && over(other.bounds, piece.bounds);
        if !reading.pieces.iter().any(twin) {
            reading.pieces.push(piece);
        }
    }
    right
}

/// Whether the letters are about as large as their box says.
fn is_likely([left, top, right, bottom]: Ends, frame: &Frame) -> bool {
    let sizes = [(right - left, frame.width), (bottom - top, frame.height)];
    let near = |(new, old): (f32, f32)| (0.45..1.75).contains(&(new / old));
    sizes.into_iter().all(near)
}

/// Whether two boxes share most of the smaller one.
fn over(a: [f32; 4], b: [f32; 4]) -> bool {
    let area = |[left, top, right, bottom]: [f32; 4]| {
        let (width, height) = (right - left, bottom - top);
        width.max(0.0) * height.max(0.0)
    };
    let shared = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    area(shared) > area(a).min(area(b)) * 0.5
}

/// Left, top, right and bottom, counted from the middle of the upright box.
pub(crate) type Ends = [f32; 4];

fn all(parts: impl Iterator<Item = Ends>) -> Ends {
    let none = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    parts.fold(none, |[l, t, r, b], [left, top, right, bottom]| {
        [l.min(left), t.min(top), r.max(right), b.max(bottom)]
    })
}

enum Letters {
    Here(Ends),
    /// Their colour is there, but not as letters that stand by themselves.
    Unclear,
    Nowhere,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A letter with all that is drawn on it.
    Whole,
    /// One that is joined to something else, as far as it has the letters'
    /// colour.
    Core,
    /// Of another colour, which words of a piece may have too.
    Other,
}

struct Part {
    ends: Ends,
    kind: Kind,
}

fn letters(
    image: &Image,
    piece: &Piece,
    label: Option<&Base>,
    frame: &Frame,
    others: &[Frame],
) -> Letters {
    let line = line_height(piece, frame);
    let bounds = frame.bounds(reach(line), image.width, image.height);
    let Some(view) = View::of(image, bounds, line) else {
        return look(image, piece, label, frame, others);
    };
    let (frame, others) = (view.frame(frame), view.frames(others));
    match look(&view.image, piece, label, &frame, &others) {
        Letters::Here(ends) => Letters::Here(ends.map(|end| end * view.by as f32)),
        other => other,
    }
}

fn look(
    image: &Image,
    piece: &Piece,
    label: Option<&Base>,
    frame: &Frame,
    others: &[Frame],
) -> Letters {
    let line = line_height(piece, frame);
    // To the sides as far as the widest letter and the gap before it.
    let (aside, above) = ((line * 1.3).max(3.0), (line * 0.9).max(3.0));
    let near = Near::of(image, frame, aside);
    let wide = frame.sized(frame.width + aside * 2.0, frame.height + above * 2.0);
    let past = |at: usize| {
        let (x, y) = near.place(at);
        wide.beyond(x, y)
    };
    let seen = near.those(|at| past(at) <= 0.0);
    let taken = near.held_by(others);
    let mine = |at: usize| seen.on[at] && (near.beyond[at] <= 0.0 || !taken[at]);
    let ground = near.ground(piece, frame, line, mine);
    let is_ground = near.is(ground);
    let drawn = near.those(|at| seen.on[at] && near.solid(at) && !is_ground(at));

    let least = (frame.width * frame.height / 40.0).max(4.0) as usize;
    let some = drawn.indices().filter(|at| mine(*at));
    let Some(letter) = near.real(piece.color, least, some) else {
        return Letters::Nowhere;
    };
    let letter = Lab::of(letter);
    // A letter ends halfway to what is behind it.
    let reach = match ground.colour() {
        Some(behind) => (behind.distance(letter) * 0.5).min(0.2),
        None => 0.12,
    };
    let like = near.those(|at| drawn.on[at] && near.labs[at].distance(letter) < reach);
    let none = near.those(|_| false);
    let art = match ground {
        Ground::Picture => {
            let solid = drawn.indices().filter(|at| near.beyond[*at] <= 0.0);
            let told = near.told([piece.outline, piece.depth].into_iter().flatten(), solid);
            let most = (line * 0.15).max(1.0);
            let inside = near.those(|at| near.beyond[at] <= most && mine(at));
            let colours = Colours::of(&near, frame, letter, &told, mine);
            let is_base = |at| label.is_some_and(|label| label.is_mostly(near.labs[at]));
            colours.map(|colours| {
                let mut art = colours.drawn(&near, line, (letter, &told), &inside);
                art.letters = near.those(|at| art.letters.on[at] && !is_base(at));
                art
            })
        }
        _ => None,
    };
    let (whole, like, strange) = match (ground, art) {
        // On a picture only their colours tell letters from it, and what is
        // like nothing around the box may be more of them.
        (_, Some(Drawn { letters, .. })) => (none.clone(), letters, none),
        (Ground::Picture, _) => {
            let around = |at: usize| drawn.on[at] && near.beyond[at] > line * 0.2;
            let around = near.shades(|at| around(at) && !like.on[at]);
            let strange = near.those(|at| drawn.on[at] && !around.have(near.labs[at]));
            (none, like, strange)
        }
        _ => (drawn, like, none),
    };

    let mut parts: Vec<Part> = Vec::new();
    // What has the letters' colour and is no letter yet.
    let mut rest = like.clone();
    for (mask, kind) in [(&whole, Kind::Whole), (&like, Kind::Core)] {
        mask.each(|part| {
            if kind == Kind::Core && !rest.on[part[0]] {
                return;
            }
            let theirs = |at: &&usize| taken[**at] && near.beyond[**at] > 0.0;
            let theirs = part.iter().filter(theirs).count() * 2 > part.len();
            let [left, top, right, bottom] = near.ends(part, frame);
            let (width, height) = (right - left, bottom - top);
            // It goes on where nobody looked.
            let cut = part.iter().any(|at| past(*at) > -1.5);
            // A line drawn under words is as wide as they are and no letter.
            let flat = width > line * 5.0 && height < line * 0.5;
            let high = height > (line * 1.7).max(frame.height * 1.3);
            if !theirs && (cut || flat || high) {
                return;
            }
            if !theirs {
                let like = part.iter().any(|at| like.on[*at]);
                let kind = if like { kind } else { Kind::Other };
                let ends = [left, top, right, bottom];
                parts.push(Part { ends, kind });
            }
            part.iter().for_each(|at| rest.on[*at] = false);
        });
    }

    let held = |Part { ends, kind }: &Part, reach: f32| {
        let [left, top, right, bottom] = ends;
        let (u, v) = ((left + right) / 2.0, (top + bottom) / 2.0);
        let reach = if *kind == Kind::Other {
            -line * 0.1
        } else {
            reach
        };
        u.abs() <= frame.width / 2.0 + reach && v.abs() <= frame.height / 2.0 + reach
    };
    let is_own = |part: &Part| part.kind != Kind::Other;
    let mut kept: Vec<Part> = Vec::new();
    for reach in [line * 0.1, line * 0.5] {
        if !kept.iter().any(is_own) {
            kept.extend(parts.extract_if(.., |part| held(part, reach)));
        }
    }
    if !kept.iter().any(is_own) {
        return match like.indices().any(|at| near.beyond[at] <= 0.0) {
            true => Letters::Unclear,
            false => Letters::Nowhere,
        };
    }
    let (w, h) = (frame.width / 2.0, frame.height / 2.0);
    let old = [-w, -h, w, h];
    // The letters are as high as they are, whatever the box said.
    let high = |part: &Part| part.ends[3] - part.ends[1];
    let line = kept.iter().map(high).fold(0.0, f32::max).min(line);
    let lines = piece.text.lines().count().max(1);
    let kept_ends = kept.iter().map(|part| part.ends).collect();
    let mut ends = nearest(rows(kept_ends, line), lines, old);
    let beyond = |part: &mut Part| part.ends[3] <= ends[1] || part.ends[1] >= ends[3];
    parts.extend(kept.extract_if(.., beyond));
    loop {
        let [left, top, right, bottom] = ends;
        // Where the letters reach the end of the box, only a part of the
        // same word is more of them. Else the box may lie wrong by some.
        let gap = |side: usize| match (ends[side] - old[side]).abs() < line * 0.15 {
            true => line * 0.25,
            false => line * 0.6,
        };
        let more = |part: &mut Part| {
            let [l, t, r, b] = part.ends;
            let rows = (b.min(bottom) - t.max(top)) / (b - t);
            let columns = (r.min(right) - l.max(left)) / (r - l);
            let beside = l - right < gap(2) && left - r < gap(0);
            // A dot, an accent, a comma.
            let small = b - t < line * 0.5 && t - bottom < line * 0.25 && top - b < line * 0.25;
            is_own(part) && (beside && rows > 0.6 || small && columns > 0.6)
        };
        let count = kept.len();
        kept.extend(parts.extract_if(.., more));
        if kept.len() == count {
            break;
        }
        ends = all(kept.iter().map(|part| part.ends));
    }

    let core = kept.iter().filter(|part| part.kind == Kind::Core);
    if core.clone().next().is_some() {
        let core = all(core.map(|part| part.ends));
        let rest = kept.iter().filter(|part| part.kind != Kind::Core);
        let rest = rest.map(|part| part.ends);
        ends = all(rest.chain([with_sides(image, (piece, label), frame, core, others)]));
    }
    let lost = rest.or(&strange);
    let out: Ends = std::array::from_fn(|side| match side < 2 {
        true => old[side] - ends[side],
        false => ends[side] - old[side],
    });
    Letters::Here(std::array::from_fn(|side| {
        // A letter that touches something, or is hard to tell from the
        // picture, is not among the parts.
        let empty = || {
            let past = |at: &usize| {
                let (x, y) = near.place(*at);
                let (u, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
                let past = match side {
                    0 => u < ends[0],
                    1 => v < ends[1],
                    2 => u > ends[2],
                    _ => v > ends[3],
                };
                // Where all of a letter is known, others may be above it.
                let beside = side % 2 == 1 || (ends[1]..ends[3]).contains(&v);
                near.beyond[*at] <= 0.0 && past && (beside || ground == Ground::Picture)
            };
            lost.indices().filter(past).count() < 3
        };
        // A box that ends too early on one side ends too late on the other.
        let moved = out[side ^ 2] >= 1.0 && out[side ^ 2] + line * 0.3 >= -out[side];
        match out[side] >= 1.0 || out[side] <= -1.0 && (moved || empty()) {
            true => ends[side],
            false => old[side],
        }
    }))
}

/// The ends of letters with what is drawn on their sides.
fn with_sides(
    image: &Image,
    (piece, label): (&Piece, Option<&Base>),
    frame: &Frame,
    [left, top, right, bottom]: Ends,
    others: &[Frame],
) -> Ends {
    let tight = frame.moved((left + right) / 2.0, (top + bottom) / 2.0);
    let tight = tight.sized(right - left, bottom - top);
    let look = find(image, piece, label, &tight, others, &[]).map(|old| old.look);
    let line = look.as_ref().and_then(|look| look.outline);
    let line = line.map_or(0.0, |(_, width)| width);
    let depth = look.and_then(|look| look.depth);
    let (dx, dy) = depth.map_or((0.0, 0.0), |(_, by)| by);
    [
        left - line + dx.min(0.0),
        top - line + dy.min(0.0),
        right + line + dx.max(0.0),
        bottom + line + dy.max(0.0),
    ]
}

/// The rows letters stand in, from top to bottom.
pub(crate) fn rows(mut parts: Vec<Ends>, line: f32) -> Vec<Ends> {
    parts.sort_by(|a, b| a[1].total_cmp(&b[1]));
    let mut rows: Vec<Ends> = Vec::new();
    for part in parts {
        let height = part[3] - part[1];
        // Letters of a row are side by side; only a small part of one is
        // above or below the rest of it.
        let most = if height < line * 0.5 {
            line * 0.15
        } else {
            height * -0.25
        };
        match rows.last_mut() {
            Some(row) if part[1] < row[3] + most => *row = all([*row, part].into_iter()),
            _ => rows.push(part),
        }
    }
    rows
}

/// The ends of as many `rows` as the text has lines, those that lie best in
/// the box.
pub(crate) fn nearest(rows: Vec<Ends>, lines: usize, [_, top, _, bottom]: Ends) -> Ends {
    let off = |rows: &&[Ends]| {
        let [_, t, _, b] = all(rows.iter().copied());
        (t - top).abs() + (b - bottom).abs()
    };
    let some = rows.windows(lines.min(rows.len()));
    let best = some.min_by(|a, b| off(a).total_cmp(&off(b)));
    all(best.unwrap_or_default().iter().copied())
}

/// Give `piece` the box between `ends`, counted from the middle of `frame`.
pub(crate) fn bound(piece: &mut Piece, frame: &Frame, ends: Ends, image: &Image) {
    let (w, h) = (frame.width / 2.0, frame.height / 2.0);
    if ends == [-w, -h, w, h] {
        return;
    }
    let [left, top, right, bottom] = ends;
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
