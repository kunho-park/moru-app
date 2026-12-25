//! Item frames with map items in them, wherever a save has its entities.
//! https://minecraft.wiki/w/Item_Frame#Entity_data

use std::collections::BTreeMap;
use std::convert::Infallible;

use serde::Serialize;

use crate::parallel::*;
use crate::structured::datapack::node::Node;
use crate::world::nbt::Tag;
use crate::world::region::{self, Slot};
use crate::world::save::Save;
use crate::world::scan::{chunks, dimension};

/// Java 1.13, whose frames can lie on floors and hang from ceilings: before,
/// a number was one of four sides.
const SIX_SIDES: i32 = 1456;
/// Java 1.17: a map item without a number shows nothing. Before, it was the
/// one with the number 0.
const NUMBERED: i32 = 2724;
/// The number of a map item among items before Java 1.8 named them.
const FILLED_MAP: i64 = 358;

/// Which way the front of a frame looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Facing {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

pub(super) type Block = [i64; 3];

/// A map item in a frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hung {
    pub map: i32,
    /// Quarter turns clockwise, seen from the front.
    pub turns: u8,
    pub facing: Facing,
    pub block: Block,
}

impl Facing {
    /// By their numbers.
    const ALL: [Facing; 6] = [
        Facing::Down,
        Facing::Up,
        Facing::North,
        Facing::South,
        Facing::West,
        Facing::East,
    ];
    /// By the numbers they had while there were no others.
    const SIDES: [Facing; 4] = [Facing::South, Facing::West, Facing::North, Facing::East];

    /// The ways that are right, down and out for whoever looks at its front.
    /// The top of what lies on a floor is in the north, and of what hangs
    /// from a ceiling in the south.
    pub(super) fn axes(self) -> [Block; 3] {
        match self {
            Facing::Down => [[1, 0, 0], [0, 0, -1], [0, -1, 0]],
            Facing::Up => [[1, 0, 0], [0, 0, 1], [0, 1, 0]],
            Facing::North => [[-1, 0, 0], [0, -1, 0], [0, 0, -1]],
            Facing::South => [[1, 0, 0], [0, -1, 0], [0, 0, 1]],
            Facing::West => [[0, 0, 1], [0, -1, 0], [-1, 0, 0]],
            Facing::East => [[0, 0, -1], [0, -1, 0], [1, 0, 0]],
        }
    }
}

/// The frames with a map item in every dimension of a save.
pub(super) fn read(save: &Save) -> Result<BTreeMap<String, Vec<Hung>>, String> {
    let files = save.files.iter().enumerate();
    let regions: Vec<_> = files
        .filter_map(|(file, listed)| Some((file, dimension(&listed.path)?)))
        .collect();
    let read: Vec<Vec<Hung>> = regions
        .par_iter()
        .map_init(
            || save.reader(),
            |reader, (file, (_, at))| {
                let path = &save.files[*file].path;
                let bytes = reader
                    .read(*file)
                    .map_err(|error| format!("world-changed: {path}: {error}"))?;
                let slots = region::slots(&bytes).into_par_iter();
                let slots: Vec<Slot> = slots
                    .filter(|slot| !slot.record(&bytes).is_ok_and(|record| record.is_bare()))
                    .collect();
                let Ok(frames) = chunks(reader, path, *at, &bytes, &slots, |_, nbt| {
                    let root = nbt.ok().and_then(|nbt| Tag::root(nbt).ok());
                    Ok::<_, Infallible>(root.map(in_chunk).unwrap_or_default())
                });
                Ok(frames.concat())
            },
        )
        .collect::<Result<_, String>>()?;
    let mut hung: BTreeMap<String, Vec<Hung>> = BTreeMap::new();
    for ((_, (dimension, _)), frames) in regions.into_iter().zip(read) {
        hung.entry(dimension).or_default().extend(frames);
    }
    Ok(hung)
}

/// Java 1.17 took entities out of a chunk into a file of their own, but only
/// when it is saved again.
fn in_chunk(root: Tag<'_>) -> Vec<Hung> {
    let version = root.get(b"DataVersion").and_then(Tag::int).unwrap_or(0);
    let before = root.get(b"Level").and_then(|level| level.get(b"Entities"));
    let lists = [root.get(b"Entities"), before].into_iter().flatten();
    let entities = lists.flat_map(Tag::list);
    entities
        .filter_map(|entity| in_frame(entity, version))
        .collect()
}

fn in_frame(entity: Tag<'_>, version: i32) -> Option<Hung> {
    let id = entity.get(b"id")?.string()?;
    if !matches!(
        id.strip_prefix("minecraft:").unwrap_or(&id),
        "item_frame" | "glow_item_frame" | "ItemFrame"
    ) {
        return None;
    }
    let map = number(entity.get(b"Item")?, version)?;
    let numbered = |name: &[u8]| entity.get(name).and_then(Tag::number);
    let at = |name: &[u8]| entity.get(name).and_then(Tag::int).map(i64::from);
    let mut block = match entity.get(b"block_pos") {
        // Since Java 1.21.5.
        Some(block) => {
            let block: &[[u8; 4]; 3] = block.array().as_chunks().0.try_into().ok()?;
            block.map(|at| i64::from(i32::from_be_bytes(at)))
        }
        None => [at(b"TileX")?, at(b"TileY")?, at(b"TileZ")?],
    };
    let side = |sides: &[Facing], number: i64| {
        let side = number.rem_euclid(sides.len() as i64);
        sides[side as usize]
    };
    let facing = match numbered(b"Facing") {
        Some(number) if version >= SIX_SIDES => side(&Facing::ALL, number),
        Some(number) => side(&Facing::SIDES, number),
        // Before Java 1.8 the block was the one it hangs on.
        None => {
            let facing = side(&Facing::SIDES, numbered(b"Direction")?);
            let [.., out] = facing.axes();
            for (at, way) in block.iter_mut().zip(out) {
                *at += way;
            }
            facing
        }
    };
    Some(Hung {
        map,
        turns: numbered(b"ItemRotation").unwrap_or(0).rem_euclid(4) as u8,
        facing,
        block,
    })
}

/// Whether this is the ID of a map item.
pub(in crate::world) fn is_map_item<N: Node>(id: N) -> bool {
    match id.string() {
        Ok(Some(id)) => id.strip_prefix("minecraft:").unwrap_or(&id) == "filled_map",
        _ => id.number() == Some(FILLED_MAP),
    }
}

/// The number of a map item, wherever a game of `version` has it.
fn number(item: Tag<'_>, version: i32) -> Option<i32> {
    if !is_map_item(item.get(b"id")?) {
        return None;
    }
    // Since Java 1.20.5, since 1.13, and before.
    let number = item
        .get(b"components")
        .and_then(|components| components.get(b"minecraft:map_id"))
        .or_else(|| item.get(b"tag")?.get(b"map"))
        .or_else(|| item.get(b"Damage"));
    match number {
        Some(number) => i32::try_from(number.number()?).ok(),
        None => (version < NUMBERED).then_some(0),
    }
}
