//! What the person chose when they started a job, and the approval their
//! click was. Nothing asks again after it, and nothing in the job goes past
//! it, however the job goes on.

use moru_translate::ReviewDepth;
use moru_translate::job::Fallback;
use serde::Deserialize;

use super::budget::RunBudget;
use super::*;
use crate::models::{ModelPair, Role, fallbacks};
use crate::{read_json, write_json};

const APPROVED_FILE: &str = "approved.json";

/// Refused before anything is spent: the window shows the price and starts
/// the job once more.
pub(super) const PRICE_UNSEEN: &str = "price-unseen: The price of this run was not shown yet.";
pub(super) const NEEDS_APPROVAL: &str =
    "approval-needed: This run would go past what was agreed to.";
/// The person's own limit cannot hold for a model nobody knows the price of.
pub(super) const LIMIT_UNHELD: &str =
    "limit-unpriced: The spending limit cannot hold for a model without a known price.";

/// The recipe a run follows, by the fast and the strong model of the
/// person's AI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// The fast model does it all; reviewers read what checks flagged.
    Quick,
    /// The strong model settles the names and reviews every line the fast
    /// one translated.
    #[default]
    Balanced,
    /// The strong model does it all.
    Best,
}

impl Preset {
    pub(crate) const ALL: [Preset; 3] = [Preset::Quick, Preset::Balanced, Preset::Best];

    fn depth(self) -> ReviewDepth {
        match self {
            Preset::Quick => ReviewDepth::Flagged,
            Preset::Balanced | Preset::Best => ReviewDepth::Full,
        }
    }
}

/// The choices a start comes with; one left out is the person's usual.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Order {
    pub preset: Option<Preset>,
    pub review: Option<ReviewDepth>,
    pub apply: Option<bool>,
    pub share: Option<bool>,
    pub slow: Option<bool>,
    pub scope: Option<Scope>,
    #[serde(flatten)]
    pub price: SeenPrice,
}

/// The price the person saw on the button they pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SeenPrice {
    /// The most the job may spend in all; none when nothing it calls bills.
    pub cap_usd: Option<f64>,
    /// It said that a model's price is not known, so nothing caps the total.
    pub unpriced: bool,
}

/// Who does what in a run, `provider/model` each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct RunCrew {
    pub(crate) translate: String,
    pub(crate) terms: String,
    pub(crate) review: String,
    pub(crate) merge: String,
    pub(crate) depth: ReviewDepth,
}

impl RunCrew {
    /// The crew of `preset`. The models a person named for translating and
    /// reviewing stand in for the fast and the strong one of `pair`, and
    /// their own model for terms or merging stays; `None` without any model.
    pub(crate) fn of(
        settings: &Settings,
        pair: Option<&ModelPair>,
        preset: Preset,
    ) -> Option<RunCrew> {
        let named = |model: &str| (!model.is_empty()).then(|| model.to_owned());
        let fast =
            named(&settings.translate_model).or_else(|| pair.map(|pair| pair.fast.clone()))?;
        let strong = named(&settings.review_model)
            .or_else(|| pair.map(|pair| pair.strong.clone()))
            .unwrap_or_else(|| fast.clone());
        let depth = settings.review.unwrap_or(preset.depth());
        Some(match preset {
            Preset::Quick => RunCrew {
                translate: fast.clone(),
                terms: fast.clone(),
                review: fast.clone(),
                merge: fast,
                depth,
            },
            Preset::Balanced | Preset::Best => RunCrew {
                translate: if preset == Preset::Best {
                    strong.clone()
                } else {
                    fast
                },
                terms: named(&settings.terms_model).unwrap_or_else(|| strong.clone()),
                merge: named(&settings.review_merge_model).unwrap_or_else(|| strong.clone()),
                review: strong,
                depth,
            },
        })
    }

    /// The crew of a job: whom its record leaves out follows the one before.
    pub(crate) fn of_job(record: &JobRecord) -> RunCrew {
        let options = &record.options;
        let review = options.review_model.as_ref().unwrap_or(&record.model);
        RunCrew {
            translate: record.model.clone(),
            terms: options.terms_model.as_ref().unwrap_or(&record.model).clone(),
            review: review.clone(),
            merge: options.merge_model.as_ref().unwrap_or(review).clone(),
            depth: options.review,
        }
    }

    /// Have every line of a job that `translate` translated read by this
    /// crew's reviewers.
    pub(crate) fn review_with(
        &self,
        settings: &Settings,
        translate: &str,
        options: &mut JobOptions,
    ) {
        let crew = RunCrew {
            translate: translate.to_owned(),
            ..self.clone()
        };
        let today = crew.options(settings, Some(false));
        *options = JobOptions {
            review: ReviewDepth::Full,
            review_model: today.review_model,
            review_effort: today.review_effort,
            review_fallbacks: today.review_fallbacks,
            merge_model: today.merge_model,
            merge_effort: today.merge_effort,
            merge_fallbacks: today.merge_fallbacks,
            ..std::mem::take(options)
        };
    }

    /// The options a new job of this crew starts with: today's settings, and
    /// each model with its reasoning level and stand-ins, frozen.
    pub(crate) fn options(&self, settings: &Settings, slow: Option<bool>) -> JobOptions {
        let effort = |model: &str| settings.model_efforts.get(model).copied();
        // What the job's record leaves out follows the model before it.
        let other = |model: &str, than: &str| (model != than).then(|| model.to_owned());
        let terms_model = other(&self.terms, &self.translate);
        let review_model = other(&self.review, &self.translate);
        let merge_model = other(&self.merge, &self.review);
        let chain = |model: &Option<String>| {
            model
                .as_ref()
                .map(|model| stand_ins(settings, model))
                .unwrap_or_default()
        };
        JobOptions {
            reasoning_effort: effort(&self.translate),
            compact_short_batches: settings.compact_short_batches,
            fallbacks: stand_ins(settings, &self.translate),
            terms_effort: terms_model.as_deref().and_then(effort),
            terms_fallbacks: chain(&terms_model),
            terms_model,
            review: self.depth,
            review_effort: review_model.as_deref().and_then(effort),
            review_fallbacks: chain(&review_model),
            review_model,
            merge_effort: merge_model.as_deref().and_then(effort),
            merge_fallbacks: chain(&merge_model),
            merge_model,
            // Only a route with a batch endpoint goes slow.
            slow: slow.unwrap_or(settings.translation.slow)
                && crate::models::batch_route(&self.translate),
            ..settings.translation.job_options()
        }
    }
}

/// The fallbacks a person gave `model`, whichever role they named it for,
/// each at its reasoning level.
fn stand_ins(settings: &Settings, model: &str) -> Vec<Fallback> {
    [
        Role::TranslateModel,
        Role::ReviewModel,
        Role::TermsModel,
        Role::ReviewMergeModel,
    ]
    .into_iter()
    .find(|role| role.model(settings) == model)
    .map(|role| {
        fallbacks(settings, role)
            .iter()
            .map(|model| Fallback {
                model: model.clone(),
                effort: settings.model_efforts.get(model).copied(),
            })
            .collect()
    })
    .unwrap_or_default()
}

/// What the person agreed to when they last started, resumed or reviewed the
/// job themselves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Approved {
    /// When; jobs wait for their turn in this order. 0 in files from before
    /// jobs waited.
    #[serde(default)]
    pub(super) at_ms: u64,
    /// The cap they saw, over everything the job spends.
    pub(super) cap_usd: Option<f64>,
    /// A model's price was unknown, so nothing caps the total.
    pub(super) unpriced: bool,
    pub(super) scope: Scope,
    /// The conservative estimate of the run's own scan, when it is above the
    /// cap: the run goes on, and stops there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) over_usd: Option<f64>,
    /// The job was finished before this run, which only reviews it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) again: bool,
}

impl Approved {
    pub(super) fn new(price: SeenPrice, scope: Option<&Scope>) -> Self {
        Self {
            at_ms: now_ms(),
            cap_usd: price.cap_usd.filter(|cap| cap.is_finite() && *cap >= 0.0),
            unpriced: price.unpriced,
            scope: scope.cloned().unwrap_or_default(),
            over_usd: None,
            again: false,
        }
    }

    pub(super) fn load(dir: &Path) -> Option<Self> {
        read_json(&dir.join(APPROVED_FILE)).ok().flatten()
    }

    pub(super) fn save(&self, dir: &Path) -> Result<(), String> {
        write_json(&dir.join(APPROVED_FILE), self)
    }

    /// `budget` under what was agreed to: the cap the person saw, whatever
    /// the rest is thought to cost now. An error when the run could spend
    /// money nobody showed them a price for.
    pub(super) fn hold(&mut self, budget: RunBudget) -> Result<RunBudget, String> {
        let unseen = budget.unpriced_model.is_some() || self.cap_usd.is_none();
        if budget.bills() && unseen && !self.unpriced {
            return Err(NEEDS_APPROVAL.into());
        }
        let wanted = budget.cap;
        let cap = wanted.and(self.cap_usd.or(wanted));
        self.over_usd = wanted.filter(|wanted| cap.is_some_and(|cap| *wanted > cap));
        Ok(RunBudget { cap, ..budget })
    }

    /// Whether the job still leaves out all it did when it was approved.
    pub(super) fn covers_scope(&self, job: &JobDir) -> bool {
        job.record
            .options
            .scope
            .as_ref()
            .unwrap_or(&Scope::default())
            .within(&self.scope)
    }
}

/// When the person last approved the job; 0 for one from before they did.
pub(super) fn approved_ms(job: &JobDir) -> u64 {
    Approved::load(&job.dir).map_or(0, |approved| approved.at_ms)
}

/// What an unfinished job may cost by its run's own scan, when that is more
/// than was agreed to.
pub(crate) fn over_usd(job: &JobDir) -> Option<f64> {
    matches!(job.record.state, JobState::Running | JobState::Paused)
        .then(|| Approved::load(&job.dir)?.over_usd)
        .flatten()
}
