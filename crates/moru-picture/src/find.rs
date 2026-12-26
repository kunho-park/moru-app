//! Which pixels are the old letters, and what they looked like. Whoever read
//! the picture says about where and about which colours; the pixels say the
//! rest.

use crate::art::{Colours, own_letters};
use crate::colour::{Lab, main_colour, median};
use crate::doubt::{Doubt, Found};
use crate::frame::Frame;
use crate::label::{Base, count};
use crate::mask::Mask;
use crate::near::{Ground, Near};
use crate::view::View;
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
    /// What is drawn beside them on a picture and has nothing to do with them.
    pub drawing: Mask,
    /// The letters alone, as far as they have the colours they are set in.
    pub letters: Mask,
    /// What speaks against taking them out.
    pub doubt: Option<Doubt>,
    pub ground: Ground,
    /// What they stand on, where that is known on a picture.
    pub label: Option<Base>,
    pub look: Look,
    /// How high its capitals are, without what hangs below a line.
    pub capital: f32,
    /// From the top of the first line's to the foot of the last line's.
    pub whole: f32,
    /// How far the middle of that is below the box's.
    pub middle: f32,
    /// How wide its strokes are.
    pub stroke: f32,
    /// How high its letters are one by one, as a line of them may be bent.
    pub tall: f32,
    /// Whether they are made of squares.
    pub is_squared: bool,
    /// Whether nothing else is drawn in the picture.
    pub is_alone: bool,
}

impl Old {
    /// Whether much of a picture still has the letters' colours where they
    /// were.
    pub fn is_in(&self, image: &Image) -> bool {
        let fill: Vec<Lab> = self.look.fill.iter().map(|one| Lab::of(*one)).collect();
        let is_like = |(x, y): &(u32, u32)| {
            let [r, g, b, a] = image.at(*x, *y);
            let here = Lab::of([r, g, b]);
            a >= 128 && fill.iter().any(|one| one.distance(here) < 0.08)
        };
        let still = self.letters.pixels().filter(is_like).count();
        still * 5 > self.letters.count()
    }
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

/// How far around a box its letters may go, in one of lines that high.
fn margin(line: f32) -> f32 {
    (line * 0.4).max(2.0)
}

/// How far around a box is looked: far enough to see that a part of a drawing
/// goes on outside.
pub(crate) fn reach(line: f32) -> f32 {
    margin(line) + line * 1.5
}

/// How many pixels are looked at for all pieces of a picture together. Boxes
/// that lie over each other again and again are none somebody read.
pub(crate) fn enough(image: &Image) -> usize {
    (image.pixels.len() * 8).min(1 << 26) + (1 << 22)
}

/// Find the letters of `piece` in the box `frame`, beside the boxes of
/// lettering that goes as well and of what stays. `None` when nothing in it
/// has the letters' colour. `label` is what they stand on, if it is known.
pub(crate) fn find(
    image: &Image,
    piece: &Piece,
    label: Option<&Base>,
    frame: &Frame,
    going: &[Frame],
    staying: &[Frame],
) -> Option<Old> {
    let line = line_height(piece, frame);
    let bounds = frame.bounds(reach(line), image.width, image.height);
    let Some(view) = View::of(image, bounds, line) else {
        return look(image, piece, label, frame, going, staying);
    };
    let (going, staying) = (view.frames(going), view.frames(staying));
    let old = look(
        &view.image,
        piece,
        label,
        &view.frame(frame),
        &going,
        &staying,
    )?;
    Some(view.whole(old))
}

fn look(
    image: &Image,
    piece: &Piece,
    label: Option<&Base>,
    frame: &Frame,
    going: &[Frame],
    staying: &[Frame],
) -> Option<Old> {
    let line = line_height(piece, frame);
    let margin = margin(line);
    let near = Near::of(image, frame, reach(line));
    let (goes, stays) = (near.held_by(going), near.held_by(staying));
    let mine = |at: usize| !stays[at] && (near.beyond[at] <= 0.0 || !goes[at]);
    let close = near.those(|at| near.beyond[at] <= margin && mine(at));
    let inside = near.those(|at| near.beyond[at] <= (line * 0.15).max(1.0) && mine(at));

    let on_it = |colour: Lab| label.is_some_and(|label| label.has(colour));
    let is_label = |at: usize| label.is_some_and(|label| label.has(near.labs[at]));
    // What is around a label is not behind the letters on it.
    let ground = match near.ground(piece, frame, line, mine) {
        ground if label.is_some() && !ground.colour().is_some_and(on_it) => Ground::Picture,
        ground => ground,
    };
    let known = ground != Ground::Picture;
    let behind = ground.colour();
    let around = near.shades(|at| close.on[at] && !inside.on[at]);
    let is_ground = near.is(ground);
    let least = inside.count().div_ceil(25);
    let solid = inside.indices().filter(|at| near.solid(*at));
    let read = [piece.outline, piece.depth].into_iter().flatten();
    let art = match known {
        true => None,
        false => {
            let letter = Lab::of(near.real(piece.color, least, solid.clone())?);
            let told = near.told(read.clone(), solid.clone());
            let colours = Colours::of(&near, frame, letter, &told, mine);
            colours.map(|colours| {
                let mut art = colours.drawn(&near, line, (letter, &told), &inside);
                // A ribbon may have a colour of its own as well.
                let is_base = |at| label.is_some_and(|label| label.is_mostly(near.labs[at]));
                art.letters = near.those(|at| art.letters.on[at] && !is_base(at));
                art
            })
        }
    };
    let drawn = match &art {
        Some(art) => art.letters.or(&art.other),
        // On a picture, what is like nothing around the box was drawn there.
        None => near.those(|at| {
            near.solid(at)
                && match known {
                    true => !is_ground(at),
                    false => !around.have(near.labs[at]) && !is_label(at),
                }
        }),
    };
    let solid = solid.filter(|at| drawn.on[*at] || !known);
    let letter = near.real(piece.color, least, solid.clone())?;
    let main = Lab::of(letter);
    let reach = match behind {
        Some(colour) => (main.distance(colour) * 0.5).min(0.16),
        None if known => 0.16,
        None => 0.12,
    };
    let like = near.those(|at| near.solid(at) && near.labs[at].distance(main) < reach);

    let own = match &art {
        Some(art) => art.letters.clone(),
        None => own_parts(&drawn, &inside, &goes, &stays),
    };
    let some = like.and(&own.on);
    let some = match art {
        Some(_) => some,
        // A letter that touches something else is not a part of its own.
        None => {
            let letters = own_letters(&near, &like, &inside, &near.those(|_| false));
            match known {
                true => some.or(&letters),
                false => letters.and(&close.on),
            }
        }
    };
    let some = match label {
        Some(label) if !known && art.is_none() => some.less(&label.rim(&near, frame, &some)),
        _ => some,
    };
    if some.count() < 4 {
        return None;
    }
    // A picture may have more in the box that is like nothing around it.
    let apart = match known || art.is_some() {
        true => own.clone(),
        false => own
            .or(&some)
            .parts(|part| part.iter().any(|at| some.on[*at])),
    };
    let told = near.told(read.clone(), solid);
    let ends: Vec<Lab> = told.iter().copied().chain(behind).collect();
    let side = |at: usize| {
        let colour = near.labs[at];
        let mut far = told.iter().map(|side| colour.distance(*side));
        far.any(|far| far < 0.1 && far < colour.distance(main))
            || !told.is_empty() && colour.is_mixed(&ends)
    };
    let core = match &art {
        Some(art) => art.letters.clone(),
        None => whole(&near, frame, [&some, &own], (main, reach), behind, |at| {
            drawn.on[at] && !side(at) && (inside.on[at] || apart.on[at])
        }),
    };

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
    // A shadow may be a darker shade of the letters, just what is between them
    // and a dark ground.
    let read: Vec<Lab> = read.map(|colour| Lab::of(colour.0)).collect();
    let shadow = |at: usize| read.iter().any(|side| near.labs[at].distance(*side) < 0.08);
    let beside = near.those(|at| {
        let drawn = drawn.on[at] && (apart.on[at] || inside.on[at]) && (shadow(at) || !edge(at));
        let may = match &art {
            Some(art) => !art.other.on[at],
            None => drawn || !known,
        };
        close.on[at] && !core.on[at] && near.solid(at) && may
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
    let behind_them = frame.is_level().then(|| games_shadow(&near, &core, letter));
    let behind_them = behind_them.flatten();
    let sides = match &behind_them {
        Some((colour, by, _)) => Sides {
            outline: None,
            depth: Some((*colour, (*by, *by))),
        },
        None => sides,
    };
    let soft = match art {
        Some(_) => 0,
        None => (line / 24.0).round().max(1.0) as usize,
    };
    let outline = sides.outline.map_or(0.0, |(_, width)| width);
    let around = (outline + soft as f32).round() as usize;
    let (dx, dy) = sides.depth.map_or((0.0, 0.0), |(_, by)| by);
    let over = core
        .grown(around, |at| close.on[at])
        .swept((dx, dy))
        .and(&close.on);
    let (mask, drawing) = if let Some(art) = art {
        // A slanted side may reach a pixel further where a letter turns.
        let slanted = sides
            .depth
            .is_some_and(|(_, (dx, dy))| dx != 0.0 && dy != 0.0);
        let looks = [sides.outline.map(|(c, _)| c), sides.depth.map(|(c, _)| c)];
        let looks: Vec<Lab> = looks.into_iter().flatten().map(Lab::of).collect();
        let side = |at: usize| {
            looks
                .iter()
                .any(|look| near.labs[at].distance(*look) < 0.03)
        };
        let more = |at: usize| close.on[at] && side(at) && !art.other.on[at];
        // A letter goes whole, even when its box is far too small.
        let mask = art.letters.or(&over).less(&art.other);
        (mask.grown(slanted.into(), more), art.other)
    } else if known {
        // What is left at the edge is nearly its ground, with a little of a
        // letter or its side in it.
        let looks = [sides.outline.map(|(c, _)| c), sides.depth.map(|(c, _)| c)];
        let looks = looks.into_iter().flatten().map(Lab::of);
        let looks: Vec<Lab> = labs.iter().copied().chain(looks).collect();
        // Past the end of a label there is something else, which goes on
        // further out than a letter's sides. Where a letter ends on a
        // drawing, a little further on there still is a part of it.
        let own: Vec<Lab> = looks.iter().copied().chain(behind).collect();
        let odd = |at: usize| drawn.on[at] && !apart.on[at] && !near.labs[at].is_mixed(&own);
        let past = over.grown(1, odd).less(&over);
        let sides = around + dx.abs().max(dy.abs()).ceil() as usize;
        let past = past.grown(sides, |at| over.on[at] && odd(at));
        let joined = over.and(&drawn.on).less(&past);
        let joined = joined.grown(2, |at| drawn.on[at] && inside.on[at] && edge(at));
        let joined = joined.parts(|part| part.iter().any(|at| core.on[*at]));
        let faint = |at: usize| match behind {
            Some(colour) => {
                let here = near.labs[at];
                let mixed = |look: &Lab| here.is_mixed(&[*look, colour]);
                here.distance(colour) < 0.15 && looks.iter().any(mixed)
            }
            None => !near.is_open(at) && !near.solid(at),
        };
        // A line drawn under the words in a colour of its own is none of
        // theirs, though a tail may touch it. A pattern may go across them.
        let is_own = |at: usize| {
            let here = near.labs[at];
            here.is_mixed(&own) || own.iter().any(|colour| here.distance(*colour) < 0.12)
        };
        let rows = core
            .pixels()
            .map(|(x, y)| frame.upright(x as f32, y as f32).1);
        let foot = rows.fold(f32::MIN, f32::max) - line * 0.3;
        let under = near.those(|at| drawn.on[at] && near.solid(at) && !is_own(at));
        let under = under.parts(|part| {
            let [left, top, right, bottom] = near.ends(part, frame);
            right - left > line * 3.0 && bottom - top < line * 0.4 && top > foot
        });
        // A blurred shadow or a glow gets weaker until nothing is seen of it.
        let shows = |at: usize| faint(at) && (behind.is_none() || !is_ground(at));
        let much = |at: usize| match behind {
            Some(colour) => near.labs[at].distance(colour),
            None => near.cover(at),
        };
        let mask = apart
            .or(&joined)
            .grown(soft + 1, |at| close.on[at] && faint(at))
            .grown_from(line as usize, |from, at| {
                close.on[at] && shows(at) && much(at) <= much(from)
            })
            .less(&under);
        (mask, near.those(|_| false))
    } else {
        // What is joined to the letters and like nothing around them was
        // drawn on them. More of a side's colour is more of the side, or as
        // dark a ground, which comes back as dark. The game's shadow is known
        // to the last pixel.
        let colour = sides.depth.map(|(colour, _)| colour);
        let colour = colour.or(sides.outline.map(|(colour, _)| colour));
        let colour = colour.filter(|_| behind_them.is_none()).map(Lab::of);
        let more = |at: usize| {
            own.on[at] || colour.is_some_and(|colour| near.labs[at].distance(colour) < 0.1)
        };
        // A drawing beside the letters is none of theirs, though it may have
        // their colour. A crumb of theirs lies close to them.
        let theirs = apart.or(&core);
        let away = |part: &[usize]| {
            let close = part.iter().filter(|at| over.on[**at]).count();
            close * 2 < part.len() && !part.iter().any(|at| theirs.on[*at])
        };
        let drawing = drawn.parts(away);
        let other = drawing.or(&like.less(&theirs).parts(away));
        let may = |at: usize| close.on[at] && !other.on[at] && !near.is_open(at);
        let mask = apart.or(&over).less(&other);
        let mask = mask
            .grown((line * 0.3) as usize, |at| may(at) && more(at))
            .grown(soft, may)
            .and(&near.those(|at| !near.is_open(at)).on);
        // Right beside a letter on a label, what is not the label is the
        // letter's edge, though its rim may have that colour too.
        let is_edge = |at: usize| may(at) && near.solid(at) && !is_label(at);
        let mask = match label {
            Some(_) => mask.or(&core.grown(2, is_edge)),
            None => mask,
        };
        // A pixel of an odd colour is no drawing.
        let some = (line * 0.3).powi(2).max(4.0) as usize;
        (mask, drawing.parts(|part| part.len() >= some))
    };
    let (mask, drawing) = match behind_them {
        Some((_, _, shadow)) => (mask.or(&shadow), drawing.less(&shadow)),
        None => (mask, drawing),
    };
    let letters = count(piece);
    // The letters of the next line may stick out of their box.
    let going: Vec<Frame> = going
        .iter()
        .map(|other| other.sized(other.width + line * 0.6, other.height + line * 0.6))
        .collect();
    let goes_too = near.held_by(&going);
    let [capital, whole, middle] = heights(&core, frame, line, letters);
    let stroke = core.stroke();
    let found = [sides.outline.map(|(c, _)| c), sides.depth.map(|(c, _)| c)];
    let found = found.into_iter().flatten().map(Lab::of);
    let doubt = Found {
        near: &near,
        frame,
        line,
        count: letters,
        capital,
        rows: (middle - whole / 2.0, middle + whole / 2.0),
        stroke,
        letters: &core,
        with_sides: &over,
        mask: &mask,
        rest: &near.those(|at| drawn.on[at] && !mask.on[at] && mine(at)),
        goes: &goes_too,
        fill: labs,
        sides: told.iter().copied().chain(found).collect(),
        is_known: known,
        behind,
    };
    let doubt = doubt.doubt();
    let mut tall = Vec::new();
    core.each(|part| {
        let [_, top, _, bottom] = near.ends(part, frame);
        tall.extend(Some(bottom - top).filter(|high| *high > capital * 0.5));
    });
    tall.sort_by(f32::total_cmp);
    Some(Old {
        capital,
        whole,
        middle,
        stroke,
        tall: tall.get(tall.len() / 2).copied().unwrap_or(capital),
        is_squared: core.is_of_squares(),
        is_alone: false,
        letters: core,
        doubt,
        mask,
        drawing,
        ground,
        label: label.filter(|_| !known).cloned(),
        look: Look {
            fill,
            outline: sides.outline,
            depth: sides.depth,
        },
    })
}

/// The shadow the game puts behind its own texts: the same letters a square
/// further right and down, in a quarter of their colour. On something as dark
/// hardly anything tells it from there, but where it has to be is known. The
/// answer is its colour, how far it is moved, and what is seen of it.
fn games_shadow(near: &Near, letters: &Mask, letter: [u8; 3]) -> Option<([u8; 3], f32, Mask)> {
    let colour = letter.map(|c| c / 4);
    let dark = Lab::of(colour);
    let moved = |by: i64| {
        let mut on = vec![false; letters.on.len()];
        for (x, y) in letters.pixels() {
            let at = letters.index(i64::from(x) + by, i64::from(y) + by);
            if let Some(at) = at.filter(|at| !letters.on[*at]) {
                on[at] = true;
            }
        }
        letters.with(on)
    };
    let share = |some: &Mask| {
        let like = |at: &usize| near.solid(*at) && near.labs[*at].distance(dark) < 0.045;
        some.indices().filter(like).count() as f32 / some.count().max(1) as f32
    };
    // Letters of many corners measure thinner than their squares are.
    let most = (letters.stroke() * 2.0).round() as i64;
    let ways = (1..=most).filter_map(|by| {
        let there = moved(by);
        // To the other side is what the picture itself has of that colour.
        let (seen, other) = (share(&there), share(&moved(-by).less(&there)));
        (seen > 0.7 && other < 0.3).then_some((seen - other, by, there))
    });
    let (_, by, there) = ways.max_by(|a, b| a.0.total_cmp(&b.0))?;
    Some((colour, by as f32, there))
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

/// All of the letters `some` is most of. Their colour may change from the top
/// of the box to its bottom, by and by or at once, as far as `may` lets it.
fn whole(
    near: &Near,
    frame: &Frame,
    [some, own]: [&Mask; 2],
    (main, reach): (Lab, f32),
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
    // A dot is not joined to its letter, and there is nothing else to it.
    let dots = own.parts(|part| part.iter().all(|at| may(*at)));
    near.those(|at| {
        let band = band(frame, near.place(at));
        let mut colours = colours[band.saturating_sub(1)..(band + 2).min(BANDS)].iter();
        (joined.on[at] || dots.on[at])
            && colours.any(|colour| near.labs[at].distance(*colour) < reach)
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
fn heights(core: &Mask, frame: &Frame, line: f32, letters: usize) -> [f32; 3] {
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
    // A line under the letters is as wide as all of them, and so is the foot
    // of one alone.
    let us = core
        .pixels()
        .map(|(x, y)| frame.upright(x as f32, y as f32).0);
    let (left, right) = us.fold((f32::MAX, f32::MIN), |(l, r), u| (l.min(u), r.max(u)));
    let some = |count: &usize| *count > 0;
    let full = |count: &usize| *count as f32 > (right - left) * 0.95;
    let high = line.ceil() as usize;
    if letters > 2
        && let Some(last) = rows.iter().rposition(some)
        && let Some(under) = rows[..=last].iter().rposition(full)
        && let Some(end) = rows[..under].iter().rposition(|count| !full(count))
        && last - end < high / 3
    {
        rows.truncate(end + 1);
    }
    let (Some(first), Some(last)) = (rows.iter().position(some), rows.iter().rposition(some))
    else {
        return [line, frame.height, 0.0];
    };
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
    // The box may begin within a pixel, and letters do not.
    let within = match frame.is_level() {
        true => (0.5 - frame.y + frame.height / 2.0).rem_euclid(1.0) - 0.5,
        false => 0.0,
    };
    let middle = (first + bottom) as f32 / 2.0 - frame.height / 2.0 + within;
    [capital as f32, (bottom - first) as f32, middle]
}

/// The colour of the letters in each band of the box, one band when they are
/// all alike.
pub(crate) fn bands(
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
    // Letters side by side may leave no room to tell to the right and left.
    let told = ways.iter().filter(|way| !way.is_empty());
    let outline = match (known || piece.outline.is_some()) && told.clone().count() > 1 {
        true => told.map(|way| usual(way)).fold(f32::MAX, f32::min),
        false => 0.0,
    };
    let by = |one: &[f32], other: &[f32]| {
        if one.is_empty() || other.is_empty() {
            return 0.0;
        }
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
    // Where a thin line begins, a pixel is part line and part letter, and that
    // may be the colour somebody read.
    let letter = main_colour(letters.indices().map(|at| near.rgb(at)));
    let letter = letter.map(|(colour, _)| Lab::of(colour));
    let like = |colour: Lab| {
        let some = around.indices();
        some.filter(|at| near.labs[*at].distance(colour) < 0.06)
            .count()
    };
    let is_edge = letter.is_some_and(|letter| {
        labs[1].is_mixed(&[letter, labs[0]]) && like(labs[1]) < like(labs[0])
    });
    let colour = if is_edge {
        side
    } else {
        asked[1].unwrap_or(side)
    };
    Sides {
        outline: (outline >= 0.4).then_some((colour, outline)),
        depth: (by != (0.0, 0.0)).then_some((side, by)),
    }
}
