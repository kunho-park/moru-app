//! Player-visible FancyMenu customization, Darkhax Tips text and the yellow
//! lines on the title. Only known fields are visited, and apply always starts
//! from the original bytes.

mod component;
mod fancy;
mod prose;
mod splashes;
#[cfg(test)]
mod tests;

use std::{borrow::Cow, ops::Range};

use super::{Picks, Reasons};
use crate::parsers::Entries;

const FANCY_ROOT: &str = "config/fancymenu/customization/";

#[derive(Clone, Copy)]
enum Format {
    FancyMenu,
    Tips,
    Splashes,
}

fn format(path: &str) -> Option<Format> {
    let path = path.strip_prefix('/').unwrap_or(path);
    if let Some(relative) = path.strip_prefix(FANCY_ROOT) {
        let (stem, suffix) = relative.rsplit_once('.')?;
        return (!stem.is_empty()
            && suffix.eq_ignore_ascii_case("txt")
            && stem
                .split('/')
                .all(|part| !part.is_empty() && !part.starts_with('.')))
        .then_some(Format::FancyMenu);
    }
    pack_member(path).map(|(_, kind)| kind)
}

/// The exact `assets/` member tail of a file that a resource pack has,
/// independent of where the pack was mounted. Output uses this too; pack names
/// may themselves be `assets`.
pub(crate) fn pack_relative(path: &str) -> Option<&str> {
    pack_member(path).map(|(relative, _)| relative)
}

fn pack_member(path: &str) -> Option<(&str, Format)> {
    let path = path.strip_prefix('/').unwrap_or(path);
    let relative = if let Some((archive, member)) = path.rsplit_once("!/") {
        let mounted = archive
            .strip_prefix("mods/")
            .and_then(|name| name.strip_suffix(".jar"))
            .is_some_and(mount_child)
            || resource_pack_child(archive)
                .and_then(|name| name.strip_suffix(".zip"))
                .is_some_and(mount_child);
        if !mounted {
            return None;
        }
        member.strip_prefix("assets/")?
    } else if let Some(relative) = ["assets/", "kubejs/assets/", "resources/"]
        .into_iter()
        .find_map(|root| path.strip_prefix(root))
    {
        // Resource Loader's root `resources/<namespace>` is implicit assets.
        relative
    } else {
        let (pack, member) = resource_pack_child(path)?.split_once('/')?;
        if !mount_child(pack) {
            return None;
        }
        member.strip_prefix("assets/")?
    };
    if relative == splashes::PATH {
        return Some((relative, Format::Splashes));
    }
    let mut parts = relative.splitn(3, '/');
    let namespace = parts.next()?;
    if parts.next()? != "tips" || !resource_part(namespace) {
        return None;
    }
    let stem = parts.next()?.strip_suffix(".json")?;
    stem.split('/')
        .all(resource_part)
        .then_some((relative, Format::Tips))
}

fn resource_pack_child(path: &str) -> Option<&str> {
    let configured = path.strip_prefix("config/");
    let path = configured.unwrap_or(path);
    crate::handlers::PACK_ROOTS
        .into_iter()
        .find_map(|(root, kind)| {
            let known = configured.is_none()
                || matches!(root, "openloader/resources" | "paxi/resourcepacks");
            if kind != "resourcepacks" || !known {
                return None;
            }
            path.strip_prefix(root)?.strip_prefix('/')
        })
}

fn mount_child(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\'])
}

fn resource_part(part: &str) -> bool {
    !part.is_empty()
        && !matches!(part, "." | "..")
        && part.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.')
        })
}

pub(crate) fn accepts(path: &str) -> bool {
    format(path).is_some()
}

#[derive(Clone, Copy)]
enum Style {
    /// A line that is one text, whatever is in it.
    Whole,
    Literal,
    Fancy,
    Markdown,
}

struct Slot<'a> {
    raw: &'a str,
    text: Cow<'a, str>,
    style: Style,
    json: bool,
}

impl<'a> Slot<'a> {
    fn plain(raw: &'a str, style: Style) -> Self {
        Self {
            raw,
            text: Cow::Borrowed(raw),
            style,
            json: false,
        }
    }
}

fn visit<'a>(
    path: &str,
    bytes: &'a [u8],
    mut slot: impl FnMut(&str, Slot<'a>) -> Result<(), String>,
) -> Result<(), String> {
    let kind = format(path).ok_or_else(|| format!("unsupported menu text path: {path}"))?;
    let source = std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .map_err(|error| format!("{path}: {error}"))?;
    let result = match kind {
        Format::FancyMenu => fancy::visit(source, &mut slot),
        Format::Tips => component::tips(source, &mut slot),
        Format::Splashes => splashes::visit(source, &mut slot),
    };
    result.map_err(|error| format!("{path}: {error}"))
}

/// The parts of a text with their keys. They are numbered as when a link still
/// ended a part and its words were one by themselves, so that the parts after
/// it keep the keys they had.
fn keyed<'t>(
    base: &'t str,
    slot: &'t Slot<'_>,
) -> impl Iterator<Item = (Cow<'t, str>, prose::Part)> {
    let (mut plain, mut links) = (0, 0);
    prose::parts(&slot.text, slot.style).map(move |part| {
        let (kind, count) = if part.link {
            ("link", links)
        } else {
            ("part", plain)
        };
        let key = if part.link || count != 0 {
            Cow::Owned(format!("{base}.{kind}[{count}]"))
        } else {
            Cow::Borrowed(base)
        };
        plain += part.stretches;
        links += part.named;
        (key, part)
    })
}

pub(super) fn extract(path: &str, bytes: &[u8]) -> Result<Entries, String> {
    let mut entries = Entries::new();
    visit(path, bytes, |key, slot| {
        for (key, part) in keyed(key, &slot) {
            entries.insert(key.into_owned(), part.text(&slot.text).into_owned());
        }
        Ok(())
    })?;
    Ok(entries)
}

/// A translation sits between the source's controls and brings none of its
/// own. The key tells the style: only a `source` field is Markdown.
pub(super) fn check(path: &str, key: &str, source: &str, target: &str, reasons: &mut Reasons) {
    let field = [".part[", ".link["]
        .into_iter()
        .find_map(|kind| key.split_once(kind))
        .map_or(key, |(field, _)| field);
    let style = match format(path) {
        Some(Format::FancyMenu) if field.ends_with(".source") => Style::Markdown,
        Some(Format::FancyMenu) => Style::Fancy,
        Some(Format::Splashes) => return splashes::check(target, reasons),
        _ => Style::Literal,
    };
    reasons.invented(
        prose::controls(source, style),
        prose::controls(target, style),
    );
}

pub(super) fn apply(path: &str, bytes: &[u8], picks: &mut Picks<'_>) -> Result<Vec<u8>, String> {
    let mut edits = Vec::new();
    let mut capacity = bytes.len();
    visit(path, bytes, |key, slot| {
        let start = slot.raw.as_ptr().addr() - bytes.as_ptr().addr();
        let mut offsets = (slot.json && matches!(&slot.text, Cow::Owned(_)))
            .then(|| component::Offsets::new(slot.raw, &slot.text));
        for (id, part) in keyed(key, &slot) {
            let Some(target) = picks.take(&id, &part.text(&slot.text)) else {
                continue;
            };
            let target = part.written(target);
            let span = if let Some(offsets) = &mut offsets {
                offsets.span(part.span)
            } else {
                let quote = if slot.json { 1 } else { 0 };
                part.span.start + quote..part.span.end + quote
            };
            capacity = capacity - span.len() + target.len();
            edits.push(Edit {
                span: start + span.start..start + span.end,
                value: target,
                json: slot.json,
            });
        }
        Ok(())
    })?;
    if edits.is_empty() {
        return Ok(bytes.to_vec());
    }
    // Component fields are visited in display order, not source order.
    edits.sort_unstable_by_key(|edit| edit.span.start);
    let mut output = Vec::with_capacity(capacity);
    let mut cursor = 0;
    for edit in edits {
        output.extend_from_slice(&bytes[cursor..edit.span.start]);
        if edit.json {
            component::write_fragment(&mut output, &edit.value)
                .map_err(|error| format!("{path}: cannot encode menu text: {error}"))?;
        } else {
            output.extend_from_slice(edit.value.as_bytes());
        }
        cursor = edit.span.end;
    }
    output.extend_from_slice(&bytes[cursor..]);
    Ok(output)
}

struct Edit<'a> {
    span: Range<usize>,
    value: Cow<'a, str>,
    json: bool,
}
