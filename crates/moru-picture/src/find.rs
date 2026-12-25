//! Which pixels are the old letters, and what they looked like. Whoever read
//! the picture says about where and about which colours; the pixels say the
//! rest.

use crate::colour::{Lab, main_colour, median};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::near::{Ground, Near};
use crate::{Colour, Image, Piece};

#[derive(Clone, Debug)]
pub(crate) struct Look {
    /// The letters' colours from the top of the box to its bottom.
    pub fill: Vec<[u8; 3]>,
    /// A line around them and how wide it is.
    pub outline: Option<([u8; 3], f32)>,
    /// A shadow or a side, and how far it goes to the right and down.
    pub depth: Option<([u8; 3], (f32, f32))>,
}

pub(crate) struct Old {
    /// Every pixel that goes: the letters with all that is drawn on them.
    pub mask: Mask,
    pub ground: Ground,
    pub look: Look,
    /// How high its capitals are, without what hangs below a line.
    pub capital: f32,
    /// From the top of the first line's to the foot of the last line's.
    pub whole: f32,
    /// How far the middle of that is below the box's.
    pub middle: f32,
    /// How wide its strokes are.
    pub stroke: f32,
}

/// How high one line of a piece's letters is.
pub(crate) fn line_height(piece: &Piece, frame: &Frame) -> f32 {
    let lines = piece.text.lines().count().max(1) as f32;
    frame.height / (lines + (lines - 1.0) * 0.35)
}

const BANDS: usize = 12;

/// Which band of the box a pixel is in, from its top to its bottom.
fn band(frame: &Frame, (x, y): (u32, u32)) -> usize {
    let (_, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
    (((v / frame.height + 0.5) * BANDS as f32) as usize).min(BANDS - 1)
}

/// Find the letters of `piece` in the box `frame`, beside the boxes of
/// lettering that goes as well and of what stays. `None` when nothing in it
/// has the letters' colour.
pub(crate) fn find(
    image: &Image,
    piece: &Piece,
    frame: &Frame,
    going: &[Frame],
    staying: &[Frame],
) -> Option<Old> {
    let line = line_height(piece, frame);
    let margin = (line * 0.4).max(2.0);
    // Wide enough to see that a part of a drawing goes on outside.
    let near = Near::of(image, frame, margin + line * 1.5);
    let (goes, stays) = (near.held_by(going), near.held_by(staying));
    let mine = |at: usize| !stays[at] && (near.beyond[at] <= 0.0 || !goes[at]);
    let close = near.those(|at| near.beyond[at] <= margin && mine(at));
    let inside = near.those(|at| near.beyond[at] <= (line * 0.15).max(1.0) && mine(at));

    let ground = near.ground(piece, frame, line, mine);
    let known = ground != Ground::Picture;
    let behind = ground.colour();
    let around = near.shades(|at| close.on[at] && !inside.on[at]);
    // On a picture, what is like nothing around the box was drawn there.
    let is_ground = near.is(ground);
    let drawn = near.those(|at| {
        near.solid(at)
            && match known {
                true => !is_ground(at),
                false => !around.have(near.labs[at]),
            }
    });
    let may = |at: &usize| near.solid(*at) && (drawn.on[*at] || !known);
    let least = inside.count().div_ceil(25);
    let letter = near.real(piece.color, least, inside.indices().filter(may))?;
    let main = Lab::of(letter);
    let reach = match behind {
        Some(colour) => (main.distance(colour) * 0.5).min(0.16),
        None if known => 0.16,
        None => 0.12,
    };
    let like = near.those(|at| near.solid(at) && near.labs[at].distance(main) < reach);

    let own = own_parts(&drawn, &inside, &goes, &stays);
    let some = match known {
        // A letter that touches something else is not a part of its own.
        true => like.and(&own.or(&inside).on),
        false => own_letters(&like, &inside).and(&close.on),
    };
    if some.count() < 4 {
        return None;
    }
    // A picture may have more in the box that is like nothing around it.
    let apart = match known {
        true => own,
        false => own
            .or(&some)
            .parts(|part| part.iter().any(|at| some.on[*at])),
    };
    let told = [piece.outline, piece.depth].into_iter().flatten();
    let told = near.told(told, inside.indices().filter(may));
    let ends: Vec<Lab> = told.iter().copied().chain(behind).collect();
    let side = |at: usize| {
        let colour = near.labs[at];
        let mut far = told.iter().map(|side| colour.distance(*side));
        far.any(|far| far < 0.1 && far < colour.distance(main))
            || !told.is_empty() && colour.is_mixed(&ends)
    };
    let core = whole(&near, frame, &some, main, reach, behind, |at| {
        drawn.on[at] && !side(at) && (inside.on[at] || apart.on[at])
    });

    // Where a letter ends on its ground, a pixel is part one and part the
    // other, and not a line around it.
    let fill = bands(&near, &core, frame, letter, behind);
    let labs: Vec<Lab> = fill.iter().map(|colour| Lab::of(*colour)).collect();
    let edge = |at: usize| {
        behind.is_some_and(|behind| {
            let mixed = |letter: &Lab| near.labs[at].is_mixed(&[*letter, behind]);
            labs.iter().any(mixed)
        })
    };
    let beside = near.those(|at| {
        let drawn = drawn.on[at] && (apart.on[at] || inside.on[at]) && !edge(at);
        close.on[at] && !core.on[at] && near.solid(at) && (drawn || !known)
    });
    // How much of a pixel is a side, and neither letter nor ground.
    let part = |at: usize, [one, other]: [Lab; 2]| {
        let colour = near.labs[at];
        let (far, side) = match (colour.distance(one), colour.distance(other)) {
            (far, further) if far <= further => (far, one),
            (_, far) => (far, other),
        };
        let mixed = |letter: &Lab| colour.is_mixed(&[*letter, one, other]);
        if !known && (!drawn.on[at] || around.have(side) || !labs.iter().any(mixed)) {
            // What the picture itself has of about that colour is no side.
            return f32::from(u8::from(far < if drawn.on[at] { 0.14 } else { 0.07 }));
        }
        let of = |other: Lab| colour.distance(other) / side.distance(other).max(0.05);
        let part = labs.iter().copied().chain(behind).map(of);
        part.fold(1.0, f32::min) * near.cover(at)
    };
    let sides = sides(&near, &core, &beside, piece, line, known, part);
    let soft = (line / 24.0).round().max(1.0) as usize;
    let outline = sides.outline.map_or(0.0, |(_, width)| width).ceil() as usize;
    let over = core
        .grown(outline + soft, |at| close.on[at])
        .swept(sides.depth.map_or((0.0, 0.0), |(_, by)| by))
        .and(&close.on);
    let mask = if known {
        // What is left at the edge is nearly its ground, with a little of a
        // letter or its side in it.
        let looks = [sides.outline.map(|(c, _)| c), sides.depth.map(|(c, _)| c)];
        let looks = looks.into_iter().flatten().map(Lab::of);
        let looks: Vec<Lab> = labs.iter().copied().chain(looks).collect();
        // Past the end of a label there is something else.
        let joined = over.and(&drawn.on);
        let joined = joined.parts(|part| part.iter().any(|at| core.on[*at]));
        let faint = |at: usize| match behind {
            Some(colour) => {
                let here = near.labs[at];
                let mixed = |look: &Lab| here.is_mixed(&[*look, colour]);
                here.distance(colour) < 0.15 && looks.iter().any(mixed)
            }
            None => !near.solid(at),
        };
        apart
            .or(&joined)
            .grown(soft + 1, |at| close.on[at] && faint(at))
    } else {
        // What is joined to the letters and like nothing around them was
        // drawn on them. More of a side's colour is more of the side, or as
        // dark a ground, which comes back as dark.
        let colour = sides.depth.map(|(colour, _)| colour);
        let colour = colour.or(sides.outline.map(|(colour, _)| colour));
        let colour = colour.map(Lab::of);
        let more = |at: usize| {
            drawn.on[at] || colour.is_some_and(|colour| near.labs[at].distance(colour) < 0.1)
        };
        apart
            .or(&over)
            .grown((line * 0.3) as usize, |at| close.on[at] && more(at))
            .grown(soft, |at| close.on[at])
            .and(&near.those(|at| !near.is_open(at)).on)
    };
    let [capital, whole, middle] = heights(&core, frame, line);
    Some(Old {
        capital,
        whole,
        middle,
        stroke: core.stroke(),
        mask,
        ground,
        look: Look {
            fill,
            outline: sides.outline,
            depth: sides.depth,
        },
    })
}

/// The parts of what is drawn that lie in the box, or in it and in those of
/// lettering that goes as well: a shadow may lie between two pieces. An arrow
/// beside the letters or a face behind them may only reach into it.
fn own_parts(drawn: &Mask, inside: &Mask, goes: &[bool], stays: &[bool]) -> Mask {
    let mut own = drawn.with(vec![false; drawn.on.len()]);
    drawn.each(|part| {
        let count = |yes: &dyn Fn(usize) -> bool| part.iter().filter(|at| yes(**at)).count();
        let held = count(&|at| inside.on[at] || goes[at]);
        if held * 5 < part.len() * 3 || count(&|at| inside.on[at]) == 0 {
            return;
        }
        // Lettering that stays may be joined to this, and is cut off there.
        let cut = count(&|at| stays[at]) * 4 >= part.len();
        for at in part {
            own.on[*at] = !cut || !stays[*at];
        }
    });
    own
}

/// The letters among all that has their colour in a picture that may have it
/// elsewhere too.
fn own_letters(like: &Mask, inside: &Mask) -> Mask {
    let own = like.parts(|part| {
        let held = part.iter().filter(|at| inside.on[**at]).count();
        held * 5 >= part.len() * 3
    });
    // Where a letter touches something of its colour, it still is as thin as
    // the others.
    let stroke = own.stroke();
    let rest = like.and(&inside.on).less(&own);
    own.or(&rest.parts(|part| rest.stroke_of(part.iter().copied()) < stroke * 1.4))
}

/// All of the letters `some` is most of. Their colour may change from the top
/// of the box to its bottom, by and by or at once, as far as `may` lets it.
fn whole(
    near: &Near,
    frame: &Frame,
    some: &Mask,
    main: Lab,
    reach: f32,
    behind: Option<Lab>,
    may: impl Fn(usize) -> bool,
) -> Mask {
    // A line under the letters is not joined to them.
    let joined = near.those(|at| some.on[at] || may(at));
    let joined = joined.parts(|part| part.iter().any(|at| some.on[*at]));
    let mut cells: Vec<Vec<usize>> = vec![Vec::new(); BANDS];
    for at in joined.indices() {
        cells[band(frame, near.place(at))].push(at);
    }
    let count = |band: usize, colour: Lab, reach: f32| {
        let cell = cells[band].iter();
        cell.filter(|at| near.labs[**at].distance(colour) < reach)
            .count()
    };
    let start = (0..BANDS)
        .max_by_key(|band| count(*band, main, reach))
        .unwrap_or(0);
    // The one colour most of a band has.
    let one = |band: usize| {
        let pure = purest(near, cells[band].clone(), behind);
        let (colour, share) = main_colour(pure.iter().map(|at| near.rgb(*at)))?;
        (share > 0.5).then(|| Lab::of(colour))
    };
    let mut colours = [main; BANDS];
    let ways: [Vec<usize>; 2] = [(0..start).rev().collect(), (start + 1..BANDS).collect()];
    for mut way in ways {
        // There may be fewer rows than bands.
        way.retain(|band| !cells[*band].is_empty());
        let mut last = main;
        for (at, &band) in way.iter().enumerate() {
            if count(band, last, reach) * 3 < cells[band].len()
                && let Some(new) = one(band)
                // One band alone is an edge, and what is there where most of
                // the letters are is drawn around them.
                && way.get(at + 1).and_then(|next| one(*next)).is_some_and(|next| next.distance(new) < reach)
                && count(start, new, 0.1) * 10 < cells[start].len()
            {
                last = new;
            }
            colours[band] = last;
        }
    }
    near.those(|at| {
        let band = band(frame, near.place(at));
        let mut colours = colours[band.saturating_sub(1)..(band + 2).min(BANDS)].iter();
        joined.on[at] && colours.any(|colour| near.labs[at].distance(*colour) < reach)
    })
    .or(some)
}

/// Without the half of some pixels that is most like what is behind them:
/// where a letter begins or ends, a pixel is only part letter.
fn purest(near: &Near, mut some: Vec<usize>, behind: Option<Lab>) -> Vec<usize> {
    if let Some(behind) = behind {
        let far = |at: usize| near.labs[at].distance(behind);
        some.sort_by(|a, b| far(*b).total_cmp(&far(*a)));
        some.truncate(some.len().div_ceil(2));
    }
    some
}

/// How high the capitals of the first line are, how high all lines together,
/// and how far the middle of those is below that of the box. A line reaches
/// down to where most letters end and only the tails of a few go on.
fn heights(core: &Mask, frame: &Frame, line: f32) -> [f32; 3] {
    let mut rows = vec![0usize; frame.height.ceil() as usize];
    for (x, y) in core.pixels() {
        let (_, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
        let row = v + frame.height / 2.0;
        if row >= 0.0
            && let Some(row) = rows.get_mut(row as usize)
        {
            *row += 1;
        }
    }
    let some = |count: &usize| *count > 0;
    let (Some(first), Some(last)) = (rows.iter().position(some), rows.iter().rposition(some))
    else {
        return [line, frame.height, 0.0];
    };
    let high = line.ceil() as usize;
    let foot = |from: usize, to: usize| {
        let mut usual: Vec<usize> = rows[from..to].iter().copied().filter(some).collect();
        usual.sort_unstable();
        let usual = usual[usual.len() / 2];
        let foot = rows[from..to]
            .iter()
            .rposition(|count| *count * 10 >= usual * 4);
        from + foot.map_or(to - from, |foot| foot + 1)
    };
    let capital = foot(first, (first + high).min(rows.len())) - first;
    let bottom = foot((last + 1).saturating_sub(high), last + 1);
    let middle = (first + bottom) as f32 / 2.0 - frame.height / 2.0;
    [capital as f32, (bottom - first) as f32, middle]
}

/// The colour of the letters in each band of the box, one band when they are
/// all alike.
fn bands(
    near: &Near,
    core: &Mask,
    frame: &Frame,
    letter: [u8; 3],
    behind: Option<Lab>,
) -> Vec<[u8; 3]> {
    let mut found: Vec<Vec<usize>> = vec![Vec::new(); BANDS];
    for at in core.indices() {
        let (x, y) = near.place(at);
        let (column, row) = (i64::from(x), i64::from(y));
        if core.has(column, row - 1) && core.has(column, row + 1) {
            found[band(frame, (x, y))].push(at);
        }
    }
    let few = core.count() / (BANDS * 8);
    let mut last = None;
    let mut bands: Vec<Option<[u8; 3]>> = found
        .into_iter()
        .map(|band| {
            if band.len() > few {
                let pure = purest(near, band, behind);
                last = median(pure.iter().map(|at| near.rgb(*at)).collect());
            }
            last
        })
        .collect();
    let first = bands.iter().flatten().next().copied().unwrap_or(letter);
    let bands: Vec<[u8; 3]> = bands.iter_mut().map(|band| band.unwrap_or(first)).collect();
    let all = median(bands.clone()).unwrap_or(letter);
    let lab = Lab::of(all);
    match bands.iter().all(|band| Lab::of(*band).distance(lab) < 0.05) {
        true => vec![all],
        false => bands,
    }
}

/// What is drawn on the letters' sides.
#[derive(Clone, Copy, Debug, Default)]
struct Sides {
    outline: Option<([u8; 3], f32)>,
    depth: Option<([u8; 3], (f32, f32))>,
}

/// A line around letters reaches as far to every side, and a shadow further
/// to one than to the other. What a dark picture adds is the same both ways.
/// `beside` is all that may be either, which on a `known` ground is all that
/// was drawn there, and `part` says how much of a pixel has their colours.
fn sides(
    near: &Near,
    letters: &Mask,
    beside: &Mask,
    piece: &Piece,
    line: f32,
    known: bool,
    part: impl Fn(usize, [Lab; 2]) -> f32,
) -> Sides {
    let rim = letters.grown((line * 0.25).max(3.0) as usize, |at| beside.on[at]);
    let around = rim.and(&beside.on);
    let least = around.count().div_ceil(20);
    // The colour that was read, as it is in the picture.
    let real = |read: Option<Colour>| {
        let read = read?;
        let real = near.real(read, least, around.indices());
        // It may be too thin to show it anywhere.
        real.or(known.then_some(read.0))
    };
    let asked = [real(piece.depth), real(piece.outline)];
    let side = match asked[0].or(asked[1]) {
        Some(side) => side,
        // On one colour or none, whatever is there was drawn there.
        None if known => match main_colour(around.indices().map(|at| near.rgb(at))) {
            Some((colour, _)) => colour,
            None => return Sides::default(),
        },
        None => return Sides::default(),
    };
    let labs = asked.map(|colour| Lab::of(colour.unwrap_or(side)));
    let most = (line * 0.4).ceil().max(3.0) as i64;
    // How far it goes on from each of the letters' edge pixels to one side.
    // Where another letter comes before it ends, or it has no end, nothing
    // tells how far.
    let far = |(dx, dy): (i64, i64)| -> Vec<f32> {
        let (mut ends, mut all) = (Vec::new(), 0);
        for (x, y) in letters.pixels() {
            let (x, y) = (i64::from(x), i64::from(y));
            if letters.has(x + dx, y + dy) {
                continue;
            }
            all += 1;
            let mut far = 0.0;
            for step in 1..=most {
                let (x, y) = (x + dx * step, y + dy * step);
                if letters.has(x, y) {
                    break;
                }
                let at = beside.index(x, y).filter(|at| beside.on[*at]);
                let much = at.map_or(0.0, |at| part(at, labs));
                far += much;
                // The first pixel may be more of the letter than of its side.
                if much < 0.5 && step > 1 {
                    ends.push(far);
                    break;
                }
            }
        }
        if ends.len() * 5 < all {
            ends.clear();
        }
        ends.sort_by(f32::total_cmp);
        ends
    };
    let ways = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(far);
    let usual = |way: &[f32]| way.get(way.len() / 2).copied().unwrap_or(0.0);
    let outline = match known || piece.outline.is_some() {
        true => ways.iter().map(|way| usual(way)).fold(f32::MAX, f32::min),
        false => 0.0,
    };
    let by = |one: &[f32], other: &[f32]| {
        let (far, less) = (usual(one), usual(other));
        // A picture may have its colour here and there, but as often to one
        // side as to the other.
        let share = |way: &[f32]| {
            let beyond = way.iter().filter(|end| **end > (far + less) / 2.0);
            beyond.count() as f32 / way.len().max(1) as f32
        };
        match (far - less).abs() >= 0.4 && (share(one) - share(other)).abs() >= 0.3 {
            true => far - less,
            false => 0.0,
        }
    };
    let by = (by(&ways[0], &ways[1]), by(&ways[2], &ways[3]));
    Sides {
        outline: (outline >= 0.4).then(|| (asked[1].unwrap_or(side), outline)),
        depth: (by != (0.0, 0.0)).then_some((side, by)),
    }
}
