//! Pictures made pixel by pixel, of a few colours and with letters that end
//! where a pixel does. Each colour there is either behind the letters or was
//! drawn, and where it is tells which.

use std::collections::HashMap;

use crate::colour::Lab;
use crate::frame::Frame;
use crate::mask::Mask;
use crate::near::Near;

/// With more colours than this around a box, nobody chose each pixel's.
const FEW: usize = 48;

/// The colours around a box.
pub(crate) struct Colours {
    spreads: HashMap<[i16; 3], Spread>,
    /// How many pixels each row of the box has.
    rows: HashMap<usize, usize>,
}

/// Where there is how much of a colour.
struct Spread {
    colour: Lab,
    all: usize,
    /// How many of its pixels touch the letters' colour.
    touching: usize,
    /// In the box, by row.
    rows: HashMap<usize, usize>,
    /// Outside of it, by the side it is to.
    sides: [usize; 4],
}

impl Spread {
    fn inside(&self) -> usize {
        self.rows.values().sum()
    }
}

/// What is drawn in and around a box.
pub(crate) struct Drawn {
    /// The letters in all their colours, without a line or a shadow.
    pub letters: Mask,
    /// What has nothing to do with them, as the icon on a button.
    pub other: Mask,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Letters,
    /// Only to one side of the box.
    Beside,
    /// Of the ground, or of a line or a shadow around the letters.
    Rest,
}

impl Colours {
    /// `letter` is the colour the letters are known to have, and `told` those
    /// of a line or a shadow around them. `None` when nobody made this pixel
    /// by pixel.
    pub fn of(
        near: &Near,
        frame: &Frame,
        letter: Lab,
        told: &[Lab],
        mine: impl Fn(usize) -> bool,
    ) -> Option<Self> {
        let solid = |at: usize| near.solid(at) && mine(at);
        let is_letter = |at: usize| near.labs[at].distance(letter) < 0.05;
        let mut spreads = HashMap::<[i16; 3], Spread>::new();
        let mut rows = HashMap::<usize, usize>::new();
        for at in (0..near.labs.len()).filter(|at| solid(*at)) {
            let colour = near.labs[at];
            let spread = spreads.entry(colour.cell()).or_insert_with(|| Spread {
                colour,
                all: 0,
                touching: 0,
                rows: HashMap::new(),
                sides: [0; 4],
            });
            spread.all += 1;
            let (x, y) = near.place(at);
            if near.beyond[at] <= 0.0 {
                let (_, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
                let row = (v + frame.height / 2.0) as usize;
                *spread.rows.entry(row).or_default() += 1;
                *rows.entry(row).or_default() += 1;
            } else {
                spread.sides[frame.side(x, y)] += 1;
            }
            if spreads.len() > FEW {
                return None;
            }
        }
        let letters = near.those(|at| solid(at) && is_letter(at));
        for at in letters
            .grown(1, |at| solid(at) && !letters.on[at])
            .indices()
        {
            if let Some(spread) = spreads.get_mut(&near.labs[at].cell()) {
                spread.touching += usize::from(!letters.on[at]);
            }
        }
        let colours = Colours { spreads, rows };
        colours.are_hard(letter, told).then_some(colours)
    }

    /// Whether letters end where a pixel does. Else there are pixels that are
    /// only part letter: they are nowhere but beside one, or only in the box
    /// and between the letters' colour and that of the ground.
    fn are_hard(&self, letter: Lab, told: &[Lab]) -> bool {
        let is = |spread: &Spread, other: Lab| spread.colour.distance(other) < 0.05;
        let rest = self
            .spreads
            .values()
            .filter(|spread| !is(spread, letter) && !told.iter().any(|side| is(spread, *side)));
        let Some(ground) = rest.clone().max_by_key(|spread| spread.inside()) else {
            return true;
        };
        let (mut edge, mut only, mut part) = (0, 0, 0);
        for spread in rest {
            edge += spread.touching;
            if spread.touching * 5 > spread.all * 3 {
                only += spread.touching;
            }
            let inside = spread.inside();
            if inside * 5 >= spread.all * 4
                && !is(spread, ground.colour)
                && spread.colour.is_mixed(&[letter, ground.colour])
            {
                part += inside;
            }
        }
        let letters = self.spreads.values().filter(|spread| is(spread, letter));
        let letters: usize = letters.map(Spread::inside).sum();
        only * 7 <= edge && part * 20 <= letters
    }

    /// Whether a colour goes on to more than one side of the box, as what the
    /// letters stand on does.
    pub fn go_on(&self, colour: Lab) -> bool {
        let spread = self.spreads.get(&colour.cell());
        spread.is_some_and(|spread| spread.sides.iter().filter(|side| **side > 0).count() > 1)
    }

    /// Which of the colours were drawn. `inside` is the box with a little
    /// around it.
    pub fn drawn(
        &self,
        near: &Near,
        line: f32,
        (letter, told): (Lab, &[Lab]),
        inside: &Mask,
    ) -> Drawn {
        let kinds: HashMap<[i16; 3], Kind> = self
            .spreads
            .iter()
            .map(|(cell, spread)| (*cell, self.kind(spread, line, letter, told)))
            .collect();
        let of = |kind: Kind| {
            near.those(|at| near.solid(at) && kinds.get(&near.labs[at].cell()) == Some(&kind))
        };
        let (drawn, beside) = (of(Kind::Letters), of(Kind::Beside));
        let beside = beside.parts(|part| {
            let out = part.iter().filter(|at| near.beyond[**at] > 0.0).count();
            part.len() >= 4 && out * 2 > part.len()
        });
        // What is around an icon belongs to it, though it may have the colour
        // of the letters.
        let rim = beside.grown(2, |at| drawn.on[at]);
        let letters = own_letters(near, &drawn, inside, &rim);
        Drawn {
            other: beside.or(&drawn).less(&letters),
            letters,
        }
    }

    fn kind(&self, spread: &Spread, line: f32, letter: Lab, told: &[Lab]) -> Kind {
        if spread.colour.distance(letter) < 0.05 {
            return Kind::Letters;
        }
        if told.iter().any(|side| spread.colour.distance(*side) < 0.05) {
            return Kind::Rest;
        }
        let (here, all) = (spread.inside(), self.rows.values().sum::<usize>());
        // An icon lies to one side, and a ground goes on around the box.
        let out: usize = spread.sides.iter().sum();
        let there = out - spread.sides.iter().max().unwrap_or(&0);
        // A row that is nearly full of it is a stripe of the ground.
        let full = spread.rows.iter();
        let full = full.filter(|(row, count)| **count * 5 > self.rows[row] * 3);
        let full: usize = full.map(|(_, count)| count).sum();
        let high = spread.rows.len() as f32 >= (line * 0.2).max(3.0);
        match () {
            () if there * 7 < here && high && here * 3 < all && full * 2 < here => Kind::Letters,
            () if there * 20 < out && here * 4 < out => Kind::Beside,
            () => Kind::Rest,
        }
    }
}

/// The letters among all that has their colour in a picture that may have it
/// elsewhere too, as in `rim`.
pub(crate) fn own_letters(near: &Near, like: &Mask, inside: &Mask, rim: &Mask) -> Mask {
    let own = like.parts(|part| {
        let held = part.iter().filter(|at| inside.on[**at]).count();
        held * 5 >= part.len() * 3
    });
    // Where a letter touches something of its colour, it still is as thin as
    // the others, and enough of it is in the box itself.
    let stroke = own.stroke();
    let rest = like.and(&inside.on).less(&own).less(rim);
    own.or(&rest.parts(|part| {
        let held = part.iter().filter(|at| near.beyond[**at] <= 0.0).count();
        held * 3 > part.len() && rest.stroke_of(part.iter().copied()) < stroke * 1.4
    }))
}
