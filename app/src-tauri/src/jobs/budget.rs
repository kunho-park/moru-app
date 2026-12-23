//! The cap a paid run holds to ([`moru_translate::budget`]): the number its
//! approval shows, and what is left once the budget pauses the job.

use moru_core::glossary::LangPair;
use moru_core::parsers::Entries;
use moru_llm::catalog::{ModelCost, TokenCost};
use moru_llm::{Effort, Model, Request};
use moru_translate::job::{CheckpointState, source_digest};
use moru_translate::previous::Previous;
use moru_translate::prompt::{Messages, Prompts, Tier, TranslateInputs};
use moru_translate::review::Review;
use moru_translate::terms::{LedgerOrigin, MAX_RECONCILE_ROWS};
use moru_translate::{Budget, JobBudget, JobControl, JobDir, JobOptions, PauseReason};
use std::borrow::Cow;

use super::{RunFallbacks, Scan, ScanWork, TermWork};
use crate::models::{free_api, is_chatgpt, is_local_provider, rated};
use crate::prompts::{Lang, usd};

/// The rates a run's calls bill at `cost` at most, as every hold prices
/// them: its card in force, never off-peak, and its long-context tier only
/// when the largest call's prompt ([`CALL_PROMPT_TOKENS`]) reaches it. The
/// cap, the start row and the confirm all price from here.
fn call_rates(cost: &ModelCost) -> TokenCost {
    moru_llm::cost::call_token_cost(cost, CALL_PROMPT_TOKENS, None)
}

/// `model`'s rates at `cost`, its own card or its batch card, for a figure
/// ([`call_rates`]): none without a price, with a card that changes with
/// the time of day, or when the largest call reaches its long-context tier.
fn flat(model: &Model, cost: &ModelCost) -> Option<TokenCost> {
    let rates = call_rates(cost);
    let below_tier = rates == moru_llm::cost::call_token_cost(cost, 0, None);
    (rated(model) && cost.time_based.is_none() && below_tier).then_some(rates)
}

/// A metered API route for which the app has a rate card.
fn priced_api(model: &Model) -> bool {
    rated(model) && !is_local_provider(&model.provider) && !is_chatgpt(model)
}

/// The request every call of a run makes to `model` (`model::request`):
/// the answer budget its output cap starts from.
fn call(model: &Model) -> Request {
    let messages = Messages {
        system: String::new(),
        user: String::new(),
    };
    moru_translate::model::request(&format!("{}/{}", model.provider, model.id), &messages, "")
}

/// The output tokens one call to `model` at `effort` may bill, thinking
/// included ([`moru_llm::client::output_tokens`], what its hold counts);
/// none for a call that cannot be built, which never goes out.
fn call_output(model: &Model, effort: Option<Effort>) -> u64 {
    moru_llm::client::output_tokens(model, effort, &call(model)).unwrap_or(0)
}

/// What the reasoning level `effort` adds to each call to `model`
/// ([`moru_llm::client::thinking_tokens`]): the level's budget where the
/// protocol raises the answer's cap for thinking, none where thinking
/// stays inside it, or without a level.
fn thinking(model: &Model, effort: Option<Effort>) -> u64 {
    effort.map_or(0, |level| {
        moru_llm::client::thinking_tokens(model, level, &call(model))
    })
}

impl ScanWork {
    /// [`ScanWork::priced`] as slow mode's batch requests at the batch
    /// `rates`. A batch item may miss the prompt cache (HARNESS §5-8), so
    /// each pays its whole prompt, the `instructions` bytes of compiled
    /// instructions included, and the conservative figure writes it at the
    /// dearer cache-write rate. Each request thinks `thinking` tokens.
    fn batched(&self, rates: &TokenCost, instructions: usize, thinking: u64) -> (f64, f64) {
        self.priced(
            rates,
            rates.input.max(rates.cache_write),
            instructions,
            thinking,
        )
    }

    /// Expected with prompts at `rates`, conservative with them at
    /// `dearest_input`; each batch's prompt adds `instructions` bytes and
    /// each call `thinking` tokens of output. Expected sends every batch
    /// once, conservative three times.
    fn priced(
        &self,
        rates: &TokenCost,
        dearest_input: f64,
        instructions: usize,
        thinking: u64,
    ) -> (f64, f64) {
        if self.batches == 0 {
            return (0.0, 0.0);
        }
        let batches = self.batches as f64;
        let cost = |overhead: f64, bytes_per_token: f64, refine: f64, input_rate: f64| {
            let answers = self.bytes as f64 / bytes_per_token;
            let prompt = overhead + instructions as f64 / bytes_per_token;
            let input = batches * prompt + answers;
            let output = answers + batches * thinking as f64;
            refine * (input * input_rate + output * rates.output) / 1_000_000.0
        };
        (
            cost(1800., 3.5, 1.0, rates.input),
            cost(3200., 1.75, 3.0, dearest_input),
        )
    }

    /// Expected and conservative cost at `model`'s flat rates
    /// ([`ScanWork::priced`]); `None` when its card has none.
    pub(super) fn estimate(&self, model: &Model) -> Option<(f64, f64)> {
        self.estimate_at(model, None)
    }

    /// [`ScanWork::estimate`] with each call thinking what `effort` adds on
    /// `model` ([`thinking`]).
    pub(super) fn estimate_at(&self, model: &Model, effort: Option<Effort>) -> Option<(f64, f64)> {
        if self.batches == 0 {
            return Some((0.0, 0.0));
        }
        let rates = flat(model, &model.cost)?;
        Some(self.priced(&rates, rates.input, 0, thinking(model, effort)))
    }
}

impl Scan {
    /// The lines a run of `job` still sends: what an earlier version's
    /// translation keeps, what review settled and what the job's journal
    /// already paid for need no model.
    pub(super) fn rest(
        &self,
        job: &JobDir,
        previous: &Previous,
        journal: Option<&CheckpointState>,
    ) -> ScanWork {
        let target = &job.record.target;
        let held = Review::new(job).held().unwrap_or_default();
        ScanWork::of_kept(&self.files, target, &|| false, |file, key, text| {
            previous.get(file, key, text).is_some()
                || held.contains(file, key, text)
                || journal.is_some_and(|state| {
                    !state.entries.is_empty()
                        && state.matches(file, key, &source_digest(text)).is_some()
                })
        })
        .expect("never stopped")
    }
}

/// What a paid run asks to spend and what the job spent before it.
pub(crate) struct RunBudget {
    /// The lines the run still sends to the model.
    pub(crate) work: ScanWork,
    /// What the confirm shows the run may cost: [`RunModels::estimate`].
    pub(crate) estimate: Option<(f64, f64)>,
    /// What the job's journal says its calls cost so far.
    pub(crate) spent: f64,
    /// First reachable API model whose charges cannot be calculated.
    pub(super) unpriced_model: Option<String>,
    /// Caps only the models with rate cards; not a total cap when `unpriced_model` is set.
    pub(crate) cap: Option<f64>,
}

impl RunBudget {
    /// The confirm's budget numbers, after the estimate: the cap, and what
    /// the job already spent when it spent anything.
    pub(crate) fn words(&self, lang: Lang) -> Option<String> {
        if let Some(model) = &self.unpriced_model {
            let unknown = lang.pick(["단가 미확인", "Price unknown", "単価不明", "单价未知"]);
            return Some(match self.cap {
                Some(cap) => {
                    let label = lang.pick([
                        "단가 확인 모델만 상한",
                        "Priced models only, cap",
                        "単価が判明したモデルのみ上限",
                        "仅已知单价的模型限额",
                    ]);
                    format!("{unknown}: {model} · {label} {}", usd(cap))
                }
                None => format!("{unknown}: {model}"),
            });
        }
        let cap = usd(self.cap?);
        Some(if self.spent > 0.0 {
            let spent = usd(self.spent);
            match lang {
                Lang::Ko => format!("지출 {spent} · 상한 {cap}"),
                Lang::En => format!("Spent {spent} · Cap {cap}"),
                Lang::Ja => format!("支出 {spent} · 上限 {cap}"),
                Lang::Zh => format!("已花费 {spent} · 上限 {cap}"),
            }
        } else {
            match lang {
                Lang::Ko => format!("상한 {cap}"),
                Lang::En => format!("Cap {cap}"),
                Lang::Ja => format!("上限 {cap}"),
                Lang::Zh => format!("上限 {cap}"),
            }
        })
    }

    /// The budget the run's calls hold to.
    pub(crate) fn budget(&self) -> Budget {
        Budget::new(self.cap, self.spent)
    }
}

/// Slow mode (HARNESS §5-8): the lane's calls go out as batch requests to
/// the translation model's batch endpoint, at its batch card
/// ([`moru_llm::batch::batch_cost`]), the card the driver's holds use too.
#[derive(Clone, Copy)]
pub(crate) struct Slow {
    /// The compiled instructions every request repeats, in bytes.
    instructions: usize,
}

impl Slow {
    /// Slow mode for `model` translating `pair`; `None` where its route has
    /// no batch endpoint, so the run streams.
    pub(crate) fn of(model: &Model, pair: &LangPair) -> Option<Slow> {
        moru_llm::batch::Route::of(model)?;
        let tier = Tier::of_model(&format!("{}/{}", model.provider, model.id));
        // The system message carries the instructions, whatever the inputs.
        let messages = Prompts::new(tier, &pair.source, &pair.target).translate(&TranslateInputs {
            source_lang: &pair.source,
            target_lang: &pair.target,
            context: "",
            glossary: "",
            style_directives: "",
            entries: &Entries::new(),
        });
        Some(Slow {
            instructions: messages.system.len(),
        })
    }
}

/// The run's models and how their calls go: the translation chain, then
/// the term chain when the term model is another one.
#[derive(Clone, Copy)]
pub(crate) struct RunModels<'a> {
    pub(crate) translate: &'a Model,
    /// The translation model's reasoning level.
    pub(crate) effort: Option<Effort>,
    pub(crate) terms: &'a TermWork,
    pub(crate) fallbacks: &'a RunFallbacks,
    /// The lane's calls go slow; `None` streams them.
    pub(crate) slow: Option<Slow>,
}

impl<'a> RunModels<'a> {
    /// A run of a job with `options`: `translate` translating `pair`, the
    /// term calls and the stand-ins its chains may move to.
    pub(crate) fn of_job(
        translate: &'a Model,
        options: &JobOptions,
        pair: &LangPair,
        terms: &'a TermWork,
        fallbacks: &'a RunFallbacks,
    ) -> RunModels<'a> {
        RunModels {
            translate,
            effort: options.reasoning_effort,
            terms,
            fallbacks,
            // Slow only where the route has a batch endpoint.
            slow: options.slow.then(|| Slow::of(translate, pair)).flatten(),
        }
    }
}

/// A model a run's calls may bill, at its reasoning level and the card it
/// bills them at.
struct Billed<'a> {
    model: &'a Model,
    effort: Option<Effort>,
    card: Cow<'a, ModelCost>,
}

impl Billed<'_> {
    /// What its level adds to each call: [`thinking`].
    fn thinking(&self) -> u64 {
        thinking(self.model, self.effort)
    }

    /// The most one call can hold ([`moru_llm::cost::ceiling_usd`], as
    /// every hold is): the largest request a batch makes and the whole
    /// output the call may bill.
    fn largest(&self) -> f64 {
        let output = call_output(self.model, self.effort);
        moru_llm::cost::ceiling_usd(&self.card, CALL_PROMPT_TOKENS, output, false, None)
    }
}

/// The largest expected and the largest conservative figure of `costs`.
fn most(costs: impl Iterator<Item = (f64, f64)>) -> (f64, f64) {
    costs.fold((0.0, 0.0), |(expected, conservative), (more, most)| {
        (f64::max(expected, more), f64::max(conservative, most))
    })
}

impl RunModels<'_> {
    /// The translation chain, each model at its reasoning level.
    fn translate_chain(&self) -> impl Iterator<Item = (&Model, Option<Effort>)> {
        std::iter::once((self.translate, self.effort)).chain(
            self.fallbacks
                .translate
                .iter()
                .map(|(model, effort)| (model, *effort)),
        )
    }

    /// The chain the term calls go through: the translation model's when
    /// the term model is the same. Term calls stream in slow mode too.
    fn term_chain(&self) -> impl Iterator<Item = (&Model, Option<Effort>)> {
        let (primary, effort, fallbacks) = match &self.terms.model {
            Some(model) => (model, self.terms.effort, &self.fallbacks.terms),
            None => (self.translate, self.effort, &self.fallbacks.translate),
        };
        std::iter::once((primary, effort)).chain(fallbacks.iter().map(|(m, e)| (m, *e)))
    }

    /// Whether the run makes any term call.
    fn term_calls(&self) -> bool {
        self.terms.chunks + self.terms.answers > 0
    }

    /// Batches use only the primary; term calls still stream through their own chain.
    fn active_models(&self) -> impl Iterator<Item = &Model> {
        let fallbacks = if self.slow.is_some() {
            &[][..]
        } else {
            self.fallbacks.translate.as_slice()
        };
        std::iter::once(self.translate)
            .chain(fallbacks.iter().map(|(model, _)| model))
            .chain(
                self.term_calls()
                    .then(|| self.term_chain())
                    .into_iter()
                    .flatten()
                    .map(|(model, _)| model),
            )
    }

    fn unpriced_api(&self) -> Option<&Model> {
        self.active_models().find(|model| {
            !is_local_provider(&model.provider)
                && !is_chatgpt(model)
                && !rated(model)
                && !free_api(model)
        })
    }

    /// The models the lane's calls may bill, paid ones only: in slow mode
    /// the translation model at its batch card alone, since a batch never
    /// moves to another model.
    fn lane_billed(&self) -> Box<dyn Iterator<Item = Billed<'_>> + '_> {
        match self.slow {
            Some(_) => Box::new(
                std::iter::once(self.translate)
                    .filter(|model| priced_api(model))
                    .map(|model| Billed {
                        model,
                        effort: self.effort,
                        card: Cow::Owned(moru_llm::batch::batch_cost(model)),
                    }),
            ),
            None => Box::new(
                self.translate_chain()
                    .filter(|(model, _)| priced_api(model))
                    .map(|(model, effort)| Billed {
                        model,
                        effort,
                        card: Cow::Borrowed(&model.cost),
                    }),
            ),
        }
    }

    /// The models the term calls may bill, paid ones only; none when the
    /// run makes no term call.
    fn term_billed(&self) -> impl Iterator<Item = Billed<'_>> {
        let calls = self.term_calls();
        self.term_chain()
            .filter(move |(model, _)| calls && priced_api(model))
            .map(|(model, effort)| Billed {
                model,
                effort,
                card: Cow::Borrowed(&model.cost),
            })
    }

    /// `work` as the lane sends it, at `rates`, each call thinking
    /// `thinking` tokens.
    fn lane(&self, work: &ScanWork, rates: &TokenCost, thinking: u64) -> (f64, f64) {
        match self.slow {
            Some(slow) => work.batched(rates, slow.instructions, thinking),
            None => work.priced(rates, rates.input, 0, thinking),
        }
    }

    /// What a paid run is shown to cost: `work` at the translation model —
    /// as batch requests at its batch card in slow mode — and the term calls
    /// at the term model, each call with the thinking its model's reasoning
    /// level adds. The start row, the start and resume questions and the
    /// budget pause card all show this. `None` without flat token rates.
    pub(crate) fn estimate(&self, work: &ScanWork) -> Option<(f64, f64)> {
        self.quote(work).0
    }

    pub(super) fn quote(&self, work: &ScanWork) -> (Option<(f64, f64)>, Option<&Model>) {
        if let Some(unknown) = self.unpriced_api() {
            return (None, Some(unknown));
        }
        (self.primary_estimate(work), None)
    }

    fn primary_estimate(&self, work: &ScanWork) -> Option<(f64, f64)> {
        let lane = if work.batches == 0 {
            (0.0, 0.0)
        } else {
            let card = match self.slow {
                Some(_) => Cow::Owned(moru_llm::batch::batch_cost(self.translate)),
                None => Cow::Borrowed(&self.translate.cost),
            };
            let rates = flat(self.translate, &card)?;
            self.lane(work, &rates, thinking(self.translate, self.effort))
        };
        let terms = if !self.term_calls() {
            (0.0, 0.0)
        } else {
            let (model, effort) = match &self.terms.model {
                Some(model) => (model, self.terms.effort),
                None => (self.translate, self.effort),
            };
            self.terms
                .cost(&flat(model, &model.cost)?, thinking(model, effort))
        };
        Some((lane.0 + terms.0, lane.1 + terms.1))
    }

    /// Expected and conservative cost of `work` and the term calls, each at
    /// the dearest model that may bill it, with the thinking that model's
    /// level adds: any model of a chain may serve every call.
    pub(crate) fn cost(&self, work: &ScanWork) -> (f64, f64) {
        let (lane, terms) = (self.lane_cost(work), self.term_cost());
        (lane.0 + terms.0, lane.1 + terms.1)
    }

    /// The lane's part of [`RunModels::cost`].
    fn lane_cost(&self, work: &ScanWork) -> (f64, f64) {
        if work.batches == 0 {
            return (0.0, 0.0);
        }
        most(
            self.lane_billed()
                .map(|billed| self.lane(work, &call_rates(&billed.card), billed.thinking())),
        )
    }

    /// The term calls' part of [`RunModels::cost`].
    fn term_cost(&self) -> (f64, f64) {
        most(self.term_billed().map(|billed| {
            self.terms
                .cost(&call_rates(&billed.card), billed.thinking())
        }))
    }

    /// The waves after the main one, each call at the conservative figure
    /// of one of `job`'s batches (the cap's floor leaves room for a larger
    /// call): unchanged-copy retries, a tenth of `rest`'s batches at most
    /// by v1's rates, and, when the run `reconciles`, the reconcile rows —
    /// at most [`MAX_RECONCILE_ROWS`], never more than `job` has — in
    /// batches of `batch_size`.
    fn tail(&self, job: &ScanWork, rest: &ScanWork, batch_size: usize, reconciles: bool) -> f64 {
        let reconcile = if reconciles {
            MAX_RECONCILE_ROWS
                .min(job.pending)
                .div_ceil(batch_size.max(1))
        } else {
            0
        };
        let calls = rest.batches.div_ceil(10) + reconcile;
        if calls == 0 || job.batches == 0 {
            return 0.0;
        }
        calls as f64 * self.lane_cost(job).1 / job.batches as f64
    }

    /// What 견적만큼 holds a run to above what was spent: the conservative
    /// cost of `rest` and the term calls, and [`RunModels::tail`].
    fn rest_usd(
        &self,
        job: &ScanWork,
        rest: &ScanWork,
        batch_size: usize,
        reconciles: bool,
    ) -> f64 {
        self.cost(rest).1 + self.tail(job, rest, batch_size, reconciles)
    }

    /// The most one call of the run can hold, at any model of either chain
    /// at its level: in slow mode a lane call is one batch request's hold.
    pub(crate) fn largest_call(&self) -> f64 {
        self.lane_billed()
            .chain(self.term_billed())
            .map(|billed| billed.largest())
            .fold(0.0, f64::max)
    }
}

/// Whether a run of `job` may reach the reconcile wave, which needs a
/// ledger to check rows against: its term questions or curation decide
/// terms, or its `journal` holds decisions already. Label rules are none.
fn may_reconcile(job: &JobDir, terms: &TermWork, journal: Option<&CheckpointState>) -> bool {
    job.record.options.term_questions
        || terms.chunks > 0
        || journal.is_some_and(|state| {
            state
                .terms(&LangPair::new(&job.record.source, &job.record.target))
                .ledger
                .entries()
                .any(|entry| entry.origin != LedgerOrigin::Rule)
        })
}

/// The cap a run approves: 견적만큼 (`setting` `None`) holds the job to what it
/// spent plus the conservative estimate of what is left; 직접 to the
/// person's amount while it is above what was spent — after a budget pause
/// only when it also covers the rest. Never below what was spent plus
/// `floor`, what the holds a resume takes again and its next call may
/// hold, or that call could never go out. In whole cents, so the confirm,
/// the job's record and the calls all hold to the same amount.
pub(crate) fn cap(setting: Option<u32>, spent: f64, rest: f64, reached: bool, floor: f64) -> f64 {
    let wanted = match setting.map(f64::from) {
        Some(usd) if usd > spent && (!reached || usd >= spent + rest) => usd,
        _ => spent + rest,
    };
    cents_up(wanted.max(spent + floor))
}

/// `usd` up to the next whole cent; float noise below a millionth of a cent
/// never adds one.
fn cents_up(usd: f64) -> f64 {
    if usd.is_nan() || usd <= 0.0 {
        return 0.0;
    }
    (usd * 100.0 - 1e-6).ceil() / 100.0
}

/// The largest request a translation batch makes: the longest compiled
/// instructions (Korean, about 44 KB) and a full batch of 8,000 characters
/// at up to 3 bytes each, with room for its glossary.
const CALL_PROMPT_TOKENS: u64 = 80_000;

/// What a run asks to spend: the rest of `scan` after `previous` and the
/// job's journal, what it is shown to cost, and the cap for every model it
/// may bill.
pub(crate) fn run_budget(
    job: &JobDir,
    scan: &Scan,
    previous: &Previous,
    models: &RunModels<'_>,
    setting: Option<u32>,
) -> RunBudget {
    let journal = job
        .checkpoint
        .exists()
        .then(|| job.checkpoint.load())
        .flatten();
    let work = scan.rest(job, previous, journal.as_ref());
    let spent = journal.as_ref().map_or(0.0, |state| state.usage.cost);
    let cap = models.active_models().any(priced_api).then(|| {
        let kept = job.budget();
        let reached = kept.is_some_and(|budget| budget.reached);
        let reconciles = may_reconcile(job, models.terms, journal.as_ref());
        let batch_size = job.record.options.batch_size;
        let rest = models.rest_usd(&scan.work, &work, batch_size, reconciles);
        // Room above what was spent for the slow batches a resume holds
        // again, and for its first call: the largest one, or the one the
        // budget refused when that was larger.
        let open = journal.as_ref().map_or(0.0, CheckpointState::open_hold_usd);
        let call = models
            .largest_call()
            .max(kept.and_then(|budget| budget.refused_usd).unwrap_or(0.0));
        cap(setting, spent, rest, reached, open + call)
    });
    let (estimate, unpriced) = models.quote(&work);
    RunBudget {
        estimate,
        unpriced_model: unpriced.map(|model| format!("{}/{}", model.provider, model.id)),
        work,
        spent,
        cap,
    }
}

/// Keep the approved cap with the job for the run panel.
pub(crate) fn keep(job: &JobDir, budget: &RunBudget) -> Result<(), String> {
    let kept = budget.cap.map(|cap_usd| JobBudget {
        cap_usd,
        priced_only: budget.unpriced_model.is_some(),
        ..JobBudget::default()
    });
    job.save_budget(kept.as_ref()).map_err(crate::detail)
}

/// Once the budget paused the job: what is left and what the resume's
/// question will show it may cost, kept with the cap for the run panel, and
/// the largest call `control`'s budget refused, for the next cap.
pub(crate) fn note_left(
    job: &JobDir,
    scan: &Scan,
    previous: &Previous,
    models: &RunModels<'_>,
    control: &JobControl,
) -> Result<(), String> {
    if !job
        .record
        .pause
        .as_ref()
        .is_some_and(|pause| pause.reason == PauseReason::Budget)
    {
        return Ok(());
    }
    let Some(kept) = job.budget() else {
        return Ok(());
    };
    let journal = job.checkpoint.load();
    let work = scan.rest(job, previous, journal.as_ref());
    // The resume curates only while the job has no glossary saved.
    let terms = TermWork {
        chunks: if TermWork::curates(job) {
            models.terms.chunks
        } else {
            0
        },
        ..models.terms.clone()
    };
    let resume = RunModels {
        terms: &terms,
        ..*models
    };
    job.save_budget(Some(&JobBudget {
        reached: true,
        left_rows: Some(work.pending),
        left_usd: resume.estimate(&work),
        refused_usd: control.budget().refused_usd(),
        ..kept
    }))
    .map_err(crate::detail)
}

#[cfg(test)]
mod tests;
