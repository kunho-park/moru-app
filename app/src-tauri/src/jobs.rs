use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moru_core::batching::{DEFAULT_BATCH_SIZE, DEFAULT_MAX_BATCH_CHARS};
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::{LangPair, store::is_locale};
use moru_core::scanner::{
    ControlledScanError, ModJar, ScanOptions, ScanProgress, ScanResult, Scanner, minecraft_version,
};
use moru_core::world::MapInfo;
use moru_translate::job::now_ms;
use moru_translate::model::fallback::ModelSwitch;
use moru_translate::review::{
    ManualEdit, RetranslateFailure, Review, ReviewBatch, ReviewFilter, ReviewPreview, ReviewRow,
    RowId, Withheld,
};
use moru_translate::scope::Unit;
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneEvent, LaneFile, LeftOut,
    Scope, Stats, TermMessage, TmMemory, TranslationModel, TransportPolicy,
};
use serde::Serialize;
use uuid::Uuid;

use crate::models::{is_chatgpt, is_local_provider};
use crate::prompts::{Lang, count, price, retranslate, usd};
use crate::review_actions::retranslate_chain;
use crate::{
    FolderPurpose, Job, Lease, Publication, Settings, Workbench, blocking, detail, lock, path_text,
};

mod auto;
mod budget;
#[cfg(test)]
pub(crate) mod fixtures;
mod hardcoded;
pub(crate) mod lock;
mod preparation;
mod previous;
mod removal;
mod scope;

pub use auto::AutoEvent;
pub(crate) use auto::{AutoResume, AutoView};
pub(crate) use hardcoded::{
    HardcodedView, short as hardcoded_short, utf16_prefix as hardcoded_utf16_prefix,
};
pub use previous::PreviousPreview;
pub use removal::JobDeletion;
pub(crate) use removal::sweep_deleted;
pub use scope::{JobScope, ScopePreview};
pub(crate) use scope::{LeftView, Scanned};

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
    #[serde(flatten)]
    estimate: StartEstimate,
    /// Mods whose classes hold display text no language file reaches.
    hardcoded: Vec<HardcodedView>,
    /// The whole pack by mod and kind; the numbers above are without what
    /// `scope` leaves out.
    units: Vec<Unit>,
    scope: Scope,
    left_out: LeftView,
    /// What a map holds, when one was scanned.
    map: Option<MapInfo>,
}

/// What the start row shows a new job with today's settings may cost: the
/// start question's figure ([`budget::RunModels::estimate`]), streamed and,
/// where the route has a batch endpoint, slow.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub(crate) struct StartEstimate {
    estimate_expected_usd: Option<f64>,
    estimate_conservative_usd: Option<f64>,
    slow_expected_usd: Option<f64>,
    slow_conservative_usd: Option<f64>,
    unpriced_api: bool,
    slow_unpriced_api: bool,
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
    /// What the files leave in the source language; none for an export read
    /// back later, when review may have moved on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) withheld: Option<Withheld>,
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
    /// The pack is published; its mod packs may still be uploading.
    Published {
        event: &'static str,
        publication: &'a Publication,
    },
}

/// A running retranslation, after its approval: first the id `cancel_job`
/// takes, then the rows settled so far after each slice, and each move its
/// model's chain made.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RetranslateEvent {
    Control { control_id: String },
    Progress { done: usize, total: usize },
    ModelSwitched(ModelSwitch),
}

type Emit<'a> = &'a (dyn for<'event> Fn(JobEvent<'event>) + Send + Sync);

#[derive(Default)]
pub(crate) struct Scan {
    /// What a job translates; `left` is what it leaves out.
    pub(crate) files: Vec<LaneFile>,
    pub(crate) left: Vec<LaneFile>,
    pub(crate) left_out: LeftOut,
    pub(crate) unsupported: Vec<String>,
    left_unsupported: Vec<String>,
    pub(crate) manual_review: Vec<String>,
    pub(crate) version: Option<String>,
    pub(crate) hardcoded: Vec<moru_core::jar::HardcodedMod>,
    /// The whole pack by mod and kind, and what a scope names its mods by.
    units: Vec<Unit>,
    mods: Vec<ModJar>,
    target: String,
    pub(crate) map: Option<MapInfo>,
    work: ScanWork,
}

/// The JSON around one line in a batch request, as an estimate counts it.
const LINE_FRAMING: usize = 12;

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
                        bytes += key.len() + text.len() + LINE_FRAMING;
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

    /// What this work may cost on `chain`, as a job's start question figures
    /// it ([`ScanWork::estimate_at`]): at the dearest of its models that bill
    /// money, each with the thinking its reasoning level in `settings` adds,
    /// since any of them may take every call. `None` when one of those has
    /// no flat rates, or when none bills money.
    fn estimate_chain(&self, chain: &[moru_llm::Model], settings: &Settings) -> Option<(f64, f64)> {
        let mut billed = chain
            .iter()
            .filter(|model| !is_local_provider(&model.provider) && !is_chatgpt(model))
            .peekable();
        billed.peek()?;
        billed.try_fold((0.0f64, 0.0f64), |(expected, conservative), model| {
            let id = format!("{}/{}", model.provider, model.id);
            let level = settings.model_efforts.get(&id).copied();
            let (more, most) = self.estimate_at(model, level)?;
            Some((expected.max(more), conservative.max(most)))
        })
    }
}

impl Scan {
    pub(crate) fn from_result(
        scan: &ScanResult,
        version: Option<String>,
        scope: Option<&Scope>,
    ) -> Self {
        Self::from_result_controlled(scan, version, scope, &|| false).expect("uninterrupted scan")
    }

    fn from_result_controlled(
        scan: &ScanResult,
        version: Option<String>,
        scope: Option<&Scope>,
        stop: &impl Fn() -> bool,
    ) -> Option<Self> {
        let (files, unsupported) =
            moru_translate::run::lane_files_controlled(scan, version.as_deref(), stop)?;
        let units = moru_translate::scope::units(scan, &files, stop)?;
        let manual_review = scan
            .manual_review()
            .map(|(path, note)| format!("{path}: {note}"))
            .collect();
        let mut scanned = Self {
            files,
            unsupported,
            manual_review,
            version,
            hardcoded: scan.hardcoded.clone(),
            units,
            mods: scan.mods.clone(),
            target: scan.target_locale.clone(),
            map: scan.map.clone(),
            ..Self::default()
        };
        scanned.rescope(scope);
        Some(scanned)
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
#[derive(Clone, Default)]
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
    /// Whether a run of `job` curates: it asks for curation and has not
    /// saved its glossary yet.
    pub(crate) fn curates(job: &JobDir) -> bool {
        job.record.options.curate_terms && !job.dir.join("glossary.json").exists()
    }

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

    /// The term calls a run of a job with `options`, translating with
    /// `model`, may make: curation while `curates`, the questions the
    /// options allow, at the term model `resolve` finds when it is another
    /// one. The start row and the run's approval count them alike.
    pub(crate) fn for_job(
        scan: &Scan,
        target: &str,
        options: &JobOptions,
        model: &str,
        curates: bool,
        resolve: impl Fn(&str) -> Result<moru_llm::Model, String>,
        stop: impl FnMut() -> bool,
    ) -> Result<Option<TermWork>, String> {
        let Some(mut terms) = TermWork::of(scan, target, curates, options.term_questions, stop)
        else {
            return Ok(None);
        };
        if let Some(id) = options.terms_model.as_ref().filter(|id| *id != model) {
            terms.model = Some(resolve(id)?);
            terms.effort = options.terms_effort;
        }
        Ok(Some(terms))
    }

    /// Expected: one call per chunk. Conservative: every chunk asked three
    /// times and every answer call made. Each call answers with `thinking`
    /// more tokens, what its model's reasoning level adds. At `rates` per
    /// million tokens.
    pub(crate) fn cost(&self, rates: &moru_llm::catalog::TokenCost, thinking: u64) -> (f64, f64) {
        // Tokens per call: the schema-heavy curation prompt with 50
        // candidates and up to 50 rules back; 20 questions and their picks.
        let cost = |calls: f64, input: f64, output: f64| {
            let output = output + thinking as f64;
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
    /// The translation model's, in order, each at its reasoning level.
    pub(crate) translate: Vec<(moru_llm::Model, Option<moru_llm::Effort>)>,
    /// The term model's own, when it is not the translation model.
    pub(crate) terms: Vec<(moru_llm::Model, Option<moru_llm::Effort>)>,
}

impl RunFallbacks {
    fn resolve(wb: &Workbench, options: &JobOptions, terms: &TermWork) -> Self {
        let chain = |frozen: &[moru_translate::job::Fallback]| {
            frozen
                .iter()
                .filter_map(|item| Some((wb.resolve_model(&item.model).ok()?, item.effort)))
                .collect()
        };
        Self {
            translate: chain(&options.fallbacks),
            terms: if terms.model.is_some() {
                chain(&options.terms_fallbacks)
            } else {
                Vec::new()
            },
        }
    }

    fn local(&self) -> bool {
        self.translate
            .iter()
            .chain(&self.terms)
            .all(|(model, _)| is_local_provider(&model.provider))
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
            .map(|(model, _)| {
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
                .scan_current(&selection.path, &pair, None, None, &|_| {})?
                .expect("uninterrupted scan");
            let (scanned, scope) = this.keep_scanned(selection.path.clone(), pair.clone(), scan);
            let scan = &scanned.scan;
            let (files, entries, existing, pending) = scan.counts();
            let summary = ScanSummary {
                folder: path_text(&selection.path),
                source: pair.source.clone(),
                target: pair.target.clone(),
                files,
                entries,
                existing,
                pending,
                unsupported: scan.unsupported.clone(),
                minecraft_version: scan.version.clone(),
                manual_review: scan.manual_review.clone(),
                estimate: this.start_estimate(scan, &pair),
                hardcoded: hardcoded::views(&scan.hardcoded),
                units: scan.units.clone(),
                left_out: (&scan.left_out).into(),
                scope,
                map: scan.map.clone(),
            };
            *lock(&this.0.scanned) = Some(scanned);
            Ok(summary)
        })
        .await
    }

    /// The start row's [`StartEstimate`] for `scan`: what the start question
    /// of a new job with today's settings will show, the term calls it
    /// would make included.
    pub(crate) fn start_estimate(&self, scan: &Scan, pair: &LangPair) -> StartEstimate {
        let settings = self.settings();
        let Ok(model) = self.resolve_model(&settings.translate_model) else {
            return StartEstimate::default();
        };
        // The options `start_job` gives a new job, read as its approval reads
        // them; a new job has no glossary yet, so it curates if it may.
        let options = preparation::new_job_options(&settings, Some(false));
        let Ok(Some(terms)) = TermWork::for_job(
            scan,
            &pair.target,
            &options,
            &settings.translate_model,
            options.curate_terms,
            |id| self.resolve_model(id),
            || false,
        ) else {
            return StartEstimate::default();
        };
        let fallbacks = RunFallbacks::resolve(self, &options, &terms);
        let streamed = budget::RunModels::of_job(&model, &options, pair, &terms, &fallbacks);
        // Slow figures only where the route has a batch endpoint.
        let (slow, slow_unpriced_api) =
            budget::Slow::of(&model, pair).map_or((None, false), |slow| {
                let models = budget::RunModels {
                    slow: Some(slow),
                    ..streamed
                };
                let (amount, unknown) = models.quote(&scan.work);
                (amount, unknown.is_some())
            });
        let (streamed, unknown) = streamed.quote(&scan.work);
        StartEstimate {
            estimate_expected_usd: streamed.map(|pair| pair.0),
            estimate_conservative_usd: streamed.map(|pair| pair.1),
            slow_expected_usd: slow.map(|pair| pair.0),
            slow_conservative_usd: slow.map(|pair| pair.1),
            unpriced_api: unknown.is_some(),
            slow_unpriced_api,
        }
    }

    pub(crate) fn scan_current(
        &self,
        folder: &Path,
        pair: &LangPair,
        scope: Option<&Scope>,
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
            scope,
            &stop,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn approve_run(
        &self,
        pair: &LangPair,
        place: &str,
        model: &moru_llm::Model,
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
        let lang = Lang::of(&settings.ui_locale);
        if let (Some(model), Some(limit)) =
            (&budget.unpriced_model, settings.translation.budget_usd)
        {
            let cap = usd(f64::from(limit));
            return Err(match lang {
                Lang::Ko => format!(
                    "{model}의 API 단가를 몰라 {cap} 상한을 적용할 수 없어요. 단가가 있는 모델을 쓰거나, ‘견적만큼’에서 총비용 상한 없이 진행할지 확인해 주세요."
                ),
                Lang::En => format!(
                    "The API price for {model} is unknown, so the {cap} cap cannot be enforced. Use a priced model or choose ‘As estimated’ to approve a run without a total cap."
                ),
                Lang::Ja => format!(
                    "{model} の API 単価が不明なため、上限 {cap} を適用できません。単価が判明しているモデルを使うか、「見積もりどおり」で総額の上限なしの実行を確認してください。"
                ),
                Lang::Zh => format!(
                    "{model} 的 API 单价未知，无法执行 {cap} 的上限。请使用单价已知的模型，或选择“按估算”后确认不设总额上限。"
                ),
            });
        }
        // Only spending or publishing asks: local models kept private start at once.
        let term_model = terms.model.as_ref().unwrap_or(model);
        let calls = terms.chunks + terms.answers;
        if budget.unpriced_model.is_none()
            && is_local_provider(&model.provider)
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
        let question = match (lang, budget.unpriced_model.is_some()) {
            (Lang::Ko, true) => format!("총비용 상한 없이 {lines}줄을 번역할까요?"),
            (Lang::En, true) => format!("Translate {lines} lines without a total spending cap?"),
            (Lang::Ja, true) => format!("総額の上限なしで {lines} 行を翻訳しますか？"),
            (Lang::Zh, true) => format!("不设总费用上限，翻译 {lines} 行吗？"),
            (Lang::Ko, false) => format!("{name} 모델로 {lines}줄을 번역할까요?"),
            (Lang::En, false) => format!("Translate {lines} lines with {name}?"),
            (Lang::Ja, false) => format!("{name} で {lines} 行を翻訳しますか？"),
            (Lang::Zh, false) => format!("使用 {name} 翻译 {lines} 行吗？"),
        };
        let mut counts = match lang {
            // A map's lines are in lists of its own making, not in files.
            _ if scan.map.is_some() => format!("{place} · {pair}"),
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
        if scan.left_out.lines > 0 {
            let left = count(scan.left_out.lines);
            counts.push_str(&match lang {
                Lang::Ko => format!(" · 뺀 줄 {left}"),
                Lang::En => format!(" · {left} lines left out"),
                Lang::Ja => format!(" · 除外 {left} 行"),
                Lang::Zh => format!(" · 排除 {left} 行"),
            });
        }
        // The figure the start row and the budget pause card show, from the
        // same function; the price where it has none (the card has no flat
        // rates).
        let mut cost = match budget.estimate {
            Some((expected, conservative)) => {
                format!("≈ {} – {}", usd(expected), usd(conservative))
            }
            // Slow mode's lane calls bill at the batch card.
            None if slow => price(
                lang,
                &moru_llm::Model {
                    cost: moru_llm::batch::batch_cost(model),
                    ..model.clone()
                },
            ),
            None => price(lang, model),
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
    /// a time through the retranslation's chain ([`retranslate_chain`]).
    /// Each slice has its own deadline and reports progress; a cancel, or a
    /// provider that stopped answering, keeps the finished slices and sends
    /// nothing more.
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
        // The chain as the settings have it now, each model at its
        // reasoning level then.
        let settings = self.settings();
        let (role, chain) = retranslate_chain(&settings, &job.record);
        let chain = self.resolve_chain(&chain)?;
        self.approve_retranslate(&job, &chain, &rows, &settings)
            .await?;
        // Each model connects when the chain first calls it.
        let model = self.lazy_chain(role, chain, &settings);
        let moved = || {
            for switch in model.take_switches() {
                emit(RetranslateEvent::ModelSwitched(switch));
            }
        };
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
            moved();
            emit(RetranslateEvent::Progress { done: sent, total });
            // A spent quota or a lost connection fails every later slice too.
            if answer.stopped.is_some() {
                unsent = answer.stopped;
                break;
            }
        }
        // A move the slice that was stopped or timed out made.
        moved();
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

    /// Before a paid retranslation of `rows` on `chain`, one question: the
    /// lines, what they may cost at the dearest of its models and each
    /// fallback with its price. A chain on this computer goes without
    /// asking.
    pub(crate) async fn approve_retranslate(
        &self,
        job: &JobDir,
        chain: &[moru_llm::Model],
        rows: &[RowId],
        settings: &Settings,
    ) -> Result<(), String> {
        if chain.iter().all(|model| is_local_provider(&model.provider)) {
            return Ok(());
        }
        let calls = Review::new(job).retranslate_calls(rows).map_err(detail)?;
        let work = ScanWork {
            pending: calls.rows,
            batches: calls.batches,
            bytes: calls.bytes + calls.rows * LINE_FRAMING,
            ..ScanWork::default()
        };
        let lang = Lang::of(&settings.ui_locale);
        let cost = match work.estimate_chain(chain, settings) {
            Some((expected, conservative)) => {
                format!("≈ {} – {}", usd(expected), usd(conservative))
            }
            None => price(lang, &chain[0]),
        };
        let (title, message) = retranslate(lang, chain, rows.len(), &cost);
        self.approve(title, message).await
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
            // A desktop moved to another drive is a link to the person's folder.
            let out = out
                .canonicalize()
                .map_err(|error| detail(moru_core::cause::at(out.display(), error)))?;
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
            Err(e) => return Err(detail(moru_core::cause::at(out.display(), e))),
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
        let exported = moru_runtime::export_job_with_options(
            job,
            root.checked()?,
            options.unwrap_or_default(),
            &self.export_name(job),
            previous.as_deref(),
        )?;
        let mut result = self.finish_export(job, &root, exported.files, options.is_some())?;
        result.withheld = Some(exported.withheld);
        Ok(result)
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
        return Err(if scan.left.is_empty() {
            "No supported source entries were found for this language pair.".into()
        } else {
            "Everything in this pack is left out of the translation.".into()
        });
    }
    Ok(())
}

pub(crate) fn check_source(path: &Path) -> Result<(), String> {
    // A folder, or the zip of a map.
    if moru_cli::desktop_inputs::source(path)? != path {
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

    use super::{Scan, ScanWork, Scanner, Settings, fs};

    fn scan_lang(source: &Value, target: &Value) -> Scan {
        let root = tempfile::tempdir().unwrap();
        let lang = root.path().join("kubejs/assets/example/lang");
        fs::create_dir_all(&lang).unwrap();
        fs::write(lang.join("en_us.json"), source.to_string()).unwrap();
        fs::write(lang.join("ko_kr.json"), target.to_string()).unwrap();
        let result = Scanner::new("en_us", "ko_kr", &[])
            .scan(root.path())
            .unwrap();
        Scan::from_result(&result, None, None)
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

    #[test]
    fn a_chain_is_estimated_at_its_dearest_model_that_bills_money() {
        let priced = |provider: &str, id: &str, input: f64, output: f64| {
            let mut model =
                moru_llm::Model::unlisted(provider, id, moru_llm::Protocol::OpenAiCompletions, "");
            model.cost.rates.input = input;
            model.cost.rates.output = output;
            model
        };
        let work = ScanWork {
            pending: 6,
            batches: 2,
            bytes: 600,
            ..ScanWork::default()
        };
        let cheap = priced("deepseek", "flash", 0.3, 1.2);
        let dear = priced("anthropic", "sonnet", 3.0, 15.0);
        let plan = priced("chatgpt", "gpt-5.5", 0.0, 0.0);
        let none = Settings::default();
        let chain = [cheap.clone(), dear.clone()];
        assert_eq!(work.estimate_chain(&chain, &none), work.estimate(&dear));
        assert!(work.estimate(&dear) > work.estimate(&cheap));
        // A plan bills nothing per call: its paid fallback is the most.
        let chain = [plan.clone(), cheap.clone()];
        assert_eq!(work.estimate_chain(&chain, &none), work.estimate(&cheap));
        // No figure when a paid model has no list price or nothing bills
        // money: the question shows the model's price instead.
        let unpriced = priced("dashscope", "qwen-plus", 0.0, 0.0);
        assert_eq!(work.estimate_chain(&[cheap.clone(), unpriced], &none), None);
        assert_eq!(work.estimate_chain(&[plan], &none), None);
        // A reasoning level counts what it thinks on each call the figure
        // counts: Claude Haiku 4.5 at High, 16,384 tokens at its $5 output.
        let haiku = moru_llm::catalog()
            .model("anthropic", "claude-haiku-4-5")
            .unwrap()
            .clone();
        let mut thinking = Settings::default();
        thinking
            .model_efforts
            .insert("anthropic/claude-haiku-4-5".into(), moru_llm::Effort::High);
        let (low, high) = work.estimate(&haiku).unwrap();
        let (more_low, more_high) = work.estimate_chain(&[cheap, haiku], &thinking).unwrap();
        let call = work.batches as f64 * 16_384.0 * 5.0 / 1e6;
        assert!((more_low - low - call).abs() < 1e-9);
        assert!((more_high - high - 3.0 * call).abs() < 1e-9);
    }
}

#[cfg(test)]
#[path = "jobs/map_tests.rs"]
mod map_tests;
#[cfg(test)]
#[path = "jobs/privacy_tests.rs"]
mod privacy_tests;
