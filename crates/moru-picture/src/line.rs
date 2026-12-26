//! Lines of which only a part gets shorter. What is beside new words moves up to
//! them, and a name that stays does so with the pixels it has.

use crate::Image;
use crate::block::in_line;
use crate::draw::Fit;
use crate::find::Old;
use crate::frame::Frame;
use crate::near::Ground;
use crate::{Piece, Role};

/// What stays in a line and moves.
pub(crate) struct Moved {
    pub old: Old,
    /// How many pixels to the right.
    pub by: i64,
    /// The pieces beside it that are set anew.
    pub beside: Vec<usize>,
}

/// A piece of a line as it was, and what it becomes if it is set anew.
pub(crate) struct Part<'a> {
    pub old: &'a Old,
    pub frame: &'a Frame,
    pub fit: Option<&'a Fit>,
}

impl Part<'_> {
    /// Where its letters began and ended, and where they do now.
    fn ends(&self) -> Option<[(f32, f32); 2]> {
        let mut columns = self.old.letters.pixels().map(|(x, _)| x);
        let first = columns.next()?;
        let (from, to) = columns.fold((first, first), |(from, to), x| (from.min(x), to.max(x)));
        let old = (from as f32, to as f32 + 1.0);
        let side = self.old.look.depth.map_or(0.0, |(_, (dx, _))| dx / 2.0);
        let new = self.fit.map(|fit| {
            let (from, to) = fit.ends();
            (self.frame.x - side + from, self.frame.x - side + to)
        });
        Some([old, new.unwrap_or(old)])
    }
}

/// How far each part of a line has to move to the right to be as close to the
/// next as it was.
pub(crate) enum Close {
    /// They are.
    Is,
    By(Vec<f32>),
    /// They are on a picture or on different things, or something else is
    /// between them.
    Unsure,
}

pub(crate) fn close(image: &Image, parts: &[Part<'_>]) -> Close {
    let ends: Option<Vec<_>> = parts.iter().map(Part::ends).collect();
    let Some(ends) = ends else {
        return Close::Unsure;
    };
    let [[(left, _), _], .., [(_, right), _]] = ends[..] else {
        return Close::Is;
    };
    let mut at = left;
    let mut by = Vec::with_capacity(parts.len());
    for (n, [(from, _), (new, end)]) in ends.iter().enumerate() {
        if n > 0 {
            at += from - ends[n - 1][0].1;
        }
        by.push(at - new);
        at += end - new;
    }
    let (rest, high) = (right - at, parts[0].old.capital);
    if rest < high * 0.3 {
        return Close::Is;
    }
    if !is_sure(image, parts, (left as u32, right as u32)) {
        return Close::Unsure;
    }
    // One in the middle of the picture stays there, and others go on beginning
    // where they did.
    let is_middle = (left + right - image.width as f32).abs() < image.width as f32 * 0.06;
    let before = if is_middle { rest / 2.0 } else { 0.0 };
    Close::By(by.into_iter().map(|by| by + before).collect())
}

/// Whether there is nothing in a line but its parts and one ground for all.
fn is_sure(image: &Image, parts: &[Part<'_>], (left, right): (u32, u32)) -> bool {
    let ground = parts[0].old.ground;
    let is_one = |part: &Part| match (part.old.ground, ground) {
        _ if part.old.doubt.is_some() => false,
        (Ground::Clear(_), Ground::Clear(_)) => true,
        (one, other) => one == other && one != Ground::Picture,
    };
    if !parts.iter().all(is_one) {
        return false;
    }
    let masks = || parts.iter().map(|part| &part.old.mask);
    let rows = masks().flat_map(|mask| mask.pixels().map(|(_, y)| y));
    let (top, bottom) = rows.fold((u32::MAX, 0), |(top, bottom), y| {
        (top.min(y), bottom.max(y))
    });
    let is_free = |x: u32, y: u32| {
        let here = image.at(x, y);
        match ground {
            Ground::Flat(colour) => here.iter().zip(colour).all(|(a, b)| a.abs_diff(b) < 12),
            _ => here[3] < 32,
        }
    };
    let taken = |x: u32, y: u32| masks().any(|mask| mask.has(x.into(), y.into()));
    let mut line = (top..=bottom).flat_map(|y| (left..right).map(move |x| (x, y)));
    line.all(|(x, y)| taken(x, y) || is_free(x, y))
}

/// The pieces of the line the one at `at` is in, from left to right: those side
/// by side of which one stays, or that differ in their colour.
pub(crate) fn of(pieces: &[Piece], frames: &[Frame], stays: &[bool], at: usize) -> Vec<usize> {
    let is_next = |one: usize, other: usize| {
        let (a, b) = (&pieces[one], &pieces[other]);
        let is_part = |piece: &Piece| piece.role != Role::Unsure && piece.text.lines().count() < 2;
        let differ = stays[one] || stays[other] || a.color != b.color;
        is_part(a) && is_part(b) && differ && in_line(&frames[one], &frames[other])
    };
    let mut line = vec![at];
    while let Some(next) = (0..pieces.len())
        .find(|next| !line.contains(next) && line.iter().any(|one| is_next(*one, *next)))
    {
        line.push(next);
    }
    line.sort_by(|a, b| frames[*a].x.total_cmp(&frames[*b].x));
    line
}
