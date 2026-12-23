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
pub(crate) mod nbt;
pub mod patch;
mod place;
mod plan;
mod redstone;
mod region;
mod save;
mod scan;
mod scenes;
mod scores;
mod sentence;
mod slots;
#[cfg(test)]
mod tests;
mod text;
mod visit;

use std::collections::BTreeMap;
#[cfg(feature = "native")]
use std::path::Path;

use serde::Serialize;

use crate::progress::ScanError;
#[cfg(feature = "native")]
use crate::{
    parsers::Entries,
    progress::{ControlledScanError, Inventory, Observer},
    scene::Scene,
    translated::FileOutput,
};
use save::Save;

pub use copy::Copied;
pub use plan::{Left, NAMES, ROWS_ROOT, Reason, conflicts, is_rows, refusal};
#[cfg(feature = "native")]
pub use save::disk::{Cover, cover, holds_save, release};
pub use save::{Storage, Stream};
pub use scan::Unreadable;
#[cfg(feature = "native")]
pub(crate) use scan::drop_games_lines;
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
    let (languages, textures) = resources(&save)?;
    let scanned = scan::scan(&save, &textures, true, observer)?;
    Ok(MapScan {
        info: MapInfo {
            name: save.name.clone(),
            release: save.release.clone(),
            regions: scanned.regions,
            chunks: scanned.chunks,
            sources: scanned.plan.counts.clone(),
            fingerprint: scanned.fingerprint(&languages),
            unreadable: scanned.unreadable,
            left: scanned.plan.left,
        },
        rows: scanned
            .plan
            .lanes
            .into_iter()
            .map(|lane| (lane.path, lane.rows))
            .collect(),
        languages,
        scenes: scanned.scenes,
        documents: scanned.documents,
    })
}

type Resources = (Vec<(String, Vec<u8>)>, Vec<regex::Regex>);

/// The language files of the world's own resource pack, and the names it
/// draws in a way of their own.
fn resources(save: &Save) -> Result<Resources, ScanError> {
    let Some(index) = scan::resources(save) else {
        return Ok(Default::default());
    };
    let path = &save.files[index].path;
    let bytes = save
        .reader()
        .read(index)
        .map_err(|error| ScanError(format!("world-changed: {path}: {error}")))?;
    // The game goes on without a pack it can't open, and so does the map.
    let Ok(mut pack) = scan::open_pack(bytes) else {
        return Ok(Default::default());
    };
    let languages = scan::languages(path, &pack)
        .into_iter()
        .filter_map(|(index, path)| Some((path, scan::read_member(&mut pack, index).ok()?)))
        .collect();
    Ok((languages, scan::textured_names(&mut pack)))
}

/// Write the map at `source` with `files`' translations to `destination`: a
/// zip when its name ends in `.zip`, a world folder otherwise. It must not
/// exist yet, and the source is read again, so rows whose text changed since
/// have to be left out by the caller.
#[cfg(feature = "native")]
pub fn translate(
    source: &Path,
    files: &[FileOutput],
    destination: &Path,
    source_locale: &str,
    target_locale: &str,
) -> Result<Copied, String> {
    let save = Save::open(source)?;
    let destination = copy::disk::place(&save, destination)?;
    let (_, textures) = resources(&save).map_err(|error| error.0)?;
    let scanned =
        scan::scan(&save, &textures, false, &Inventory).map_err(|error| error.to_string())?;
    copy::disk::write(
        &save,
        &scanned,
        files,
        destination,
        (source_locale, target_locale),
    )
}
