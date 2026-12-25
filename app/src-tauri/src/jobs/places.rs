//! Where a job's rows are, for a person: the mod a file is of by the name it
//! gives itself, and for a map the scene its rows belong to. A run's scan
//! knows, and keeps it with the job.

use std::collections::BTreeMap;

use moru_core::scene::Scene;
use moru_translate::pictures::Readings;
use moru_translate::scope::{TextKind, root};
use serde::Deserialize;

use super::*;
use crate::{read_json, write_json};

const FILE: &str = "places.json";

#[derive(Default, Serialize, Deserialize)]
struct Places {
    /// Mods by where their files' paths begin.
    mods: BTreeMap<String, String>,
    scenes: Vec<Scene>,
}

#[derive(Serialize)]
pub struct FilePlace {
    /// None for the pack's own files, and for a mod that has no name.
    name: Option<String>,
    kind: TextKind,
}

#[derive(Serialize)]
pub struct ReviewPlaces {
    /// In the order they were asked for.
    files: Vec<FilePlace>,
    /// A map's, in its order, and one for each picture with words.
    scenes: Vec<Scene>,
}

/// What a scene says beside its rows is for a model.
fn silent(scene: Scene) -> Scene {
    Scene {
        about: String::new(),
        notes: Vec::new(),
        ..scene
    }
}

impl Places {
    fn of(scan: &Scan) -> Self {
        let named = scan.units.iter().filter_map(|unit| {
            let name = unit.name.as_ref()?;
            Some((unit.root.clone(), name.clone()))
        });
        let scenes = scan.scenes.iter().cloned().map(silent);
        Self {
            mods: named.collect(),
            scenes: scenes.collect(),
        }
    }
}

/// Keep where the rows of `scan` are with the job in `dir`.
pub(crate) fn keep(dir: &Path, scan: &Scan) {
    if let Err(error) = write_json(&dir.join(FILE), &Places::of(scan)) {
        moru_core::warn!("where the job's rows are was not kept: {error}");
    }
}

impl Workbench {
    /// Where the job's rows in `files` are. A job from before it was kept is
    /// looked up in its pack, while that is there.
    pub async fn review_places(
        &self,
        id: String,
        files: Vec<String>,
    ) -> Result<ReviewPlaces, String> {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            let kept = read_json(&job.dir.join(FILE)).ok().flatten();
            let places: Places = match kept {
                Some(places) => places,
                None => this
                    .scan_job(&job, None)
                    .map(|scan| {
                        keep(&job.dir, &scan);
                        Places::of(&scan)
                    })
                    .unwrap_or_default(),
            };
            let place = |path: &String| FilePlace {
                name: places.mods.get(root(path)).cloned(),
                kind: TextKind::of(path),
            };
            let readings = Readings::load(&job).unwrap_or_default();
            let pictures = readings.scenes(&job.record.target).into_iter().map(silent);
            Ok(ReviewPlaces {
                files: files.iter().map(place).collect(),
                scenes: places.scenes.into_iter().chain(pictures).collect(),
            })
        })
        .await
    }
}
