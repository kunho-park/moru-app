//! What a resource pack alone shows of a translation: the lines of a map's
//! language files. A player puts it among their other packs, and the map stays
//! as it is. A copy of the map has them in its own pack.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Read, Seek};
#[cfg(feature = "native")]
use std::path::Path;

use serde_json::Value;
use zip::ZipArchive;

use super::resources::{is_own_font, with_letters};
use super::save::{Archive, Save};
use super::scan;
use crate::archive;
use crate::handlers::extract_language_text;
use crate::mcmeta::{self, DEFAULT_PACK_FORMAT, pack_format_for_minecraft_version, pack_metadata};
use crate::parsers::{Entries, json};
use crate::translated::{FileOutput, language_file, replace_locale_in_path};

/// The lines of a map's translation as a resource pack.
#[cfg(feature = "native")]
#[derive(Debug)]
pub struct LinePack {
    /// The pack, a zip.
    pub bytes: Vec<u8>,
    /// How many of the map's lines are translated with it, those the map has
    /// in the language itself among them.
    pub translated: usize,
}

/// A pack with what `files` translate of the language files that the map at
/// `source` has, in it or beside it. The rest of them stands in the map and
/// needs a copy of it.
#[cfg(feature = "native")]
pub fn pack(
    source: &Path,
    files: &[FileOutput],
    locales: (&str, &str),
) -> Result<LinePack, String> {
    use super::save::{Held, Storage};
    use crate::archive::NewMember;

    let save = Save::open(source)?;
    let mut packs = save.beside();
    let own = scan::resources(&save);
    if let Some(index) = own {
        let path = &save.files[index].path;
        let bytes = save.reader().read(index).map(Held::from);
        let own = bytes.and_then(|bytes| (&bytes as &dyn Storage).archive());
        let own = own.map_err(|error| format!("{path}: {error}"))?;
        packs.push((path.clone(), own));
    }
    let lines = files
        .iter()
        .filter(|file| !super::is_rows(&file.source_path));
    let letters = super::copy::letters(lines);
    let mut shown = Shown::default();
    let mut added = Vec::new();
    for (path, pack) in &mut packs {
        added.extend(shown.add(&save, (path, pack), files, locales, &letters));
    }
    if let Some((_, own)) = packs.last_mut().filter(|_| own.is_some()) {
        shown.go_below(own, format_of(&save));
    }
    // What is no line of this translation is one the map has.
    let read = |(name, file): &(String, &FileOutput)| {
        let keys = file.source.keys();
        keys.filter(|key| file.full.contains_key(*key))
            .filter(|key| shown.has(name, key) || !file.fresh.contains_key(*key))
            .count()
    };
    let translated = added.iter().map(read).sum();
    shown.lines.retain(|_, (_, lines)| !lines.is_empty());
    if shown.lines.is_empty() {
        return Err("pack-empty: A resource pack alone shows none of this translation.".to_owned());
    }

    let mut members: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (name, (original, lines)) in &shown.lines {
        let written = written(name, original, lines, None);
        members.extend(written.map(|written| (name.clone(), written.into_bytes())));
    }
    // The world's own pack is above all others, so its fonts keep their
    // letters and get the ones they lack from below.
    if let Some(behind) = super::resources::letters_behind(save.version) {
        let fonts = shown.fonts.into_iter();
        members.extend(fonts.map(|name| (name, behind.clone().into_bytes())));
    }
    members.insert("pack.mcmeta".to_owned(), about(&save, locales.1));
    members.insert("pack.png".to_owned(), crate::output::PACK_ICON.to_vec());
    let members: Vec<NewMember<'_>> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data,
            deflate: true,
        })
        .collect();
    let bytes = archive::write_zip(&members).map_err(|error| error.to_string())?;
    Ok(LinePack { bytes, translated })
}

/// What another pack has to show of some packs' translation.
#[derive(Default)]
pub(super) struct Shown {
    /// The lines, by the language file they go into and with the text of the
    /// one they are from.
    pub lines: BTreeMap<String, (String, Entries)>,
    /// The fonts without some of its letters.
    pub fonts: BTreeSet<String>,
}

impl Shown {
    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty() && self.lines.values().all(|(_, lines)| lines.is_empty())
    }

    pub fn has(&self, name: &str, key: &str) -> bool {
        let lines = self.lines.get(name);
        lines.is_some_and(|(_, lines)| lines.contains_key(key))
    }

    /// Add what `files` translate of `pack`, which is at `path`. The answer is
    /// the files that are in it, and what they go into.
    pub fn add<'f>(
        &mut self,
        save: &Save,
        (path, pack): (&str, &mut Archive),
        files: &'f [FileOutput],
        (from, into): (&str, &str),
        letters: &HashSet<char>,
    ) -> Vec<(String, &'f FileOutput)> {
        let layers = layers(pack, format_of(save));
        let fonts = pack.file_names().filter_map(Result::ok);
        let fonts = fonts.filter(|name| is_own_font(name)).map(Cow::into_owned);
        let fonts: Vec<String> = fonts.collect();
        let mut text = |name: &str| {
            let index = pack.index_for_name(name)?;
            let bytes = scan::read_member(pack, index).ok()?;
            Some(crate::text::decode(&bytes))
        };
        let given = files.iter().filter_map(|file| {
            let (own, member) = archive::split_member(&file.source_path)?;
            (own == path).then_some((file, member))
        });
        let given: Vec<(&FileOutput, &str)> = given.collect();
        let mut added = Vec::new();
        for layer in &layers {
            for (file, member) in &given {
                let Some(name) = below(member, layer) else {
                    continue;
                };
                let name = replace_locale_in_path(name, from, into, true);
                let (original, lines) = self.lines.entry(name.clone()).or_default();
                *original = text(member).unwrap_or_default();
                let new = file.fresh.iter();
                lines.extend(new.map(|(key, text)| (key.clone(), text.clone())));
                added.push((name, *file));
            }
        }
        for font in &fonts {
            let name = layers.iter().find_map(|layer| below(font, layer));
            if let Some(name) = name
                && let Some(source) = text(font)
                && with_letters(&source, letters, save.version).is_some()
            {
                self.fonts.insert(name.to_owned());
            }
        }
        added
    }

    /// Leave out the lines that `pack`, which is above the one these go into,
    /// has in the language itself.
    pub fn go_below<R: Read + Seek>(&mut self, pack: &mut ZipArchive<R>, format: u32) {
        for layer in layers(pack, format) {
            for (name, (_, lines)) in &mut self.lines {
                let index = pack.index_for_name(&format!("{layer}{name}"));
                let own = index.and_then(|index| scan::read_member(pack, index).ok());
                let own = own
                    .and_then(|own| extract_language_text(name, &crate::text::decode(&own)).ok());
                let own = own.unwrap_or_default();
                lines.retain(|key, _| !own.contains_key(key));
            }
        }
    }
}

/// The language file called `name` with `lines` in it, on top of `existing`.
/// `original` is the text of the one they are translated from.
pub(super) fn written(
    name: &str,
    original: &str,
    lines: &Entries,
    existing: Option<&str>,
) -> Option<String> {
    if !name.ends_with(".json") {
        return language_file(name, original, existing, lines);
    }
    // Only what is translated: a line in the source language would cover the
    // game's own in the target's.
    let own = existing.and_then(|text| json::load_json_content(text).ok());
    let mut all = own.unwrap_or_default();
    all.extend(
        lines
            .iter()
            .map(|(key, text)| (key.clone(), text.as_str().into())),
    );
    Some(json::to_pretty(&all.into(), 4))
}

/// The `pack.mcmeta` of a pack for the map in `locale`.
pub(super) fn about(save: &Save, locale: &str) -> Vec<u8> {
    let description = mcmeta::default_description(locale, None);
    pack_metadata(format_of(save), &description).into_bytes()
}

/// The format of packs in the release that saved the map. Java 1.9 is the
/// first to say which it is.
pub(super) fn format_of(save: &Save) -> u32 {
    let unsaid = if save.version == 0 {
        1
    } else {
        DEFAULT_PACK_FORMAT
    };
    pack_format_for_minecraft_version(save.release.as_deref(), unsaid)
}

/// The asset at `member` in `layer`, as it is called in a pack without any.
fn below<'m>(member: &'m str, layer: &str) -> Option<&'m str> {
    let name = member.strip_prefix(layer)?;
    name.starts_with("assets/").then_some(name)
}

/// The folders the files of a pack are in, each above the one before: its
/// own, and those of its overlays for packs of `format`.
fn layers<R: Read + Seek>(pack: &mut ZipArchive<R>, format: u32) -> Vec<String> {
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
