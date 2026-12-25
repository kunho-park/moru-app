//! The pictures of a job's map as its review shows them: as they hang in the
//! map, and with the words the review has now.

use std::fs;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use moru_core::output::FileOutput;
use moru_core::world::pictures::MapPixels;
use moru_runtime::pictures::Gallery;
use moru_translate::pictures::Readings;
use moru_translate::review::Review;
use serde::Serialize;

use crate::{Workbench, blocking, detail, lock};

/// How long pictures go without a font that could not be fetched before it
/// is asked for again: some networks take a while to say no.
const AGAIN: Duration = Duration::from_secs(60);

/// The pictures that were looked at last: fonts and a map are slow to open
/// for every row that changes.
pub(crate) type Kept = std::sync::Mutex<Option<Open>>;

pub(crate) struct Open {
    job: String,
    /// When the job read them.
    read: Option<SystemTime>,
    gallery: Gallery,
    at: Instant,
}

impl Open {
    fn is_current(&self, job: &str, read: Option<SystemTime>) -> bool {
        let settled = self.gallery.has_fonts() || self.at.elapsed() < AGAIN;
        self.job == job && self.read == read && settled
    }
}

/// One picture of a job's map.
#[derive(Debug, Serialize)]
pub struct MapPicture {
    pub width: u32,
    pub height: u32,
    /// What a model saw in it, in English.
    pub about: String,
    /// As PNG, for the window to show.
    pub before: String,
    /// `None` when none of its rows has a translation.
    pub after: Option<String>,
    /// Keys of the rows whose words are not drawn, and why.
    pub left: Vec<(String, String)>,
}

impl Workbench {
    /// The picture whose rows begin with `picture`, in the map of the job.
    pub async fn map_picture(&self, id: String, picture: String) -> Result<MapPicture, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease_to_look(&id)?;
            let job = this.open_job(&id)?;
            let read = fs::metadata(job.dir.join("pictures.json"));
            let read = read.and_then(|file| file.modified()).ok();
            let readings = Readings::load(&job).map_err(detail)?;
            let about = readings
                .read
                .get(&picture)
                .ok_or("picture-gone: This job read no such picture.")?;
            let about = about.reading.about.clone();
            let files = readings.files(&job.record.source, &job.record.target);
            let (rows, _) = Review::new(&job).file_outputs(&files).map_err(detail)?;
            let text = |key: &str| {
                let mut files = rows.iter().map(|file: &FileOutput| file.fresh.get(key));
                files.find_map(|text| text.map(String::as_str))
            };
            let mut kept = lock(&this.0.gallery);
            if !kept.as_ref().is_some_and(|open| open.is_current(&id, read)) {
                this.check_job_source(&job)?;
                *kept = Some(Open {
                    gallery: Gallery::open(&job, readings, this.fonts())?,
                    job: id,
                    read,
                    at: Instant::now(),
                });
            }
            let Open { gallery, .. } = kept.as_mut().expect("opened just now");
            let before = gallery
                .before(&picture)
                .ok_or("picture-gone: The map has no such picture any more.")?;
            let (width, height, before) = (before.width, before.height, url(before)?);
            let drawn = gallery.draw(&picture, text);
            Ok(MapPicture {
                width,
                height,
                about,
                before,
                left: drawn
                    .iter()
                    .flat_map(|drawn| &drawn.left)
                    .map(|row| (row.key.clone(), row.reasons.join("; ")))
                    .collect(),
                after: drawn.map(|drawn| url(&drawn.pixels)).transpose()?,
            })
        })
        .await
    }
}

fn url(pixels: &MapPixels) -> Result<String, String> {
    let png = pixels.png()?;
    Ok(format!("data:image/png;base64,{}", BASE64.encode(png)))
}
