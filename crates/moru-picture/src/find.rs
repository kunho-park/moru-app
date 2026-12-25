//! Which pixels are the old letters, and what they looked like. Whoever read
//! the picture says about where and about which colours; the pixels say the
//! rest.

use crate::colour::{Lab, main_colour, median};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::{Image, Piece};

/// What is behind a piece.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ground {
    /// Nothing: the picture is see-through there.
    Clear,
    Flat([u8; 3]),
    Picture,
}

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
    /// How wide its strokes are.
    pub stroke: f32,
}

/// How high one line of a piece's letters is.
pub(crate) fn line_height(piece: &Piece, frame: &Frame) -> f32 {
    let lines = piece.text.lines().count().max(1) as f32;
    frame.height / (lines + (lines - 1.0) * 0.35)
}

const BANDS: usize = 12;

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
    let wide = margin + line * 1.5;
    let in_any = |frames: &[Frame], x, y| frames.iter().any(|other| other.holds(x, y, 0.0));
    let near = Mask::of(frame.bounds(wide, image.width, image.height), |x, y| {
        frame.holds(x, y, margin) && !in_any(going, x, y) && !in_any(staying, x, y)
    });
    let place = |at: usize| {
        let (x, y) = (at % near.width, at / near.width);
        (near.left + x as u32, near.top + y as u32)
    };
    let inside: Vec<bool> = (0..near.on.len())
        .map(|at| {
            let (x, y) = place(at);
            near.on[at] && frame.holds(x, y, (line * 0.15).max(1.0))
        })
        .collect();
    let pixels: Vec<[u8; 4]> = (0..near.on.len())
        .map(|at| {
            let (x, y) = place(at);
            image.at(x, y)
        })
        .collect();
    let labs: Vec<Lab> = pixels
        .iter()
        .map(|[r, g, b, _]| Lab::of([*r, *g, *b]))
        .collect();
    let solid = |at: usize| pixels[at][3] >= 128;
    let rgb = |at: usize| {
        let [r, g, b, _] = pixels[at];
        [r, g, b]
    };

    let around: Vec<usize> = (0..near.on.len())
        .filter(|at| near.on[*at] && !inside[*at])
        .collect();
    let ground = ground(&near, &inside, &around, solid, rgb);
    let behind = match ground {
        Ground::Flat(colour) => Some(Lab::of(colour)),
        _ => None,
    };
    let is_ground = |at: usize| behind.is_some_and(|colour| labs[at].distance(colour) < 0.03);

    let letter = letter_colour(piece, &inside, &labs, |at| solid(at) && !is_ground(at), rgb)?;
    let letters = Lab::of(letter);
    let reach = match behind {
        Some(colour) => (letters.distance(colour) * 0.5).min(0.16),
        None if ground == Ground::Clear => 0.16,
        None => 0.12,
    };
    let like_letters = near.with(
        (0..near.on.len())
            .map(|at| solid(at) && labs[at].distance(letters) < reach)
            .collect(),
    );
    // Letters lie in the box. An arrow beside them or a face behind them
    // may reach into it.
    let own = |part: &[usize]| part.iter().filter(|at| inside[**at]).count() * 5 >= part.len() * 3;
    let known = ground != Ground::Picture;
    let body = near.with(
        (0..near.on.len())
            .map(|at| known && solid(at) && !is_ground(at))
            .collect(),
    );
    // A shadow may lie between this piece and one that goes with it.
    let goes: Vec<bool> = (0..near.on.len())
        .map(|at| {
            let (x, y) = place(at);
            inside[at] || in_any(going, x, y)
        })
        .collect();
    let apart = body
        .parts(|part| {
            let held = part.iter().filter(|at| goes[**at]).count();
            part.iter().any(|at| inside[*at]) && held * 5 >= part.len() * 3
        })
        .and(&near.or(&near.with(goes)).on);
    let core = match known {
        // A letter that touches something else is not a part of its own.
        true => like_letters.and(&apart.or(&near.with(inside.clone())).on),
        false => like_letters.parts(own).and(&near.on),
    };
    if core.count() < 4 {
        return None;
    }
    let sides = sides(
        &core,
        piece,
        line,
        |x, y| near.has(x, y),
        |x, y| {
            let [r, g, b, a] = image.at(x as u32, y as u32);
            let drawn = a >= 128 && Lab::of([r, g, b]).distance(behind.unwrap_or(NOWHERE)) >= 0.03;
            drawn.then_some([r, g, b])
        },
        known,
    );
    let soft = (line / 24.0).round().max(1.0) as usize;
    let outline = sides.outline.map_or(0, |(_, width)| width as usize);
    let drawn = core
        .grown(outline + soft, |at| near.on[at])
        .swept(sides.depth.map_or((0.0, 0.0), |(_, by)| by))
        .and(&near.on);
    let mask = if known {
        // What is left of a letter's edge is neither the letter nor its ground.
        let faint = |at: usize| match behind {
            Some(colour) => labs[at].distance(colour) < 0.15,
            None => !solid(at),
        };
        apart
            .or(&drawn.and(&body.on))
            .grown(soft + 1, |at| near.on[at] && faint(at))
    } else {
        // More of a side's colour next to it is more of the side, or as dark
        // a ground, which comes back as dark.
        let side = sides.depth.map(|(colour, _)| colour);
        let side = side
            .or(sides.outline.map(|(colour, _)| colour))
            .map(Lab::of);
        let more = |at: usize| side.is_some_and(|side| labs[at].distance(side) < 0.1);
        drawn
            .grown((line * 0.3) as usize, |at| near.on[at] && more(at))
            .grown(soft, |at| near.on[at])
    };
    let look = Look {
        fill: bands(&core, frame, letter, |x, y| {
            let [r, g, b, _] = image.at(x, y);
            [r, g, b]
        }),
        outline: sides.outline,
        depth: sides.depth,
    };
    Some(Old {
        capital: capital(&core, frame, line),
        stroke: core.stroke(),
        mask,
        ground,
        look,
    })
}

/// How high the capitals of the first line are: down to where most letters
/// end and only the tails of a few go on.
fn capital(core: &Mask, frame: &Frame, line: f32) -> f32 {
    let mut rows = vec![0usize; line.ceil() as usize + 1];
    for (x, y) in core.pixels() {
        let (_, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
        let row = v + frame.height / 2.0;
        if row >= 0.0
            && let Some(row) = rows.get_mut(row as usize)
        {
            *row += 1;
        }
    }
    let first = rows.iter().position(|count| *count > 0).unwrap_or(0);
    let mut some: Vec<usize> = rows.iter().copied().filter(|count| *count > 0).collect();
    some.sort_unstable();
    let usual = some.get(some.len() / 2).copied().unwrap_or(0);
    let last = rows.iter().rposition(|count| *count * 10 >= usual * 4);
    last.map_or(line, |last| (last + 1 - first.min(last)) as f32)
}

/// As far from every colour as nothing is.
const NOWHERE: Lab = Lab::far();

fn ground(
    near: &Mask,
    inside: &[bool],
    around: &[usize],
    solid: impl Fn(usize) -> bool,
    rgb: impl Fn(usize) -> [u8; 3] + Clone,
) -> Ground {
    let all: Vec<usize> = (0..near.on.len()).filter(|at| near.on[*at]).collect();
    let open = all.iter().filter(|at| !solid(**at)).count();
    if open * 4 > all.len() {
        return Ground::Clear;
    }
    // At the edge of a picture there may be little around a box.
    let some = around.iter().filter(|at| solid(**at)).count() >= 16;
    let from: Vec<usize> = match some {
        true => around.iter().copied().filter(|at| solid(*at)).collect(),
        false => all
            .into_iter()
            .filter(|at| inside[*at] && solid(*at))
            .collect(),
    };
    match main_colour(from.iter().map(|at| rgb(*at))) {
        Some((colour, share)) if share > if some { 0.55 } else { 0.4 } => Ground::Flat(colour),
        _ => Ground::Picture,
    }
}

/// The letters' own colour, as close to the one that was read as there is.
fn letter_colour(
    piece: &Piece,
    inside: &[bool],
    labs: &[Lab],
    may: impl Fn(usize) -> bool,
    rgb: impl Fn(usize) -> [u8; 3] + Clone,
) -> Option<[u8; 3]> {
    let wanted = Lab::of(piece.color.0);
    let all = inside.iter().filter(|inside| **inside).count();
    [0.08, 0.14, 0.2, 0.3].into_iter().find_map(|reach| {
        let close: Vec<usize> = (0..inside.len())
            .filter(|at| inside[*at] && may(*at) && labs[*at].distance(wanted) < reach)
            .collect();
        if close.len() * 25 < all {
            return None;
        }
        Some(main_colour(close.iter().map(|at| rgb(*at)))?.0)
    })
}

/// The colour of the letters in each band of the box, one band when they are
/// all alike.
fn bands(
    core: &Mask,
    frame: &Frame,
    letter: [u8; 3],
    rgb: impl Fn(u32, u32) -> [u8; 3],
) -> Vec<[u8; 3]> {
    let mut found: Vec<Vec<[u8; 3]>> = vec![Vec::new(); BANDS];
    for (x, y) in core.pixels() {
        let (_, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
        let band = ((v / frame.height + 0.5) * BANDS as f32) as usize;
        found[band.min(BANDS - 1)].push(rgb(x, y));
    }
    let few = core.count() / (BANDS * 6);
    let mut last = None;
    let mut bands: Vec<Option<[u8; 3]>> = found
        .into_iter()
        .map(|band| {
            last = match band.len() > few {
                true => median(band),
                false => last,
            };
            last
        })
        .collect();
    let first = bands.iter().flatten().next().copied().unwrap_or(letter);
    let bands: Vec<[u8; 3]> = bands.iter_mut().map(|band| band.unwrap_or(first)).collect();
    let all = median(bands.clone()).unwrap_or(letter);
    let lab = Lab::of(all);
    match bands.iter().all(|band| Lab::of(*band).distance(lab) < 0.04) {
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
fn sides(
    letters: &Mask,
    piece: &Piece,
    line: f32,
    near: impl Fn(i64, i64) -> bool,
    colour: impl Fn(i64, i64) -> Option<[u8; 3]>,
    known: bool,
) -> Sides {
    let rim = letters.grown(3, |_| true);
    let around = rim.pixels().filter_map(|(x, y)| {
        let (x, y) = (i64::from(x), i64::from(y));
        (!letters.has(x, y) && near(x, y))
            .then(|| colour(x, y))
            .flatten()
    });
    let around: Vec<[u8; 3]> = around.collect();
    // The colour that was read, as it is in the picture.
    let real = |read: Option<crate::Colour>| {
        let wanted = Lab::of(read?.0);
        let close = around
            .iter()
            .copied()
            .filter(|colour| Lab::of(*colour).distance(wanted) < 0.22);
        if close.clone().count() * 8 < around.len() {
            return None;
        }
        main_colour(close).map(|(colour, _)| colour)
    };
    let asked = [real(piece.depth), real(piece.outline)];
    let side = match asked[0].or(asked[1]) {
        Some(side) => side,
        // On one colour or none, whatever is there was drawn there.
        None if known => match main_colour(around.iter().copied()) {
            Some((colour, _)) => colour,
            None => return Sides::default(),
        },
        None => return Sides::default(),
    };
    let lab = Lab::of(side);
    let other = asked[1].map(Lab::of);
    let on = |x: i64, y: i64| {
        near(x, y)
            && !letters.has(x, y)
            && colour(x, y).is_some_and(|colour| {
                let here = Lab::of(colour);
                here.distance(lab) < 0.14 || other.is_some_and(|other| here.distance(other) < 0.14)
            })
    };
    let most = (line * 0.4).ceil().max(3.0) as i64;
    // How many of the letters' edge pixels to one side have it `step`
    // pixels further on.
    let shares = |dx: i64, dy: i64| -> Vec<f32> {
        let rim: Vec<(i64, i64)> = letters
            .pixels()
            .map(|(x, y)| (i64::from(x), i64::from(y)))
            .filter(|(x, y)| !letters.has(x + dx, y + dy))
            .collect();
        (1..=most)
            .map(|step| {
                let ends = rim
                    .iter()
                    .map(|(x, y)| (x + dx * step, y + dy * step))
                    .filter(|(x, y)| !letters.has(*x, *y));
                let (hits, all) = ends.fold((0, 0), |(hits, all), (x, y)| {
                    (hits + usize::from(on(x, y)), all + 1)
                });
                hits as f32 / all.max(1) as f32
            })
            .collect()
    };
    let [right, left, down, up] = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(x, y)| shares(x, y));
    // The first pixel is often half letter.
    let soft = |shares: &[f32]| usize::from(shares[0] < 0.5);
    let least: Vec<f32> = (0..most as usize)
        .map(|at| right[at].min(left[at]).min(down[at]).min(up[at]))
        .collect();
    let first = soft(&least);
    let wide = least[first..]
        .iter()
        .take_while(|share| **share >= 0.6)
        .count();
    let after = least.get(first + wide + 1).copied().unwrap_or(0.0);
    // Without an end it is what the letters stand on.
    let outline = if after < 0.4 { wide } else { 0 };
    let longer = |this: &[f32], other: &[f32]| {
        let far = this
            .iter()
            .zip(other)
            .rposition(|(this, other)| *this >= 0.55 && this - other >= 0.3);
        far.map_or(0, |at| (at + 1).saturating_sub(soft(this) + outline))
    };
    let far = |one: &[f32], other: &[f32]| match (longer(one, other), longer(other, one)) {
        (one, other) if one >= other => one as f32,
        (_, other) => -(other as f32),
    };
    let by = (far(&right, &left), far(&down, &up));
    let depth = match by {
        (0.0, 0.0) if !known && piece.depth.is_some() => {
            // It can't be told from what is around it, only that it is there.
            (line >= 14.0).then_some((0.0, (line * 0.1).round().max(1.0)))
        }
        (0.0, 0.0) => None,
        by => Some(by),
    };
    Sides {
        outline: (outline > 0).then(|| (asked[1].unwrap_or(side), outline as f32)),
        depth: depth.map(|by| (side, by)),
    }
}
