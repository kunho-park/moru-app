//! Item frames: those a save has among its entities, wherever it keeps them,
//! and those its commands put up.
//! https://minecraft.wiki/w/Item_Frame#Entity_data

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::convert::Infallible;

use serde::Serialize;

use crate::parallel::*;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::Parse;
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

/// Where a frame hangs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Frame {
    pub facing: Facing,
    pub block: Block,
    /// Quarter turns clockwise of what is in it, seen from the front.
    pub turns: u8,
}

/// A map item in a frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hung {
    pub map: i32,
    pub frame: Frame,
}

/// A frame as a save or a command has it.
#[derive(Debug)]
pub(in crate::world) struct Framed {
    pub(super) frame: Frame,
    /// The map item in it.
    pub(super) map: Option<i32>,
    /// Commands find it by these.
    pub(super) tags: Vec<String>,
}

/// What a command does about a map item in a frame.
#[derive(Debug)]
pub(in crate::world) enum Framing {
    /// It puts up this frame.
    Up(Framed),
    /// It puts the map item with this number into the frame with these tags.
    Into(Vec<String>, i32),
}

/// What the commands of one document do about frames.
#[derive(Debug)]
pub(in crate::world) struct Framings {
    pub all: Vec<Framing>,
    /// They run one after the other, as listed.
    pub in_order: bool,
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

    /// By its number in a game of `version`. Commands also have some that no
    /// side has, and this is what the game makes of them.
    fn numbered(number: i64, version: i32) -> Self {
        let sides: &[Facing] = match version < SIX_SIDES {
            true => &Self::SIDES,
            false => &Self::ALL,
        };
        sides[(number % sides.len() as i64).unsigned_abs() as usize]
    }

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

/// The frames in every dimension of a save.
pub(super) fn read(save: &Save) -> Result<BTreeMap<String, Vec<Framed>>, String> {
    let files = save.files.iter().enumerate();
    let regions: Vec<_> = files
        .filter_map(|(file, listed)| Some((file, dimension(&listed.path)?)))
        .collect();
    let read: Vec<Vec<Vec<Framed>>> = regions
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
                Ok(frames)
            },
        )
        .collect::<Result<_, String>>()?;
    let mut all: BTreeMap<String, Vec<Framed>> = BTreeMap::new();
    for ((_, (dimension, _)), frames) in regions.into_iter().zip(read) {
        all.entry(dimension)
            .or_default()
            .extend(frames.into_iter().flatten());
    }
    Ok(all)
}

/// Java 1.17 took entities out of a chunk into a file of their own, but only
/// when it is saved again.
fn in_chunk(root: Tag<'_>) -> Vec<Framed> {
    let version = root.get(b"DataVersion").and_then(Tag::int).unwrap_or(0);
    let before = root.get(b"Level").and_then(|level| level.get(b"Entities"));
    let lists = [root.get(b"Entities"), before].into_iter().flatten();
    let entities = lists.flat_map(Tag::list);
    let frames = entities.filter(|entity| {
        let id = entity.get(b"id").and_then(Tag::string);
        id.is_some_and(|id| is_frame(&id))
    });
    frames
        .filter_map(|frame| Framed::new(frame, block(frame)?, version).ok())
        .collect()
}

/// The block an entity says it is in.
fn block(entity: Tag<'_>) -> Option<Block> {
    let at = |name: &[u8]| entity.get(name).and_then(Tag::int).map(i64::from);
    match entity.get(b"block_pos") {
        // Since Java 1.21.5.
        Some(block) => {
            let block: &[[u8; 4]; 3] = block.array().as_chunks().0.try_into().ok()?;
            Some(block.map(|at| i64::from(i32::from_be_bytes(at))))
        }
        None => Some([at(b"TileX")?, at(b"TileY")?, at(b"TileZ")?]),
    }
}

/// Whether this is the ID of an item frame.
pub(in crate::world) fn is_frame(id: &str) -> bool {
    matches!(
        id.strip_prefix("minecraft:").unwrap_or(id),
        "item_frame" | "glow_item_frame" | "ItemFrame"
    )
}

impl Framed {
    /// The frame `entity` in `block`, as a game of `version` has it.
    pub fn new<N: Node>(entity: N, mut block: Block, version: i32) -> Parse<Self> {
        let [item, tags, facing, direction, rotation] =
            entity.fields(["Item", "Tags", "Facing", "Direction", "ItemRotation"])?;
        let number = |node: Option<N>| node.and_then(N::number);
        let facing = match (number(facing), number(direction)) {
            // Before Java 1.8 the block was the one it hangs on.
            (None, Some(direction)) => {
                let facing = Facing::numbered(direction, version);
                let [.., out] = facing.axes();
                for (at, way) in block.iter_mut().zip(out) {
                    *at += way;
                }
                facing
            }
            (facing, _) => Facing::numbered(facing.unwrap_or(0), version),
        };
        let mut own = Vec::new();
        if let Some(tags) = tags {
            tags.items(&mut |tag| {
                own.extend(tag.string()?.map(Cow::into_owned));
                Ok(())
            })?;
        }
        Ok(Framed {
            frame: Frame {
                facing,
                block,
                turns: number(rotation).unwrap_or(0).rem_euclid(4) as u8,
            },
            map: item.map_or(Ok(None), |item| map_in(item, version))?,
            tags: own,
        })
    }

    pub(super) fn hung(&self) -> Option<Hung> {
        Some(Hung {
            map: self.map?,
            frame: self.frame,
        })
    }
}

/// Whether this is the ID of a map item.
pub(in crate::world) fn is_map_item<N: Node>(id: N) -> bool {
    match id.string() {
        Ok(Some(id)) => id.strip_prefix("minecraft:").unwrap_or(&id) == "filled_map",
        _ => id.number() == Some(FILLED_MAP),
    }
}

/// The number of the map item `item` is, wherever a game of `version` has it.
fn map_in<N: Node>(item: N, version: i32) -> Parse<Option<i32>> {
    let [id, components, tag, damage] = item.fields(["id", "components", "tag", "Damage"])?;
    if !id.is_some_and(is_map_item) {
        return Ok(None);
    }
    // Since Java 1.20.5, since 1.13, and before.
    let [long, short] = match components {
        Some(components) => components.fields(["minecraft:map_id", "map_id"])?,
        None => [None; 2],
    };
    let [map] = match tag {
        Some(tag) => tag.fields(["map"])?,
        None => [None],
    };
    Ok(match long.or(short).or(map).or(damage) {
        Some(number) => number.number().and_then(|map| i32::try_from(map).ok()),
        None => (version < NUMBERED).then_some(0),
    })
}
