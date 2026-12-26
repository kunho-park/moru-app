//! Localizable server-side data pack prose, spliced into the original files:
//! functions, advancements, the loot tables and item modifiers that name items
//! and fill books, and the structure templates generated buildings carry. And
//! the few names and messages a modpack gives in the files of single mods.

pub(crate) mod command;
pub(crate) mod component;
mod literals;
mod loot;
mod names;
pub(crate) mod node;
pub(crate) mod structure;
#[cfg(test)]
mod tests;
pub(crate) mod value;

use std::{fmt, fmt::Write, ops::Range};

use super::{Picks, Reasons};
use crate::parsers::Entries;
use command::SourceMap;
use value::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Function,
    Advancement,
    LootTable,
    ItemModifier,
    Structure,
    Names(names::Places),
}

/// Whether a player's own settings are in the file too, so that nobody else
/// should get it. The game mod shows the names in it without.
pub(crate) fn has_settings(path: &str) -> bool {
    names::in_config(path).is_some_and(|(_, has_settings)| has_settings)
}

pub(crate) fn accepts(path: &str) -> bool {
    file_kind(path).is_some()
}

/// Most loot tables, item modifiers and structures drop blocks or place
/// buildings without a word of text, and few files of a mod give a name. The
/// scan keeps them, since each still owns its ID, but only one with text is
/// work.
pub(crate) fn work_only_with_text(path: &str) -> bool {
    matches!(
        file_kind(path),
        Some(
            FileKind::LootTable | FileKind::ItemModifier | FileKind::Structure | FileKind::Names(_)
        )
    )
}

fn file_kind(path: &str) -> Option<FileKind> {
    if let Some((places, _)) = names::in_config(path) {
        return Some(FileKind::Names(places));
    }
    let path = path.rsplit_once("!/").map_or(path, |(_, member)| member);
    let (stem, extension) = path.rsplit('/').next()?.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    // Java 1.21 renamed the registries' directories. A pack overlay can add
    // a prefix before `data/`, as can a loose or zipped pack on disk.
    // https://www.minecraft.net/en-us/article/minecraft-java-edition-1-21
    let mut parts = path.split('/');
    while let Some(part) = parts.next() {
        if part != "data" {
            continue;
        }
        let mut tail = parts.clone();
        if tail.next().is_some_and(resource_part)
            && let Some(kind) = tail.next().and_then(|part| registry(part, extension))
            && tail.clone().next().is_some()
            && tail.all(resource_part)
        {
            return Some(kind);
        }
    }
    None
}

fn registry(directory: &str, extension: &str) -> Option<FileKind> {
    Some(match (directory, extension) {
        ("function" | "functions", "mcfunction") => FileKind::Function,
        ("advancement" | "advancements", "json") => FileKind::Advancement,
        ("loot_table" | "loot_tables", "json") => FileKind::LootTable,
        ("item_modifier" | "item_modifiers", "json") => FileKind::ItemModifier,
        ("structure" | "structures", "nbt") => FileKind::Structure,
        ("bounty_pools" | "bounty_decrees", "json") => FileKind::Names(names::BOUNTIFUL),
        _ => return None,
    })
}

fn resource_part(part: &str) -> bool {
    !matches!(part, "" | "." | "..")
        && part.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
        })
}

pub(super) fn extract(path: &str, bytes: &[u8]) -> Result<Entries, String> {
    if file_kind(path) == Some(FileKind::Structure) {
        return structure::extract(bytes);
    }
    let source = source_text(bytes)?;
    let mut entries = Entries::new();
    walk(path, source, |key, text, _, _| {
        entries.insert(key.to_owned(), text.to_owned());
    })?;
    Ok(entries)
}

/// The game refuses a book past these UTF-16 lengths, and the loot table or
/// building with it: a title, and a book and quill's page since 1.20.5.
const MAX_TITLE: usize = 32;
const MAX_PAGE: usize = 1024;

/// What the game needs of a translated slot in item data. Functions and
/// advancements hold whole text components, which take any text.
pub(super) fn check(path: &str, key: &str, source: &str, target: &str, reasons: &mut Reasons) {
    if !work_only_with_text(path) {
        return;
    }
    // `….title.0001`, `….pages.3.0001`: the last number counts literals.
    let mut segments = key.rsplit('.').skip(1);
    let limit = match (segments.next(), segments.next()) {
        (Some("title"), _) => Some(MAX_TITLE),
        (_, Some("pages")) => Some(MAX_PAGE),
        _ => None,
    };
    let units = |text: &str| text.encode_utf16().count();
    if let Some(limit) = limit
        && units(source) <= limit
        && units(target) > limit
    {
        reasons.too_long(units(target), limit);
    }
    // Some of these strings are read as a component whenever they parse.
    if is_component(target) && !is_component(source) {
        reasons.code();
    }
}

/// Whether the text is JSON the game would take for a text component. In
/// quotes it reads the same without them, so that stays text.
fn is_component(text: &str) -> bool {
    text.trim_start().starts_with(['{', '['])
        && serde_json::from_str::<&serde_json::value::RawValue>(text).is_ok()
}

pub(super) fn apply(path: &str, bytes: &[u8], picks: &mut Picks<'_>) -> Result<Vec<u8>, String> {
    if file_kind(path) == Some(FileKind::Structure) {
        return structure::apply(bytes, picks);
    }
    let source = source_text(bytes)?;
    let mut patch = Patch {
        source,
        result: String::new(),
        copied: 0,
    };
    walk(path, source, |key, text, value, map| {
        if let Some(target) = picks.take(key, text) {
            patch.replace(value, map, target);
        }
    })?;
    if patch.copied == 0 {
        return Ok(bytes.to_vec());
    }
    patch.result.push_str(&source[patch.copied..]);
    Ok(patch.result.into_bytes())
}

fn source_text(bytes: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(bytes).map_err(|error| format!("invalid datapack UTF-8: {error}"))
}

/// Text worth a translator's time; macro lines are filled in at run time.
fn eligible(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains("$(")
}

fn walk(
    path: &str,
    source: &str,
    emit: impl FnMut(&str, &str, Value<'_>, SourceMap<'_>),
) -> Result<(), String> {
    let mut walk = Walk {
        key: String::new(),
        emit,
    };
    let input = source.strip_prefix('\u{feff}').unwrap_or(source);
    let base = source.len() - input.len();
    match file_kind(path) {
        Some(FileKind::Function) => command::visit(source, |number, value, map| {
            walk.component(format_args!("line.{number}"), value, map)
                .map_err(|error| format!("mcfunction line {number}: {error}"))
        }),
        Some(FileKind::Advancement) => {
            let root = value::parse_advancement(input, base)?;
            if let [Some(display)] = root.fields(["display"])? {
                let [title, description] = display.fields(["title", "description"])?;
                let mut fields = [("description", description), ("title", title)];
                fields.sort_unstable_by_key(|(_, value)| {
                    value.map_or(usize::MAX, |value| value.start)
                });
                for (field, value) in fields {
                    if let Some(value) = value {
                        walk.component(
                            format_args!("display.{field}"),
                            value,
                            SourceMap::Direct(0),
                        )?;
                    }
                }
            }
            Ok(())
        }
        Some(kind @ (FileKind::LootTable | FileKind::ItemModifier)) => {
            let name = if kind == FileKind::LootTable {
                "loot table"
            } else {
                "item modifier"
            };
            let root = value::parse_json(input, base)
                .map_err(|error| format!("invalid {name} JSON: {error}"))?;
            loot::visit(root, kind == FileKind::ItemModifier, &mut walk)
                .map_err(|error| format!("{name}: {error}"))
        }
        Some(FileKind::Names(places)) => {
            let root = value::parse_lenient(input, base)?;
            for (key, value) in names::find(root, places)? {
                walk.component(format_args!("{key}"), value, SourceMap::Direct(0))?;
            }
            Ok(())
        }
        Some(FileKind::Structure) | None => Err("not a supported datapack path".into()),
    }
}

struct Walk<Emit> {
    key: String,
    emit: Emit,
}

impl<Emit: FnMut(&str, &str, Value<'_>, SourceMap<'_>)> Walk<Emit> {
    fn component(
        &mut self,
        prefix: fmt::Arguments<'_>,
        value: Value<'_>,
        map: SourceMap<'_>,
    ) -> value::Parse<()> {
        self.key.clear();
        self.key.write_fmt(prefix).expect("writing to a String");
        let prefix_len = self.key.len();
        let mut ordinal = 0;
        component::visit(value, &mut |literal| {
            // Count even skipped strings so later keys are unchanged when a
            // translation subsequently makes an earlier string empty.
            ordinal += 1;
            if let Some(text) = literal.text()?
                && eligible(&text)
            {
                self.key.truncate(prefix_len);
                write!(&mut self.key, ".{ordinal:04}").expect("writing to a String");
                (self.emit)(&self.key, &text, literal, map);
            }
            Ok(())
        })
    }
}

struct Patch<'a> {
    source: &'a str,
    result: String,
    copied: usize,
}

impl Patch<'_> {
    fn replace(&mut self, value: Value<'_>, map: SourceMap<'_>, text: &str) {
        let range = value.range();
        match map {
            SourceMap::Direct(base) => {
                self.splice(base + range.start..base + range.end);
                let last = value.write_head(&mut self.result, text);
                self.result.push(last);
            }
            SourceMap::Continued(pieces) => {
                let mut tail = None;
                let first = pieces.partition_point(|piece| piece.logical.end <= range.start);
                for piece in &pieces[first..] {
                    if piece.logical.start >= range.end {
                        break;
                    }
                    let start = range.start.max(piece.logical.start);
                    let end = range.end.min(piece.logical.end);
                    if start < end {
                        let base = piece.original;
                        self.splice(
                            base + start - piece.logical.start..base + end - piece.logical.start,
                        );
                        let last =
                            *tail.get_or_insert_with(|| value.write_head(&mut self.result, text));
                        if end == range.end {
                            self.result.push(last);
                            break;
                        }
                    }
                }
            }
            SourceMap::Nested(layer) => {
                let mut token = String::new();
                value.write_token(&mut token, text);
                // Slots are visited in file order; never rewrite one twice.
                if let Some((range, text)) = layer.lift(range, token)
                    && range.start >= self.copied
                {
                    self.splice(range);
                    self.result.push_str(&text);
                }
            }
        }
    }

    fn splice(&mut self, range: Range<usize>) {
        if self.copied == 0 {
            self.result.reserve(self.source.len());
        }
        self.result.push_str(&self.source[self.copied..range.start]);
        self.copied = range.end;
    }
}
