//! The resource pack in a world: its language files, the few texts the game
//! has in files of their own, and the fonts a translation needs letters of.

use std::collections::HashSet;
use std::io::{Read, Seek};
use std::sync::{LazyLock, OnceLock};

use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use super::document::{Edits, Text};
use super::lines;
use super::save::Save;
use super::scan::{self, Kind};
use super::text::worded;
use crate::archive::member_path;
use crate::handlers::extract_language_text;
use crate::progress::ScanError;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value;

/// A file of the pack with text in it, which is no language file.
pub(super) struct Member {
    /// Its index in the pack.
    pub index: usize,
    pub name: String,
    pub kind: Kind,
    pub bytes: Vec<u8>,
}

/// Java 1.13, whose language files are JSON; the ones before are `.lang`.
const JSON_LANGUAGES: i32 = 1519;

/// The resource pack a map is read with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MapPack {
    /// Its file or folder.
    pub name: String,
    /// A person chose it, instead of what the map has itself.
    pub chosen: bool,
    /// Whether it says it is for the map's game version.
    pub fits: bool,
}

#[derive(Default)]
pub(super) struct Resources {
    /// The first of those all this is from.
    pub pack: Option<MapPack>,
    /// By their whole path, as a scan lists them.
    pub languages: Vec<(String, Vec<u8>)>,
    /// The map's own, where another pack was chosen instead of that.
    pub replaced: Option<Vec<(String, Vec<u8>)>>,
    /// Those of the packs that were shared with the map, for a player to put
    /// into the game.
    pub beside: Vec<(String, Vec<u8>)>,
    /// Names the pack gives a look of their own.
    pub textures: Vec<Regex>,
    pub texts: Vec<Member>,
    /// Those of both that can't be read, or the pack itself, by whole path.
    pub unreadable: Vec<String>,
    /// What its language files have lines for, once somebody asks.
    keys: OnceLock<HashSet<String>>,
}

impl Resources {
    pub fn of(save: &Save) -> Result<Self, ScanError> {
        let mut found = Self::own(save)?;
        for (path, mut pack) in save.beside() {
            if found.pack.is_none() && is_resource_pack(&pack) {
                found.pack = Some(MapPack {
                    name: path.clone(),
                    chosen: false,
                    fits: lines::fits(&mut pack, save),
                });
            }
            let languages = languages(&path, &mut pack, save.version, &mut found.unreadable);
            found.beside.extend(languages);
            found.textures.extend(scan::textured_names(&mut pack));
        }
        Ok(found)
    }

    /// Every language file a player of the map can have.
    pub fn all_languages(&self) -> impl Iterator<Item = &(String, Vec<u8>)> {
        self.languages.iter().chain(&self.beside)
    }

    /// What is in the world's own pack.
    fn own(save: &Save) -> Result<Self, ScanError> {
        let Some(index) = scan::resources(save) else {
            return Ok(Resources::default());
        };
        let path = &save.files[index].path;
        let mut reader = save.reader();
        let changed = |error| ScanError(format!("world-changed: {path}: {error}"));
        let bytes = reader.pack(index).map_err(changed)?;
        // The game goes on without a pack it can't open, and so does the map.
        let Ok(mut pack) = scan::open_pack(bytes) else {
            return Ok(Resources {
                unreadable: vec![path.clone()],
                ..Resources::default()
            });
        };
        let chosen = save.chosen_pack();
        let mut found = Resources {
            pack: Some(MapPack {
                name: chosen.unwrap_or(path).to_owned(),
                chosen: chosen.is_some(),
                fits: lines::fits(&mut pack, save),
            }),
            ..Resources::default()
        };
        found.languages = languages(path, &mut pack, save.version, &mut found.unreadable);
        if chosen.is_some() {
            let own = reader.own_pack().transpose().map_err(changed)?;
            let own = own.and_then(|own| scan::open_pack(own).ok());
            let own = own.map(|mut own| languages(path, &mut own, save.version, &mut Vec::new()));
            found.replaced = Some(own.unwrap_or_default());
        }
        let texts: Vec<(usize, String, Kind)> = (0..pack.len())
            .filter_map(|index| {
                let name = pack.name_for_index(index)?.ok()?;
                let kind = kind(&name)?;
                Some((index, name.into_owned(), kind))
            })
            .collect();
        for (index, name, kind) in texts {
            match scan::read_member(&mut pack, index) {
                Ok(bytes) => found.texts.push(Member {
                    index,
                    name,
                    kind,
                    bytes,
                }),
                Err(_) => found.unreadable.push(member_path(path, &name)),
            }
        }
        found.textures = scan::textured_names(&mut pack);
        Ok(found)
    }

    /// Whether the game shows `key` itself where it looks for a line of that
    /// name, as it does when there is none. All of its own have a dot and no
    /// spaces, and so do most a map adds.
    pub fn says(&self, key: &str) -> bool {
        let word = || {
            let code = key.starts_with(|c: char| c.is_ascii_lowercase());
            !code && !key.contains(['.', '_', ':', '/']) && worded(key)
        };
        (key.trim().contains(' ') || word()) && !self.keys().contains(key)
    }

    fn keys(&self) -> &HashSet<String> {
        self.keys.get_or_init(|| {
            let files = self.all_languages();
            let lines = files.filter_map(|(path, bytes)| {
                extract_language_text(path, &crate::text::decode(bytes)).ok()
            });
            lines.flat_map(|lines| lines.into_keys()).collect()
        })
    }
}

/// The language files in the pack at `path` that a game of `version` reads,
/// and in `unreadable` those nobody can.
fn languages<R: Read + Seek>(
    path: &str,
    pack: &mut ZipArchive<R>,
    version: i32,
    unreadable: &mut Vec<String>,
) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    for (index, path) in scan::languages(path, pack) {
        // One that doesn't say its version has whatever it has.
        if version > 0 && path.ends_with(".json") != (version >= JSON_LANGUAGES) {
            continue;
        }
        match scan::read_member(pack, index) {
            Ok(bytes) => found.push((path, bytes)),
            Err(_) => unreadable.push(path),
        }
    }
    found
}

/// Whether a zip is a resource pack, not a data pack or anything else.
pub(super) fn is_resource_pack<R: Read + Seek>(pack: &ZipArchive<R>) -> bool {
    let mut names = pack.file_names().filter_map(Result::ok);
    pack.index_for_name("pack.mcmeta").is_some() && names.any(|name| name.starts_with("assets/"))
}

/// A member's path below `assets/`, there or in an overlay's folder.
pub(super) fn asset(name: &str) -> Option<&str> {
    let own = name.strip_prefix("assets/");
    own.or_else(|| name.split_once('/')?.1.strip_prefix("assets/"))
}

fn kind(name: &str) -> Option<Kind> {
    if name == "pack.mcmeta" {
        return Some(Kind::PackMeta);
    }
    let inside = asset(name)?;
    if inside.split_once('/')?.1 == "sounds.json" {
        return Some(Kind::Sounds);
    }
    Some(match inside.strip_prefix("minecraft/texts/")? {
        // The credits were lines of text before Java 1.17.
        "end.txt" | "credits.txt" | "postcredits.txt" => Kind::Ending,
        "credits.json" => Kind::Credits,
        "splashes.txt" => Kind::Splashes,
        _ => return None,
    })
}

/// Digests of the lines of the game's own ending and splashes, and of the
/// headings of its credits, from Java 1.12.2 to 26.4.
static GAMES: LazyLock<HashSet<u32>> =
    LazyLock::new(|| digests(include_str!("../../assets/vanilla/texts.txt")));

/// Digests of `key=text` for the lines of its English language files, from
/// Java 1.8.9 to 26.4, that are not in the one moru has.
static OTHER_LINES: LazyLock<HashSet<u32>> =
    LazyLock::new(|| digests(include_str!("../../assets/vanilla/lines.txt")));

fn digests(list: &str) -> HashSet<u32> {
    let digests = list.split_whitespace();
    let digests = digests.filter_map(|digest| u32::from_str_radix(digest, 16).ok());
    digests.collect()
}

fn digest(text: &str) -> u32 {
    let digest = Sha256::digest(text.as_bytes());
    u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]])
}

/// Whether a line is the game's own: a pack made to change one splash often
/// has all the others too.
pub(crate) fn is_games(line: &str) -> bool {
    GAMES.contains(&digest(line.trim()))
}

/// Whether some version of the game says `text` by this key in English.
pub(super) fn is_other_line(key: &str, text: &str) -> bool {
    OTHER_LINES.contains(&digest(&format!("{key}={text}")))
}

// --- fonts -------------------------------------------------------------------------

/// Java 1.16: a component can say which font it is in.
const FONTS: i32 = 2566;
/// Java 1.20, whose fonts are made of others.
const REFERENCES: i32 = 3463;
/// A font with fewer letters draws pictures.
const ALPHABET: usize = 20;
/// The game puts its own letters below what a pack has in these.
const GAMES_FONTS: [&str; 4] = ["default", "uniform", "alt", "illageralt"];

/// Whether `name` is a font only the pack has: its letters are all there are.
pub(super) fn is_own_font(name: &str) -> bool {
    let inside = |rest: &'_ str| -> Option<(String, String)> {
        let (namespace, rest) = rest.split_once('/')?;
        let font = rest.strip_prefix("font/")?.strip_suffix(".json")?;
        Some((namespace.to_owned(), font.to_owned()))
    };
    asset(name)
        .and_then(inside)
        .is_some_and(|(namespace, font)| {
            namespace != "minecraft"
                || !(GAMES_FONTS.contains(&font.as_str()) || font.starts_with("include/"))
        })
}

/// What a font has the game's plain letters by, where a component can say
/// which font it is in.
fn plain_letters(version: i32) -> Option<&'static str> {
    if version >= REFERENCES {
        Some(r#"{"type":"reference","id":"minecraft:include/unifont"}"#)
    } else if version >= FONTS {
        Some(concat!(
            r#"{"type":"legacy_unicode","sizes":"minecraft:font/glyph_sizes.bin","#,
            r#""template":"minecraft:font/unicode_page_%s.png"}"#
        ))
    } else {
        None
    }
}

/// A font with only those: the game puts what the packs below another have
/// for a font behind that one's letters.
pub(super) fn letters_behind(version: i32) -> Option<String> {
    Some(format!(r#"{{"providers":[{}]}}"#, plain_letters(version)?))
}

/// The font `source` with the game's plain letters behind its own, when any
/// of `letters` is in none of its pictures: the game would draw a box.
pub(super) fn with_letters(source: &str, letters: &HashSet<char>, version: i32) -> Option<String> {
    let plain = plain_letters(version)?;
    let document = Text::whole(source);
    let root = document.value(value::parse_json(source, 0).ok()?);
    let [providers] = root.fields(["providers"]).ok()?;
    let providers = providers?;
    let mut own: HashSet<char> = HashSet::new();
    let mut whole = false;
    providers
        .items(&mut |provider| {
            let [kind, id, chars] = provider.fields(["type", "id", "chars"])?;
            let text = |node: Option<_>| -> value::Parse<String> {
                let node: Option<super::document::At<'_>> = node;
                Ok(match &node {
                    Some(node) => node.string()?.unwrap_or_default().into_owned(),
                    None => String::new(),
                })
            };
            whole |= match text(kind)?.trim_start_matches("minecraft:") {
                "legacy_unicode" | "unihex" => true,
                "reference" => {
                    let id = text(id)?;
                    let id = id.trim_start_matches("minecraft:");
                    matches!(id, "default" | "uniform" | "include/unifont")
                }
                _ => false,
            };
            chars.map_or(Ok(()), |chars| {
                chars.items(&mut |row| {
                    own.extend(row.string()?.unwrap_or_default().chars());
                    Ok(())
                })
            })
        })
        .ok()?;
    let alphabet = own.iter().filter(|c| c.is_ascii_alphabetic()).count();
    if whole || alphabet < ALPHABET || letters.is_subset(&own) {
        return None;
    }
    let end = providers.value.range().end - 1;
    let mut edits = Edits::default();
    edits.put(end..end, format!(",{plain}"), document.map);
    edits.write_text(source)
}
