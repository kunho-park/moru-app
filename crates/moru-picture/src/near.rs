//! The pixels round a box: what is behind the letters there, and what is
//! drawn on it.

use crate::art::Colours;
use crate::colour::{Lab, Shades, main_colour};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::{Colour, Image, Piece};

/// What is behind a piece.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ground {
    /// Nothing, or as little as a pane of glass.
    Clear([u8; 4]),
    Flat([u8; 4]),
    Picture,
}

impl Ground {
    pub fn colour(self) -> Option<Lab> {
        match self {
            Ground::Flat([r, g, b, _]) => Some(Lab::of([r, g, b])),
            Ground::Clear(_) | Ground::Picture => None,
        }
    }

    fn is_like(self, other: Ground) -> bool {
        match (self.colour(), other.colour()) {
            (Some(one), Some(other)) => one.distance(other) < 0.05,
            (one, other) => one.is_none() && other.is_none(),
        }
    }
}

pub(crate) struct Near {
    part: Mask,
    /// How far each pixel is outside of the box, less than nothing in it.
    pub beyond: Vec<f32>,
    pixels: Vec<[u8; 4]>,
    pub labs: Vec<Lab>,
}

impl Near {
    /// Up to `reach` around the box, and what else is between the same rows
    /// and columns.
    pub fn of(image: &Image, frame: &Frame, reach: f32) -> Self {
        let bounds = frame.bounds(reach, image.width, image.height);
        let part = Mask::of(bounds, |_, _| false);
        let places = (0..part.on.len()).map(|at| part.place(at));
        let pixels: Vec<[u8; 4]> = places.clone().map(|(x, y)| image.at(x, y)).collect();
        // Many pixels are like the one before them.
        let mut last = ([0; 3], Lab::of([0; 3]));
        let labs = pixels.iter().map(|[r, g, b, _]| {
            let rgb = [*r, *g, *b];
            if rgb != last.0 {
                last = (rgb, Lab::of(rgb));
            }
            last.1
        });
        Near {
            beyond: places.map(|(x, y)| frame.beyond(x, y)).collect(),
            labs: labs.collect(),
            pixels,
            part,
        }
    }

    /// Where a pixel is in the picture.
    pub fn place(&self, at: usize) -> (u32, u32) {
        self.part.place(at)
    }

    pub fn solid(&self, at: usize) -> bool {
        self.pixels[at][3] >= 128
    }

    /// How much of a pixel is there.
    pub fn cover(&self, at: usize) -> f32 {
        f32::from(self.pixels[at][3]) / 255.0
    }

    /// Whether nothing at all is there.
    pub fn is_open(&self, at: usize) -> bool {
        self.pixels[at][3] == 0
    }

    pub fn rgb(&self, at: usize) -> [u8; 3] {
        let [r, g, b, _] = self.pixels[at];
        [r, g, b]
    }

    pub fn those(&self, yes: impl Fn(usize) -> bool) -> Mask {
        self.part.with((0..self.pixels.len()).map(yes).collect())
    }

    /// Which pixels are in one of `boxes`.
    pub fn held_by(&self, boxes: &[Frame]) -> Vec<bool> {
        let mut held = self.part.clone();
        boxes.iter().for_each(|frame| held.add(frame));
        held.on
    }

    /// Whether a pixel is nothing but `ground`.
    pub fn is(&self, ground: Ground) -> impl Fn(usize) -> bool + '_ {
        let colour = ground.colour();
        move |at| match colour {
            Some(colour) => self.solid(at) && self.labs[at].distance(colour) < 0.03,
            None => matches!(ground, Ground::Clear(_)) && !self.solid(at),
        }
    }

    /// What most of `among` are, and how many of them.
    fn most(&self, among: &[usize]) -> Option<(Ground, usize)> {
        let (solid, open): (Vec<usize>, Vec<usize>) = among.iter().partition(|at| self.solid(**at));
        // What is see-through has its own colour as well, if it is glass.
        let usual = |some: &[usize]| {
            let main = main_colour(some.iter().map(|at| self.rgb(*at)))?.0;
            let lab = Lab::of(main);
            let like = some
                .iter()
                .filter(|at| self.labs[**at].distance(lab) < 0.03);
            let mut alphas: Vec<u8> = like.map(|at| self.pixels[*at][3]).collect();
            let middle = alphas.len() / 2;
            let (_, alpha, _) = alphas.select_nth_unstable(middle);
            Some(([main[0], main[1], main[2], *alpha], alphas.len()))
        };
        match usual(&solid) {
            Some((colour, count)) if count > open.len() => Some((Ground::Flat(colour), count)),
            // Glass is the same all over. Where a good part is nothing at all,
            // the rest is a glow or a shadow that ends there.
            _ => {
                let nothing: Vec<usize> = open
                    .iter()
                    .copied()
                    .filter(|at| self.is_open(*at))
                    .collect();
                let behind = if nothing.len() * 5 > open.len() {
                    &nothing
                } else {
                    &open
                };
                usual(behind).map(|(colour, _)| (Ground::Clear(colour), open.len()))
            }
        }
    }

    /// What is behind the letters: what fills the box between them, be it a
    /// label hardly larger than they are, or else what lies right around it.
    /// Only pixels that are `mine` say anything about it.
    pub fn ground(
        &self,
        piece: &Piece,
        frame: &Frame,
        line: f32,
        mine: impl Fn(usize) -> bool,
    ) -> Ground {
        let within = |from: f32, to: f32| -> Vec<usize> {
            let held = |at: &usize| (from..to).contains(&self.beyond[*at]) && mine(*at);
            (0..self.pixels.len()).filter(held).collect()
        };
        let inside = within(f32::MIN, 0.0);
        let around = within(0.0, (line * 0.06).max(2.0));
        let further = within(line * 0.2, line * 0.5);
        let most = |some: &[usize]| self.most(some).and_then(|(ground, _)| ground.colour());
        let rings = [most(&around), most(&further)];
        let solid = inside.iter().copied().filter(|at| self.solid(*at));
        let mut told = self.told([piece.color].into_iter(), solid.clone());
        // What is all around the letters is not a side of theirs, though
        // somebody may have seen one there.
        let sides = [piece.outline, piece.depth].into_iter().flatten();
        let sides = self.told(sides, solid).into_iter();
        told.extend(sides.filter(|side| {
            let is = |ring: &Option<Lab>| ring.is_some_and(|ring| ring.distance(*side) < 0.03);
            !rings.iter().all(is)
        }));
        let art = Colours::of(self, frame, told[0], &told[1..], &mine);
        // A shadow may be nearly as dark as what it falls on. Just the colour
        // around a box may be a line that is drawn around the letters.
        let [most, _] = rings;
        let reach = |colour: &Lab| match most.map(|most| colour.distance(most)) {
            Some(far) if (0.03..0.1).contains(&far) => far * 0.5,
            _ => 0.1,
        };
        let reaches: Vec<f32> = told.iter().map(reach).collect();
        let letter = |at: usize| {
            let far = told.iter().map(|colour| self.labs[at].distance(*colour));
            self.solid(at) && far.zip(&reaches).any(|(far, reach)| far < *reach)
        };
        let between: Vec<usize> = inside.iter().copied().filter(|at| !letter(*at)).collect();
        // Where a letter ends beside the box, a pixel is only half of it.
        let ends = self.those(|at| self.beyond[at] <= 2.0 && mine(at) && letter(at));
        let ends = ends.grown(1, |_| true);
        let around: Vec<usize> = around.into_iter().filter(|at| !ends.on[*at]).collect();
        // What the letters stand on, past the half pixels at their edge.
        let letters = self.those(|at| self.beyond[at] <= 0.0 && mine(at) && letter(at));
        let edge = letters.grown(1, |_| true);
        let beside = edge.grown(2, |at| mine(at) && !letter(at)).less(&edge);
        let beside: Vec<usize> = beside.indices().collect();
        let (within, outside) = (self.most(&between), self.most(&around));
        if let Some((ground, count)) = within {
            let is = self.is(ground);
            let is_label = outside.is_none_or(|(other, _)| !ground.is_like(other));
            // The boards of a button have more colours than the one most of
            // them have, and all of them go on around the letters.
            let odd = |some: &mut dyn Iterator<Item = &usize>, most: usize| {
                let (mut odd, mut all) = (0, 0);
                for at in some.filter(|at| !ends.on[**at]) {
                    let goes_on = |art: &Colours| art.go_on(self.labs[*at]);
                    odd += usize::from(!is(*at) && art.as_ref().is_some_and(goes_on));
                    all += 1;
                }
                odd * most > all
            };
            if odd(&mut inside.iter(), 25) || !is_label && odd(&mut around.iter(), 12) {
                return Ground::Picture;
            }
            if is_label {
                let colours: Vec<Lab> = told.iter().copied().chain(ground.colour()).collect();
                let other = between
                    .iter()
                    .filter(|at| !is(**at) && !self.labs[**at].is_mixed(&colours));
                if count * 2 >= between.len() && other.count() * 6 <= inside.len() {
                    return ground;
                }
            } else {
                // A badge may end close to its words.
                if beside.iter().filter(|at| is(**at)).count() * 10 >= beside.len() * 9 {
                    return ground;
                }
            }
        }
        // At the edge of a picture there may be little around a box.
        let (main, around) = match around.len() >= 16 {
            true => (outside, around),
            false => (within, between),
        };
        let Some((ground, count)) = main else {
            return Ground::Picture;
        };
        // What else is on a side or two is a drawing beside the letters. On
        // more of them, or between the letters too, it is what they stand on.
        let is = self.is(ground);
        let mut sides = [(0, 0); 4];
        for at in &around {
            let (x, y) = self.place(*at);
            let (other, all) = &mut sides[frame.side(x, y)];
            *other += usize::from(!is(*at));
            *all += 1;
        }
        let sides = sides.iter().filter(|(other, all)| other * 10 > *all);
        let others = around.iter().filter(|at| !is(**at));
        let others = Shades::of(others.map(|at| self.labs[*at]));
        let close = beside.iter().filter(|at| self.beyond[**at] <= 0.0);
        let on = |at: &&usize| !is(**at) && others.have(self.labs[**at]);
        let are_beside =
            sides.count() <= 2 && close.clone().filter(on).count() * 10 <= close.count();
        match count * 10 >= around.len() * 9 || count * 20 >= around.len() * 11 && are_beside {
            true => ground,
            false => Ground::Picture,
        }
    }

    /// The colours of the pixels `which` says yes to.
    pub fn shades(&self, which: impl Fn(usize) -> bool) -> Shades {
        let some = (0..self.pixels.len()).filter(|at| self.solid(*at) && which(*at));
        Shades::of(some.map(|at| self.labs[at]))
    }

    /// The colours a good part of the pixels has that `which` says yes to.
    pub fn usual(&self, which: impl Fn(usize) -> bool) -> Shades {
        let some = (0..self.pixels.len()).filter(|at| self.solid(*at) && which(*at));
        Shades::usual(some.map(|at| self.labs[at]))
    }

    /// Left, top, right and bottom of some pixels, counted from the middle of
    /// a box and as it is turned.
    pub fn ends(&self, some: &[usize], frame: &Frame) -> [f32; 4] {
        let none = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        some.iter().fold(none, |[l, t, r, b], at| {
            let (x, y) = self.place(*at);
            let (u, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
            [
                l.min(u - 0.5),
                t.min(v - 0.5),
                r.max(u + 0.5),
                b.max(v + 0.5),
            ]
        })
    }

    /// The colours somebody read as they are among some pixels, or as read
    /// when there is too little of one to tell.
    pub fn told(
        &self,
        read: impl Iterator<Item = Colour>,
        among: impl Iterator<Item = usize> + Clone,
    ) -> Vec<Lab> {
        let least = among.clone().count() / 50;
        read.map(|read| Lab::of(self.real(read, least, among.clone()).unwrap_or(read.0)))
            .collect()
    }

    /// The colour somebody read as it really is: as close to it as there is
    /// one that `least` of the pixels `among` which to look have.
    pub fn real(
        &self,
        read: Colour,
        least: usize,
        among: impl Iterator<Item = usize> + Clone,
    ) -> Option<[u8; 3]> {
        let wanted = Lab::of(read.0);
        let reaches = [0.03, 0.05, 0.08, 0.14, 0.2, 0.3];
        reaches.into_iter().find_map(|reach| {
            let close = among.clone();
            let close = close.filter(|at| self.labs[*at].distance(wanted) < reach);
            let close: Vec<usize> = close.collect();
            if close.len() < least {
                return None;
            }
            Some(main_colour(close.iter().map(|at| self.rgb(*at)))?.0)
        })
    }
}
