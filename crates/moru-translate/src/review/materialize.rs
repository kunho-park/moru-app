use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;

use indexmap::IndexMap;
use moru_core::archive;
use moru_core::batching::Entries;
use moru_core::cause::cause;
use moru_core::handlers::{Handler, handler_for};
use moru_core::lock::Origin;
use moru_core::output::{self, FileOutput, GenerationResult, OutputConfig, Route};

use crate::job::JobState;
use crate::lane::{EntryResult, EntryStatus, LaneFile};
use crate::previous::Previous;

use super::storage::{BaseRow, BaseText, Current, Snapshot, Standing, State};
use super::{ReviewError, Withheld, WithheldFile, WithheldRow};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Export,
    Publish,
}

const SOURCE_CHANGED: &str = "the source text changed after the translation";
const TORN: &str = "another line of its text has no translation that can be used";

pub(super) fn outputs(
    snapshot: Snapshot,
    scanned: &[LaneFile],
    purpose: Purpose,
    previous: Option<&Previous>,
) -> Result<(Vec<FileOutput>, Withheld), ReviewError> {
    let Snapshot {
        record,
        files,
        journal,
    } = snapshot;
    let publishing = purpose == Purpose::Publish;
    if publishing && record.state != JobState::Completed {
        return Err(ReviewError::NotPublishable(
            "only a completed job can be published",
        ));
    }
    let state = journal.replay()?;
    let by_path: HashMap<_, _> = scanned
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    if by_path.len() != scanned.len() {
        return Err(ReviewError::InvalidSelection(
            "the export scan contains duplicate file paths",
        ));
    }
    if publishing
        && scanned.iter().any(|file| {
            !file.source.is_empty()
                && files
                    .get(&file.path)
                    .is_none_or(|rows| rows.len() != file.source.len())
        })
    {
        return Err(ReviewError::NotPublishable(
            "source files or keys changed; translate the updated pack before publishing",
        ));
    }

    let mut entries = Vec::new();
    // Whose text a changed row has now, by file and key.
    let mut makers: HashMap<String, HashMap<String, (Origin, Option<String>)>> = HashMap::new();
    let mut withheld = Withheld::default();
    for (file, rows) in files {
        let current_source = by_path.get(file.as_str()).map(|file| &file.source);
        // A map's lists are no files of it: one that is gone had its text changed.
        let missing = (current_source.is_none() && !record.options.map)
            .then(|| unreadable(Path::new(&record.modpack), &file))
            .flatten();
        let mut left_behind = 0;
        let torn = torn(&file, &rows, &state, current_source);
        for (key, base) in rows {
            let Current {
                status,
                translated,
                errors,
                edit,
                ..
            } = state.current(&file, &key, &base);
            let unfinished = matches!(status, EntryStatus::Failed | EntryStatus::Pending);
            let empty = translated.as_deref().is_none_or(str::is_empty);
            // A file that can't be read any more takes its rows with it.
            if missing.is_some() {
                left_behind += usize::from(!unfinished && !empty);
                continue;
            }
            // A publication checks every saved row against the approved
            // source inventory, delivered or not; an export checks only what
            // it writes. A newly unsupported or replaced file is not an exclusion.
            let changed = current_source.and_then(|source| source.get(&key)) != Some(&base.source);
            if changed && publishing {
                return Err(ReviewError::Conflict {
                    id: base.id(&file, &key),
                    reason: "the pack's source changed since translation; translate the current pack before exporting",
                });
            }
            if unfinished || empty {
                let status = match status {
                    EntryStatus::Skipped => continue,
                    EntryStatus::Failed => EntryStatus::Failed,
                    _ => EntryStatus::Pending,
                };
                withheld.rows.push(WithheldRow {
                    id: base.id(&file, &key),
                    status,
                    reasons: errors.into_owned(),
                });
                continue;
            }
            if changed || torn.contains(&key) {
                let reason = if changed { SOURCE_CHANGED } else { TORN };
                withheld.rows.push(WithheldRow {
                    id: base.id(&file, &key),
                    status: EntryStatus::Failed,
                    reasons: vec![reason.to_owned()],
                });
                continue;
            }
            let text = translated.map(Cow::into_owned);
            if let Some(Standing { by, .. }) = edit {
                let maker = match by {
                    Some(by) => (Origin::Model, Some(by.model.clone())),
                    None => (Origin::Review, None),
                };
                makers
                    .entry(file.clone())
                    .or_default()
                    .insert(key.clone(), maker);
            }
            entries.push(EntryResult {
                file: file.clone(),
                key,
                source_text: base.source,
                translated_text: text,
                status,
                errors: Vec::new(),
            });
        }
        if let Some(reason) = missing
            && left_behind > 0
        {
            withheld.files.push(WithheldFile {
                file,
                reason,
                rows: left_behind,
            });
        }
    }

    let mut result = crate::run::file_outputs(&entries, scanned, &record.model);
    // A row kept from an earlier version keeps who made it there.
    let kept: HashSet<(&str, &str)> = entries
        .iter()
        .filter(|entry| entry.status == EntryStatus::Previous)
        .map(|entry| (entry.file.as_str(), entry.key.as_str()))
        .collect();
    for file in &mut result {
        let mut makers = makers.remove(&file.source_path).unwrap_or_default();
        for (key, origin) in &mut file.origins {
            if let Some(maker) = makers.remove(key) {
                *origin = maker;
            } else if kept.contains(&(file.source_path.as_str(), key.as_str()))
                && let Some(row) = previous.and_then(|p| p.row(&file.source_path, key))
            {
                *origin = (row.origin, row.model.clone());
            }
        }
    }
    let mut config = OutputConfig::new(&record.modpack, "");
    config.source_locale = record.source;
    config.target_locale = record.target;
    let result = routed(&config, result, publishing, &mut withheld);
    if publishing && result.iter().all(|file| file.fresh.is_empty()) {
        return Err(ReviewError::NothingToDeliver(withheld));
    }
    Ok((result, withheld))
}

/// The lines of texts that can't be delivered whole: half a sentence in
/// another language is worse than none.
fn torn(
    file: &str,
    rows: &IndexMap<String, BaseRow>,
    state: &State<'_>,
    source: Option<&Entries>,
) -> HashSet<String> {
    let whole = |text: &BaseText| {
        text.lines.iter().all(|key| {
            let base = &rows[key];
            base.status == EntryStatus::Skipped
                || source.and_then(|source| source.get(key)) == Some(&base.source)
                    && state.current(file, key, base).delivered().is_some()
        })
    };
    rows.iter()
        .filter_map(|(key, base)| {
            let text = base.text.as_deref()?;
            (text.lines[0] == *key && !whole(text)).then_some(&text.lines)
        })
        .flatten()
        .cloned()
        .collect()
}

pub(super) fn generate(
    snapshot: Snapshot,
    config: &OutputConfig,
    scanned: &[LaneFile],
    previous: Option<&Previous>,
) -> Result<GenerationResult, ReviewError> {
    if Path::new(&snapshot.record.modpack) != Path::new(&config.modpack_root)
        || !snapshot
            .record
            .source
            .eq_ignore_ascii_case(&config.source_locale)
        || !snapshot
            .record
            .target
            .eq_ignore_ascii_case(&config.target_locale)
    {
        return Err(ReviewError::WrongJob);
    }
    let (files, _) = outputs(snapshot, scanned, Purpose::Export, previous)?;
    output::generate(config, &files).map_err(ReviewError::Output)
}

/// Why a job's file is not in the scan any more, when it can't be read. One
/// that reads, or that its archive no longer holds, was changed by an update.
fn unreadable(root: &Path, file: &str) -> Option<String> {
    let error = archive::read_path(root, file).err()?;
    let dropped = error.kind() == io::ErrorKind::NotFound && error.get_ref().is_some();
    (!dropped).then(|| cause(&error))
}

/// The files with a place in the output, one file for each place. Mods can
/// ship the same path: their lang files merge, each key from one of them, and
/// only one page or quest book can be there. The file someone reviewed wins.
fn routed(
    config: &OutputConfig,
    files: Vec<FileOutput>,
    publishing: bool,
    withheld: &mut Withheld,
) -> Vec<FileOutput> {
    let mut places: IndexMap<String, Vec<FileOutput>> = IndexMap::new();
    for file in files {
        let place = output::file_id(config, &file.source_path, &file.namespace);
        let reason = match &place {
            None => Some("no resource pack or override can carry this file"),
            // Creator-chosen paths become archive members on other systems.
            Some(place) if publishing && !portable(&file.source_path, place) => {
                Some("the file's path is not allowed on every system")
            }
            Some(_) => None,
        };
        let Some(place) = place.filter(|_| reason.is_none()) else {
            leave_out(withheld, file, reason.unwrap_or_default());
            continue;
        };
        #[cfg(windows)]
        let place = place.to_lowercase();
        places.entry(place).or_default().push(file);
    }
    let mut routed = Vec::with_capacity(places.len());
    for mut group in places.into_values() {
        if group.len() == 1 {
            routed.append(&mut group);
            continue;
        }
        // Stable: without a reviewed file the first one keeps its place.
        group.sort_by_key(|file| !reviewed(file));
        let mut group = group.into_iter();
        let first = group.next().expect("a place has a file");
        let merges = output::route_for(&first.source_path) == Route::ResourcePack
            && matches!(
                handler_for(&first.source_path),
                None | Some(Handler::Language)
            );
        let mut taken: HashSet<String> = first.full.keys().cloned().collect();
        routed.push(first);
        for mut file in group {
            if !merges {
                leave_out(withheld, file, "another file of the same path is delivered");
                continue;
            }
            for rows in [&mut file.full, &mut file.fresh, &mut file.source] {
                rows.retain(|key, _| !taken.contains(key));
            }
            file.origins.retain(|key, _| !taken.contains(key));
            taken.extend(file.full.keys().cloned());
            routed.push(file);
        }
    }
    routed
}

fn portable(source_path: &str, place: &str) -> bool {
    let safe = moru_core::golden::validate_relative_path;
    safe(source_path).is_ok() && safe(place).is_ok()
}

fn reviewed(file: &FileOutput) -> bool {
    file.origins
        .values()
        .any(|(origin, _)| *origin == Origin::Review)
}

/// Only a file with something new in it is missed.
fn leave_out(withheld: &mut Withheld, file: FileOutput, reason: &str) {
    if !file.fresh.is_empty() {
        withheld.files.push(WithheldFile {
            file: file.source_path,
            reason: reason.to_owned(),
            rows: file.fresh.len(),
        });
    }
}
