//! A dialog: a window a map opens, with text, things to fill in and buttons.
//! https://minecraft.wiki/w/Dialog

use super::draw::{Drawing, Filled, Scene, WHITE, filled};
use super::layout::{Letters, Paint};
use super::runs::{Value, ValueKind};
use super::sketch::item_id;
use super::{Align, Body, Button, Input, Look};
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{Kind, Parse};
use crate::world::visit::id_of;

const BODY: u32 = 200;
const INPUT: u32 = 200;
const BUTTON: u32 = 150;
/// On either side of a body's text.
const PADDING: u32 = 4;
/// What a line of a button's tooltip has room for.
const TOOLTIP: f32 = 170.0;

/// What a dialog has, with where its texts start in the document.
#[derive(Clone, Debug, Default)]
pub(in crate::world) struct Dialogue {
    title: Option<usize>,
    /// What the button is called that another dialog has for it.
    outside: Option<usize>,
    body: Vec<Told>,
    inputs: Vec<Asked>,
    buttons: Vec<Click>,
    columns: u32,
    exit: Option<Click>,
}

#[derive(Clone, Debug)]
struct Told {
    item: Option<String>,
    text: Option<usize>,
    width: u32,
}

#[derive(Clone, Debug)]
struct Asked {
    of: String,
    width: u32,
    label: Option<usize>,
    options: Vec<usize>,
    slider: Option<Slider>,
}

/// What a slider says: its label and its number, put together.
#[derive(Clone, Debug)]
struct Slider {
    /// The key of the words around them, or these words, and where they start.
    format: Option<(String, usize)>,
    value: String,
}

#[derive(Clone, Debug)]
struct Click {
    width: u32,
    label: Label,
    tooltip: Option<usize>,
}

#[derive(Clone, Debug)]
enum Label {
    At(Option<usize>),
    /// The game's own words.
    Games(&'static str),
    /// Another dialog, by its ID.
    Dialog(String),
}

impl Dialogue {
    /// `None` when `node` is only a part of a dialog.
    pub fn of<N: Node>(node: N) -> Parse<Option<Self>> {
        if node.kind() != Kind::Object {
            return Ok(None);
        }
        let [kind, title, outside, body, inputs] =
            node.fields(["type", "title", "external_title", "body", "inputs"])?;
        let (Some(kind), Some(title)) = (id_of(&kind)?, title) else {
            return Ok(None);
        };
        let kind = kind.trim_start_matches("minecraft:");
        let mut dialog = Dialogue {
            title: Some(title.start()),
            outside: outside.map(N::start),
            columns: 2,
            ..Dialogue::default()
        };
        each(body, &mut |told| {
            let [kind, contents, width, item, about] =
                told.fields(["type", "contents", "width", "item", "description"])?;
            let kind = id_of(&kind)?.unwrap_or_default();
            if kind.trim_start_matches("minecraft:") != "item" {
                dialog.body.push(Told {
                    item: None,
                    text: contents.map(N::start),
                    width: size(width, BODY),
                });
                return Ok(());
            }
            let of = about.map(|about| about.fields(["contents", "width"]));
            let [contents, width] = of.transpose()?.unwrap_or([None; 2]);
            dialog.body.push(Told {
                item: item.map(item_id).transpose()?.flatten(),
                text: contents.or(about).map(N::start),
                width: size(width, BODY),
            });
            Ok(())
        })?;
        each(inputs, &mut |input| {
            let [of, width, label, visible, options] =
                input.fields(["type", "width", "label", "label_visible", "options"])?;
            let of = id_of(&of)?.unwrap_or_default();
            let hidden = visible.is_some_and(|visible| !visible.is_true());
            let mut shown = Vec::new();
            each(options, &mut |option| {
                if option.kind() == Kind::String {
                    shown.push(option.start());
                    return Ok(());
                }
                let [id, display] = option.fields(["id", "display"])?;
                shown.extend(display.or(id).map(N::start));
                Ok(())
            })?;
            let of = of.trim_start_matches("minecraft:");
            dialog.inputs.push(Asked {
                of: of.to_owned(),
                width: size(width, INPUT),
                label: label.filter(|_| !hidden).map(N::start),
                options: shown,
                slider: match of {
                    "number_range" => Some(slider(input)?),
                    _ => None,
                },
            });
            Ok(())
        })?;
        let [columns, exit, width] = node.fields(["columns", "exit_action", "button_width"])?;
        if let Some(columns) = columns.and_then(N::number) {
            dialog.columns = columns.clamp(1, 1 << 10) as u32;
        }
        dialog.exit = exit.map(click).transpose()?;
        match kind {
            "notice" => {
                let [action] = node.fields(["action"])?;
                let ok = Click {
                    width: BUTTON,
                    label: Label::Games("gui.ok"),
                    tooltip: None,
                };
                let action = action.map(click).transpose()?;
                dialog.buttons.push(action.unwrap_or(ok));
                dialog.columns = 1;
            }
            "confirmation" => {
                let [yes, no] = node.fields(["yes", "no"])?;
                for action in [yes, no].into_iter().flatten() {
                    dialog.buttons.push(click(action)?);
                }
            }
            "multi_action" => {
                let [actions] = node.fields(["actions"])?;
                each(actions, &mut |action| {
                    dialog.buttons.push(click(action)?);
                    Ok(())
                })?;
            }
            "dialog_list" => {
                let [dialogs] = node.fields(["dialogs"])?;
                each(dialogs, &mut |other| {
                    let [title, outside] = other.fields(["title", "external_title"])?;
                    dialog.buttons.push(Click {
                        width: size(width, BUTTON),
                        label: match id_of(&Some(other))? {
                            Some(id) => Label::Dialog(id),
                            None => Label::At(outside.or(title).map(N::start)),
                        },
                        tooltip: None,
                    });
                    Ok(())
                })?;
            }
            _ => {}
        }
        Ok(Some(dialog))
    }
}

/// The elements of a list, or the one thing that is there instead.
fn each<N: Node>(node: Option<N>, read: &mut dyn FnMut(N) -> Parse<()>) -> Parse<()> {
    match node {
        Some(list) if list.kind() == Kind::List => list.items(read),
        Some(one) => read(one),
        None => Ok(()),
    }
}

fn size<N: Node>(node: Option<N>, usual: u32) -> u32 {
    let size = node.and_then(N::number);
    size.map_or(usual, |size| size.clamp(1, 1024) as u32)
}

fn slider<N: Node>(input: N) -> Parse<Slider> {
    let [format, initial, start, end] =
        input.fields(["label_format", "initial", "start", "end"])?;
    let number = |field: &Option<N>| -> Option<f32> { field.as_ref()?.literal().parse().ok() };
    let middle = || Some((number(&start)? + number(&end)?) / 2.0);
    let value = number(&initial).or_else(middle);
    Ok(Slider {
        format: id_of(&format)?.zip(format.map(N::start)),
        value: value.map_or(String::new(), |value| value.to_string()),
    })
}

fn click<N: Node>(action: N) -> Parse<Click> {
    let [label, width, tooltip] = action.fields(["label", "width", "tooltip"])?;
    Ok(Click {
        width: size(width, BUTTON),
        label: Label::At(label.map(N::start)),
        tooltip: tooltip.map(N::start),
    })
}

impl<'d> Drawing<'d> {
    /// The window `dialog`, or when its text at `at` is for a button in
    /// another one, that.
    pub(super) fn dialog(&mut self, scene: Scene<'_>, dialog: &Dialogue, at: usize) -> Look {
        if dialog.outside == Some(at) {
            let button = Click {
                width: BUTTON,
                label: Label::At(Some(at)),
                tooltip: None,
            };
            return Look::Dialog {
                title: None,
                body: Vec::new(),
                inputs: Vec::new(),
                buttons: vec![self.button(scene, &button)],
                columns: 1,
                exit: None,
            };
        }
        let title = self.written(scene, dialog.title);
        let title = Some(self.line(&title));
        let mut body = Vec::with_capacity(dialog.body.len());
        for told in &dialog.body {
            let width = told.width.saturating_sub(2 * PADDING);
            let text = self.written(scene, told.text);
            let item = told.item.as_deref();
            body.push(Body {
                item: item.map(|id| id.trim_start_matches("minecraft:").to_owned()),
                width,
                lines: self.aligned(&text, width, Align::Center),
            });
        }
        let mut inputs = Vec::with_capacity(dialog.inputs.len());
        for asked in &dialog.inputs {
            let mut line = |at| {
                let letters = self.written(scene, Some(at));
                self.line(&letters)
            };
            let options = asked.options.iter().map(|at| line(*at)).collect();
            let label = match &asked.slider {
                Some(slider) => {
                    let letters = self.slider(scene, asked.label, slider);
                    Some(self.line(&letters))
                }
                None => asked.label.map(line),
            };
            inputs.push(Input {
                of: asked.of.clone(),
                width: asked.width,
                label,
                options,
            });
        }
        let buttons = dialog.buttons.iter();
        Look::Dialog {
            title,
            body,
            inputs,
            buttons: buttons.map(|click| self.button(scene, click)).collect(),
            columns: dialog.columns,
            exit: dialog.exit.as_ref().map(|click| self.button(scene, click)),
        }
    }

    fn slider(&self, scene: Scene<'_>, label: Option<usize>, slider: &Slider) -> Letters<'d> {
        let white = Paint::plain(WHITE);
        let mut letters = Letters::new(self.fonts);
        let format = slider.format.as_ref();
        let key = format.map_or("options.generic_value", |(key, _)| key);
        let own = format.and_then(|(_, at)| scene.starting(*at));
        let (pattern, row) = match own {
            Some((words, own)) => {
                let rows = self.origins(words, own, scene.answers);
                (key, rows.into_values().next())
            }
            None => {
                let said = self.said(key, scene.answers.is_some());
                said.unwrap_or((format.map_or("%s: %s", |_| key), None))
            }
        };
        for part in filled(pattern, 2) {
            match part {
                Filled::Text(text) => letters.words(text, &white, row, false),
                Filled::Argument(0) => self.put(&mut letters, scene, label, &white),
                Filled::Argument(_) => letters.piece(&slider.value, &white, None, None),
            }
        }
        letters
    }

    fn button(&mut self, scene: Scene<'_>, click: &Click) -> Button {
        let white = Paint::plain(WHITE);
        let label = match &click.label {
            Label::At(at) => self.written(scene, *at),
            Label::Games(key) => {
                let mut letters = Letters::new(self.fonts);
                self.translation(&mut letters, key, &white, scene.answers);
                letters
            }
            Label::Dialog(id) => {
                let mut letters = Letters::new(self.fonts);
                let name = id.rsplit([':', '/']).next().unwrap_or(id);
                let value = Value {
                    kind: ValueKind::Object,
                    name: id.clone(),
                };
                letters.piece(name, &white, None, Some(value));
                letters
            }
        };
        let tooltip = self.written(scene, click.tooltip);
        Button {
            width: click.width,
            label: self.line(&label),
            tooltip: self.lines(&tooltip, TOOLTIP),
        }
    }

    /// The words that start at `at`, in white as every window has them.
    fn written(&self, scene: Scene<'_>, at: Option<usize>) -> Letters<'d> {
        let mut letters = Letters::new(self.fonts);
        self.put(&mut letters, scene, at, &Paint::plain(WHITE));
        letters
    }
}
