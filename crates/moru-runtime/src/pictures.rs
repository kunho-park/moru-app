//! The pictures of a job's map: as a run reads them, and as a copy of the
//! map has them, with the job's translation drawn in.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moru_core::output::RefusedRow;
use moru_core::scene::Shown;
use moru_core::world::PICTURES;
use moru_core::world::patch::Patch;
use moru_core::world::pictures::{
    MapPicture, MapPixels, MapTile, map_color, nearest_map_color, pictures,
};
use moru_picture::{Canvas, Face, Fonts, Image, Outcome, Weight, redraw};
use moru_translate::JobDir;
use moru_translate::pictures::{Drawn, Read, Readings};

/// In the folder of a job that started from somebody's translation of its
/// map: that translation.
pub const SHARED_PATCH: &str = "shared.moru-map";

/// The translation `job` started from, if it did.
pub fn shared_patch(job: &JobDir) -> Result<Option<Patch>, String> {
    match fs::read(job.dir.join(SHARED_PATCH)) {
        Ok(bytes) => Patch::read(&bytes).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// The pictures of the job's map, by their ids, that the translation it
/// started from has painted already.
pub fn painted(job: &JobDir) -> Result<HashSet<String>, String> {
    let Some(patch) = shared_patch(job)?.filter(|patch| !patch.pictures.is_empty()) else {
        return Ok(HashSet::new());
    };
    let map = Path::new(&job.record.modpack);
    let (tiles, _) = patch.tiles(map)?;
    let new: HashSet<i32> = tiles.iter().map(|tile| tile.map).collect();
    let pictures = pictures(map)?.into_iter().map(|(picture, _)| picture);
    Ok(pictures
        .filter(|picture| maps_of(picture).any(|map| new.contains(&map)))
        .map(|picture| picture.id)
        .collect())
}

/// The numbers of the map items a picture is on.
fn maps_of(picture: &MapPicture) -> impl Iterator<Item = i32> + '_ {
    let copies = picture.copies.iter().flatten();
    let tiles = picture.tiles.iter().chain(copies);
    tiles.filter_map(|tile| tile.map(|(map, _)| map))
}

/// Where what was read in pictures is kept for the person's next jobs.
pub fn readings_dir(data: &Path) -> PathBuf {
    data.join("pictures")
}

/// The pictures of the map at `path` for a run to read; `name` is what the
/// map is called.
pub fn drawn(path: &Path, name: &str) -> Result<Vec<Drawn>, String> {
    let drawn = |(picture, pixels): (MapPicture, MapPixels)| {
        let place = match picture.places.is_empty() {
            true => format!("on a map item in the map \"{name}\""),
            false => format!("on the walls of the map \"{name}\""),
        };
        let shown = picture.places.iter().map(|place| Shown {
            holder: "picture".to_owned(),
            dimension: Some(place.dimension.clone()),
            at: Some(place.block),
            ..Shown::default()
        });
        Drawn {
            file: PICTURES.to_owned(),
            key: picture.id.clone(),
            width: pixels.width,
            height: pixels.height,
            coarse: true,
            place,
            shown: shown.collect(),
            id: picture.id,
            image: Arc::new(move || image(&pixels)),
        }
    };
    Ok(pictures(path)?.into_iter().map(drawn).collect())
}

fn image(pixels: &MapPixels) -> Image {
    Image {
        width: pixels.width,
        height: pixels.height,
        pixels: pixels.colors.iter().map(|cell| map_color(*cell)).collect(),
    }
}

/// A picture with its translation drawn in.
pub struct Redrawn {
    pub pixels: MapPixels,
    /// What the map items it is on get.
    pub tiles: Vec<MapTile>,
    /// The rows whose words are not in it, and why.
    pub left: Vec<RefusedRow>,
}

/// Where the fonts for words in pictures are kept, and whether missing ones
/// may be fetched.
#[derive(Clone, Copy)]
pub struct FontShelf<'a> {
    pub data: &'a Path,
    pub offline: bool,
}

impl<'a> FontShelf<'a> {
    /// The one in moru's folder `data`.
    pub fn of(data: &'a Path) -> Self {
        FontShelf {
            data,
            offline: false,
        }
    }

    /// Fonts for words of these looks in the language `target`.
    pub fn fonts(self, _target: &str, looks: impl IntoIterator<Item = (Face, Weight)>) -> Fonts {
        let _ = looks.into_iter().count();
        let mut fonts = Fonts::new(self.offline);
        let mut files: Vec<_> = std::fs::read_dir(self.data.join("fonts"))
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        files.sort_by_key(|file| file.file_name());
        for file in files {
            let name = file.file_name().into_string().unwrap_or_default();
            let kind = name.split(' ').next().unwrap_or_default().to_owned();
            let (face, pixel) = match kind.split_once('-') {
                Some((face, size)) => (face.to_owned(), size.parse().ok()),
                None => (kind, None),
            };
            let Ok(face) = serde_json::from_value::<Face>(face.into()) else {
                continue;
            };
            if let Ok(bytes) = std::fs::read(file.path()) {
                let _ = fonts.add(bytes, face, pixel);
            }
        }
        fonts
    }
}

/// The looks of the words in `readings`: fonts are needed for these.
pub fn looks(readings: &Readings) -> impl Iterator<Item = (Face, Weight)> + '_ {
    let words = readings.read.values().flat_map(Read::words);
    words.map(|(_, piece)| (piece.face, piece.weight))
}

/// The pictures of a job's map with what was read in them, open to be drawn
/// as often as their rows change.
pub struct Gallery {
    pictures: Vec<(MapPicture, MapPixels)>,
    readings: Readings,
    fonts: Fonts,
}

impl Gallery {
    pub fn open(job: &JobDir, readings: Readings, fonts: FontShelf<'_>) -> Result<Self, String> {
        let record = &job.record;
        let mut pictures = pictures(Path::new(&record.modpack))?;
        pictures.retain(|(picture, _)| readings.read.contains_key(&picture.id));
        Ok(Gallery {
            pictures,
            fonts: fonts.fonts(&record.target, looks(&readings)),
            readings,
        })
    }

    /// How the picture `id` looks in the map.
    pub fn before(&self, id: &str) -> Option<&MapPixels> {
        let mut pictures = self.pictures.iter();
        let (_, pixels) = pictures.find(|(picture, _)| picture.id == id)?;
        Some(pixels)
    }

    /// The picture `id` with what `text` has for the keys of its rows; `None`
    /// when that is nothing.
    pub fn draw<'t>(
        &mut self,
        id: &str,
        text: impl Fn(&str) -> Option<&'t str>,
    ) -> Option<Redrawn> {
        let at = self
            .pictures
            .iter()
            .position(|(picture, _)| picture.id == id)?;
        self.draw_at(at, &text)
    }

    /// All of them, one after another.
    pub fn draw_all<'t>(
        &mut self,
        text: impl Fn(&str) -> Option<&'t str>,
    ) -> impl Iterator<Item = Redrawn> {
        (0..self.pictures.len()).filter_map(move |at| self.draw_at(at, &text))
    }

    fn draw_at<'t>(
        &mut self,
        at: usize,
        text: &impl Fn(&str) -> Option<&'t str>,
    ) -> Option<Redrawn> {
        let (picture, before) = &self.pictures[at];
        let read = &self.readings.read[&picture.id];
        let texts = read.texts(text);
        if texts.iter().all(Option::is_none) {
            return None;
        }
        let (after, outcomes) = letter(before, read, &texts, &mut self.fonts);
        let left = outcomes.iter().enumerate().filter_map(|(at, outcome)| {
            let why = match outcome {
                Outcome::NotFound => NOT_FOUND,
                Outcome::NoFont => NO_FONT,
                Outcome::Kept | Outcome::Set { .. } => return None,
            };
            Some(RefusedRow {
                source_path: read.file.clone(),
                key: read.row(at),
                reasons: vec![why.to_owned()],
            })
        });
        Some(Redrawn {
            tiles: picture.tiles_of(&after, before),
            left: left.collect(),
            pixels: after,
        })
    }
}

const NOT_FOUND: &str = "the letters of this text were not found in its picture";
const NO_FONT: &str = "no font has the letters of this translation";

fn letter(
    before: &MapPixels,
    read: &Read,
    texts: &[Option<&str>],
    fonts: &mut Fonts,
) -> (MapPixels, Vec<Outcome>) {
    let colour = |rgb: [u8; 3]| {
        let [r, g, b, _] = map_color(nearest_map_color(rgb));
        [r, g, b]
    };
    let old = image(before);
    let canvas = Canvas {
        image: &old,
        plate: None,
        nearest: Some(&colour),
        coarse: read.coarse,
    };
    let (new, outcomes) = redraw(&canvas, &read.reading, texts, fonts);
    let cells = new.pixels.iter().zip(&old.pixels).zip(&before.colors);
    let cells = cells.map(|((new, old), cell)| match *new {
        same if same == *old => *cell,
        [_, _, _, 0..128] => 0,
        [r, g, b, _] => nearest_map_color([r, g, b]),
    });
    let after = MapPixels {
        colors: cells.collect(),
        ..*before
    };
    (after, outcomes)
}
