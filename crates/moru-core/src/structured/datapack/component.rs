//! Walk only Minecraft text components and their visible descendants.

use std::borrow::Cow;

use super::node::Node;
use super::value::{Kind, Parse};

/// What a component object shows, by the part each field plays. What the
/// game wouldn't show is not there.
pub(crate) struct Parts<N> {
    /// `text`, or what stands in for a translation nobody has.
    pub text: Option<N>,
    /// The game puts something there itself: a score, a name, a key.
    pub filled: bool,
    pub with: Option<N>,
    pub extra: Option<N>,
    pub separator: Option<N>,
    pub hover: [Option<N>; 2],
}

pub(crate) fn parts<N: Node>(object: N) -> Parse<Parts<N>> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Content {
        Text,
        Translatable,
        Separated,
        Other,
    }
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
        index,
        old,
        new,
    ] = object.fields([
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
        // A value of a line in a language file, for owo-lib and NeoForge.
        "index",
        "hoverEvent",
        "hover_event",
    ])?;
    let typed = named(&declared)?;
    let text = string(text);
    let translate = string(translate);
    let score = score.filter(|value| value.kind() == Kind::Object);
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
        _ if selector.is_some() || (keybind.is_none() && nbt.is_some()) => Content::Separated,
        _ => Content::Other,
    };
    let text = match content {
        Content::Text => text,
        Content::Translatable => string(fallback),
        _ => None,
    };
    let object = matches!(typed.as_deref(), Some("object" | "minecraft:object"));
    Ok(Parts {
        filled: text.is_none()
            && (object
                || translate.is_some()
                || score.is_some()
                || selector.is_some()
                || keybind.is_some()
                || nbt.is_some()
                || index.is_some_and(|value| value.kind() == Kind::Other)),
        text,
        with: with.filter(|_| content == Content::Translatable),
        extra,
        separator: separator.filter(|_| content == Content::Separated),
        hover: [
            old.map(legacy_hover).transpose()?.flatten(),
            new.map(modern_hover).transpose()?.flatten(),
        ],
    })
}

/// Whether the key of a line in a language file may lead into a component,
/// `a.b[1].text`. When it says no, there is none.
pub(crate) fn may_lead_into(key: &str) -> bool {
    key.contains('[')
        || [".hoverEvent.", ".hover_event."]
            .iter()
            .any(|field| key.contains(field))
        || [".text", ".fallback", ".separator", ".color", ".font"]
            .iter()
            .any(|field| key.ends_with(field))
}

/// Whether the game finds anything in it to show.
pub(crate) fn is_component<N: Node>(value: N) -> Parse<bool> {
    match value.kind() {
        Kind::String => Ok(true),
        Kind::List => {
            let mut found = false;
            value.items(&mut |item| {
                found |= is_component(item)?;
                Ok(())
            })?;
            Ok(found)
        }
        Kind::Object => {
            let parts = parts(value)?;
            Ok(parts.text.is_some() || parts.filled || parts.extra.is_some())
        }
        Kind::Other => Ok(false),
    }
}

/// Every text of a component, in the order the file has them.
pub(crate) fn visit<N: Node>(value: N, emit: &mut dyn FnMut(N) -> Parse<()>) -> Parse<()> {
    #[derive(Clone, Copy)]
    enum Slot {
        Text,
        List,
        Component,
    }
    match value.kind() {
        Kind::String => emit(value),
        Kind::List => value.items(&mut |item| visit(item, emit)),
        Kind::Object => {
            let Parts {
                text,
                with,
                extra,
                separator,
                hover: [old, new],
                ..
            } = parts(value)?;
            let mut slots = [
                (text, Slot::Text),
                (with, Slot::List),
                (extra, Slot::List),
                (separator, Slot::Component),
                (old, Slot::Component),
                (new, Slot::Component),
            ];
            slots.sort_unstable_by_key(|(value, _)| value.map_or(usize::MAX, Node::start));
            for (value, slot) in slots {
                if let Some(value) = value {
                    match slot {
                        Slot::Text => emit(value)?,
                        Slot::List => value.items(&mut |item| visit(item, emit))?,
                        Slot::Component => visit(value, emit)?,
                    }
                }
            }
            Ok(())
        }
        Kind::Other => Ok(()),
    }
}

fn string<N: Node>(field: Option<N>) -> Option<N> {
    field.filter(|value| value.kind() == Kind::String)
}

fn legacy_hover<N: Node>(hover: N) -> Parse<Option<N>> {
    let [action, contents, value] = hover.fields(["action", "contents", "value"])?;
    Ok(match named(&action)?.as_deref() {
        Some("show_text") => contents.or(value),
        Some("show_entity") => match contents {
            Some(entity) => entity.fields(["name"])?[0],
            None => None,
        },
        _ => None,
    })
}

// Java 1.21.5: the action is still show_text, but `hover_event` uses
// `value`, and show_entity inlines the prior `contents` compound.
// https://www.minecraft.net/en-us/article/minecraft-java-edition-1-21-5
fn modern_hover<N: Node>(hover: N) -> Parse<Option<N>> {
    let [action, value, name] = hover.fields(["action", "value", "name"])?;
    Ok(match named(&action)?.as_deref() {
        Some("show_text") => value,
        Some("show_entity") => name,
        _ => None,
    })
}

fn named<N: Node>(field: &Option<N>) -> Parse<Option<Cow<'_, str>>> {
    field.as_ref().map_or(Ok(None), Node::string)
}
