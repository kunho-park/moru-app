//! Pictures of a modpack that may have words in them: what its menus and
//! guide books show, what the pack's maker added, and whatever its quests and
//! menus name. Whether they do, only somebody who looks can tell; here the
//! thousands without anything like a line of letters go.

mod lettered;

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use lettered::lettered;

use crate::handlers::is_locale_part;
use crate::world::PICTURES;

/// Files and pictures larger than this are not looked at.
pub(crate) const MAX_BYTES: u64 = 24 * 1024 * 1024;
const MAX_PIXELS: u64 = 40_000_000;
/// The least a word needs.
const MIN_SIDE: u32 = 16;
const MIN_PIXELS: u64 = 1024;
/// The least for a picture that is looked at whatever is in it: smaller ones
/// are icons.
const MIN_OWN: u64 = 2048;
/// What is no wider has icons on it, and some of them are letters.
const ICONS: u32 = 64;

/// A picture that may have words in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Texture {
    /// As a scan names its files: `config/fancymenu/assets/exit.png`,
    /// `mods/a.jar!/assets/a/textures/gui/title.png`.
    pub path: String,
    /// The same for the same bytes.
    pub id: String,
    pub width: u32,
    pub height: u32,
    /// Drawn pixel by pixel, without soft edges.
    pub coarse: bool,
}

/// Straight RGBA, row by row from the top left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

impl Rgba {
    /// What a PNG shows. `None` for one that is broken, moves or is too
    /// large.
    pub fn read(png: &[u8]) -> Option<Self> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
        decoder.set_transformations(
            png::Transformations::EXPAND
                | png::Transformations::STRIP_16
                | png::Transformations::ALPHA,
        );
        let mut reader = decoder.read_info().ok()?;
        let info = reader.info();
        let (width, height) = (info.width, info.height);
        if info.animation_control.is_some() || !fits(width, height) {
            return None;
        }
        let mut bytes = vec![0; reader.output_buffer_size()?];
        let frame = reader.next_frame(&mut bytes).ok()?;
        let samples = bytes[..frame.buffer_size()].chunks_exact(frame.color_type.samples());
        let pixels = samples.map(|sample| match *sample {
            [r, g, b, a] => [r, g, b, a],
            [r, g, b] => [r, g, b, 255],
            [grey, a] => [grey, grey, grey, a],
            _ => [sample[0], sample[0], sample[0], 255],
        });
        Some(Rgba {
            width,
            height,
            pixels: pixels.collect(),
        })
    }

    pub fn png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .and_then(|mut writer| writer.write_image_data(self.pixels.as_flattened()))
            .expect("a picture of some size fits into memory");
        out
    }
}

fn fits(width: u32, height: u32) -> bool {
    let pixels = u64::from(width) * u64::from(height);
    width >= MIN_SIDE && height >= MIN_SIDE && (MIN_PIXELS..=MAX_PIXELS).contains(&pixels)
}

/// Whether the rows of the file `path` are the words in a picture: in one of
/// a modpack, or in those on a map's map items.
pub fn is_picture(path: &str) -> bool {
    path == PICTURES || path.to_ascii_lowercase().ends_with(".png")
}

/// What a picture is known by, wherever it is.
pub fn id_of(png: &[u8]) -> String {
    let digest = Sha256::digest(png);
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Look at the picture `png` called `path`: `None` when nobody can read a
/// word in it. Of the pack's `own` ones, which are few and have letters of
/// every kind, only the size counts.
pub(crate) fn look(path: &str, png: &[u8], own: bool) -> Option<Texture> {
    // The size stands right behind the signature and the header's name.
    let size: [u8; 8] = png.get(16..24)?.try_into().ok()?;
    let [width, height] = [0, 4].map(|at| {
        let bytes = size[at..at + 4].try_into().expect("four bytes");
        u32::from_be_bytes(bytes)
    });
    if png.len() as u64 > MAX_BYTES || width <= ICONS || !fits(width, height) {
        return None;
    }
    if own && u64::from(width) * u64::from(height) < MIN_OWN {
        return None;
    }
    let image = Rgba::read(png)?;
    (own || lettered(&image)).then(|| Texture {
        path: path.to_owned(),
        id: id_of(png),
        width,
        height,
        coarse: is_coarse(&image),
    })
}

/// Whether single pixels show in the game. A small picture is blown up there;
/// in a larger one the edges tell, across a soft one there are pixels in
/// between.
fn is_coarse(image: &Rgba) -> bool {
    const SMALL: u32 = 256;
    const EDGE: i32 = 60;
    if image.width.max(image.height) <= SMALL {
        return true;
    }
    let bright = |[r, g, b, a]: [u8; 4]| match a {
        0..128 => -EDGE,
        _ => (i32::from(r) * 77 + i32::from(g) * 150 + i32::from(b) * 29) >> 8,
    };
    let (mut hard, mut soft) = (0usize, 0usize);
    for row in image.pixels.chunks_exact(image.width as usize) {
        for near in row.windows(4) {
            let [a, b, c, d] = [near[0], near[1], near[2], near[3]].map(bright);
            let whole = d - a;
            if whole.abs() < EDGE {
                continue;
            }
            // How much of the way is made in each step, in fifths.
            let steps = [b - a, c - b, d - c].map(|step| step * 5 / whole);
            if matches!(steps, [0, 4..=6, 0]) {
                hard += 1;
            } else if steps.iter().all(|step| (0..4).contains(step)) {
                soft += 1;
            }
        }
    }
    hard > soft
}

/// Folders and words in names that say a player reads or looks at it.
const SHOWN: [&str; 56] = [
    "ae2guide",
    "banner",
    "book",
    "books",
    "button",
    "buttons",
    "chapter",
    "chapters",
    "credits",
    "doc",
    "docs",
    "documentation",
    "gui",
    "guide",
    "guidebook",
    "guidebooks",
    "guides",
    "guis",
    "help",
    "hud",
    "image",
    "images",
    "info",
    "instructions",
    "intro",
    "journal",
    "loading",
    "logo",
    "manual",
    "manuals",
    "menu",
    "menus",
    "news",
    "overlay",
    "overlays",
    "painting",
    "paintings",
    "patchouli",
    "poster",
    "posters",
    "quest",
    "quests",
    "screen",
    "screens",
    "slides",
    "slideshow",
    "slideshows",
    "splash",
    "tip",
    "tips",
    "title",
    "tutorial",
    "tutorials",
    "ui",
    "warning",
    "welcome",
];

/// Folders of what is no page and no screen. Letters on them are brands and
/// serial numbers, or the glyphs of a font.
const NOT_SHOWN: [&str; 52] = [
    "ammo",
    "armor",
    "atlas",
    "atlases",
    "attachment",
    "backup",
    "backups",
    "block",
    "blocks",
    "cache",
    "colormap",
    "custom",
    "effect",
    "effects",
    "entities",
    "entity",
    "environment",
    "fluid",
    "fluids",
    "font",
    "fonts",
    "glyph",
    "glyphs",
    "gun",
    "icon",
    "icons",
    "item",
    "items",
    "mob_effect",
    "mob_effects",
    "model",
    "models",
    "optifine",
    "panorama",
    "panoramas",
    "particle",
    "particles",
    "saves",
    "screenshot",
    "screenshots",
    "shader",
    "shaders",
    "skin",
    "skins",
    "spritesheet",
    "spritesheets",
    "terrain",
    "tilemap",
    "tiles",
    "trims",
    "unicode",
    "vehicle",
];

/// Whether the picture at `path`, in an archive or below a pack, is one a
/// player would look at. In a pack's own folders only what is certainly
/// none is left out; a mod has thousands of others.
pub(crate) fn may_be_read(path: &str, own: bool) -> bool {
    let path = path.to_ascii_lowercase();
    let Some(path) = path.strip_suffix(".png") else {
        return false;
    };
    let parts: Vec<&str> = path.split('/').collect();
    // What stands before the assets says whose they are, not what.
    let assets = parts.iter().position(|part| *part == "assets");
    let below = assets.and_then(|at| parts.get(at + 2..));
    let parts = below.filter(|parts| !parts.is_empty()).unwrap_or(&parts);
    let Some((name, folders)) = parts.split_last() else {
        return false;
    };
    let words = |part: &'_ str| -> Vec<String> {
        part.split(['_', '-', '.', ' '])
            .map(str::to_owned)
            .collect()
    };
    if folders.iter().any(|folder| NOT_SHOWN.contains(folder)) {
        return false;
    }
    own || folders.iter().any(|folder| {
        SHOWN.contains(folder)
            || words(folder)
                .iter()
                .any(|word| SHOWN.contains(&word.as_str()))
    }) || words(name)
        .iter()
        .any(|word| SHOWN.contains(&word.as_str()))
}

/// The language a guide book has the picture at `path` for, when it lies in the
/// folder of one: `ae2guide/_es_es/pic/terminal.png`.
pub(crate) fn language(path: &str) -> Option<&str> {
    let folders = path.rsplit('/').skip(1);
    let mut languages = folders.filter_map(|folder| folder.strip_prefix('_'));
    languages.find(|language| is_locale_part(language))
}

/// The pictures that quests, menus and other texts of a pack name.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Named {
    /// `ours:textures/text/notice.png` as `ours/textures/text/notice.png`,
    /// below the assets of any pack or mod.
    pub(crate) assets: HashSet<String>,
    /// `[source:local]/config/menu/title.png` as its path in the game's
    /// folder.
    pub(crate) files: HashSet<String>,
}

impl Named {
    /// Those in one of the pack's files, without items, blocks and whatever
    /// else the game itself keeps in a folder of its own.
    pub(crate) fn by(file: &[u8]) -> Self {
        static NAME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?-u)\[source:local\]/?([^\r\n]+?\.png)|([a-z0-9_.-]+):((?:[a-z0-9_.-]+/)+[a-z0-9_.-]+\.png)",
            )
            .expect("the pattern of a picture's name compiles")
        });
        let mut named = Named::default();
        for name in NAME.captures_iter(file) {
            let part = |at| {
                name.get(at)
                    .and_then(|part| str::from_utf8(part.as_bytes()).ok())
            };
            if let Some(file) = part(1) {
                named.files.insert(file.to_owned());
            } else if let (Some(namespace), Some(path)) = (part(2), part(3)) {
                let below = path.strip_prefix("textures/").unwrap_or(path);
                let folder = below.split('/').next().unwrap_or_default();
                if !NOT_SHOWN.contains(&folder) {
                    named.assets.insert(format!("{namespace}/{path}"));
                }
            }
        }
        named
    }

    pub(crate) fn add(&mut self, other: Named) {
        self.assets.extend(other.assets);
        self.files.extend(other.files);
    }
}

/// The pictures a font definition takes its letters from.
pub(crate) fn glyphs(font: &[u8]) -> Vec<String> {
    #[derive(Deserialize)]
    struct Font {
        providers: Vec<Provider>,
    }
    #[derive(Deserialize)]
    struct Provider {
        file: Option<String>,
    }
    let font = font.strip_prefix(b"\xef\xbb\xbf").unwrap_or(font);
    let Ok(font) = serde_json::from_slice::<Font>(font) else {
        return Vec::new();
    };
    let files = font
        .providers
        .into_iter()
        .filter_map(|provider| provider.file);
    files
        .map(|file| {
            let (namespace, path) = file.split_once(':').unwrap_or(("minecraft", &file));
            format!("assets/{namespace}/textures/{path}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_player_looks_at_is_looked_at() {
        for path in [
            "assets/a/textures/gui/title.png",
            "assets/a/textures/gui/sprites/button/exit.png",
            "assets/a/textures/patchouli/altar.png",
            "assets/a/textures/screen_exit.png",
            "assets/a/ae2guide/items/terminal.png",
            "assets/gui/books/page.png",
        ] {
            assert_eq!(
                may_be_read(path, false),
                !path.contains("/items/"),
                "{path}"
            );
        }
        for path in [
            "assets/a/textures/item/guide_book.png",
            "assets/a/textures/entity/poster.png",
            "assets/a/textures/font/title.png",
            "assets/a/textures/misc/shade.png",
            "assets/gui/textures/stone.png",
            "assets/a/textures/gui/title.jpg",
        ] {
            assert!(!may_be_read(path, false), "{path}");
        }
        for path in [
            "config/fancymenu/assets/exit.png",
            "kubejs/assets/kubejs/textures/chapter_one.png",
            "resourcepacks/Ours/assets/a/textures/misc/notice.png",
        ] {
            assert!(may_be_read(path, true), "{path}");
        }
        for path in [
            "kubejs/assets/kubejs/textures/item/coin.png",
            "config/fancymenu/panoramas/day/panorama_0.png",
        ] {
            assert!(!may_be_read(path, true), "{path}");
        }
    }

    #[test]
    fn quests_and_menus_name_pictures_in_their_own_ways() {
        let file = br#"
            images: [{ image: "ours:textures/text/notice.png", width: 8.0d }]
            "quest.1.image0": "{image:ours:textures/pages/icons/map.png width:100}"
            source = [source:local]/config/fancymenu/assets/New World.png
            background = [source:location]ours:textures/menu.png
            icon: "ours:textures/item/coin.png", "minecraft:textures/block/stone.png"
            web: "https://example.org/a.png", "ours:textures/text/sound.ogg"
        "#;
        let named = Named::by(file);
        let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let assets: HashSet<String> = set(&[
            "ours/textures/text/notice.png",
            "ours/textures/pages/icons/map.png",
            "ours/textures/menu.png",
        ]);
        assert_eq!(named.assets, assets);
        let files: HashSet<String> = set(&["config/fancymenu/assets/New World.png"]);
        assert_eq!(named.files, files);
    }

    #[test]
    fn the_letters_of_a_font_are_known_by_its_definition() {
        let font = br#"{"providers": [
            {"type": "bitmap", "file": "a:gui/letters.png", "ascent": 7, "chars": ["AB"]},
            {"type": "reference", "id": "minecraft:default"},
            {"type": "bitmap", "file": "font/ascii.png", "ascent": 7, "chars": ["AB"]}
        ]}"#;
        assert_eq!(
            glyphs(font),
            [
                "assets/a/textures/gui/letters.png",
                "assets/minecraft/textures/font/ascii.png"
            ]
        );
        assert!(glyphs(b"no font").is_empty());
    }
}
