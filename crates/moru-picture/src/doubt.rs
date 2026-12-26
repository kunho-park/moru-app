//! What speaks against setting a piece anew. A picture with half of its old
//! letters, or without what they stood on, is worse than one in a language
//! somebody can't read.

use crate::Image;
use crate::colour::{Lab, main_colour, median};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::near::Near;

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

/// The letters of a piece as they were found.
pub(crate) struct Found<'a> {
    pub near: &'a Near,
    pub frame: &'a Frame,
    pub line: f32,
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
            () if self.thick() as f32 > letters * if self.is_known { 1.0 } else { 0.3 } => {
                Some(Doubt::Unclear)
            }
            () if self.half() as f32 > letters.max(100.0) * 0.15 => Some(Doubt::Unclear),
            () => None,
        }
    }

    /// Whether something that stays looks like one more of the letters: as
    /// high as the rest, beside them and made of lines as wide.
    fn is_left(&self) -> bool {
        let (frame, line, stroke) = (self.frame, self.line, self.stroke);
        let mut is_left = false;
        self.rest.each(|part| {
            let [left, top, right, bottom] = self.near.ends(part, frame);
            let wide = self.rest.stroke_of(part.iter().copied());
            is_left |= top > self.rows.0 - line * 0.25
                && bottom < self.rows.1 + line * 0.25
                && left > -frame.width * 0.52
                && right < frame.width * 0.52
                && bottom - top > self.capital * 0.7
                && (stroke * 0.4..stroke * 2.5).contains(&wide);
        });
        is_left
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
