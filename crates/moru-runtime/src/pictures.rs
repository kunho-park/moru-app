//! The pictures of a job, as a run reads them and with the job's translation
//! drawn in: those on the map items of a map, and those a modpack's menus and
//! guide books show.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moru_core::archive::{self, Overlay};
use moru_core::handlers::file_name;
use moru_core::output::RefusedRow;
use moru_core::scanner::ScanResult;
use moru_core::scene::Shown;
use moru_core::textures::{Rgba, id_of};
use moru_core::world::PICTURES;
use moru_core::world::patch::Patch;
use moru_core::world::pictures::{
    MapPicture, MapPixels, MapTile, map_color, nearest_map_color, pictures,
};
use moru_picture::{Canvas, Fonts, Image, Outcome, Piece, redraw};
use moru_translate::JobDir;
use moru_translate::pictures::{Drawn, Read, Readings, Redraw};
use moru_translate::review::Review;
use moru_translate::run::PackFacts;

use crate::lettering::{Lettering, Look};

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

/// The pictures a scan found, for a run to read. `overlay` is what the scan
/// read some files as.
pub fn drawn(scan: &ScanResult, overlay: Option<&Arc<Overlay>>) -> Result<Vec<Drawn>, String> {
    let name = PackFacts::of(scan).name;
    match scan.map {
        Some(_) => on_maps(Path::new(&scan.modpack_path), &name),
        None => Ok(in_files(scan, &name, overlay)),
    }
}

fn on_maps(map: &Path, name: &str) -> Result<Vec<Drawn>, String> {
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
            also: Vec::new(),
            width: pixels.width,
            height: pixels.height,
            coarse: true,
            place,
            shown: shown.collect(),
            id: picture.id,
            image: Arc::new(move || image(&pixels)),
        }
    };
    Ok(pictures(map)?.into_iter().map(drawn).collect())
}

/// Pictures that are the same are one, read once.
fn in_files(scan: &ScanResult, name: &str, overlay: Option<&Arc<Overlay>>) -> Vec<Drawn> {
    let root: Arc<Path> = Path::new(&scan.modpack_path).into();
    let mods = scan.mods.iter();
    let mods: HashMap<&str, &str> = mods
        .filter_map(|jar| Some((jar.path.as_str(), jar.name.as_deref()?)))
        .collect();
    let mut drawn: Vec<Drawn> = Vec::new();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for texture in &scan.textures {
        let place = match seen.entry(&texture.id) {
            Entry::Occupied(first) => {
                drawn[*first.get()].also.push(texture.path.clone());
                continue;
            }
            Entry::Vacant(place) => place,
        };
        place.insert(drawn.len());
        let place = match archive::split_member(&texture.path) {
            Some((jar, member)) => {
                let owner = mods.get(jar).copied().unwrap_or_else(|| file_name(jar));
                format!("on a screen of \"{owner}\", in {member}")
            }
            None => format!(
                "in the menus of the modpack \"{name}\", in {}",
                texture.path
            ),
        };
        let (root, path, overlay) = (root.clone(), texture.path.clone(), overlay.cloned());
        drawn.push(Drawn {
            id: texture.id.clone(),
            file: texture.path.clone(),
            key: texture.id.clone(),
            also: Vec::new(),
            width: texture.width,
            height: texture.height,
            coarse: texture.coarse,
            place,
            shown: Vec::new(),
            // One that went away meanwhile has nothing to read.
            image: Arc::new(move || {
                let png = archive::read_path_over(&root, &path, overlay.as_deref()).ok();
                png.and_then(|png| open(&png)).unwrap_or(Image {
                    width: 1,
                    height: 1,
                    pixels: vec![[0; 4]],
                })
            }),
        });
    }
    drawn
}

fn open(png: &[u8]) -> Option<Image> {
    let Rgba {
        width,
        height,
        pixels,
    } = Rgba::read(png)?;
    Some(Image {
        width,
        height,
        pixels,
    })
}

fn image(pixels: &MapPixels) -> Image {
    Image {
        width: pixels.width,
        height: pixels.height,
        pixels: pixels.colors.iter().map(|cell| map_color(*cell)).collect(),
    }
}

/// A picture as somebody sees it.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// As a PNG file.
    pub png: Vec<u8>,
}

/// A picture with its translation drawn in.
pub struct Redrawn {
    pub now: Now,
    /// The rows whose words are not in it, and why.
    pub left: Vec<RefusedRow>,
}

/// What is new for whatever shows the picture; nothing when it stays as it
/// was.
pub enum Now {
    OnMaps(MapPixels, Vec<MapTile>),
    /// A PNG and the files it is for.
    InFiles(Vec<u8>, Vec<String>),
}

impl Now {
    pub fn png(self) -> Result<Vec<u8>, String> {
        match self {
            Now::OnMaps(pixels, _) => pixels.png(),
            Now::InFiles(png, _) => Ok(png),
        }
    }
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
}

fn look(read: &Read, piece: &Piece) -> Look {
    Look {
        face: piece.face,
        weight: piece.weight,
        coarse: read.coarse,
    }
}

/// The pictures of a job with what was read in them, open to be drawn as
/// often as their rows change.
pub struct Gallery {
    from: From,
    readings: Readings,
    lettering: Lettering,
}

enum From {
    Map(Vec<(MapPicture, MapPixels)>),
    Pack(PathBuf, Option<Arc<Overlay>>),
}

impl Gallery {
    /// Blocking: fonts that aren't on the shelf yet are fetched. One that
    /// can't be had fails nothing: words that need it stay as they are.
    pub fn open(job: &JobDir, readings: Readings, fonts: FontShelf<'_>) -> Result<Self, String> {
        let record = &job.record;
        let root = Path::new(&record.modpack);
        let from = if record.options.map {
            let mut pictures = pictures(root)?;
            pictures.retain(|(picture, _)| readings.read.contains_key(&picture.id));
            From::Map(pictures)
        } else {
            let overlay = crate::originals::lent(root, &record.source);
            From::Pack(root.to_owned(), overlay)
        };
        let looks = readings
            .read
            .values()
            .flat_map(|read| read.words().map(|(_, piece)| look(read, piece)));
        let FontShelf { data, offline } = fonts;
        let lettering = Lettering::prepare(data, &record.target, looks, offline, &|| false)
            .expect("nothing stops it");
        Ok(Gallery {
            from,
            readings,
            lettering,
        })
    }

    /// Whether all its fonts are here. Opened again, it may get the others.
    pub fn has_fonts(&self) -> bool {
        self.lettering.is_whole()
    }

    /// How the picture `id` looks in the game.
    pub fn before(&self, id: &str) -> Option<Picture> {
        let (width, height, png) = match &self.from {
            From::Map(pictures) => {
                let (_, pixels) = pictures.iter().find(|(picture, _)| picture.id == id)?;
                (pixels.width, pixels.height, pixels.png().ok()?)
            }
            From::Pack(root, overlay) => {
                let read = self.readings.read.get(id)?;
                let png = file(root, overlay.as_deref(), id, read)?;
                (read.width, read.height, png)
            }
        };
        Some(Picture { width, height, png })
    }

    /// The picture `id` with what `text` has for the keys of its rows, or as
    /// it was when that came out wrong; `None` when it is nothing.
    pub fn draw<'t>(
        &mut self,
        id: &str,
        text: impl Fn(&str) -> Option<&'t str>,
    ) -> Option<Redrawn> {
        let read = self.readings.read.get(id)?;
        let mut texts = read.texts(text);
        if texts.iter().all(Option::is_none) {
            return None;
        }
        let row = |at: usize, why: String| RefusedRow {
            source_path: read.file.clone(),
            key: read.row(at),
            reasons: vec![why],
        };
        let mut left = Vec::new();
        if read.spoiled_by(&texts) {
            for (at, text) in texts.iter_mut().enumerate() {
                left.extend(text.take().map(|_| row(at, SPOILED.to_owned())));
            }
        }
        for (at, piece) in read.words() {
            if texts[at].is_some()
                && let Some(why) = self.lettering.lacks(look(read, piece))
            {
                texts[at] = None;
                left.push(row(at, why));
            }
        }
        let fonts = &mut self.lettering.fonts;
        let (now, outcomes) = match &self.from {
            From::Map(pictures) => {
                let (picture, before) = pictures.iter().find(|(picture, _)| picture.id == id)?;
                let (after, outcomes) = on_map(before, read, &texts, fonts);
                let tiles = picture.tiles_of(&after, before);
                (Now::OnMaps(after, tiles), outcomes)
            }
            From::Pack(root, overlay) => {
                let png = file(root, overlay.as_deref(), id, read)?;
                in_file(png, read, &texts, fonts)?
            }
        };
        left.extend(outcomes.iter().enumerate().filter_map(|(at, outcome)| {
            let why = match outcome {
                Outcome::NotFound => NOT_FOUND,
                Outcome::NoFont => NO_FONT,
                Outcome::Colours => COLOURS,
                Outcome::Unclear => UNCLEAR,
                Outcome::Faint => FAINT,
                Outcome::Kept | Outcome::Set { .. } => return None,
            };
            Some(row(at, why.to_owned()))
        }));
        Some(Redrawn { now, left })
    }

    /// All of them, one after another.
    pub fn draw_all<'t>(
        &mut self,
        text: impl Fn(&str) -> Option<&'t str>,
    ) -> impl Iterator<Item = Redrawn> {
        let ids: Vec<String> = self.readings.read.keys().cloned().collect();
        ids.into_iter().filter_map(move |id| self.draw(&id, &text))
    }
}

const NOT_FOUND: &str = "the letters of this text were not found in its picture";
const NO_FONT: &str = "no font has the letters of this translation";
const COLOURS: &str = "its letters have more colours than new ones could";
const UNCLEAR: &str = "its letters can't be told from what they stand on";
const FAINT: &str = "a translation would hardly be seen in its place";
const SPOILED: &str = "the translation came out wrong in its picture";

impl Redraw for Gallery {
    fn redrawn(&mut self, id: &str, texts: &HashMap<&str, &str>) -> Option<(Image, Vec<String>)> {
        let Redrawn { now, left } = self.draw(id, |key| texts.get(key).copied())?;
        let new = match now {
            Now::OnMaps(pixels, _) => image(&pixels),
            Now::InFiles(png, _) => open(&png)?,
        };
        Some((new, left.into_iter().map(|row| row.key).collect()))
    }
}

/// What a run draws a job's pictures with, to have them looked at once more.
/// `data` is moru's folder, where the fonts are.
pub fn redraws(
    data: &Path,
    offline: bool,
) -> impl Fn(&JobDir, Readings) -> Result<Box<dyn Redraw>, String> + Sync {
    move |job, readings| {
        let gallery = Gallery::open(job, readings, FontShelf { data, offline })?;
        Ok(Box::new(gallery))
    }
}

/// How many of the job's pictures stay as they were: nobody could read them,
/// or their translation came out wrong and nobody changed it since.
pub fn left_alone(job: &JobDir) -> usize {
    let Ok(readings) = Readings::load(job) else {
        return 0;
    };
    let unread = readings.unread.len();
    if readings.spoiled().next().is_none() {
        return unread;
    }
    let files = readings.files(&job.record.source, &job.record.target);
    let Ok((rows, _)) = Review::new(job).file_outputs(&files) else {
        return unread;
    };
    let text = |key: &str| rows.iter().find_map(|file| file.fresh.get(key));
    let spoiled = readings.spoiled().filter(|(_, read)| {
        let texts = read.texts(|key| text(key).map(String::as_str));
        read.spoiled_by(&texts)
    });
    unread + spoiled.count()
}

/// The file of the picture `id`, unless it is another one by now.
fn file(root: &Path, overlay: Option<&Overlay>, id: &str, read: &Read) -> Option<Vec<u8>> {
    let png = archive::read_path_over(root, &read.file, overlay).ok()?;
    (id_of(&png) == id).then_some(png)
}

fn in_file(
    png: Vec<u8>,
    read: &Read,
    texts: &[Option<&str>],
    fonts: &mut Fonts,
) -> Option<(Now, Vec<Outcome>)> {
    let old = open(&png)?;
    let canvas = Canvas {
        image: &old,
        plate: None,
        nearest: None,
        coarse: read.coarse,
    };
    let (new, outcomes) = redraw(&canvas, &read.reading, texts, fonts);
    if new == old {
        return Some((Now::InFiles(png, Vec::new()), outcomes));
    }
    let new = Rgba {
        width: new.width,
        height: new.height,
        pixels: new.pixels,
    };
    let files = std::iter::once(&read.file).chain(&read.also);
    let now = Now::InFiles(new.png(), files.cloned().collect());
    Some((now, outcomes))
}

fn on_map(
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

#[cfg(test)]
mod tests {
    use moru_core::archive::{NewMember, write_zip};
    use moru_core::scanner::Scanner;

    use super::*;

    /// Two mods often ship the same screen; it is read and paid for once, and
    /// both get what is drawn.
    #[test]
    fn a_picture_in_two_places_is_read_once() {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path().join("Anvil Pack");
        let picture = |shade: u8| Rgba {
            width: 64,
            height: 64,
            pixels: vec![[shade, 90, 90, 255]; 64 * 64],
        };
        for (path, shade) in [
            ("config/fancymenu/assets/a.png", 10),
            ("config/fancymenu/assets/b.png", 200),
            ("kubejs/assets/x/textures/gui/a.png", 10),
        ] {
            let path = pack.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, picture(shade).png()).unwrap();
        }
        let scan = |overlay: Option<&Overlay>| {
            let scanner = Scanner::new("en_us", "ko_kr", &[]).with_pictures(true);
            match overlay {
                Some(overlay) => scanner.scan_over(&pack, overlay),
                None => scanner.scan(&pack),
            }
            .unwrap()
        };
        let found = drawn(&scan(None), None).unwrap();
        let [first, second] = &found[..] else {
            panic!("{} pictures", found.len());
        };
        let mut files = first.also.clone();
        files.push(first.file.clone());
        files.sort();
        assert_eq!(
            files,
            [
                "config/fancymenu/assets/a.png",
                "kubejs/assets/x/textures/gui/a.png"
            ]
        );
        assert_eq!(first.id, first.key);
        assert_eq!((first.image)().pixels[0], [10, 90, 90, 255]);
        assert_eq!(second.file, "config/fancymenu/assets/b.png");
        assert_eq!(
            second.place,
            "in the menus of the modpack \"Anvil Pack\", in config/fancymenu/assets/b.png"
        );

        // While a translation is in the game, the pictures are what they were.
        let mut overlay = Overlay::default();
        let before = picture(77).png();
        overlay.insert("config/fancymenu/assets/b.png".into(), Some(before));
        let scan = scan(Some(&overlay));
        let overlay = Arc::new(overlay);
        let found = drawn(&scan, Some(&overlay)).unwrap();
        assert_eq!((found[1].image)().pixels[0], [77, 90, 90, 255]);
    }

    #[test]
    fn a_picture_of_a_mod_is_named_for_it() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("pack/mods");
        fs::create_dir_all(&mods).unwrap();
        let mut picture = Rgba {
            width: 160,
            height: 32,
            pixels: vec![[60, 60, 60, 255]; 160 * 32],
        };
        // "EXIT EXIT" in dots of two pixels.
        const LETTERS: [[u8; 7]; 4] = [
            [31, 16, 16, 30, 16, 16, 31],
            [17, 10, 4, 4, 4, 10, 17],
            [14, 4, 4, 4, 4, 4, 14],
            [31, 4, 4, 4, 4, 4, 4],
        ];
        for (at, letter) in LETTERS.iter().chain(&LETTERS).enumerate() {
            for (x, y) in (0..14).flat_map(|y| (0..10).map(move |x| (x, y))) {
                if letter[y / 2] >> (4 - x / 2) & 1 == 1 {
                    let left = 10 + at * 14 + at / 4 * 8;
                    picture.pixels[(y + 9) * 160 + left + x] = [240, 240, 240, 255];
                }
            }
        }
        let png = picture.png();
        let members = [
            (
                "fabric.mod.json",
                &br#"{"id": "anvil", "name": "Anvil Works"}"#[..],
            ),
            ("assets/anvil/textures/gui/title.png", &png),
        ];
        let members = members.map(|(name, data)| NewMember {
            name,
            data,
            deflate: false,
        });
        fs::write(mods.join("anvil.jar"), write_zip(&members).unwrap()).unwrap();
        let scanner = Scanner::new("en_us", "ko_kr", &[]).with_pictures(true);
        let scan = scanner.scan(&temp.path().join("pack")).unwrap();
        let found = drawn(&scan, None).unwrap();
        assert_eq!(
            found[0].place,
            "on a screen of \"Anvil Works\", in assets/anvil/textures/gui/title.png"
        );
    }
}
