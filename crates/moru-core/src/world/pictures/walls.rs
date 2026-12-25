//! What frames show together: the pictures on a wall, a floor or a ceiling.

use std::cmp::Reverse;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::frames::{Block, Facing, Frame, Hung};
use super::{Items, Look, MAX_TILES, PicturePlace, Tiles};

/// Map items side by side, as one picture.
pub(super) struct Shown {
    pub columns: usize,
    pub tiles: Tiles,
    /// None for a map item in no frame.
    pub corner: Option<Corner>,
}

/// The top left of what hangs somewhere.
pub(super) struct Corner {
    dimension: String,
    facing: Facing,
    block: Block,
    /// The ways that are right and down on the picture.
    right: Block,
    down: Block,
}

impl Shown {
    /// The same as it is with the head tilted: a quarter turn back.
    pub fn turned_back(self) -> Self {
        let Shown {
            columns,
            tiles,
            corner,
        } = self;
        // The right column becomes the top row.
        let rows = tiles.len() / columns;
        let turned = (0..tiles.len()).map(|at| {
            let (row, column) = (at % rows, columns - 1 - at / rows);
            let (map, turns) = tiles[row * columns + column]?;
            Some((map, (turns + 3) % 4))
        });
        Shown {
            columns: rows,
            tiles: turned.collect(),
            corner: corner.map(|corner| Corner {
                block: corner.block(0, columns as i64 - 1),
                right: corner.down,
                down: corner.right.map(|way| -way),
                ..corner
            }),
        }
    }
}

impl Corner {
    /// The block in this row and column.
    fn block(&self, row: i64, column: i64) -> Block {
        let mut block = self.block;
        for ((at, down), right) in block.iter_mut().zip(self.down).zip(self.right) {
            *at += down * row + right * column;
        }
        block
    }

    /// Where a picture hangs that has its row `row` and column `column` here.
    pub fn place(&self, row: usize, column: usize) -> PicturePlace {
        let block = self.block(-(row as i64), -(column as i64));
        PicturePlace {
            dimension: self.dimension.clone(),
            block: block.map(|at| at as i32),
            facing: self.facing,
        }
    }
}

/// Frames that touch, by row and column.
type Wall = BTreeMap<Cell, Hung>;
type Cell = (i64, i64);
/// What a wall shows, each frame by its distance from the top left.
type Sight = Vec<(Cell, Look)>;

/// What hangs in the dimensions, a picture as often as it hangs there.
pub(super) fn shown<'d>(
    hung: impl IntoIterator<Item = (&'d str, Vec<Hung>)>,
    items: &Items,
) -> Vec<Shown> {
    let mut walls: Vec<(&str, Wall)> = Vec::new();
    for (dimension, all) in hung {
        let mut sides: BTreeMap<(Facing, i64), Wall> = BTreeMap::new();
        for hung in all {
            if !items.0.contains_key(&hung.map) {
                continue;
            }
            let Frame { facing, block, .. } = hung.frame;
            let [right, down, out] = facing.axes();
            let side = (facing, along(out, block));
            let at = (along(down, block), along(right, block));
            match sides.entry(side).or_default().entry(at) {
                Entry::Vacant(free) => {
                    free.insert(hung);
                }
                Entry::Occupied(mut taken) => {
                    // Of several in one place the one with something on it.
                    let rank = |of: &Hung| (items.is_blank(of.map), of.map, of.frame.turns);
                    if rank(&hung) < rank(taken.get()) {
                        taken.insert(hung);
                    }
                }
            }
        }
        let touching = sides.into_values().flat_map(apart);
        walls.extend(touching.map(|wall| (dimension, wall)));
    }
    let walls = split(walls, items).into_iter();
    walls
        .filter_map(|(dimension, wall)| picture(dimension, &wall, items))
        .collect()
}

fn along(axis: Block, block: Block) -> i64 {
    axis.iter().zip(block).map(|(way, at)| way * at).sum()
}

/// The walls that all of these make by touching at their sides.
fn apart(mut all: Wall) -> Vec<Wall> {
    let mut walls = Vec::new();
    while let Some((at, first)) = all.pop_first() {
        let mut wall = Wall::from([(at, first)]);
        let mut reached = vec![at];
        while let Some((row, column)) = reached.pop() {
            for at in [
                (row - 1, column),
                (row + 1, column),
                (row, column - 1),
                (row, column + 1),
            ] {
                if let Some(hung) = all.remove(&at) {
                    wall.insert(at, hung);
                    reached.push(at);
                }
            }
        }
        walls.push(wall);
    }
    walls
}

/// A wall as whoever stands before it sees it. A floor can be seen from any
/// side, so there the map items themselves say what is up.
fn picture(dimension: &str, wall: &Wall, items: &Items) -> Option<Shown> {
    let Frame { facing, block, .. } = wall.first_key_value()?.1.frame;
    let rows = wall.keys().map(|(row, _)| *row);
    let columns = wall.keys().map(|(_, column)| *column);
    let (top, left) = (rows.clone().min()?, columns.clone().min()?);
    let rows = usize::try_from(rows.max()? - top + 1).ok()?;
    let columns = usize::try_from(columns.max()? - left + 1).ok()?;
    let area = rows
        .checked_mul(columns)
        .filter(|area| *area <= MAX_TILES)?;
    let mut tiles = vec![None; area];
    let mut turns = [0; 4];
    for ((row, column), Hung { map, frame }) in wall {
        tiles[(row - top) as usize * columns + (column - left) as usize] =
            Some((*map, frame.turns));
        turns[usize::from(frame.turns)] += usize::from(!items.is_blank(*map));
    }
    let [right, down, _] = facing.axes();
    let corner = Corner {
        dimension: dimension.to_owned(),
        facing,
        block,
        right,
        down,
    };
    let block = corner.block(top - along(down, block), left - along(right, block));
    let mut shown = Shown {
        columns,
        tiles,
        corner: Some(Corner { block, ..corner }),
    };
    if matches!(facing, Facing::Up | Facing::Down) {
        let turned = (0..4).max_by_key(|turned| (turns[*turned], Reverse(*turned)));
        for _ in 0..turned? {
            shown = shown.turned_back();
        }
    }
    Some(shown)
}

/// Take a picture that also hangs by itself out of a wall where others touch
/// it: its map items would be painted as a part of theirs, too.
fn split<'d>(mut walls: Vec<(&'d str, Wall)>, items: &Items) -> Vec<(&'d str, Wall)> {
    walls.sort_by_key(|(_, wall)| wall.len());
    let sights: Vec<Sight> = walls.iter().map(|(_, wall)| sight(wall, items)).collect();
    let mut hangs: HashMap<&Sight, usize> = HashMap::new();
    for sight in &sights {
        *hangs.entry(sight).or_default() += 1;
    }
    // Whole pictures by what is at their top left.
    let mut known: HashMap<Look, BTreeSet<&Sight>> = HashMap::new();
    let mut parted = Vec::with_capacity(walls.len());
    for ((dimension, mut wall), sight) in walls.into_iter().zip(&sights) {
        let looks: BTreeSet<Look> = sight.iter().map(|(_, look)| *look).collect();
        // It can also be a piece of the other that was left somewhere. The
        // more often it hangs and the larger it is, the less likely.
        let mut others: Vec<&Sight> = looks
            .iter()
            .filter_map(|look| known.get(look))
            .flatten()
            .filter(|other| other.len() * hangs[*other] > hangs[sight])
            .copied()
            .collect();
        others.sort_by_key(|other| Reverse(other.len()));
        let mut parts = Vec::new();
        for other in others {
            take(&mut wall, other, items, &mut parts);
        }
        let blank = wall.values().all(|hung| items.is_blank(hung.map));
        if parts.is_empty() && !blank && is_whole(sight) {
            known.entry(sight[0].1).or_default().insert(sight);
        }
        parts.extend(apart(wall));
        parted.extend(parts.into_iter().map(|part| (dimension, part)));
    }
    parted
}

fn sight(wall: &Wall, items: &Items) -> Sight {
    let top = wall.keys().map(|(row, _)| *row).min().unwrap_or(0);
    let left = wall.keys().map(|(_, column)| *column).min().unwrap_or(0);
    let looks = wall.iter().map(|((row, column), hung)| {
        let look = items.look(hung.map, hung.frame.turns);
        ((row - top, column - left), look)
    });
    looks.collect()
}

/// Whether it is a full rectangle.
fn is_whole(sight: &Sight) -> bool {
    let Some(((_, right), _)) = sight.last() else {
        return false;
    };
    let columns = right + 1;
    let rows = (0..).map(|at| (at / columns, at % columns));
    sight.len() as i64 % columns == 0 && sight.iter().map(|(at, _)| *at).eq(rows.take(sight.len()))
}

/// Move every part of `wall` that shows `other` to `parts`.
fn take(wall: &mut Wall, other: &Sight, items: &Items, parts: &mut Vec<Wall>) {
    let shows = |hung: &Hung, look: Look| items.look(hung.map, hung.frame.turns) == look;
    let starts = wall.iter().filter(|(_, hung)| shows(hung, other[0].1));
    let starts: Vec<Cell> = starts.map(|(at, _)| *at).collect();
    for (row, column) in starts {
        let there = |(down, right): Cell| (row + down, column + right);
        let same = other.iter().all(|(at, look)| {
            let hung = wall.get(&there(*at));
            hung.is_some_and(|hung| shows(hung, *look))
        });
        if same {
            let part = other
                .iter()
                .filter_map(|(at, _)| wall.remove_entry(&there(*at)));
            parts.push(part.collect());
        }
    }
}
