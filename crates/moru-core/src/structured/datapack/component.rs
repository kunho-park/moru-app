//! Walk only Minecraft text components and their visible descendants.

use super::value::{Kind, Parse, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Text,
    Translatable,
    Separated,
    Other,
}

#[derive(Clone, Copy)]
enum Slot {
    Text,
    List,
    Component,
}

pub(super) fn visit<'a>(
    value: Value<'a>,
    emit: &mut impl FnMut(Value<'a>) -> Parse<()>,
) -> Parse<()> {
    match value.kind {
        Kind::String => emit(value),
        Kind::List => value.items(|item| visit(item, emit)),
        Kind::Object => {
            let [
                declared,
                text,
                translate,
                fallback,
                with,
                extra,
                separator,
                score,
                selector,
                keybind,
                nbt,
                old,
                new,
            ] = value.fields([
                "type",
                "text",
                "translate",
                "fallback",
                "with",
                "extra",
                "separator",
                "score",
                "selector",
                "keybind",
                "nbt",
                "hoverEvent",
                "hover_event",
            ])?;
            let typed = declared.map(Value::text).transpose()?.flatten();
            let text = string(text);
            let translate = string(translate);
            let score = score.filter(|value| value.kind == Kind::Object);
            let selector = string(selector);
            let keybind = string(keybind);
            let nbt = string(nbt);
            // A declared type wins when its content is present; otherwise
            // Minecraft infers the type from the first recognized field.
            let content = match typed.as_deref() {
                Some("text") if text.is_some() => Content::Text,
                Some("translatable") if translate.is_some() => Content::Translatable,
                Some("selector") if selector.is_some() => Content::Separated,
                Some("nbt") if nbt.is_some() => Content::Separated,
                Some("score") if score.is_some() => Content::Other,
                Some("keybind") if keybind.is_some() => Content::Other,
                Some("object" | "minecraft:object") => Content::Other,
                _ if text.is_some() => Content::Text,
                _ if translate.is_some() => Content::Translatable,
                _ if score.is_some() => Content::Other,
                _ if selector.is_some() || (keybind.is_none() && nbt.is_some()) => {
                    Content::Separated
                }
                _ => Content::Other,
            };
            let main = match content {
                Content::Text => text,
                Content::Translatable => string(fallback),
                _ => None,
            };
            let mut slots = [
                (main, Slot::Text),
                (
                    with.filter(|_| content == Content::Translatable),
                    Slot::List,
                ),
                (extra, Slot::List),
                (
                    separator.filter(|_| content == Content::Separated),
                    Slot::Component,
                ),
                (
                    old.map(legacy_hover).transpose()?.flatten(),
                    Slot::Component,
                ),
                (
                    new.map(modern_hover).transpose()?.flatten(),
                    Slot::Component,
                ),
            ];
            slots.sort_unstable_by_key(|(value, _)| value.map_or(usize::MAX, |value| value.start));
            for (value, slot) in slots {
                if let Some(value) = value {
                    match slot {
                        Slot::Text => emit(value)?,
                        Slot::List => value.items(|item| visit(item, emit))?,
                        Slot::Component => visit(value, emit)?,
                    }
                }
            }
            Ok(())
        }
        Kind::Other => Ok(()),
    }
}

fn string(field: Option<Value<'_>>) -> Option<Value<'_>> {
    field.filter(|value| value.kind == Kind::String)
}

fn legacy_hover(hover: Value<'_>) -> Parse<Option<Value<'_>>> {
    let [action, contents, value] = hover.fields(["action", "contents", "value"])?;
    Ok(
        match action.map(Value::text).transpose()?.flatten().as_deref() {
            Some("show_text") => contents.or(value),
            Some("show_entity") => match contents {
                Some(entity) => entity.fields(["name"])?[0],
                None => None,
            },
            _ => None,
        },
    )
}

// Java 1.21.5: the action is still show_text, but `hover_event` uses
// `value`, and show_entity inlines the prior `contents` compound.
// https://www.minecraft.net/en-us/article/minecraft-java-edition-1-21-5
fn modern_hover(hover: Value<'_>) -> Parse<Option<Value<'_>>> {
    let [action, value, name] = hover.fields(["action", "value", "name"])?;
    Ok(
        match action.map(Value::text).transpose()?.flatten().as_deref() {
            Some("show_text") => value,
            Some("show_entity") => name,
            _ => None,
        },
    )
}
