//! Sets of pixels in a part of a picture.

use crate::frame::Frame;

#[derive(Clone, Debug)]
pub(crate) struct Mask {
    /// Where its first pixel is in the picture.
    pub left: u32,
    pub top: u32,
    pub width: usize,
    pub height: usize,
    pub on: Vec<bool>,
}

impl Mask {
    /// The pixels between `bounds` that `on` says yes to.
    pub fn of([left, top, right, bottom]: [u32; 4], mut on: impl FnMut(u32, u32) -> bool) -> Self {
        let (right, bottom) = (right.max(left), bottom.max(top));
        let pixels = (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y)));
        Mask {
            left,
            top,
            width: (right - left) as usize,
            height: (bottom - top) as usize,
            on: pixels.map(|(x, y)| on(x, y)).collect(),
        }
    }

    /// Another set of the same part.
    pub fn with(&self, on: Vec<bool>) -> Self {
        Mask { on, ..*self }
    }

    pub fn count(&self) -> usize {
        self.on.iter().filter(|on| **on).count()
    }

    /// Where the pixel at an index is in the picture.
    pub fn place(&self, at: usize) -> (u32, u32) {
        let (x, y) = (at % self.width, at / self.width);
        (self.left + x as u32, self.top + y as u32)
    }

    /// Its pixels, by their index.
    pub fn indices(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        (0..self.on.len()).filter(|at| self.on[*at])
    }

    /// Its pixels, by their place in the picture.
    pub fn pixels(&self) -> impl Iterator<Item = (u32, u32)> + Clone + '_ {
        self.indices().map(|at| self.place(at))
    }

    /// Put in the pixels that are in a box.
    pub fn add(&mut self, frame: &Frame) {
        let (right, bottom) = (self.left + self.width as u32, self.top + self.height as u32);
        let [left, top, right, bottom] = frame.bounds(0.0, right, bottom);
        for y in top.max(self.top)..bottom {
            for x in left.max(self.left)..right {
                if frame.beyond(x, y) <= 0.0 {
                    let (x, y) = ((x - self.left) as usize, (y - self.top) as usize);
                    self.on[y * self.width + x] = true;
                }
            }
        }
    }

    /// The index of a place in the picture, if it is in this part.
    pub fn index(&self, x: i64, y: i64) -> Option<usize> {
        let (x, y) = (x - i64::from(self.left), y - i64::from(self.top));
        let within = (0..self.width as i64).contains(&x) && (0..self.height as i64).contains(&y);
        within.then(|| y as usize * self.width + x as usize)
    }

    /// Whether two parts of a picture are less than `reach` apart.
    pub fn is_near(&self, other: &Mask, reach: u32) -> bool {
        let near = |low: u32, size: usize, other: u32, its: usize| {
            low < other + its as u32 + reach && other < low + size as u32 + reach
        };
        near(self.left, self.width, other.left, other.width)
            && near(self.top, self.height, other.top, other.height)
    }

    pub fn has(&self, x: i64, y: i64) -> bool {
        self.index(x, y).is_some_and(|at| self.on[at])
    }

    /// Whether every pixel of another set is in this one.
    pub fn covers(&self, other: &Mask) -> bool {
        let has = |(x, y): (u32, u32)| self.has(x.into(), y.into());
        self.is_near(other, 0) && other.pixels().all(has)
    }

    /// Tell the pixels up to `steps` around some of its `parts`, each once:
    /// the part it is closest to, how many steps away, and its index.
    pub fn spread(
        &self,
        parts: &[Vec<usize>],
        steps: usize,
        mut tell: impl FnMut(usize, usize, usize),
    ) {
        let mut seen = self.on.clone();
        let ones = |(part, all): (usize, &Vec<usize>)| -> Vec<(usize, usize)> {
            all.iter().map(|at| (part, *at)).collect()
        };
        let mut edge: Vec<(usize, usize)> = parts.iter().enumerate().flat_map(ones).collect();
        for step in 1..=steps {
            let mut next = Vec::new();
            for (part, at) in edge {
                for near in self.around(at) {
                    if !seen[near] {
                        seen[near] = true;
                        next.push((part, near));
                        tell(part, step, near);
                    }
                }
            }
            edge = next;
        }
    }

    fn around(&self, at: usize) -> impl Iterator<Item = usize> + use<> {
        let (width, height) = (self.width as i64, self.height as i64);
        let (x, y) = (at as i64 % width, at as i64 / width);
        (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
            .filter(|step| *step != (0, 0))
            .map(move |(dx, dy)| (x + dx, y + dy))
            .filter(move |(x, y)| (0..width).contains(x) && (0..height).contains(y))
            .map(move |(x, y)| (y * width + x) as usize)
    }

    /// With the pixels up to `steps` around it that `may` says yes to, by
    /// their index.
    pub fn grown(&self, steps: usize, may: impl Fn(usize) -> bool) -> Self {
        self.grown_from(steps, |_, at| may(at))
    }

    /// The same where it also matters which pixel one is reached from.
    pub fn grown_from(&self, steps: usize, may: impl Fn(usize, usize) -> bool) -> Self {
        let mut on = self.on.clone();
        let mut edge: Vec<usize> = (0..on.len()).filter(|at| on[*at]).collect();
        for _ in 0..steps {
            let mut next = Vec::new();
            for at in edge {
                for near in self.around(at) {
                    if !on[near] && may(at, near) {
                        on[near] = true;
                        next.push(near);
                    }
                }
            }
            edge = next;
        }
        self.with(on)
    }

    /// Without the pixels at its rim.
    pub fn worn(&self) -> Self {
        let inner = |at: usize| {
            let (x, y) = (at % self.width, at / self.width);
            (1..self.width - 1).contains(&x)
                && (1..self.height - 1).contains(&y)
                && self.on[at - 1]
                && self.on[at + 1]
                && self.on[at - self.width]
                && self.on[at + self.width]
        };
        let on = self.on.iter().enumerate();
        self.with(on.map(|(at, on)| *on && inner(at)).collect())
    }

    /// Only the connected parts `keep` says yes to; it gets the indices of
    /// a part's pixels.
    pub fn parts(&self, keep: impl Fn(&[usize]) -> bool) -> Self {
        let mut on = vec![false; self.on.len()];
        self.each(|part| {
            if keep(part) {
                part.iter().for_each(|at| on[*at] = true);
            }
        });
        self.with(on)
    }

    /// Tell every connected part, by the indices of its pixels.
    pub fn each(&self, mut tell: impl FnMut(&[usize])) {
        let mut seen = vec![false; self.on.len()];
        let mut part = Vec::new();
        for start in 0..self.on.len() {
            if !self.on[start] || seen[start] {
                continue;
            }
            part.clear();
            part.push(start);
            seen[start] = true;
            let mut next = 0;
            while let Some(&at) = part.get(next) {
                next += 1;
                for near in self.around(at) {
                    if self.on[near] && !seen[near] {
                        seen[near] = true;
                        part.push(near);
                    }
                }
            }
            tell(&part);
        }
    }

    /// How wide the lines are it is made of: a long line of any width has
    /// two pixels of rim for each of its length.
    pub fn stroke(&self) -> f32 {
        self.stroke_of(self.indices())
    }

    /// The same for one of its connected parts.
    pub fn stroke_of(&self, part: impl Iterator<Item = usize>) -> f32 {
        let (mut area, mut rim) = (0usize, 0usize);
        for (x, y) in part.map(|at| self.place(at)) {
            let (x, y) = (i64::from(x), i64::from(y));
            area += 1;
            rim += [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
                .into_iter()
                .filter(|(x, y)| !self.has(*x, *y))
                .count();
        }
        2.0 * area as f32 / rim.max(1) as f32
    }

    /// Whether it is made of squares one can see, and not only of the pixels
    /// that every line has: its edges go straight on for a good part of a
    /// stroke before they turn. Where strokes are thin, nobody can tell.
    pub fn is_of_squares(&self) -> bool {
        let stroke = self.stroke();
        if stroke < 2.5 {
            return true;
        }
        let rows = (1..self.height).map(|y| (y * self.width, 1, self.width, self.width));
        let columns = (1..self.width).map(|x| (x, self.width, self.height, 1));
        let (mut short, mut all) = (0, 0);
        for (start, step, count, back) in rows.chain(columns) {
            // On which side of the edge the letter is, if there is one.
            let side = |at: usize| {
                let (here, there) = (self.on[at], self.on[at - back]);
                (here != there).then_some(here)
            };
            let sides: Vec<_> = (0..count).map(|at| side(start + at * step)).collect();
            for edge in sides
                .chunk_by(|a, b| a == b)
                .filter(|edge| edge[0].is_some())
            {
                all += 1;
                short += usize::from(edge.len() as f32 * 3.0 < stroke);
            }
        }
        short * 4 <= all
    }

    /// How wide the narrow gaps in its rows and columns are: of so many, one is
    /// no wider.
    pub fn gaps(&self, of: usize) -> f32 {
        let rows = (0..self.height).map(|y| (y * self.width, 1, self.width));
        let columns = (0..self.width).map(|x| (x, self.width, self.height));
        let mut gaps = Vec::new();
        for (start, step, count) in rows.chain(columns) {
            let mut last = None;
            for at in (0..count).filter(|at| self.on[start + at * step]) {
                gaps.extend(last.map(|last| at - last - 1).filter(|gap| *gap > 0));
                last = Some(at);
            }
        }
        let narrow = gaps.len() / of;
        match gaps.is_empty() {
            true => f32::MAX,
            false => *gaps.select_nth_unstable(narrow).1 as f32,
        }
    }

    /// With all it passes on its way to the right and down.
    pub fn swept(&self, (dx, dy): (f32, f32)) -> Self {
        let steps = dx.abs().max(dy.abs()).round() as usize;
        let mut on = self.on.clone();
        for step in 1..=steps {
            let share = step as f32 / steps as f32;
            let (dx, dy) = ((dx * share).round() as i64, (dy * share).round() as i64);
            for at in (0..self.on.len()).filter(|at| self.on[*at]) {
                let (x, y) = ((at % self.width) as i64 + dx, (at / self.width) as i64 + dy);
                if (0..self.width as i64).contains(&x) && (0..self.height as i64).contains(&y) {
                    on[y as usize * self.width + x as usize] = true;
                }
            }
        }
        self.with(on)
    }

    pub fn and(&self, other: &[bool]) -> Self {
        self.with(self.on.iter().zip(other).map(|(a, b)| *a && *b).collect())
    }

    pub fn less(&self, other: &Mask) -> Self {
        let both = self.on.iter().zip(&other.on);
        self.with(both.map(|(a, b)| *a && !*b).collect())
    }

    pub fn or(&self, other: &Mask) -> Self {
        self.with(
            self.on
                .iter()
                .zip(&other.on)
                .map(|(a, b)| *a || *b)
                .collect(),
        )
    }
}
