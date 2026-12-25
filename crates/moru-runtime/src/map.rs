//! A map's delivery: a translated copy of the whole save, never a pack, and
//! the translation alone for whoever has the map themselves.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use moru_core::output::{FileOutput, RefusedRow};
use moru_core::scanner::Scanner;
use moru_core::world::patch::{self, Applied, Patch};
use moru_core::world::{self, Copied, Left, MapInfo};
use moru_translate::review::{Review, ReviewFilter, ReviewRow, Withheld};
use moru_translate::{JobDir, LaneFile, lane_files, scope};
use moru_web_client::{
    CancellationToken, MapMetadata, MapReceipt, MapUpload, PublicModel, WebClient,
};
use serde::Serialize;

use crate::deliver::{Names, PackName, PublishError, listed_cost, still_approved};

/// A translated copy of a job's map.
#[derive(Debug, Serialize)]
pub struct MapExport {
    pub path: PathBuf,
    /// Files that differ from the map's.
    pub changed: usize,
    /// Texts that differ, each counted once.
    pub translated: usize,
    /// Rows the copy goes without, to fix in review.
    pub withheld: Withheld,
    /// Texts the map keeps whatever is translated.
    pub left: Vec<Left>,
    /// Files of the map's zip whose names lead out of it; the copy has none.
    pub dropped: Vec<String>,
}

/// A job's translation of a map, to share without the map.
#[derive(Debug, Serialize)]
pub struct MapPatch {
    pub path: PathBuf,
    /// [`MapInfo::fingerprint`] of the map it is for.
    pub fingerprint: String,
    /// Translated rows in it.
    pub rows: usize,
    pub bytes: u64,
    /// Rows it goes without, to fix in review.
    pub withheld: Withheld,
}

/// A copy of a map with someone's translation.
#[derive(Debug, Serialize)]
pub struct MapPatched {
    pub path: PathBuf,
    /// Files that differ from the map's.
    pub changed: usize,
    /// Texts that differ, each counted once.
    pub translated: usize,
    /// Rows of the patch the map has no place for.
    pub unmatched: usize,
    /// Rows of the map the patch says nothing about.
    pub missing: usize,
    /// Map items that got a new picture.
    pub pictures: usize,
    /// Pictures of the patch the map has no place for.
    pub pictures_unmatched: usize,
    /// Rows whose translation the map can't take.
    pub refused: Vec<RefusedRow>,
    /// Texts the map keeps whatever is translated.
    pub left: Vec<Left>,
    /// Files of the map's zip whose names lead out of it; the copy has none.
    pub dropped: Vec<String>,
}

/// Where the copy of a map translated to `target` goes in `folder`: named
/// like a pack's export, `<map> 한글패치` into Korean, and numbered while that
/// is taken.
pub fn map_copy_path(target: &str, map: &PackName, folder: &Path, zip: bool) -> PathBuf {
    let names = Names::new(target, map);
    let extension = if zip { ".zip" } else { "" };
    (1..)
        .map(|n| folder.join(names.folder(n) + extension))
        .find(|path| path.symlink_metadata().is_err())
        .expect("a free name")
}

/// `destination`, or a place for the copy in it when it is a folder that is
/// no world.
fn placed(destination: &Path, target: &str, map: &PackName, zip: bool) -> PathBuf {
    if destination.is_dir() && !destination.join("level.dat").exists() {
        map_copy_path(target, map, destination, zip)
    } else {
        destination.to_owned()
    }
}

/// Write the job's map with its reviewed translation to `destination`, a zip
/// when its name ends in `.zip` and a world folder otherwise. Nothing may be
/// there yet, except a folder that is no world: that gets the copy in it. The
/// map itself is only read.
pub fn export_map(
    job: &JobDir,
    destination: &Path,
    wrote: &(dyn Fn(&str) + Sync),
) -> Result<MapExport, String> {
    let record = &job.record;
    let source = Path::new(&record.modpack);
    let name = PackName::folder(job);
    let destination = placed(destination, &record.target, &name, source.is_file());
    let (files, mut withheld) = {
        let read = Translated::read(job)?;
        (read.files, read.withheld)
    };
    let Copied {
        path,
        changed,
        translated,
        refused,
        left,
        dropped,
    } = world::translate(
        source,
        &files,
        &[],
        &destination,
        &record.source,
        &record.target,
        wrote,
    )?;
    withheld.extend(&files, refused, Vec::new());
    Ok(MapExport {
        path,
        changed,
        translated,
        withheld,
        left,
        dropped,
    })
}

/// What moru.gg made of a map's translation.
#[derive(Debug)]
pub struct MapPublication {
    pub receipt: MapReceipt,
    /// What the patch goes without.
    pub withheld: Withheld,
    /// The review revision it has.
    pub review_revision: u64,
}

/// Share the job's translation of its map as `map`: the patch goes up and
/// never the map or a text of it.
pub async fn publish_map(
    job: &JobDir,
    map: PackName,
    web: &WebClient,
    cancel: &CancellationToken,
) -> Result<MapPublication, PublishError> {
    let root = job
        .dir
        .parent()
        .ok_or_else(|| "invalid job directory".to_owned())?
        .to_owned();
    let approved = job.record.clone();
    let staging = tokio::task::spawn_blocking(move || {
        let job = still_approved(&root, &approved)?;
        // Read first: a change made meanwhile makes the receipt look older,
        // never newer than what went up.
        let revision = Review::new(&job).revision().map_err(|e| e.to_string())?;
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        let path = folder.path().join("map.moru-map");
        let patch = write_patch(&job, Some(&map.name), &path)?;
        let record = &job.record;
        let metadata = MapMetadata {
            map_name: map.name,
            version: map.version,
            minecraft_version: record.options.minecraft_version.clone(),
            source_lang: record.source.clone(),
            target_lang: record.target.clone(),
            fingerprint: patch.fingerprint,
            rows: patch.rows,
            model: PublicModel::new(&record.model).ok(),
            cost_usd: listed_cost(&job)?,
        };
        let upload = MapUpload {
            metadata,
            patch: path,
        };
        Ok::<_, String>((upload, patch.withheld, revision, folder))
    });
    // The folder stays until the patch is up.
    let (upload, withheld, review_revision, _folder) =
        staging.await.map_err(|error| error.to_string())??;
    let receipt = web
        .upload_map(&upload, cancel)
        .await
        .map_err(PublishError::Upload)?;
    Ok(MapPublication {
        receipt,
        withheld,
        review_revision,
    })
}

/// Write the reviewed translation of the job's map to the new file
/// `destination`, usually a `.moru-map`: see [`moru_core::world::patch`].
pub fn map_patch(job: &JobDir, destination: &Path) -> Result<MapPatch, String> {
    write_patch(job, None, destination)
}

/// [`map_patch`] for a map called `name`, or else by its folder.
fn write_patch(job: &JobDir, name: Option<&str>, destination: &Path) -> Result<MapPatch, String> {
    let record = &job.record;
    let Translated {
        info,
        mut files,
        mut withheld,
    } = Translated::read(job)?;
    let refused = take_refused(&mut files);
    withheld.extend(&files, refused, Vec::new());
    // Whoever takes the patch reads it: a server or a file of this computer
    // that translated stays unnamed.
    let model = PublicModel::new(&record.model).ok();
    let patch = Patch::new(
        name.unwrap_or(&info.name),
        info.release.as_deref(),
        &info.fingerprint,
        (&record.source, &record.target),
        model.as_ref().map(PublicModel::as_str),
        &files,
    )?;
    let bytes = patch.write()?;
    let failed = |error| format!("world-destination: {}: {error}", destination.display());
    let folder = match destination.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let mut file = tempfile::Builder::new()
        .prefix(".moru-map-")
        .tempfile_in(folder)
        .map_err(failed)?;
    file.write_all(&bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(failed)?;
    file.persist_noclobber(destination)
        .map_err(|error| failed(error.error))?;
    Ok(MapPatch {
        path: destination.to_owned(),
        rows: patch.translated(),
        fingerprint: info.fingerprint,
        bytes: bytes.len() as u64,
        withheld,
    })
}

/// Take out the rows a copy of the map would keep the source of.
fn take_refused(files: &mut [FileOutput]) -> Vec<RefusedRow> {
    let mut refused = Vec::new();
    for file in files
        .iter_mut()
        .filter(|file| world::is_rows(&file.source_path))
    {
        let FileOutput {
            source_path: path,
            fresh,
            full,
            source,
            ..
        } = file;
        let mut reasons: HashMap<String, String> = fresh
            .iter()
            .filter_map(|(key, text)| {
                let why = world::refusal(path, key, source.get(key)?, text)?;
                Some((key.clone(), why.to_string()))
            })
            .collect();
        let rows = source
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()));
        let text = |key: &str| fresh.get(key).map(String::as_str);
        for (key, why) in world::conflicts(path, rows, text) {
            reasons.entry(key.to_owned()).or_insert(why.to_string());
        }
        for rows in [fresh, full] {
            rows.retain(|key, _| !reasons.contains_key(key));
        }
        refused.extend(reasons.into_iter().map(|(key, why)| RefusedRow {
            source_path: path.clone(),
            key,
            reasons: vec![why],
        }));
    }
    refused.sort_by(|a, b| (&a.source_path, &a.key).cmp(&(&b.source_path, &b.key)));
    refused
}

/// Write a copy of `map` with the translation in the file `patch` to
/// `destination`, as [`export_map`] does with a job's.
pub fn apply_map_patch(map: &Path, patch: &Path, destination: &Path) -> Result<MapPatched, String> {
    let failed = |error| format!("patch-invalid: {}: {error}", patch.display());
    let mut bytes = Vec::new();
    File::open(patch)
        .map_err(failed)?
        .take(patch::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    let patch = Patch::read(&bytes)?;
    let destination = placed(
        destination,
        &patch.target,
        &PackName::map(map),
        map.is_file(),
    );
    let Applied {
        copied,
        unmatched,
        missing,
        pictures,
        pictures_unmatched,
        ..
    } = patch::apply(map, &patch, &destination)?;
    Ok(MapPatched {
        path: copied.path,
        changed: copied.changed,
        translated: copied.translated,
        unmatched,
        missing,
        pictures,
        pictures_unmatched,
        refused: copied.refused,
        left: copied.left,
        dropped: copied.dropped,
    })
}

/// A job's map as it is now, with the job's translations for it.
struct Translated {
    info: MapInfo,
    files: Vec<FileOutput>,
    withheld: Withheld,
}

impl Translated {
    fn read(job: &JobDir) -> Result<Self, String> {
        let record = &job.record;
        let scan = Scanner::new(&record.source, &record.target, &[])
            .scan(Path::new(&record.modpack))
            .map_err(|error| error.to_string())?;
        let (lanes, unsupported) = lane_files(&scan, record.options.minecraft_version.as_deref());
        let mut parted = scope::part(
            &scan.mods,
            &record.target,
            &mut record.options.clone(),
            lanes,
            unsupported,
        );
        let info = scan.map.ok_or("This job does not translate a map.")?;
        let review = Review::new(job);
        let failed = |error: moru_translate::review::ReviewError| error.to_string();
        let rows = review.list(ReviewFilter::default()).map_err(failed)?;
        let renamed = Renamed::find(&rows, &mut parted.files);
        let (mut files, withheld) = review.file_outputs(&parted.files).map_err(failed)?;
        renamed.settle(&mut files);
        Ok(Translated {
            info,
            files,
            withheld,
        })
    }
}

/// A row by its file and key.
type Row = (String, String);

/// Rows the job doesn't know, but whose words it does. An earlier moru had one
/// row for words that are two now, or called their place something else; what
/// it was translated to is theirs.
#[derive(Default)]
struct Renamed {
    /// Each such row, and the job's one with its words.
    rows: Vec<(Row, Row)>,
    /// The job's rows the map has no place for under their old name.
    gone: HashSet<Row>,
}

impl Renamed {
    /// Compare the job's rows with the map's, which get the old names too:
    /// only a row that is in the map is delivered.
    fn find(job: &[ReviewRow], map: &mut [LaneFile]) -> Self {
        fn list(path: &str) -> Option<&str> {
            path.strip_prefix(world::ROWS_ROOT)?.split('/').next()
        }
        let known: HashSet<(&str, &str)> = job
            .iter()
            .map(|row| (row.id.file.as_str(), row.id.key.as_str()))
            .collect();
        let mut words: HashMap<(&str, &str), &ReviewRow> = HashMap::new();
        for row in job.iter().rev() {
            if let Some(list) = list(&row.id.file) {
                words.insert((list, &row.source_text), row);
            }
        }
        let mut found: Vec<(Row, &ReviewRow)> = Vec::new();
        for file in map.iter() {
            let Some(list) = list(&file.path) else {
                continue;
            };
            for (key, text) in &file.source {
                if !known.contains(&(file.path.as_str(), key.as_str()))
                    && let Some(own) = words.get(&(list, text.as_str()))
                {
                    found.push(((file.path.clone(), key.clone()), own));
                }
            }
        }
        let mut renamed = Self::default();
        for (row, own) in found {
            let id = (own.id.file.clone(), own.id.key.clone());
            let file = map.iter_mut().find(|file| file.path == id.0);
            if let Some(file) = file.filter(|file| !file.source.contains_key(&id.1)) {
                file.source.insert(id.1.clone(), own.source_text.clone());
                renamed.gone.insert(id.clone());
            }
            renamed.rows.push((row, id));
        }
        renamed
    }

    /// Give each row its translation and drop the old names.
    fn settle(self, files: &mut Vec<FileOutput>) {
        for ((path, key), (own_path, own_key)) in self.rows {
            let Some(own) = files.iter().find(|file| file.source_path == own_path) else {
                continue;
            };
            let (Some(text), Some(source)) = (own.fresh.get(&own_key), own.source.get(&own_key))
            else {
                continue;
            };
            let (text, source) = (text.clone(), source.clone());
            let origin = own.origins.get(&own_key).cloned();
            let at = files.iter().position(|file| file.source_path == path);
            let at = at.unwrap_or_else(|| {
                files.push(FileOutput {
                    source_path: path,
                    ..FileOutput::default()
                });
                files.len() - 1
            });
            let file = &mut files[at];
            file.fresh.insert(key.clone(), text.clone());
            file.full.insert(key.clone(), text);
            file.source.insert(key.clone(), source);
            if let Some(origin) = origin {
                file.origins.insert(key, origin);
            }
        }
        for (path, key) in self.gone {
            if let Some(file) = files.iter_mut().find(|file| file.source_path == path) {
                file.fresh.shift_remove(&key);
                file.full.shift_remove(&key);
                file.source.shift_remove(&key);
                file.origins.shift_remove(&key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use moru_translate::EntryStatus;
    use moru_translate::review::RowId;

    use super::*;

    const SIGNS: &str = "level.dat!/signs/overworld";
    const NAMES: &str = "level.dat!/names";

    fn row(file: &str, key: &str, source: &str, text: &str) -> ReviewRow {
        ReviewRow {
            id: RowId {
                file: file.into(),
                key: key.into(),
                source_digest: String::new(),
            },
            source_text: source.into(),
            translated_text: Some(text.into()),
            status: EntryStatus::Passed,
            errors: Vec::new(),
            revision: 0,
            reviewed: false,
            changed: false,
            corrected: None,
        }
    }

    fn lane(path: &str, rows: &[(&str, &str)]) -> LaneFile {
        LaneFile {
            path: path.into(),
            handler: "world".into(),
            namespace: String::new(),
            source: rows
                .iter()
                .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
                .collect(),
            existing: Default::default(),
        }
    }

    /// A job from before some rows were told apart, or named for the lines
    /// their sign has, still translates every place it did.
    #[test]
    fn rows_an_earlier_moru_named_otherwise_keep_their_translation() {
        let job = [
            row(SIGNS, "1_1_1.front", "Light", "조명"),
            row(SIGNS, "2_2_2.front", "Mind the\ngap", "발밑을\n조심하세요"),
            row(NAMES, "item.rose", "Rose", "장미"),
            row(SIGNS, "3_3_3.front", "Taken down", "떼어 낸 글"),
        ];
        let mut map = [
            lane(
                SIGNS,
                &[
                    ("1_1_1.front", "Light"),
                    ("9_9_9.front", "Light"),
                    ("2_2_2.2_lines_front", "Mind the\ngap"),
                    ("8_8_8.front", "Brand new"),
                ],
            ),
            lane(NAMES, &[("item.rose", "Rose"), ("entity.rose", "Rose")]),
        ];
        let renamed = Renamed::find(&job, &mut map);
        // As a review hands them out: rows of the job the map still has.
        let mut files: Vec<FileOutput> = map
            .iter()
            .map(|lane| {
                let mut file = FileOutput {
                    source_path: lane.path.clone(),
                    ..FileOutput::default()
                };
                for own in job.iter().filter(|own| own.id.file == lane.path) {
                    if lane.source.get(&own.id.key) == Some(&own.source_text) {
                        let text = own.translated_text.clone().unwrap();
                        file.fresh.insert(own.id.key.clone(), text.clone());
                        file.full.insert(own.id.key.clone(), text);
                        file.source
                            .insert(own.id.key.clone(), own.source_text.clone());
                    }
                }
                file
            })
            .collect();
        renamed.settle(&mut files);
        let rows: Vec<(&str, &str)> = files
            .iter()
            .flat_map(|file| &file.full)
            .map(|(key, text)| (key.as_str(), text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("1_1_1.front", "조명"),
                ("9_9_9.front", "조명"),
                ("2_2_2.2_lines_front", "발밑을\n조심하세요"),
                ("item.rose", "장미"),
                ("entity.rose", "장미"),
            ]
        );
    }
}
