//! What was behind the letters.

use crate::Image;
use crate::colour::Lab;
use crate::find::Old;
use crate::mask::Mask;
use crate::near::Ground;

/// Take the old letters out of `image` and put there what was behind them:
/// nothing, one colour, the picture without its lettering, or else more of
/// what is around them.
pub(crate) fn clear(image: &mut Image, olds: &[&Old], plate: Option<&Image>) {
    let mut holes: Vec<&Mask> = Vec::new();
    for Old { mask, ground, .. } in olds {
        match (ground, plate) {
            (Ground::Clear(colour) | Ground::Flat(colour), _) => {
                paint(image, mask, |_, _| *colour);
            }
            (Ground::Picture, Some(plate)) => paint(image, mask, |x, y| plate.at(x, y)),
            (Ground::Picture, None) => holes.push(mask),
        }
    }
    // The letters of a piece are not what is behind the one beside it.
    while let Some((mask, others)) = holes.split_first() {
        let around = Around::of(image, mask, others);
        let cells = around.filled();
        paint(image, mask, |x, y| {
            cells[(y - around.top) as usize * around.width + (x - around.left) as usize]
        });
        holes = others.to_vec();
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
    width: usize,
    height: usize,
    cells: Vec<[u8; 4]>,
    /// Which are to be filled, and which else are not known.
    hole: Vec<bool>,
    missing: Vec<bool>,
}

/// Up to this many pixels are filled with the texture around them; a larger
/// hole only gets its colours.
const TEXTURED: usize = 14_000;
/// A patch is this many pixels to every side of its middle.
const PATCH: i64 = 3;

impl Around {
    fn of(image: &Image, mask: &Mask, others: &[&Mask]) -> Self {
        const MARGIN: u32 = 28;
        let left = mask.left.saturating_sub(MARGIN);
        let top = mask.top.saturating_sub(MARGIN);
        let right = (mask.left + mask.width as u32 + MARGIN).min(image.width);
        let bottom = (mask.top + mask.height as u32 + MARGIN).min(image.height);
        let places = (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y)));
        let in_hole = |(x, y)| mask.has(i64::from(x), i64::from(y));
        let in_any = |(x, y)| {
            let mut others = others.iter();
            others.any(|other| other.has(i64::from(x), i64::from(y)))
        };
        Around {
            left,
            top,
            width: (right - left) as usize,
            height: (bottom - top) as usize,
            cells: places.clone().map(|(x, y)| image.at(x, y)).collect(),
            hole: places.clone().map(in_hole).collect(),
            missing: places.map(|at| in_hole(at) || in_any(at)).collect(),
        }
    }

    fn filled(&self) -> Vec<[u8; 4]> {
        let smooth = self.smooth();
        let holes = self.hole.iter().filter(|hole| **hole).count();
        match holes <= TEXTURED {
            true => self.textured(smooth),
            false => smooth,
        }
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
        let lab = |[r, g, b, a]: [u8; 4]| (a >= 128).then(|| Lab::of([r, g, b]));
        let offsets: Vec<i64> = steps.iter().map(|(dx, dy)| dy * width + dx).collect();
        let mut out = smooth;
        let mut labs: Vec<Option<Lab>> = out.iter().map(|cell| lab(*cell)).collect();
        let mut open = self.missing.clone();
        loop {
            // How much is known around each pixel at the edge of the hole.
            let mut edge: Vec<(usize, usize)> = Vec::new();
            for hole in (0..open.len()).filter(|at| open[*at] && self.hole[*at]) {
                let (x, y) = (hole as i64 % width, hole as i64 / width);
                let known = steps.iter().filter(|(dx, dy)| {
                    let (x, y) = (x + dx, y + dy);
                    (0..width).contains(&x) && (0..height).contains(&y) && !open[at(x, y)]
                });
                let known = known.count();
                if known > 0 {
                    edge.push((known, hole));
                }
            }
            edge.sort_unstable_by(|a, b| b.cmp(a));
            let Some(&(most, _)) = edge.first() else {
                break;
            };
            for (known, hole) in edge {
                if known * 10 < most * 9 {
                    break;
                }
                if !open[hole] {
                    continue;
                }
                let (x, y) = (hole as i64 % width, hole as i64 / width);
                let inside: Vec<(i64, bool)> = steps
                    .iter()
                    .zip(&offsets)
                    .filter(|((dx, dy), _)| {
                        (0..width).contains(&(x + dx)) && (0..height).contains(&(y + dy))
                    })
                    .map(|(_, offset)| (*offset, open[(hole as i64 + offset) as usize]))
                    .collect();
                let mut best = (f32::MAX, sources[0]);
                for source in sources.iter().copied().step_by(stride) {
                    let mut far = 0.0;
                    for (offset, open) in &inside {
                        let here = labs[(hole as i64 + offset) as usize];
                        let there = labs[(source as i64 + offset) as usize];
                        let apart = match (here, there) {
                            (Some(here), Some(there)) => here.distance(there),
                            (None, None) => 0.0,
                            // At the end of a picture its colours matter more.
                            _ => 0.15,
                        };
                        far += apart * apart * if *open { 0.12 } else { 1.0 };
                        if far >= best.0 {
                            break;
                        }
                    }
                    if far < best.0 {
                        best = (far, source);
                    }
                }
                for (offset, _) in inside.into_iter().filter(|(_, open)| *open) {
                    let to = (hole as i64 + offset) as usize;
                    let from = (best.1 as i64 + offset) as usize;
                    out[to] = self.cells[from];
                    labs[to] = labs[from];
                    open[to] = false;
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
