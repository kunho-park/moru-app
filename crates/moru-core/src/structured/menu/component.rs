//! Lossless Minecraft JSON text slots, used by Tips and FancyMenu labels.

use std::{borrow::Cow, fmt::Write, io, ops::Range};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::{Slot, Style};

// Both releases load assets/<namespace>/tips. The 1.20.4 codec takes `tip`;
// 1.21.1 dispatches `tipsmod:simple` and takes `text` instead.
// https://github.com/Darkhax-Minecraft/Tips/wiki/Latest-Documentation#tip-files
// https://github.com/Darkhax-Minecraft/Tips/blob/727f5108de204ca8a56da0837f40a1f5d9cf760b/common/src/main/java/net/darkhax/tipsmod/common/impl/client/tips/SimpleTip.java
#[derive(Deserialize)]
struct Tip<'a> {
    #[serde(borrow, rename = "type")]
    kind: Option<&'a RawValue>,
    #[serde(borrow)]
    title: Option<&'a RawValue>,
    #[serde(borrow)]
    tip: Option<&'a RawValue>,
    #[serde(borrow)]
    text: Option<&'a RawValue>,
}

pub(super) fn tips<'a>(
    source: &'a str,
    visit: &mut impl FnMut(&str, Slot<'a>) -> Result<(), String>,
) -> Result<(), String> {
    if !source.trim_ascii_start().starts_with('{') {
        return Ok(());
    }
    let tip: Tip<'_> = decode(source)?;
    let (field, body) = match decoded(tip.kind)?.as_deref() {
        Some("tipsmod:simple") => ("text", tip.text),
        Some("tipsmod:simple_tip") => ("tip", tip.tip),
        None if tip.kind.is_none() => ("tip", tip.tip),
        _ => return Ok(()),
    };
    let Some(body) = body.filter(|value| value.get().starts_with(['"', '{', '['])) else {
        return Ok(());
    };
    if let Some(title) = tip.title {
        walk(title, &mut String::from("title"), Style::Literal, 0, visit)?;
    }
    walk(body, &mut String::from(field), Style::Literal, 0, visit)
}

pub(super) fn label<'a>(
    raw: &'a str,
    key: &mut String,
    visit: &mut impl FnMut(&str, Slot<'a>) -> Result<(), String>,
) -> Result<(), String> {
    if raw.starts_with(['{', '['])
        && let Ok(component) = serde_json::from_str::<&RawValue>(raw)
    {
        // An object like {"placeholder":"localize",...} is not a component.
        // Neither it nor any event payload is a text slot.
        walk(component, key, Style::Fancy, 0, visit)
    } else {
        visit(key, Slot::plain(raw, Style::Fancy))
    }
}

#[derive(Deserialize)]
struct Fields<'a> {
    #[serde(borrow, rename = "type")]
    kind: Option<&'a RawValue>,
    #[serde(borrow)]
    text: Option<&'a RawValue>,
    #[serde(borrow)]
    translate: Option<&'a RawValue>,
    #[serde(borrow)]
    fallback: Option<&'a RawValue>,
    #[serde(borrow)]
    with: Option<&'a RawValue>,
    #[serde(borrow)]
    keybind: Option<&'a RawValue>,
    #[serde(borrow)]
    selector: Option<&'a RawValue>,
    #[serde(borrow)]
    score: Option<&'a RawValue>,
    #[serde(borrow)]
    nbt: Option<&'a RawValue>,
    #[serde(borrow)]
    extra: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct BorrowedText<'a>(#[serde(borrow)] Cow<'a, str>);

fn decode<'a, T: Deserialize<'a>>(raw: &'a str) -> Result<T, String> {
    serde_json::from_str(raw).map_err(|error| format!("invalid menu JSON: {error}"))
}

fn decoded(raw: Option<&RawValue>) -> Result<Option<Cow<'_, str>>, String> {
    raw.filter(|value| value.get().starts_with('"'))
        .map(|value| decode::<BorrowedText<'_>>(value.get()).map(|value| value.0))
        .transpose()
}

fn walk<'a>(
    value: &'a RawValue,
    id: &mut String,
    style: Style,
    depth: usize,
    visit: &mut impl FnMut(&str, Slot<'a>) -> Result<(), String>,
) -> Result<(), String> {
    if depth > 64 {
        return Err("menu text component exceeds 64 levels".into());
    }
    let raw = value.get();
    match raw.as_bytes().first() {
        Some(b'[') => {
            let start = id.len();
            for (index, item) in decode::<Vec<&RawValue>>(raw)?.into_iter().enumerate() {
                write!(id, "[{index}]").expect("writing to a String");
                walk(item, id, style, depth + 1, visit)?;
                id.truncate(start);
            }
        }
        Some(b'{') => {
            let fields: Fields<'_> = decode(raw)?;
            let kind = decoded(fields.kind)?;
            let component = match kind.as_deref() {
                Some("text") => fields.text.is_some(),
                Some("translatable") => fields.translate.is_some(),
                Some("keybind") => fields.keybind.is_some(),
                Some("selector") => fields.selector.is_some(),
                Some("score") => fields.score.is_some(),
                Some("nbt") => fields.nbt.is_some(),
                None if fields.kind.is_none() => [
                    fields.text,
                    fields.translate,
                    fields.keybind,
                    fields.selector,
                    fields.score,
                    fields.nbt,
                ]
                .into_iter()
                .any(|field| field.is_some()),
                _ => false,
            };
            if !component {
                return Ok(());
            }
            let translatable = kind.as_deref() == Some("translatable")
                || (fields.kind.is_none() && fields.translate.is_some());
            let literal = kind.as_deref() == Some("text")
                || (fields.kind.is_none() && fields.translate.is_none());
            let start = id.len();
            let mut child = |field: &str, value: Option<&'a RawValue>, prefix: char| {
                if let Some(value) = value.filter(|value| value.get().starts_with(prefix)) {
                    id.push('.');
                    id.push_str(field);
                    walk(value, id, style, depth + 1, visit)?;
                    id.truncate(start);
                }
                Ok::<(), String>(())
            };
            if literal {
                child("text", fields.text, '"')?;
            } else if translatable {
                child("fallback", fields.fallback, '"')?;
                child("with", fields.with, '[')?;
            }
            // `extra` is rendered after the parent, not a style/event payload.
            child("extra", fields.extra, '[')?;
        }
        Some(b'"') => {
            let BorrowedText(text) = decode(raw)?;
            visit(
                id,
                Slot {
                    raw,
                    text,
                    style,
                    json: true,
                },
            )?;
        }
        _ => {}
    }
    Ok(())
}

/// Map monotonically increasing boundaries in a decoded JSON string back
/// to its raw content, so untouched controls keep even their `\u` spelling.
/// RawValue and BorrowedText have already validated the JSON and its escapes.
pub(super) struct Offsets<'a> {
    raw: &'a [u8],
    text: &'a str,
    raw_pos: usize,
    text_pos: usize,
}

impl<'a> Offsets<'a> {
    pub(super) fn new(raw: &'a str, text: &'a str) -> Self {
        Self {
            raw: raw.as_bytes(),
            text,
            raw_pos: 1,
            text_pos: 0,
        }
    }

    pub(super) fn span(&mut self, span: Range<usize>) -> Range<usize> {
        let start = self.seek(span.start);
        start..self.seek(span.end)
    }

    fn seek(&mut self, target: usize) -> usize {
        while self.text_pos < target {
            let delta = target - self.text_pos;
            let plain = self.raw[self.raw_pos..self.raw_pos + delta]
                .iter()
                .position(|byte| *byte == b'\\')
                .unwrap_or(delta);
            self.text_pos += plain;
            self.raw_pos += plain;
            if self.text_pos < target {
                let width = self.text[self.text_pos..]
                    .chars()
                    .next()
                    .expect("validated decoded string")
                    .len_utf8();
                self.raw_pos += match (self.raw[self.raw_pos + 1], width) {
                    (b'u', 4) => 12, // JSON UTF-16 surrogate pair
                    (b'u', _) => 6,
                    _ => 2,
                };
                self.text_pos += width;
            }
        }
        self.raw_pos
    }
}

/// Keep the template's quotes and let serde_json escape only the new text.
pub(super) fn write_fragment(output: &mut Vec<u8>, value: &str) -> serde_json::Result<()> {
    value.serialize(&mut serde_json::Serializer::with_formatter(
        output, Fragment,
    ))
}

struct Fragment;

impl serde_json::ser::Formatter for Fragment {
    fn begin_string<W: ?Sized + io::Write>(&mut self, _: &mut W) -> io::Result<()> {
        Ok(())
    }

    fn end_string<W: ?Sized + io::Write>(&mut self, _: &mut W) -> io::Result<()> {
        Ok(())
    }
}
