//! What letters stand on. Who reads a picture may take a label or a ribbon for
//! a part of the letters: tell its colour as that of a line around them, or
//! where all of it is. The pixels know better.

use std::collections::HashMap;

use crate::colour::{Lab, Shades, main_colour};
use crate::find::{enough, line_height};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::near::Near;
use crate::settle::{Ends, bound, nearest, rows};
use crate::view::View;
use crate::{Colour, Image, Piece};

/// What letters stand on, by its colours: a ribbon, or a board of a button.
#[derive(Clone)]
pub(crate) struct Base {
    shades: Shades,
    /// The one most of it has.
    main: Lab,
}

impl Base {
    pub fn has(&self, colour: Lab) -> bool {
        self.shades.have(colour)
    }

    /// What has the letters' colour, but is above or below all of them that are
    /// on it and only beside it: its rim, or a corner that is folded over.
    pub fn rim(&self, near: &Near, frame: &Frame, letters: &Mask) -> Mask {
        let parts = rings(letters).into_iter().map(|(part, around)| {
            let is = |at: &&usize| near.solid(**at) && self.has(near.labs[**at]);
            let is_on = around.iter().filter(is).count() * 10 >= around.len() * 7;
            (near.ends(&part, frame), part, is_on)
        });
        let (on, beside): (Vec<_>, Vec<_>) = parts.partition(|(.., is_on)| *is_on);
        let top = on.iter().map(|(ends, ..)| ends[1]).fold(f32::MAX, f32::min);
        let bottom = on.iter().map(|(ends, ..)| ends[3]).fold(f32::MIN, f32::max);
        let mut rim = vec![false; letters.on.len()];
        for ([_, t, _, b], part, _) in beside {
            if b.min(bottom) - t.max(top) < (b - t) * 0.5 {
                part.iter().for_each(|at| rim[*at] = true);
            }
        }
        letters.with(rim)
    }

    /// Whether it is about the one most of it has, in any light.
    pub fn is_mostly(&self, colour: Lab) -> bool {
        colour.distance(self.main) < 0.12 || colour.is_shade_of(self.main)
    }
}

/// Each of `pieces` as far as it is letters, and what those stand on.
pub(crate) fn all_off(image: &Image, pieces: &[Piece]) -> Vec<(Piece, Option<Base>)> {
    let mut left = enough(image);
    let one = |piece: &Piece| {
        let frame = Frame::of(piece, image.width, image.height);
        match left.checked_sub(frame.area(line_height(piece, &frame), image) * 2) {
            Some(rest) => {
                left = rest;
                off(image, piece)
            }
            None => (piece.clone(), None),
        }
    };
    pieces.iter().map(one).collect()
}

/// `piece` in a box round its letters alone, and with no line or shadow but
/// what is their own.
fn off(image: &Image, piece: &Piece) -> (Piece, Option<Base>) {
    let mut piece = piece.clone();
    let Some(mut seen) = Seen::of(image, &piece) else {
        return (piece, None);
    };
    let framed = seen.in_a_frame(&piece);
    if let Some(ends) = framed {
        let frame = Frame::of(&piece, image.width, image.height);
        let mut inner = piece.clone();
        bound(&mut inner, &frame, ends.map(|end| end * seen.by), image);
        if let Some(closer) = Seen::of(image, &inner) {
            (piece, seen) = (inner, closer);
        }
    }
    if let Some(right) = seen.the_other_way_round(image, &piece) {
        (piece, seen) = right;
    }
    if seen.is_turned_back(&piece) {
        piece.angle = -piece.angle;
        match Seen::of(image, &piece) {
            Some(turned) => seen = turned,
            None => return (piece, None),
        }
    }
    [piece.outline, piece.depth] = seen.own_sides(&piece);
    // The letters in a frame are known already.
    if framed.is_none()
        && let Some((ends, label)) = seen.on_a_label(&piece)
    {
        let mut close = piece.clone();
        let mut to = |frame: &Frame, ends: Ends| {
            bound(&mut close, frame, ends.map(|end| end * seen.by), image);
            Seen::of(image, &close)
        };
        let Some(closer) = to(&Frame::of(&piece, image.width, image.height), ends) else {
            return (piece, None);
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
    // What is a line or a shadow of theirs is not what they stand on.
    let sides = [piece.outline, piece.depth].into_iter().flatten();
    let sides: Vec<Lab> = sides.filter_map(|side| seen.real(side)).collect();
    let base = seen.label(&piece).map(|label| label.base);
    let base = base.filter(|base| !sides.iter().any(|side| base.has(*side)));
    (piece, base)
}

/// The parts of some letters, and what is around each past the half pixels at
/// its edge.
fn rings(letters: &Mask) -> Vec<(Vec<usize>, Vec<usize>)> {
    let mut parts: Vec<Vec<usize>> = Vec::new();
    letters.each(|part| parts.push(part.to_vec()));
    let mut around: Vec<Vec<usize>> = vec![Vec::new(); parts.len()];
    letters.spread(&parts, 3, |part, step, at| {
        if step > 1 {
            around[part].push(at);
        }
    });
    parts.into_iter().zip(around).collect()
}

/// Give all of `some` that is joined to `at` the number `of`. Not from corner to
/// corner: there the steps of a round frame meet.
fn fill(some: &Mask, at: usize, field: &mut [usize], of: usize) {
    field[at] = of;
    let mut open = vec![at];
    while let Some(at) = open.pop() {
        let (x, y) = some.place(at);
        let (x, y) = (i64::from(x), i64::from(y));
        let beside = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)];
        for at in beside.iter().filter_map(|(x, y)| some.index(*x, *y)) {
            if some.on[at] && field[at] == 0 {
                field[at] = of;
                open.push(at);
            }
        }
    }
}

/// How many letters somebody read.
pub(crate) fn count(piece: &Piece) -> usize {
    piece.text.chars().filter(|c| !c.is_whitespace()).count()
}

/// Letters on what they stand on.
struct Label {
    base: Base,
    /// Whether all of it is in the box.
    is_in_box: bool,
    /// The pixels of what is on it, its ends, and how high the highest is.
    letters: Vec<usize>,
    ends: Vec<Ends>,
    tallest: f32,
    /// The ends of what else has their colour, and how much of what is
    /// around that is the label.
    rim: Vec<(Ends, f32)>,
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
    /// goes on behind them or is what they stand on in another light.
    fn own_sides(&self, piece: &Piece) -> [Option<Colour>; 2] {
        let sides = [piece.outline, piece.depth];
        if sides == [None, None] {
            return sides;
        }
        let line = self.line_around().map(|line| Lab::of(line.0));
        let main = self.label(piece).map(|label| label.base.main);
        sides.map(|side| {
            side.filter(|read| {
                let side = self.real(*read).unwrap_or(Lab::of(read.0));
                let is_shade = |main| side.is_shade_of(main) || Lab::of(read.0).is_shade_of(main);
                line.is_some_and(|line| line.distance(side) < 0.1)
                    || !main.is_some_and(is_shade) && !self.goes_on(*read)
            })
        })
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

    /// What the letters stand on, if they are as many as the text has.
    fn label(&self, piece: &Piece) -> Option<Label> {
        let (near, letters) = (&self.near, &self.letters);
        let high = |ends: &Ends| ends[3] - ends[1];
        // A letter has the label all around it, and the rim of the label has it
        // to one side.
        let (parts, around): (Vec<_>, Vec<_>) = rings(letters).into_iter().unzip();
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
        let (mut on, mut rim) = (Vec::new(), Vec::new());
        for at in some.iter().copied() {
            match share(at) {
                share if share >= 0.7 => on.push(at),
                share => rim.push((ends[at], share)),
            }
        }
        if on.len() * 3 < count(piece) * 2 {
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
        let ends: Vec<Ends> = on.iter().map(|at| whole[*at]).collect();
        Some(Label {
            tallest: ends.iter().map(high).fold(0.0, f32::max),
            letters: on.iter().flat_map(|at| &parts[*at]).copied().collect(),
            base: Base {
                main: Lab::of(main_colour(middle.iter().map(|at| near.rgb(*at)))?.0),
                shades: label,
            },
            is_in_box,
            ends,
            rim,
        })
    }

    /// The ends of the letters, if a line around what is behind them keeps that
    /// apart from the rest and the box holds it as well: it is a frame, and no
    /// lettering.
    fn in_a_frame(&self, piece: &Piece) -> Option<Ends> {
        let near = &self.near;
        let parts = rings(&self.letters);
        let around = parts.iter().flat_map(|(_, around)| around).copied();
        let around = around.filter(|at| near.solid(*at));
        let behind = Lab::of(main_colour(around.clone().map(|at| near.rgb(at)))?.0);
        let ground = near.those(|at| near.solid(at) && near.labs[at].distance(behind) < 0.03);
        // The one field of it that most of the letters are on.
        let mut field = vec![0; ground.on.len()];
        let mut on = vec![0];
        for at in around {
            if ground.on[at] && field[at] == 0 {
                on.push(0);
                fill(&ground, at, &mut field, on.len() - 1);
            }
            on[field[at]] += usize::from(field[at] > 0);
        }
        let (most, _) = on.iter().enumerate().max_by_key(|(_, count)| **count)?;
        let held: Vec<usize> = ground.indices().filter(|at| field[*at] == most).collect();
        let is_rim = |at: &usize| {
            let (x, y) = (at % ground.width, at / ground.width);
            x == 0 || y == 0 || x + 1 == ground.width || y + 1 == ground.height
        };
        if most == 0 || held.iter().any(is_rim) {
            return None;
        }
        let ends = near.ends(&held, &self.frame);
        let [left, top, right, bottom] = ends;
        let (w, h) = (self.frame.width / 2.0, self.frame.height / 2.0);
        let is_inner = [
            left > 1.0 - w,
            top > 1.0 - h,
            right < w - 1.0,
            bottom < h - 1.0,
        ];
        let is_on = |part: &[usize]| {
            let [l, t, r, b] = near.ends(part, &self.frame);
            l > left && t > top && r < right && b < bottom
        };
        let on: Vec<usize> = parts
            .iter()
            .filter(|(part, _)| is_on(part))
            .flat_map(|(part, _)| part)
            .copied()
            .collect();
        let letters = parts.iter().filter(|(part, _)| is_on(part)).count();
        // A line around letters on nothing is no frame, but one of their own.
        let around = (0..near.labs.len()).filter(|at| {
            let [l, t, r, b] = near.ends(&[*at], &self.frame);
            let is_near = r > left - 2.0 && b > top - 2.0 && l < right + 2.0 && t < bottom + 2.0;
            is_near && !(l > left - 0.5 && t > top - 0.5 && r < right + 0.5 && b < bottom + 0.5)
        });
        let is_closed =
            around.clone().filter(|at| near.solid(*at)).count() * 10 > around.count() * 9;
        let is_frame = is_closed && is_inner.iter().filter(|is_inner| **is_inner).count() >= 3;
        // There is nothing in a frame but the letters and what is behind them.
        let written = self.letters.grown(2, |_| true);
        let is_in = |at: &usize| is_on(std::slice::from_ref(at));
        let within = (0..near.labs.len()).filter(is_in);
        let odd = within
            .clone()
            .filter(|at| !ground.on[*at] && !written.on[*at]);
        (is_frame && letters * 3 >= count(piece) * 2 && odd.count() * 20 < within.count())
            .then(|| near.ends(&on, &self.frame))
    }

    /// The ends of the letters, if they stand on something that the box holds
    /// with them: all of it, and then in which colours, or only its rim that
    /// has theirs.
    fn on_a_label(&self, piece: &Piece) -> Option<(Ends, Option<Shades>)> {
        let Label {
            base,
            is_in_box,
            ends,
            tallest,
            rim,
            ..
        } = self.label(piece)?;
        let Frame { width, height, .. } = self.frame;
        let all = [-width / 2.0, -height / 2.0, width / 2.0, height / 2.0];
        let (rows, lines) = (rows(ends, tallest), piece.text.lines().count().max(1));
        if rows.len() < lines {
            return None;
        }
        let new = nearest(rows, lines, all);
        let [left, top, right, bottom] = new;
        // The rim of a label is higher than the letters on it, or above or
        // below them. What is neither may be a letter that touches it.
        let is_rim = |[_, t, _, b]: &Ends| {
            b - t > tallest * 1.3 || b.min(bottom) - t.max(top) < (b - t) * 0.5
        };
        // One that is on the label for the most part may be a letter as well.
        let is_letter = |(ends, share): &(Ends, f32)| *share >= 0.55 && !is_rim(ends);
        let most = match () {
            () if rim.iter().any(is_letter) => return None,
            () if !rim.is_empty() && rim.iter().all(|(ends, _)| is_rim(ends)) => 0.75,
            () if is_in_box => 0.5,
            () => return None,
        };
        let is_small = right - left >= width * 0.45
            && (right - left) * (bottom - top) <= width * height * most;
        is_small.then_some((new, is_in_box.then_some(base.shades)))
    }

    /// The piece with the colour its letters have, when somebody told that of
    /// what they stand on: that goes on from one end of the box to the other,
    /// and something in it looks like as many letters as the text has.
    fn the_other_way_round(&self, image: &Image, piece: &Piece) -> Option<(Piece, Self)> {
        let near = &self.near;
        let mut widest = 0.0_f32;
        self.letters.each(|part| {
            let [left, _, right, _] = near.ends(part, &self.frame);
            widest = widest.max(right - left);
        });
        if count(piece) < 3 || widest < self.frame.width * 0.8 {
            return None;
        }
        // Rather one that is nowhere around the box.
        let usual = near.usual(|at| near.beyond[at] > 0.0);
        let other = |strange: bool| {
            let some = (0..near.labs.len()).filter(|at| {
                let is_in = near.beyond[*at] <= 0.0 && near.solid(*at);
                let is_new = !strange || !usual.have(near.labs[*at]);
                is_in && is_new && near.labs[*at].distance(self.letter) > 0.2
            });
            main_colour(some.map(|at| near.rgb(at))).map(|(colour, _)| Colour(colour))
        };
        let ways = [piece.outline, piece.depth, other(true), other(false)];
        let mut ways = ways.into_iter().flatten();
        ways.find_map(|color| {
            let sides = [piece.outline, piece.depth].map(|side| side.filter(|side| *side != color));
            let right = Piece {
                color,
                outline: sides[0],
                depth: sides[1],
                ..piece.clone()
            };
            let seen = Self::of(image, &right)?;
            let label = seen.label(&right)?;
            // What is within fat letters is narrow and far apart.
            let wide: f32 = label.ends.iter().map(|ends| ends[2] - ends[0]).sum();
            let left = label
                .ends
                .iter()
                .map(|ends| ends[0])
                .fold(f32::MAX, f32::min);
            let end = label
                .ends
                .iter()
                .map(|ends| ends[2])
                .fold(f32::MIN, f32::max);
            let is_text = wide >= (end - left) * 0.5;
            (is_text && label.base.has(self.letter)).then_some((right, seen))
        })
    }

    /// Whether the letters stand in rows when the box is turned the other way
    /// and not as somebody told it.
    fn is_turned_back(&self, piece: &Piece) -> bool {
        if self.frame.angle.abs() < 3.0 {
            return false;
        }
        let Some(label) = self.label(piece) else {
            return false;
        };
        let rows = |way: f32| {
            let mut rows = HashMap::<i32, usize>::new();
            for at in &label.letters {
                let (x, y) = self.near.place(*at);
                let (sin, cos) = (self.frame.angle * way).to_radians().sin_cos();
                *rows
                    .entry((y as f32 * cos - x as f32 * sin) as i32)
                    .or_default() += 1;
            }
            rows.values().map(|count| count * count).sum::<usize>() as f32
        };
        rows(-1.0) > rows(1.0) * 1.25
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
