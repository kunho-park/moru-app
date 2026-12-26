//! New letters in the place and the look of the old ones.

use crate::draw::{Fit, bolder, draw};
use crate::find::{Old, enough, find, line_height, reach};
use crate::fonts::{Fonts, Line, Shaped, Style, is_unseen};
use crate::frame::Frame;
use crate::near::Ground;
use crate::{Align, Canvas, Face, Image, Outcome, Piece, Reading, Weight, fill};

/// Below this many pixels a letter is hard to read where pixels show.
const SMALL: f32 = 9.0;

/// What pixels are to whoever sees the picture.
#[derive(Clone, Copy, PartialEq)]
enum Pixels {
    /// Too small to be seen one by one.
    Fine,
    /// Each shows, as on a map in the game.
    Coarse,
    /// Each was put there by hand, those of the letters as well.
    Art,
}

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
    let pixels = match (canvas.coarse, canvas.nearest) {
        (false, _) => Pixels::Fine,
        (true, Some(_)) => Pixels::Coarse,
        (true, None) => Pixels::Art,
    };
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
    let olds = olds(image, pieces, &boxes);
    // On a map, lines of squares may need all there is between two of them.
    let lists = olds.iter().map(|(at, old)| {
        let frame = &boxes.frames[*at];
        let may = pixels == Pixels::Coarse && pieces[*at].face == Face::Pixel;
        let others = olds.iter().filter(|(other, its)| {
            may && other != at
                && frame.is_near(&boxes.frames[*other], frame.height)
                && is_alike(pieces, (*at, old), (*other, its))
        });
        let others = others.map(|(other, _)| boxes.frames[*other]);
        others.take(64).collect()
    });
    let lists: Vec<Vec<Frame>> = lists.collect();
    for ((at, old), list) in olds.into_iter().zip(lists) {
        let space = Space::of(image, &boxes, at, &old, &list, &pieces[at]);
        let mut words = std::mem::take(&mut words[at]);
        match fit(&mut words, &pieces[at], &space, pixels, fonts, None) {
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
    for (size, one) in sizes(pieces, &ready).into_iter().zip(&mut ready) {
        let Ready {
            words,
            space,
            fit: own,
            ..
        } = one;
        if (own.em > size.0 * 1.01 || own.squares != size.1)
            && let Some(alike) = fit(words, &pieces[one.at], space, pixels, fonts, Some(size))
        {
            *own = alike;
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
        let whole = pixels == Pixels::Art || open && canvas.nearest.is_some();
        // What stands on a picture ends with it.
        let edge = if open { all } else { seen };
        draw(&mut out, fit, old, &boxes.frames[*at], edge, whole);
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
        let others = Frame::beside(&self.frames, at, reach);
        let others = others.filter(|other| which(self.goes[*other]));
        others.map(|other| self.frames[other]).collect()
    }
}

/// The old letters of every piece that goes, by its place among `pieces`,
/// without those that are not where they were said to be.
pub(crate) fn olds(image: &Image, pieces: &[Piece], boxes: &Boxes) -> Vec<(usize, Old)> {
    let mut left = enough(image);
    let mut find = |at: usize| {
        let frame = &boxes.frames[at];
        let line = line_height(&pieces[at], frame);
        left = left.checked_sub(frame.area(reach(line), image))?;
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
    /// How wide the old strokes are.
    stroke: f32,
    lines: usize,
}

impl Space {
    /// `list` are the boxes of the other lines of a list this one is in.
    fn of(
        image: &Image,
        boxes: &Boxes,
        at: usize,
        old: &Old,
        list: &[Frame],
        piece: &Piece,
    ) -> Self {
        let outline = old.look.outline.map_or(0.0, |(_, width)| width) * 2.0;
        let (dx, dy) = old.look.depth.map_or((0.0, 0.0), |(_, by)| by);
        let around = (outline + dx.abs(), outline + dy.abs());
        let frame = &boxes.frames[at];
        let others = boxes.beside(at, frame.width * 3.0, |_| true);
        let free = |x: f32, y: f32| free(image, frame, old, (&others, list), (x, y));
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
            stroke: old.stroke,
            lines: piece.text.lines().count().clamp(1, most),
        }
    }

    /// Whether it held the few lines of a title, which fill a place together.
    fn is_stack(&self, piece: &Piece) -> bool {
        (2..=3).contains(&self.lines) && (display(piece.face) || piece.weight == Weight::Black)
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
/// `others` are the boxes around it and, once more, those of its list.
fn free(
    image: &Image,
    frame: &Frame,
    old: &Old,
    (others, list): (&[Frame], &[Frame]),
    way: (f32, f32),
) -> f32 {
    let same = |x: u32, y: u32| match old.ground {
        Ground::Clear(_) => image.at(x, y)[3] < 128,
        Ground::Flat(colour) => {
            let here = image.at(x, y);
            here.iter().zip(colour).all(|(a, b)| a.abs_diff(b) < 12)
        }
        Ground::Picture => !old.drawing.has(i64::from(x), i64::from(y)),
    };
    let (half, side, most) = match (way.0, old.ground) {
        // Nothing tells where a picture has room for letters.
        (0.0, Ground::Picture) => (frame.height / 2.0, frame.width / 2.0, frame.height * 0.15),
        (_, Ground::Picture) => return 0.0,
        (0.0, _) => (frame.height / 2.0, frame.width / 2.0, frame.height * 0.8),
        _ => (frame.width / 2.0, frame.height / 2.0, frame.width * 2.5),
    };
    // Along a side of thousands of pixels, not each needs a look.
    let (step, stride) = ((half / 256.0).max(1.0), (side / 256.0).max(1.0));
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
            // Lines of a list come along, so what is between two is theirs.
            let next = |other: &&Frame| inside && other.holds(x as u32, y as u32, 1.0);
            if way.0 == 0.0
                && frame.is_level()
                && let Some(next) = list.iter().find(next)
            {
                return (frame.below(next).abs() / 2.0).min(most);
            }
            if !inside || !same(x as u32, y as u32) {
                return far;
            }
            // What is beside it may need some of the room as well.
            let (x, y) = (x as u32, y as u32);
            if others.iter().any(|other| other.holds(x, y, 1.0)) {
                return far / 2.0;
            }
            along += stride;
        }
        far += step;
    }
    most
}

/// The text at the best size its place allows, or else as those it looks like
/// are: no larger, and in squares for the same size, if in any.
fn fit(
    words: &mut [Words],
    piece: &Piece,
    space: &Space,
    pixels: Pixels,
    fonts: &mut Fonts,
    alike: Option<(f32, Option<f32>)>,
) -> Option<Fit> {
    let most = alike.map_or(f32::MAX, |(em, _)| em);
    let mut best = |words: &mut Words| best(words, piece, space, pixels, fonts, most);
    if let Some((_, squares)) = alike
        && let Some(same) = words.iter_mut().find(|words| words.style.pixel == squares)
        && let Some(fit) = best(same)
    {
        return Some(fit);
    }
    let smooth = words.partition_point(|words| words.style.pixel.is_none());
    let (smooth, squares) = words.split_at_mut(smooth);
    let smooth = smooth.first_mut().and_then(&mut best);
    // Squares stay sharp where a drawn letter blurs, and lettering made of
    // squares wants them at any size.
    let made = piece.face == Face::Pixel || pixels == Pixels::Art;
    if !made && smooth.as_ref().is_some_and(|fit| fit.em >= 11.5) {
        return smooth;
    }
    let squares = squares.iter_mut().filter_map(|words| {
        // It takes some squares to tell letters apart, and more of them where
        // a letter fills one. Those of a small font only get larger.
        let need = if words.flat.wide { 12.0 } else { 8.0 };
        let size = words.flat.size;
        let clear = (size / need).min(1.0) * (1.0 + 0.012 * size);
        best(words).map(|fit| (fit.em * clear, fit))
    });
    let clearest = squares.max_by(|a, b| a.0.total_cmp(&b.0));
    clearest.map(|(_, fit)| fit).or(smooth)
}

/// The best of the ways to break a text into lines. Its own breaks count as
/// long as it can be read with them.
fn best(
    words: &mut Words,
    piece: &Piece,
    space: &Space,
    pixels: Pixels,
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
    let own = own.and_then(|own| set(own, style, piece, space, pixels, most));
    // Short words one above the other leave most of a title's place empty,
    // where side by side they may fill it.
    let stack = space.is_stack(piece);
    if !stack && own.as_ref().is_some_and(|fit| fit.em >= SMALL) {
        return own;
    }
    let lines = ((space.height + space.up + space.down) / (SMALL * 1.15)) as usize;
    // Only one is kept: with a long text each of them is large.
    let mut best = own.map(|fit| (fit.em * if stack { 1.25 } else { 1.0 }, fit));
    for count in 1..=lines.clamp(1, 12).max(space.lines) {
        if flat.wrap(count) != count {
            continue;
        }
        let Some(fit) = set(flat, style, piece, space, pixels, most) else {
            continue;
        };
        let fit = match count == 1 && display(piece.face) && style.pixel.is_none() {
            true => spread(text, fit, style, piece, space, fonts),
            false => fit,
        };
        // As many lines as before look like before.
        let worth = fit.em * if count == space.lines { 1.12 } else { 1.0 };
        if best.as_ref().is_none_or(|(most, _)| worth >= *most) {
            best = Some((worth, fit));
        }
    }
    best.map(|(_, fit)| fit)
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
    let gap = (slack / gaps).min(fit.em * 0.06);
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
    pixels: Pixels,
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
    let unstacked = space.is_stack(piece) && lines.len() < space.lines;
    let fewer = space.lines as f32 / lines.len() as f32;
    let fewer = fewer.clamp(1.0, if unstacked { 2.0 } else { 1.4 });
    let mut high = space.capital * tall * fewer / one;
    // Whoever is far from a map sees only some of its pixels, and thin
    // letters fall apart. Squares as wide as the old strokes do not.
    let bold = pixels == Pixels::Coarse && style.pixel.is_some() && shaped.wide;
    let bold = bold && space.stroke >= 1.5;
    if bold {
        high = high.max(space.stroke.round().min(space.capital * 1.6 / one));
    }
    let title = display(piece.face);
    if title {
        let empty = 1.0 - wide * high / space.width;
        high *= 1.0 + 0.6 * (empty - 0.2).clamp(0.0, 0.5);
    }
    // A map in the game is seen from afar.
    let least = if pixels == Pixels::Coarse { 12.0 } else { 0.0 } / size;
    // Where there is room, a line may go a little over its box, and letters
    // that would be too small without it as far as they need.
    let share = match lines.len() {
        // A title keeps to its place.
        _ if unstacked => 0.0,
        1 => 0.3,
        _ if title => 0.3,
        count if bold && count == space.lines => 0.3 / count as f32,
        _ => 0.04,
    };
    let over = (space.up + space.down).min(space.height * share);
    let height = space.height + space.up + space.down;
    let gaps = (lines.len() - 1) as f32;
    let all = pitch(style, piece) * size * gaps + one;
    // As large as they may be where the old lines stood.
    let there = match space.pitch(lines.len()) {
        Some(pitch) => {
            let high = match style.pixel {
                Some(_) => pitch - 1.0,
                None => pitch / CLOSE,
            };
            high.min(space.height + over - pitch * gaps) / one
        }
        None => 0.0,
    };
    let scale = high
        .min(((space.height + over) / all).max(there))
        .max(least)
        .min(most / size);
    let room = match unstacked {
        true => space.width,
        false => space.wide(piece.align),
    };
    let scale = match style.pixel {
        // Half a pixel more than there is room for can't be seen; a font a
        // size smaller can.
        Some(_) => (scale + 0.12)
            .min(((height + 0.5) / all).max(there + 0.12))
            .min((room + 1.5) / wide)
            .floor(),
        None => scale.min(height / all).min(room / wide),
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
    let least = match style.pixel {
        Some(_) => foot - top + 1.0,
        None => (foot - top) * CLOSE * 0.99,
    };
    let old = space.pitch(count).filter(|old| *old >= least);
    let pitch = old.unwrap_or(pitch(style, piece) * em);
    let all = pitch * (count - 1) as f32 + foot - top;
    // In the middle, unless the picture ends there or something else begins.
    let (above, below) = (space.middle - all / 2.0, space.middle + all / 2.0);
    let shift = (-space.height / 2.0 - space.up - above).max(0.0)
        - (below - space.height / 2.0 - space.down).max(0.0);
    let first = above - top + shift;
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
    Fit {
        lines,
        scale,
        starts,
        band: (top, foot),
        shift,
        em,
        squares: style.pixel,
        thick: 0,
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

/// Pieces of one look get the size and the squares, if any, of the smallest of
/// them, unless that one is far smaller than the rest.
fn sizes(pieces: &[Piece], ready: &[Ready]) -> Vec<(f32, Option<f32>)> {
    ready
        .iter()
        .map(|this| {
            let alike = ready
                .iter()
                .filter(|other| is_alike(pieces, (this.at, &this.old), (other.at, &other.old)))
                .map(|other| (other.fit.em, other.fit.squares));
            let largest = alike.clone().map(|(em, _)| em).fold(0.0, f32::max);
            let near = alike.filter(|(em, _)| *em >= largest * 0.7);
            let smallest = near.min_by(|a, b| a.0.total_cmp(&b.0));
            smallest.unwrap_or((this.fit.em, this.fit.squares))
        })
        .collect()
}

/// Lines of one look stay as far apart as they were, whatever letters each of
/// them has: they stand by what the letters of all of them fill. Their strokes
/// are as wide as those of all of them may be.
fn level(pieces: &[Piece], ready: &mut [Ready]) {
    let bolder = |one: &Ready| match one.fit.squares {
        Some(_) => bolder(&one.fit, one.old.stroke),
        None => 0,
    };
    let thick: Vec<usize> = ready.iter().map(bolder).collect();
    let even: Vec<(f32, usize)> = ready
        .iter()
        .map(|this| {
            let alike = |other: &Ready| {
                is_alike(pieces, (this.at, &this.old), (other.at, &other.old))
                    && (other.fit.em / this.fit.em - 1.0).abs() < 0.02
            };
            let alike: Vec<(&Fit, usize)> = ready
                .iter()
                .zip(&thick)
                .filter(|(other, _)| alike(other))
                .map(|(other, thick)| (&other.fit, *thick))
                .collect();
            let band = alike.iter().fold(this.fit.band, |(top, foot), (its, _)| {
                (top.min(its.band.0), foot.max(its.band.1))
            });
            let thick = alike.iter().map(|(_, thick)| *thick).min();
            let mut shifts: Vec<f32> = alike.iter().map(|(its, _)| its.shift).collect();
            shifts.sort_by(f32::total_cmp);
            // One that has less room than the rest only stands closer to what
            // is beside it.
            let back = shifts.get(shifts.len() / 2).map_or(0.0, |usual| {
                let back = usual - this.fit.shift;
                if back.abs() <= 2.0 { back } else { 0.0 }
            });
            let own = this.fit.band.0 + this.fit.band.1;
            ((own - band.0 - band.1) / 2.0 + back, thick.unwrap_or(0))
        })
        .collect();
    for (one, (down, thick)) in ready.iter_mut().zip(even) {
        one.fit.thick = thick;
        one.fit.starts.iter_mut().for_each(|(_, y)| *y += down);
    }
}
