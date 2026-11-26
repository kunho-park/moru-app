//! The cap a paid run holds to ([`moru_translate::budget`]): the number its
//! approval shows, and what is left once the budget pauses the job.

use moru_llm::Model;
use moru_llm::catalog::TokenCost;
use moru_translate::job::{CheckpointState, source_digest};
use moru_translate::previous::Previous;
use moru_translate::{Budget, JobBudget, JobDir, PauseReason};

use super::{RunFallbacks, Scan, ScanWork, TermWork};
use crate::models::{is_chatgpt, is_local_provider, rated};
use crate::prompts::{Lang, usd};

/// The rates a model bills right now at most: its card in force, at peak
/// hours and below any long-context tier — a run's prompts stay short.
fn dearest(model: &Model) -> TokenCost {
    moru_llm::cost::effective_token_cost(&model.cost, None)
}

/// A route billed in money: priced, not on the person's machine, not a plan.
fn paid(model: &Model) -> bool {
    rated(model) && !is_local_provider(&model.provider) && !is_chatgpt(model)
}

impl ScanWork {
    /// Expected and conservative cost at `rates` per million tokens.
    pub(super) fn cost(&self, rates: &TokenCost) -> (f64, f64) {
        if self.batches == 0 {
            return (0.0, 0.0);
        }
        let cost = |overhead, bytes_per_token, refine: f64| {
            let output = self.bytes as f64 / bytes_per_token;
            let input = self.batches as f64 * overhead + output;
            refine * (input * rates.input + output * rates.output) / 1_000_000.0
        };
        (cost(1800., 3.5, 1.0), cost(3200., 1.75, 3.0))
    }

    /// [`ScanWork::cost`] at `model`'s flat rates; `None` when its card has
    /// none.
    pub(super) fn estimate(&self, model: &Model) -> Option<(f64, f64)> {
        if self.batches == 0 {
            return Some((0.0, 0.0));
        }
        let price = &model.cost;
        if !rated(model) || price.long_context.is_some() || price.time_based.is_some() {
            return None;
        }
        Some(self.cost(&price.rates))
    }
}

impl Scan {
    /// The lines a run still sends: what an earlier version's translation
    /// keeps and what the job's journal already paid for need no model.
    pub(super) fn rest(
        &self,
        target: &str,
        previous: &Previous,
        journal: Option<&CheckpointState>,
    ) -> ScanWork {
        ScanWork::of_kept(&self.files, target, &|| false, |file, key, text| {
            previous.get(file, key, text).is_some()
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
    /// What the job's journal says its calls cost so far.
    pub(crate) spent: f64,
    /// US dollars for the whole job, earlier runs included; `None` when no
    /// model of the run bills money.
    pub(crate) cap: Option<f64>,
}

impl RunBudget {
    /// The confirm's budget numbers, after the estimate: the cap, and what
    /// the job already spent when it spent anything.
    pub(crate) fn words(&self, lang: Lang) -> Option<String> {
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

/// The run's models: the translation chain, then the term chain when the
/// term model is another one.
pub(crate) struct RunModels<'a> {
    pub(crate) translate: &'a Model,
    pub(crate) terms: &'a TermWork,
    pub(crate) fallbacks: &'a RunFallbacks,
}

impl RunModels<'_> {
    fn translate_chain(&self) -> impl Iterator<Item = &Model> {
        std::iter::once(self.translate).chain(&self.fallbacks.translate)
    }

    /// The chain the term calls go through: the translation model's when
    /// the term model is the same.
    fn term_chain(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
        match &self.terms.model {
            Some(model) => Box::new(std::iter::once(model).chain(&self.fallbacks.terms)),
            None => Box::new(self.translate_chain()),
        }
    }

    fn paid(&self) -> bool {
        self.translate_chain().chain(self.term_chain()).any(paid)
    }

    /// Expected and conservative cost of `work` and the term calls, each
    /// chain at its dearest model: any of them may serve every call.
    pub(crate) fn cost(&self, work: &ScanWork) -> (f64, f64) {
        let most = |costs: &mut dyn Iterator<Item = (f64, f64)>| {
            costs.fold(
                (0.0f64, 0.0f64),
                |(expected, conservative), (more, most)| {
                    (expected.max(more), conservative.max(most))
                },
            )
        };
        let translate = most(
            &mut self
                .translate_chain()
                .map(|model| work.cost(&dearest(model))),
        );
        let terms = most(
            &mut self
                .term_chain()
                .map(|model| self.terms.cost(&dearest(model))),
        );
        (translate.0 + terms.0, translate.1 + terms.1)
    }
}

/// The cap a run approves: 견적만큼 (`setting` `None`) holds the job to what it
/// spent plus the conservative estimate of what is left; 직접 to the
/// person's amount until the job spent it — or the budget stopped it there —
/// after which a resume asks for what is left. In whole cents, so the
/// confirm, the job's record and the calls all hold to the same amount.
pub(crate) fn cap(setting: Option<u32>, spent: f64, rest: f64, reached: bool) -> f64 {
    match setting.map(f64::from) {
        Some(usd) if !reached && usd > spent => usd,
        _ => cents_up(spent + rest),
    }
}

/// `usd` up to the next whole cent; float noise below a millionth of a cent
/// never adds one.
fn cents_up(usd: f64) -> f64 {
    if usd.is_nan() || usd <= 0.0 {
        return 0.0;
    }
    (usd * 100.0 - 1e-6).ceil() / 100.0
}

/// What a run asks to spend: the rest of `scan` after `previous` and the
/// job's journal, and the cap for every model it may bill.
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
    let work = scan.rest(&job.record.target, previous, journal.as_ref());
    let spent = journal.as_ref().map_or(0.0, |state| state.usage.cost);
    let cap = models.paid().then(|| {
        let reached = job.budget().is_some_and(|budget| budget.reached);
        cap(setting, spent, models.cost(&work).1, reached)
    });
    RunBudget { work, spent, cap }
}

/// Keep the approved cap with the job for the run panel.
pub(crate) fn keep(job: &JobDir, budget: &RunBudget) -> Result<(), String> {
    let kept = budget.cap.map(|cap_usd| JobBudget {
        cap_usd,
        ..JobBudget::default()
    });
    job.save_budget(kept.as_ref()).map_err(crate::detail)
}

/// Once the budget paused the job: what is left and what it may cost, kept
/// with the cap for the run panel and the next approval.
pub(crate) fn note_left(
    job: &JobDir,
    scan: &Scan,
    previous: &Previous,
    models: &RunModels<'_>,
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
    let work = scan.rest(&job.record.target, previous, journal.as_ref());
    job.save_budget(Some(&JobBudget {
        reached: true,
        left_rows: Some(work.pending),
        left_usd: Some(models.cost(&work)),
        ..kept
    }))
    .map_err(crate::detail)
}

#[cfg(test)]
mod tests;
