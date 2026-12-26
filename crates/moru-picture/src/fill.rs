//! What was behind the letters.

use std::collections::HashSet;

use crate::Image;
use crate::colour::Lab;
use crate::find::Old;
use crate::mask::Mask;
use crate::near::Ground;
use crate::view::View;

/// Take the old letters out of `image` and put there what was behind them:
/// nothing, one colour, the picture without its lettering, or else more of
/// what is around them. Where pixels are `fine`, one colour has its shades.
pub(crate) fn clear(image: &mut Image, olds: &[&Old], plate: Option<&Image>, fine: bool) {
    let mut holes: Vec<&Old> = Vec::new();
    for old in olds {
        match (old.ground, plate) {
            (Ground::Flat(colour), _) if fine => {
                let around = Around::of(image, old, &[]);
                let (place, cells) = (around.place(), around.shaded(colour));
                paint(image, &old.mask, |x, y| cells[place(x, y)]);
            }
            (Ground::Clear(colour) | Ground::Flat(colour), _) => {
                paint(image, &old.mask, |_, _| colour);
            }
            (Ground::Picture, Some(plate)) => paint(image, &old.mask, |x, y| plate.at(x, y)),
            // Letters may be told more than once.
            (Ground::Picture, None) if holes.iter().any(|hole| hole.mask.covers(&old.mask)) => {}
            (Ground::Picture, None) => holes.push(old),
        }
    }
    // The letters of a piece are not what is behind the one beside it.
    let mut left = ALL_TEXTURED;
    for (at, old) in holes.iter().enumerate() {
        let around = Around::of(image, old, &holes[at + 1..]);
        let (place, cells) = (around.place(), around.filled(&mut left));
        paint(image, &old.mask, |x, y| cells[place(x, y)]);
    }
}

fn paint(image: &mut Image, mask: &Mask, colour: impl Fn(u32, u32) -> [u8; 4]) {
    for (x, y) in mask.pixels() {
        *image.at_mut(x, y) = colour(x, y);
    }
}

/// The part of a picture some pixels are missing from.
struct Around {
    left: u32,
    top: u32,
    /// How many pixels each way are one of `cells`.
    by: u32,
    width: usize,
    height: usize,
    cells: Vec<[u8; 4]>,
    /// Which are to be filled, which else are not known, and which are around
    /// the label the letters are on.
    hole: Vec<bool>,
    missing: Vec<bool>,
    off_label: Vec<bool>,
}

/// Up to this many pixels are filled with the texture around them; a larger
/// hole only gets its colours.
const TEXTURED: usize = 14_000;
/// And up to this many in all holes of a picture.
const ALL_TEXTURED: usize = 40 * TEXTURED;
/// With no more colours around it, a picture was made pixel by pixel.
const FEW: usize = 64;
/// And its letters are no larger than this together.
const DRAWN: usize = 200_000;
/// A patch is this many pixels to every side of its middle.
const PATCH: i64 = 3;

impl Around {
    fn of(image: &Image, old: &Old, others: &[&Old]) -> Self {
        const MARGIN: u32 = 28;
        let mask = &old.mask;
        let left = mask.left.saturating_sub(MARGIN);
        let top = mask.top.saturating_sub(MARGIN);
        let right = (mask.left + mask.width as u32 + MARGIN).min(image.width);
        let bottom = (mask.top + mask.height as u32 + MARGIN).min(image.height);
        let view = View::of(image, [left, top, right, bottom], 0.0);
        let by = view.as_ref().map_or(1, |view| view.by);
        let (width, height) = ((right - left).div_ceil(by), (bottom - top).div_ceil(by));
        let places = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let places = places.map(|(x, y)| (left + x * by, top + y * by));
        // A pixel that is missing spoils those it is one with.
        let any = |which: &dyn Fn((u32, u32)) -> bool, (x, y): (u32, u32)| {
            (0..by * by).any(|at| which((x + at % by, y + at / by)))
        };
        let in_hole = |(x, y): (u32, u32)| mask.has(i64::from(x), i64::from(y));
        // A drawing beside the letters ends there, and does not go on behind
        // them.
        let unknown = others.iter().map(|other| &other.mask).chain([&old.drawing]);
        let unknown: Vec<&Mask> = unknown
            .filter(|other| other.is_near(mask, MARGIN))
            .take(64)
            .collect();
        let in_any = |(x, y): (u32, u32)| {
            let mut unknown = unknown.iter();
            unknown.any(|other| other.has(i64::from(x), i64::from(y)))
        };
        let is_off = |(x, y): (u32, u32)| {
            let [r, g, b, a] = image.at(x.min(image.width - 1), y.min(image.height - 1));
            let label = old.label.as_ref();
            a >= 128 && label.is_some_and(|label| !label.has(Lab::of([r, g, b])))
        };
        let hole: Vec<bool> = places.clone().map(|at| any(&in_hole, at)).collect();
        let missing = places.clone().zip(&hole);
        Around {
            left,
            top,
            by,
            width: width as usize,
            height: height as usize,
            missing: missing
                .map(|(at, hole)| *hole || any(&in_any, at))
                .collect(),
            hole,
            off_label: places.clone().map(|at| any(&is_off, at)).collect(),
            cells: match view {
                Some(view) => view.image.pixels,
                None => places.map(|(x, y)| image.at(x, y)).collect(),
            },
        }
    }

    /// Which cell a pixel of the picture is in.
    fn place(&self) -> impl Fn(u32, u32) -> usize + use<> {
        let (left, top, by, width) = (self.left, self.top, self.by, self.width);
        move |x, y| ((y - top) / by) as usize * width + ((x - left) / by) as usize
    }

    /// The cells with the hole filled with one colour, or with its shades where
    /// it has some beside the hole. What else is there does not go on in it.
    fn shaded(mut self, flat: [u8; 4]) -> Vec<[u8; 4]> {
        let lab = |[r, g, b, _]: [u8; 4]| Lab::of([r, g, b]);
        let colour = lab(flat);
        for (missing, cell) in self.missing.iter_mut().zip(&self.cells) {
            *missing |= lab(*cell).distance(colour) > 0.08;
        }
        let hole = Mask {
            left: 0,
            top: 0,
            width: self.width,
            height: self.height,
            on: self.hole.clone(),
        };
        let beside = hole.grown(3, |_| true).less(&hole);
        let known = beside.indices().filter(|at| !self.missing[*at]);
        let same = known.clone().filter(|at| self.cells[*at] == flat).count();
        match same * 2 >= known.count() {
            true => vec![flat; self.cells.len()],
            false => self.smooth(),
        }
    }

    /// The cells with the hole filled. Of the `left` pixels that may get a
    /// texture, its own are taken.
    fn filled(mut self, left: &mut usize) -> Vec<[u8; 4]> {
        let holes = self.hole.iter().filter(|hole| **hole).count();
        let is_drawn = |around: &Self| {
            let known = around.cells.iter().zip(&around.missing);
            let mut known = known.filter(|(_, missing)| !**missing);
            let mut colours = HashSet::new();
            let mut are_few = || {
                known.all(|(cell, _)| {
                    colours.insert(cell);
                    colours.len() <= FEW
                })
            };
            around.by == 1 && holes <= DRAWN && are_few()
        };
        if is_drawn(&self) {
            return self.nearest();
        }
        // What is around a label does not go on in it.
        let off = self.missing.iter_mut().zip(&self.off_label);
        off.for_each(|(missing, off)| *missing |= off);
        if is_drawn(&self) {
            return self.nearest();
        }
        let smooth = self.smooth();
        if self.by > 1 || holes > TEXTURED.min(*left) {
            return smooth;
        }
        *left -= holes;
        self.textured(smooth)
    }

    /// What is made of few colours goes on along the row or the column where
    /// both ends of a gap are alike, as boards and frames do, and else as the
    /// nearest pixel is.
    fn nearest(&self) -> Vec<[u8; 4]> {
        let (width, height) = (self.width as i64, self.height as i64);
        let beside = |at: usize, (dx, dy): (i64, i64)| {
            let (x, y) = (at as i64 % width + dx, at as i64 / width + dy);
            let within = (0..width).contains(&x) && (0..height).contains(&y);
            within.then_some((y * width + x) as usize)
        };
        // The first known pixel to one side, and how far it is to it.
        let seek = |at: usize, step: (i64, i64)| {
            let way = std::iter::successors(beside(at, step), |at| beside(*at, step));
            (1u32..).zip(way).find(|(_, at)| !self.missing[*at])
        };
        // Whether a line one pixel wide runs through a pixel, as between two
        // boards.
        let is_line = |at: usize, (dx, dy): (i64, i64)| {
            [(dy, dx), (-dy, -dx)].into_iter().all(|step| {
                let other = beside(at, step).filter(|at| !self.missing[*at]);
                other.is_some_and(|other| self.cells[other] != self.cells[at])
            })
        };
        let known = |at: usize| {
            let ways = [[(-1, 0), (1, 0)], [(0, -1), (0, 1)]];
            let ends = ways.map(|way| way.map(|step| seek(at, step)));
            let across = ways.iter().zip(&ends).filter_map(|(way, ends)| {
                let [Some(one), Some(other)] = ends else {
                    return None;
                };
                let nearer = one.min(other).1;
                match is_line(one.1, way[0]) && is_line(other.1, way[0]) {
                    true => Some((0, nearer)),
                    false if self.cells[one.1] == self.cells[other.1] => {
                        Some((one.0 + other.0, nearer))
                    }
                    false => None,
                }
            });
            let near = ends.iter().flatten().flatten().copied();
            across.min().or(near.min())
        };
        let mut out = self.cells.clone();
        for at in (0..out.len()).filter(|at| self.hole[*at]) {
            if let Some((_, known)) = known(at) {
                out[at] = self.cells[known];
            }
        }
        out
    }

    /// Shrink what is known until nothing is missing, then let every missing
    /// pixel take the colour of the next smaller picture.
    fn smooth(&self) -> Vec<[u8; 4]> {
        let cells = self.cells.iter().zip(&self.missing);
        let mut levels = vec![Level {
            width: self.width,
            height: self.height,
            cells: cells
                .map(|([r, g, b, a], missing)| {
                    let share = f32::from(*a) / 255.0;
                    // What is see-through has no colour.
                    let [r, g, b] = [r, g, b].map(|c| f32::from(*c) * share);
                    match missing {
                        true => Known::default(),
                        false => Known([r, g, b, share], 1.0),
                    }
                })
                .collect(),
        }];
        while let Some(last) = levels.last()
            && (last.width > 1 || last.height > 1)
            && last.cells.iter().any(|cell| cell.1 == 0.0)
        {
            levels.push(last.smaller());
        }
        for at in (1..levels.len()).rev() {
            let (finer, coarser) = levels.split_at_mut(at);
            finer[at - 1].complete(&coarser[0]);
        }
        let cells = levels.swap_remove(0).cells;
        let whole = |Known([r, g, b, share], _)| {
            let [r, g, b] = [r, g, b].map(|c| (c / f32::max(share, 0.001)).round() as u8);
            [r, g, b, (share * 255.0).round() as u8]
        };
        cells.into_iter().map(whole).collect()
    }

    /// From its edge inwards, put into the hole the patch from around it that
    /// goes on best from what is there. `smooth` says about which colours are
    /// due where nothing is there yet.
    fn textured(&self, smooth: Vec<[u8; 4]>) -> Vec<[u8; 4]> {
        let (width, height) = (self.width as i64, self.height as i64);
        let at = |x: i64, y: i64| (y * width + x) as usize;
        let steps: Vec<(i64, i64)> = (-PATCH..=PATCH)
            .flat_map(|dy| (-PATCH..=PATCH).map(move |dx| (dx, dy)))
            .collect();
        let sources: Vec<usize> = (PATCH..height - PATCH)
            .flat_map(|y| (PATCH..width - PATCH).map(move |x| (x, y)))
            .filter(|(x, y)| {
                let mut patch = steps.iter().map(|(dx, dy)| at(x + dx, y + dy));
                self.cells[at(*x, *y)][3] >= 128 && patch.all(|at| !self.missing[at])
            })
            .map(|(x, y)| at(x, y))
            .collect();
        if sources.is_empty() {
            return smooth;
        }
        let stride = sources.len().div_ceil(9_000);
        let sources: Vec<usize> = sources.into_iter().step_by(stride).collect();
        let lab = |[r, g, b, a]: [u8; 4]| (a >= 128).then(|| Lab::of([r, g, b]));
        let mut out = smooth;
        let mut labs: Vec<Option<Lab>> = out.iter().map(|cell| lab(*cell)).collect();
        let mut open = self.missing.clone();
        // The patch around a pixel as far as there is one.
        let patch = |of: usize| {
            let (x, y) = (of as i64 % width, of as i64 / width);
            let places = steps.iter().map(move |(dx, dy)| (x + dx, y + dy));
            let within = |(x, y): &(i64, i64)| (0..width).contains(x) && (0..height).contains(y);
            places.filter(within).map(|(x, y)| at(x, y))
        };
        let mut left: Vec<usize> = (0..open.len()).filter(|at| self.hole[*at]).collect();
        // How much is known around each of them.
        let mut known = vec![0u8; open.len()];
        for hole in &left {
            known[*hole] = patch(*hole).filter(|at| !open[*at]).count() as u8;
        }
        loop {
            left.retain(|hole| open[*hole]);
            let edge = left.iter().map(|hole| (known[*hole], *hole));
            let mut edge: Vec<(u8, usize)> = edge.filter(|(known, _)| *known > 0).collect();
            edge.sort_unstable_by(|a, b| b.cmp(a));
            let Some(&(most, _)) = edge.first() else {
                break;
            };
            for (much, hole) in edge {
                if u32::from(much) * 10 < u32::from(most) * 9 {
                    break;
                }
                if !open[hole] {
                    continue;
                }
                // What is known first: it tells soonest what does not go on
                // from there.
                let (new, old): (Vec<usize>, Vec<usize>) = patch(hole).partition(|at| open[*at]);
                let counts = old.iter().map(|at| (at, 1.0));
                let inside = counts.chain(new.iter().map(|at| (at, 0.12)));
                let inside: Vec<(usize, Option<Lab>, f32)> =
                    inside.map(|(at, much)| (*at, labs[*at], much)).collect();
                let (x, y) = (hole as i64 % width, hole as i64 / width);
                let mut best = (f32::MAX, sources[0]);
                for source in &sources {
                    // Of two as good ones the nearer has more to do with it.
                    let (sx, sy) = (*source as i64 % width, *source as i64 / width);
                    let mut far = (sx - x).abs().max((sy - y).abs()) as f32 * 0.0004;
                    for (at, here, much) in &inside {
                        let there = labs[at + source - hole];
                        far += much
                            * match (here, there) {
                                (Some(here), Some(there)) => here.squares(there),
                                (None, None) => 0.0,
                                // At the end of a picture its colours matter
                                // more.
                                _ => 0.0225,
                            };
                        if far >= best.0 {
                            break;
                        }
                    }
                    if far < best.0 {
                        best = (far, *source);
                    }
                }
                for to in new {
                    let from = to + best.1 - hole;
                    out[to] = self.cells[from];
                    labs[to] = labs[from];
                    open[to] = false;
                    patch(to).for_each(|at| known[at] += 1);
                }
            }
        }
        out
    }
}

/// Four channels and how much of them is known.
#[derive(Clone, Copy, Default)]
struct Known([f32; 4], f32);

struct Level {
    width: usize,
    height: usize,
    cells: Vec<Known>,
}

impl Level {
    fn smaller(&self) -> Level {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let cells = (0..width * height).map(|at| {
            let (x, y) = (at % width * 2, at / width * 2);
            let mut sum = Known::default();
            for (x, y) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
                if x < self.width && y < self.height {
                    let Known(colour, weight) = self.cells[y * self.width + x];
                    (0..4).for_each(|c| sum.0[c] += colour[c] * weight);
                    sum.1 += weight;
                }
            }
            match sum.1 > 0.0 {
                true => Known(sum.0.map(|c| c / sum.1), 1.0),
                false => sum,
            }
        });
        Level {
            width,
            height,
            cells: cells.collect(),
        }
    }

    fn complete(&mut self, smaller: &Level) {
        for at in 0..self.cells.len() {
            if self.cells[at].1 > 0.0 {
                continue;
            }
            // Between the four nearest cells of the smaller picture.
            let place = |at: usize, most: usize| {
                let at = (at as f32 / 2.0 - 0.25).clamp(0.0, most as f32 - 1.0);
                let low = at as usize;
                (low, (low + 1).min(most - 1), at.fract())
            };
            let (x0, x1, fx) = place(at % self.width, smaller.width);
            let (y0, y1, fy) = place(at / self.width, smaller.height);
            let cell = |x: usize, y: usize| smaller.cells[y * smaller.width + x].0;
            let (a, b, c, d) = (cell(x0, y0), cell(x1, y0), cell(x0, y1), cell(x1, y1));
            let colour = std::array::from_fn(|i| {
                let upper = a[i] + (b[i] - a[i]) * fx;
                let lower = c[i] + (d[i] - c[i]) * fx;
                upper + (lower - upper) * fy
            });
            self.cells[at] = Known(colour, 1.0);
        }
    }
}
