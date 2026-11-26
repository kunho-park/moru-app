use std::collections::HashSet;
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
    ManualEdit, RetranslateFailure, Review, ReviewBatch, ReviewFilter, ReviewPreview, ReviewRow,
    RowId,
};
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneEvent, LaneFile, Stats,
    TermMessage, TmMemory, TransportPolicy,
};
use serde::Serialize;
use uuid::Uuid;

use crate::models::{is_local_provider, rated};
use crate::prompts::{Lang, count, price, retranslate, usd};
use crate::{
    FolderPurpose, Job, Lease, Publication, Settings, Workbench, blocking, canonical_dir, detail,
    lock, path_text,
};

mod budget;
mod hardcoded;
pub(crate) mod lock;
mod preparation;
mod previous;
mod removal;

pub(crate) use hardcoded::{
    HardcodedView, short as hardcoded_short, utf16_prefix as hardcoded_utf16_prefix,
};
pub use previous::PreviousPreview;
pub use removal::JobDeletion;
pub(crate) use removal::sweep_deleted;

#[derive(Serialize)]
pub struct ScanSummary {
    folder: String,
    source: String,
    target: String,
    files: usize,
    entries: usize,
    existing: usize,
    /// Lines a run sends to the model, before memory or an earlier run answers them.
    pending: usize,
    unsupported: Vec<String>,
    manual_review: Vec<String>,
    minecraft_version: Option<String>,
    estimate_expected_usd: Option<f64>,
    estimate_conservative_usd: Option<f64>,
    /// Mods whose classes hold display text no language file reaches.
    hardcoded: Vec<HardcodedView>,
}

#[derive(Serialize)]
pub struct ExportResult {
    pub(crate) directory: String,
    pub(crate) files: Vec<String>,
    pub(crate) sizes: std::collections::BTreeMap<String, u64>,
    /// What each file is, by path: the names are for players.
    pub(crate) kinds: std::collections::BTreeMap<String, moru_runtime::ExportKind>,
    /// Saved by the app in the job's own folder, not exported by the person.
    pub(crate) automatic: bool,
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
    hardcoded: Vec<HardcodedView>,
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

/// A running retranslation, after its approval: first the id `cancel_job`
/// takes, then the rows settled so far after each slice.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RetranslateEvent {
    Control { control_id: String },
    Progress { done: usize, total: usize },
}

type Emit<'a> = &'a (dyn for<'event> Fn(JobEvent<'event>) + Send + Sync);

pub(crate) struct Scan {
    pub(crate) files: Vec<LaneFile>,
    pub(crate) unsupported: Vec<String>,
    pub(crate) manual_review: Vec<String>,
    pub(crate) version: Option<String>,
    pub(crate) hardcoded: Vec<moru_core::jar::HardcodedMod>,
    work: ScanWork,
}

#[derive(Default)]
struct ScanWork {
    entries: usize,
    existing: usize,
    pending: usize,
    batches: usize,
    bytes: usize,
    /// Lines an earlier version's translation keeps.
    reused: usize,
}

impl ScanWork {
    fn of(files: &[LaneFile], target_locale: &str, stop: &impl Fn() -> bool) -> Option<Self> {
        Self::of_kept(files, target_locale, stop, |_, _, _| false)
    }

    /// The work when `kept(file, key, source)` lines need no model.
    fn of_kept(
        files: &[LaneFile],
        target_locale: &str,
        stop: &impl Fn() -> bool,
        kept: impl Fn(&str, &str, &str) -> bool,
    ) -> Option<Self> {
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
                    EntryAction::Translate if kept(&file.path, key, text) => work.reused += 1,
                    EntryAction::Translate => {
                        count += 1;
                        bytes += key.len() + text.len() + 12;
                    }
                    EntryAction::Literal(_) => {}
                }
            }
            work.pending += count;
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
            hardcoded: scan.hardcoded.clone(),
            work,
        })
    }

    /// Files, source lines, lines with a real translation, and lines to translate.
    pub(crate) fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.files.len() + self.unsupported.len(),
            self.work.entries,
            self.work.existing,
            self.work.pending,
        )
    }

    // Quote the eligible entries before checkpoint/TM reuse. No work is a
    // known zero, but a model without flat token rates has no other quote.
    pub(crate) fn estimate(&self, model: &moru_llm::Model) -> Option<(f64, f64)> {
        self.work.estimate(model)
    }
}

/// The term desk's calls a run may make, for its approval.
#[derive(Default)]
pub(crate) struct TermWork {
    /// The term model when it is not the translation model.
    pub(crate) model: Option<moru_llm::Model>,
    pub(crate) effort: Option<moru_llm::Effort>,
    /// Curation calls: chunks of mined candidates.
    pub(crate) chunks: usize,
    /// Answer calls at most: the job's cap.
    pub(crate) answers: usize,
}

impl TermWork {
    /// What a fresh curation and the questions may need: `scan`'s lines
    /// mined without the glossary, which only removes candidates.
    pub(crate) fn of(
        scan: &Scan,
        target: &str,
        curate: bool,
        questions: bool,
        stop: impl FnMut() -> bool,
    ) -> Option<TermWork> {
        let chunks = if curate {
            let pending = scan.files.iter().flat_map(|file| {
                file.source.iter().filter_map(|(key, text)| {
                    let existing = file.existing.get(key).map(String::as_str);
                    (classify_entry(target, key, text, existing) == EntryAction::Translate)
                        .then_some((key.as_str(), text.as_str()))
                })
            });
            let mined = moru_translate::terms::curate::mine(pending, &[], stop)?;
            mined
                .len()
                .min(moru_translate::terms::MAX_CANDIDATES)
                .div_ceil(moru_translate::terms::CHUNK_SIZE)
        } else {
            0
        };
        let answers = if questions {
            moru_translate::terms::MAX_ANSWER_CALLS
        } else {
            0
        };
        Some(TermWork {
            chunks,
            answers,
            ..TermWork::default()
        })
    }

    /// Expected: one call per chunk. Conservative: every chunk asked three
    /// times and every answer call made. `None` without flat token rates.
    pub(crate) fn estimate(&self, model: &moru_llm::Model) -> Option<(f64, f64)> {
        if self.chunks + self.answers == 0 {
            return Some((0.0, 0.0));
        }
        let price = &model.cost;
        if !rated(model) || price.long_context.is_some() || price.time_based.is_some() {
            return None;
        }
        Some(self.cost(&price.rates))
    }

    /// [`TermWork::estimate`] at `rates` per million tokens.
    pub(crate) fn cost(&self, rates: &moru_llm::catalog::TokenCost) -> (f64, f64) {
        // Tokens per call: the schema-heavy curation prompt with 50
        // candidates and up to 50 rules back; 20 questions and their picks.
        let cost = |calls: f64, input: f64, output: f64| {
            calls * (input * rates.input + output * rates.output) / 1_000_000.0
        };
        let chunks = self.chunks as f64;
        let expected = cost(chunks, 2_600.0, 1_500.0);
        let conservative =
            cost(chunks * 3.0, 3_000.0, 2_500.0) + cost(self.answers as f64, 2_500.0, 600.0);
        (expected, conservative)
    }
}

/// The models a run's chains may move to, frozen with the job, for its
/// approval: whatever a run could spend on is named before it starts.
#[derive(Default)]
pub(crate) struct RunFallbacks {
    /// The translation model's, in order.
    pub(crate) translate: Vec<moru_llm::Model>,
    /// The term model's own, when it is not the translation model.
    pub(crate) terms: Vec<moru_llm::Model>,
}

impl RunFallbacks {
    fn local(&self) -> bool {
        self.translate
            .iter()
            .chain(&self.terms)
            .all(|model| is_local_provider(&model.provider))
    }

    /// One line per model, after the model line.
    fn lines(&self, lang: Lang, terms: bool) -> String {
        let label = if terms {
            lang.pick(["용어 대체", "Terms fallback", "用語の代替", "术语备用"])
        } else {
            lang.pick(["대체", "Fallback", "代替", "备用"])
        };
        let chain = if terms { &self.terms } else { &self.translate };
        chain
            .iter()
            .map(|model| {
                format!(
                    "\n{label} {}/{} · {}",
                    model.provider,
                    model.id,
                    price(lang, model)
                )
            })
            .collect()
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
            let (files, entries, existing, pending) = scan.counts();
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
                pending,
                unsupported: scan.unsupported,
                minecraft_version: scan.version,
                manual_review: scan.manual_review,
                estimate_expected_usd: estimates.map(|pair| pair.0),
                estimate_conservative_usd: estimates.map(|pair| pair.1),
                hardcoded: hardcoded::views(&scan.hardcoded),
            })
        })
        .await
    }

    pub(crate) fn scan_current(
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
        // A translation applied to the instance from this source language is
        // read as it was before, so its own text never becomes a new job's
        // source; a translation from another language reads it as it is.
        let originals = self.originals_of(folder, &pair.source)?;
        let scanner = Scanner::new(&pair.source, &pair.target, &[]).with_hardcoded_text(true);
        let scan = match scanner.scan_controlled_over(
            folder,
            &options,
            &stop,
            progress,
            originals.as_ref(),
        ) {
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
        place: &str,
        model: &moru_llm::Model,
        effort: Option<moru_llm::Effort>,
        scan: &Scan,
        upload: bool,
        settings: &Settings,
        resume: bool,
        terms: &TermWork,
        fallbacks: &RunFallbacks,
        budget: &budget::RunBudget,
        mods: Option<usize>,
        slow: bool,
    ) -> Result<(), String> {
        // Only spending or publishing asks: local models kept private start at once.
        let term_model = terms.model.as_ref().unwrap_or(model);
        let calls = terms.chunks + terms.answers;
        if is_local_provider(&model.provider)
            && (calls == 0 || is_local_provider(&term_model.provider))
            && fallbacks.local()
            && !upload
        {
            return Ok(());
        }
        let origin = if upload {
            Some(
                self.web_origin()
                    .ok_or("No local publishing origin was configured for this host.")?,
            )
        } else {
            None
        };
        // The lines the model is still sent, as the start row and the estimate
        // count them; a resume leaves out what the journal already paid for.
        let (files, _, _, _) = scan.counts();
        let (files, lines) = (count(files), count(budget.work.pending));
        let lang = Lang::of(&settings.ui_locale);
        let title = if resume {
            lang.pick([
                "이어서 번역",
                "Resume translation",
                "翻訳を再開",
                "继续翻译",
            ])
        } else {
            lang.pick(["번역 시작", "Start translation", "翻訳を開始", "开始翻译"])
        };
        let (name, pair) = (&model.name, format!("{} → {}", pair.source, pair.target));
        let question = match lang {
            Lang::Ko => format!("{name} 모델로 {lines}줄을 번역할까요?"),
            Lang::En => format!("Translate {lines} lines with {name}?"),
            Lang::Ja => format!("{name} で {lines} 行を翻訳しますか？"),
            Lang::Zh => format!("使用 {name} 翻译 {lines} 行吗？"),
        };
        let mut counts = match lang {
            Lang::Ko => format!("{place} · {pair} · 파일 {files}"),
            Lang::En => format!("{place} · {pair} · {files} files"),
            Lang::Ja => format!("{place} · {pair} · ファイル {files}"),
            Lang::Zh => format!("{place} · {pair} · 文件 {files}"),
        };
        if scan.work.reused > 0 {
            let kept = count(scan.work.reused);
            counts.push_str(&match lang {
                Lang::Ko => format!(" · 이전 번역 {kept}줄 재사용"),
                Lang::En => format!(" · {kept} lines kept from the previous translation"),
                Lang::Ja => format!(" · 前の翻訳から {kept} 行を再利用"),
                Lang::Zh => format!(" · 沿用上一版译文 {kept} 行"),
            });
        }
        // Slow mode prices the lane's calls at the batch card; the term
        // desk's stay streaming calls at list prices.
        let batch_priced = slow.then(|| moru_llm::Model {
            cost: moru_llm::batch::batch_cost(model),
            ..model.clone()
        });
        // The scan's estimate leaves out reasoning tokens, so a set effort shows list prices.
        let estimate = budget
            .work
            .estimate(batch_priced.as_ref().unwrap_or(model))
            .and_then(|(expected, conservative)| {
                let (more, most) = terms.estimate(term_model)?;
                Some((expected + more, conservative + most))
            });
        let mut cost = match (effort.or(terms.effort), estimate) {
            (None, Some((expected, conservative))) => {
                format!("≈ {} – {}", usd(expected), usd(conservative))
            }
            _ => price(lang, model),
        };
        if slow {
            cost.push_str(lang.pick([
                " · 배치 API · 최대 24시간",
                " · Batch API · up to 24 h",
                " · バッチ API · 最大 24 時間",
                " · 批量 API · 最长 24 小时",
            ]));
        }
        if let Some(words) = budget.words(lang) {
            cost = format!("{cost} · {words}");
        }
        let mut publish = match (lang, origin) {
            (Lang::Ko, Some(origin)) => format!("{origin}에 공개"),
            (Lang::En, Some(origin)) => format!("Publish to {origin}"),
            (Lang::Ja, Some(origin)) => format!("{origin} に公開"),
            (Lang::Zh, Some(origin)) => format!("发布到 {origin}"),
            (_, None) => lang
                .pick(["공개 안 함", "Not published", "公開しない", "不发布"])
                .into(),
        };
        // Signed in, each identified mod's own pack goes along.
        if let Some(mods) = mods.filter(|&mods| upload && mods > 0) {
            let mods = count(mods);
            publish.push_str(&match lang {
                Lang::Ko => format!(" · 모드별 팩 {mods}개"),
                Lang::En => format!(" · {mods} mod packs"),
                Lang::Ja => format!(" · Mod 別パック {mods}"),
                Lang::Zh => format!(" · 模组单独包 {mods} 个"),
            });
        }
        let mut model = format!("{}/{} · {cost}", model.provider, model.id);
        model.push_str(&fallbacks.lines(lang, false));
        if let Some(term_model) = &terms.model
            && calls > 0
        {
            let label = lang.pick(["용어", "Terms", "用語", "术语"]);
            model.push_str(&format!(
                "\n{label} {}/{}",
                term_model.provider, term_model.id
            ));
            model.push_str(&fallbacks.lines(lang, true));
        }
        self.approve(title, format!("{question}\n{counts}\n{model}\n{publish}"))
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

    /// One approval covers the whole selection, sent a few model batches at
    /// a time. Each slice has its own deadline and reports progress; a
    /// cancel, or a provider that stopped answering, keeps the finished
    /// slices and sends nothing more.
    pub async fn review_retranslate(
        &self,
        id: String,
        rows: Vec<RowId>,
        emit: impl Fn(RetranslateEvent) + Send + Sync,
    ) -> Result<ReviewPreview, String> {
        const TIMED_OUT: &str =
            "Retranslation timed out. The provider may count calls it already started.";
        // The same words a cancelled lane call reports.
        const CANCELLED: &str = "Model request was cancelled";
        if rows.is_empty() {
            return Err("Select at least one row to retranslate.".into());
        }
        let mut seen = HashSet::with_capacity(rows.len());
        if !rows.iter().all(|row| seen.insert(row)) {
            return Err("The selection contains duplicate rows.".into());
        }
        let control = JobControl::new();
        let token = Uuid::new_v4();
        let _lease = self.lease(&id, Some((token, control.clone())))?;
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
        if !is_local_provider(&model.facts().provider) {
            let lang = Lang::of(&self.settings().ui_locale);
            let (title, message) = retranslate(lang, model.facts(), rows.len());
            self.approve(title, message).await?;
        }
        let review = Review::new(&job);
        // After approval every outcome is a preview; unsent rows say why.
        let mut preview = review.empty_preview().map_err(detail)?;
        let total = rows.len();
        emit(RetranslateEvent::Control {
            control_id: format!("{}:{token}", job.record.id),
        });
        emit(RetranslateEvent::Progress { done: 0, total });
        let deadline = Duration::from_secs(600);
        let mut sent = 0;
        let mut unsent: Option<String> = None;
        for part in rows.chunks(job.record.options.batch_size.max(1) * 4) {
            let answer = tokio::select! {
                biased;
                _ = control.stopped() => {
                    unsent = Some(CANCELLED.into());
                    break;
                }
                answer = tokio::time::timeout(deadline, review.retranslate(part, &model)) => answer,
            };
            let Ok(answer) = answer else {
                unsent = Some(TIMED_OUT.into());
                break;
            };
            let answer = answer.map_err(detail)?;
            preview.changes.extend(answer.changes);
            preview.failures.extend(answer.failures);
            sent += part.len();
            emit(RetranslateEvent::Progress { done: sent, total });
            // A spent quota or a lost connection fails every later slice too.
            if answer.stopped.is_some() {
                unsent = answer.stopped;
                break;
            }
        }
        if let Some(reason) = unsent {
            preview
                .failures
                .extend(rows[sent..].iter().map(|id| RetranslateFailure {
                    id: id.clone(),
                    errors: vec![reason.clone()],
                }));
            emit(RetranslateEvent::Progress { done: total, total });
        }
        Ok(preview)
    }

    pub async fn review_commit(
        &self,
        id: String,
        preview: ReviewPreview,
        rows: Vec<RowId>,
    ) -> Result<ReviewBatch, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease(&id, None)?;
            let job = this.open_job(&id)?;
            let batch = Review::new(&job).commit(&preview, &rows).map_err(detail)?;
            // The change is saved either way; a fix that can't be kept only
            // goes unproposed.
            if let Some(term) = &preview.term
                && let Err(error) = this.propose_reviewed(&job, term, &rows)
            {
                eprintln!("warning: the reviewed term will not be offered to moru.gg: {error}");
            }
            Ok(batch)
        })
        .await
    }

    pub async fn review_batches(&self, id: String) -> Result<Vec<ReviewBatch>, String> {
        self.review(id, |review| review.batches()).await
    }

    /// The term desk's conversation of a job, oldest first. Read while the
    /// job runs too: no lease, and a torn last line is skipped.
    pub async fn job_term_messages(&self, id: String) -> Result<Vec<TermMessage>, String> {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            moru_translate::terms::read_messages(&job.dir).map_err(detail)
        })
        .await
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

    pub(crate) fn export_into(&self, job: &JobDir, out: &Path) -> Result<ExportResult, String> {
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

    /// Rebuild the automatic export when review moved past it: the new export,
    /// or `None` when there is none or it is current. The lease keeps review
    /// changes out while it is built.
    pub async fn refresh_export(&self, id: String) -> Result<Option<ExportResult>, String> {
        let this = self.clone();
        blocking(move || {
            let _lease = this.lease(&id, None)?;
            let job = this.open_job(&id)?;
            this.refresh_auto_export(&job)
        })
        .await
    }

    fn export_to(
        &self,
        job: &JobDir,
        out: &Path,
        options: Option<moru_runtime::ManualExportOptions>,
    ) -> Result<ExportResult, String> {
        let root = crate::locations::DirectoryGrant::capture(out)?;
        self.check_job_source(job)?;
        // Automatic exports get the default variants and, like manual ones,
        // appear as a whole folder or not at all, named for players. A rebuilt
        // automatic export keeps the folder name people may have opened.
        let previous = options.is_none().then(|| self.auto_folder(job)).flatten();
        // A translation applied to the instance is read as it was before.
        let _originals = self.lend_originals(job)?;
        let files = moru_runtime::export_job_with_options(
            job,
            root.checked()?,
            options.unwrap_or_default(),
            &self.export_name(job),
            previous.as_deref(),
        )?;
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
        // Four literals and one real translation leave six lines for the model.
        assert_eq!(partial.counts(), (1, 11, 1, 6));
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
        assert_eq!(untranslated.counts(), (1, 6, 0, 6));
        assert!(partial.estimate(&model).unwrap().0 > 0.0);
        assert_eq!(partial.estimate(&model), untranslated.estimate(&model));

        let translated = scan_lang(
            &json!({"gui.keep": "Find %s in JEI", "stat.energy": "FE"}),
            &json!({"gui.keep": "JEI에서 %s를 찾아요"}),
        );
        assert_eq!(translated.counts(), (1, 2, 1, 0));
        assert_eq!(translated.estimate(&model), Some((0.0, 0.0)));
    }
}

#[cfg(test)]
#[path = "jobs/privacy_tests.rs"]
mod privacy_tests;
