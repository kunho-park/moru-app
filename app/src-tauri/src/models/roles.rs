//! The six model roles of settings › models, the models each falls back to,
//! and the point its conversation compacts at.

use moru_agent::{CompactionSettings, Threshold};
use moru_llm::Model;
use serde::{Deserialize, Serialize};

use super::plan::CODEX_PROVIDER;
use super::{CHATGPT_PROVIDER, PUBLIC, is_local_provider, local};
use crate::claude_code::{self, ClaudePays, ClaudeState};
use crate::codex::CodexState;
use crate::{ChatGptAccount, Settings, Workbench};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    LeadModel,
    TranslateModel,
    TermsModel,
    ReviewModel,
    ReviewMergeModel,
    SummarizeModel,
}

/// Models one role may move to, in order.
pub(crate) const MAX_FALLBACKS: usize = 2;
/// A chat model runs tools over a long conversation.
pub(crate) const CHAT_WINDOW: u64 = 65_536;
/// What a person may set as a role's own compaction point.
pub(crate) const COMPACTION_TOKENS: std::ops::RangeInclusive<u64> = 8_000..=1_000_000;

impl Role {
    pub(crate) const ALL: [Role; 6] = [
        Role::LeadModel,
        Role::TranslateModel,
        Role::TermsModel,
        Role::ReviewModel,
        Role::ReviewMergeModel,
        Role::SummarizeModel,
    ];

    pub(crate) fn model(self, settings: &Settings) -> &str {
        match self {
            Role::LeadModel => &settings.lead_model,
            Role::TranslateModel => &settings.translate_model,
            Role::TermsModel => &settings.terms_model,
            Role::ReviewModel => &settings.review_model,
            Role::ReviewMergeModel => &settings.review_merge_model,
            Role::SummarizeModel => &settings.summarize_model,
        }
    }

    pub(crate) fn model_mut(self, settings: &mut Settings) -> &mut String {
        match self {
            Role::LeadModel => &mut settings.lead_model,
            Role::TranslateModel => &mut settings.translate_model,
            Role::TermsModel => &mut settings.terms_model,
            Role::ReviewModel => &mut settings.review_model,
            Role::ReviewMergeModel => &mut settings.review_merge_model,
            Role::SummarizeModel => &mut settings.summarize_model,
        }
    }

    /// Only the chat keeps a conversation that grows. Term answers, review
    /// chunks and their merge are self-contained calls.
    pub(crate) fn compacts(self) -> bool {
        self == Role::LeadModel
    }

    /// Why this role cannot use `model`, if it cannot. A fact the catalog
    /// does not know (a local model's tools or window) never refuses it.
    pub(crate) fn refuses(self, model: &Model) -> Option<&'static str> {
        if self != Role::LeadModel {
            return None;
        }
        if model.supports_tools == Some(false) {
            return Some("The chat model needs tool calling.");
        }
        if model
            .context_window
            .is_some_and(|window| window < CHAT_WINDOW)
        {
            return Some("The chat model needs a context window of at least 64K tokens.");
        }
        None
    }
}

/// The role's fallbacks in settings, in order.
pub(crate) fn fallbacks(settings: &Settings, role: Role) -> &[String] {
    settings.fallbacks.get(&role).map_or(&[], Vec::as_slice)
}

/// When `role`'s conversation compacts: half the window up to 100K, or the
/// person's own token count.
pub(crate) fn compaction(settings: &Settings, role: Role) -> CompactionSettings {
    CompactionSettings {
        threshold: settings
            .compaction
            .get(&role)
            .map_or(Threshold::Auto, |&tokens| Threshold::Tokens(tokens)),
        ..CompactionSettings::default()
    }
}

/// Fallbacks stay on their model's side: a local model never hands a
/// pack's text to a provider, and a provider's job never lands on a local
/// runner its batches and prompts were not sized for.
pub(crate) fn same_side(primary: &str, fallback: &str) -> bool {
    let local = |id: &str| is_local_provider(id.split('/').next().unwrap_or_default());
    local(primary) == local(fallback)
}

impl Workbench {
    /// Fallback chains and compaction points. Only changed choices are
    /// checked against the catalog, so an unrelated save still works after a
    /// provider leaves the catalog.
    pub(crate) fn validate_roles(
        &self,
        settings: &Settings,
        current: &Settings,
    ) -> Result<(), String> {
        for (&role, tokens) in &settings.compaction {
            if !role.compacts() || !COMPACTION_TOKENS.contains(tokens) {
                return Err(
                    "Choose a compaction point from 8K to 1M tokens for the chat model.".into(),
                );
            }
        }
        let lead = &settings.lead_model;
        if !lead.is_empty()
            && *lead != current.lead_model
            && let Some(reason) = Role::LeadModel.refuses(&self.resolve_model(lead)?)
        {
            return Err(reason.into());
        }
        for (&role, chain) in &settings.fallbacks {
            if chain.len() > MAX_FALLBACKS {
                return Err("A role falls back to at most two models.".into());
            }
            let primary = role.model(settings);
            if primary.is_empty() && !chain.is_empty() {
                return Err("Choose the role's own model before its fallbacks.".into());
            }
            let changed = fallbacks(current, role) != chain.as_slice();
            for (index, id) in chain.iter().enumerate() {
                if id == primary || chain[..index].contains(id) {
                    return Err("A fallback must be another model.".into());
                }
                if !same_side(primary, id) {
                    return Err(
                        if is_local_provider(primary.split('/').next().unwrap_or_default()) {
                            "A local model falls back only to local models."
                        } else {
                            "A provider's model falls back only to provider models."
                        }
                        .into(),
                    );
                }
                if changed && let Some(reason) = role.refuses(&self.resolve_model(id)?) {
                    return Err(reason.into());
                }
            }
        }
        Ok(())
    }

    /// Which routes answer now: providers with a saved key, the ChatGPT
    /// plans, Claude Code, and the models each local runner lists. Nothing is
    /// sent to a paid provider; a runner that is not running lists nothing.
    pub async fn model_connections(&self) -> Result<Connections, String> {
        let keys = async {
            let mut keys = Vec::new();
            if self.0.environment.portable() {
                return keys;
            }
            for provider in PUBLIC {
                if self.provider_key_ready(provider).await.unwrap_or(false) {
                    keys.push((*provider).to_owned());
                }
            }
            keys
        };
        let chatgpt = async {
            let account = self.0.chatgpt.account().await;
            if !matches!(account, Ok(ChatGptAccount::Connected)) {
                return Vec::new();
            }
            self.plan_ids(CHATGPT_PROVIDER).await
        };
        let codex = async {
            let account = self.0.codex.account().await;
            if !account.is_ok_and(|account| account.state() == CodexState::Connected) {
                return Vec::new();
            }
            self.plan_ids(CODEX_PROVIDER).await
        };
        let claude = async {
            let account = self.0.claude.account().await;
            if account.state != ClaudeState::Ready {
                return (Vec::new(), false);
            }
            let models = self.0.claude.models();
            let ids = models
                .iter()
                .map(|model| format!("{}/{}", claude_code::PROVIDER, model.id))
                .collect();
            (ids, account.pays == Some(ClaudePays::Usage))
        };
        // Asked together: each runner that isn't there takes its own time to refuse.
        let runners =
            futures_util::future::join_all(super::LOCALS.iter().map(|provider| async move {
                let mut rows = Vec::new();
                let listed = local::list(self, &mut rows, provider, "").await.is_ok();
                (listed && !rows.is_empty()).then(|| {
                    let models: Vec<String> = rows.into_iter().map(|row| row.id).collect();
                    ((*provider).to_owned(), models)
                })
            }));
        let (keys, chatgpt, codex, claude, runners) =
            tokio::join!(keys, chatgpt, codex, claude, runners);
        let (claude_code, claude_code_billed) = claude;
        let mut connections = Connections {
            keys,
            chatgpt,
            codex,
            claude_code,
            claude_code_billed,
            ..Connections::default()
        };
        for (provider, models) in runners.into_iter().flatten() {
            connections.local.push(provider, models);
        }
        Ok(connections)
    }

    /// `provider/<id>` of what a plan's account lists; nothing when it cannot
    /// be asked.
    async fn plan_ids(&self, provider: &str) -> Vec<String> {
        self.plan_models(provider)
            .await
            .unwrap_or_default()
            .iter()
            .map(|model| format!("{provider}/{}", model.id))
            .collect()
    }
}

/// What a role's model can be served by right now.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Connections {
    /// Providers with a saved API key.
    pub keys: Vec<String>,
    /// The connected ChatGPT plan's models, `chatgpt/<id>`, in its order.
    pub chatgpt: Vec<String>,
    /// The Codex sign-in's, `openai-codex/<id>`.
    pub codex: Vec<String>,
    /// What Claude Code runs, `claude-code/<id>`, when it is signed in.
    pub claude_code: Vec<String>,
    /// Somebody pays for each of its answers.
    pub claude_code_billed: bool,
    /// Running local runners and the models each lists, `provider/model`.
    pub local: LocalModels,
}

/// Local runners in the order moru probes them.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct LocalModels(Vec<(String, Vec<String>)>);

impl LocalModels {
    pub(crate) fn push(&mut self, provider: String, models: Vec<String>) {
        self.0.push((provider, models));
    }

    pub(crate) fn models(&self) -> impl Iterator<Item = &String> {
        self.0.iter().flat_map(|(_, models)| models)
    }
}

#[cfg(test)]
mod tests;
