use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

use moru_core::glossary::LangPair;
use moru_core::lock::{self, Modpack, Origin};
use moru_core::output::{self, OutputConfig};
use moru_core::scanner::Scanner;
use moru_translate::job::RESULT_FILE;
use moru_translate::review::Review;
use moru_translate::{JobDir, Stats, glossary_version, lane_files};
use moru_web_client::{
    CancellationToken, CostStats, FileStats, Operation, PackFiles, PackMetadata, PackReceipt,
    PackStats, PackUpload, PublicModel, RoleStats, RunStats, StatsRole, StatsV2, StringStats,
    WebClient, WebError,
};
use serde::Deserialize;
use tempfile::{Builder, TempDir};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Deserialize)]
struct Summary {
    artifact: Option<String>,
    stats: Stats,
}

/// Always render the reviewed rows from the selected job, never zip a modpack folder
/// or reuse artifacts left behind by an earlier/unsuccessful export.
fn prepare(
    job: &JobDir,
    destination: &Path,
    publish: Option<&mut PackMetadata>,
) -> Result<PackFiles, String> {
    let record = &job.record;
    let scan = Scanner::new(&record.source, &record.target, &[])
        .scan(Path::new(&record.modpack))
        .map_err(err)?;
    let (lanes, unsupported) = lane_files(&scan, record.options.minecraft_version.as_deref());
    if publish.is_some() && !unsupported.is_empty() {
        return Err(format!(
            "{} source files cannot be translated or installed; export the supported files for review",
            unsupported.len()
        ));
    }
    let review = Review::new(job);
    let trees = TempDir::new_in(destination).map_err(err)?;
    let mut config = OutputConfig::new(&record.modpack, &trees.path().to_string_lossy());
    config.source_locale.clone_from(&record.source);
    config.target_locale.clone_from(&record.target);
    config
        .minecraft_version
        .clone_from(&record.options.minecraft_version);
    config.pack_format = output::pack_format_for_minecraft_version(
        record.options.minecraft_version.as_deref(),
        config.pack_format,
    );
    let pair = LangPair::new(&record.source, &record.target);
    config.glossary = job
        .load_glossary(&pair)
        .map_err(err)?
        .map(|terms| glossary_version(&terms.rules));
    let model = PublicModel::new(&record.model).ok();
    config.model = model.as_ref().map(|m| m.as_str().to_owned());
    let mut rows = if publish.is_some() {
        review.publication_outputs(&lanes)
    } else {
        review.file_outputs(&lanes)
    }
    .map_err(err)?;
    if let Some(metadata) = publish.as_deref() {
        config.modpack = Some(Modpack {
            name: Some(metadata.modpack_name.clone()),
            version: metadata.modpack_version.clone(),
            curseforge: metadata.curseforge_id.map(u64::from),
        });
    }
    for file in &mut rows {
        for (_, model_name) in file.origins.values_mut() {
            // The job has a single model; use the normalized default in the lock for that model.
            // Distinct future role models must be normalized separately, never sent as endpoint URLs.
            if let Some(name) = model_name {
                *model_name = if *name == record.model {
                    None
                } else {
                    PublicModel::new(name).ok().map(|m| m.as_str().to_owned())
                };
            }
        }
    }
    let result = output::generate(&config, &rows).map_err(err)?;
    if !result.errors.is_empty() {
        return Err(result.errors.join("\n"));
    }
    let resource = !result.resourcepack_files.is_empty();
    let overrides = !result.override_files.is_empty();
    if !resource && !overrides {
        return Err("no installable translations in this job".into());
    }
    let zip = |present: bool, tree: String, name: &str| -> Result<Option<PathBuf>, String> {
        if !present {
            return Ok(None);
        }
        let path = destination.join(name);
        output::create_zip_from_directory(Path::new(&tree), &path).map_err(err)?;
        Ok(Some(path))
    };
    let resource_pack = zip(resource, config.resourcepack_dir(), "resource_pack.zip")?;
    let override_archive = zip(overrides, config.overrides_dir(), "overrides.zip")?;
    let lock = result
        .lock
        .as_ref()
        .ok_or("the export has no source-backed translation lock")?;
    let lock_path = destination.join(lock::FILE_NAME);
    if let Some(existing) = result.lock_path {
        fs::rename(existing, &lock_path).map_err(err)?;
    } else {
        fs::write(&lock_path, lock.to_string()).map_err(err)?;
    }

    let originals: HashMap<_, _> = lanes
        .iter()
        .map(|file| (file.path.as_str(), &file.source))
        .collect();
    for row in &mut rows {
        let Some(source) = originals.get(row.source_path.as_str()) else {
            continue;
        };
        for (key, value) in &mut row.full {
            if let Some(annotated) = source
                .get(key)
                .and_then(|text| output::bilingual::annotated(key, text, value))
            {
                if let Some(fresh) = row.fresh.get_mut(key) {
                    fresh.clone_from(&annotated);
                }
                *value = annotated;
            }
        }
    }
    let description = config.description();
    let variant = match record.target.split('_').next() {
        Some("ko") => "원문 병기",
        Some("ja") => "原文併記",
        Some("zh") => "双语",
        _ => "Bilingual",
    };
    if let Some((first, link)) = description.split_once('\n') {
        config.description = Some(format!("{first} · {variant}\n{link}"));
    }
    let sibling = output::generate_trees(&config, &rows).map_err(err)?;
    if !sibling.errors.is_empty() {
        return Err(sibling.errors.join("\n"));
    }
    if resource {
        fs::copy(
            &lock_path,
            Path::new(&config.resourcepack_dir()).join(lock::FILE_NAME),
        )
        .map_err(err)?;
    }
    let resource_pack_bilingual = zip(
        resource,
        config.resourcepack_dir(),
        "resource_pack_bilingual.zip",
    )?;
    let overrides_bilingual = zip(overrides, config.overrides_dir(), "overrides_bilingual.zip")?;

    if let Some(metadata) = publish {
        let summary: Summary = serde_json::from_reader(BufReader::new(
            File::open(job.dir.join(RESULT_FILE)).map_err(err)?,
        ))
        .map_err(err)?;
        let mut translated = 0;
        let mut memory = 0;
        let mut manual = 0;
        let mut folders = BTreeSet::new();
        for (path, file) in lock.files() {
            if let Some((folder, _)) = path
                .strip_prefix("overrides/")
                .and_then(|rest| rest.split_once('/'))
            {
                folders.insert(folder.to_owned());
            }
            for entry in file.entries().values() {
                match entry.origin() {
                    Origin::Model => translated += 1,
                    Origin::Tm => memory += 1,
                    Origin::Hand | Origin::Review => manual += 1,
                }
            }
        }
        let total = summary.stats.total_entries as u64;
        let skipped = summary.stats.skipped_entries as u64;
        let covered = translated + memory + manual;
        let coverage =
            (covered as f64 * 100.0 / total.saturating_sub(skipped).max(1) as f64).min(100.0);
        metadata.source_lang.clone_from(&record.source);
        metadata.target_lang.clone_from(&record.target);
        metadata.artifact_id.clone_from(&summary.artifact);
        metadata.stats = PackStats {
            total_entries: Some(total),
            translated_entries: Some(translated + manual),
            failed_entries: Some(0),
            tm_hits: Some(memory),
            coverage_percent: Some(coverage),
            model: model.clone(),
            ..Default::default()
        };
        let usage = record.usage;
        let input = usage
            .input
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write);
        let priced = record
            .model
            .split_once('/')
            .and_then(|(p, m)| moru_llm::catalog().model(p, m))
            .is_some_and(|m| m.cost.rates.input > 0.0 || m.cost.rates.output > 0.0);
        let cost = priced.then_some(usage.cost);
        metadata.stats_v2 = Some(StatsV2 {
            harness_version: Some(env!("CARGO_PKG_VERSION").into()),
            prompt_artifact: summary.artifact,
            roles: vec![RoleStats {
                role: Some(StatsRole::Translate),
                model,
                calls: Some(usage.calls),
                input_tokens: Some(usage.input),
                output_tokens: Some(usage.output),
                cache_read_tokens: Some(usage.cache_read),
                cache_write_tokens: Some(usage.cache_write),
                cost_usd: cost,
            }],
            strings: Some(StringStats {
                total: Some(total),
                translated: Some(translated),
                tm_hits: Some(memory),
                manual_edits: Some(manual),
                skipped: Some(skipped),
                failed: Some(0),
                pending: Some(0),
                coverage_percent: Some(coverage),
                ..Default::default()
            }),
            files: Some(FileStats {
                count: Some((result.resourcepack_files.len() + result.override_files.len()) as u64),
                overrides_folders: folders.into_iter().collect(),
                ..Default::default()
            }),
            run: Some(RunStats {
                lanes_max: Some(record.options.max_concurrent as u64),
                ..Default::default()
            }),
            cost: Some(CostStats {
                total_usd: cost,
                cache_read_ratio: (input > 0).then(|| usage.cache_read as f64 / input as f64),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    Ok(PackFiles {
        resource_pack,
        overrides: override_archive,
        resource_pack_bilingual,
        overrides_bilingual,
        moru_lock: Some(lock_path),
    })
}

/// Allocate a new output folder; choosing a directory containing someone else's files never overwrites them.
pub fn export_job(job: &JobDir, out: &Path) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(out).map_err(err)?;
    let dir = Builder::new()
        .prefix("moru-")
        .tempdir_in(out)
        .map_err(err)?;
    let files = prepare(job, dir.path(), None)?;
    let paths = [
        files.resource_pack,
        files.overrides,
        files.resource_pack_bilingual,
        files.overrides_bilingual,
        files.moru_lock,
    ]
    .into_iter()
    .flatten()
    .collect();
    let _ = dir.keep();
    Ok(paths)
}

#[derive(Debug)]
pub enum PublishError {
    Prepare(String),
    Upload(WebError),
}

impl PublishError {
    /// A timed-out or invalid response is not proof that registration failed.
    pub fn may_have_registered(&self) -> bool {
        match self {
            Self::Upload(
                WebError::Cancelled
                | WebError::Timeout(Operation::RegisterPack)
                | WebError::Network(Operation::RegisterPack)
                | WebError::Protocol {
                    operation: Operation::RegisterPack,
                    ..
                },
            ) => true,
            Self::Upload(WebError::Http {
                operation: Operation::RegisterPack,
                status,
                ..
            }) => !matches!(*status, 400 | 401 | 403 | 429),
            _ => false,
        }
    }
}

impl fmt::Display for PublishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prepare(error) => f.write_str(error),
            Self::Upload(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for PublishError {}

impl From<String> for PublishError {
    fn from(error: String) -> Self {
        Self::Prepare(error)
    }
}

/// Publish only the immutable, validated review snapshot. The staging directory outlives the PUTs and is removed on every exit path.
pub async fn publish_job(
    job: &JobDir,
    mut metadata: PackMetadata,
    web: &WebClient,
    cancel: &CancellationToken,
) -> Result<PackReceipt, PublishError> {
    let approved = job.record.clone();
    let root = job
        .dir
        .parent()
        .ok_or_else(|| "invalid job directory".to_owned())?
        .to_owned();
    let staging = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let job = JobDir::open(&root, &approved.id).map_err(err)?;
        let source = Path::new(&approved.modpack);
        if job.record != approved || source.canonicalize().map_err(err)? != source {
            return Err("The job or its source changed after publication was approved.".into());
        }
        if job.dir.join("toolbox-mock").try_exists().map_err(err)?
            || job.dir.join("example").try_exists().map_err(err)?
        {
            return Err("Tutorial and scripted test jobs cannot be published.".into());
        }
        let dir = TempDir::new().map_err(err)?;
        let files = prepare(&job, dir.path(), Some(&mut metadata))?;
        Ok((dir, PackUpload { metadata, files }))
    });
    let (_dir, upload) = tokio::select! {
        result = staging => result.map_err(err)??,
        () = cancel.cancelled() => return Err("publication cancelled".to_owned().into()),
    };
    web.upload_pack(&upload, cancel)
        .await
        .map_err(PublishError::Upload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_definitive_rejection_makes_registration_safe_to_retry() {
        let registration_status = |status| {
            PublishError::Upload(WebError::Http {
                operation: Operation::RegisterPack,
                status,
                retry_after: None,
            })
        };
        for status in [400, 401, 403, 429] {
            assert!(!registration_status(status).may_have_registered());
        }
        for status in [200, 409, 500, 504] {
            assert!(registration_status(status).may_have_registered());
        }
        for error in [
            WebError::Timeout(Operation::RegisterPack),
            WebError::Network(Operation::RegisterPack),
            WebError::Protocol {
                operation: Operation::RegisterPack,
                reason: "unexpected JSON response",
            },
            WebError::Cancelled,
        ] {
            assert!(PublishError::Upload(error).may_have_registered());
        }
        for error in [
            WebError::Network(Operation::UploadSlots),
            WebError::Timeout(Operation::PutArtifact),
        ] {
            assert!(!PublishError::Upload(error).may_have_registered());
        }
        assert!(!PublishError::Prepare("invalid export".into()).may_have_registered());
    }
}
