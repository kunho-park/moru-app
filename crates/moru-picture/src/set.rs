//! New letters in the place and the look of the old ones.

use crate::draw::{Fit, draw};
use crate::find::{Old, find, line_height};
use crate::fonts::{Fonts, Line, Shaped, Style, is_unseen};
use crate::frame::Frame;
use crate::near::Ground;
use crate::{Align, Canvas, Face, Image, Outcome, Piece, Reading, Weight, fill};

/// Below this many pixels a letter is hard to read where pixels show.
const SMALL: f32 = 9.0;

/// A piece that will be set.
struct Ready {
    at: usize,
    words: Vec<Words>,
    old: Old,
    space: Space,
    fit: Fit,
}

pub(crate) fn redraw(
    canvas: &Canvas<'_>,
    reading: &Reading,
    texts: &[Option<&str>],
    fonts: &mut Fonts,
) -> (Image, Vec<Outcome>) {
    let image = canvas.image;
    let pieces = &reading.pieces;
    let mut outcomes = vec![Outcome::Kept; pieces.len()];
    let mut boxes = Boxes::of(image, pieces);
    // What lies beside a piece goes with it or stays, so it has to be known
    // first which pieces can be set at all.
    let mut words: Vec<Vec<Words>> = Vec::with_capacity(pieces.len());
    for (at, piece) in pieces.iter().enumerate() {
        let text = texts.get(at).copied().flatten().map(seen);
        let text = text.filter(|text| is_seen(text) && *text != seen(&piece.text));
        let squares = canvas.coarse && boxes.frames[at].is_level();
        let ways = text.map(|text| Words::of(&text, piece, squares, fonts));
        boxes.goes[at] = ways.as_ref().is_some_and(|ways| !ways.is_empty());
        outcomes[at] = match (&ways, boxes.goes[at]) {
            (None, _) => Outcome::Kept,
            (Some(_), false) => Outcome::NoFont,
            // Until it is found.
            (Some(_), true) => Outcome::NotFound,
        };
        words.push(ways.unwrap_or_default());
    }
    let mut ready: Vec<Ready> = Vec::new();
    for (at, old) in olds(image, pieces, &boxes) {
        let space = Space::of(image, &boxes, at, &old, &pieces[at]);
        let mut words = std::mem::take(&mut words[at]);
        let most = f32::MAX;
        match fit(&mut words, &pieces[at], &space, canvas.coarse, fonts, most) {
            Some(fit) => ready.push(Ready {
                at,
                words,
                old,
                space,
                fit,
            }),
            None => outcomes[at] = Outcome::NoFont,
        }
    }
    for (most, one) in sizes(pieces, &ready).into_iter().zip(&mut ready) {
        let Ready {
            words,
            space,
            fit: own,
            ..
        } = one;
        if own.em > most * 1.01
            && let Some(smaller) = fit(words, &pieces[one.at], space, canvas.coarse, fonts, most)
        {
            *own = smaller;
        }
    }
    level(pieces, &mut ready);
    // All of the old goes before any of the new comes, which may reach into
    // the next piece's place.
    let mut out = image.clone();
    let olds: Vec<&Old> = ready.iter().map(|ready| &ready.old).collect();
    fill::clear(&mut out, &olds, canvas.plate);
    let (all, seen) = ([0, 0, image.width, image.height], image.seen());
    for Ready { at, old, fit, .. } in &ready {
        let open = matches!(old.ground, Ground::Clear(_));
        let clear = open && canvas.nearest.is_some();
        // What stands on a picture ends with it.
        let edge = if open { all } else { seen };
        draw(&mut out, fit, old, &boxes.frames[*at], edge, clear);
        outcomes[*at] = Outcome::Set {
            height: fit.em,
            tight: fit.em < if canvas.coarse { SMALL } else { 7.0 },
        };
    }
    if let Some(nearest) = canvas.nearest {
        for (new, old) in out.pixels.iter_mut().zip(&image.pixels) {
            if new != old {
                let [r, g, b, a] = *new;
                *new = match a >= 128 {
                    true => {
                        let [r, g, b] = nearest([r, g, b]);
                        [r, g, b, 255]
                    }
                    false => [0; 4],
                };
            }
        }
    }
    (out, outcomes)
}

/// Where every piece is, and whether its letters go.
pub(crate) struct Boxes {
    frames: Vec<Frame>,
    pub goes: Vec<bool>,
}

impl Boxes {
    /// All of them, and none goes yet.
    pub fn of(image: &Image, pieces: &[Piece]) -> Self {
        let frame = |piece| Frame::of(piece, image.width, image.height);
        Boxes {
            frames: pieces.iter().map(frame).collect(),
            goes: vec![false; pieces.len()],
        }
    }

    /// The others less than `reach` away from one, as far as `which` says yes
    /// to whether they go.
    fn beside(&self, at: usize, reach: f32, which: impl Fn(bool) -> bool) -> Vec<Frame> {
        let near =
            |other: &usize| *other != at && self.frames[at].is_near(&self.frames[*other], reach);
        let others = (0..self.frames.len()).filter(|other| which(self.goes[*other]));
        others
            .filter(near)
            .map(|other| self.frames[other])
            .collect()
    }
}

/// The old letters of every piece that goes, by its place among `pieces`,
/// without those that are not where they were said to be.
pub(crate) fn olds(image: &Image, pieces: &[Piece], boxes: &Boxes) -> Vec<(usize, Old)> {
    let find = |at: usize| {
        let frame = &boxes.frames[at];
        let going = boxes.beside(at, frame.height * 3.0, |goes| goes);
        let staying = boxes.beside(at, frame.height * 3.0, |goes| !goes);
        find(image, &pieces[at], frame, &going, &staying)
    };
    let going = (0..pieces.len()).filter(|at| boxes.goes[*at]);
    let mut olds: Vec<(usize, Old)> = going.filter_map(|at| Some((at, find(at)?))).collect();
    even(pieces, &mut olds);
    olds
}

pub(crate) fn room(width: u32, height: u32, piece: &Piece, coarse: bool) -> (usize, usize) {
    let frame = Frame::of(piece, width, height);
    let line = line_height(piece, &frame);
    let least = if coarse { SMALL + 1.0 } else { 9.0 };
    let em = (line * 0.8).max(least);
    let letters = (frame.width / em).max(1.0) as usize;
    let lines = ((frame.height + em * 0.2) / (em * 1.2)).max(1.0) as usize;
    (letters, lines.max(piece.text.lines().count()))
}

/// A text as far as it can be drawn.
fn seen(text: &str) -> String {
    let text = text.trim().replace('\t', " ");
    text.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

fn is_seen(text: &str) -> bool {
    text.chars().any(|c| !c.is_whitespace() && !is_unseen(c))
}

/// A text in one of the fonts that have all of it.
struct Words {
    style: Style,
    /// With the breaks it was given.
    broken: Option<Shaped>,
    /// On one line, to be broken anywhere.
    flat: Shaped,
    text: String,
}

impl Words {
    /// In a smooth font first and, where `squares` may show, in all of those.
    fn of(text: &str, piece: &Piece, squares: bool, fonts: &mut Fonts) -> Vec<Self> {
        let flat = text.split([' ', '\n']).filter(|word| !word.is_empty());
        let flat = flat.collect::<Vec<_>>().join(" ");
        let mut styles = vec![fonts.smooth(piece.face, piece.weight)];
        if squares {
            styles.extend(fonts.pixels(text));
        }
        let ways = styles.into_iter().filter_map(|style| {
            let broken = text.contains('\n').then(|| fonts.shape(text, &style, 0.0));
            Some(Words {
                flat: fonts.shape(&flat, &style, 0.0)?,
                broken: broken.flatten(),
                text: flat.clone(),
                style,
            })
        });
        ways.collect()
    }
}

/// Where a piece may be set, upright around the middle of its box.
struct Space {
    /// Without what the look adds around the letters.
    width: f32,
    height: f32,
    /// How far it could go beyond the box to each side.
    left: f32,
    right: f32,
    up: f32,
    down: f32,
    /// How high the old capitals are, how high all lines together, and how
    /// far the middle of those is below the box's.
    capital: f32,
    whole: f32,
    middle: f32,
    lines: usize,
}

impl Space {
    fn of(image: &Image, boxes: &Boxes, at: usize, old: &Old, piece: &Piece) -> Self {
        let outline = old.look.outline.map_or(0.0, |(_, width)| width) * 2.0;
        let (dx, dy) = old.look.depth.map_or((0.0, 0.0), |(_, by)| by);
        let around = (outline + dx.abs(), outline + dy.abs());
        let frame = &boxes.frames[at];
        let others = boxes.beside(at, frame.width * 3.0, |_| true);
        let free = |x: f32, y: f32| free(image, frame, old.ground, &others, (x, y));
        // No line anybody read is less than three pixels high.
        let most = (old.whole / 3.0).max(1.0) as usize;
        Space {
            width: (frame.width - around.0).max(1.0),
            height: (frame.height - around.1).max(1.0),
            left: free(-1.0, 0.0),
            right: free(1.0, 0.0),
            up: free(0.0, -1.0),
            down: free(0.0, 1.0),
            capital: old.capital,
            whole: old.whole,
            middle: old.middle,
            lines: piece.text.lines().count().clamp(1, most),
        }
    }

    /// From one old line to the next, if a text has as many.
    fn pitch(&self, lines: usize) -> Option<f32> {
        let as_many = lines > 1 && lines == self.lines;
        as_many.then(|| (self.whole - self.capital) / (lines - 1) as f32)
    }

    /// The width a text may have, as it stands to its box.
    fn wide(&self, align: Align) -> f32 {
        self.width
            + match align {
                Align::Left => self.right,
                Align::Right => self.left,
                Align::Center => self.left.min(self.right) * 2.0,
            }
    }
}

/// How far beyond the box to one side there is nothing but its ground.
fn free(image: &Image, frame: &Frame, ground: Ground, others: &[Frame], way: (f32, f32)) -> f32 {
    let same = |x: u32, y: u32| match ground {
        Ground::Clear(_) => image.at(x, y)[3] < 128,
        Ground::Flat(colour) => {
            let here = image.at(x, y);
            here.iter().zip(colour).all(|(a, b)| a.abs_diff(b) < 12)
        }
        Ground::Picture => false,
    };
    let (half, side, most) = match way.0 {
        0.0 => (frame.height / 2.0, frame.width / 2.0, frame.height * 0.8),
        _ => (frame.width / 2.0, frame.height / 2.0, frame.width * 2.5),
    };
    let mut far = 0.0;
    while far < most {
        let out = half + far + 2.0;
        let mut along = -side;
        while along <= side {
            let (x, y) = match way.0 {
                0.0 => frame.outwards(along, way.1 * out),
                _ => frame.outwards(way.0 * out, along),
            };
            let inside =
                (0.0..image.width as f32).contains(&x) && (0.0..image.height as f32).contains(&y);
            if !inside
                || !same(x as u32, y as u32)
                || others
                    .iter()
                    .any(|other| other.holds(x as u32, y as u32, 1.0))
            {
                return far;
            }
            along += 1.0;
        }
        far += 1.0;
    }
    most
}

/// The text at the best size its place allows, and no larger than `most`.
fn fit(
    words: &mut [Words],
    piece: &Piece,
    space: &Space,
    coarse: bool,
    fonts: &mut Fonts,
    most: f32,
) -> Option<Fit> {
    let smooth = words.partition_point(|words| words.style.pixel.is_none());
    let (smooth, squares) = words.split_at_mut(smooth);
    let mut best = |words: &mut Words| best(words, piece, space, coarse, fonts, most);
    let smooth = smooth.first_mut().and_then(&mut best);
    // Squares stay sharp where a drawn letter blurs, and lettering made of
    // squares wants them at any size.
    if piece.face != Face::Pixel && smooth.as_ref().is_some_and(|fit| fit.em >= 11.5) {
        return smooth;
    }
    squares
        .iter_mut()
        .filter_map(best)
        // Of two sizes that are about the same, the one with more squares
        // says more.
        .max_by(|a, b| {
            let worth = |fit: &Fit| fit.em * (1.0 + 0.012 * fit.em / fit.scale);
            worth(a).total_cmp(&worth(b))
        })
        .or(smooth)
}

/// The best of the ways to break a text into lines. Its own breaks count as
/// long as it can be read with them.
fn best(
    words: &mut Words,
    piece: &Piece,
    space: &Space,
    coarse: bool,
    fonts: &mut Fonts,
    most: f32,
) -> Option<Fit> {
    let Words {
        style,
        broken,
        flat,
        text,
    } = words;
    let own = broken.as_ref();
    let own = own.and_then(|own| set(own, style, piece, space, coarse, most));
    if own.as_ref().is_some_and(|fit| fit.em >= SMALL) {
        return own;
    }
    let lines = ((space.height + space.up + space.down) / (SMALL * 1.15)) as usize;
    let mut ways = Vec::from_iter(own.map(|fit| (fit.em, fit)));
    for count in 1..=lines.clamp(1, 12).max(space.lines) {
        if flat.wrap(count) != count {
            continue;
        }
        let Some(fit) = set(flat, style, piece, space, coarse, most) else {
            continue;
        };
        let fit = match count == 1 && display(piece.face) && style.pixel.is_none() {
            true => spread(text, fit, style, piece, space, fonts),
            false => fit,
        };
        // As many lines as before look like before.
        let worth = fit.em * if count == space.lines { 1.12 } else { 1.0 };
        ways.push((worth, fit));
    }
    ways.into_iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, fit)| fit)
}

/// Letters somebody drew to fill a place.
fn display(face: Face) -> bool {
    matches!(face, Face::Block | Face::Brush | Face::Blackletter)
}

/// Put some of the room a shorter text leaves between its letters.
fn spread(
    text: &str,
    fit: Fit,
    style: &Style,
    piece: &Piece,
    space: &Space,
    fonts: &mut Fonts,
) -> Fit {
    let gaps = text.chars().count().saturating_sub(1).max(1) as f32;
    let slack = space.width * 0.9 - fit.lines[0].width * fit.scale;
    let gap = (slack / gaps).min(fit.em * 0.14);
    if gap < fit.em * 0.02 {
        return fit;
    }
    match fonts.shape(text, style, gap / fit.scale) {
        Some(shaped) => place(shaped.lines(), fit.scale, fit.em, style, piece, space),
        None => fit,
    }
}

/// From the top of the highest letters to where most end, at least as high as
/// small letters are: dots alone are to stay dots.
fn band(lines: &[Line], size: f32) -> (f32, f32) {
    let foot = lines.iter().map(|line| line.foot).fold(0.0, f32::max);
    let tops = lines.iter().map(|line| line.top);
    (tops.fold(foot - size * 0.6, f32::min), foot)
}

fn set(
    shaped: &Shaped,
    style: &Style,
    piece: &Piece,
    space: &Space,
    coarse: bool,
    most: f32,
) -> Option<Fit> {
    let lines = shaped.lines();
    let size = shaped.size;
    let (top, foot) = band(&lines, size);
    let one = foot - top;
    let wide = lines.iter().map(|line| line.width).fold(1.0, f32::max);
    // A syllable of many strokes needs to be higher than a capital was, and
    // fewer lines leave each more of the place.
    let tall = if shaped.wide { 1.2 } else { 1.0 };
    let fewer = (space.lines as f32 / lines.len() as f32).clamp(1.0, 1.4);
    let mut high = space.capital * tall * fewer / one;
    if display(piece.face) && lines.len() == 1 {
        let empty = 1.0 - wide * high / space.width;
        high *= 1.0 + 0.6 * (empty - 0.2).clamp(0.0, 0.5);
    }
    let least = if coarse { 12.0 } else { 0.0 } / size;
    // On a drawing, a little over the edge does no harm. What is free around
    // the box is for letters that would be too small without it.
    let over = space.height * if lines.len() == 1 { 0.3 } else { 0.04 };
    let height = space.height + space.up.max(over) + space.down.max(over);
    let gaps = (lines.len() - 1) as f32;
    let all = pitch(style, piece) * size * gaps + one;
    // As large as they may be where the old lines stood.
    let there = match space.pitch(lines.len()) {
        Some(pitch) => (pitch / CLOSE).min(space.height + over - pitch * gaps) / one,
        None => 0.0,
    };
    let scale = high
        .min(((space.height + over) / all).max(there))
        .max(least)
        .min(height / all)
        .min(space.wide(piece.align) / wide)
        .min(most / size);
    let scale = match style.pixel {
        // Half a pixel more than there is room for can't be seen; a font a
        // size smaller can.
        Some(_) => (scale + 0.12).floor(),
        None => scale,
    };
    (scale > 0.0).then(|| place(lines, scale, size * scale, style, piece, space))
}

/// From one line to the next, in heights of their letters, at least.
const CLOSE: f32 = 1.12;

/// From one line to the next, in sizes of the font.
fn pitch(style: &Style, piece: &Piece) -> f32 {
    match style.pixel {
        Some(size) => (size + 1.0) / size,
        None if display(piece.face) => 1.02,
        None => 1.16,
    }
}

fn place(
    lines: Vec<Line>,
    scale: f32,
    em: f32,
    style: &Style,
    piece: &Piece,
    space: &Space,
) -> Fit {
    let count = lines.len();
    let (top, foot) = band(&lines, em / scale);
    let (top, foot) = (top * scale, foot * scale);
    // As many lines as before stand where those stood, if they can.
    let old = space
        .pitch(count)
        .filter(|old| *old >= (foot - top) * CLOSE * 0.99);
    let pitch = old.unwrap_or(pitch(style, piece) * em);
    let all = pitch * (count - 1) as f32 + foot - top;
    // In the middle, unless the picture ends there or something else begins.
    let over = ((all - space.height) / 2.0).max(0.0);
    let shift =
        (over - space.up.max(over * 0.5)).max(0.0) - (over - space.down.max(over * 0.5)).max(0.0);
    let first = space.middle - all / 2.0 - top + shift;
    let starts = lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            let width = line.width * scale;
            let x = match piece.align {
                Align::Left => -space.width / 2.0,
                Align::Center => -width / 2.0,
                Align::Right => space.width / 2.0 - width,
            };
            (x, first + pitch * at as f32)
        })
        .collect();
    // One pixel more would close the letters of a smaller font.
    let thick = |size: f32| match piece.weight > Weight::Regular && size >= 14.0 {
        true => scale as usize,
        false => 0,
    };
    Fit {
        lines,
        scale,
        starts,
        band: (top, foot),
        em,
        pixel: style.pixel.map(thick),
    }
}

/// Whether two pieces look like lines of one list, whatever their colour.
fn is_alike(pieces: &[Piece], (one, old): (usize, &Old), (other, its): (usize, &Old)) -> bool {
    let (one, other) = (&pieces[one], &pieces[other]);
    one.face == other.face
        && one.weight == other.weight
        && (old.capital / its.capital - 1.0).abs() < 0.16
}

/// Give the pieces of one look one look: what is measured on one line after
/// the other differs by parts of a pixel.
fn even(pieces: &[Piece], olds: &mut [(usize, Old)]) {
    // The line around the letters, the shadow to the right and down, and
    // their strokes.
    let widths = |old: &Old| {
        let line = old.look.outline.map_or(0.0, |(_, width)| width);
        let (dx, dy) = old.look.depth.map_or((0.0, 0.0), |(_, by)| by);
        [line, dx, dy, old.stroke]
    };
    let usual: Vec<[f32; 4]> = olds
        .iter()
        .map(|(at, old)| {
            let own = widths(old);
            let like = olds
                .iter()
                .filter(|(other, its)| is_alike(pieces, (*at, old), (*other, its)))
                .map(|(_, its)| widths(its))
                .filter(|its| (0..4).all(|i| (its[i] - own[i]).abs() < 0.75));
            let (sum, count) = like.fold(([0.0; 4], 0.0), |(sum, count), its| {
                (std::array::from_fn(|i| sum[i] + its[i]), count + 1.0)
            });
            sum.map(|sum| sum / count)
        })
        .collect();
    for ((_, old), [line, dx, dy, stroke]) in olds.iter_mut().zip(usual) {
        let look = &mut old.look;
        let side = look.depth.map(|(colour, _)| colour);
        let around = look.outline.map(|(colour, _)| colour);
        let whole = |by: f32| if by.abs() < 0.4 { 0.0 } else { by };
        let by = (whole(dx), whole(dy));
        look.outline = around
            .or(side)
            .filter(|_| line >= 0.4)
            .map(|colour| (colour, line));
        look.depth = side
            .or(around)
            .filter(|_| by != (0.0, 0.0))
            .map(|colour| (colour, by));
        old.stroke = stroke;
    }
}

/// Pieces of one look get one size: the smallest any of them needs, unless
/// that one is far smaller than the rest.
fn sizes(pieces: &[Piece], ready: &[Ready]) -> Vec<f32> {
    ready
        .iter()
        .map(|this| {
            let ems = ready
                .iter()
                .filter(|other| is_alike(pieces, (this.at, &this.old), (other.at, &other.old)))
                .map(|other| other.fit.em);
            let largest = ems.clone().fold(0.0, f32::max);
            ems.filter(|em| *em >= largest * 0.7)
                .fold(f32::MAX, f32::min)
        })
        .collect()
}

/// Lines of one look stay as far apart as they were, whatever letters each of
/// them has: they stand by what the letters of all of them fill.
fn level(pieces: &[Piece], ready: &mut [Ready]) {
    let down: Vec<f32> = ready
        .iter()
        .map(|this| {
            let (top, foot) = this.fit.band;
            let all = ready
                .iter()
                .filter(|other| is_alike(pieces, (this.at, &this.old), (other.at, &other.old)))
                .filter(|other| (other.fit.em / this.fit.em - 1.0).abs() < 0.02)
                .map(|other| other.fit.band)
                .fold((top, foot), |all, its| (all.0.min(its.0), all.1.max(its.1)));
            (top + foot - all.0 - all.1) / 2.0
        })
        .collect();
    for (one, down) in ready.iter_mut().zip(down) {
        one.fit.starts.iter_mut().for_each(|(_, y)| *y += down);
    }
}
