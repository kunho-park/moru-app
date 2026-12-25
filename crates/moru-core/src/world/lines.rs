//! What of a translation a resource pack alone shows: the lines of a map's
//! own language files. A player puts it among their other packs, and the map
//! stays as it is.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Write as _};
use std::path::Path;

use serde_json::Value;
use zip::ZipWriter;

use super::copy::{letters, options_for};
use super::resources::{is_own_font, letters_behind, with_letters};
use super::save::Save;
use super::scan::{self, Packed};
use crate::archive;
use crate::output::{
    DEFAULT_PACK_FORMAT, PACK_ICON, mcmeta, pack_format_for_minecraft_version, pack_metadata,
};
use crate::parsers::{Entries, json, lang};
use crate::translated::{FileOutput, replace_locale_in_path};

/// The lines of a map's translation as a resource pack.
#[derive(Debug)]
pub struct LinePack {
    /// The pack, a zip.
    pub bytes: Vec<u8>,
    /// How many of the map's lines are translated with it, those the map has
    /// in the language itself among them.
    pub translated: usize,
}

/// A pack with what `files` translate of the language files that the map at
/// `source` has. The rest of them stands in the map and needs a copy of it.
pub fn pack(
    source: &Path,
    files: &[FileOutput],
    (from, into): (&str, &str),
) -> Result<LinePack, String> {
    const NONE: &str = "pack-empty: None of this translation is in the map's language files.";
    let save = Save::open(source)?;
    let index = scan::resources(&save).ok_or(NONE)?;
    let path = &save.files[index].path;
    let bytes = save.reader().read(index);
    let own = bytes.and_then(scan::open_pack);
    let mut own = own.map_err(|error| format!("{path}: {error}"))?;
    let format = pack_format_for_minecraft_version(save.release.as_deref(), DEFAULT_PACK_FORMAT);
    let layers = layers(&mut own, format);

    let given: Vec<(&FileOutput, &str)> = files
        .iter()
        .filter_map(|file| {
            let (pack, member) = archive::split_member(&file.source_path)?;
            (pack == path).then_some((file, member))
        })
        .collect();
    let mut translated = 0;
    let mut lines: BTreeMap<String, (&str, Entries)> = BTreeMap::new();
    for layer in &layers {
        for (file, member) in &given {
            let Some(name) = below(member, layer) else {
                continue;
            };
            let has = |key: &&String| file.full.contains_key(*key);
            translated += file.source.keys().filter(has).count();
            let name = replace_locale_in_path(name, from, into, true);
            let (_, lines) = lines
                .entry(name)
                .or_insert_with(|| (*member, Entries::new()));
            let new = file.fresh.iter();
            lines.extend(new.map(|(key, text)| (key.clone(), text.clone())));
        }
    }
    lines.retain(|_, (_, lines)| !lines.is_empty());
    if lines.is_empty() {
        return Err(NONE.to_owned());
    }

    let fonts = own.file_names().filter_map(Result::ok);
    let fonts = fonts.filter(|name| is_own_font(name)).map(Cow::into_owned);
    let fonts: BTreeSet<String> = fonts.collect();
    let mut text = |name: &str| {
        let index = own.index_for_name(name)?;
        let bytes = scan::read_member(&mut own, index).ok()?;
        Some(crate::text::decode(&bytes))
    };
    let mut members: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (name, (original, lines)) in lines {
        let written = if name.ends_with(".json") {
            json::to_pretty(&json::object_of(&lines), 4)
        } else {
            let original = text(original).unwrap_or_default();
            lang::dump_text(&lines, lang::has_parse_escapes_directive(&original))
        };
        members.insert(name, written.into_bytes());
    }
    // The world's own pack is above all others, so its fonts keep their
    // letters and get the ones they lack from below.
    let letters = letters(given.iter().map(|(file, _)| *file));
    for font in &fonts {
        let name = layers.iter().find_map(|layer| below(font, layer));
        if let Some(name) = name
            && let Some(source) = text(font)
            && with_letters(&source, &letters, save.version).is_some()
            && let Some(behind) = letters_behind(save.version)
        {
            members.insert(name.to_owned(), behind.into_bytes());
        }
    }
    let about = pack_metadata(format, &mcmeta::default_description(into, None));
    members.insert("pack.mcmeta".to_owned(), about.into_bytes());
    members.insert("pack.png".to_owned(), PACK_ICON.to_vec());
    let bytes = zipped(members).map_err(|error| error.to_string())?;
    Ok(LinePack { bytes, translated })
}

fn zipped(members: BTreeMap<String, Vec<u8>>) -> std::io::Result<Vec<u8>> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in members {
        writer.start_file(&name, options_for(&name))?;
        writer.write_all(&bytes)?;
    }
    Ok(writer.finish()?.into_inner())
}

/// The asset at `member` in `layer`, as it is called in a pack without any.
fn below<'m>(member: &'m str, layer: &str) -> Option<&'m str> {
    let name = member.strip_prefix(layer)?;
    name.starts_with("assets/").then_some(name)
}

/// The folders the files of a pack are in, each above the one before: its
/// own, and those of its overlays for packs of `format`.
fn layers(pack: &mut Packed, format: u32) -> Vec<String> {
    let index = pack.index_for_name("pack.mcmeta");
    let about = index.and_then(|index| scan::read_member(pack, index).ok());
    let about = about.map(|about| json::load_json_content(&crate::text::decode(&about)));
    let about = Value::Object(about.and_then(Result::ok).unwrap_or_default());
    let overlays = about["overlays"]["entries"].as_array();
    let overlays = overlays.into_iter().flatten();
    let overlays = overlays.filter(|overlay| suits(overlay, format));
    let folders = overlays.filter_map(|overlay| overlay["directory"].as_str());
    let own = std::iter::once(String::new());
    own.chain(folders.map(|folder| format!("{folder}/")))
        .collect()
}

/// Whether an overlay says it is for `format`: `[42, 45]`, `42`, or
/// `{"min_inclusive": 42, "max_inclusive": 45}`, and since Java 1.21.9 two
/// fields, where `[69, 1]` is a format with its minor version.
fn suits(overlay: &Value, format: u32) -> bool {
    let formats = &overlay["formats"];
    let major = |bound: &Value| bound.as_u64().or_else(|| bound[0].as_u64());
    let (from, to) = match &overlay["min_format"] {
        Value::Null => match formats {
            Value::Array(range) => (range.first(), range.get(1)),
            Value::Object(range) => (range.get("min_inclusive"), range.get("max_inclusive")),
            one => (Some(one), Some(one)),
        },
        from => (Some(from), Some(&overlay["max_format"])),
    };
    let bounds = from.and_then(major).zip(to.and_then(major));
    bounds.is_some_and(|(from, to)| (from..=to).contains(&u64::from(format)))
}
