//! Fonts for the lettering in pictures: for every look one that has the
//! letters of the language it is translated into. They are fetched when a
//! picture first needs them and kept for the next one.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use moru_picture::{Face, Fonts};
use moru_recipe::{Catalogue, Font, Look, Wanted};
use reqwest::Client;
use tokio::sync::Mutex;

use super::fetch::{Fetcher, Hash, Remote, read_bounded, remember};

/// The longest somebody waits for fonts. What came until then is kept, so the
/// next time goes on from there.
const PATIENCE: Duration = Duration::from_secs(2 * 60);

/// Held while fonts are fetched: jobs that start together mostly need the
/// same ones.
static FETCHING: Mutex<()> = Mutex::const_new(());

/// What lettering in one language is set in.
pub(super) struct Lettering {
    pub(super) catalogue: &'static Catalogue,
    /// The files of its fonts, by their hashes.
    files: HashMap<&'static str, Arc<Vec<u8>>>,
    /// The fonts that could not be had, and why.
    missing: Vec<(&'static Font, String)>,
}

impl Lettering {
    /// The fonts for lettering of these looks in the language of the
    /// Minecraft locale `target`; `None` when it has to stop.
    ///
    /// Blocking: what isn't in moru's folder `data` yet is fetched, unless
    /// `offline`. Async front ends run this on a worker.
    pub(super) fn prepare(
        data: &Path,
        target: &str,
        looks: impl IntoIterator<Item = Look>,
        offline: bool,
        stop: &dyn Fn() -> bool,
    ) -> Option<Self> {
        let catalogue = Catalogue::of(target);
        let wanted = Wanted::all(catalogue, looks);
        let read = files(&wanted, &data.join("fonts"), offline, stop)?;
        let (mut files, mut missing) = (HashMap::new(), Vec::new());
        for (Wanted { font, .. }, file) in wanted.into_iter().zip(read) {
            match file {
                Ok(bytes) => _ = files.insert(font.sha256, Arc::new(bytes)),
                Err(why) => missing.push((font, why)),
            }
        }
        Some(Self {
            catalogue,
            files,
            missing,
        })
    }

    /// Those of the fonts `wanted` that are here. With `system` the computer's
    /// own are behind them, for letters none of these has.
    pub(super) fn fonts(&self, wanted: &[Wanted], system: bool) -> Fonts {
        let mut fonts = Fonts::new(system);
        for one in wanted {
            if let Some(file) = self.files.get(one.font.sha256) {
                one.add_to(&mut fonts, file);
            }
        }
        fonts
    }

    /// Which font lettering of this look has to do without, and why. In
    /// another one it would no longer look like itself, so it is better left
    /// as it is until the font is here. One size of squares does for the next,
    /// and the sans only adds a few letters.
    pub(super) fn lacks(&self, look: Look) -> Option<String> {
        let missing = |font: &Font| {
            let mut missing = self.missing.iter();
            missing.find(|(other, _)| other.sha256 == font.sha256)
        };
        let (own, _) = self.catalogue.smooth(look.face, look.weight);
        let faces = self.catalogue.fonts(look).map(|(_, face, _)| face);
        let mut faces = faces.filter(|face| *face == own || *face != Face::Sans);
        let (font, why) = faces.find_map(|face| {
            let fonts = self.catalogue.fonts(look);
            let mut fonts = fonts.filter(|(_, other, _)| *other == face);
            let (font, ..) = fonts.next()?;
            let first = missing(font)?;
            fonts
                .all(|(font, ..)| missing(font).is_some())
                .then_some(first)
        })?;
        Some(format!(
            "the font {} could not be fetched: {why}",
            font.name
        ))
    }

    /// Whether all of them could be had.
    pub(super) fn is_whole(&self) -> bool {
        self.missing.is_empty()
    }
}

/// The files of these fonts, which stay in `dir`, or why one can't be had.
/// `None` when it has to stop.
fn files(
    wanted: &[Wanted],
    dir: &Path,
    offline: bool,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<Result<Vec<u8>, String>>> {
    let not_here = if offline {
        "offline mode (--offline)"
    } else {
        "it took longer than two minutes"
    };
    let mut files: Vec<_> = wanted
        .iter()
        .map(|Wanted { font, .. }| kept(font, dir).ok_or_else(|| not_here.to_owned()))
        .collect();
    if offline || files.iter().all(Result::is_ok) {
        return Some(files);
    }
    let missing = wanted
        .iter()
        .zip(&mut files)
        .filter(|(_, file)| file.is_err());
    match Fetcher::new(PATIENCE, stop) {
        Ok(fetcher) => fetcher.run(async |client| {
            let fetched = async {
                let _turn = FETCHING.lock().await;
                join_all(missing.map(async |(Wanted { font, .. }, file)| {
                    *file = fetch(font, dir, client, stop).await;
                }))
                .await;
            };
            // Whatever is late has its reason already.
            let _ = tokio::time::timeout(PATIENCE, fetched).await;
        })?,
        Err(why) => missing.for_each(|(_, file)| *file = Err(why.clone())),
    }
    Some(files)
}

/// The file of `font` from an earlier time, unless it was damaged since.
fn kept(font: &Font, dir: &Path) -> Option<Vec<u8>> {
    read_bounded(&dir.join(font.sha256), font.size)
        .ok()
        .filter(|bytes| Hash::Sha256(font.sha256).is_of(bytes))
}

fn remote(font: &Font) -> Remote<'_> {
    Remote {
        addresses: font.addresses().into(),
        limit: font.size,
        size: Some(font.size as u64),
        hash: Some(Hash::Sha256(font.sha256)),
    }
}

async fn fetch(
    font: &Font,
    dir: &Path,
    client: &Client,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<u8>, String> {
    // Another job may have fetched it while this one waited.
    if let Some(bytes) = kept(font, dir) {
        return Ok(bytes);
    }
    let bytes = remote(font).get(client).await?;
    remember(&dir.join(font.sha256), &bytes, stop);
    Ok(bytes)
}
