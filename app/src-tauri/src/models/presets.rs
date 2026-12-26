//! Presets fill the role table at once (omp `config/model-presets.ts`):
//! 싸게 · 균형 · 품질 pick each role's model from the connected providers'
//! ladders, 로컬만 puts every role on one local model, and a saved preset
//! puts back the assignments a person named. A role no connected model can
//! fill keeps what it has, and so does one whose work stays on this
//! computer.

use std::collections::BTreeMap;

use moru_llm::{Model, catalog};
use serde::{Deserialize, Serialize};

use super::connections::ModelPair;
use super::plan::{self, CODEX_PROVIDER, PLANS};
use super::recommend::{self, Use};
use super::roles::{Connections, MAX_FALLBACKS, Role, fallbacks};
use super::{CHATGPT_PROVIDER, is_local_provider};
use crate::{Settings, Workbench, claude_code};

/// Saved assignments: each role's model and fallbacks. An empty model is
/// the role's default (the translation model for terms, and so on).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SavedPreset {
    pub roles: BTreeMap<Role, String>,
    pub fallbacks: BTreeMap<Role, Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltIn {
    Cheap,
    Balanced,
    Quality,
    LocalOnly,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetChoice {
    BuiltIn(BuiltIn),
    Saved(String),
}

/// What applying a preset did.
#[derive(Serialize)]
pub struct PresetResult {
    pub settings: Settings,
    /// Roles left as they were: nothing connected could fill them, or their
    /// work stays on this computer.
    pub kept: Vec<Role>,
}

/// Saved presets a person may keep, and their names' length.
const MAX_SAVED: usize = 20;
const MAX_NAME: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tier {
    Cheap,
    Mid,
    Top,
}

impl BuiltIn {
    /// HARNESS §2: translation and review are bulk work for the cheap end;
    /// judgment (chat, terms, merging reviews) gets a step up.
    pub(crate) fn tier(self, role: Role) -> Tier {
        match (self, role) {
            (BuiltIn::Cheap | BuiltIn::LocalOnly, _) | (_, Role::SummarizeModel) => Tier::Cheap,
            (BuiltIn::Balanced, Role::LeadModel | Role::TermsModel | Role::ReviewMergeModel) => {
                Tier::Mid
            }
            (BuiltIn::Balanced, _) => Tier::Cheap,
            (BuiltIn::Quality, Role::TranslateModel | Role::ReviewModel) => Tier::Mid,
            (BuiltIn::Quality, _) => Tier::Top,
        }
    }
}

/// One provider's ladder, newest first in each step: the first model the
/// catalog still has, and the role can use, is taken.
pub(crate) struct Family {
    pub(crate) provider: &'static str,
    pub(crate) cheap: &'static [&'static str],
    pub(crate) mid: &'static [&'static str],
    pub(crate) top: &'static [&'static str],
}

impl Family {
    fn step(&self, tier: Tier) -> &'static [&'static str] {
        match tier {
            Tier::Cheap => self.cheap,
            Tier::Mid => self.mid,
            Tier::Top => self.top,
        }
    }
}

pub(crate) const FAMILIES: &[Family] = &[
    Family {
        provider: "anthropic",
        cheap: &["claude-haiku-5-5", "claude-haiku-4-5"],
        mid: &["claude-sonnet-5-5", "claude-sonnet-5", "claude-sonnet-4-6"],
        top: &["claude-opus-5-5", "claude-opus-5", "claude-opus-4-8"],
    },
    Family {
        provider: "openai",
        cheap: &["gpt-6-luna", "gpt-5.6-luna", "gpt-5-mini"],
        mid: &["gpt-6.1-terra", "gpt-5.6-terra", "gpt-5.4-mini"],
        top: &["gpt-6.2-sol", "gpt-6.1-sol", "gpt-6-sol"],
    },
    Family {
        provider: "google",
        cheap: &[
            "gemini-3.5-flash-lite",
            "gemini-3.1-flash-lite",
            "gemini-2.5-flash-lite",
        ],
        mid: &["gemini-3.8-flash", "gemini-3.7-flash", "gemini-2.5-flash"],
        top: &[
            "gemini-pro-latest",
            "gemini-3.1-pro-preview",
            "gemini-2.5-pro",
        ],
    },
    Family {
        provider: "deepseek",
        cheap: &["deepseek-v4-flash", "deepseek-flash"],
        mid: &["deepseek-v4-pro"],
        top: &["deepseek-v4-pro"],
    },
    Family {
        provider: "openrouter",
        cheap: &["deepseek/deepseek-v4.1-flash", "deepseek/deepseek-v4-flash"],
        mid: &["anthropic/claude-haiku-5.5", "deepseek/deepseek-v4-pro"],
        top: &["anthropic/claude-sonnet-5.5", "anthropic/claude-sonnet-5"],
    },
    Family {
        provider: "dashscope",
        cheap: &["qwen-plus", "qwen-turbo"],
        mid: &["qwen-plus"],
        top: &["qwen3-max", "qwen-max"],
    },
    Family {
        provider: "moonshot",
        cheap: &["kimi-k2.5"],
        mid: &["kimi-k2.6"],
        top: &["kimi-k3.1-pro", "kimi-k3"],
    },
    Family {
        provider: "zai",
        cheap: &["glm-5.3-flash", "glm-4.7-flashx"],
        mid: &["glm-5.3-flashx"],
        top: &["glm-5.3", "glm-5.2"],
    },
    Family {
        provider: "minimax",
        cheap: &["MiniMax-M3.1-Flash"],
        mid: &["MiniMax-M3"],
        top: &["MiniMax-M3"],
    },
    Family {
        provider: "xai",
        cheap: &["grok-4-1-fast-non-reasoning"],
        mid: &["grok-4-1-fast"],
        top: &["grok-4.7", "grok-4.6"],
    },
    Family {
        provider: "mistral",
        cheap: &["mistral-small-latest"],
        mid: &["mistral-medium-latest"],
        top: &["mistral-large-latest"],
    },
];

/// Whose models `provider` runs: an account has its maker's.
fn maker(provider: &str) -> &str {
    match provider {
        claude_code::PROVIDER => "anthropic",
        CHATGPT_PROVIDER | CODEX_PROVIDER => "openai",
        own => own,
    }
}

/// Whether `id` is one of its maker's fast models.
pub(crate) fn is_fast(id: &str) -> bool {
    id.split_once('/').is_some_and(|(provider, model)| {
        FAMILIES
            .iter()
            .any(|family| family.provider == maker(provider) && family.cheap.contains(&model))
    })
}

/// Whether the catalog knows that `model` takes pictures.
pub(super) fn sees(model: &str) -> bool {
    let known = model.split_once('/').and_then(|(provider, name)| {
        let providers = [provider, maker(provider)];
        providers
            .into_iter()
            .find_map(|of| catalog().model(of, name))
    });
    known.is_some_and(Model::accepts_images)
}

/// What a million tokens of `model`'s answers cost at its maker's API.
pub(super) fn price(model: &str) -> Option<f64> {
    let (provider, name) = model.split_once('/')?;
    catalog()
        .model(maker(provider), name)
        .map(|model| model.cost.rates.output)
        .filter(|price| *price > 0.0)
}

/// An account has no table: its models are the ones it lists. The
/// catalog's API prices for the same names order them, the account's own
/// order breaking ties; a model with no price counts as mid.
fn plan_step(models: &[String], tier: Tier) -> Vec<String> {
    let mut priced: Vec<(usize, Option<f64>, &String)> = models
        .iter()
        .enumerate()
        .map(|(order, id)| (order, price(id), id))
        .collect();
    let known: Vec<f64> = priced.iter().filter_map(|(_, price, _)| *price).collect();
    let middle = {
        let mut sorted = known.clone();
        sorted.sort_by(f64::total_cmp);
        sorted.get(sorted.len() / 2).copied()
    };
    let rank = |price: Option<f64>| price.or(middle).unwrap_or(0.0);
    priced.sort_by(|a, b| {
        let (a_rank, b_rank) = (rank(a.1), rank(b.1));
        match tier {
            Tier::Cheap => a_rank.total_cmp(&b_rank),
            Tier::Top => b_rank.total_cmp(&a_rank),
            Tier::Mid => {
                let target = middle.unwrap_or(0.0);
                (a_rank - target).abs().total_cmp(&(b_rank - target).abs())
            }
        }
        .then(a.0.cmp(&b.0))
    });
    priced.into_iter().map(|(_, _, id)| id.clone()).collect()
}

/// The fast and the strong one of the models an account lists.
pub(super) fn pair_of(models: &[String]) -> Option<ModelPair> {
    let first = |tier| plan_step(models, tier).into_iter().next();
    Some(ModelPair {
        fast: first(Tier::Cheap)?,
        strong: first(Tier::Mid)?,
        pictures: best_eyes(models).filter(|model| sees(model)),
    })
}

/// Who of `models`, all of one account, reads pictures best: a ChatGPT plan's
/// newest large model, another account's dearest.
fn best_eyes(models: &[String]) -> Option<String> {
    let (provider, _) = models.first()?.split_once('/')?;
    if !plan::is_plan_provider(provider) {
        return plan_step(models, Tier::Top).into_iter().next();
    }
    let mut named = models
        .iter()
        .filter_map(|id| Some((id, id.split_once('/')?.1)));
    let listed = recommend::among(provider, named.clone().map(|(_, name)| name));
    let best = named.find(|(_, name)| listed.uses(name).contains(&Use::LongChat));
    best.map(|(id, _)| id.clone())
}

/// What the account `provider` names lists, if it is one.
fn plan_list<'a>(provider: &str, connections: &'a Connections) -> Option<&'a [String]> {
    match provider {
        CHATGPT_PROVIDER => Some(&connections.chatgpt),
        CODEX_PROVIDER => Some(&connections.codex),
        claude_code::PROVIDER => Some(&connections.claude_code),
        _ => None,
    }
}

/// A connected route's candidates for `tier`, best first.
fn candidates(provider: &str, tier: Tier, connections: &Connections) -> Vec<String> {
    if let Some(models) = plan_list(provider, connections) {
        return plan_step(models, tier);
    }
    FAMILIES
        .iter()
        .find(|family| family.provider == provider)
        .map_or_else(Vec::new, |family| {
            family
                .step(tier)
                .iter()
                .map(|model| format!("{provider}/{model}"))
                .collect()
        })
}

/// The providers a role may draw from, most preferred first: the one it
/// uses now, the translation model's, the plans, then the table. A Claude
/// Code that bills an organization takes only what the person gave it.
fn providers(settings: &Settings, role: Role, connections: &Connections) -> Vec<String> {
    let provider = |id: &str| id.split('/').next().unwrap_or_default().to_owned();
    let mut order = vec![
        provider(role.model(settings)),
        provider(&settings.translate_model),
    ];
    order.extend(PLANS.map(str::to_owned));
    if !connections.claude_code_billed {
        order.push(claude_code::PROVIDER.to_owned());
    }
    order.extend(FAMILIES.iter().map(|family| family.provider.to_owned()));
    let mut seen = Vec::new();
    for provider in order {
        let connected = match plan_list(&provider, connections) {
            Some(models) => !models.is_empty(),
            None => connections.keys.contains(&provider),
        };
        if connected && !seen.contains(&provider) {
            seen.push(provider);
        }
    }
    seen
}

/// The roles `preset` can fill from what is connected, with up to two
/// fallbacks each from other providers on the same step. `resolve` is the
/// catalog's view of a model id. Roles not in `roles`, roles nothing
/// connected can fill and roles whose work stays local keep their models.
pub(crate) fn assign(
    preset: BuiltIn,
    settings: &Settings,
    connections: &Connections,
    roles: &[Role],
    resolve: impl Fn(&str) -> Option<Model>,
) -> (Settings, Vec<Role>) {
    let mut next = settings.clone();
    let mut kept = Vec::new();
    if preset == BuiltIn::LocalOnly {
        // One model for every role: a runner holds one model at a time.
        let listed = |id: &String| connections.local.models().any(|model| model == id);
        let Some(local) = [&settings.translate_model, &settings.lead_model]
            .into_iter()
            .find(|id| listed(id))
            .or_else(|| connections.local.models().next())
            .cloned()
        else {
            return (next, roles.to_vec());
        };
        for &role in roles {
            *role.model_mut(&mut next) = local.clone();
            // Nothing leaves this computer.
            next.fallbacks.remove(&role);
        }
        return (next, kept);
    }
    // Chat and translation first: the roles that follow them look at what
    // they became.
    for role in Role::ALL.into_iter().filter(|role| roles.contains(role)) {
        if stays_local(role, &next) {
            kept.push(role);
            continue;
        }
        let tier = preset.tier(role);
        let usable = |id: &String| {
            !is_local_provider(id.split('/').next().unwrap_or_default())
                && resolve(id).is_some_and(|model| role.refuses(&model).is_none())
        };
        let picks: Vec<String> = providers(settings, role, connections)
            .iter()
            .filter_map(|provider| {
                candidates(provider, tier, connections)
                    .into_iter()
                    .find(|id| usable(id))
            })
            .take(1 + MAX_FALLBACKS)
            .collect();
        let Some((primary, stand_ins)) = picks.split_first() else {
            kept.push(role);
            continue;
        };
        *role.model_mut(&mut next) = primary.clone();
        if stand_ins.is_empty() {
            next.fallbacks.remove(&role);
        } else {
            next.fallbacks.insert(role, stand_ins.to_vec());
        }
    }
    (next, kept)
}

/// Whether a cloud preset must leave `role` as it is because its work stays
/// on this computer: terms and reviews follow a local translation model,
/// summaries a local or unset chat model.
fn stays_local(role: Role, settings: &Settings) -> bool {
    let local = |id: &str| is_local_provider(id.split('/').next().unwrap_or_default());
    match role {
        Role::TermsModel | Role::ReviewModel | Role::ReviewMergeModel => {
            local(&settings.translate_model)
        }
        Role::SummarizeModel => settings.lead_model.is_empty() || local(&settings.lead_model),
        Role::LeadModel | Role::TranslateModel => false,
    }
}

/// A saved preset back in place. A model no longer in the catalog leaves
/// its role as it is.
pub(crate) fn restore(
    saved: &SavedPreset,
    settings: &Settings,
    roles: &[Role],
    resolve: impl Fn(&str) -> Option<Model>,
) -> (Settings, Vec<Role>) {
    let mut next = settings.clone();
    let mut kept = Vec::new();
    for &role in roles {
        let Some(model) = saved.roles.get(&role) else {
            kept.push(role);
            continue;
        };
        if !model.is_empty() && resolve(model).is_none() {
            kept.push(role);
            continue;
        }
        *role.model_mut(&mut next) = model.clone();
        let chain: Vec<String> = saved
            .fallbacks
            .get(&role)
            .into_iter()
            .flatten()
            .filter(|id| resolve(id).is_some())
            .cloned()
            .collect();
        if chain.is_empty() {
            next.fallbacks.remove(&role);
        } else {
            next.fallbacks.insert(role, chain);
        }
    }
    (next, kept)
}

/// The current assignments, to save under a name.
pub(crate) fn snapshot(settings: &Settings) -> SavedPreset {
    SavedPreset {
        roles: Role::ALL
            .into_iter()
            .map(|role| (role, role.model(settings).to_owned()))
            .collect(),
        fallbacks: Role::ALL
            .into_iter()
            .filter(|&role| !fallbacks(settings, role).is_empty())
            .map(|role| (role, fallbacks(settings, role).to_vec()))
            .collect(),
    }
}

pub(crate) fn check_saved(presets: &BTreeMap<String, SavedPreset>) -> Result<(), String> {
    if presets.len() > MAX_SAVED {
        return Err("Keep at most 20 saved presets.".into());
    }
    for name in presets.keys() {
        if name.trim() != name
            || name.is_empty()
            || name.chars().count() > MAX_NAME
            || name.chars().any(char::is_control)
        {
            return Err("Name a preset with 1–40 characters.".into());
        }
    }
    Ok(())
}

impl Workbench {
    /// Fill `roles` (every role when `None`) from a preset and save.
    pub async fn apply_model_preset(
        &self,
        preset: PresetChoice,
        roles: Option<Vec<Role>>,
    ) -> Result<PresetResult, String> {
        let roles = roles.unwrap_or_else(|| Role::ALL.to_vec());
        let current = self.settings();
        let resolve = |id: &str| self.resolve_model(id).ok();
        let (next, kept) = match preset {
            PresetChoice::BuiltIn(preset) => {
                let connections = self.model_connections().await?;
                assign(preset, &current, &connections, &roles, resolve)
            }
            PresetChoice::Saved(name) => {
                let saved = current
                    .presets
                    .get(&name)
                    .ok_or("This preset was deleted.")?;
                restore(saved, &current, &roles, resolve)
            }
        };
        let settings = if kept.len() == roles.len() {
            current
        } else {
            self.save_settings(next).await?
        };
        Ok(PresetResult { settings, kept })
    }

    /// Save the current assignments under `name`, replacing one so named.
    pub async fn save_model_preset(&self, name: String) -> Result<Settings, String> {
        let mut next = self.settings();
        next.presets.insert(name.trim().to_owned(), snapshot(&next));
        self.save_settings(next).await
    }

    /// Deleting a preset keeps every role as it is.
    pub async fn delete_model_preset(&self, name: String) -> Result<Settings, String> {
        let mut next = self.settings();
        next.presets.remove(&name);
        self.save_settings(next).await
    }
}

#[cfg(test)]
mod tests;
