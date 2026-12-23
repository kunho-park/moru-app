//! What a run may cost, how long it takes and who pays, for the button that
//! starts it. The run holds to the same figures ([`super::budget`]).

use moru_translate::budget::Work;
use moru_translate::previous::Previous;

use super::budget::{Before, Chains, Member};
use super::order::RunCrew;
use super::*;
use crate::models::{free_api, is_local_provider, plan::is_plan};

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
    /// Lines a translator still gets.
    pub(crate) lines: usize,
    pub(crate) pays: Pays,
    /// What going on from here likely costs.
    pub(crate) expected_usd: Option<f64>,
    /// The cap a click on it approves, over everything the job spends:
    /// `spent_usd` is in it.
    pub(crate) cap_usd: Option<f64>,
    pub(crate) spent_usd: f64,
    /// A model it may call whose price nobody knows: no figure and no cap
    /// hold for the total.
    pub(crate) unpriced: Option<String>,
    /// As expected, and under a provider that slows it down; none for one in
    /// batches, which takes as long as the provider likes.
    pub(crate) minutes: Option<(f64, f64)>,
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

    /// What translating `scan` comes to with each preset, without the rows
    /// `previous` keeps. Two that would run the same way are offered once,
    /// as the first of them.
    pub(super) fn offers(
        &self,
        scan: &Scan,
        pair: &LangPair,
        previous: Option<&Previous>,
    ) -> Vec<Offer> {
        let settings = self.settings();
        let limit = settings.translation.budget_usd;
        let work = Work::of(&scan.files, &scan.scenes, pair, |file, key, text| {
            previous.is_some_and(|previous| previous.get(file, key, text).is_some())
        });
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
                let chains = self.chains(&crew.translate, &options).ok()?;
                (chains.slow == slow)
                    .then(|| chains.quote(&work, &options, limit, &Before::default()))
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

    /// What going on with a job costs from here: the lines its journal, its
    /// review and an earlier version leave, under `scope` when it is given.
    /// With `review` it is one that finished, read over by today's reviewers.
    pub async fn job_quote(
        &self,
        id: String,
        scope: Option<Scope>,
        review: bool,
    ) -> Result<Quote, String> {
        let this = self.clone();
        blocking(move || {
            let mut job = this.open_job(&id)?;
            if let Some(scope) = scope {
                job.record.options.scope = Some(scope.normalized());
            }
            if review {
                this.review_with(&this.settings(), None, &mut job.record)?;
            }
            let scan = this.scan_job(&job, job.record.options.scope.as_ref())?;
            this.quote_rest(&job, &scan)
        })
        .await
    }

    /// What is left of `job` in `scan`, and what it asks.
    pub(super) fn quote_rest(&self, job: &JobDir, scan: &Scan) -> Result<Quote, String> {
        let options = &job.record.options;
        let chains = self.chains(&job.record.model, options)?;
        let work = Work::left(job, &scan.files, &scan.scenes).map_err(detail)?;
        let limit = self.settings().translation.budget_usd;
        Ok(chains.quote(&work, options, limit, &Before::of(job)))
    }
}

pub(super) fn pays_for(model: &moru_llm::Model) -> Pays {
    if is_local_provider(&model.provider) || free_api(model) {
        Pays::Nothing
    } else if is_plan(model) {
        Pays::Plan
    } else {
        Pays::Money
    }
}

/// `models` as one chain, each at the reasoning level `settings` gives it.
pub(super) fn chain_of(models: Vec<moru_llm::Model>, settings: &Settings) -> Chains {
    let members = models
        .into_iter()
        .map(|model| -> Member {
            let id = format!("{}/{}", model.provider, model.id);
            let effort = settings.model_efforts.get(&id).copied();
            (model, effort)
        })
        .collect();
    Chains::of_one(members)
}
