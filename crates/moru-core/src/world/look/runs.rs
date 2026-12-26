//! A component in the pieces the game draws: words of one style each, and
//! what the game puts between them while the map is played.
//! https://minecraft.wiki/w/Text_component_format

use std::sync::Arc;

use serde::Serialize;

use crate::structured::datapack::component;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{Kind, Parse};
use crate::world::visit::TOO_DEEP;

/// How words look as far as their component says. The rest is as around them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::world) struct Style {
    pub color: Option<u32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underlined: Option<bool>,
    pub strikethrough: Option<bool>,
    pub obfuscated: Option<bool>,
    pub font: Option<Arc<str>>,
}

/// Something only the game knows, and only while it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Value {
    pub kind: ValueKind,
    /// The objective, the selector, the path, the key, the argument.
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    Score,
    Selector,
    Nbt,
    /// A key of the player's keyboard or mouse.
    Key,
    /// What a macro puts there.
    Argument,
    /// The game's own words, in the player's language.
    Translation,
    /// A picture between the letters.
    Object,
}

#[derive(Clone, Debug)]
pub(in crate::world) enum Said {
    Words(String),
    Value(Value),
    Translation {
        key: String,
        /// What stands there when nobody has the key, and where that is.
        fallback: Option<(String, usize)>,
        with: Vec<Vec<Run>>,
    },
}

#[derive(Clone, Debug)]
pub(in crate::world) struct Run {
    pub said: Said,
    pub style: Style,
    /// Where the string of its words, or what the game fills in, starts.
    pub at: usize,
}

/// What a component shows, and what each of its tooltips does.
#[derive(Clone, Debug, Default)]
pub(in crate::world) struct Runs {
    pub shown: Vec<Run>,
    pub hovers: Vec<Vec<Run>>,
}

impl Runs {
    /// A string the game doesn't read as a component.
    pub fn plain(text: &str) -> Self {
        Runs {
            shown: vec![Run {
                said: Said::Words(text.to_owned()),
                style: Style::default(),
                at: 0,
            }],
            hovers: Vec::new(),
        }
    }

    /// What the map puts there by functions of its own.
    pub fn filled(name: &str) -> Self {
        Runs {
            shown: vec![Run {
                said: value(ValueKind::Argument, name),
                style: Style::default(),
                at: 0,
            }],
            hovers: Vec::new(),
        }
    }

    /// Those of a component that has no more than `room` others around the
    /// innermost. `says`: whether the game shows a key as it is.
    pub fn of<N: Node>(component: N, room: usize, says: &dyn Fn(&str) -> bool) -> Parse<Self> {
        let mut runs = Runs::default();
        let mut shown = Vec::new();
        walk(
            component,
            &Style::default(),
            (room, says),
            &mut shown,
            &mut runs.hovers,
        )?;
        runs.shown = shown;
        Ok(runs)
    }
}

/// How deep it still goes, and whether the game shows a key as it is.
type Reach<'s> = (usize, &'s dyn Fn(&str) -> bool);

fn walk<N: Node>(
    node: N,
    around: &Style,
    (room, says): Reach<'_>,
    runs: &mut Vec<Run>,
    hovers: &mut Vec<Vec<Run>>,
) -> Parse<()> {
    let inside = (room.checked_sub(1).ok_or(TOO_DEEP)?, says);
    match node.kind() {
        Kind::String | Kind::Other => {
            runs.push(Run {
                said: said(node)?,
                style: around.clone(),
                at: node.start(),
            });
            Ok(())
        }
        // The first one is what the others inherit from.
        Kind::List => {
            let mut first: Option<Style> = None;
            node.items(&mut |item| {
                walk(item, first.as_ref().unwrap_or(around), inside, runs, hovers)?;
                if first.is_none() {
                    first = Some(around.of_first(item)?);
                }
                Ok(())
            })
        }
        Kind::Object => {
            let style = around.within(node)?;
            let parts = component::parts(node)?;
            content(node, &parts, &style, inside, runs, hovers)?;
            for hover in parts.hover.into_iter().flatten() {
                let mut shown = Vec::new();
                walk(hover, &Style::default(), inside, &mut shown, hovers)?;
                hovers.push(shown);
            }
            parts.extra.map_or(Ok(()), |extra| {
                extra.items(&mut |item| walk(item, &style, inside, runs, hovers))
            })
        }
    }
}

/// A string, or a number or a macro's argument where the game expects one.
fn said<N: Node>(node: N) -> Parse<Said> {
    if let Some(text) = node.string()? {
        return Ok(Said::Words(text.into_owned()));
    }
    let literal = node.literal();
    Ok(match argument(literal) {
        Some(name) => value(ValueKind::Argument, name),
        None => Said::Words(literal.to_owned()),
    })
}

/// The name in `$(name)`.
pub(super) fn argument(text: &str) -> Option<&str> {
    text.strip_prefix("$(")?.strip_suffix(')')
}

fn value(kind: ValueKind, name: &str) -> Said {
    Said::Value(Value {
        kind,
        name: name.to_owned(),
    })
}

/// What an object shows before its `extra`.
fn content<N: Node>(
    node: N,
    parts: &component::Parts<N>,
    style: &Style,
    (room, says): Reach<'_>,
    runs: &mut Vec<Run>,
    hovers: &mut Vec<Vec<Run>>,
) -> Parse<()> {
    let [text, translate, score, selector, keybind, nbt, sprite] = node.fields([
        "text",
        "translate",
        "score",
        "selector",
        "keybind",
        "nbt",
        "sprite",
    ])?;
    let mut push = |said, at| {
        let style = style.clone();
        runs.push(Run { said, style, at });
    };
    let own = |field: &Option<N>| match (field, &parts.text) {
        (Some(field), Some(text)) => field.start() == text.start(),
        _ => false,
    };
    if let Some(text) = text.filter(|text| own(&Some(*text)) || text.kind() == Kind::Other) {
        let at = match text.kind() {
            Kind::Other => node.start(),
            _ => text.start(),
        };
        push(said(text)?, at);
        return Ok(());
    }
    if let Some(translate) = translate
        && let Some(key) = translate.string()?.map(|key| key.into_owned())
    {
        if parts.text.is_none() && says(&key) {
            push(Said::Words(key), translate.start());
            return Ok(());
        }
        let mut with = Vec::new();
        if let Some(arguments) = parts.with {
            arguments.items(&mut |argument| {
                let mut shown = Vec::new();
                walk(argument, style, (room, says), &mut shown, hovers)?;
                with.push(shown);
                Ok(())
            })?;
        }
        let fallback = match parts.text {
            Some(text) => text.string()?.map(|own| (own.into_owned(), text.start())),
            None => None,
        };
        let said = Said::Translation {
            key,
            fallback,
            with,
        };
        push(said, node.start());
        return Ok(());
    }
    if !parts.filled {
        return Ok(());
    }
    let string = |field: Option<N>| -> Parse<Option<String>> {
        let text = field.as_ref().map(Node::string).transpose()?.flatten();
        Ok(text.map(|text| text.into_owned()))
    };
    let objective = match score {
        Some(score) => string(score.fields::<1>(["objective"])?[0])?,
        None => None,
    };
    let (kind, name) = if let Some(objective) = objective {
        (ValueKind::Score, objective)
    } else if let Some(selector) = string(selector)? {
        (ValueKind::Selector, selector)
    } else if let Some(key) = string(keybind)? {
        (ValueKind::Key, key)
    } else if let Some(path) = string(nbt)? {
        (ValueKind::Nbt, path)
    } else {
        (ValueKind::Object, string(sprite)?.unwrap_or_default())
    };
    push(value(kind, &name), node.start());
    Ok(())
}

impl Style {
    /// What `object` says itself.
    pub fn of<N: Node>(object: N) -> Parse<Self> {
        Style::default().within(object)
    }

    /// Of what is in `object`, which is in something of this style.
    fn within<N: Node>(&self, object: N) -> Parse<Self> {
        let [
            color,
            bold,
            italic,
            underlined,
            strikethrough,
            obfuscated,
            font,
        ] = object.fields([
            "color",
            "bold",
            "italic",
            "underlined",
            "strikethrough",
            "obfuscated",
            "font",
        ])?;
        // Old generators wrote `"bold":"true"`, which works.
        let on = |field: Option<N>, around: Option<bool>| -> Parse<Option<bool>> {
            Ok(match field {
                Some(field) => Some(field.is_true() || field.string()?.as_deref() == Some("true")),
                None => around,
            })
        };
        let color = match &color {
            Some(color) => color.string()?.as_deref().and_then(color_of),
            None => None,
        };
        let font = match &font {
            Some(font) => font.string()?.map(|font| Arc::from(&*font)),
            None => None,
        };
        Ok(Style {
            color: color.or(self.color),
            bold: on(bold, self.bold)?,
            italic: on(italic, self.italic)?,
            underlined: on(underlined, self.underlined)?,
            strikethrough: on(strikethrough, self.strikethrough)?,
            obfuscated: on(obfuscated, self.obfuscated)?,
            font: font.or_else(|| self.font.clone()),
        })
    }

    /// What the first element of a list hands on to the others.
    fn of_first<N: Node>(&self, first: N) -> Parse<Self> {
        match first.kind() {
            Kind::Object => self.within(first),
            Kind::List => {
                let mut style = None;
                first.items(&mut |item| {
                    if style.is_none() {
                        style = Some(self.of_first(item)?);
                    }
                    Ok(())
                })?;
                Ok(style.unwrap_or_else(|| self.clone()))
            }
            _ => Ok(self.clone()),
        }
    }
}

/// The 16 colours of old, in the order of their codes `0` to `f`.
pub(super) const COLORS: [(&str, u32); 16] = [
    ("black", 0x00_0000),
    ("dark_blue", 0x00_00aa),
    ("dark_green", 0x00_aa00),
    ("dark_aqua", 0x00_aaaa),
    ("dark_red", 0xaa_0000),
    ("dark_purple", 0xaa_00aa),
    ("gold", 0xff_aa00),
    ("gray", 0xaa_aaaa),
    ("dark_gray", 0x55_5555),
    ("blue", 0x55_55ff),
    ("green", 0x55_ff55),
    ("aqua", 0x55_ffff),
    ("red", 0xff_5555),
    ("light_purple", 0xff_55ff),
    ("yellow", 0xff_ff55),
    ("white", 0xff_ffff),
];

pub(crate) fn color_of(name: &str) -> Option<u32> {
    if let Some(hex) = name.strip_prefix('#') {
        return u32::from_str_radix(hex, 16)
            .ok()
            .filter(|color| *color <= 0xff_ffff);
    }
    COLORS
        .iter()
        .find_map(|(own, color)| (*own == name).then_some(*color))
}
