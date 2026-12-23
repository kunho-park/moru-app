//! Quest text uses stable dotted/indexed paths across the original book formats.
//! Reapplication edits only the source spans that contributed those keys.

mod component;
mod legacy_text;
mod markup;
mod nbt;
mod text;

#[cfg(test)]
mod tests;

use super::{Picks, Reasons};
use crate::parsers::Entries;
use std::{borrow::Cow, fmt::Write as _, ops::Range};

const MAX_DEPTH: usize = 64;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const JSON_SEGMENT: &str = "::jsonseg[";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    LegacySnbt,
    LegacyText,
    Snbt,
    SnbtLocale,
    Nbt,
    Json5,
}

impl Format {
    fn from_path(path: &str) -> Result<Self, String> {
        let suffix = path.rsplit_once('.').map_or("", |(_, suffix)| suffix);
        let mut parts = book_parts(path);
        let mode = parts.next().unwrap_or("");
        let directory = parts.next().unwrap_or("");
        let child = parts.next();
        let grandchild = parts.next();
        if suffix.eq_ignore_ascii_case("snbt") {
            if mode.eq_ignore_ascii_case("quests") && directory.eq_ignore_ascii_case("lang") {
                Ok(Self::SnbtLocale)
            } else if !mode.is_empty()
                && parts.next().is_none()
                && is_legacy_book_path(directory, child, grandchild)
            {
                Ok(Self::LegacySnbt)
            } else {
                Ok(Self::Snbt)
            }
        } else if suffix.eq_ignore_ascii_case("nbt") {
            Ok(Self::Nbt)
        } else if suffix.eq_ignore_ascii_case("json5") {
            Ok(Self::Json5)
        } else if suffix.eq_ignore_ascii_case("txt")
            && directory.eq_ignore_ascii_case("text")
            && child.is_some_and(|locale| !locale.is_empty())
            && grandchild.is_some_and(|file| {
                file.rsplit_once('.')
                    .is_some_and(|(stem, _)| hex_id(stem, 8))
            })
            && parts.next().is_none()
        {
            Ok(Self::LegacyText)
        } else {
            Err("unsupported FTB Quests file extension".into())
        }
    }

    fn source(self, bytes: &[u8]) -> Result<Cow<'_, [u8]>, String> {
        if bytes.len() > MAX_BYTES {
            return Err("FTB Quests file exceeds 64 MiB".into());
        }
        if self == Self::Nbt && bytes.starts_with(&[0x1f, 0x8b]) {
            return nbt::inflate(bytes).map(Cow::Owned);
        }
        Ok(Cow::Borrowed(bytes))
    }

    fn visit<'a>(
        self,
        path: &str,
        source: &'a [u8],
        mut visit: impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<(), String> {
        self.strings(source, &mut |key, value, span| {
            if translatable(self, path, key) && !value.trim().is_empty() {
                visit(key, value, span)?;
            }
            Ok(())
        })
    }

    fn strings<'a>(
        self,
        source: &'a [u8],
        visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<(), String> {
        match self {
            Self::Nbt => nbt::visit(source, visit),
            Self::LegacyText => legacy_text::visit(source, visit),
            Self::LegacySnbt | Self::Snbt | Self::SnbtLocale | Self::Json5 => {
                text::visit(source, self, visit)
            }
        }
    }
}

/// Whether the path is a 1.12 book object with interchangeable SNBT/NBT
/// storage. Used for old-format sibling precedence, never for modern books.
pub(crate) fn legacy_ftb_data(path: &str) -> bool {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    if !ext.eq_ignore_ascii_case("snbt") && !ext.eq_ignore_ascii_case("nbt") {
        return false;
    }
    let mut parts = book_parts(path);
    let (Some(mode), Some(directory), child, grandchild, None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    !mode.is_empty() && is_legacy_book_path(directory, child, grandchild)
}

fn book_parts(path: &str) -> impl Iterator<Item = &str> {
    path.split(['/', '\\'])
        .skip_while(|p| !p.eq_ignore_ascii_case("ftbquests"))
        .skip(1)
}

// 1202.9.0 stores chapters and quests by filename ID. 2001.4.22 and
// 2101.1.39 use editor filenames and serialize IDs inside the document.
fn is_legacy_book_path(directory: &str, child: Option<&str>, grandchild: Option<&str>) -> bool {
    fn has_name(file: &str, name: &str) -> bool {
        file.rsplit_once('.')
            .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(name))
    }
    fn hex_stem(file: &str) -> bool {
        file.rsplit_once('.')
            .is_some_and(|(stem, _)| hex_id(stem, 8))
    }
    match (child, grandchild) {
        (None, None) => has_name(directory, "file"),
        (Some(file), None) if directory.eq_ignore_ascii_case("chapters") => has_name(file, "index"),
        (Some(folder), Some(file)) if directory.eq_ignore_ascii_case("chapters") => {
            hex_id(folder, 8) && (has_name(file, "chapter") || hex_stem(file))
        }
        (Some(file), None) if directory.eq_ignore_ascii_case("reward_tables") => {
            has_name(file, "index") || hex_stem(file)
        }
        _ => false,
    }
}

fn hex_id(text: &str, digits: usize) -> bool {
    text.len() == digits && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn extract(path: &str, bytes: &[u8]) -> Result<Entries, String> {
    let format = Format::from_path(path)?;
    let source = format.source(bytes)?;
    let mut entries = Entries::new();
    format.visit(path, &source, |key, value, _| {
        if let Some(component) = source_component(format, &value) {
            component::visit(component, |index, text, _| {
                entries.insert(segment_key(key, index), text.into_owned());
            })?;
        } else if markup::has_prose(&value) {
            entries.insert(key.to_owned(), value.into_owned());
        }
        Ok(())
    })?;
    Ok(entries)
}

/// Fields of a quest or a task that hold the ID of something in the game.
const THINGS: [&str; 7] = [
    "icon",
    "item",
    "entity",
    "biome",
    "structure",
    "dimension",
    "to_observe",
];

pub(super) fn ids(path: &str, bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let format = Format::from_path(path)?;
    let source = format.source(bytes)?;
    let mut ids = Vec::new();
    format.strings(&source, &mut |key, value, _| {
        let field = key.rsplit('.').next().unwrap_or(key);
        if field == "id" || THINGS.contains(&field) {
            ids.push((key.to_owned(), value.into_owned()));
        }
        Ok(())
    })?;
    Ok(ids)
}

/// What the quest book needs of a translated slot. A component's segment is
/// plain text to it: only whole strings carry markup and format limits.
pub(super) fn check(path: &str, key: &str, source: &str, target: &str, reasons: &mut Reasons) {
    let Ok(format) = Format::from_path(path) else {
        return;
    };
    if key.contains(JSON_SEGMENT) {
        return;
    }
    reasons.literals(markup::tokens(source), markup::tokens(target));
    if source_component(format, target).is_some() {
        reasons.code();
    }
    match format {
        Format::LegacyText if !legacy_text::is_line(target) => reasons.line_break(),
        Format::LegacySnbt if target.contains(['\r', '\n']) => reasons.line_break(),
        Format::Nbt => {
            let length = nbt::encoded_len(target);
            if length > nbt::MAX_STRING {
                reasons.too_long(length, nbt::MAX_STRING);
            }
        }
        _ => {}
    }
}

pub(super) fn apply(path: &str, bytes: &[u8], picks: &mut Picks<'_>) -> Result<Vec<u8>, String> {
    let format = Format::from_path(path)?;
    let source = format.source(bytes)?;
    let mut output = Splice::new(&source);
    format.visit(path, &source, |key, value, span| {
        if let Some(component) = source_component(format, &value) {
            if let Some(rebuilt) = component::apply(&value, component, key, picks)? {
                write_value(format, &source, &mut output, span, &rebuilt, true)?;
            }
        } else if markup::has_prose(&value)
            && let Some(replacement) = picks.take(key, &value)
        {
            write_value(format, &source, &mut output, span, replacement, false)?;
        }
        Ok(())
    })?;
    let Some(output) = output.finish() else {
        return Ok(bytes.to_vec());
    };
    if output.len() > MAX_BYTES {
        return Err("translated FTB Quests file exceeds 64 MiB".into());
    }
    if matches!(source, Cow::Owned(_)) {
        nbt::deflate(&output)
    } else {
        Ok(output)
    }
}

fn source_component(format: Format, value: &str) -> Option<&serde_json::value::RawValue> {
    // The 1.12 external text reader does not deserialize Minecraft JSON.
    if format == Format::LegacyText {
        None
    } else {
        component::parse(value)
    }
}

fn write_value(
    format: Format,
    source: &[u8],
    output: &mut Splice<'_>,
    span: Range<usize>,
    value: &str,
    component: bool,
) -> Result<(), String> {
    match format {
        Format::Nbt => {
            let original = &source[span.start + 2..span.end];
            nbt::write_string(output.replace(span), original, value)
        }
        Format::LegacyText => {
            output.replace(span).extend_from_slice(value.as_bytes());
            Ok(())
        }
        Format::LegacySnbt => {
            text::write_legacy_string(output.replace(span), value);
            Ok(())
        }
        Format::Snbt | Format::SnbtLocale => {
            text::write_snbt_string(output.replace(span), value, component);
            Ok(())
        }
        Format::Json5 => serde_json::to_writer(output.replace(span), value)
            .map_err(|error| format!("could not encode FTB Quests JSON5 string: {error}")),
    }
}

fn translatable(format: Format, path: &str, key: &str) -> bool {
    if format == Format::SnbtLocale {
        return locale_key(key);
    }
    if key == "lock_message" && matches!(format, Format::Snbt | Format::Json5) {
        let mut parts = path.rsplit(['/', '\\']);
        return parts.next().is_some_and(|name| {
            name.eq_ignore_ascii_case("data.snbt") || name.eq_ignore_ascii_case("data.json5")
        }) && parts
            .next()
            .is_some_and(|dir| dir.eq_ignore_ascii_case("quests"))
            && parts
                .next()
                .is_some_and(|dir| dir.eq_ignore_ascii_case("ftbquests"));
    }
    fn without_index(segment: &str) -> &str {
        segment.split('[').next().unwrap_or(segment)
    }
    let (ancestors, last) = key.rsplit_once('.').unwrap_or(("", key));
    // On 1.20.1 these tooltips are written inline by ChapterImage. 1.21.1
    // reads that field for migration; native exports use image.<id>.title.
    if matches!(format, Format::Snbt | Format::Json5)
        && indexed_field(ancestors) == Some("images")
        && indexed_field(last) == Some("hover")
    {
        return true;
    }
    matches!(
        without_index(last),
        "title"
            | "name"
            | "description"
            | "text"
            | "subtitle"
            | "quest_desc"
            | "quest_subtitle"
            | "chapter_subtitle"
            | "Lore"
            | "Name"
    ) && (format != Format::Json5
        || !ancestors
            .split('.')
            .any(|segment| without_index(segment) == "components"))
}

fn locale_key(key: &str) -> bool {
    let mut parts = key.split('.');
    let (Some(kind), Some(id), Some(field), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if !hex_id(id, 16)
        || !matches!(
            kind,
            "file"
                | "chapter"
                | "chapter_group"
                | "quest"
                | "task"
                | "reward"
                | "reward_table"
                | "quest_link"
                | "image"
        )
    {
        return false;
    }
    if let Some(field) = indexed_field(field) {
        return matches!(
            (kind, field),
            ("quest", "quest_desc") | ("chapter", "chapter_subtitle")
        );
    }
    field == "title" || (kind == "quest" && field == "quest_subtitle")
}

fn indexed_field(segment: &str) -> Option<&str> {
    let (field, index) = segment.split_once('[')?;
    let index = index.strip_suffix(']')?;
    (!index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())).then_some(field)
}

fn segment_key(key: &str, index: usize) -> String {
    format!("{key}{JSON_SEGMENT}{index}]")
}

// The v1 notation is intentionally not a path parser: dotted keys in JSON5
// locale files are written exactly as-is, alongside structural `[i]` paths.
#[derive(Default)]
struct KeyPath(String);

impl KeyPath {
    fn field<T>(&mut self, name: &str, visit: impl FnOnce(&mut Self) -> T) -> T {
        let len = self.0.len();
        if len != 0 {
            self.0.push('.');
        }
        self.0.push_str(name);
        let result = visit(self);
        self.0.truncate(len);
        result
    }

    fn element<T>(&mut self, index: usize, visit: impl FnOnce(&mut Self) -> T) -> T {
        let len = self.0.len();
        write!(self.0, "[{index}]").expect("writing to String does not fail");
        let result = visit(self);
        self.0.truncate(len);
        result
    }
}

// Allocate output only on the first edit; it stays private until the entire
// input has parsed. All callers pass complete, non-overlapping source spans.
struct Splice<'a> {
    source: &'a [u8],
    output: Vec<u8>,
    copied: usize,
}

impl<'a> Splice<'a> {
    fn new(source: &'a [u8]) -> Self {
        Self {
            source,
            output: Vec::new(),
            copied: 0,
        }
    }

    fn replace(&mut self, span: Range<usize>) -> &mut Vec<u8> {
        if self.copied == 0 {
            self.output.reserve(self.source.len());
        }
        self.output
            .extend_from_slice(&self.source[self.copied..span.start]);
        self.copied = span.end;
        &mut self.output
    }

    fn finish(mut self) -> Option<Vec<u8>> {
        if self.copied == 0 {
            return None;
        }
        self.output.extend_from_slice(&self.source[self.copied..]);
        Some(self.output)
    }
}

#[derive(serde::Deserialize)]
struct BorrowedText<'a>(#[serde(borrow)] Cow<'a, str>);
