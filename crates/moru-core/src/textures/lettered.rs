//! Whether a picture may have words in it. Asked of every screen and page of
//! a modpack, thousands of them, so that a model only looks at those with
//! something like a line of letters.

use std::collections::HashSet;

use super::Rgba;

/// How far a pixel is from the ones around it to be part of a letter.
const CONTRAST: i32 = 22;
/// Half the side of what counts as around it.
const AROUND: usize = 10;
/// The heights of a letter; larger ones are found in a smaller picture.
const HEIGHTS: std::ops::RangeInclusive<usize> = 5..=48;
/// Letters in a line, and how many of them have to differ.
const LETTERS: usize = 4;
const DIFFERENT: usize = 3;
const LARGEST: usize = 2048;

/// Whether `image` has something like a line of letters in it. It takes a
/// row of small drawings for one too.
pub fn lettered(image: &Rgba) -> bool {
    // Letters on nothing are seen before white or before black.
    let clear = image.pixels.iter().any(|pixel| pixel[3] < 128);
    has_line(Grey::of(image, 255)) || clear && has_line(Grey::of(image, 0))
}

fn has_line(mut grey: Grey) -> bool {
    while grey.width.max(grey.height) > LARGEST {
        grey = grey.halved();
    }
    loop {
        if grey.has_line() {
            return true;
        }
        if grey.width.min(grey.height) < 2 * HEIGHTS.end() {
            return false;
        }
        grey = grey.halved();
    }
}

struct Grey {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

/// A connected part that could be a letter.
#[derive(Clone, Copy)]
struct Letter {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
    shape: u64,
    solid: bool,
}

impl Letter {
    fn height(&self) -> usize {
        self.bottom - self.top
    }

    /// Whether `next` can stand right of it in a line.
    fn before(&self, next: &Letter) -> bool {
        let (high, low) = (
            self.height().max(next.height()),
            self.height().min(next.height()),
        );
        let off = self.bottom.abs_diff(next.bottom);
        next.left + 1 >= self.right
            && next.left - self.right.min(next.left) <= (high * 4 / 5).max(3)
            && low * 2 >= high
            && off * 3 <= high
    }
}

impl Grey {
    /// `image` before a wall that is `behind` bright.
    fn of(image: &Rgba, behind: u8) -> Self {
        let bright = |[r, g, b, a]: [u8; 4]| match a {
            0..128 => behind,
            _ => ((u32::from(r) * 77 + u32::from(g) * 150 + u32::from(b) * 29) >> 8) as u8,
        };
        Grey {
            width: image.width as usize,
            height: image.height as usize,
            pixels: image.pixels.iter().map(|pixel| bright(*pixel)).collect(),
        }
    }

    fn halved(&self) -> Self {
        let (width, height) = (self.width / 2, self.height / 2);
        let at = |x: usize, y: usize| u32::from(self.pixels[y * self.width + x]);
        let places = (0..height).flat_map(|y| (0..width).map(move |x| (2 * x, 2 * y)));
        let mean = |(x, y)| (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1) + 2) / 4;
        Grey {
            width,
            height,
            pixels: places.map(|place| mean(place) as u8).collect(),
        }
    }

    fn has_line(&self) -> bool {
        // Which pixels are lighter than what is around them, and which darker.
        let unlike = self.unlike();
        [1, -1]
            .into_iter()
            .any(|side| line(&self.letters(&unlike, side)))
    }

    fn unlike(&self) -> Vec<i8> {
        let (width, height) = (self.width, self.height);
        let mut sums = vec![0u32; (width + 1) * (height + 1)];
        for y in 0..height {
            let mut row = 0;
            for x in 0..width {
                row += u32::from(self.pixels[y * width + x]);
                sums[(y + 1) * (width + 1) + x + 1] = sums[y * (width + 1) + x + 1] + row;
            }
        }
        let mut unlike = Vec::with_capacity(width * height);
        for y in 0..height {
            let (top, bottom) = (y.saturating_sub(AROUND), (y + AROUND + 1).min(height));
            for x in 0..width {
                let (left, right) = (x.saturating_sub(AROUND), (x + AROUND + 1).min(width));
                let at = |x: usize, y: usize| sums[y * (width + 1) + x];
                let sum = at(right, bottom) + at(left, top) - at(left, bottom) - at(right, top);
                let mean = (sum as usize / ((right - left) * (bottom - top))) as i32;
                let off = i32::from(self.pixels[y * width + x]) - mean;
                unlike.push(match off {
                    CONTRAST.. => 1,
                    off if off <= -CONTRAST => -1,
                    _ => 0,
                });
            }
        }
        unlike
    }

    fn letters(&self, unlike: &[i8], side: i8) -> Vec<Letter> {
        let mut seen = vec![false; unlike.len()];
        let mut part: Vec<usize> = Vec::new();
        let mut letters = Vec::new();
        for start in 0..unlike.len() {
            if unlike[start] != side || seen[start] {
                continue;
            }
            part.clear();
            part.push(start);
            seen[start] = true;
            let mut next = 0;
            while let Some(&at) = part.get(next) {
                next += 1;
                let (x, y) = (at % self.width, at / self.width);
                for ny in y.saturating_sub(1)..=(y + 1).min(self.height - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(self.width - 1) {
                        let near = ny * self.width + nx;
                        if unlike[near] == side && !seen[near] {
                            seen[near] = true;
                            part.push(near);
                        }
                    }
                }
            }
            letters.extend(self.letter(&part));
        }
        letters
    }

    fn letter(&self, part: &[usize]) -> Option<Letter> {
        if part.len() < *HEIGHTS.start() {
            return None;
        }
        let across = || part.iter().map(|at| at % self.width);
        let down = || part.iter().map(|at| at / self.width);
        let (left, right) = (across().min()?, across().max()? + 1);
        let (top, bottom) = (down().min()?, down().max()? + 1);
        let (width, height) = (right - left, bottom - top);
        if !HEIGHTS.contains(&height) || width > 2 * height || part.len() * 8 < width * height {
            return None;
        }
        // Its shape in eight by eight fields.
        let mut fields = [0usize; 64];
        for at in part {
            let (x, y) = (at % self.width - left, at / self.width - top);
            fields[y * 8 / height * 8 + x * 8 / width] += 1;
        }
        let full = (width * height).div_ceil(64);
        let shape = (0..64).filter(|field| fields[*field] * 2 >= full);
        Some(Letter {
            left,
            top,
            right,
            bottom,
            shape: shape.fold(0, |shape, field| shape | 1 << field),
            solid: part.len() * 10 > width * height * 9,
        })
    }
}

/// Whether some of `letters` stand side by side as a word does.
fn line(letters: &[Letter]) -> bool {
    let mut letters: Vec<Letter> = letters.to_vec();
    letters.sort_by_key(|letter| (letter.left, letter.top));
    let mut used = vec![false; letters.len()];
    (0..letters.len()).any(|start| {
        if used[start] {
            return false;
        }
        let mut word = vec![letters[start]];
        let mut last = start;
        for next in start + 1..letters.len() {
            let (from, to) = (&letters[last], &letters[next]);
            if to.left > from.right + from.height().max(3) * 2 {
                break;
            }
            if from.before(to) {
                used[next] = true;
                word.push(*to);
                last = next;
            }
        }
        let shapes: HashSet<u64> = word.iter().map(|letter| letter.shape).collect();
        let drawn = word.iter().filter(|letter| !letter.solid).count();
        word.len() >= LETTERS && shapes.len() >= DIFFERENT && drawn * 2 >= word.len()
    })
}
