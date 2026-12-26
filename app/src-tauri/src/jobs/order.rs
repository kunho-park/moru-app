//! What the person chose when they started a job, and the approval their
//! click was. Nothing asks again after it, and nothing in the job goes past
//! it, however the job goes on.

use moru_translate::budget::{Role as Work, Strength};
use moru_translate::job::Fallback;
use moru_translate::{Pause, PauseReason, ReviewDepth};
use serde::Deserialize;

use super::quotes::{Pays, Quote};
use super::*;
use crate::models::{ModelPair, Role, fallbacks, is_fast};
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
    /// The provider that takes a job over from here on; only for one that
    /// goes on.
    pub ai: Option<String>,
    /// The translation of a map on moru.gg whose lines a new job keeps.
    pub keep: Option<String>,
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
    pub(crate) pictures: String,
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
            .or_else(|| {
                // The translator they named may be the stronger one itself.
                let pair = pair.filter(|pair| fast == pair.fast || is_fast(&fast))?;
                Some(pair.strong.clone())
            })
            .unwrap_or_else(|| fast.clone());
        let of = |work, own: &str| match preset.model(work) {
            Strength::Fast => fast.clone(),
            Strength::Strong => named(own).unwrap_or_else(|| strong.clone()),
        };
        let terms = of(Work::Terms, &settings.terms_model);
        Some(RunCrew {
            translate: of(Work::Translate, ""),
            // Without one of their own the preset's reads them.
            pictures: named(&settings.pictures_model).unwrap_or_else(|| terms.clone()),
            terms,
            review: of(Work::Review, ""),
            merge: of(Work::Merge, &settings.review_merge_model),
            depth: settings.review.unwrap_or(preset.review()),
        })
    }

    /// The crew of a job: whom its record leaves out follows the one before.
    pub(crate) fn of_job(record: &JobRecord) -> RunCrew {
        let options = &record.options;
        let review = options.review_model.as_ref().unwrap_or(&record.model);
        let terms = options.terms_model.as_ref().unwrap_or(&record.model);
        RunCrew {
            translate: record.model.clone(),
            terms: terms.clone(),
            review: review.clone(),
            merge: options.merge_model.as_ref().unwrap_or(review).clone(),
            pictures: options.pictures_model.as_ref().unwrap_or(terms).clone(),
            depth: options.review,
        }
    }

    /// Everything `record` still has to do is this crew's. What the person
    /// chose about the translation itself stays.
    pub(crate) fn take_over(self, settings: &Settings, record: &mut JobRecord) {
        let own = self.options(settings, Some(false));
        record.options = JobOptions {
            reasoning_effort: own.reasoning_effort,
            fallbacks: own.fallbacks,
            terms_model: own.terms_model,
            terms_effort: own.terms_effort,
            terms_fallbacks: own.terms_fallbacks,
            pictures_model: own.pictures_model,
            pictures_effort: own.pictures_effort,
            review_model: own.review_model,
            review_effort: own.review_effort,
            review_fallbacks: own.review_fallbacks,
            merge_model: own.merge_model,
            merge_effort: own.merge_effort,
            merge_fallbacks: own.merge_fallbacks,
            slow: false,
            ..std::mem::take(&mut record.options)
        };
        record.model = self.translate;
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
        let pictures_model = other(&self.pictures, &self.terms);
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
            pictures_effort: pictures_model.as_deref().and_then(effort),
            pictures_model,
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
    /// The cap the run's own scan would have asked for, when that is more:
    /// the run goes on, and stops at the one they saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) over_usd: Option<f64>,
    #[serde(default)]
    pub(super) was: Was,
    /// Its reviewers are to read again what they read before. Off again once
    /// they do: a run that stops then goes on with the rest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) again: bool,
}

/// What a job was before the run the person asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Was {
    #[default]
    Unfinished,
    /// Finished: the run only reads it over.
    Whole,
    /// Finished, with more to translate since.
    Wider,
}

impl Was {
    /// Where calling the run off leaves the job: nothing takes a finished
    /// translation from the person.
    pub(super) fn called_off(self) -> (JobState, Option<Pause>) {
        match self {
            Was::Unfinished => (JobState::Cancelled, None),
            Was::Whole => (JobState::Completed, None),
            Was::Wider => (JobState::Paused, Some(by_hand())),
        }
    }
}

pub(super) fn by_hand() -> Pause {
    Pause {
        reason: PauseReason::User,
        resume_at_ms: None,
        detail: String::new(),
    }
}

impl Approved {
    pub(super) fn new(price: SeenPrice, scope: Option<&Scope>) -> Self {
        Self {
            at_ms: now_ms(),
            cap_usd: price.cap_usd.filter(|cap| cap.is_finite() && *cap >= 0.0),
            unpriced: price.unpriced,
            scope: scope.cloned().unwrap_or_default(),
            over_usd: None,
            was: Was::Unfinished,
            again: false,
        }
    }

    pub(super) fn load(dir: &Path) -> Option<Self> {
        read_json(&dir.join(APPROVED_FILE)).ok().flatten()
    }

    pub(super) fn save(&self, dir: &Path) -> Result<(), String> {
        write_json(&dir.join(APPROVED_FILE), self)
    }

    /// The cap a run that asks for `quote` holds to: the one the person saw,
    /// whatever the rest is thought to cost now. An error when it could spend
    /// money nobody showed them a price for.
    pub(super) fn hold(&mut self, quote: &Quote) -> Result<Option<f64>, String> {
        let unseen = quote.unpriced.is_some() || self.cap_usd.is_none();
        if quote.pays == Pays::Money && unseen && !self.unpriced {
            return Err(NEEDS_APPROVAL.into());
        }
        let cap = quote.cap_usd.and(self.cap_usd.or(quote.cap_usd));
        self.over_usd = quote
            .cap_usd
            .filter(|wanted| cap.is_some_and(|cap| *wanted > cap));
        Ok(cap)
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

/// Whether `job` was finished and its reviewers are to read all of it again.
pub(crate) fn reads_again(job: &JobDir) -> bool {
    matches!(job.record.state, JobState::Running | JobState::Paused)
        && Approved::load(&job.dir).is_some_and(|approved| approved.again)
}

/// What an unfinished job may cost by its run's own scan, when that is more
/// than was agreed to.
pub(crate) fn over_usd(job: &JobDir) -> Option<f64> {
    matches!(job.record.state, JobState::Running | JobState::Paused)
        .then(|| Approved::load(&job.dir)?.over_usd)
        .flatten()
}

#[cfg(test)]
mod tests;
