//! A text component as a player reads it: its pieces in the order the game
//! shows them, and apart from them what is read on its own — the tooltip of
//! a word, the arguments of a translation.

use super::sentence::Part;
use crate::structured::datapack::component;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{Kind, Parse};

/// A piece and, unless the game fills it in, the string its text is in.
pub(super) struct Piece<N> {
    pub part: Part,
    pub node: Option<N>,
}

/// The message itself, then the texts beside it.
pub(super) fn read<N: Node>(component: N) -> Parse<Vec<Vec<Piece<N>>>> {
    let mut beside = vec![component];
    let mut flows = Vec::new();
    while let Some(&next) = beside.get(flows.len()) {
        let mut flow = Vec::new();
        walk(next, &mut flow, &mut beside)?;
        flows.push(flow);
    }
    Ok(flows)
}

fn walk<N: Node>(node: N, flow: &mut Vec<Piece<N>>, beside: &mut Vec<N>) -> Parse<()> {
    match node.kind() {
        Kind::String => push(node, None, flow),
        Kind::List => node.items(&mut |item| walk(item, flow, beside)),
        Kind::Object => {
            let parts = component::parts(node)?;
            if let Some(text) = parts
                .text
                .map_or_else(|| prose(node), |text| Ok(Some(text)))?
            {
                push(text, event(node)?, flow)?;
            } else if parts.filled {
                flow.push(Piece {
                    part: Part::Value,
                    node: None,
                });
            }
            if let Some(extra) = parts.extra {
                extra.items(&mut |item| walk(item, flow, beside))?;
            }
            if let Some(with) = parts.with {
                with.items(&mut |item| {
                    beside.push(item);
                    Ok(())
                })?;
            }
            beside.extend(parts.separator);
            beside.extend(parts.hover.into_iter().flatten());
            Ok(())
        }
        Kind::Other => Ok(()),
    }
}

/// The game shows a key it doesn't know as it is, so a map can have its text
/// there. A real key has no spaces.
fn prose<N: Node>(node: N) -> Parse<Option<N>> {
    let [translate] = node.fields(["translate"])?;
    let Some(key) = translate else {
        return Ok(None);
    };
    let text = key.string()?;
    Ok(text
        .is_some_and(|text| text.trim().contains(' '))
        .then_some(key))
}

fn push<N: Node>(node: N, event: Option<&'static str>, flow: &mut Vec<Piece<N>>) -> Parse<()> {
    if let Some(text) = node.string()?.map(|text| text.into_owned()) {
        flow.push(Piece {
            part: Part::Text { text, event },
            node: Some(node),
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
