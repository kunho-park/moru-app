//! Pictures painted on map items: those a save has, put together as its item
//! frames show them, and new cells for the map items of a copy.
//! https://minecraft.wiki/w/Map_item_format

mod frames;
mod gallery;
mod palette;
mod screens;
mod walls;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
#[cfg(feature = "native")]
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};
use xxhash_rust::xxh3::xxh3_128;

use super::nbt::{BYTES, Tag};
use super::save::{Save, Storage};
use super::scan::{self, Met};
use crate::parallel::*;
use crate::structured::datapack::structure;

pub use frames::Facing;
pub(super) use frames::{Framed, Framing, Framings, is_frame, is_map_item};
pub(super) use palette::COLORS;
use palette::{DARKEST, LEVEL, WATER};
pub use palette::{map_color, nearest_map_color};
use walls::Shown;

/// Cells along a side of a map item.
const SIDE: usize = 128;
pub(super) const CELLS: usize = SIDE * SIDE;
/// How many map items are read, those in frames first, and how many all the
/// pictures together can be made of: 256 MiB each.
const MAX_TILES: usize = 16 * 1024;
/// Java 26.1, which has a folder for map items.
const OWN_FOLDER: i32 = 4774;

type Tiles = Vec<Option<(i32, u8)>>;

/// A picture as players see it: one map item, or several side by side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MapPicture {
    /// 12 hex digits of a hash of its size and pixels: one id wherever it
    /// hangs, and in the map's next release.
    pub id: String,
    pub columns: u32,
    pub rows: u32,
    /// Map item numbers and quarter turns clockwise, row by row from the top
    /// left; `None` where nothing hangs. A number that is there twice, or in
    /// another picture, too, shows the same in all these places.
    pub tiles: Vec<Option<(i32, u8)>>,
    /// Other map items that show the same: each a list like `tiles`, with
    /// `None` where it has no other than that.
    pub copies: Vec<Vec<Option<(i32, u8)>>>,
    /// Where it hangs, or pieces of it; empty for one that commands put up or
    /// that is on an item.
    pub places: Vec<PicturePlace>,
}

/// Where a picture hangs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct PicturePlace {
    /// As a map's rows name it: `overworld`, `the_nether`.
    pub dimension: String,
    /// The block of its top left tile, whether a frame is there or not.
    pub block: [i32; 3],
    pub facing: Facing,
}

/// A picture's cells row by row, 128 by 128 for each map item. What they look
/// like is [`map_color`]'s to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapPixels {
    pub width: u32,
    pub height: u32,
    pub colors: Vec<u8>,
}

/// What a map item gets in a copy: all of its 16,384 cells, not turned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapTile {
    pub map: i32,
    pub colors: Vec<u8>,
}

/// The pictures a player comes by in the map at `path`, a world folder or a
/// zip, by the numbers of their map items: those in frames, and those that
/// lie somewhere or that a command or a data pack gives out. One without more
/// than a colour on any of these has nothing to read and is left out, and so
/// is a view of the world that hangs nowhere.
#[cfg(feature = "native")]
pub fn pictures(path: &Path) -> Result<Vec<(MapPicture, MapPixels)>, String> {
    of(&Save::open(path)?)
}

/// [`pictures`] of the map in a zip, wherever that is.
pub fn pictures_of(map: Arc<dyn Storage>) -> Result<Vec<(MapPicture, MapPixels)>, String> {
    of(&Save::from_zip(map)?)
}

fn of(save: &Save) -> Result<Vec<(MapPicture, MapPixels)>, String> {
    let files = files(save);
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let frames = frames::read(save)?;
    let framed = frames.values().flatten().filter_map(|framed| framed.map);
    let framed: BTreeSet<i32> = framed.collect();
    let loose = files.keys().filter(|map| !framed.contains(map));
    let listed = |map: &i32| Some((*map, *files.get(map)?));
    let wanted: Vec<(i32, usize)> = framed
        .iter()
        .chain(loose)
        .filter_map(listed)
        .take(MAX_TILES)
        .collect();
    let mut items = Items(read(save, &wanted, |map, data, cells| {
        let item = Item::new(cells);
        let dull = || item.blank || is_view(data, cells);
        (framed.contains(&map) || !dull()).then_some(item)
    })?);
    let mut screens = Vec::new();
    if items.0.keys().any(|map| !framed.contains(map)) {
        let Met { maps, framings } = scan::map_items(save)?;
        let any = maps.contains(&None);
        let is_met = |map: &i32| any || framed.contains(map) || maps.contains(&Some(*map));
        items.0.retain(|map, _| is_met(map));
        screens = screens::of(&framings, frames.values().flatten());
        // Whatever is on a screen belongs there, as on a wall.
        let shown: BTreeSet<i32> = screens.iter().flatten().map(|hung| hung.map).collect();
        let more = shown.iter().filter(|map| !items.0.contains_key(map));
        let more = more.filter_map(listed).take(MAX_TILES - items.0.len());
        let more = read(save, &more.collect::<Vec<_>>(), |_, _, cells| {
            Some(Item::new(cells))
        })?;
        items.0.extend(more);
    }
    save.verify()?;
    let hung = frames.iter().map(|(dimension, frames)| {
        let hung = frames.iter().filter_map(Framed::hung);
        (dimension.as_str(), hung.collect())
    });
    let mut shown = walls::shown(hung, &items);
    for screen in screens {
        let walls = walls::shown([("", screen)], &items).into_iter();
        shown.extend(walls.map(|wall| Shown {
            corner: None,
            ..wall
        }));
    }
    let loose = items.0.keys().filter(|map| !framed.contains(map));
    shown.extend(loose.map(|map| Shown {
        columns: 1,
        tiles: vec![Some((*map, 0))],
        corner: None,
    }));
    Ok(gallery::of(shown, &items))
}

/// What is on a map item.
struct Item {
    cells: Vec<u8>,
    /// The same for the same cells.
    look: u128,
    /// It is one colour all over, or nothing.
    blank: bool,
}

impl Item {
    fn new(cells: &[u8]) -> Self {
        let first = map_color(cells[0]);
        Item {
            look: xxh3_128(cells),
            blank: cells.iter().all(|cell| map_color(*cell) == first),
            cells: cells.to_vec(),
        }
    }
}

/// Whether this is just the world as the game drew it around whoever held the
/// map item. A picture that someone wants to keep is locked, and tools that
/// paint one turn off the mark of its holder or use the darkest shade: the
/// game has that only on maps to a treasure or a mansion, which mark their
/// holder from afar. Anything else is a view where it has hills. What is flat
/// may be a picture laid out in blocks for the game to draw.
fn is_view(data: Tag<'_>, cells: &[u8]) -> bool {
    let is = |name: &[u8], unsaid| data.get(name).and_then(Tag::number).unwrap_or(unsaid) != 0;
    if is(b"locked", 0) || !is(b"trackingPosition", 1) {
        return false;
    }
    if is(b"unlimitedTracking", 0) {
        return true;
    }
    let (mut dry, mut hilly) = (0, 0);
    for cell in cells {
        match (cell / 4, cell % 4) {
            // A shade of water tells how deep it is.
            (0 | WATER, _) => {}
            (_, DARKEST) => return false,
            (_, shade) => {
                dry += 1;
                hilly += usize::from(shade != LEVEL);
            }
        }
    }
    hilly * 20 >= dry
}

/// What a frame shows: the cells of its map item, and how they are turned.
type Look = (u128, u8);

/// Map items by number.
struct Items(BTreeMap<i32, Item>);

impl Items {
    fn is_blank(&self, map: i32) -> bool {
        self.0[&map].blank
    }

    fn look(&self, map: i32, turns: u8) -> Look {
        let item = &self.0[&map];
        (item.look, if item.blank { 0 } else { turns })
    }
}

impl MapPixels {
    fn of(columns: usize, tiles: &Tiles, items: &Items) -> Self {
        let mut colors = vec![0; tiles.len() * CELLS];
        for (at, tile) in tiles.iter().enumerate() {
            let Some((map, turns)) = tile else { continue };
            for (place, cell) in places(columns, at, *turns).zip(&items.0[map].cells) {
                colors[place] = *cell;
            }
        }
        MapPixels {
            width: (columns * SIDE) as u32,
            height: (tiles.len() / columns * SIDE) as u32,
            colors,
        }
    }

    fn id(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(self.width.to_be_bytes());
        hash.update(self.height.to_be_bytes());
        hash.update(&self.colors);
        super::patch::hex(&hash.finalize()[..6])
    }

    /// As a PNG file, see-through where nothing is painted.
    #[cfg(feature = "native")]
    pub fn png(&self) -> Result<Vec<u8>, String> {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let pixels: Vec<u8> = self
            .colors
            .iter()
            .flat_map(|cell| map_color(*cell))
            .collect();
        let written = encoder.write_header().and_then(|mut writer| {
            writer.write_image_data(&pixels)?;
            writer.finish()
        });
        written.map_err(|error| error.to_string())?;
        Ok(file)
    }
}

/// Where the cells of the map item at tile `at` are among a picture's, in the
/// map item's own order.
fn places(columns: usize, at: usize, turns: u8) -> impl Iterator<Item = usize> {
    const LAST: usize = SIDE - 1;
    let (left, top) = (at % columns * SIDE, at / columns * SIDE);
    (0..CELLS).map(move |cell| {
        let (x, y) = (cell % SIDE, cell / SIDE);
        let (x, y) = match turns {
            0 => (x, y),
            1 => (LAST - y, x),
            2 => (LAST - x, LAST - y),
            _ => (y, LAST - x),
        };
        (top + y) * columns * SIDE + left + x
    })
}

impl MapPicture {
    /// What its map items get for the picture to look like `new`, which has
    /// the size of `old`, how it looks now. Only those with a cell that looks
    /// different are listed, in the order of their numbers; one that is on
    /// the picture twice gets what is new at the later place.
    pub fn tiles_of(&self, new: &MapPixels, old: &MapPixels) -> Vec<MapTile> {
        let columns = self.columns as usize;
        let mut changed: BTreeMap<i32, Vec<u8>> = BTreeMap::new();
        for tiles in std::iter::once(&self.tiles).chain(&self.copies) {
            for (at, tile) in tiles.iter().enumerate() {
                let Some((map, turns)) = *tile else { continue };
                let mut same = true;
                let cells = places(columns, at, turns).map(|place| {
                    let (new, old) = (new.colors[place], old.colors[place]);
                    if map_color(new) == map_color(old) {
                        return old;
                    }
                    same = false;
                    new
                });
                let colors: Vec<u8> = cells.collect();
                if !same {
                    changed.insert(map, colors);
                }
            }
        }
        let changed = changed.into_iter();
        changed
            .map(|(map, colors)| MapTile { map, colors })
            .collect()
    }
}

// --- files ----------------------------------------------------------------------------

/// The files of a save's map items, by number. All dimensions share them.
pub(super) fn files(save: &Save) -> BTreeMap<i32, usize> {
    let before = match save.version >= OWN_FOLDER {
        true => "data/minecraft/maps/",
        false => "data/map_",
    };
    let files = save.files.iter().enumerate();
    files
        .filter_map(|(index, file)| {
            let number = file.path.strip_prefix(before)?.strip_suffix(".dat")?;
            let map: i32 = number.parse().ok()?;
            (map.to_string() == number).then_some((map, index))
        })
        .collect()
}

/// What `look` makes of the data and the cells of each of these map items,
/// without those that have none the game would show.
pub(super) fn read<T: Send>(
    save: &Save,
    files: &[(i32, usize)],
    look: impl Fn(i32, Tag<'_>, &[u8]) -> Option<T> + Sync + Send,
) -> Result<BTreeMap<i32, T>, String> {
    let read: Vec<Option<(i32, T)>> = files
        .par_iter()
        .with_min_len(16)
        .map_init(
            || save.reader(),
            |reader, (map, file)| {
                let bytes = reader.read(*file);
                let path = &save.files[*file].path;
                let bytes = bytes.map_err(|error| format!("world-changed: {path}: {error}"))?;
                let seen = scan::unpack(&bytes).ok().and_then(|(_, nbt)| {
                    let (data, cells) = painted(&nbt)?;
                    Some((*map, look(*map, data, &nbt[cells])?))
                });
                Ok::<_, String>(seen)
            },
        )
        .collect::<Result<_, _>>()?;
    Ok(read.into_iter().flatten().collect())
}

/// What to say when a map has no such map item, or nothing is on it.
pub(super) fn missing(map: i32) -> String {
    format!("world-changed: There is no map item {map} with a picture.")
}

/// The data in the NBT of a map item, and where its cells are. The game
/// leaves one with more or fewer empty.
fn painted(nbt: &[u8]) -> Option<(Tag<'_>, Range<usize>)> {
    let data = Tag::root(nbt).ok()?.get(b"data")?;
    let colors = data.get(b"colors")?;
    let end = colors.range().end;
    (colors.ty == BYTES && colors.array().len() == CELLS).then(|| (data, end - CELLS..end))
}

/// The file of a map item with the cells of `tile`, in colours a game of
/// `version` knows; `None` when it has them already.
pub(super) fn repainted(
    bytes: &[u8],
    tile: &MapTile,
    version: i32,
) -> Result<Option<Vec<u8>>, String> {
    let (header, nbt) = scan::unpack(bytes)?;
    let (_, cells) = painted(&nbt).ok_or_else(|| missing(tile.map))?;
    let known = palette::known_to(version);
    let mut new = nbt.to_vec();
    for (cell, new) in new[cells].iter_mut().zip(&tile.colors) {
        if cell != new {
            *cell = known[usize::from(*new)];
        }
    }
    if *new == *nbt {
        return Ok(None);
    }
    match header {
        Some(header) => structure::deflate(header, &new).map(Some),
        None => Ok(Some(new)),
    }
}
