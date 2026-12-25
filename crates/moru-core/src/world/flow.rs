//! A text component as a player reads it: its pieces in the order the game
//! shows them, and apart from them what is read on its own — the tooltip of
//! a word, the arguments of a translation.

use super::sentence::Part;
use super::visit::TOO_DEEP;
use crate::structured::datapack::component;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{Kind, Parse};

/// A piece and, unless the game fills it in, the string its text is in.
pub(super) struct Piece<N> {
    pub part: Part,
    pub node: Option<N>,
    /// The list it is in and its element there, when that is all the element
    /// has. Such pieces can change places: what they look like and what they
    /// do goes along, and what they inherit is the same everywhere in a list.
    pub place: Option<(N, N)>,
}

/// What a text beside the message is to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Beside {
    /// It shows under the pointer.
    Hover,
    /// The game puts it into a translation of its own.
    Argument,
    /// It stands between the names a selector finds.
    Separator,
    /// Who wrote the book, below its title.
    Author,
}

type Flow<N> = (Vec<Piece<N>>, Option<Beside>);

/// Whether the game shows this key of a translation as it is.
type Says<'s> = &'s dyn Fn(&str) -> bool;

/// The message itself, then the texts beside it, of a component that has no
/// more than `room` others around the innermost.
pub(super) fn read<N: Node>(component: N, room: usize, says: Says<'_>) -> Parse<Vec<Flow<N>>> {
    let mut beside = vec![(component, None)];
    let mut flows = Vec::new();
    while let Some(&(next, kind)) = beside.get(flows.len()) {
        let mut flow = Vec::new();
        walk(next, (room, says), &mut flow, &mut beside)?;
        flows.push((flow, kind));
    }
    Ok(flows)
}

type Later<N> = Vec<(N, Option<Beside>)>;

fn walk<N: Node>(
    node: N,
    (room, says): (usize, Says<'_>),
    flow: &mut Vec<Piece<N>>,
    beside: &mut Later<N>,
) -> Parse<()> {
    let inside = room.checked_sub(1).ok_or(TOO_DEEP)?;
    match node.kind() {
        Kind::String => push(node, None, flow),
        // The first one is what the others inherit from.
        Kind::List => walk_list(node, 1, (inside, says), flow, beside),
        Kind::Object => {
            let parts = component::parts(node)?;
            let [text] = node.fields(["text"])?;
            let filled = parts.filled || text.is_some_and(|text| text.kind() == Kind::Other);
            if let Some(text) = parts
                .text
                .map_or_else(|| said(node, says), |text| Ok(Some(text)))?
            {
                push(text, event(node)?, flow)?;
            } else if filled {
                flow.push(Piece {
                    part: Part::Value,
                    node: None,
                    place: None,
                });
            }
            if let Some(extra) = parts.extra {
                walk_list(extra, 0, (inside, says), flow, beside)?;
            }
            if let Some(with) = parts.with {
                with.items(&mut |item| {
                    beside.push((item, Some(Beside::Argument)));
                    Ok(())
                })?;
            }
            let separator = parts.separator.map(|text| (text, Some(Beside::Separator)));
            beside.extend(separator);
            let hover = parts.hover.into_iter().flatten();
            beside.extend(hover.map(|text| (text, Some(Beside::Hover))));
            Ok(())
        }
        // A number, or whatever a macro puts there.
        Kind::Other => {
            flow.push(Piece {
                part: Part::Value,
                node: None,
                place: None,
            });
            Ok(())
        }
    }
}

/// The elements of a list, of which those from `free` on have places.
fn walk_list<N: Node>(
    list: N,
    free: usize,
    around: (usize, Says<'_>),
    flow: &mut Vec<Piece<N>>,
    beside: &mut Later<N>,
) -> Parse<()> {
    let mut index = 0;
    list.elements(&mut |element, item| {
        let before = flow.len();
        walk(item, around, flow, beside)?;
        if let [piece] = &mut flow[before..] {
            piece.place = (index >= free).then_some((list, element));
        }
        index += 1;
        Ok(())
    })
}

/// A map can have its text where the key of a translation goes.
fn said<N: Node>(node: N, says: Says<'_>) -> Parse<Option<N>> {
    let [translate] = node.fields(["translate"])?;
    let Some(key) = translate else {
        return Ok(None);
    };
    let text = key.string()?;
    Ok(text.is_some_and(|text| says(&text)).then_some(key))
}

fn push<N: Node>(node: N, event: Option<&'static str>, flow: &mut Vec<Piece<N>>) -> Parse<()> {
    if let Some(text) = node.string()?.map(|text| text.into_owned()) {
        flow.push(Piece {
            part: Part::Text { text, event },
            node: Some(node),
            place: None,
        });
    }
    Ok(())
}

/// What the words of a component do besides being read. They have to stay on
/// the screen for it.
fn event<N: Node>(node: N) -> Parse<Option<&'static str>> {
    let [click, clicks, hover, hovers, inserts] = node.fields([
        "clickEvent",
        "click_event",
        "hoverEvent",
        "hover_event",
        "insertion",
    ])?;
    Ok(if click.or(clicks).or(inserts).is_some() {
        Some("click")
    } else {
        hover.or(hovers).map(|_| "hover")
    })
}
