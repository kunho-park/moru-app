//! New letters in the place and the look of the old ones.

use std::collections::HashSet;

use crate::doubt::{Doubt, contrast, is_cut, is_other};
use crate::draw::{Fit, bolder, draw};
use crate::find::{Old, enough, find, line_height, reach};
use crate::fonts::{Fonts, Line, Shaped, Style, is_unseen, is_wide};
use crate::frame::Frame;
use crate::label::{self, Base};
use crate::line::{self, Close, Moved, Part};
use crate::mask::Mask;
use crate::near::Ground;
use crate::{
    Align, Canvas, Face, Image, Outcome, Piece, Reading, Role, Weight, alone, block, fill, is_same,
};

/// Below this many pixels a letter is hard to read where pixels show.
const SMALL: f32 = 9.0;
/// And below this many a syllable is a spot, and then a letter.
const SPOT: [f32; 2] = [8.0, 5.0];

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
    let mut outcomes = vec![Outcome::Kept; reading.pieces.len()];
    let text = |(at, piece): (usize, &Piece)| {
        let text = texts.get(at).copied().flatten();
        let text = text.map(|text| with_signs(&seen(text)));
        text.filter(|text| is_seen(text) && piece.role != Role::Unsure)
    };
    let pieces = &reading.pieces;
    let mut texts: Vec<Option<String>> = pieces.iter().enumerate().map(text).collect();
    let mut blocks = Blocks {
        of: block::blocks((image.width, image.height), pieces),
        stays: texts.iter().map(Option::is_none).collect(),
    };
    // What is the same in both languages is not set anew.
    for (text, piece) in texts.iter_mut().zip(pieces) {
        text.take_if(|text| is_same(text, &piece.text));
    }
    if texts.iter().all(Option::is_none) {
        return (image.clone(), outcomes);
    }
    let (pieces, labels): (Vec<_>, Vec<_>) =
        label::all_off(image, &reading.pieces).into_iter().unzip();
    let mut set = Set {
        canvas,
        pixels: match (canvas.coarse, canvas.nearest) {
            (false, _) => Pixels::Fine,
            (true, Some(_)) => Pixels::Coarse,
            (true, None) => Pixels::Art,
        },
        boxes: Boxes::of(image, &pieces, labels),
        blocks: blocks.of.clone(),
        pieces,
        words: Vec::new(),
        texts,
        fonts,
    };
    // What lies beside a piece goes with it or stays, so it has to be known
    // first which pieces can be set at all.
    for (at, became) in outcomes.iter_mut().enumerate() {
        let words = set.words_of(at);
        set.boxes.goes[at] = words.as_ref().is_some_and(|words| !words.is_empty());
        *became = match (&words, set.boxes.goes[at]) {
            (None, _) => Outcome::Kept,
            (Some(_), false) => Outcome::NoFont,
            // Until it is set.
            (Some(_), true) => Outcome::Unclear,
        };
        blocks.stays[at] |= *became == Outcome::NoFont;
        set.words.push(words.unwrap_or_default());
    }
    blocks.keep_whole(&mut set.boxes.goes, &mut outcomes);
    // One that had better stay as it was is another neighbour to the rest,
    // which are set once more with that in mind.
    for _ in 0..5 {
        match set.all() {
            Ok((out, became)) => {
                became
                    .into_iter()
                    .for_each(|(at, outcome)| outcomes[at] = outcome);
                return (out, outcomes);
            }
            Err(stay) => {
                for (at, why) in stay {
                    outcomes[at] = why;
                    set.boxes.goes[at] = false;
                    blocks.stays[at] = true;
                }
                blocks.keep_whole(&mut set.boxes.goes, &mut outcomes);
            }
        }
    }
    (image.clone(), outcomes)
}

/// Which pieces are read as one, and which stay as they were.
struct Blocks {
    of: Vec<usize>,
    stays: Vec<bool>,
}

impl Blocks {
    /// Half of a list in another language looks broken: where a line stays,
    /// so do those it is read with.
    fn keep_whole(&mut self, goes: &mut [bool], outcomes: &mut [Outcome]) {
        let stays = self.of.iter().zip(&self.stays);
        let stay: HashSet<usize> = stays
            .filter(|(_, stays)| **stays)
            .map(|(of, _)| *of)
            .collect();
        for (at, goes) in goes.iter_mut().enumerate() {
            if *goes && stay.contains(&self.of[at]) {
                (*goes, self.stays[at], outcomes[at]) = (false, true, Outcome::Beside);
            }
        }
    }
}

/// What became of some pieces, by their place among all.
type Became = Vec<(usize, Outcome)>;

/// All it takes to set the pieces of a picture.
struct Set<'a> {
    canvas: &'a Canvas<'a>,
    pixels: Pixels,
    pieces: Vec<Piece>,
    /// Which of them are read as one.
    blocks: Vec<usize>,
    texts: Vec<Option<String>>,
    boxes: Boxes,
    words: Vec<Vec<Words>>,
    fonts: &'a mut Fonts,
}

impl Set<'_> {
    /// The text of a piece in each of the fonts that have it, if there is one.
    fn words_of(&mut self, at: usize) -> Option<Vec<Words>> {
        let squares = self.canvas.coarse && self.boxes.frames[at].is_level();
        let text = self.texts[at].as_ref()?;
        Some(Words::of(text, &self.pieces[at], squares, self.fonts))
    }

    fn fit(&mut self, at: usize, space: &Space, alike: Option<(f32, Option<f32>)>) -> Option<Fit> {
        let (words, piece) = (&mut self.words[at], &self.pieces[at]);
        fit(words, piece, space, self.pixels, self.fonts, alike)
    }

    /// The picture with all pieces set that go, or those of them that had
    /// better stay as they were.
    fn all(&mut self) -> Result<(Image, Became), Became> {
        let image = self.canvas.image;
        let olds = olds(image, &self.pieces, &self.boxes);
        let doubts = olds.iter().filter_map(|(at, old)| {
            let why = match old.doubt? {
                Doubt::Colours => Outcome::Colours,
                Doubt::Unclear => Outcome::Unclear,
            };
            Some((*at, why))
        });
        let mut stay: Became = doubts.collect();
        let found: HashSet<usize> = olds.iter().map(|(at, _)| *at).collect();
        let goes = self.boxes.goes.iter().enumerate();
        let lost = goes.filter(|(at, goes)| **goes && !found.contains(at));
        stay.extend(lost.map(|(at, _)| (at, Outcome::NotFound)));
        if !stay.is_empty() {
            return Err(stay);
        }
        olds.iter().for_each(|(at, old)| self.measure(*at, old));
        let lists = self.lists(&olds);
        let mut ready: Vec<Ready> = Vec::with_capacity(olds.len());
        for ((at, old), list) in olds.into_iter().zip(lists) {
            let space = Space::of(
                image,
                self.pixels,
                &self.boxes,
                at,
                &old,
                &list,
                &self.pieces[at],
            );
            match self.fit(at, &space, None) {
                Some(fit) => ready.push(Ready {
                    at,
                    old,
                    space,
                    fit,
                }),
                None => stay.push((at, Outcome::NoFont)),
            }
        }
        if !stay.is_empty() {
            return Err(stay);
        }
        let sizes = sizes(&self.pieces, &self.blocks, &ready);
        for (size, one) in sizes.into_iter().zip(&mut ready) {
            if (one.fit.em > size.0 * 1.01 || one.fit.squares != size.1)
                && let Some(alike) = self.fit(one.at, &one.space, Some(size))
            {
                one.fit = alike;
            }
        }
        level(&self.pieces, &mut ready);
        let moved = self.close_lines(&mut ready)?;
        self.draw(&ready, &moved)
    }

    /// Bring what is beside new words up to them. Where a name stays and that
    /// can't be done, they stay as well: a line with a hole looks broken.
    fn close_lines(&self, ready: &mut [Ready]) -> Result<Vec<Moved>, Became> {
        let (image, frames) = (self.canvas.image, &self.boxes.frames);
        let stays: Vec<bool> = self.texts.iter().map(Option::is_none).collect();
        let is_name =
            |at: &usize| stays[*at] && matches!(self.pieces[*at].role, Role::Name | Role::Title);
        let (mut moved, mut stay, mut seen) = (Vec::new(), Became::new(), HashSet::new());
        for first in 0..ready.len() {
            let line = line::of(&self.pieces, frames, &stays, ready[first].at);
            if line.len() < 2 || !seen.insert(line[0]) {
                continue;
            }
            let set = |at: &usize| ready.iter().position(|one| one.at == *at);
            let kept: Vec<Option<Old>> = line
                .iter()
                .map(|at| {
                    if set(at).is_some() {
                        None
                    } else {
                        self.kept(*at)
                    }
                })
                .collect();
            let parts = line.iter().zip(&kept).map(|(at, kept)| {
                let set = set(at).map(|n| &ready[n]);
                Some(Part {
                    old: kept.as_ref().or(set.map(|one| &one.old))?,
                    frame: &frames[*at],
                    fit: set.map(|one| &one.fit),
                })
            });
            let parts: Option<Vec<Part>> = parts.collect();
            let close = parts.map_or(Close::Unsure, |parts| line::close(image, &parts));
            let beside: Vec<usize> = line
                .iter()
                .copied()
                .filter(|at| set(at).is_some())
                .collect();
            match close {
                Close::Is => {}
                Close::Unsure if line.iter().any(is_name) => {
                    stay.extend(beside.into_iter().map(|at| (at, Outcome::Beside)));
                }
                Close::Unsure => {}
                Close::By(by) => {
                    for ((at, by), kept) in line.iter().zip(by).zip(kept) {
                        match (kept, ready.iter_mut().find(|one| one.at == *at)) {
                            (Some(old), _) => moved.push(Moved {
                                old,
                                by: by.round() as i64,
                                beside: beside.clone(),
                            }),
                            (None, Some(one)) => {
                                one.fit.starts.iter_mut().for_each(|(x, _)| *x += by);
                            }
                            (None, None) => {}
                        }
                    }
                }
            }
        }
        if stay.is_empty() {
            Ok(moved)
        } else {
            Err(stay)
        }
    }

    /// The letters of a piece that stays.
    fn kept(&self, at: usize) -> Option<Old> {
        let (boxes, piece) = (&self.boxes, &self.pieces[at]);
        let frame = &boxes.frames[at];
        let others = boxes.beside(at, frame.height * 3.0, |_| true);
        find(
            self.canvas.image,
            piece,
            boxes.labels[at].as_ref(),
            frame,
            &[],
            &others,
        )
    }

    /// Take the face and the weight the old letters have by their strokes, if
    /// somebody told others. Most of a thin line is only half of it, and can't
    /// be measured.
    fn measure(&mut self, at: usize, old: &Old) {
        let piece = &mut self.pieces[at];
        // A title in the middle of its picture is no line of a text, which
        // begins at the left.
        let wide = self.canvas.image.width as f32;
        let is_middle = (self.boxes.frames[at].x * 2.0 - wide).abs() < wide * 0.06;
        if old.is_alone && is_middle && piece.text.lines().count() == 1 {
            piece.align = Align::Center;
        }
        let (told, fat) = ((piece.face, piece.weight), old.stroke / old.tall);
        if old.stroke < 2.5 {
            return;
        }
        // On a map in the game everything is of squares. Elsewhere those of a
        // title may be so large that a syllable of them would be thin.
        let is_large = old.tall >= 24.0 && fat >= if old.is_alone { 0.17 } else { 0.22 };
        let is_smooth = self.pixels != Pixels::Coarse && (!old.is_squared || is_large);
        piece.face = match piece.face {
            Face::Pixel if is_smooth && fat >= 0.17 => Face::Block,
            Face::Pixel if is_smooth => Face::Sans,
            Face::Block if fat < 0.17 => Face::Sans,
            face => face,
        };
        piece.weight = match piece.weight {
            Weight::Regular if fat > 0.17 => Weight::Bold,
            Weight::Black if fat < 0.17 => Weight::Bold,
            weight => weight,
        };
        if told != (piece.face, piece.weight) {
            match self.words_of(at) {
                Some(words) if !words.is_empty() => self.words[at] = words,
                // Only the one that was told has all the letters.
                _ => (self.pieces[at].face, self.pieces[at].weight) = told,
            }
        }
    }

    /// The boxes of the other lines of the list each piece is in. On a map,
    /// lines of squares may need all there is between two of them.
    fn lists(&self, olds: &[(usize, Old)]) -> Vec<Vec<Frame>> {
        let (pieces, frames) = (&self.pieces, &self.boxes.frames);
        let list = |(at, old): &(usize, Old)| {
            let frame = &frames[*at];
            let may = self.pixels == Pixels::Coarse && pieces[*at].face == Face::Pixel;
            let others = olds.iter().filter(|(other, its)| {
                may && other != at
                    && frame.is_near(&frames[*other], frame.height)
                    && is_alike(pieces, (*at, old), (*other, its))
            });
            let others = others.map(|(other, _)| frames[*other]);
            others.take(64).collect()
        };
        olds.iter().map(list).collect()
    }

    /// Take the old letters out and draw the new ones, and look at both.
    fn draw(&self, ready: &[Ready], moved: &[Moved]) -> Result<(Image, Became), Became> {
        let Canvas { image, nearest, .. } = *self.canvas;
        // All of the old goes before any of the new comes, which may reach
        // into the next piece's place.
        let mut out = image.clone();
        let olds = ready.iter().map(|ready| &ready.old);
        let olds: Vec<&Old> = olds.chain(moved.iter().map(|moved| &moved.old)).collect();
        fill::clear(
            &mut out,
            &olds,
            self.canvas.plate,
            self.pixels == Pixels::Fine,
        );
        let still = ready.iter().filter(|Ready { at, old, .. }| {
            let told = &self.pieces[*at];
            old.is_in(&out)
                || is_cut(image, &out, &old.mask, old.letters.count())
                || is_other(image, &out, old, [told.outline, told.depth])
        });
        let still = still.map(|ready| (ready.at, Outcome::Unclear));
        let cut = moved
            .iter()
            .filter(|Moved { old, .. }| is_cut(image, &out, &old.mask, old.letters.count()));
        let cut = cut
            .flat_map(|moved| &moved.beside)
            .map(|at| (*at, Outcome::Beside));
        let still: Became = still.chain(cut).collect();
        if !still.is_empty() {
            return Err(still);
        }
        for Moved { old, by, .. } in moved {
            for (x, y) in old.mask.pixels() {
                let to = u32::try_from(i64::from(x) + by).ok();
                if let Some(to) = to.filter(|to| *to < out.width) {
                    *out.at_mut(to, y) = image.at(x, y);
                }
            }
        }
        let (all, seen) = ([0, 0, image.width, image.height], image.seen());
        let mut parts: Vec<Mask> = Vec::with_capacity(ready.len());
        for Ready { at, old, fit, .. } in ready {
            let open = matches!(old.ground, Ground::Clear(_));
            let whole = self.pixels == Pixels::Art || open && nearest.is_some();
            // What stands on a picture ends with it.
            let edge = if open { all } else { seen };
            parts.push(draw(
                &mut out,
                fit,
                old,
                &self.boxes.frames[*at],
                edge,
                whole,
                self.pixels == Pixels::Coarse,
            ));
        }
        if let Some(nearest) = nearest {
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
        let faint = ready.iter().zip(&parts).filter(|(ready, new)| {
            let (new, old) = (contrast(&out, new), contrast(image, &ready.old.letters));
            let is_faint = |new| new < old.unwrap_or(0.0).clamp(0.16, 0.4) * 0.5;
            let mut text = self.texts[ready.at].iter().flat_map(|text| text.chars());
            let least = if text.any(is_wide) { SPOT[0] } else { SPOT[1] };
            ready.fit.em < least || new.is_some_and(is_faint)
        });
        let faint: Became = faint.map(|(ready, _)| (ready.at, Outcome::Faint)).collect();
        if !faint.is_empty() {
            return Err(faint);
        }
        let became = ready.iter().map(|Ready { at, fit, .. }| {
            let tight = fit.em < if self.canvas.coarse { SMALL } else { 7.0 };
            let height = fit.em;
            (*at, Outcome::Set { height, tight })
        });
        Ok((out, became.collect()))
    }
}

/// Where every piece is, what it stands on, and whether its letters go.
pub(crate) struct Boxes {
    frames: Vec<Frame>,
    labels: Vec<Option<Base>>,
    pub goes: Vec<bool>,
}

impl Boxes {
    /// All of them, and none goes yet.
    pub fn of(image: &Image, pieces: &[Piece], labels: Vec<Option<Base>>) -> Self {
        let frame = |piece| Frame::of(piece, image.width, image.height);
        Boxes {
            frames: pieces.iter().map(frame).collect(),
            labels,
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
        let label = boxes.labels[at].as_ref();
        find(image, &pieces[at], label, frame, &going, &staying)
    };
    let going = (0..pieces.len()).filter(|at| boxes.goes[*at]);
    let mut olds: Vec<(usize, Old)> = going.filter_map(|at| Some((at, find(at)?))).collect();
    even(pieces, &mut olds);
    if let ([piece], [frame]) = (pieces, &boxes.frames[..])
        && let Some(all) = alone::title(image, frame, line_height(piece, frame))
        && let Some((at, old)) = olds.pop()
    {
        olds.push((at, alone::whole(image, frame, old, all)));
    }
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

/// A text whose signs are all behind words: no line has nothing else.
pub(crate) fn with_signs(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let is_signs = is_seen(line) && !line.contains(char::is_alphanumeric);
        match lines.last_mut() {
            Some(last) if is_signs => last.push_str(line.trim()),
            _ => lines.push(line.to_owned()),
        }
    }
    lines.join("\n")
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
    /// How wide the old strokes are, and whether they are made of squares.
    stroke: f32,
    is_squared: bool,
    lines: usize,
    is_listed: bool,
}

impl Space {
    /// `list` are the boxes of the other lines of a list this one is in.
    fn of(
        image: &Image,
        pixels: Pixels,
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
        // Letters keep away from what is drawn beside them, but on a map they
        // need every pixel there is.
        let share = if pixels == Pixels::Coarse { 1.0 } else { 0.6 };
        let free = |x: f32, y: f32| free(image, frame, old, (&others, list), (x, y), share);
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
            is_squared: old.is_squared && piece.face != Face::Block,
            lines: piece.text.lines().count().clamp(1, most),
            is_listed: !list.is_empty(),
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
/// `others` are the boxes around it and, once more, those of its list, and
/// `share` is how much of the way to a drawing counts.
fn free(
    image: &Image,
    frame: &Frame,
    old: &Old,
    (others, list): (&[Frame], &[Frame]),
    way: (f32, f32),
    share: f32,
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
            if !inside {
                return (far - frame.height * 0.2 * (1.0 - share)).max(0.0);
            }
            if !same(x as u32, y as u32) {
                return far * share;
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
    let made = piece.face == Face::Pixel || pixels == Pixels::Art && space.is_squared;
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
/// long as it can be read with them and there were no fewer lines before.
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
    let keeps = |fit: &Fit| fit.em >= SMALL && fit.lines.len() <= space.lines;
    if !stack && own.as_ref().is_some_and(keeps) {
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
    // fewer lines leave each more of the place. A paragraph stays as large as
    // what is around it.
    let tall = if shaped.wide { 1.2 } else { 1.0 };
    let unstacked = space.is_stack(piece) && lines.len() < space.lines;
    let fewer = space.lines as f32 / lines.len() as f32;
    let fewer = fewer.clamp(
        1.0,
        match space.lines {
            _ if unstacked => 2.0,
            ..=2 => 1.4,
            _ => 1.1,
        },
    );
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
        let much = if pixels == Pixels::Coarse { 0.6 } else { 0.3 };
        high *= 1.0 + much * (empty - 0.2).clamp(0.0, 0.5);
    }
    // A map in the game is seen from afar.
    let least = if pixels == Pixels::Coarse { 12.0 } else { 0.0 } / size;
    // Where there is room, a line may go a little over its box, and letters
    // that would be too small without it as far as they need.
    let share = match lines.len() {
        // A title keeps to its place.
        _ if unstacked => 0.0,
        // Of those of a list, none has more room than the next.
        count if bold && count == space.lines && (count > 1 || space.is_listed) => {
            0.45 / count as f32
        }
        1 => 0.3,
        _ if title => 0.3,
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
/// them. One that is far smaller than the rest only counts for those it is
/// read with, and only as long as they can still be read.
fn sizes(pieces: &[Piece], blocks: &[usize], ready: &[Ready]) -> Vec<(f32, Option<f32>)> {
    ready
        .iter()
        .map(|this| {
            let alike = ready
                .iter()
                .filter(|other| is_alike(pieces, (this.at, &this.old), (other.at, &other.old)))
                .map(|other| (other.fit.em, other.fit.squares, blocks[other.at]));
            let largest = alike.clone().map(|(em, ..)| em).fold(0.0, f32::max);
            let near = alike.filter(|(em, _, block)| {
                *em >= largest * 0.7 || *em >= SMALL && *block == blocks[this.at]
            });
            let smallest = near.min_by(|a, b| a.0.total_cmp(&b.0));
            smallest.map_or((this.fit.em, this.fit.squares), |(em, squares, _)| {
                (em, squares)
            })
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
