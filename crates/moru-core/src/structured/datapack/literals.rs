//! The literal strings of a text component in a structure template, in order.
//! The order numbers their keys, so it never changes: only `text` and `extra`
//! are followed, and a translated or resolved component keeps its own text.

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::world::nbt::{COMPOUND, LIST, STRING, Tag};

const MAX_DEPTH: usize = 48;

#[derive(Deserialize)]
struct Fields<'a> {
    #[serde(borrow)]
    text: Option<&'a RawValue>,
    #[serde(borrow)]
    extra: Option<&'a RawValue>,
    #[serde(borrow)]
    translate: Option<&'a RawValue>,
    #[serde(borrow)]
    keybind: Option<&'a RawValue>,
    #[serde(borrow)]
    score: Option<&'a RawValue>,
    #[serde(borrow)]
    selector: Option<&'a RawValue>,
    #[serde(borrow)]
    nbt: Option<&'a RawValue>,
}

/// The tokens of a JSON component; `None` when it nests too deep to follow.
pub(super) fn json<'a>(
    raw: &'a RawValue,
    depth: usize,
    emit: &mut impl FnMut(&'a str, String),
) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    let raw = raw.get();
    match raw.as_bytes().first() {
        Some(b'"') => {
            if let Ok(text) = serde_json::from_str(raw) {
                emit(raw, text);
            }
        }
        Some(b'{') => {
            let Ok(fields) = serde_json::from_str::<Fields>(raw) else {
                return Some(());
            };
            let resolved = fields.translate.is_some()
                || fields.keybind.is_some()
                || fields.score.is_some()
                || fields.selector.is_some()
                || fields.nbt.is_some();
            if !resolved && let Some(text) = fields.text.filter(|t| t.get().starts_with('"')) {
                json(text, depth + 1, emit)?;
            }
            if let Some(extra) = fields.extra.filter(|t| t.get().starts_with('[')) {
                json(extra, depth + 1, emit)?;
            }
        }
        Some(b'[') => {
            if let Ok(children) = serde_json::from_str::<Vec<&RawValue>>(raw) {
                for child in children {
                    json(child, depth + 1, emit)?;
                }
            }
        }
        _ => {}
    }
    Some(())
}

/// The string tags of a component stored as NBT.
pub(super) fn nbt<'a>(tag: Tag<'a>, emit: &mut impl FnMut(Tag<'a>, String)) {
    match tag.ty {
        STRING => {
            if let Some(text) = tag.string() {
                emit(tag, text.into_owned());
            }
        }
        COMPOUND => {
            let resolved = [
                b"translate".as_slice(),
                b"keybind",
                b"score",
                b"selector",
                b"nbt",
            ]
            .into_iter()
            .any(|key| tag.compound().any(|(name, _)| name == key));
            if !resolved && let Some(text) = tag.get(b"text").filter(|tag| tag.ty == STRING) {
                nbt(text, emit);
            }
            if let Some(extra) = tag.get(b"extra").filter(|tag| tag.ty == LIST) {
                nbt(extra, emit);
            }
        }
        LIST => {
            for child in tag.list() {
                nbt(child.unwrapped(), emit);
            }
        }
        _ => {}
    }
}
