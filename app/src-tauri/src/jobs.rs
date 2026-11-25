use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moru_core::batching::{DEFAULT_BATCH_SIZE, DEFAULT_MAX_BATCH_CHARS};
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::{LangPair, store::is_locale};
use moru_core::scanner::{
    ControlledScanError, ScanOptions, ScanProgress, ScanResult, Scanner, minecraft_version,
};
use moru_translate::job::now_ms;
use moru_translate::review::{
    ManualEdit, Review, ReviewBatch, ReviewFilter, ReviewPreview, ReviewRow, RowId,
};
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneEvent, LaneFile, Stats,
    TmMemory, TransportPolicy,
};
use serde::Serialize;

use crate::models::{charge_note, rated};
use crate::{
    FolderPurpose, Job, Lease, Publication, Settings, Workbench, blocking, canonical_dir, detail,
    lock, path_text,
};

mod preparation;

#[derive(Serialize)]
pub struct ScanSummary {
    folder: String,
    source: String,
    target: String,
    files: usize,
    entries: usize,
    existing: usize,
    unsupported: Vec<String>,
    manual_review: Vec<String>,
    minecraft_version: Option<String>,
    estimate_expected_usd: Option<f64>,
    estimate_conservative_usd: Option<f64>,
}

#[derive(Serialize)]
pub struct ExportResult {
    pub(crate) directory: String,
    pub(crate) files: Vec<String>,
    pub(crate) sizes: std::collections::BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) open_error: Option<String>,
}

#[derive(Serialize)]
pub struct JobResult {
    job: Job,
    stats: Stats,
    unsupported_files: Vec<String>,
    export: Option<ExportResult>,
    export_error: Option<String>,
    publication: Option<Publication>,
    publication_error: Option<String>,
    report_warning: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum JobEvent<'a> {
    Started {
        event: &'static str,
        job: &'a Job,
        control_id: &'a str,
    },
    Preparing {
        event: &'static str,
        phase: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        done: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total: Option<usize>,
    },
    Lane(&'a LaneEvent),
}

type Emit<'a> = &'a (dyn for<'event> Fn(JobEvent<'event>) + Send + Sync);

pub(crate) struct Scan {
    pub(crate) files: Vec<LaneFile>,
    pub(crate) unsupported: Vec<String>,
    pub(crate) manual_review: Vec<String>,
    pub(crate) version: Option<String>,
    work: ScanWork,
}

#[derive(Default)]
struct ScanWork {
    entries: usize,
    existing: usize,
    batches: usize,
    bytes: usize,
}

impl ScanWork {
    fn of(files: &[LaneFile], target_locale: &str, stop: &impl Fn() -> bool) -> Option<Self> {
        let mut work = Self::default();
        for file in files {
            work.entries += file.source.len();
            let (mut count, mut bytes) = (0usize, 0usize);
            for (index, (key, text)) in file.source.iter().enumerate() {
                if index % 128 == 0 && stop() {
                    return None;
                }
                match classify_entry(
                    target_locale,
                    key,
                    text,
                    file.existing.get(key).map(String::as_str),
                ) {
                    EntryAction::Reuse(_) => work.existing += 1,
                    EntryAction::Translate => {
                        count += 1;
                        bytes += key.len() + text.len() + 12;
                    }
                    EntryAction::Literal(_) => {}
                }
            }
            work.batches += count
                .div_ceil(DEFAULT_BATCH_SIZE)
                .max(bytes.div_ceil(DEFAULT_MAX_BATCH_CHARS));
            work.bytes += bytes;
        }
        Some(work)
    }
}

impl Scan {
    pub(crate) fn from_result(scan: &ScanResult, version: Option<String>) -> Self {
        Self::from_result_controlled(scan, version, &|| false).expect("uninterrupted scan")
    }

    fn from_result_controlled(
        scan: &ScanResult,
        version: Option<String>,
        stop: &impl Fn() -> bool,
    ) -> Option<Self> {
        let (files, unsupported) =
            moru_translate::run::lane_files_controlled(scan, version.as_deref(), stop)?;
        let work = ScanWork::of(&files, &scan.target_locale, stop)?;
        let manual_review = scan
            .manual_review()
            .map(|(path, note)| format!("{path}: {note}"))
            .collect();
        Some(Self {
            files,
            unsupported,
            manual_review,
            version,
            work,
        })
    }

    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        (
            self.files.len() + self.unsupported.len(),
            self.work.entries,
            self.work.existing,
        )
    }

    // Quote the eligible entries before checkpoint/TM reuse. No work is a
    // known zero, but a model without flat token rates has no other quote.
    pub(crate) fn estimate(&self, model: &moru_llm::Model) -> Option<(f64, f64)> {
        if self.work.batches == 0 {
            return Some((0.0, 0.0));
        }
        let price = &model.cost;
        if !rated(model) || price.long_context.is_some() || price.time_based.is_some() {
            return None;
        }
        let cost = |overhead, bytes_per_token, refine: f64| {
            let output = self.work.bytes as f64 / bytes_per_token;
            let input = self.work.batches as f64 * overhead + output;
            refine * (input * price.rates.input + output * price.rates.output) / 1_000_000.0
        };
        Some((cost(1800., 3.5, 1.0), cost(3200., 1.75, 3.0)))
    }
}

impl Workbench {
    pub async fn scan_selected(
        &self,
        source: String,
        target: String,
    ) -> Result<ScanSummary, String> {
        let pair = pair(source, target)?;
        let selection = self.selection()?;
        let this = self.clone();
        blocking(move || {
            let scan = this
                .scan_current(&selection.path, &pair, None, &|_| {})?
                .expect("uninterrupted scan");
            let (files, entries, existing) = scan.counts();
            let estimates = this
                .resolve_model(&this.settings().translate_model)
                .ok()
                .and_then(|model| scan.estimate(&model));
            Ok(ScanSummary {
                folder: path_text(&selection.path),
                source: pair.source,
                target: pair.target,
                files,
                entries,
                existing,
                unsupported: scan.unsupported,
                minecraft_version: scan.version,
                manual_review: scan.manual_review,
                estimate_expected_usd: estimates.map(|pair| pair.0),
                estimate_conservative_usd: estimates.map(|pair| pair.1),
            })
        })
        .await
    }

    fn scan_current(
        &self,
        folder: &Path,
        pair: &LangPair,
        control: Option<&JobControl>,
        progress: &(impl Fn(ScanProgress) + Sync),
    ) -> Result<Option<Scan>, String> {
        // Acquiring the shared archive-cache gate must itself be interruptible:
        // a preview or toolbox scan can already be processing the same pack.
        let guard = if let Some(control) = control {
            let guard = tokio::runtime::Handle::current().block_on(async {
                tokio::select! {
                    biased;
                    _ = control.stopped() => None,
                    guard = self.0.scanner.lock() => Some(guard),
                }
            });
            let Some(guard) = guard else { return Ok(None) };
            guard
        } else {
            self.0.scanner.blocking_lock()
        };
        let stop = || control.is_some_and(JobControl::is_stopping);
        check_source(folder)?;
        let options = ScanOptions {
            cache_dir: Some(self.0.data.join("scan-cache")),
        };
        let scan = match Scanner::new(&pair.source, &pair.target, &[])
            .scan_controlled(folder, &options, &stop, progress)
        {
            Ok((scan, _)) => scan,
            Err(ControlledScanError::Interrupted) => return Ok(None),
            Err(ControlledScanError::Scan(error)) => return Err(detail(error)),
        };
        drop(guard);
        if stop() {
            return Ok(None);
        }
        Ok(Scan::from_result_controlled(
            &scan,
            minecraft_version::detect(folder),
            &stop,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn approve_run(
        &self,
        pair: &LangPair,
        folder: &Path,
        model: &moru_llm::Model,
        effort: Option<moru_llm::Effort>,
        scan: &Scan,
        upload: bool,
        settings: &Settings,
        resume: bool,
    ) -> Result<(), String> {
        let (_, entries, _) = scan.counts();
        let destination = if upload {
            let origin = self
                .web_origin()
                .ok_or("No local publishing origin was configured for this host.")?;
            let reports = if settings.report_errors || settings.report_untranslatable {
                " 별도 보고에는 익명 설치 ID, 앱 버전, 언어 방향과 오류·미지원 파일 수만 담아요."
            } else {
                ""
            };
            let excluded = scan.unsupported.len();
            let exclusions = if excluded > 0 {
                format!(" 지원하지 않는 원본 파일 {excluded}개는 제외해요.")
            } else {
                String::new()
            };
            format!("\n검증을 통과한 번역 파일만 {origin}에 공개해요.{exclusions}{reports}")
        } else {
            String::new()
        };
        // The scan's output estimate doesn't include reasoning tokens.
        let estimate = if let Some(level) = effort {
            format!("\n추론 강도: {level}")
        } else {
            scan.estimate(model).map(|(expected, conservative)| {
                format!("\n스캔 기준 약 ${expected:.4} · 재번역까지 약 ${conservative:.4} (상한 아님)")
            }).unwrap_or_default()
        };
        let title = if resume {
            "이어서 번역"
        } else {
            "번역 시작"
        };
        self.approve(
            title,
            format!(
                "{}\n{} → {} · 원문 {}줄\n{}{}{}",
                folder.display(),
                pair.source,
                pair.target,
                entries,
                charge_note(model),
                estimate,
                destination
            ),
        )
        .await
    }

    pub(crate) async fn fetch_job(&self, id: String) -> Result<JobDir, String> {
        let this = self.clone();
        blocking(move || this.open_job(&id)).await
    }

    pub(super) async fn review<T: Send + 'static>(
        &self,
        id: String,
        call: impl FnOnce(Review<'_>) -> Result<T, moru_translate::review::ReviewError> + Send + 'static,
    ) -> Result<T, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease(&id, None)?;
            let job = this.open_job(&id)?;
            call(Review::new(&job)).map_err(detail)
        })
        .await
    }

    pub async fn review_rows(
        &self,
        id: String,
        filter: ReviewFilter,
    ) -> Result<Vec<ReviewRow>, String> {
        self.review(id, move |review| review.list(filter)).await
    }

    pub async fn review_replace(
        &self,
        id: String,
        filter: ReviewFilter,
        find: String,
        replacement: String,
        rows: Option<Vec<RowId>>,
    ) -> Result<ReviewPreview, String> {
        self.review(id, move |review| {
            review.propose_replace(filter, &find, &replacement, rows.as_deref())
        })
        .await
    }

    pub async fn review_edit(
        &self,
        id: String,
        edits: Vec<ManualEdit>,
    ) -> Result<ReviewPreview, String> {
        self.review(id, move |review| review.propose_manual(&edits))
            .await
    }

    pub async fn review_retranslate(
        &self,
        id: String,
        rows: Vec<RowId>,
    ) -> Result<ReviewPreview, String> {
        if rows.is_empty() {
            return Err("Select at least one row to retranslate.".into());
        }
        let _lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        if self.is_mock(&job) {
            return Err("A scripted test job cannot send review rows to a live model.".into());
        }
        let chosen = self.settings().review_model;
        let model = self
            .load_model(if chosen.is_empty() {
                &job.record.model
            } else {
                &chosen
            })
            .await?;
        self.approve(
            "고른 줄 다시 번역",
            format!(
                "{}줄을 검수 제안으로 다시 번역해요. 적용하기 전에는 저장하지 않아요.\n{}",
                rows.len(),
                model.charge_note()
            ),
        )
        .await?;
        let review = Review::new(&job);
        tokio::time::timeout(Duration::from_secs(600), review.retranslate(&rows, &model))
            .await
            .map_err(|_| {
                "Retranslation timed out. The provider may count calls it already started."
                    .to_owned()
            })?
            .map_err(detail)
    }

    pub async fn review_commit(
        &self,
        id: String,
        preview: ReviewPreview,
        rows: Vec<RowId>,
    ) -> Result<ReviewBatch, String> {
        self.review(id, move |review| review.commit(&preview, &rows))
            .await
    }

    pub async fn review_batches(&self, id: String) -> Result<Vec<ReviewBatch>, String> {
        self.review(id, |review| review.batches()).await
    }

    pub async fn review_undo(&self, id: String, batch: u64) -> Result<ReviewBatch, String> {
        self.review(id, move |review| review.undo(batch)).await
    }

    pub async fn export_job(
        &self,
        id: String,
        options: Option<moru_runtime::ManualExportOptions>,
    ) -> Result<Option<ExportResult>, String> {
        let lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        let Some(out) = self.pick(FolderPurpose::Export).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            let out = moru_cli::desktop_inputs::directory(&out)?;
            if out.starts_with(Path::new(&job.record.modpack)) {
                return Err("Choose an output directory outside the source modpack.".into());
            }
            if this.0.environment.portable() && out != this.0.data.join("exports") {
                return Err(
                    "The QA host may export only under its disposable data directory.".into(),
                );
            }
            this.export_to(&job, &out, Some(options.unwrap_or_default()))
                .map(Some)
        })
        .await
    }

    fn export_into(&self, job: &JobDir, out: &Path) -> Result<ExportResult, String> {
        if out != job.dir.join("exports") {
            return Err("Invalid automatic export destination.".into());
        }
        moru_cli::desktop_inputs::directory(&job.dir)?;
        match fs::create_dir(out) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(detail(e)),
        }
        self.export_to(job, out, None)
    }

    fn export_to(
        &self,
        job: &JobDir,
        out: &Path,
        options: Option<moru_runtime::ManualExportOptions>,
    ) -> Result<ExportResult, String> {
        let root = crate::locations::DirectoryGrant::capture(out)?;
        self.check_job_source(job)?;
        let files = match options {
            Some(opts) => moru_runtime::export_job_with_options(job, root.checked()?, opts)?,
            None => moru_runtime::export_job(job, root.checked()?)?,
        };
        self.finish_export(job, &root, files, options.is_some())
    }

    pub(crate) fn check_job_source(&self, job: &JobDir) -> Result<(), String> {
        self.check_bound_instance(job)?;
        preparation::verify_source(job)
    }
}

fn pair(source: String, target: String) -> Result<LangPair, String> {
    let source = source.trim().to_ascii_lowercase();
    let target = target.trim().to_ascii_lowercase();
    if !is_locale(&source) || !is_locale(&target) || source == target {
        return Err("Choose two different Minecraft language codes.".into());
    }
    Ok(LangPair::new(&source, &target))
}

fn require_files(scan: &Scan) -> Result<(), String> {
    if !scan.files.iter().any(|file| !file.source.is_empty()) {
        return Err("No supported source entries were found for this language pair.".into());
    }
    Ok(())
}

pub(crate) fn check_source(path: &Path) -> Result<(), String> {
    if canonical_dir(path)? != path {
        return Err(
            "The approved modpack folder moved or now points somewhere else. Reattach the folder."
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Scan, Scanner, fs};

    fn scan_lang(source: &Value, target: &Value) -> Scan {
        let root = tempfile::tempdir().unwrap();
        let lang = root.path().join("kubejs/assets/example/lang");
        fs::create_dir_all(&lang).unwrap();
        fs::write(lang.join("en_us.json"), source.to_string()).unwrap();
        fs::write(lang.join("ko_kr.json"), target.to_string()).unwrap();
        let result = Scanner::new("en_us", "ko_kr", &[])
            .scan(root.path())
            .unwrap();
        Scan::from_result(&result, None)
    }

    #[test]
    fn scan_counts_real_localizations_and_quotes_only_entries_that_need_translation() {
        let mut model =
            moru_llm::Model::unlisted("test", "priced", moru_llm::Protocol::OpenAiCompletions, "");
        model.cost.rates.input = 1.0;
        model.cost.rates.output = 2.0;

        let partial = scan_lang(
            &json!({
                "gui.keep": "Hold %s to open JEI",
                "gui.copy": "Read the guide",
                "gui.reworded": "Open the toolbox",
                "gui.blank": "Change difficulty",
                "gui.missing": "Adjust brightness",
                "gui.format": "Continue the game",
                "gui.on": "ON",
                "stat.energy": "32 RF/t",
                "stat.plugin": "JEI",
                "stat.number": "14%",
                "stat.placeholder": "%s",
            }),
            &json!({
                "gui.keep": "§6%s를 눌러 JEI를 열어요§r",
                "gui.copy": "&AREAD THE GUIDE&R",
                "gui.reworded": "Use the menu to open it",
                "gui.blank": " ",
                "gui.format": "§6%s§r",
                "gui.on": "on",
                "stat.plugin": "JEI",
            }),
        );
        assert_eq!(partial.counts(), (1, 11, 1));
        let untranslated = scan_lang(
            &json!({
                "gui.copy": "Read the guide",
                "gui.reworded": "Open the toolbox",
                "gui.blank": "Change difficulty",
                "gui.missing": "Adjust brightness",
                "gui.format": "Continue the game",
                "gui.on": "ON",
            }),
            &json!({}),
        );
        assert!(partial.estimate(&model).unwrap().0 > 0.0);
        assert_eq!(partial.estimate(&model), untranslated.estimate(&model));

        let translated = scan_lang(
            &json!({"gui.keep": "Find %s in JEI", "stat.energy": "FE"}),
            &json!({"gui.keep": "JEI에서 %s를 찾아요"}),
        );
        assert_eq!(translated.counts(), (1, 2, 1));
        assert_eq!(translated.estimate(&model), Some((0.0, 0.0)));
    }
}

#[cfg(test)]
#[path = "jobs/privacy_tests.rs"]
mod privacy_tests;
