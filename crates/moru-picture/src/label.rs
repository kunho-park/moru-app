//! What letters stand on. Who reads a picture may take a label or a ribbon for
//! a part of the letters: tell its colour as that of a line around them, or
//! where all of it is. The pixels know better.

use crate::colour::{Lab, Shades, main_colour};
use crate::find::{enough, line_height};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::near::Near;
use crate::settle::{Ends, bound, nearest, rows};
use crate::view::View;
use crate::{Colour, Image, Piece};

/// Each of `pieces` as far as it is letters.
pub(crate) fn all_off(image: &Image, pieces: &[Piece]) -> Vec<Piece> {
    let mut left = enough(image);
    let one = |piece: &Piece| {
        let frame = Frame::of(piece, image.width, image.height);
        match left.checked_sub(frame.area(line_height(piece, &frame), image) * 2) {
            Some(rest) => {
                left = rest;
                off(image, piece)
            }
            None => piece.clone(),
        }
    };
    pieces.iter().map(one).collect()
}

/// `piece` in a box round its letters alone, and with no line or shadow but
/// what is their own.
fn off(image: &Image, piece: &Piece) -> Piece {
    let mut piece = piece.clone();
    let Some(mut seen) = Seen::of(image, &piece) else {
        return piece;
    };
    [piece.outline, piece.depth] = seen.own_sides(&piece);
    if let Some((ends, label)) = seen.on_a_label(&piece) {
        let mut close = piece.clone();
        let mut to = |frame: &Frame, ends: Ends| {
            bound(&mut close, frame, ends.map(|end| end * seen.by), image);
            Seen::of(image, &close)
        };
        let Some(closer) = to(&Frame::of(&piece, image.width, image.height), ends) else {
            return piece;
        };
        // Some of a picture's own colours may be like that of a shadow, those
        // of a label that ends in the box are not.
        let is_own = |side: &Colour| !label.as_ref().is_some_and(|one| one.have(Lab::of(side.0)));
        let sides = closer.own_sides(&piece).map(|side| side.filter(is_own));
        let letters: Vec<usize> = closer.with(sides).indices().collect();
        let ends = closer.near.ends(&letters, &closer.frame);
        let by = closer.by;
        let frame = Frame::of(&close, image.width, image.height);
        bound(&mut close, &frame, ends.map(|end| end * by), image);
        [close.outline, close.depth] = sides;
        (piece, seen) = (close, closer);
    }
    if let Some(line) = seen.line_around() {
        let is = |side: &Colour| Lab::of(side.0).distance(Lab::of(line.0)) < 0.1;
        if ![piece.outline, piece.depth].iter().flatten().any(is) {
            piece.outline = Some(line);
        }
    }
    piece
}

/// Letters by their colour alone, and what is around them.
struct Seen {
    near: Near,
    frame: Frame,
    line: f32,
    letter: Lab,
    letters: Mask,
    /// How high most of them are, whatever else the box holds.
    tall: f32,
    /// How many pixels of the picture are one here, each way.
    by: f32,
}

impl Seen {
    fn of(image: &Image, piece: &Piece) -> Option<Self> {
        let frame = Frame::of(piece, image.width, image.height);
        let line = line_height(piece, &frame);
        let margin = (line * 0.5).max(3.0);
        let bounds = frame.bounds(margin, image.width, image.height);
        let view = View::of(image, bounds, line);
        let (near, frame, by) = match &view {
            Some(view) => {
                let (frame, by) = (view.frame(&frame), view.by as f32);
                (Near::of(&view.image, &frame, margin / by), frame, by)
            }
            None => (Near::of(image, &frame, margin), frame, 1.0),
        };
        let solid = (0..near.labs.len()).filter(|at| near.beyond[*at] <= 0.0 && near.solid(*at));
        let least = solid.clone().count().div_ceil(50);
        let letter = Lab::of(near.real(piece.color, least, solid)?);
        let letters = near.those(|at| {
            let is_one = near.labs[at].distance(letter) < 0.12;
            is_one && near.solid(at) && near.beyond[at] <= 0.0
        });
        let mut highs = Vec::new();
        letters.each(|part| {
            let [_, top, _, bottom] = near.ends(part, &frame);
            highs.extend((part.len() > 3).then_some(bottom - top));
        });
        highs.sort_by(f32::total_cmp);
        Some(Seen {
            tall: *highs.get(highs.len() / 2)?,
            line: line / by,
            near,
            frame,
            letter,
            letters,
            by,
        })
    }

    /// The line and the shadow somebody saw around the letters, without what
    /// goes on behind them.
    fn own_sides(&self, piece: &Piece) -> [Option<Colour>; 2] {
        [piece.outline, piece.depth].map(|side| side.filter(|side| !self.goes_on(*side)))
    }

    /// The letters with `sides`.
    fn with(&self, sides: [Option<Colour>; 2]) -> Mask {
        let sides = sides.into_iter().flatten();
        let sides: Vec<Lab> = sides.filter_map(|side| self.real(side)).collect();
        self.letters.grown(self.far(), |at| {
            let is = |side: &Lab| self.near.labs[at].distance(*side) < self.apart(*side).min(0.1);
            self.near.solid(at) && sides.iter().any(is)
        })
    }

    /// A colour somebody read as it is in the box.
    fn real(&self, read: Colour) -> Option<Lab> {
        let near = &self.near;
        let solid = (0..near.labs.len()).filter(|at| near.beyond[*at] <= 0.0 && near.solid(*at));
        let least = solid.clone().count().div_ceil(50);
        Some(Lab::of(near.real(read, least, solid)?))
    }

    /// Half the way from the letters' colour to another.
    fn apart(&self, colour: Lab) -> f32 {
        colour.distance(self.letter) * 0.5
    }

    /// How far from the letters a line or a shadow may get.
    fn far(&self) -> usize {
        let far = (self.letters.stroke() * 1.5).max(self.tall * 0.2);
        far.max(3.0).round() as usize
    }

    /// The ends of the letters, if they stand on something that the box holds
    /// with them: all of it, and then in which colours, or only its rim that
    /// has theirs.
    fn on_a_label(&self, piece: &Piece) -> Option<(Ends, Option<Shades>)> {
        let (near, letters) = (&self.near, &self.letters);
        let high = |ends: &Ends| ends[3] - ends[1];
        let mut parts: Vec<Vec<usize>> = Vec::new();
        letters.each(|part| parts.push(part.to_vec()));
        // Past the half pixels at its edge, a letter has the label all around
        // it, and the rim of the label has it to one side.
        let mut around: Vec<Vec<usize>> = vec![Vec::new(); parts.len()];
        letters.spread(&parts, 3, |part, step, at| {
            if step > 1 {
                around[part].push(at);
            }
        });
        let ends: Vec<Ends> = parts.iter().map(|p| near.ends(p, &self.frame)).collect();
        let some: Vec<usize> = (0..parts.len())
            .filter(|at| around[*at].len() > 3)
            .collect();
        // Letters are in the middle of the box, wherever its ends are, and
        // none is much higher than the rest.
        let half = self.frame.height * 0.5;
        let middle = some.iter().copied();
        let middle = middle.filter(|at| (ends[*at][1] + ends[*at][3]).abs() < half);
        let mut usual: Vec<f32> = middle.clone().map(|at| high(&ends[at])).collect();
        usual.sort_by(f32::total_cmp);
        let most = usual.get(usual.len() / 2)? * 1.6;
        let middle = middle.filter(|at| high(&ends[*at]) <= most);
        let middle: Vec<usize> = middle.flat_map(|at| &around[at]).copied().collect();
        let label = Shades::one(middle.iter().map(|at| near.labs[*at]));
        let is_label = |at: usize| near.solid(at) && label.have(near.labs[at]);
        // What is nowhere around the box begins and ends in it.
        let usual = near.usual(|at| near.beyond[at] > 0.0);
        let strange = middle.iter().filter(|at| !usual.have(near.labs[**at]));
        let is_in_box = strange.count() * 10 >= middle.len() * 7;
        let share = |at: usize| {
            let on = around[at].iter().filter(|at| is_label(**at)).count();
            on as f32 / around[at].len() as f32
        };
        let shares: Vec<(usize, f32)> = some.iter().map(|at| (*at, share(*at))).collect();
        let of = |yes: &dyn Fn(f32) -> bool| -> Vec<usize> {
            let some = shares.iter().filter(|(_, share)| yes(*share));
            some.map(|(at, _)| *at).collect()
        };
        let [on, rim] = [of(&|share| share >= 0.7), of(&|share| share < 0.7)];
        let count = piece.text.chars().filter(|c| !c.is_whitespace()).count();
        if on.len() * 3 < count * 2 {
            return None;
        }
        // Half of a letter may have another colour, or a line around it.
        let mut whole = ends.clone();
        let mut whose = vec![usize::MAX; near.labs.len()];
        on.iter().for_each(|at| whose[parts[*at][0]] = *at);
        near.those(|at| near.solid(at) && !is_label(at))
            .each(|part| {
                let all = near.ends(part, &self.frame);
                for at in part.iter().map(|at| whose[*at]) {
                    if let Some(ends) = whole.get_mut(at)
                        && high(&all) <= (high(ends).max(most) * 2.5).min(self.line)
                    {
                        *ends = all;
                    }
                }
            });
        let on: Vec<Ends> = on.iter().map(|at| whole[*at]).collect();
        let tallest = on.iter().map(high).fold(0.0, f32::max);
        let Frame { width, height, .. } = self.frame;
        let all = [-width / 2.0, -height / 2.0, width / 2.0, height / 2.0];
        let (rows, lines) = (rows(on, tallest), piece.text.lines().count().max(1));
        if rows.len() < lines {
            return None;
        }
        let new = nearest(rows, lines, all);
        let [left, top, right, bottom] = new;
        // The rim of a label is higher than the letters on it, or above or
        // below them. What is neither may be a letter that touches it.
        let is_rim = |at: &usize| {
            let [_, t, _, b] = ends[*at];
            b - t > tallest * 1.3 || b.min(bottom) - t.max(top) < (b - t) * 0.5
        };
        // One that is on the label for the most part may be a letter as well.
        let unsure = shares
            .iter()
            .filter(|(_, share)| (0.55..0.7).contains(share));
        let most = match () {
            () if unsure.clone().any(|(at, _)| !is_rim(at)) => return None,
            () if !rim.is_empty() && rim.iter().all(is_rim) => 0.75,
            () if is_in_box => 0.5,
            () => return None,
        };
        let is_small = right - left >= width * 0.45
            && (right - left) * (bottom - top) <= width * height * most;
        is_small.then_some((new, is_in_box.then_some(label)))
    }

    /// Whether a colour somebody saw around the letters goes on behind them:
    /// there is much of it further from them than a line or a shadow gets, and
    /// it is not much rarer there than close to them.
    fn goes_on(&self, read: Colour) -> bool {
        let near = &self.near;
        let Some(side) = self.real(read) else {
            return false;
        };
        let apart = self.apart(side);
        // Those that a box a little off cuts are still letters outside of it.
        let is_in = |at: &usize| near.beyond[*at] <= 0.0;
        let letters = near
            .those(|at| near.solid(at) && near.labs[at].distance(self.letter) < apart.min(0.16))
            .parts(|part| part.iter().any(is_in));
        let count = letters.indices().filter(is_in).count();
        let reach = apart.min(0.05);
        let all = |_: usize| true;
        let far = self.far();
        let [edge, beside, beyond] = [1, far, far * 3].map(|steps| letters.grown(steps, all));
        // Only what is joined to them; a frame further on may have the colour
        // of their shadow.
        let like = near
            .those(|at| near.solid(at) && !letters.on[at] && near.labs[at].distance(side) < reach);
        let start = letters.grown(2, all);
        let like = like.parts(|part| part.iter().any(|at| start.on[*at]));
        let (close, further) = (beside.less(&edge), beyond.less(&beside));
        // The box may hold little more than a label, or end close to them.
        [f32::MAX, 0.0].into_iter().any(|most| {
            let of = |some: &Mask| {
                let some = some
                    .indices()
                    .filter(|at| near.solid(*at) && near.beyond[*at] <= most);
                let its = some.clone().filter(|at| like.on[*at]).count();
                (its, its as f32 / some.count().max(1) as f32)
            };
            let ((_, close), (much, share)) = (of(&close), of(&further));
            much * 5 >= count && share >= close * 0.35
        })
    }

    /// The colour of a line around the letters, whoever told of it or not. A
    /// label is around them as well, but it is also where they leave room.
    fn line_around(&self) -> Option<Colour> {
        let near = &self.near;
        let most = self.far();
        let letters: Vec<usize> = self.letters.indices().collect();
        let mut steps = vec![most + 2; near.labs.len()];
        letters.iter().for_each(|at| steps[*at] = 0);
        let mut rings = vec![Vec::new(); most + 1];
        let all = std::slice::from_ref(&letters);
        self.letters.spread(all, most + 1, |_, step, at| {
            steps[at] = step;
            rings[step - 1].push(at);
        });
        let main = |some: &[usize]| {
            let some = some.iter().filter(|at| near.solid(**at));
            main_colour(some.map(|at| near.rgb(*at)))
        };
        let ways = rings.iter().take(2).filter_map(|ring| main(ring));
        let (line, share) = ways.max_by(|a, b| a.1.total_cmp(&b.1))?;
        let colour = Lab::of(line);
        let is = |at: &usize| near.solid(*at) && near.labs[*at].distance(colour) < 0.08;
        let has = |ring: &Vec<usize>| ring.iter().filter(|at| is(at)).count() * 2 > ring.len();
        let wide = rings.iter().rposition(has)? + 1;
        let [left, top, right, bottom] = near.ends(&letters, &self.frame);
        let more = wide as f32;
        let is_room = |at: &usize| {
            let (x, y) = near.place(*at);
            let (u, v) = self.frame.upright(x as f32 + 0.5, y as f32 + 0.5);
            let is_between = (left - more..right + more).contains(&u);
            steps[*at] > wide && is_between && (top - more..bottom + more).contains(&v)
        };
        let room: Vec<usize> = (0..steps.len()).filter(is_room).collect();
        let (its, all) = (room.iter().filter(|at| is(at)).count(), room.len());
        // Where a letter ends, a pixel is part letter and part what is behind.
        let behind = main(&room).map(|(behind, _)| Lab::of(behind));
        let is_half = behind.is_some_and(|behind| colour.is_mixed(&[self.letter, behind]));
        (share > 0.8 && wide <= most && all >= 8 && its * 5 <= all && !is_half)
            .then_some(Colour(line))
    }
}
