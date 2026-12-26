//! Extract translatable text slots from game data, and apply edits to the original template.

pub(crate) mod datapack;
mod ftb;
pub(crate) mod guide;
mod inline;
#[cfg(feature = "native")]
mod kubejs;
pub(crate) mod menu;
mod narrative;
mod rules;

use crate::handlers::Handler;
use crate::parsers::Entries;

#[cfg(feature = "native")]
pub use rules::RowRule;
use rules::{Picks, Reasons};
#[cfg(feature = "native")]
pub(crate) use {ftb::legacy_ftb_data, kubejs::scan as scan_script};

pub(crate) fn extract(handler: Handler, path: &str, bytes: &[u8]) -> Result<Entries, String> {
    match handler {
        Handler::Menu => menu::extract(path, bytes),
        Handler::Datapack => datapack::extract(path, bytes),
        Handler::FtbQuests => ftb::extract(path, bytes),
        #[cfg(feature = "native")]
        Handler::KubeJsDisplayName => kubejs::extract(path, bytes),
        Handler::Guide => guide::extract(path, bytes),
        Handler::World => unreachable!("a map's rows are not a file"),
        Handler::Language => unreachable!("language files use the language parser"),
        _ => narrative::extract(handler, path, bytes),
    }
}

/// The IDs in a chapter of an FTB quest book, those of its parts and of the
/// game's things they show or ask for, each with where it is
/// (`quests[3].tasks[0].id`, `quests[3].icon`), in the file's order. A file
/// that can't be read has none.
pub fn quest_ids(path: &str, bytes: &[u8]) -> Vec<(String, String)> {
    ftb::ids(path, bytes).unwrap_or_default()
}

/// A file with its translations written in, and the rows its writer refused:
/// their slots keep the source text.
pub(crate) struct Written {
    pub(crate) contents: Vec<u8>,
    /// How many slots changed.
    pub(crate) taken: usize,
    pub(crate) refused: Vec<(String, Vec<String>)>,
}

/// `sources` tells which of the translated rows are lines of one text.
pub(crate) fn apply(
    handler: Handler,
    path: &str,
    original: &[u8],
    translated: &Entries,
    sources: &Entries,
) -> Result<Written, String> {
    let mut picks = Picks::new(handler, path, translated, sources);
    let contents = match handler {
        Handler::Menu => menu::apply(path, original, &mut picks),
        Handler::Datapack => datapack::apply(path, original, &mut picks),
        Handler::FtbQuests => ftb::apply(path, original, &mut picks),
        #[cfg(feature = "native")]
        Handler::KubeJsDisplayName => kubejs::apply(path, original, &mut picks),
        Handler::Guide => guide::apply(path, original, &mut picks),
        Handler::World => unreachable!("a map is written as a copy of its save"),
        Handler::Language => unreachable!("language files use the language writer"),
        _ => narrative::apply(handler, path, original, &mut picks),
    }?;
    Ok(Written {
        contents,
        taken: picks.taken,
        refused: picks.refused,
    })
}

/// What `apply` writes, or the first refused row as its error.
#[cfg(test)]
fn written(
    handler: Handler,
    path: &str,
    original: &[u8],
    translated: &Entries,
) -> Result<Vec<u8>, String> {
    let Written {
        contents, refused, ..
    } = apply(handler, path, original, translated, &Entries::new())?;
    match refused.first() {
        Some((key, reasons)) => Err(format!("{key}: {}", reasons.join("; "))),
        None => Ok(contents),
    }
}
