//! Minecraft Java maps: a save, as a folder or the zip it is shared as, is
//! read for every text a player meets, and written as a translated copy. The
//! save itself is never changed.

mod about;
mod blocks;
mod command;
mod copy;
mod document;
mod flow;
mod graph;
mod lines;
pub mod look;
pub(crate) mod nbt;
pub mod patch;
pub mod pictures;
mod place;
mod plan;
mod redstone;
mod region;
mod resources;
mod save;
mod scan;
mod scenes;
mod scores;
mod sentence;
mod slots;
#[cfg(test)]
mod tests;
mod text;
mod typed;
mod visit;

use std::collections::BTreeMap;
#[cfg(feature = "native")]
use std::path::Path;

use serde::Serialize;

#[cfg(feature = "native")]
use crate::{
    parsers::Entries,
    progress::{ControlledScanError, Inventory, Observer, ScanError},
    scene::Scene,
    translated::FileOutput,
};
#[cfg(feature = "native")]
use {copy::Changes, pictures::MapTile, resources::Resources, save::Save, scan::Asked};

pub use copy::Copied;
#[cfg(feature = "native")]
pub use lines::{LinePack, pack};
pub use plan::{Left, NAMES, PICTURES, ROWS_ROOT, Reason, conflicts, is_rows, refusal};
#[cfg(feature = "native")]
pub use save::disk::{Cover, cover, holds_save, release};
pub use save::{Storage, Stream};
pub use scan::Unreadable;
#[cfg(feature = "native")]
pub(crate) use scan::{drop_games_lines, is_of_own_pack};
pub use text::Refusal;

/// What a scan tells about a map besides its rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MapInfo {
    /// The world's folder, or the zip's name when it has none.
    pub name: String,
    /// The game version that last saved it.
    pub release: Option<String>,
    pub regions: usize,
    pub chunks: usize,
    /// Places with text, by what holds it.
    pub sources: BTreeMap<&'static str, usize>,
    /// Rows whose translation a resource pack alone shows: lines of the map's
    /// language files. All others need a copy of the map, and so do lines the
    /// map's own pack has untranslated in the language itself.
    pub pack_rows: usize,
    pub unreadable: Unreadable,
    /// Text that stays in the source language whatever is translated.
    pub left: Vec<Left>,
    /// Tells this map's text from any other's, whoever has played it: `1-` and
    /// 32 hex digits, or nothing for a map without text.
    pub fingerprint: String,
}

/// A map as rows: its own text, and its resource pack's language files.
#[cfg(feature = "native")]
pub(crate) struct MapScan {
    pub info: MapInfo,
    pub rows: Vec<(String, Entries)>,
    pub languages: Vec<(String, Vec<u8>)>,
    pub scenes: Vec<Scene>,
    pub documents: usize,
}

#[cfg(feature = "native")]
pub(crate) fn scan<O: Observer>(path: &Path, observer: &O) -> Result<MapScan, ControlledScanError> {
    let save = Save::open(path).map_err(ScanError)?;
    let scanned = scan::scan(&save, Resources::of(&save)?, Asked::Scenes, observer)?;
    Ok(MapScan {
        info: MapInfo {
            name: save.name.clone(),
            release: save.release.clone(),
            regions: scanned.regions,
            chunks: scanned.chunks,
            sources: scanned.plan.counts.clone(),
            // Which of the lines are the game's own is up to the scanner.
            pack_rows: 0,
            fingerprint: scanned.fingerprint(),
            unreadable: scanned.unreadable,
            left: scanned.plan.left,
        },
        rows: scanned
            .plan
            .lanes
            .into_iter()
            .map(|lane| (lane.path, lane.rows))
            .collect(),
        languages: [scanned.resources.languages, scanned.resources.beside].concat(),
        scenes: scanned.scenes,
        documents: scanned.documents,
    })
}

/// Write the map at `source` with `files`' translations and `tiles` on its
/// map items to `destination`: a zip when its name ends in `.zip`, a world
/// folder otherwise. It must not exist yet, and the source is read again, so
/// rows whose text changed since have to be left out by the caller. Of two
/// tiles for one map item the later is in the copy. `wrote` is told each file
/// that has its translation.
#[cfg(feature = "native")]
pub fn translate(
    source: &Path,
    files: &[FileOutput],
    tiles: &[MapTile],
    destination: &Path,
    source_locale: &str,
    target_locale: &str,
    wrote: &(dyn Fn(&str) + Sync),
) -> Result<Copied, String> {
    let save = Save::open(source)?;
    let destination = copy::disk::place(&save, destination)?;
    let resources = Resources::of(&save).map_err(|error| error.0)?;
    let scanned =
        scan::scan(&save, resources, Asked::Rows, &Inventory).map_err(|error| error.to_string())?;
    let changes = Changes {
        files,
        tiles,
        locales: (source_locale, target_locale),
    };
    copy::disk::write(&save, &scanned, changes, destination, wrote)
}
