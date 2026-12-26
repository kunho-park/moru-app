//! What speaks against setting a piece anew. A picture with half of its old
//! letters, or without what they stood on, is worse than one in a language
//! somebody can't read.

use crate::colour::{Lab, main_colour, median};
use crate::find::Old;
use crate::frame::Frame;
use crate::mask::Mask;
use crate::near::Near;
use crate::{Colour, Image};

/// Why the letters that were found had better stay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Doubt {
    /// Not all of them have the colours new ones would get.
    Colours,
    /// What goes is more than letters, or less than all of them.
    Unclear,
}

/// How much letters stand out from what is right around them: a line, a shadow
/// or what they stand on. Of very thin ones there is too little to tell.
pub(crate) fn contrast(image: &Image, letters: &Mask) -> Option<f32> {
    let lab = |at: usize| {
        let (x, y) = letters.place(at);
        let [r, g, b, a] = image.at(x, y);
        (a >= 128).then(|| Lab::of([r, g, b]))
    };
    let own = letters.pixels().map(|(x, y)| image.at(x, y));
    let own: Vec<[u8; 3]> = own
        .filter_map(|[r, g, b, a]| (a >= 128).then_some([r, g, b]))
        .collect();
    if own.len() < 8 {
        return None;
    }
    let own = Lab::of(median(own)?);
    // Right beside a letter a pixel may be half of it.
    let edge = letters.grown(1, |_| true);
    let far = edge.grown(2, |_| true).less(&edge);
    let around = if far.count() >= 8 {
        far
    } else {
        edge.less(letters)
    };
    let around = around.indices();
    let mut around: Vec<f32> = around
        .map(|at| lab(at).map_or(1.0, |colour| colour.distance(own)))
        .collect();
    let middle = around.len() / 2;
    (!around.is_empty()).then(|| *around.select_nth_unstable_by(middle, f32::total_cmp).1)
}

/// Whether what went ends in the middle of something that stayed, as when a
/// shadow was left or a ribbon went as far as the letters: its rim stands out
/// from what is beside it, more than pixels do that always were side by side.
pub(crate) fn is_cut(old: &Image, new: &Image, went: &Mask, letters: usize) -> bool {
    let lab = |[r, g, b, a]: [u8; 4]| (a >= 128).then(|| Lab::of([r, g, b]));
    let is_odd = |one: [u8; 4], other: [u8; 4]| match (lab(one), lab(other)) {
        // Nobody tells apart what is nearly black.
        (Some(a), Some(b)) => {
            let channels = one.iter().zip(other).take(3);
            a.distance(b) > 0.1 && channels.map(|(a, b)| a.abs_diff(b)).max() > Some(36)
        }
        (a, b) => a.is_some() != b.is_some(),
    };
    let (mut rim, mut usual) = ((0, 0), (0, 0));
    for (at, is_in) in went.on.iter().enumerate() {
        let (x, y) = went.place(at);
        for (x2, y2) in [(x + 1, y), (x, y + 1)] {
            if x2 >= new.width || y2 >= new.height {
                continue;
            }
            let [one, other] = [new.at(x, y), new.at(x2, y2)];
            let is_new = [one != old.at(x, y), other != old.at(x2, y2)];
            let count = match ([*is_in, went.has(x2.into(), y2.into())], is_new) {
                ([true, false], [true, false]) | ([false, true], [false, true]) => &mut rim,
                ([false, false], [false, false]) => &mut usual,
                _ => continue,
            };
            count.0 += usize::from(is_odd(one, other));
            count.1 += 1;
        }
    }
    let share = |(odd, all): (usize, usize)| odd as f32 / all.max(1) as f32;
    share(rim) > share(usual) + 0.3 && rim.0 * 8 > letters.max(100)
}

/// Whether what is now where letters were is like nothing that was right around
/// them: what they stood on went as well. What somebody saw as a line or a
/// shadow of theirs, `told`, is no ground.
pub(crate) fn is_other(old: &Image, new: &Image, letters: &Old, told: [Option<Colour>; 2]) -> bool {
    let look = &letters.look;
    let outline = look.outline.map_or(0.0, |(_, width)| width);
    let by = look.depth.map_or((0.0, 0.0), |(_, by)| by);
    let edge = letters
        .letters
        .grown(outline.round() as usize + 1, |_| true);
    let edge = edge.swept(by);
    let around = edge.grown(2, |_| true).less(&edge);
    let main = |image: &Image, some: &Mask| {
        let some = some.pixels().map(|(x, y)| image.at(x, y));
        let some = some.filter_map(|[r, g, b, a]| (a >= 128).then_some([r, g, b]));
        median(some.collect()).map(Lab::of)
    };
    match (main(old, &around), main(new, &letters.letters)) {
        (Some(before), Some(now)) => {
            let mut told = told.iter().flatten();
            let is_side = told.any(|side| Lab::of(side.0).distance(before) < 0.15);
            before.distance(now) > 0.25 && !is_side
        }
        _ => false,
    }
}

/// The letters of a piece as they were found.
pub(crate) struct Found<'a> {
    pub near: &'a Near,
    pub frame: &'a Frame,
    pub line: f32,
    /// How many letters there should be.
    pub count: usize,
    pub capital: f32,
    /// From the top of the first line's letters to the foot of the last one's.
    pub rows: (f32, f32),
    pub stroke: f32,
    pub letters: &'a Mask,
    /// The letters with what is on their sides.
    pub with_sides: &'a Mask,
    /// What goes, and what else is drawn in and around the box.
    pub mask: &'a Mask,
    pub rest: &'a Mask,
    /// Which pixels are in or at the box of another piece that goes as well.
    pub goes: &'a [bool],
    /// The colours of the letters and of what is on their sides.
    pub fill: Vec<Lab>,
    pub sides: Vec<Lab>,
    /// Whether it is known what is behind them, and its colour if it has one.
    pub is_known: bool,
    pub behind: Option<Lab>,
}

impl Found<'_> {
    pub fn doubt(&self) -> Option<Doubt> {
        let letters = self.letters.count() as f32;
        match () {
            () if self.is_left() || self.hues() > 0.15 => Some(Doubt::Colours),
            () if self.is_plate() || self.is_short() => Some(Doubt::Unclear),
            () if self.is_joined() || self.is_cut() || self.goes_on() => Some(Doubt::Unclear),
            () if self.has_a_frame() => Some(Doubt::Unclear),
            () if self.thick() as f32 > letters * if self.is_known { 1.0 } else { 0.3 } => {
                Some(Doubt::Unclear)
            }
            () if self.half() as f32 > letters.max(100.0) * 0.15 => Some(Doubt::Unclear),
            () => None,
        }
    }

    /// Whether something that stays looks like one more of the letters: as
    /// high as the rest, beside them and made of lines as wide. The box may
    /// end in the middle of it.
    fn is_left(&self) -> bool {
        let (frame, line, stroke) = (self.frame, self.line, self.stroke);
        let mut is_left = false;
        self.rest.each(|part| {
            let [left, top, right, bottom] = self.near.ends(part, frame);
            let wide = self.rest.stroke_of(part.iter().copied());
            is_left |= top > self.rows.0 - line * 0.25
                && bottom < self.rows.1 + line * 0.25
                && (left + right).abs() < frame.width * 1.04
                && bottom - top > self.capital * 0.7
                && (stroke * 0.4..stroke * 2.5).contains(&wide);
        });
        is_left
    }

    /// Whether what goes is more than what is in the box: a drawing that touches
    /// the letters, or one of the next words.
    fn is_joined(&self) -> bool {
        let (near, line) = (self.near, self.line);
        let far = (line * 0.4).max(3.0);
        let is_beyond = |at: usize, far: f32| near.beyond[at] > far && !self.goes[at];
        let solid = self.mask.indices().filter(|at| near.solid(*at));
        let out = solid.filter(|at| is_beyond(*at, far)).count();
        let mut is_next = false;
        self.mask.each(|part| {
            let solid = part.iter().filter(|at| near.solid(**at));
            let out = solid.clone().filter(|at| is_beyond(**at, 1.0)).count();
            is_next |=
                out * 2 > solid.count() && out as f32 > (self.stroke * self.capital * 0.5).max(8.0);
        });
        out * 8 > self.letters.count() || is_next
    }

    /// Whether something that goes is as wide as half of the box and has no
    /// letter in it: a frame around them, or a line.
    fn has_a_frame(&self) -> bool {
        let mut has = false;
        self.mask.each(|part| {
            let solid = part.iter().copied().filter(|at| self.near.solid(*at));
            let solid: Vec<usize> = solid.collect();
            let [left, _, right, _] = self.near.ends(&solid, self.frame);
            let is_letter = solid.iter().any(|at| self.letters.on[*at]);
            has |= !is_letter && right - left > (self.frame.width * 0.5).max(self.line);
        });
        self.is_known && has
    }

    /// Whether a letter ends in the middle, with the rest of it staying.
    fn is_cut(&self) -> bool {
        let near = self.near;
        let is_end = |at: &&usize| {
            let (x, y) = self.letters.place(**at);
            let (x, y) = (i64::from(x), i64::from(y));
            let beside = [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)];
            let mut beside = beside.iter().filter_map(|(x, y)| self.mask.index(*x, *y));
            beside.any(|other| {
                let is_like = near.labs[other].distance(near.labs[**at]) < 0.05;
                !self.mask.on[other] && near.solid(other) && is_like
            })
        };
        let mut is_cut = false;
        self.letters.each(|part| {
            let [_, top, _, bottom] = near.ends(part, self.frame);
            let is_letter = bottom - top > self.capital * 0.5;
            let ends = part.iter().filter(is_end).count();
            is_cut |= is_letter && ends as f32 > self.stroke.max(2.0);
        });
        self.is_known && is_cut
    }

    /// Whether words go on where the box ends, in a colour they have there.
    fn goes_on(&self) -> bool {
        let (near, frame, line) = (self.near, self.frame, self.line);
        let half = frame.width / 2.0;
        [-1.0, 1.0].into_iter().any(|way: f32| {
            let along = |at: usize| {
                let (x, y) = near.place(at);
                frame.upright(x as f32 + 0.5, y as f32 + 0.5).0 * way
            };
            let last = self.mask.indices();
            let last = last.filter(|at| near.solid(*at) && along(*at) > half - line);
            let last: Vec<Lab> = last.map(|at| near.labs[at]).collect();
            // A dot before a line is none of its words.
            let (mut much, mut count) = (0.0, 0);
            self.rest.each(|part| {
                let [left, top, right, bottom] = near.ends(part, frame);
                let from = if way > 0.0 { left } else { -right };
                let is_one = top > self.rows.0 - line * 0.25
                    && bottom < self.rows.1 + line * 0.25
                    && bottom - top > self.capital * 0.6
                    && (-line * 0.2..line * 1.2).contains(&(from - half))
                    && right - left < line * 1.5;
                let main = main_colour(part.iter().map(|at| near.rgb(*at)));
                let is_like = main.is_some_and(|(colour, _)| {
                    let colour = Lab::of(colour);
                    let like = last.iter().filter(|other| other.distance(colour) < 0.06);
                    like.count() * 6 > last.len()
                });
                if is_one && is_like {
                    (much, count) = (much + right - left, count + 1);
                }
            });
            count > 1 && much > self.capital
        })
    }

    /// The ends of all letters, how wide the widest is and how many are high.
    fn sizes(&self) -> ([f32; 4], f32, usize) {
        let mut all = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let (mut widest, mut count) = (0.0_f32, 0);
        self.letters.each(|part| {
            let [left, top, right, bottom] = self.near.ends(part, self.frame);
            all = [
                all[0].min(left),
                all[1].min(top),
                all[2].max(right),
                all[3].max(bottom),
            ];
            widest = widest.max(right - left);
            count += usize::from(bottom - top > self.capital * 0.5);
        });
        (all, widest, count)
    }

    /// Whether what was found is one thing from end to end that is mostly
    /// full, as is what letters stand on.
    fn is_plate(&self) -> bool {
        let ([left, top, right, bottom], widest, _) = self.sizes();
        let full = self.letters.count() as f32 / ((right - left) * (bottom - top)).max(1.0);
        self.count > 2 && widest > self.frame.width * 0.8 && full > 0.5
    }

    /// Whether a letter is missing at one end of the box. On a picture, one in
    /// a colour that is also around the box looks like a part of it, but the
    /// line or the shadow it has is the same as that of the others.
    fn is_short(&self) -> bool {
        let ([left, _, right, _], _, count) = self.sizes();
        let half = self.frame.width / 2.0;
        let near = self.near;
        let (from, to) = match half - right > left + half {
            true => (right, half),
            false => (-half, left),
        };
        if self.is_known || count >= self.count || to - from < self.capital * 0.5 {
            return false;
        }
        let of_side = (0..near.labs.len()).filter(|at| {
            let (x, y) = near.place(*at);
            let (u, v) = self.frame.upright(x as f32 + 0.5, y as f32 + 0.5);
            let is_there = (from..to).contains(&u) && (self.rows.0..self.rows.1).contains(&v);
            let mut sides = self.sides.iter();
            is_there && sides.any(|side| near.labs[*at].distance(*side) < 0.12)
        });
        of_side.count() as f32 > (to - from) * self.capital * 0.15
    }

    /// How far apart the hues of two letters are at the most. Light and dark
    /// don't count, nor do pixels at the rim, which are half something else.
    fn hues(&self) -> f32 {
        let (near, frame) = (self.near, self.frame);
        let wide = self.capital.max(4.0);
        let mut slices = vec![([0.0; 2], 0); (frame.width / wide).ceil() as usize + 1];
        for at in self.mask.worn().indices().filter(|at| near.solid(*at)) {
            let colour = near.labs[at];
            let mut sides = self.sides.iter();
            let (x, y) = near.place(at);
            let along = frame.upright(x as f32, y as f32).0 + frame.width / 2.0;
            let slice = slices.get_mut((along.max(0.0) / wide) as usize);
            if let Some((sum, count)) = slice
                && let [a, b] = colour.hue()
                && a.hypot(b) > 0.05
                && !sides.any(|side| side.distance(colour) < 0.12)
            {
                *sum = [sum[0] + a, sum[1] + b];
                *count += 1;
            }
        }
        let much = (self.capital * self.stroke * 0.5).max(4.0);
        let hues = slices.iter().filter(|(_, count)| *count as f32 >= much);
        let hues: Vec<[f32; 2]> = hues
            .map(|(sum, count)| sum.map(|sum| sum / *count as f32))
            .collect();
        let pairs = hues.iter().flat_map(|a| hues.iter().map(move |b| (a, b)));
        pairs
            .map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]))
            .fold(0.0, f32::max)
    }

    /// How much goes that is on no letter's side and wider than their lines:
    /// something they stand on. On one colour or none, soft letters leave as
    /// much between them, but not of a colour of its own.
    fn thick(&self) -> usize {
        let near = self.near;
        let is_ground = |at: usize| {
            let far = self.behind.map(|behind| near.labs[at].distance(behind));
            far.is_some_and(|far| far < 0.05)
        };
        let odd = self.mask.less(self.with_sides);
        let mut odd = odd.less(&near.those(is_ground));
        for _ in 0..self.stroke.max(2.0).round() as usize {
            odd = odd.worn();
        }
        let main = main_colour(odd.indices().map(|at| near.rgb(at)));
        let is_one = main.is_some_and(|(_, share)| share > 0.6);
        match self.is_known && !is_one {
            true => 0,
            false => odd.count(),
        }
    }

    /// How much stays of what has the colours of the letters or of their
    /// sides and is joined to what goes.
    fn half(&self) -> usize {
        let near = self.near;
        let like = self.rest.with(
            (0..self.rest.on.len())
                .map(|at| {
                    let mut colours = self.fill.iter().chain(&self.sides);
                    self.rest.on[at] && colours.any(|colour| near.labs[at].distance(*colour) < 0.05)
                })
                .collect(),
        );
        let edge = self.mask.grown(1, |_| true);
        let joined = like.parts(|part| {
            let held = part
                .iter()
                .filter(|at| near.beyond[**at] <= self.line * 0.15);
            held.count() * 5 >= part.len() * 3 && part.iter().any(|at| edge.on[*at])
        });
        joined.count()
    }
}
