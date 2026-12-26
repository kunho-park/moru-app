//! Pictures with nothing but a title in them, as those over the parts of a
//! quest book. Its letters may be cut out of a plate or have a pattern on them,
//! but all that is drawn is theirs.

use crate::Image;
use crate::colour::{Lab, main_colour, median};
use crate::find::{Old, bands};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::near::{Ground, Near};

/// All that is drawn in a picture, if that is no more than the letters in the
/// one box somebody told, `line` pixels high.
pub(crate) fn title(image: &Image, frame: &Frame, line: f32) -> Option<Mask> {
    let all = Mask::of([0, 0, image.width, image.height], |x, y| {
        image.at(x, y)[3] > 0
    });
    let solid = |at: &usize| image.pixels[*at][3] >= 128;
    let (mut ends, mut count, mut outside) = ([u32::MAX, u32::MAX, 0, 0], 0, 0);
    for at in all.indices().filter(solid) {
        let (x, y) = all.place(at);
        ends = [
            ends[0].min(x),
            ends[1].min(y),
            ends[2].max(x),
            ends[3].max(y),
        ];
        count += 1;
        outside += usize::from(!frame.holds(x, y, line * 0.3));
    }
    let [left, top, right, bottom] = ends;
    // More than a glow or a shadow is a pane the letters stand on.
    let is_pane = all.count() > count * 4;
    if count == 0 || outside * 100 > count || is_pane {
        return None;
    }
    // A sign is full from end to end, and letters leave room between them.
    let area = (right - left + 1) as usize * (bottom - top + 1) as usize;
    (count * 100 <= area * 88 && !is_framed(image, ends)).then_some(all)
}

/// Whether what lies open in the middle is kept from the outside by a frame:
/// one hole nearly as wide as all that is drawn, which is no letter's.
fn is_framed(image: &Image, [left, top, right, bottom]: [u32; 4]) -> bool {
    let holes = Mask::of([left, top, right + 1, bottom + 1], |x, y| {
        image.at(x, y)[3] < 128
    });
    let mut is_framed = false;
    holes.each(|hole| {
        let places = hole.iter().map(|at| holes.place(*at));
        let (mut from, mut to, mut is_closed) = (u32::MAX, 0, true);
        for (x, y) in places {
            (from, to) = (from.min(x), to.max(x));
            is_closed &= x > left && x < right && y > top && y < bottom;
        }
        is_framed |= is_closed && (to - from) * 5 > (right - left) * 3;
    });
    is_framed
}

/// `old` as the title that is `all` of a picture. What is around letters that
/// are cut out of a plate becomes a line around the new ones.
pub(crate) fn whole(image: &Image, frame: &Frame, mut old: Old, all: Mask) -> Old {
    let solid = Mask::of([0, 0, image.width, image.height], |x, y| {
        image.at(x, y)[3] >= 128
    });
    if let Some(plate) = plate(image, &old) {
        old.look.outline = Some((plate, (old.capital * 0.13).max(1.0)));
        old.look.depth = None;
        old.stroke = old.capital * 0.2;
        old.is_squared = false;
    } else if let Some((colour, width)) = line_around(image, &solid)
        && is_theirs(image, &old, colour)
    {
        let line = Lab::of(colour);
        let near = Near::of(image, frame, (image.width + image.height) as f32);
        let inner = (0..width as usize).fold(solid, |inner, _| inner.worn());
        let letters = inner.less(&near.those(|at| near.labs[at].distance(line) < 0.1));
        if let Some(fill) = median(letters.indices().map(|at| near.rgb(at)).collect()) {
            old.look.fill = bands(&near, &letters, frame, fill, None);
            old.look.outline = Some((colour, width));
            let depth = old.look.depth;
            old.look.depth = depth.filter(|side| Lab::of(side.0).distance(line) > 0.1);
            (old.stroke, old.is_squared) = (letters.stroke(), letters.is_of_squares());
            old.letters = letters;
        }
    }
    Old {
        drawing: all.with(vec![false; all.on.len()]),
        mask: all,
        doubt: None,
        ground: Ground::Clear([0; 4]),
        label: None,
        is_alone: true,
        ..old
    }
}

/// The colour around letters that is neither theirs nor that of a line or a
/// shadow somebody found, where it is all around them.
fn plate(image: &Image, old: &Old) -> Option<[u8; 3]> {
    let look = &old.look;
    let sides = [
        look.outline.map(|side| side.0),
        look.depth.map(|side| side.0),
    ];
    let known = look.fill.iter().copied().chain(sides.into_iter().flatten());
    let known: Vec<Lab> = known.map(Lab::of).collect();
    let edge = old.letters.grown(1, |_| true);
    let around = edge.grown(3, |_| true).less(&edge);
    let around = around.pixels().map(|(x, y)| image.at(x, y));
    let around: Vec<[u8; 3]> = around
        .filter_map(|[r, g, b, a]| (a >= 128).then_some([r, g, b]))
        .collect();
    let (plate, _) = main_colour(around.iter().copied())?;
    let main = Lab::of(plate);
    let far = |colour: &[u8; 3]| Lab::of(*colour).distance(main);
    // It may have a pattern.
    let its = around.iter().filter(|colour| far(colour) < 0.15).count();
    let is_known = known.iter().any(|one| one.distance(main) < 0.15);
    (its * 5 > around.len() * 2 && !is_known).then_some(plate)
}

/// The colour all that is drawn ends with, and how wide the line of it is: as
/// far as it goes inwards from the left, the right and above. Below there may
/// be a shadow as well.
fn line_around(image: &Image, solid: &Mask) -> Option<([u8; 3], f32)> {
    let rgb = |(x, y): (u32, u32)| {
        let [r, g, b, _] = image.at(x, y);
        [r, g, b]
    };
    let edge = solid.less(&solid.worn());
    let (colour, _) = main_colour(edge.pixels().map(rgb))?;
    let main = Lab::of(colour);
    let is_line = |at: usize| Lab::of(rgb(solid.place(at))).distance(main) < 0.12;
    let (width, height) = (solid.width, solid.height);
    let ways: [Vec<(usize, isize, usize)>; 3] = [
        (0..height).map(|y| (y * width, 1, width)).collect(),
        (1..=height).map(|y| (y * width - 1, -1, width)).collect(),
        (0..width).map(|x| (x, width as isize, height)).collect(),
    ];
    let mut wide = f32::MAX;
    for lines in ways {
        let (mut ends, mut through) = (Vec::new(), 0);
        for (start, step, count) in lines {
            // How far the line goes on, while there is nothing but it.
            let mut far = Some(0);
            for at in (0..count as isize).map(|n| start.wrapping_add_signed(n * step)) {
                far = match far {
                    _ if !solid.on[at] => {
                        through += usize::from(far.is_some_and(|far| far > 0));
                        Some(0)
                    }
                    Some(far) if is_line(at) => Some(far + 1),
                    Some(far) => {
                        ends.push(far);
                        None
                    }
                    None => None,
                };
            }
        }
        if ends.len() < through * 2 || ends.is_empty() {
            return None;
        }
        let middle = ends.len() / 2;
        wide = wide.min(*ends.select_nth_unstable(middle).1 as f32);
    }
    (wide >= 1.0).then_some((colour, wide))
}

/// Whether a line around all that is drawn is right around the letters, more
/// than the one somebody found there: outside of that there may be a shadow.
fn is_theirs(image: &Image, old: &Old, line: [u8; 3]) -> bool {
    let line = Lab::of(line);
    if old
        .look
        .fill
        .iter()
        .any(|one| Lab::of(*one).distance(line) < 0.1)
    {
        return false;
    }
    let Some((found, wide)) = old.look.outline else {
        return true;
    };
    let edge = old.letters.grown(1, |_| true);
    let ring = edge.grown(wide.round() as usize, |_| true).less(&edge);
    let like = |colour: Lab| {
        let ring = ring.pixels().map(|(x, y)| image.at(x, y));
        let is = |[r, g, b, a]: &[u8; 4]| *a >= 128 && Lab::of([*r, *g, *b]).distance(colour) < 0.1;
        ring.filter(is).count()
    };
    let found = Lab::of(found);
    found.distance(line) < 0.1 || like(found) * 2 < like(line)
}
