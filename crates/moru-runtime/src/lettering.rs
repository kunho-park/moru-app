//! Fonts for the lettering in pictures: for every look one that has the
//! letters of the language it is translated into. They are fetched when a
//! picture first needs them and kept for the next one.

mod catalogue;
#[cfg(test)]
mod tests;

use std::iter::repeat_n;
use std::path::Path;
use std::time::Duration;

use futures_util::future::join_all;
use moru_picture::{Face, Fonts, Weight};
use reqwest::Client;
use tokio::sync::Mutex;

use super::fetch::{Fetcher, Hash, Remote, read_bounded, remember};
use catalogue::{Catalogue, Font};

/// The longest somebody waits for fonts. What came until then is kept, so the
/// next time goes on from there.
const PATIENCE: Duration = Duration::from_secs(2 * 60);

/// Held while fonts are fetched: jobs that start together mostly need the
/// same ones.
static FETCHING: Mutex<()> = Mutex::const_new(());

/// What decides the font of a piece of lettering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Look {
    pub(super) face: Face,
    pub(super) weight: Weight,
    /// Whether single pixels show in its picture, where small letters of any
    /// face are set in squares.
    pub(super) coarse: bool,
}

/// What lettering in one language is set in.
pub(super) struct Lettering {
    pub(super) fonts: Fonts,
    catalogue: &'static Catalogue,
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
        let wanted = wanted(catalogue, looks);
        let files = files(&wanted, &data.join("fonts"), offline, stop)?;
        // The computer's own fonts are for letters none of these has.
        let mut fonts = Fonts::new(true);
        let mut missing = Vec::new();
        for (Wanted { font, uses }, file) in wanted.into_iter().zip(files) {
            match file {
                Ok(bytes) => {
                    let copies = repeat_n(bytes, uses.len());
                    for ((face, pixel), bytes) in uses.into_iter().zip(copies) {
                        fonts
                            .add(bytes, face, pixel)
                            .expect("what has the hash of a font is that font");
                    }
                }
                Err(why) => missing.push((font, why)),
            }
        }
        Some(Self {
            fonts,
            catalogue,
            missing,
        })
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
        let (font, why) = [own, Face::Pixel].into_iter().find_map(|face| {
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

/// A font and what it is for: a face each, and the size to set it in when its
/// squares are to be pixels.
struct Wanted {
    font: &'static Font,
    uses: Vec<(Face, Option<f32>)>,
}

fn wanted(catalogue: &'static Catalogue, looks: impl IntoIterator<Item = Look>) -> Vec<Wanted> {
    let mut wanted: Vec<Wanted> = Vec::new();
    for (font, face, pixel) in looks.into_iter().flat_map(|look| catalogue.fonts(look)) {
        let known = wanted
            .iter_mut()
            .find(|other| other.font.sha256 == font.sha256);
        match known {
            Some(Wanted { uses, .. }) if uses.contains(&(face, pixel)) => {}
            Some(Wanted { uses, .. }) => uses.push((face, pixel)),
            None => wanted.push(Wanted {
                font,
                uses: vec![(face, pixel)],
            }),
        }
    }
    wanted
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
        .map(|Wanted { font, .. }| font.kept(dir).ok_or_else(|| not_here.to_owned()))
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
                    *file = font.fetch(dir, client, stop).await;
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

impl Font {
    /// The file from an earlier time, unless it was damaged since.
    fn kept(&self, dir: &Path) -> Option<Vec<u8>> {
        read_bounded(&dir.join(self.sha256), self.size)
            .ok()
            .filter(|bytes| Hash::Sha256(self.sha256).is_of(bytes))
    }

    fn remote(&self) -> Remote<'_> {
        Remote {
            addresses: self.addresses().into(),
            limit: self.size,
            size: Some(self.size as u64),
            hash: Some(Hash::Sha256(self.sha256)),
        }
    }

    async fn fetch(
        &self,
        dir: &Path,
        client: &Client,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        // Another job may have fetched it while this one waited.
        if let Some(bytes) = self.kept(dir) {
            return Ok(bytes);
        }
        let bytes = self.remote().get(client).await?;
        remember(&dir.join(self.sha256), &bytes, stop);
        Ok(bytes)
    }
}
