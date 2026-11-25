use std::collections::HashMap;
use std::path::Path;

use moru_core::lock::Origin;
use moru_core::output::{self, FileOutput, GenerationResult, OutputConfig};

use crate::job::{JobState, source_digest};
use crate::lane::{EntryResult, EntryStatus, LaneFile};

use super::storage::{Current, Snapshot};
use super::{ReviewError, RowId};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Export,
    Publish,
}

pub(super) fn outputs(
    snapshot: Snapshot,
    scanned: &[LaneFile],
    purpose: Purpose,
) -> Result<Vec<FileOutput>, ReviewError> {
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
    state.check_bases(&files)?;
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
    for (file, rows) in files {
        let current_source = by_path.get(file.as_str()).map(|file| &file.source);
        for (key, base) in rows {
            let Current {
                status,
                translated,
                reviewed,
                ..
            } = state.current(&file, &key, &base);
            if matches!(status, EntryStatus::Failed | EntryStatus::Pending) {
                if publishing {
                    return Err(ReviewError::NotPublishable(
                        "resolve failed or pending rows before publishing",
                    ));
                }
                continue;
            }
            if translated.is_none_or(str::is_empty) {
                if publishing && status != EntryStatus::Skipped {
                    return Err(ReviewError::NotPublishable(
                        "the job has a missing translation",
                    ));
                }
                continue;
            }
            if current_source.and_then(|source| source.get(&key)) != Some(&base.source) {
                return Err(ReviewError::Conflict {
                    id: base.id(&file, &key),
                    reason: "the pack's source changed since translation; translate the current pack before exporting",
                });
            }
            let translated_text = if reviewed {
                translated.map(str::to_owned)
            } else {
                base.translated
            };
            entries.push(EntryResult {
                file: file.clone(),
                key,
                source_text: base.source,
                translated_text,
                status,
                errors: Vec::new(),
            });
        }
    }

    let mut result = crate::run::file_outputs(&entries, scanned, &record.model);
    for file in &mut result {
        for (key, origin) in &mut file.origins {
            if state.reviewed(&file.source_path, key) {
                *origin = (Origin::Review, None);
            }
        }
    }
    if publishing {
        let mut config = OutputConfig::new(&record.modpack, "");
        config.source_locale = record.source;
        config.target_locale = record.target;
        if !check_routes(&config, &result)? {
            return Err(ReviewError::NotPublishable(
                "no translated rows can be delivered",
            ));
        }
    }
    Ok(result)
}

pub(super) fn generate(
    snapshot: Snapshot,
    config: &OutputConfig,
    scanned: &[LaneFile],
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
    let files = outputs(snapshot, scanned, Purpose::Export)?;
    check_routes(config, &files)?;
    output::generate(config, &files).map_err(ReviewError::Output)
}

fn route_conflict(file: &FileOutput, key: &str, reason: &'static str) -> ReviewError {
    ReviewError::Conflict {
        id: RowId {
            file: file.source_path.clone(),
            key: key.to_owned(),
            source_digest: source_digest(&file.source[key]),
        },
        reason,
    }
}

fn check_routes(config: &OutputConfig, files: &[FileOutput]) -> Result<bool, ReviewError> {
    let mut destinations = HashMap::new();
    for file in files.iter().filter(|file| !file.fresh.is_empty()) {
        let reviewed = file.origins.iter().find_map(|(key, (origin, _))| {
            (*origin == Origin::Review).then_some((file, key.as_str()))
        });
        let Some(destination) = output::file_id(config, &file.source_path, &file.namespace) else {
            if let Some((file, key)) = reviewed {
                return Err(route_conflict(
                    file,
                    key,
                    "the review row has no export route",
                ));
            }
            continue;
        };
        #[cfg(windows)]
        let destination = destination.to_lowercase();
        // The core writer keeps only one source hash per destination in the
        // lock. Never report a review origin a colliding file can overwrite.
        if let Some(previous) = destinations.insert(destination, reviewed)
            && let Some((file, key)) = previous.or(reviewed)
        {
            return Err(route_conflict(
                file,
                key,
                "multiple source files share the reviewed export path",
            ));
        }
    }
    Ok(!destinations.is_empty())
}
