//! Extract translatable text slots from game data, and apply edits to the original template.

pub(crate) mod datapack;
mod ftb;
pub(crate) mod guide;
mod kubejs;
pub(crate) mod menu;
mod narrative;
mod rules;

use crate::handlers::Handler;
use crate::parsers::Entries;

pub(crate) use ftb::legacy_ftb_data;
pub(crate) use kubejs::scan as scan_script;
pub use rules::RowRule;

pub(crate) fn extract(handler: Handler, path: &str, bytes: &[u8]) -> Result<Entries, String> {
    match handler {
        Handler::Menu => menu::extract(path, bytes),
        Handler::Datapack => datapack::extract(path, bytes),
        Handler::FtbQuests => ftb::extract(path, bytes),
        Handler::KubeJsDisplayName => kubejs::extract(path, bytes),
        Handler::Guide => guide::extract(path, bytes),
        Handler::World => unreachable!("a map's rows are not a file"),
        Handler::Language => unreachable!("language files use the language parser"),
        _ => narrative::extract(handler, path, bytes),
    }
}

pub(crate) fn apply(
    handler: Handler,
    path: &str,
    original: &[u8],
    translated: &Entries,
) -> Result<Vec<u8>, String> {
    match handler {
        Handler::Menu => menu::apply(path, original, translated),
        Handler::Datapack => datapack::apply(path, original, translated),
        Handler::FtbQuests => ftb::apply(path, original, translated),
        Handler::KubeJsDisplayName => kubejs::apply(path, original, translated),
        Handler::Guide => guide::apply(path, original, translated),
        Handler::World => unreachable!("a map is written as a copy of its save"),
        Handler::Language => unreachable!("language files use the language writer"),
        _ => narrative::apply(handler, path, original, translated),
    }
}
