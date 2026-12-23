//! What a run may cost and how much it does, for the button that starts it.
//! The run holds to the same figures ([`super::budget`]).

use moru_translate::previous::Previous;

use super::budget::{self, RunModels};
use super::order::{Preset, RunCrew};
use super::*;
use crate::models::{free_api, rated};

/// Who pays for a run's calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Pays {
    /// This computer or a free route.
    Nothing,
    /// A subscription's quota.
    Plan,
    Money,
}

/// What a button that starts a run says about it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Quote {
    /// Lines it sends.
    pub(crate) lines: usize,
    pub(crate) pays: Pays,
    pub(crate) expected_usd: Option<f64>,
    pub(crate) conservative_usd: Option<f64>,
    /// The cap a click on it approves, over everything the job spends.
    pub(crate) cap_usd: Option<f64>,
    /// A model it may call whose price nobody knows: no figure and no cap
    /// hold for the total.
    pub(crate) unpriced: Option<String>,
    /// More than a chat may spend unseen: the person sees it on a button
    /// first.
    pub(crate) asks_first: bool,
}

/// One preset as the start screen offers it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Offer {
    pub(crate) preset: Preset,
    #[serde(flatten)]
    pub(crate) crew: RunCrew,
    pub(crate) quote: Quote,
    /// In batches at the batch price, where the translator's route has them.
    pub(crate) slow: Option<Quote>,
}

impl Workbench {
    /// The crew of `preset` with the models `settings` name, or the ones of
    /// the AI they name.
    pub(super) fn run_crew(&self, settings: &Settings, preset: Preset) -> Option<RunCrew> {
        let provider = settings
            .translate_model
            .split_once('/')
            .map_or(settings.ai.as_str(), |(provider, _)| provider);
        RunCrew::of(settings, self.model_pair(provider).as_ref(), preset)
    }

    /// What translating `scan` comes to with each preset. Two that would run
    /// the same way are offered once, as the first of them.
    pub(super) fn offers(&self, scan: &Scan, pair: &LangPair) -> Vec<Offer> {
        let settings = self.settings();
        let mut offers: Vec<Offer> = Vec::new();
        for preset in Preset::ALL {
            let Some(crew) = self.run_crew(&settings, preset) else {
                continue;
            };
            if offers.iter().any(|offer| offer.crew == crew) {
                continue;
            }
            let quote = |slow| {
                let options = crew.options(&settings, Some(slow));
                (options.slow == slow)
                    .then(|| self.quote(scan, pair, &crew.translate, &options, true).ok())
                    .flatten()
            };
            let Some(streamed) = quote(false) else {
                continue;
            };
            offers.push(Offer {
                preset,
                quote: streamed,
                slow: quote(true),
                crew,
            });
        }
        offers
    }

    /// What a job of `model` with `options` may cost for `scan`'s lines,
    /// nothing of it done yet.
    fn quote(
        &self,
        scan: &Scan,
        pair: &LangPair,
        model: &str,
        options: &JobOptions,
        curates: bool,
    ) -> Result<Quote, String> {
        let translate = self.resolve_model(model)?;
        let terms = TermWork::for_job(
            scan,
            &pair.target,
            options,
            model,
            curates && options.curate_terms,
            |id| self.resolve_model(id),
            || false,
        )?
        .expect("never stopped");
        let named = RunFallbacks::resolve(self, options, &terms);
        let models = RunModels::of_job(&translate, options, pair, &terms, &named);
        let limit = self.settings().translation.budget_usd;
        let budget = budget::fresh(&scan.work, &models, options, limit);
        Ok(self.shown(&budget, model, options))
    }

    /// What going on with a job costs from here: the lines its journal, its
    /// review and an earlier version leave, under `scope` when it is given.
    pub async fn job_quote(&self, id: String, scope: Option<Scope>) -> Result<Quote, String> {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            let scope = scope.map(Scope::normalized);
            let scan = this.scan_job(&job, scope.as_ref().or(job.record.options.scope.as_ref()))?;
            let pair = LangPair::new(&job.record.source, &job.record.target);
            let previous = Previous::load(&job.dir)
                .map_err(detail)?
                .unwrap_or_default();
            let options = &job.record.options;
            let translate = this.resolve_model(&job.record.model)?;
            let terms = TermWork::for_job(
                &scan,
                &pair.target,
                options,
                &job.record.model,
                TermWork::curates(&job),
                |id| this.resolve_model(id),
                || false,
            )?
            .expect("never stopped");
            let named = RunFallbacks::resolve(&this, options, &terms);
            let models = RunModels::of_job(&translate, options, &pair, &terms, &named);
            let limit = this.settings().translation.budget_usd;
            let budget = budget::run_budget(&job, &scan, &previous, &models, limit);
            Ok(this.shown(&budget, &job.record.model, options))
        })
        .await
    }

    pub(super) fn shown(
        &self,
        budget: &budget::RunBudget,
        model: &str,
        options: &JobOptions,
    ) -> Quote {
        Quote {
            lines: budget.work.pending,
            pays: self.pays(model, options),
            expected_usd: budget.estimate.map(|(expected, _)| expected),
            conservative_usd: budget.estimate.map(|(_, conservative)| conservative),
            cap_usd: budget.cap,
            unpriced: budget.unpriced_model.clone(),
            asks_first: false,
        }
        .under(self.settings().translation.budget_usd)
    }

    /// Who pays for the models a job of `model` with `options` may call. One
    /// that is not offered any more is taken for a paid one.
    fn pays(&self, model: &str, options: &JobOptions) -> Pays {
        called(model, options)
            .map(|id| match self.resolve_model(id) {
                Ok(model) => pays_for(std::slice::from_ref(&model)),
                Err(_) => Pays::Money,
            })
            .max()
            .unwrap_or(Pays::Nothing)
    }

    /// Whether a job of `model` with `options` may be billed.
    pub(super) fn bills(&self, model: &str, options: &JobOptions) -> bool {
        self.pays(model, options) == Pays::Money
    }

    /// A model a job of `model` with `options` may be billed for at a price
    /// nobody knows.
    pub(super) fn unrated(&self, model: &str, options: &JobOptions) -> Option<String> {
        called(model, options)
            .find(|id| {
                self.resolve_model(id).is_ok_and(|model| {
                    pays_for(std::slice::from_ref(&model)) == Pays::Money && !rated(&model)
                })
            })
            .map(str::to_owned)
    }
}

impl Quote {
    /// The quote with whether it has to be seen before a chat may run it:
    /// nobody knows its price, or it may pass the person's own `limit`.
    fn under(self, limit: Option<u32>) -> Quote {
        let limit = limit.map_or(CHAT_LIMIT_USD, f64::from);
        let asks_first =
            self.pays == Pays::Money && self.conservative_usd.is_none_or(|most| most > limit);
        Quote { asks_first, ..self }
    }
}

/// Every model a job of `model` with `options` may call.
fn called<'a>(model: &'a str, options: &'a JobOptions) -> impl Iterator<Item = &'a str> {
    let named = [
        &options.terms_model,
        &options.review_model,
        &options.merge_model,
    ];
    let stand_ins = [
        &options.fallbacks,
        &options.terms_fallbacks,
        &options.review_fallbacks,
        &options.merge_fallbacks,
    ];
    std::iter::once(model)
        .chain(named.into_iter().flatten().map(String::as_str))
        .chain(
            stand_ins
                .into_iter()
                .flatten()
                .map(|stand_in| stand_in.model.as_str()),
        )
}

/// What a chat may spend on one run unseen while the person set no limit.
const CHAT_LIMIT_USD: f64 = 5.0;

/// Who pays for calls any of `models` may take.
pub(super) fn pays_for(models: &[moru_llm::Model]) -> Pays {
    models
        .iter()
        .map(|model| {
            if is_local_provider(&model.provider) || free_api(model) {
                Pays::Nothing
            } else if is_plan(model) {
                Pays::Plan
            } else {
                Pays::Money
            }
        })
        .max()
        .unwrap_or(Pays::Nothing)
}

/// What `work` translated again on `chain` may cost.
pub(super) fn retranslation(
    chain: &[moru_llm::Model],
    work: &ScanWork,
    settings: &Settings,
) -> Quote {
    let pays = pays_for(chain);
    let unpriced = chain
        .iter()
        .find(|model| pays_for(std::slice::from_ref(model)) == Pays::Money && !rated(model))
        .map(|model| format!("{}/{}", model.provider, model.id));
    let estimate = if unpriced.is_none() {
        work.estimate_chain(chain, settings)
    } else {
        None
    };
    Quote {
        lines: work.pending,
        pays,
        expected_usd: estimate.map(|(expected, _)| expected),
        conservative_usd: estimate.map(|(_, conservative)| conservative),
        cap_usd: (pays == Pays::Money && unpriced.is_none()).then(|| {
            let (_, conservative) = estimate.unwrap_or_default();
            let call = budget::largest_call(chain, settings);
            budget::cap(None, 0.0, conservative, false, call)
        }),
        unpriced,
        asks_first: false,
    }
    .under(settings.translation.budget_usd)
}
