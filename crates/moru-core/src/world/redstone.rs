//! Which command blocks a signal starts, and how many ticks later. Only what
//! follows from how the blocks stand is followed: wire, repeaters,
//! comparators and the blocks between them. Whatever turns a signal around or
//! moves something (torches, pistons, observers) ends the way.
//! https://minecraft.wiki/w/Redstone_circuits

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use super::blocks::{Cell, Runs, Side, Trigger, Wired, index};

/// How far one signal is followed.
const MAX_VISITS: usize = 4096;
const MAX_TICKS: u32 = 20 * 60;
/// A wire's signal is gone after this many.
const WIRE: u8 = 15;

/// The wiring of one dimension.
#[derive(Default)]
pub(super) struct Wiring<'f> {
    sections: HashMap<[i32; 3], Section<'f>>,
}

struct Section<'f> {
    cells: HashMap<u16, Cell>,
    solid: &'f [u64; 64],
}

/// Where a signal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Signal {
    /// In a wire, with what it has left.
    Wire([i32; 3], u8),
    /// In a full block: a strong one gets into wires again.
    Block([i32; 3], bool),
    /// Out of a repeater or a comparator.
    Diode([i32; 3]),
}

impl<'f> Wiring<'f> {
    pub fn add(&mut self, wired: &'f Wired) {
        self.sections.insert(
            wired.at,
            Section {
                cells: wired.cells.iter().copied().collect(),
                solid: &wired.solid,
            },
        );
    }

    pub fn cell(&self, at: [i32; 3]) -> Cell {
        let Some(section) = self.sections.get(&at.map(|at| at >> 4)) else {
            return Cell::Other;
        };
        let index = index(at);
        match section.cells.get(&(index as u16)) {
            Some(cell) => *cell,
            None if section.solid[index / 64] >> (index % 64) & 1 == 1 => Cell::Solid,
            None => Cell::Other,
        }
    }

    /// Everything a player or the world sets off, in a fixed order.
    pub fn triggers(&self) -> Vec<([i32; 3], Trigger, Side)> {
        let mut found: Vec<_> = self
            .sections
            .iter()
            .flat_map(|(at, section)| {
                section.cells.iter().filter_map(move |(index, cell)| {
                    let index = i32::from(*index);
                    let inside = [index & 15, index >> 8, (index >> 4) & 15];
                    match cell {
                        Cell::Trigger { kind, on } => Some((
                            [0, 1, 2].map(|axis| at[axis] * 16 + inside[axis]),
                            *kind,
                            *on,
                        )),
                        _ => None,
                    }
                })
            })
            .collect();
        found.sort_by_key(|(at, ..)| *at);
        found
    }

    /// What the command block at `at` hands on to the next one of its chain.
    pub fn next_in_chain(&self, at: [i32; 3]) -> Option<[i32; 3]> {
        let Cell::Command { faces, .. } = self.cell(at) else {
            return None;
        };
        let next = faces.of(at);
        matches!(
            self.cell(next),
            Cell::Command {
                runs: Runs::InChain,
                ..
            }
        )
        .then_some(next)
    }

    /// The command blocks a redstone block at `at` starts.
    pub fn after_power(&self, at: [i32; 3]) -> Vec<([i32; 3], u32)> {
        self.follow(|walk| {
            for side in Side::ALL {
                walk.enter(side.of(at), side.opposite(), WIRE, false, 0);
            }
        })
    }

    /// The command blocks a button or a plate starts.
    pub fn after_trigger(&self, at: [i32; 3], on: Side) -> Vec<([i32; 3], u32)> {
        self.follow(|walk| {
            for side in Side::ALL {
                walk.enter(side.of(at), side.opposite(), WIRE, side == on, 0);
            }
        })
    }

    /// The command blocks started by the comparators that read whether the
    /// command of the block at `at` did something.
    pub fn after_command(&self, at: [i32; 3]) -> Vec<([i32; 3], u32)> {
        self.follow(|walk| {
            for side in Side::AROUND {
                // A comparator reads through one full block as well.
                let mut place = side.of(at);
                if self.cell(place) == Cell::Solid {
                    place = side.of(place);
                }
                if let Cell::Diode {
                    reads,
                    ticks,
                    compares: true,
                } = self.cell(place)
                    && reads == side.opposite()
                {
                    walk.go(Signal::Diode(place), u32::from(ticks));
                }
            }
        })
    }

    fn follow(&self, start: impl FnOnce(&mut Walk<'_>)) -> Vec<([i32; 3], u32)> {
        let mut walk = Walk {
            wiring: self,
            queue: BinaryHeap::new(),
            seen: HashSet::new(),
            reached: HashMap::new(),
        };
        start(&mut walk);
        while let Some(Reverse((ticks, signal))) = walk.queue.pop() {
            if walk.seen.len() >= MAX_VISITS {
                break;
            }
            if walk.seen.insert(signal) {
                walk.on(signal, ticks);
            }
        }
        let mut reached: Vec<_> = walk.reached.into_iter().collect();
        reached.sort_by_key(|(at, ticks)| (*ticks, *at));
        reached
    }

    /// The sides a wire hands its signal to.
    fn points(&self, at: [i32; 3], sides: Option<[bool; 4]>) -> [bool; 4] {
        if let Some(sides) = sides {
            return sides;
        }
        // Before Java 1.13 that followed from what was around it.
        let joined = Side::AROUND.map(|side| {
            let next = side.of(at);
            match self.cell(next) {
                Cell::Wire(_) | Cell::Power | Cell::Trigger { .. } => true,
                Cell::Diode {
                    reads, compares, ..
                } => compares || reads == side || reads == side.opposite(),
                cell => {
                    (!cell.conducts() && matches!(self.cell(Side::Down.of(next)), Cell::Wire(_)))
                        || (!self.cell(Side::Up.of(at)).conducts()
                            && matches!(self.cell(Side::Up.of(next)), Cell::Wire(_)))
                }
            }
        });
        let [north, south, west, east] = joined;
        match (north || south, west || east) {
            (false, false) => [true; 4],
            // A line goes on past its end.
            (true, false) => [true, true, false, false],
            (false, true) => [false, false, true, true],
            (true, true) => joined,
        }
    }
}

struct Walk<'w> {
    wiring: &'w Wiring<'w>,
    queue: BinaryHeap<Reverse<(u32, Signal)>>,
    seen: HashSet<Signal>,
    reached: HashMap<[i32; 3], u32>,
}

impl Walk<'_> {
    fn go(&mut self, signal: Signal, ticks: u32) {
        if ticks <= MAX_TICKS && !self.seen.contains(&signal) {
            self.queue.push(Reverse((ticks, signal)));
        }
    }

    /// A signal comes to the block at `at` from its side `from`. `strong`
    /// ones, which repeaters and buttons give, charge a full block.
    fn enter(&mut self, at: [i32; 3], from: Side, wire: u8, strong: bool, ticks: u32) {
        match self.wiring.cell(at) {
            Cell::Command { runs, .. } => {
                if runs != Runs::InChain {
                    self.reached.entry(at).or_insert(ticks);
                }
                if strong {
                    self.go(Signal::Block(at, true), ticks);
                }
            }
            Cell::Solid if strong => self.go(Signal::Block(at, true), ticks),
            Cell::Wire(_) if wire > 0 => self.go(Signal::Wire(at, wire), ticks),
            Cell::Diode {
                reads, ticks: own, ..
            } if reads == from => self.go(Signal::Diode(at), ticks + u32::from(own)),
            _ => {}
        }
    }

    fn on(&mut self, signal: Signal, ticks: u32) {
        match signal {
            Signal::Diode(at) => {
                let Cell::Diode { reads, .. } = self.wiring.cell(at) else {
                    return;
                };
                let out = reads.opposite();
                self.enter(out.of(at), reads, WIRE, true, ticks);
            }
            Signal::Block(at, strong) => {
                for side in Side::ALL {
                    let next = side.of(at);
                    // One full block doesn't charge the next.
                    if strong || !matches!(self.wiring.cell(next), Cell::Wire(_)) {
                        self.enter(next, side.opposite(), WIRE, false, ticks);
                    }
                }
            }
            Signal::Wire(at, left) => {
                let Cell::Wire(sides) = self.wiring.cell(at) else {
                    return;
                };
                let points = self.wiring.points(at, sides);
                let covered = self.wiring.cell(Side::Up.of(at)).conducts();
                for (side, points) in Side::AROUND.into_iter().zip(points) {
                    let next = side.of(at);
                    let cell = self.wiring.cell(next);
                    let onward = [
                        Some(next),
                        (!covered).then(|| Side::Up.of(next)),
                        (!cell.conducts()).then(|| Side::Down.of(next)),
                    ];
                    for next in onward.into_iter().flatten() {
                        if matches!(self.wiring.cell(next), Cell::Wire(_)) && left > 1 {
                            self.go(Signal::Wire(next, left - 1), ticks);
                        }
                    }
                    match cell {
                        // A diode reads a wire whichever way that points.
                        Cell::Diode { .. } => self.enter(next, side.opposite(), 0, false, ticks),
                        _ if points => self.charge(next, side.opposite(), ticks),
                        _ => {}
                    }
                }
                self.charge(Side::Down.of(at), Side::Up, ticks);
            }
        }
    }

    /// A wire points to the block at `at`, which passes that on, but not to
    /// other wires.
    fn charge(&mut self, at: [i32; 3], from: Side, ticks: u32) {
        self.enter(at, from, 0, false, ticks);
        if self.wiring.cell(at).conducts() {
            self.go(Signal::Block(at, false), ticks);
        }
    }
}
