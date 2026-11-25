use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moru_core::batching::{DEFAULT_BATCH_SIZE, DEFAULT_MAX_BATCH_CHARS};
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::{LangPair, store::is_locale};
use moru_core::scanner::{ScanOptions, ScanResult, Scanner, minecraft_version};
use moru_translate::job::now_ms;
use moru_translate::review::{
    ManualEdit, Review, ReviewBatch, ReviewFilter, ReviewPreview, ReviewRow, RowId,
};
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneEvent, LaneFile, Stats,
    TmMemory, TransportPolicy,
};
use serde::Serialize;

use crate::models::{ApprovedClient, rated};
use crate::{
    FolderPurpose, Job, Lease, Publication, Settings, Workbench, blocking, canonical_dir, detail,
    lock, path_text,
};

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
    files: Vec<String>,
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
    Started { event: &'static str, job: &'a Job },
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
    fn of(files: &[LaneFile], target_locale: &str) -> Self {
        let mut work = Self::default();
        for file in files {
            work.entries += file.source.len();
            let (mut count, mut bytes) = (0usize, 0usize);
            for (key, text) in &file.source {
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
        work
    }
}

impl Scan {
    pub(crate) fn from_result(scan: &ScanResult, version: Option<String>) -> Self {
        let (files, unsupported) = moru_translate::lane_files(scan, version.as_deref());
        let work = ScanWork::of(&files, &scan.target_locale);
        let manual_review = scan
            .manual_review()
            .map(|(path, note)| format!("{path}: {note}"))
            .collect();
        Self {
            files,
            unsupported,
            manual_review,
            version,
            work,
        }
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
        let scan = self
            .scan(selection.path.clone(), pair.clone(), None)
            .await?;
        let (files, entries, existing) = scan.counts();
        let estimates = self
            .resolve_model(&self.settings().translate_model)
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
    }

    async fn scan(
        &self,
        folder: PathBuf,
        pair: LangPair,
        record: Option<&JobRecord>,
    ) -> Result<Scan, String> {
        let recorded_version = record.map(|record| record.options.minecraft_version.clone());
        let this = self.clone();
        blocking(move || {
            check_source(&folder)?;
            let _guard = lock(&this.0.scanner);
            let options = ScanOptions {
                cache_dir: Some(this.0.data.join("scan-cache")),
            };
            let (scan, _) = Scanner::new(&pair.source, &pair.target, &[])
                .scan_with(&folder, &options)
                .map_err(detail)?;
            let version = recorded_version.unwrap_or_else(|| minecraft_version::detect(&folder));
            Ok(Scan::from_result(&scan, version))
        })
        .await
    }

    pub async fn start_job(
        &self,
        source: String,
        target: String,
        allow_upload: bool,
        emit: Emit<'_>,
    ) -> Result<JobResult, String> {
        let pair = pair(source, target)?;
        let selection = self.selection()?;
        let settings = self.settings();
        let model = self.load_model(&settings.translate_model).await?;
        let scan = self
            .scan(selection.path.clone(), pair.clone(), None)
            .await?;
        require_files(&scan)?;
        let upload = allow_upload && settings.auto_upload && !selection.is_example;
        self.approve_run(
            &pair,
            &selection.path,
            &model,
            &scan,
            upload,
            &settings,
            false,
        )
        .await?;
        let this = self.clone();
        let record = JobRecord {
            id: String::new(),
            modpack: path_text(&selection.path),
            source: pair.source,
            target: pair.target,
            model: settings.translate_model.clone(),
            options: JobOptions {
                minecraft_version: scan.version.clone(),
                ..Default::default()
            },
            state: JobState::Running,
            pause: None,
            usage: Default::default(),
            created_ms: now_ms(),
            updated_ms: now_ms(),
        };
        let job = blocking(move || {
            let job = JobDir::create(&this.jobs_dir(), record).map_err(detail)?;
            if selection.is_example {
                fs::write(job.dir.join("example"), b"").map_err(detail)?;
            }
            Ok(job)
        })
        .await?;
        let lease = self.lease(&job.record.id, None)?;
        self.run_lane(job, scan, model, lease, upload, settings, emit)
            .await
    }

    pub async fn resume_job(
        &self,
        id: String,
        allow_upload: bool,
        emit: Emit<'_>,
    ) -> Result<JobResult, String> {
        let lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        if self.is_mock(&job) {
            return Err("Resume this test job in the toolbox with its original model script; no provider was called.".into());
        }
        if !matches!(job.record.state, JobState::Paused | JobState::Running) {
            return Err("Only paused or interrupted jobs can be resumed.".into());
        }
        let folder = PathBuf::from(&job.record.modpack);
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let model = self.load_model(&job.record.model).await?;
        let scan = self
            .scan(folder.clone(), pair.clone(), Some(&job.record))
            .await?;
        require_files(&scan)?;
        let settings = self.settings();
        let upload = allow_upload && settings.auto_upload && !self.is_example(&job);
        self.approve_run(&pair, &folder, &model, &scan, upload, &settings, true)
            .await?;
        self.run_lane(job, scan, model, lease, upload, settings, emit)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn approve_run(
        &self,
        pair: &LangPair,
        folder: &Path,
        model: &ApprovedClient,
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
            format!("\n검증을 통과한 번역 파일을 {origin}에 공개해요.{reports}")
        } else {
            String::new()
        };
        let estimate = scan
            .estimate(model.facts())
            .map(|(expected, conservative)| {
                format!(
                    "\n스캔 기준 약 ${expected:.4} · 재번역까지 약 ${conservative:.4} (상한 아님)"
                )
            })
            .unwrap_or_default();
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
                model.charge_note(),
                estimate,
                destination
            ),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_lane(
        &self,
        mut job: JobDir,
        scan: Scan,
        model: ApprovedClient,
        lease: Lease,
        upload: bool,
        settings: Settings,
        emit: Emit<'_>,
    ) -> Result<JobResult, String> {
        let control = JobControl::new();
        lease.signals(Some(control.clone()));
        job.record.state = JobState::Running;
        job.record.pause = None;
        emit(JobEvent::Started {
            event: "job",
            job: &self.view(&job, false)?,
        });
        let this = self.clone();
        let (mut job, scan, terms, memory) = blocking(move || {
            let terms = moru_runtime::job_glossary(
                &this.0.data,
                &job,
                this.0.environment.portable() || cfg!(feature = "preview"),
                &scan.files,
            )?;
            let memory = if job.record.options.no_tm {
                None
            } else {
                Some(TmMemory::new(
                    moru_runtime::open_memory(&this.0.data)?,
                    &terms.rules,
                ))
            };
            Ok((job, scan, terms, memory))
        })
        .await?;
        let outcome = moru_translate::run_job(
            &mut job,
            JobRun {
                files: &scan.files,
                model: &model,
                terms: &terms,
                memory: memory.as_ref(),
                control: &control,
                events: &|event| emit(JobEvent::Lane(event)),
                transport: TransportPolicy::default(),
            },
        )
        .await
        .map_err(detail)?;
        lease.signals(None);
        drop(outcome.entries);
        drop(scan.files);
        drop(memory);
        drop(terms);
        drop(model);

        let (
            mut export,
            mut export_error,
            mut publication,
            mut publication_error,
            mut report_warning,
        ) = (None, None, None, None, None);
        if job.record.state == JobState::Completed {
            let path = job.dir.join("exports");
            let id = job.record.id.clone();
            let this = self.clone();
            match blocking(move || this.export_into(&this.open_job(&id)?, &path)).await {
                Ok(result) => export = Some(result),
                Err(error) => export_error = Some(error),
            }
            if upload && self.settings().auto_upload {
                match self.publish_approved(&job, None).await {
                    Ok(result) => publication = Some(result),
                    Err(error) => publication_error = Some(error),
                }
                report_warning = self
                    .report_run(
                        &job,
                        &settings,
                        outcome.stats.failed_entries,
                        scan.unsupported.len(),
                    )
                    .await
                    .err();
            }
        }
        Ok(JobResult {
            job: self.view(&job, false)?,
            stats: outcome.stats,
            unsupported_files: scan.unsupported,
            export,
            export_error,
            publication,
            publication_error,
            report_warning,
        })
    }

    pub fn pause_job(&self, id: &str) -> Result<(), String> {
        self.control(id)?.pause();
        Ok(())
    }

    pub fn cancel_job(&self, id: &str) -> Result<(), String> {
        self.control(id)?.cancel();
        Ok(())
    }

    fn control(&self, id: &str) -> Result<JobControl, String> {
        lock(&self.0.operations)
            .get(id)
            .and_then(Clone::clone)
            .ok_or_else(|| "This job is not running.".into())
    }

    pub(crate) async fn fetch_job(&self, id: String) -> Result<JobDir, String> {
        let this = self.clone();
        blocking(move || this.open_job(&id)).await
    }

    async fn review<T: Send + 'static>(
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
    ) -> Result<ReviewPreview, String> {
        self.review(id, move |review| {
            review.propose_replace(filter, &find, &replacement)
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

    pub async fn export_job(&self, id: String) -> Result<Option<ExportResult>, String> {
        let lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        let Some(out) = self.pick(FolderPurpose::Export).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            let out = canonical_dir(&out)?;
            if out.starts_with(Path::new(&job.record.modpack)) {
                return Err("Choose an output directory outside the source modpack.".into());
            }
            if this.0.environment.portable() && out != this.0.data.join("exports") {
                return Err(
                    "The QA host may export only under its disposable data directory.".into(),
                );
            }
            this.export_into(&job, &out).map(Some)
        })
        .await
    }

    fn export_into(&self, job: &JobDir, out: &Path) -> Result<ExportResult, String> {
        check_source(Path::new(&job.record.modpack))?;
        let files = moru_runtime::export_job(job, out)?
            .into_iter()
            .map(|path| path_text(&path))
            .collect();
        Ok(ExportResult { files })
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
