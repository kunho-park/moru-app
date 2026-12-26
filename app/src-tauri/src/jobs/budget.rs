//! What a run asks to spend: whom it may call, what its work comes to at
//! their prices, and the cap every call of it holds to.

use std::borrow::Cow;

use moru_llm::catalog::{ModelCost, TokenCost};
use moru_llm::{Effort, Model, Request};
use moru_translate::budget::{Estimate, Price, Work, estimate};
use moru_translate::job::Fallback;
use moru_translate::prompt::Messages;
use moru_translate::review::RetranslateCalls;
use moru_translate::{JobBudget, JobControl, JobDir, JobOptions, PauseReason, Role};

use super::quotes::{Pays, Quote, pays_for};
use crate::Workbench;
use crate::models::rated;

/// A model and the reasoning level it is asked at.
pub(super) type Member = (Model, Option<Effort>);

const ROLES: [Role; 5] = [
    Role::Translate,
    Role::Terms,
    Role::Pictures,
    Role::Review,
    Role::Merge,
];

/// Whom a run asks, by role: the role's own model, then the ones that stand
/// in for it. None for a role the run has no work for.
pub(super) struct Chains {
    pub(super) translate: Vec<Member>,
    pub(super) terms: Vec<Member>,
    pub(super) review: Vec<Member>,
    pub(super) merge: Vec<Member>,
    pub(super) pictures: Vec<Member>,
    /// The lines go out as batch requests, at that price.
    pub(super) slow: bool,
}

impl Workbench {
    /// Whom a job of `model` with `options` asks. A role's own model has to
    /// be one the app offers; a stand-in it no longer offers is left out.
    pub(super) fn chains(&self, model: &str, options: &JobOptions) -> Result<Chains, String> {
        let chain = |model: &str, effort, stand_ins: &[Fallback]| {
            let stand_ins = stand_ins.iter().filter_map(|stand_in| {
                Some((self.resolve_model(&stand_in.model).ok()?, stand_in.effort))
            });
            let own = (self.resolve_model(model)?, effort);
            Ok::<_, String>(std::iter::once(own).chain(stand_ins).collect::<Vec<_>>())
        };
        // Without a model of its own a role has the one before it.
        let named =
            |model: &Option<String>, effort, stand_ins: &[Fallback], before: &[Member]| match model
            {
                Some(model) => chain(model, effort, stand_ins),
                None => Ok(before.to_vec()),
            };
        let mut translate = chain(model, options.reasoning_effort, &options.fallbacks)?;
        let terms = named(
            &options.terms_model,
            options.terms_effort,
            &options.terms_fallbacks,
            &translate,
        )?;
        let pictures = named(
            &options.pictures_model,
            options.pictures_effort,
            &[],
            &terms,
        )?;
        let (mut review, mut merge) = (Vec::new(), Vec::new());
        if !options.review.is_off() {
            review = named(
                &options.review_model,
                options.review_effort,
                &options.review_fallbacks,
                &translate,
            )?;
            merge = named(
                &options.merge_model,
                options.merge_effort,
                &options.merge_fallbacks,
                &review,
            )?;
        }
        let slow = options.slow && moru_llm::batch::Route::of(&translate[0].0).is_some();
        if slow {
            // A batch never moves to another model.
            translate.truncate(1);
        }
        Ok(Chains {
            translate,
            terms,
            review,
            merge,
            pictures,
            slow,
        })
    }
}

impl Chains {
    /// One model and what stands in for it, for lines translated again.
    pub(super) fn of_one(members: Vec<Member>) -> Chains {
        Chains {
            translate: members,
            terms: Vec::new(),
            review: Vec::new(),
            merge: Vec::new(),
            pictures: Vec::new(),
            slow: false,
        }
    }

    pub(super) fn of(&self, role: Role) -> &[Member] {
        match role {
            Role::Translate => &self.translate,
            Role::Terms => &self.terms,
            Role::Pictures => &self.pictures,
            Role::Review => &self.review,
            Role::Merge => &self.merge,
        }
    }

    fn members(&self) -> impl Iterator<Item = (Role, &Member)> {
        ROLES
            .into_iter()
            .flat_map(|role| self.of(role).iter().map(move |member| (role, member)))
    }

    /// The subscriptions it may use.
    pub(super) fn plans(&self) -> Vec<String> {
        let mut plans: Vec<String> = self
            .members()
            .filter(|(_, (model, _))| pays_for(model) == Pays::Plan)
            .map(|(_, (model, _))| model.provider.clone())
            .collect();
        plans.sort_unstable();
        plans.dedup();
        plans
    }

    pub(super) fn pays(&self) -> Pays {
        self.members()
            .map(|(_, (model, _))| pays_for(model))
            .max()
            .unwrap_or(Pays::Nothing)
    }

    /// Whether a run has somebody to read pictures: a role whose stand-ins
    /// see too, as whichever is asked gets the picture.
    pub(super) fn sees(&self) -> bool {
        ROLES
            .into_iter()
            .map(|role| self.of(role))
            .any(|chain| !chain.is_empty() && chain.iter().all(|(model, _)| model.accepts_images()))
    }

    /// A model that may bill at a price nobody knows.
    pub(super) fn unpriced(&self) -> Option<String> {
        self.members()
            .map(|(_, (model, _))| model)
            .find(|model| pays_for(model) == Pays::Money && !rated(model))
            .map(|model| format!("{}/{}", model.provider, model.id))
    }

    fn card<'a>(&self, role: Role, model: &'a Model) -> Cow<'a, ModelCost> {
        if self.slow && role == Role::Translate {
            Cow::Owned(moru_llm::batch::batch_cost(model))
        } else {
            Cow::Borrowed(&model.cost)
        }
    }

    /// What `member` charges in `role` for a call with `prompt` tokens; a
    /// price nobody knows counts as nothing here ([`Chains::unpriced`]).
    fn price(&self, role: Role, (model, effort): &Member, prompt: u64) -> Price {
        let rates = if pays_for(model) == Pays::Money {
            moru_llm::cost::call_token_cost(&self.card(role, model), prompt, None)
        } else {
            TokenCost::default()
        };
        let thinking = effort.map_or(0, |level| {
            moru_llm::client::thinking_tokens(model, level, &call(model))
        });
        Price { rates, thinking }
    }

    /// The dearest of `role`'s chain with the largest prompt: any of them
    /// may take every call.
    fn dearest(&self, role: Role) -> Option<Price> {
        self.of(role)
            .iter()
            .map(|member| self.price(role, member, role.largest_prompt()))
            .reduce(|a, b| Price {
                rates: TokenCost {
                    input: a.rates.input.max(b.rates.input),
                    output: a.rates.output.max(b.rates.output),
                    cache_read: a.rates.cache_read.max(b.rates.cache_read),
                    cache_write: a.rates.cache_write.max(b.rates.cache_write),
                },
                thinking: a.thinking.max(b.thinking),
            })
    }

    /// The most one call can hold back ([`moru_llm::cost::ceiling_usd`]).
    fn largest_call(&self) -> f64 {
        self.members()
            .filter(|(_, (model, _))| pays_for(model) == Pays::Money && rated(model))
            .map(|(role, (model, effort))| {
                // A call that cannot be built never goes out.
                let answer =
                    moru_llm::client::output_tokens(model, *effort, &call(model)).unwrap_or(0);
                let card = self.card(role, model);
                moru_llm::cost::ceiling_usd(&card, role.largest_prompt(), answer, false, None)
            })
            .fold(0.0, f64::max)
    }

    /// What a run of `work` asks, after what `before` it spent.
    pub(super) fn quote(
        &self,
        work: &Work,
        options: &JobOptions,
        limit: Option<u32>,
        before: &Before,
    ) -> Quote {
        let mut work = work.clone();
        if !self.sees() {
            work.pictures = 0;
        }
        let work = &work;
        let own = estimate(work, options, |role| {
            let member = self.of(role).first()?;
            Some(self.price(role, member, 0))
        });
        let most = estimate(work, options, |role| self.dearest(role));
        let usd = own
            .usd
            .zip(most.usd)
            .map(|((expected, _), (_, most))| (expected, most));
        let quote = self.ask(work.rows, Estimate { usd, ..own }, limit, before);
        Quote {
            lines: work.rows + work.remembered,
            remembered: work.remembered,
            ..quote
        }
    }

    /// The same for `calls`, lines translated again: once each as expected,
    /// and at most three times with two bytes to a token.
    pub(super) fn quote_again(&self, calls: &RetranslateCalls, limit: Option<u32>) -> Quote {
        let cost = |price: Price, prompt: f64, bytes_per_token: f64| {
            let batches = calls.batches as f64;
            let text = calls.bytes as f64 / bytes_per_token;
            let input = batches * prompt + text;
            let output = text + batches * price.thinking as f64;
            (input * price.rates.input + output * price.rates.output) / 1_000_000.0
        };
        let usd = self.translate.first().map(|own| {
            let expected = self.price(Role::Translate, own, 0);
            let most = self.dearest(Role::Translate).unwrap_or(expected);
            (
                cost(expected, 1_800.0, 3.5),
                3.0 * cost(most, 3_200.0, 1.75),
            )
        });
        let estimate = Estimate {
            usd,
            calls: calls.batches,
            ..Estimate::default()
        };
        self.ask(calls.rows, estimate, limit, &Before::default())
    }

    fn ask(&self, lines: usize, estimate: Estimate, limit: Option<u32>, before: &Before) -> Quote {
        let (expected, most) = estimate.usd.unwrap_or_default();
        let (pays, unpriced) = (self.pays(), self.unpriced());
        let priced = self
            .members()
            .any(|(_, (model, _))| pays_for(model) == Pays::Money && rated(model));
        let floor = before.open + self.largest_call().max(before.refused);
        Quote {
            lines,
            remembered: 0,
            pays,
            expected_usd: (pays == Pays::Money && unpriced.is_none()).then_some(expected),
            cap_usd: priced.then(|| cap(limit, before.spent, most, before.reached, floor)),
            spent_usd: before.spent,
            minutes: (!self.slow && estimate.minutes.1 > 0.0).then_some(estimate.minutes),
            asks_first: pays == Pays::Money
                && (unpriced.is_some() || most > limit.map_or(CHAT_LIMIT_USD, f64::from)),
            sees: self.sees(),
            unpriced,
        }
    }
}

/// What a chat may spend on one run unseen while the person set no limit.
const CHAT_LIMIT_USD: f64 = 5.0;

/// The request a run makes to `model`: its answer's cap starts from it.
fn call(model: &Model) -> Request {
    let messages = Messages {
        system: String::new(),
        user: String::new(),
    };
    moru_translate::model::request(&format!("{}/{}", model.provider, model.id), &messages, "")
}

/// What a job's earlier runs leave of its budget.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Before {
    /// What its journal says its calls cost.
    pub(super) spent: f64,
    /// They reached the cap.
    reached: bool,
    /// What the batches still out hold, and the largest call the cap refused.
    open: f64,
    refused: f64,
}

impl Before {
    pub(super) fn of(job: &JobDir) -> Before {
        let kept = job.budget().unwrap_or_default();
        let journal = job.checkpoint.exists().then(|| job.checkpoint.load());
        let (spent, open) = journal.flatten().map_or((0.0, 0.0), |state| {
            (state.usage.cost, state.open_hold_usd())
        });
        Before {
            spent,
            open,
            reached: kept.reached,
            refused: kept.refused_usd.unwrap_or(0.0),
        }
    }
}

/// The cap a run approves: without the person's own `limit`, what the job
/// spent and the `rest` at most; else that limit while it is above what was
/// spent, and after the cap was reached only when it covers the rest too.
/// Never below what the calls a resume takes up again hold, or the next one
/// could never go out. In whole cents, so the button, the job's record and
/// the calls all hold to the same amount.
fn cap(limit: Option<u32>, spent: f64, rest: f64, reached: bool, floor: f64) -> f64 {
    let wanted = match limit.map(f64::from) {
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

/// Keep the approved cap with the job.
pub(super) fn keep(job: &JobDir, cap: Option<f64>, priced_only: bool) -> Result<(), String> {
    let kept = cap.map(|cap_usd| JobBudget {
        cap_usd,
        priced_only,
        ..JobBudget::default()
    });
    job.save_budget(kept.as_ref()).map_err(crate::detail)
}

/// Once the cap ended a run: that it did, and the largest call it refused,
/// for the next cap.
pub(super) fn note_reached(job: &JobDir, control: &JobControl) -> Result<(), String> {
    let reached = job
        .record
        .pause
        .as_ref()
        .is_some_and(|pause| pause.reason == PauseReason::Budget);
    match job.budget() {
        Some(kept) if reached => job
            .save_budget(Some(&JobBudget {
                reached,
                refused_usd: control.budget().refused_usd(),
                ..kept
            }))
            .map_err(crate::detail),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
