//! How wide letters are: in the game's own font, and in those the map brings
//! in its resource pack.
//! https://minecraft.wiki/w/Font

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek};

use zip::ZipArchive;

use crate::font::halves;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{self, Kind, Parse, Value};
use crate::world::resources::asset;
use crate::world::save::Save;
use crate::world::scan;
use crate::world::visit::id_of;

/// Java 1.19, before which every font had the same space.
const SPACES: i32 = 3105;
const SPACE: f32 = 4.0;
/// The box in place of a letter that a font doesn't have.
const BOX: f32 = 6.0;
/// A font with fewer letters is pictures, and a copy gives it no others.
const ALPHABET: usize = 20;
/// Fonts inside of fonts, which the game follows to no end.
const DEEP: usize = 8;

#[derive(Default)]
pub(super) struct Fonts {
    /// By their IDs, without the game's own namespace.
    own: HashMap<String, Font>,
    /// Whether a space is one everywhere.
    spaces: bool,
}

#[derive(Debug, Default)]
struct Font {
    /// Pixels a line moves on after each letter.
    advances: HashMap<char, f32>,
    behind: Behind,
}

/// Where a font has the letters from that it doesn't have itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Behind {
    #[default]
    Nothing,
    /// The game's own font.
    Games,
    /// A file that isn't measured here.
    Unknown,
}

/// A part of a font as its file has it.
enum Part {
    Letters(Vec<(char, f32)>),
    /// Another font.
    Font(String),
    Unknown,
}

impl Fonts {
    /// Those in the resource pack of `save`, and in the packs that were shared
    /// with it.
    pub fn of(save: &Save) -> Self {
        let mut parts: HashMap<String, Vec<Part>> = HashMap::new();
        let own = scan::resources(save).and_then(|index| save.reader().read(index).ok());
        if let Some(mut pack) = own.and_then(|bytes| scan::open_pack(bytes).ok()) {
            read(&mut pack, &mut parts);
        }
        for (_, mut pack) in save.beside() {
            read(&mut pack, &mut parts);
        }
        let whole = |id: &String| {
            let mut font = Font::default();
            gather(id, &parts, &mut font, DEEP);
            let letters = font.advances.keys().filter(|c| c.is_ascii_alphabetic());
            if font.behind == Behind::Nothing && letters.count() >= ALPHABET {
                font.behind = Behind::Games;
            }
            (id.clone(), font)
        };
        Fonts {
            own: parts.keys().map(whole).collect(),
            spaces: save.version < SPACES,
        }
    }

    /// Pixels a line moves on after `c` in `font`, and whether that is sure.
    pub fn width(&self, font: Option<&str>, c: char, bold: bool) -> (f32, bool) {
        let thicker = f32::from(u8::from(bold));
        if self.spaces && c == ' ' {
            return (SPACE + thicker, true);
        }
        let games = halves(c, bold) as f32 / 2.0;
        let id = font.map_or("default", bare);
        let Some(own) = self.own.get(id) else {
            return (games, id == "default");
        };
        match (own.advances.get(&c), own.behind) {
            (Some(advance), _) => (advance + thicker, true),
            (None, Behind::Games) => (games, true),
            (None, Behind::Nothing) => (BOX + thicker, true),
            (None, Behind::Unknown) => (games, false),
        }
    }
}

/// Add the fonts of `pack` to those of the packs above it.
fn read<R: Read + Seek>(pack: &mut ZipArchive<R>, parts: &mut HashMap<String, Vec<Part>>) {
    let mut files = BTreeMap::new();
    for index in 0..pack.len() {
        if let Some(Ok(name)) = pack.name_for_index(index)
            && let Some(name) = asset(&name)
        {
            files.insert(name.to_owned(), index);
        }
    }
    for (name, index) in &files {
        let font = name.split_once("/font/");
        let font =
            font.and_then(|(namespace, font)| Some((namespace, font.strip_suffix(".json")?)));
        let (Some((namespace, font)), Ok(source)) = (font, scan::read_member(pack, *index)) else {
            continue;
        };
        let source = String::from_utf8_lossy(&source);
        let mut read = Vec::new();
        // The game leaves out a font it can't read.
        let whole = parse(&source).and_then(|root| providers(root, pack, &files, &mut read));
        if whole.is_ok() {
            let id = format!("{namespace}:{font}");
            parts.entry(bare(&id).to_owned()).or_default().extend(read);
        }
    }
}

/// An ID without the game's namespace, which it may leave out.
fn bare(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn parse(source: &str) -> Parse<Value<'_>> {
    let source = source.trim_start_matches('\u{feff}');
    value::parse_json(source, 0).or_else(|_| value::parse_command(source, 0))
}

/// Put the letters of the font `id` into `font`: what is first there stays.
fn gather(id: &str, parts: &HashMap<String, Vec<Part>>, font: &mut Font, deep: usize) {
    let own = parts.get(id).filter(|_| deep > 0);
    for part in own.into_iter().flatten() {
        match part {
            Part::Letters(letters) => {
                for (c, advance) in letters {
                    // Whatever the game has a letter for is in front of it.
                    let hidden = font.behind == Behind::Games && !is_private(*c);
                    if !hidden {
                        font.advances.entry(*c).or_insert(*advance);
                    }
                }
            }
            Part::Font(id) => gather(id, parts, font, deep - 1),
            Part::Unknown if font.behind == Behind::Nothing => font.behind = Behind::Unknown,
            Part::Unknown => {}
        }
    }
    // The game's own letters are below those of a pack.
    match id {
        "include/space" => {
            font.advances.entry(' ').or_insert(SPACE);
            font.advances.entry('\u{200c}').or_insert(0.0);
        }
        "default" | "include/default" | "include/unifont" | "uniform"
            if font.behind == Behind::Nothing =>
        {
            font.behind = Behind::Games;
        }
        _ if own.is_none() && font.behind == Behind::Nothing => font.behind = Behind::Unknown,
        _ => {}
    }
}

/// Characters nobody but a map's own font has.
fn is_private(c: char) -> bool {
    matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}')
}

fn providers<R: Read + Seek>(
    root: Value<'_>,
    pack: &mut ZipArchive<R>,
    files: &BTreeMap<String, usize>,
    parts: &mut Vec<Part>,
) -> Parse<()> {
    let [providers] = root.fields(["providers"])?;
    let Some(providers) = providers else {
        return Ok(());
    };
    providers.items(|provider| {
        let [kind, filter, id, advances, file, height, chars] = provider.fields([
            "type", "filter", "id", "advances", "file", "height", "chars",
        ])?;
        // Some are only for those who asked for other letters.
        let mut asked = false;
        if let Some(filter) = filter {
            filter.members(|_, wanted| {
                asked |= wanted.is_true();
                Ok(())
            })?;
        }
        if asked {
            return Ok(());
        }
        let kind = id_of(&kind)?.unwrap_or_default();
        parts.push(match (bare(&kind), id_of(&id)?, advances, chars) {
            ("reference", Some(id), ..) => Part::Font(bare(&id).to_owned()),
            ("space", _, Some(advances), _) => {
                let mut letters = Vec::new();
                advances.members(|c, advance| {
                    let mut chars = c.chars();
                    if let (Some(c), Ok(advance)) = (chars.next(), advance.raw().parse()) {
                        letters.push((c, advance));
                    }
                    Ok(())
                })?;
                Part::Letters(letters)
            }
            // The game's own plain letters.
            ("legacy_unicode" | "unihex", ..) => Part::Font("include/unifont".to_owned()),
            ("bitmap", _, _, Some(chars)) if chars.kind == Kind::List => {
                let mut rows = Vec::new();
                chars.items(|row| {
                    rows.push(row.string()?.unwrap_or_default().chars().collect());
                    Ok(())
                })?;
                let file = id_of(&file)?.unwrap_or_default();
                let (namespace, file) = file.split_once(':').unwrap_or(("minecraft", &file));
                let height = height.and_then(Node::number).unwrap_or(8) as f32;
                let own = files.get(&format!("{namespace}/textures/{file}"));
                let own = own.and_then(|index| scan::read_member(pack, *index).ok());
                let letters = match own {
                    Some(picture) => in_picture(&picture, height, &rows),
                    None => in_games_picture(file, height, &rows),
                };
                letters.map_or(Part::Unknown, Part::Letters)
            }
            _ => Part::Unknown,
        });
        Ok(())
    })
}

/// Pixels a line moves on after a letter of which `ink` columns are drawn on.
fn advance(ink: u32, scale: f32) -> f32 {
    ((0.5 + f64::from(ink as f32 * scale)) as i32 + 1) as f32
}

/// The letters of a picture with a cell for each, by the last column of the
/// cell that has anything on it.
#[cfg(feature = "native")]
fn in_picture(png: &[u8], height: f32, rows: &[Vec<char>]) -> Option<Vec<(char, f32)>> {
    use png::{Decoder, Transformations};

    let mut decoder = Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let picture = reader.next_frame(&mut pixels).ok()?;
    let (columns, lines) = (rows.first()?.len() as u32, rows.len() as u32);
    let across = picture.width.checked_div(columns)?;
    let down = picture.height.checked_div(lines).filter(|down| *down > 0)?;
    let size = picture.color_type.samples();
    let drawn = |x: u32, y: u32| {
        let at = y as usize * picture.line_size + x as usize * size + size - 1;
        pixels[at] != 0
    };
    let mut letters = Vec::new();
    for (row, cells) in (0..).zip(rows) {
        for (column, c) in (0..columns).zip(cells).filter(|(_, c)| **c != '\0') {
            let ink = (0..across).rev().find(|x| {
                let mut lines = 0..down;
                lines.any(|y| drawn(column * across + x, row * down + y))
            });
            let ink = ink.map_or(0, |x| x + 1);
            letters.push((*c, advance(ink, height / down as f32)));
        }
    }
    Some(letters)
}

#[cfg(not(feature = "native"))]
fn in_picture(_: &[u8], _: f32, _: &[Vec<char>]) -> Option<Vec<(char, f32)>> {
    None
}

/// [`in_picture`] for one of the game, whose letters are known by their widths
/// and in the cells where the game has them.
fn in_games_picture(file: &str, height: f32, rows: &[Vec<char>]) -> Option<Vec<(char, f32)>> {
    let (usual, by_code) = match file {
        "font/ascii.png" => (8.0, true),
        "font/nonlatin_european.png" => (8.0, false),
        "font/accented.png" => (12.0, false),
        _ => return None,
    };
    let mut letters = Vec::new();
    for (row, cells) in (0..).zip(rows) {
        for (column, c) in (0..).zip(cells).filter(|(_, c)| **c != '\0') {
            let code = char::from_u32(row * 16 + column);
            let games = code.filter(|code| by_code && code.is_ascii_graphic());
            let ink = halves(games.unwrap_or(*c), false) / 2 - 1;
            letters.push((*c, advance(ink, height / usual)));
        }
    }
    Some(letters)
}
