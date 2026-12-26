//! The AIs this computer has for a translation, and the two models of each
//! that a run needs.

use std::sync::Mutex;
use std::time::Duration;

use moru_llm::catalog;
use serde::Serialize;
use tokio::time::timeout;
use url::Url;

use super::plan::CODEX_PROVIDER;
use super::presets::{FAMILIES, pair_of, price, sees};
use super::{CHATGPT_PROVIDER, CUSTOM, CatalogEntry, LOCALS, PUBLIC, QWEN, Role, custom, local};
use crate::claude_code::{self, ClaudePays, ClaudeState};
use crate::codex::CodexState;
use crate::signin::{Cause, Problem};
use crate::{ChatGptAccount, Settings, Workbench, lock};

/// Who pays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AiKind {
    Plan,
    /// An API key, or a sign-in that is billed for each answer.
    Key,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AiState {
    Ready,
    SignedOut,
    /// Signed in once; the provider no longer takes it.
    Expired,
    /// The program that has the sign-in is not here.
    NotInstalled,
    TooOld,
    /// Signed in without the permission to use the plan.
    NeedsConsent,
    /// It does not answer now.
    Offline,
    Failed,
}

/// One AI as this computer has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AiConnection {
    pub provider: String,
    pub kind: AiKind,
    pub state: AiState,
    /// Who is signed in, or the organization that is billed.
    pub account: Option<String>,
    /// Why it is not ready, or what threatens one that is, as an error
    /// crosses to the window.
    pub detail: Option<String>,
    /// None when it is not ready, or lists models nobody here can rank.
    pub models: Option<ModelPair>,
}

/// The fast and the strong model of one AI, `provider/model` each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelPair {
    pub fast: String,
    pub strong: String,
    /// The one that reads pictures surest, where it is known.
    pub pictures: Option<String>,
}

/// The last answer, for whoever cannot wait for another.
pub(crate) type Kept = Mutex<Vec<AiConnection>>;

const NOT_SAVED: Problem = Problem::new(
    Cause::Keychain,
    "새로 받은 로그인을 저장하지 못했어요. 앱을 닫으면 다시 로그인해야 해요.",
);

/// How long one of them may take. What was known of it stands in for a late
/// answer.
const PATIENCE: Duration = Duration::from_secs(6);

impl AiConnection {
    fn new(provider: &str, kind: AiKind, state: AiState) -> Self {
        Self {
            provider: provider.to_owned(),
            kind,
            state,
            account: None,
            detail: None,
            models: None,
        }
    }

    /// Why it cannot be used.
    fn stopped(self, problem: Problem) -> Self {
        let state = match problem.cause {
            Cause::Expired => AiState::Expired,
            Cause::Consent => AiState::NeedsConsent,
            Cause::Network => AiState::Offline,
            Cause::NotInstalled => AiState::NotInstalled,
            Cause::TooOld => AiState::TooOld,
            _ => AiState::Failed,
        };
        Self {
            state,
            detail: Some(problem.into()),
            models: None,
            ..self
        }
    }
}

/// `person@example.com · Plus`, as far as both are known.
fn label(email: Option<String>, plan: Option<&str>) -> Option<String> {
    let plan = plan.map(|plan| {
        let mut letters = plan.chars();
        letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        })
    });
    let parts: Vec<String> = [email, plan].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The provider new translations use.
pub(crate) fn in_use(settings: &Settings) -> &str {
    settings
        .translate_model
        .split_once('/')
        .map_or(&settings.ai, |(provider, _)| provider)
}

/// One model for everything, from a server whose list says nothing of what
/// its models are good for: the one in use, else the first that answers in
/// words when `any` will do, or the only one.
fn only(models: &[CatalogEntry], used: &str, any: bool) -> Option<ModelPair> {
    const NOT_CHAT: [&str; 4] = ["embed", "rerank", "bge-", "whisper"];
    let mut ids = models.iter().map(|model| &*model.id);
    let model = ids.clone().find(|id| *id == used).or_else(|| {
        let mut talks = ids.by_ref().filter(|id| {
            let id = id.to_lowercase();
            !NOT_CHAT.iter().any(|word| id.contains(word))
        });
        let first = talks.next()?;
        (any || talks.next().is_none()).then_some(first)
    })?;
    Some(ModelPair {
        fast: model.to_owned(),
        strong: model.to_owned(),
        pictures: None,
    })
}

impl Workbench {
    /// Every AI this computer has, those that work now first. Asked together;
    /// nothing is sent to a paid provider.
    pub async fn ai_connections(&self) -> Result<Vec<AiConnection>, String> {
        let settings = self.settings();
        let (chatgpt, codex, claude, keys, custom, runners) = tokio::join!(
            self.in_time(CHATGPT_PROVIDER, self.chatgpt_connection()),
            self.in_time(CODEX_PROVIDER, self.codex_connection()),
            self.in_time(claude_code::PROVIDER, self.claude_connection()),
            timeout(PATIENCE, self.key_connections(&settings)),
            self.in_time(CUSTOM, self.custom_connection(&settings)),
            futures_util::future::join_all(
                LOCALS
                    .iter()
                    .map(|provider| self.in_time(provider, self.runner(provider, &settings))),
            ),
        );
        let keys = keys.unwrap_or_else(|_| self.kept(|row| PUBLIC.contains(&&*row.provider)));
        // An organization's bill is nobody's first choice.
        let (billed, claude): (Vec<_>, Vec<_>) =
            claude.into_iter().partition(|row| row.kind == AiKind::Key);
        let mut found: Vec<AiConnection> = chatgpt
            .into_iter()
            .chain(codex)
            .chain(claude)
            .chain(keys)
            .chain(custom)
            .chain(billed)
            .chain(runners.into_iter().flatten())
            .collect();
        found.sort_by_key(|row| row.state != AiState::Ready);
        lock(&self.0.ai).clone_from(&found);
        Ok(found)
    }

    /// The two models of `provider`, as it last answered or as this build
    /// knows it. Asks nobody.
    pub fn model_pair(&self, provider: &str) -> Option<ModelPair> {
        let answered = self.kept(|row| row.provider == provider);
        if let Some(pair) = answered.into_iter().find_map(|row| row.models) {
            return Some(pair);
        }
        let listed = |listed: &str| -> Vec<String> {
            catalog()
                .models(listed)
                .unwrap_or_default()
                .iter()
                .filter(|model| model.is_chat())
                .map(|model| format!("{provider}/{}", model.id))
                .collect()
        };
        match provider {
            claude_code::PROVIDER => self.claude_pair(),
            CHATGPT_PROVIDER | CODEX_PROVIDER => pair_of(&listed(CODEX_PROVIDER)),
            _ => {
                let family = FAMILIES.iter().find(|family| family.provider == provider)?;
                let first = |models: &[&str]| {
                    models
                        .iter()
                        .find(|model| {
                            catalog().model(provider, model).is_some()
                                || (provider == "dashscope" && QWEN.contains(*model))
                        })
                        .map(|model| format!("{provider}/{model}"))
                };
                Some(ModelPair {
                    fast: first(family.cheap)?,
                    strong: first(family.mid)?,
                    pictures: first(family.top).filter(|model| sees(model)),
                })
            }
        }
    }

    /// A model of the account `reader` is of that reads pictures surer, for
    /// the person to choose.
    pub(crate) fn better_reader(&self, reader: &str) -> Option<String> {
        let (provider, _) = reader.split_once('/')?;
        let best = self.model_pair(provider)?.pictures?;
        // One the person chose may be the dearer one.
        let dearer = price(&best)? > price(reader)?;
        (best != reader && dearer).then_some(best)
    }

    /// New translations use `provider`, whatever models were named before.
    pub async fn use_ai(&self, provider: String) -> Result<Settings, String> {
        let settings = self.settings_with(&provider)?;
        self.save_settings(settings).await
    }

    /// The person's settings with `provider` in use.
    pub(crate) fn settings_with(&self, provider: &str) -> Result<Settings, String> {
        let pair = self
            .model_pair(provider)
            .ok_or("ai-unknown: This AI lists no model for a translation.")?;
        let mut settings = self.settings();
        // Only the server itself knows what it runs, and it may be off when
        // the app starts.
        let own = provider == CUSTOM || LOCALS.contains(&provider);
        settings.translate_model = if own { pair.fast } else { String::new() };
        settings.review_model.clear();
        settings.terms_model.clear();
        settings.review_merge_model.clear();
        settings.pictures_model.clear();
        for role in [
            Role::TranslateModel,
            Role::ReviewModel,
            Role::TermsModel,
            Role::ReviewMergeModel,
        ] {
            settings.fallbacks.remove(&role);
        }
        settings.ai = provider.to_owned();
        Ok(settings)
    }

    fn claude_pair(&self) -> Option<ModelPair> {
        let models: Vec<String> = self
            .0
            .claude
            .models()
            .iter()
            .map(|model| format!("{}/{}", claude_code::PROVIDER, model.id))
            .collect();
        pair_of(&models)
    }

    fn kept(&self, which: impl Fn(&AiConnection) -> bool) -> Vec<AiConnection> {
        lock(&self.0.ai)
            .iter()
            .filter(|row| which(row))
            .cloned()
            .collect()
    }

    /// `asked`, or what was known of `provider` when that takes too long.
    async fn in_time(
        &self,
        provider: &str,
        asked: impl Future<Output = Option<AiConnection>>,
    ) -> Option<AiConnection> {
        match timeout(PATIENCE, asked).await {
            Ok(row) => row,
            Err(_) => self.kept(|row| row.provider == provider).pop(),
        }
    }

    async fn chatgpt_connection(&self) -> Option<AiConnection> {
        let row = |state| AiConnection::new(CHATGPT_PROVIDER, AiKind::Plan, state);
        match self.0.chatgpt.account().await {
            Ok(ChatGptAccount::Unavailable) => None,
            Ok(ChatGptAccount::SignedOut | ChatGptAccount::SigningIn) => {
                Some(row(AiState::SignedOut))
            }
            Ok(ChatGptAccount::NeedsConsent) => Some(row(AiState::NeedsConsent)),
            Ok(ChatGptAccount::Connected) => {
                let profiles = self.0.chatgpt.profiles().await.unwrap_or_default();
                let account = profiles.into_iter().find_map(|profile| profile.shown());
                let row = AiConnection {
                    account,
                    ..row(AiState::Ready)
                };
                Some(self.with_plan_models(row).await)
            }
            Err(problem) => Some(row(AiState::Failed).stopped(problem)),
        }
    }

    async fn codex_connection(&self) -> Option<AiConnection> {
        let row = |state| AiConnection::new(CODEX_PROVIDER, AiKind::Plan, state);
        match self.0.codex.account().await {
            Ok(account) => {
                let state = match account.state() {
                    CodexState::Unavailable => return None,
                    CodexState::SignedOut | CodexState::SigningIn => AiState::SignedOut,
                    CodexState::Expired => AiState::Expired,
                    CodexState::Connected => AiState::Ready,
                };
                let row = AiConnection {
                    account: label(account.email.clone(), account.plan.as_deref()),
                    detail: account.unsaved.then(|| NOT_SAVED.into()),
                    ..row(state)
                };
                Some(match state {
                    AiState::Ready => self.with_plan_models(row).await,
                    _ => row,
                })
            }
            Err(problem) => Some(row(AiState::Failed).stopped(problem)),
        }
    }

    /// `row` with the pair among the models its account lists now.
    async fn with_plan_models(&self, row: AiConnection) -> AiConnection {
        match self.plan_models(&row.provider).await {
            Ok(models) => {
                let ids: Vec<String> = models
                    .iter()
                    .map(|model| format!("{}/{}", row.provider, model.id))
                    .collect();
                let models = pair_of(&ids);
                AiConnection { models, ..row }
            }
            Err(problem) => row.stopped(problem),
        }
    }

    async fn claude_connection(&self) -> Option<AiConnection> {
        let account = self.ask_claude().await;
        let state = match account.state {
            ClaudeState::Unavailable => return None,
            ClaudeState::NotInstalled => AiState::NotInstalled,
            ClaudeState::TooOld => AiState::TooOld,
            ClaudeState::SignedOut | ClaudeState::SigningIn => AiState::SignedOut,
            ClaudeState::Ready => AiState::Ready,
            ClaudeState::Failed => AiState::Failed,
        };
        let billed = account.pays == Some(ClaudePays::Usage);
        Some(AiConnection {
            account: if billed {
                account.organization.or(account.email)
            } else {
                label(account.email, account.plan.as_deref())
            },
            detail: account.detail,
            models: (state == AiState::Ready)
                .then(|| self.claude_pair())
                .flatten(),
            ..AiConnection::new(
                claude_code::PROVIDER,
                if billed { AiKind::Key } else { AiKind::Plan },
                state,
            )
        })
    }

    /// The providers with a saved key; whether they still take it, only a
    /// call tells.
    async fn key_connections(&self, settings: &Settings) -> Vec<AiConnection> {
        if self.0.environment.portable() {
            return Vec::new();
        }
        let mut found = Vec::new();
        for &provider in PUBLIC {
            let row = |state| AiConnection::new(provider, AiKind::Key, state);
            match self.provider_key_ready(provider).await {
                Ok(true) => found.push(AiConnection {
                    models: self.model_pair(provider),
                    ..row(AiState::Ready)
                }),
                Ok(false) => {}
                // A locked keychain hides them all; the one in use is missed.
                Err(error) if in_use(settings) == provider => {
                    found.push(row(AiState::Failed).stopped(Problem {
                        cause: Cause::Keychain,
                        text: error.into(),
                    }));
                }
                Err(_) => {}
            }
        }
        found
    }

    async fn custom_connection(&self, settings: &Settings) -> Option<AiConnection> {
        let server = Url::parse(&settings.custom_server).ok()?;
        let mut models = Vec::new();
        let listed = custom::list(self, &mut models, "").await;
        let row = AiConnection {
            account: server.host_str().map(str::to_owned),
            ..AiConnection::new(CUSTOM, AiKind::Key, AiState::Ready)
        };
        Some(match listed {
            Ok(()) => AiConnection {
                models: only(&models, &settings.translate_model, false),
                ..row
            },
            Err(error) => AiConnection {
                state: AiState::Offline,
                detail: Some(error),
                ..row
            },
        })
    }

    /// A runner on this computer; one that is not running shows only when it
    /// is the one in use.
    async fn runner(&self, provider: &str, settings: &Settings) -> Option<AiConnection> {
        let mut models = Vec::new();
        let listed = local::list(self, &mut models, provider, "").await;
        let row = |state| AiConnection::new(provider, AiKind::Local, state);
        match listed {
            Ok(()) if !models.is_empty() => Some(AiConnection {
                models: only(&models, &settings.translate_model, true),
                ..row(AiState::Ready)
            }),
            listed if in_use(settings) == provider => Some(AiConnection {
                detail: listed.err(),
                ..row(AiState::Offline)
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
