//! Each picture once, with every place it hangs and every map item it is on.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

use super::walls::Shown;
use super::{Items, Look, MAX_TILES, MapPicture, MapPixels, PicturePlace, Tiles};

type Looks = Vec<Option<Look>>;

struct Found {
    id: String,
    pixels: MapPixels,
    columns: usize,
    looks: Looks,
    /// The map items of each place where they are on the picture.
    tiles: BTreeSet<Tiles>,
    places: BTreeSet<PicturePlace>,
}

#[derive(Default)]
struct Gallery {
    found: Vec<Found>,
    by_id: HashMap<String, usize>,
    /// Which picture has a look, and at which tile.
    seen: HashMap<Look, Vec<(usize, usize)>>,
    /// The tiles of all.
    size: usize,
}

/// The pictures among `shown`. One that hangs turned or with pieces missing
/// is still that picture.
pub(super) fn of(mut shown: Vec<Shown>, items: &Items) -> Vec<(MapPicture, MapPixels)> {
    shown.retain(|shown| {
        let mut maps = shown.tiles.iter().flatten();
        !maps.all(|(map, _)| items.is_blank(*map))
    });
    let mut hangs: HashMap<(usize, Looks), usize> = HashMap::new();
    for shown in shown.iter().filter(|shown| shown.corner.is_some()) {
        let looks = (shown.columns, looks(shown, items));
        *hangs.entry(looks).or_default() += 1;
    }
    // The one with the most pieces comes first, the way it hangs most often.
    shown.sort_by_cached_key(|shown| {
        let turns = shown
            .tiles
            .iter()
            .flatten()
            .map(|(_, turns)| u32::from(*turns));
        let hangs = hangs.get(&(shown.columns, looks(shown, items)));
        (
            Reverse(turns.clone().count()),
            Reverse(hangs.copied()),
            turns.sum::<u32>(),
        )
    });
    let mut gallery = Gallery::default();
    for shown in shown {
        gallery.add(shown, items);
    }
    let found = gallery.found.into_iter();
    let mut pictures: Vec<(MapPicture, MapPixels)> = found.map(Found::picture).collect();
    pictures.sort_by_key(|(picture, _)| picture.tiles.iter().flatten().min().copied());
    pictures
}

fn looks(shown: &Shown, items: &Items) -> Looks {
    let tiles = shown.tiles.iter();
    tiles
        .map(|tile| tile.map(|(map, turns)| items.look(map, turns)))
        .collect()
}

impl Gallery {
    fn add(&mut self, mut shown: Shown, items: &Items) {
        for _ in 0..4 {
            if let Some((index, row, column)) = self.find(shown.columns, &looks(&shown, items)) {
                return self.found[index].add(&shown, row, column);
            }
            shown = shown.turned_back();
        }
        if self.size + shown.tiles.len() > MAX_TILES {
            return;
        }
        let pixels = MapPixels::of(shown.columns, &shown.tiles, items);
        let id = pixels.id();
        let new = self.found.len();
        let index = *self.by_id.entry(id.clone()).or_insert(new);
        if index == new {
            let looks = looks(&shown, items);
            for (at, look) in looks.iter().enumerate() {
                if let Some(look) = look {
                    self.seen.entry(*look).or_default().push((new, at));
                }
            }
            self.size += looks.len();
            self.found.push(Found {
                id,
                pixels,
                columns: shown.columns,
                looks,
                tiles: BTreeSet::new(),
                places: BTreeSet::new(),
            });
        }
        self.found[index].add(&shown, 0, 0);
    }

    /// The picture that has all of `looks`, and the row and column they begin
    /// at on it.
    fn find(&self, columns: usize, looks: &Looks) -> Option<(usize, usize, usize)> {
        let own = || {
            let looks = looks.iter().enumerate();
            looks.filter_map(|(at, look)| Some((at / columns, at % columns, (*look)?)))
        };
        let seen = |look: &Look| self.seen.get(look).map_or(&[][..], Vec::as_slice);
        let (down, right, rarest) = own().min_by_key(|(.., look)| seen(look).len())?;
        seen(&rarest).iter().find_map(|(index, at)| {
            let Found { columns, looks, .. } = &self.found[*index];
            let row = (at / columns).checked_sub(down)?;
            let column = (at % columns).checked_sub(right)?;
            let same = own().all(|(down, right, look)| {
                let at = (row + down) * columns + column + right;
                column + right < *columns && looks.get(at) == Some(&Some(look))
            });
            same.then_some((*index, row, column))
        })
    }
}

impl Found {
    /// What hangs like this shows it from `row` and `column` on.
    fn add(&mut self, shown: &Shown, row: usize, column: usize) {
        let mut tiles = vec![None; self.looks.len()];
        for (at, tile) in shown.tiles.iter().enumerate() {
            let (down, right) = (at / shown.columns, at % shown.columns);
            tiles[(row + down) * self.columns + column + right] = *tile;
        }
        self.tiles.insert(tiles);
        let corner = shown.corner.iter();
        self.places
            .extend(corner.map(|corner| corner.place(row, column)));
    }

    fn picture(self) -> (MapPicture, MapPixels) {
        let count = |tiles: &Tiles| tiles.iter().flatten().count();
        let whole = self
            .tiles
            .iter()
            .max_by_key(|tiles| (count(tiles), Reverse(*tiles)));
        let tiles = whole.cloned().unwrap_or_default();
        let others = self.tiles.into_iter().map(|others| {
            let others = others.into_iter().zip(&tiles);
            others
                .map(|(other, tile)| other.filter(|_| other != *tile))
                .collect()
        });
        let copies: BTreeSet<Tiles> = others.filter(|others| count(others) > 0).collect();
        let picture = MapPicture {
            id: self.id,
            columns: self.columns as u32,
            rows: (tiles.len() / self.columns) as u32,
            tiles,
            copies: copies.into_iter().collect(),
            places: self.places.into_iter().collect(),
        };
        (picture, self.pixels)
    }
}
