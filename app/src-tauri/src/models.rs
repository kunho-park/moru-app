mod connections;
mod custom;
mod local;
pub(crate) mod plan;
mod presets;
mod recommend;
mod roles;

pub use connections::{AiConnection, AiKind, AiState, ModelPair};
pub(crate) use connections::{Kept, in_use};
pub use presets::{PresetChoice, PresetResult, SavedPreset};
pub(crate) use presets::{check_saved as check_saved_presets, is_fast};
pub use roles::{Connections, Role};
pub(crate) use roles::{compaction, fallbacks};

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use moru_agent::ModelClient;
use moru_agent::model::EventBoxStream;
use moru_llm::auth::is_claude_token;
use moru_llm::auth::secret::{KeyringBackend, SecretBackend};
use moru_llm::catalog::{InputKind, Thinking};
use moru_llm::{AssistantMessage, Block, Client, Effort, Event, Model, Protocol, Request, catalog};
use moru_translate::TranslationModel;
use moru_translate::model::BoxFuture;
use serde::Serialize;
use url::Url;

use crate::chatgpt::ChatGptClient;
use crate::codex::CodexClient;
use crate::signin::Problem;
use crate::{
    Environment, Settings, Workbench, blocking, claude_code, detail, keychain_entry, lock,
};
use plan::{CODEX_PROVIDER, PlanModel, is_plan_provider};
use recommend::Use;

// Catalog entries also include subscription and first-party CLI routes. An
// explicit public API allowlist prevents them from becoming desktop endpoints.
pub(crate) const PUBLIC: &[&str] = &[
    "anthropic",
    "openai",
    "google",
    "deepseek",
    "dashscope",
    "moonshot",
    "zai",
    "minimax",
    "minimax-cn",
    "xai",
    "mistral",
    "groq",
    "cerebras",
    "openrouter",
    "together",
    "fireworks",
    "huggingface",
    "deepinfra",
    "nvidia",
    "baseten",
    "novita",
    "inception",
    "liquid",
    "sambanova",
    "stepfun",
    "venice",
    "vercel-ai-gateway",
];
pub(crate) const LOCALS: &[&str] = &["ollama", "lm-studio", "vllm", "llama.cpp", "litellm"];
/// The OpenAI-compatible server named in settings (`Settings::custom_server`).
pub(crate) const CUSTOM: &str = "custom";
const DASHSCOPE: &str = "https://dashscope-intl.aliyuncs.com/compatible-mode/v1";
pub(crate) const CHATGPT_PROVIDER: &str = "chatgpt";
const QWEN: &[&str] = &["qwen3-max", "qwen-max", "qwen-plus", "qwen-turbo"];

pub(crate) fn transport() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(150))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(detail)
}

#[derive(Serialize)]
pub struct CatalogEntry {
    id: String,
    name: String,
    context_tokens: Option<u64>,
    input_usd_per_m: Option<f64>,
    output_usd_per_m: Option<f64>,
    tool_calls: Option<bool>,
    efforts: Vec<Effort>,
    /// What moru suggests it for among its provider's models.
    recommended: &'static [Use],
}

impl Workbench {
    /// Bundled public facts and exact selected loopback controls. This never
    /// opens an account, queries a paid provider, or probes every local model.
    pub async fn model_facts(&self, ids: Vec<String>) -> Result<Vec<CatalogEntry>, String> {
        if ids.len() > 12 {
            return Err("Too many model roles.".into());
        }
        let mut out = Vec::with_capacity(ids.len());
        for id in &ids {
            let Some((provider, slug)) = id.split_once('/') else {
                continue;
            };
            if !valid_model_id(slug) || out.iter().any(|item: &CatalogEntry| item.id == *id) {
                continue;
            }
            let claude;
            let facts = if is_public_provider(provider) {
                catalog().model(provider, slug).filter(|m| public_route(m))
            } else if provider == claude_code::PROVIDER {
                claude = self.0.claude.model(slug);
                claude.as_ref()
            } else {
                None
            };
            push_catalog(
                &mut out,
                provider,
                slug,
                facts.map_or(slug, |m| m.name.as_str()),
                "",
                facts,
            );
        }
        let local = local::LocalEfforts::default();
        futures_util::future::join_all(out.iter_mut().filter_map(|row| {
            let (provider, slug) = row.id.split_once('/')?;
            let lookup = &local;
            let efforts = &mut row.efforts;
            is_local_provider(provider).then_some(async move {
                // A disconnected local runner must not hide the other roles.
                *efforts = lookup.get(self, provider, slug).await.unwrap_or_default();
            })
        }))
        .await;
        Ok(out)
    }

    pub async fn model_catalog(
        &self,
        provider: String,
        query: String,
    ) -> Result<Vec<CatalogEntry>, String> {
        let query = query.trim().to_lowercase();
        let mut result = Vec::new();
        if is_plan_provider(&provider) {
            // The signed-in account's catalog is authoritative, including order.
            let models = self.plan_models(&provider).await?;
            let recommended =
                recommend::among(&provider, models.iter().map(|model| model.id.as_str()));
            for model in &models {
                if let Some(row) =
                    push_catalog(&mut result, &provider, &model.id, &model.name, &query, None)
                {
                    row.context_tokens = model.context_window;
                    row.efforts = model.efforts.clone();
                    row.recommended = recommended.uses(&model.id);
                }
            }
            return Ok(result);
        }
        if provider == claude_code::PROVIDER {
            let models = self.0.claude.models();
            let recommended =
                recommend::among(&provider, models.iter().map(|model| model.id.as_str()));
            for model in &models {
                let row = push_catalog(
                    &mut result,
                    &provider,
                    &model.id,
                    &model.name,
                    &query,
                    Some(model),
                );
                if let Some(row) = row {
                    row.recommended = recommended.uses(&model.id);
                }
            }
            return Ok(result);
        }
        if provider == CUSTOM {
            custom::list(self, &mut result, &query).await?;
        } else if is_local_provider(&provider) {
            local::list(self, &mut result, &provider, &query).await?;
        } else if !self.0.environment.portable() {
            if !provider.is_empty() && !is_public_provider(&provider) {
                return Err("Choose a supported public API or local provider.".into());
            }
            for &id in PUBLIC
                .iter()
                .filter(|&&id| provider.is_empty() || id == provider)
            {
                if id == "dashscope" {
                    for &name in QWEN {
                        push_catalog(&mut result, id, name, name, &query, None);
                    }
                } else if let Some(models) = catalog().models(id) {
                    let models = models.iter().filter(|model| public_route(model));
                    let recommended =
                        recommend::among(id, models.clone().map(|model| model.id.as_str()));
                    for model in models {
                        if let Some(row) = push_catalog(
                            &mut result,
                            id,
                            &model.id,
                            &model.name,
                            &query,
                            Some(model),
                        ) {
                            row.recommended = recommended.uses(&model.id);
                        }
                    }
                }
            }
        } else if !provider.is_empty() {
            return Err("The QA host only permits a configured loopback model server.".into());
        }
        result.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        result.dedup_by(|a, b| a.id == b.id);
        Ok(result)
    }

    /// Only changed explicit choices need validation. Unrelated saves and
    /// removing a preference work even after a server is offline or signed out.
    pub(crate) async fn validate_model_efforts(&self, settings: &Settings) -> Result<(), String> {
        let changed: Vec<_> = {
            let prefs = lock(&self.0.preferences);
            settings
                .model_efforts
                .iter()
                .filter(|(id, effort)| prefs.settings.model_efforts.get(*id) != Some(*effort))
                .collect()
        };
        let mut accounts: Vec<(String, Vec<PlanModel>)> = Vec::new();
        let local = local::LocalEfforts::default();
        for (id, &level) in changed {
            let mut model = self.resolve_model(id)?;
            if is_plan_provider(&model.provider) {
                if !accounts.iter().any(|(plan, _)| *plan == model.provider) {
                    let listed = self.plan_models(&model.provider).await?;
                    accounts.push((model.provider.clone(), listed));
                }
                if !accounts
                    .iter()
                    .filter(|(plan, _)| *plan == model.provider)
                    .flat_map(|(_, rows)| rows)
                    .any(|row| row.id == model.id && row.efforts.contains(&level))
                {
                    return Err(unsupported_effort(&model, level));
                }
            } else {
                self.check_http_effort(&mut model, level, &local).await?;
            }
        }
        Ok(())
    }

    /// Whether this app can sign in to `provider`'s plan at all.
    fn plan_configured(&self, provider: &str) -> bool {
        if provider == CODEX_PROVIDER {
            self.0.codex.configured()
        } else {
            self.0.chatgpt.configured()
        }
    }

    /// What the account signed in to `provider`'s plan lists.
    async fn plan_models(&self, provider: &str) -> Result<Vec<PlanModel>, Problem> {
        if provider == CODEX_PROVIDER {
            self.0.codex.catalog().await
        } else {
            self.0.chatgpt.catalog().await
        }
    }

    async fn check_http_effort(
        &self,
        model: &mut Model,
        level: Effort,
        local: &local::LocalEfforts,
    ) -> Result<(), String> {
        if is_local_provider(&model.provider) {
            let efforts = local.get(self, &model.provider, &model.id).await?;
            model.reasoning = !efforts.is_empty();
            model.thinking = Some(Thinking {
                efforts,
                ..Default::default()
            });
        }
        if model.configurable_efforts().any(|e| e == level) {
            Ok(())
        } else {
            Err(unsupported_effort(model, level))
        }
    }

    pub async fn set_provider_key(&self, provider: String, key: String) -> Result<(), String> {
        if self.0.environment.portable() {
            return Err(
                "The portable QA host cannot access the OS keychain. Use a local model.".into(),
            );
        }
        if !is_public_provider(&provider) && provider != CUSTOM {
            return Err("This provider does not accept a public API key here.".into());
        }
        let key = key.trim();
        if is_claude_token(key) {
            return Err(
                "claude-token: Claude 로그인 토큰이에요. API 키가 아니라 Claude Code로 연결해요."
                    .into(),
            );
        }
        if !key.is_empty() && !valid_key(key) {
            return Err("Enter a provider API key, not a subscription or CLI credential.".into());
        }
        let entry = provider_entry(&provider);
        let key = key.to_owned();
        let this = self.clone();
        blocking(move || {
            if key.is_empty() {
                KeyringBackend.delete(&entry)
            } else {
                KeyringBackend.set(&entry, &key)
            }
            .map_err(|_| "Could not update the OS keychain.")?;
            this.account_changed();
            Ok(())
        })
        .await
    }

    pub(crate) fn resolve_model(&self, id: &str) -> Result<Model, String> {
        let (provider, name) = id
            .split_once('/')
            .ok_or("Choose a model in provider/model form.")?;
        if !valid_model_id(name) {
            return Err("Invalid model name.".into());
        }
        if provider == CUSTOM {
            let base = self.custom_server()?;
            return Ok(Model::unlisted(
                CUSTOM,
                name,
                Protocol::OpenAiCompletions,
                base.as_str().trim_end_matches('/'),
            ));
        }
        if is_local_provider(provider) {
            let (origin, protocol) = self.local_route(provider)?;
            let base = if protocol == Protocol::OllamaChat {
                origin
            } else {
                origin.join("/v1").map_err(detail)?
            };
            return Ok(Model::unlisted(
                provider,
                name,
                protocol,
                base.as_str().trim_end_matches('/'),
            ));
        }
        if self.0.environment.portable() {
            return Err("The QA host only permits a configured loopback model server.".into());
        }
        if is_plan_provider(provider) {
            if !valid_chatgpt_model_id(name) {
                return Err("올바른 ChatGPT 모델을 선택해요.".into());
            }
            if !self.plan_configured(provider) {
                return Err("이 앱에서는 ChatGPT 요금제를 연결할 수 없어요.".into());
            }
            // This is only lexical validation for saved settings/job scans. The
            // account's live catalog is checked before connecting for inference.
            if provider == CODEX_PROVIDER {
                return Ok(plan::codex_model(name));
            }
            return Ok(Model::unlisted(
                CHATGPT_PROVIDER,
                name,
                Protocol::Other("chatgpt-plan-responses".into()),
                "",
            ));
        }
        if provider == claude_code::PROVIDER {
            return self
                .0
                .claude
                .model(name)
                .ok_or_else(|| "Claude Code에서 쓸 모델을 다시 선택해요.".into());
        }
        if provider == "dashscope" && QWEN.contains(&name) {
            return Ok(Model::unlisted(
                provider,
                name,
                Protocol::OpenAiCompletions,
                DASHSCOPE,
            ));
        }
        if is_public_provider(provider)
            && let Some(model) = catalog()
                .model(provider, name)
                .filter(|model| public_route(model))
        {
            return Ok(model.clone());
        }
        Err("model-unknown: This model is not in the supported public API catalog.".into())
    }

    fn local_route(&self, provider: &str) -> Result<(Url, Protocol), String> {
        let (port, protocol) = match provider {
            "ollama" => (11434, Protocol::OllamaChat),
            "lm-studio" => (1234, Protocol::OpenAiCompletions),
            "vllm" => (8000, Protocol::OpenAiCompletions),
            "llama.cpp" => (8080, Protocol::OpenAiCompletions),
            "litellm" => (4000, Protocol::OpenAiCompletions),
            _ => return Err("Unsupported local provider.".into()),
        };
        let origin = match &self.0.environment {
            Environment::Native { .. } => {
                Url::parse(&format!("http://127.0.0.1:{port}")).map_err(detail)?
            }
            Environment::Portable { model_origin, .. } => model_origin
                .clone()
                .ok_or("No local model origin was configured for the QA host.")?,
        };
        Ok((origin, protocol))
    }

    pub(crate) async fn load_model(&self, id: &str) -> Result<ApprovedClient, String> {
        let effort = lock(&self.0.preferences)
            .settings
            .model_efforts
            .get(id)
            .copied();
        self.connect_model_with_effort(self.resolve_model(id)?, effort)
            .await
    }

    pub(crate) async fn load_vision_model(&self, id: &str) -> Result<ApprovedClient, String> {
        if self.0.environment.portable() && !id.starts_with("lm-studio/") {
            return Err("Choose lm-studio/<model> for portable picture analysis.".into());
        }
        let mut model = self.resolve_model(id)?;
        if reads_only_text(&model) {
            return Err("요금제 연결은 텍스트만 지원해요. 이미지용 모델을 선택해요.".into());
        }
        if is_local_provider(&model.provider) {
            // An unlisted loopback model has no capability metadata. Here the
            // user selected it specifically for vision, so send the real image.
            model.input.push(InputKind::Image);
        } else if !model.accepts_images() {
            return Err("Choose a model that accepts images.".into());
        }
        // Picture analysis explicitly disables reasoning; a stale text setting
        // is irrelevant and should not even trigger a capability lookup here.
        self.connect_model_with_effort(model, None).await
    }

    pub(crate) async fn connect_model(&self, model: Model) -> Result<ApprovedClient, String> {
        let id = format!("{}/{}", model.provider, model.id);
        let level = lock(&self.0.preferences)
            .settings
            .model_efforts
            .get(&id)
            .copied();
        self.connect_model_with_effort(model, level).await
    }

    pub(crate) async fn connect_model_with_effort(
        &self,
        mut model: Model,
        effort: Option<Effort>,
    ) -> Result<ApprovedClient, String> {
        if model.provider == CHATGPT_PROVIDER {
            return Ok(ApprovedClient::ChatGpt(
                self.0.chatgpt.connect(model, effort).await?,
            ));
        }
        if model.provider == CODEX_PROVIDER {
            return Ok(ApprovedClient::Codex(
                self.0.codex.connect(model, effort).await?,
            ));
        }
        if model.provider == claude_code::PROVIDER {
            if let Some(level) = effort
                && !model.configurable_efforts().any(|e| e == level)
            {
                return Err(unsupported_effort(&model, level));
            }
            return Ok(ApprovedClient::ClaudeCode(Box::new(
                self.0.claude.connect(model, effort).await?,
            )));
        }
        if let Some(level) = effort {
            self.check_http_effort(&mut model, level, &local::LocalEfforts::default())
                .await?;
        }
        let key = if is_local_provider(&model.provider) {
            None
        } else if model.provider == CUSTOM {
            self.custom_key().await?
        } else {
            Some(self.provider_key(&model.provider).await?)
        };
        let redact = key.as_deref().map(Arc::<str>::from);
        let client = Client::with_http_client(model, key, self.0.model_transport.clone())
            .with_default_effort(effort);
        Ok(ApprovedClient::Http {
            client: Box::new(client),
            redact,
        })
    }

    pub(crate) async fn provider_key(&self, provider: &str) -> Result<String, String> {
        self.lookup_provider_key(provider).await?.ok_or_else(|| {
            format!("key-missing: Save an API key for {provider} in Settings first.")
        })
    }

    pub(crate) async fn provider_key_ready(&self, provider: &str) -> Result<bool, String> {
        self.lookup_provider_key(provider)
            .await
            .map(|key| key.is_some())
    }

    async fn lookup_provider_key(&self, provider: &str) -> Result<Option<String>, String> {
        if self.0.environment.portable() || !(is_public_provider(provider) || provider == CUSTOM) {
            return Err("A public provider API key is not available here.".into());
        }
        let entry = provider_entry(provider);
        let key = blocking(move || {
            KeyringBackend
                .get(&entry)
                .map_err(|_| "Could not read the OS keychain.".into())
        })
        .await?;
        Ok(key.filter(|key| valid_key(key)))
    }

    /// The custom server's base URL.
    pub(crate) fn custom_server(&self) -> Result<Url, String> {
        let saved = lock(&self.0.preferences).settings.custom_server.clone();
        if saved.is_empty() {
            return Err("Save the custom server's address in Settings first.".into());
        }
        let base = custom_base(&saved)?;
        let loopback = base.host().is_some_and(|host| match host {
            url::Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
            url::Host::Ipv4(ip) => ip.is_loopback(),
            url::Host::Ipv6(ip) => ip.is_loopback(),
        });
        // The QA host reaches only this machine.
        if self.0.environment.portable() && !loopback {
            return Err("The QA host only permits a configured loopback model server.".into());
        }
        Ok(base)
    }

    /// The custom server's saved key; the server may not need one.
    pub(crate) async fn custom_key(&self) -> Result<Option<String>, String> {
        if self.0.environment.portable() {
            return Ok(None);
        }
        self.lookup_provider_key(CUSTOM).await
    }

    /// Save the custom server's address, and its key when `key` is given
    /// (empty removes it). An empty address forgets the server.
    pub async fn set_custom_server(
        &self,
        url: String,
        key: Option<String>,
    ) -> Result<Settings, String> {
        let url = url.trim();
        let base = if url.is_empty() {
            String::new()
        } else {
            custom_base(url)?.as_str().trim_end_matches('/').to_owned()
        };
        if let Some(key) = key {
            self.set_provider_key(CUSTOM.into(), key).await?;
        }
        let this = self.clone();
        blocking(move || this.change_settings(|settings| settings.custom_server = base)).await
    }
}

/// An address for an OpenAI-compatible API, `/v1` and all: http or https,
/// with no credentials, query or fragment that a request would carry along.
pub(crate) fn custom_base(raw: &str) -> Result<Url, String> {
    Url::parse(raw.trim())
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| "Enter the server's address, like https://example.com/v1.".into())
}

fn unsupported_effort(model: &Model, level: Effort) -> String {
    format!(
        "{}/{}에서 추론 강도 {level}를 지원하지 않아요. 모델 설정을 확인해 주세요.",
        model.provider, model.id
    )
}

fn push_catalog<'a>(
    out: &'a mut Vec<CatalogEntry>,
    provider: &str,
    id: &str,
    name: &str,
    query: &str,
    model: Option<&Model>,
) -> Option<&'a mut CatalogEntry> {
    let id = format!("{provider}/{id}");
    if query.is_empty() || id.to_lowercase().contains(query) || name.to_lowercase().contains(query)
    {
        // The card in force at peak hours and below any long-context tier:
        // what moru's short requests pay, and the price the budget uses too.
        let rates = model
            .map(|m| moru_llm::cost::effective_token_cost(&m.cost, None))
            .filter(|rates| rates.input > 0.0 || rates.output > 0.0);
        out.push(CatalogEntry {
            name: if name.is_empty() {
                id.clone()
            } else {
                name.to_owned()
            },
            id,
            context_tokens: model.and_then(|m| m.context_window),
            input_usd_per_m: rates.map(|rates| rates.input),
            output_usd_per_m: rates.map(|rates| rates.output),
            tool_calls: model.and_then(|m| m.supports_tools),
            efforts: model.map_or_else(Vec::new, |m| m.configurable_efforts().collect()),
            recommended: &[],
        });
        return out.last_mut();
    }
    None
}

fn public_route(model: &Model) -> bool {
    model.is_chat()
        && valid_model_id(&model.id)
        && matches!(
            model.protocol,
            Protocol::OpenAiCompletions
                | Protocol::OpenRouter
                | Protocol::OpenAiResponses
                | Protocol::AnthropicMessages
                | Protocol::GoogleGenerativeAi
        )
        && Url::parse(&model.base_url).is_ok_and(|url| {
            url.scheme() == "https"
                && url.domain().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
}

pub(super) fn valid_model_id(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && !id.contains("://")
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"./_:-+@".contains(&byte))
}

pub(crate) fn valid_chatgpt_model_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    id.len() <= 200
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

pub(crate) fn is_local_provider(provider: &str) -> bool {
    LOCALS.contains(&provider)
}

pub(crate) fn is_public_provider(provider: &str) -> bool {
    PUBLIC.contains(&provider)
}

pub(crate) fn valid_key(key: &str) -> bool {
    (8..=4096).contains(&key.len())
        && key.bytes().all(|byte| byte.is_ascii_graphic())
        && !is_claude_token(key)
        && !key.starts_with("ya29.")
        && !key.starts_with("eyJ")
}

fn provider_entry(provider: &str) -> String {
    keychain_entry(&format!("api-key:{provider}"))
}

/// Desktop-only wrapper: preserve provider status and retry flags without
/// letting a provider diagnostic echo the saved credential back over IPC.
pub(crate) enum ApprovedClient {
    Http {
        client: Box<Client>,
        redact: Option<Arc<str>>,
    },
    ChatGpt(ChatGptClient),
    Codex(CodexClient),
    /// The person's Claude Code, on whichever account it is signed in to.
    ClaudeCode(Box<Client>),
}

impl ApprovedClient {
    pub(crate) fn facts(&self) -> &Model {
        match self {
            Self::Http { client, .. } | Self::ClaudeCode(client) => client.model(),
            Self::ChatGpt(client) => client.model(),
            Self::Codex(client) => client.model(),
        }
    }
}

/// An account's models read no pictures here.
pub(crate) fn reads_only_text(model: &Model) -> bool {
    is_plan_provider(&model.provider) || model.provider == claude_code::PROVIDER
}

pub(crate) fn rated(model: &Model) -> bool {
    let rate = model.cost.rates;
    rate.input > 0.0 || rate.output > 0.0
}

/// A missing rate card alone is not evidence of free inference.
pub(crate) fn free_api(model: &Model) -> bool {
    model.provider == "openrouter"
        && (model.id == "openrouter/free" || model.id.ends_with(":free"))
        && model.cost == Default::default()
}

impl Workbench {
    /// Whether what a job on `id` (`provider/model`) cost is a real figure.
    pub(crate) fn price_known(&self, id: &str) -> bool {
        match id.split_once('/') {
            Some((claude_code::PROVIDER, name)) => {
                self.0.claude.model(name).as_ref().is_some_and(rated)
            }
            _ => catalog_price_known(id),
        }
    }
}

pub(crate) fn catalog_price_known(id: &str) -> bool {
    id.split_once('/')
        .filter(|(provider, _)| is_public_provider(provider))
        .and_then(|(provider, model)| catalog().model(provider, model))
        .is_some_and(rated)
}

/// Whether jobs on `id` (`provider/model`) may go slow: its catalog route
/// has a batch endpoint. Saved keys are never subscription logins
/// ([`valid_key`]), so the route decides.
pub(crate) fn batch_route(id: &str) -> bool {
    id.split_once('/')
        .filter(|(provider, _)| is_public_provider(provider))
        .and_then(|(provider, model)| catalog().model(provider, model))
        .is_some_and(|model| moru_llm::batch::Route::of(model).is_some())
}

impl TranslationModel for ApprovedClient {
    fn id(&self) -> String {
        format!("{}/{}", self.facts().provider, self.facts().id)
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(async move {
            match self {
                Self::ChatGpt(client) => client.complete(request).await,
                Self::Codex(client) => client.complete(request).await,
                Self::ClaudeCode(client) => {
                    let mut message = client.complete(request).await;
                    claude_code::name_cause(&mut message);
                    message
                }
                Self::Http { client, redact } => {
                    let mut message = client.complete(request).await;
                    if let Some(key) = redact.as_deref() {
                        redact_message(&mut message, key);
                    }
                    message
                }
            }
        })
    }

    /// A plan call costs nothing per call.
    fn ceiling_usd(&self, request: &Request) -> f64 {
        match self {
            Self::Http { client, .. } | Self::ClaudeCode(client) => client.ceiling_usd(request),
            Self::ChatGpt(_) | Self::Codex(_) => 0.0,
        }
    }

    fn sees(&self) -> bool {
        match self {
            Self::Http { client, .. } => client.model().accepts_images(),
            Self::Codex(client) => client.model().accepts_images(),
            // These connections take only text.
            Self::ChatGpt(_) | Self::ClaudeCode(_) => false,
        }
    }

    /// Slow mode's endpoint: an API key on Anthropic's or OpenAI's own route.
    fn batches(&self) -> Option<Arc<dyn moru_translate::RemoteBatches>> {
        match self {
            Self::Http { client, redact } => crate::slow::batches(client, redact.clone()),
            Self::ChatGpt(_) | Self::Codex(_) | Self::ClaudeCode(_) => None,
        }
    }
}

impl ModelClient for ApprovedClient {
    fn model(&self) -> &Model {
        self.facts()
    }

    fn stream(&self, request: &Request) -> EventBoxStream {
        let (client, redact) = match self {
            Self::ChatGpt(client) => return client.stream(request),
            Self::Codex(client) => return client.stream(request),
            Self::ClaudeCode(client) => {
                return Box::pin(client.stream(request).map(|mut event| {
                    if let Event::Error { message, .. } = &mut event {
                        claude_code::name_cause(message);
                    }
                    event
                }));
            }
            Self::Http { client, redact } => (client, redact),
        };
        let stream = client.stream(request);
        let Some(key) = redact.clone() else {
            return Box::pin(stream);
        };
        Box::pin(stream.map(move |mut event| {
            redact_event(&mut event, &key);
            event
        }))
    }
}

pub(crate) fn redact_event(event: &mut Event, key: &str) {
    match event {
        Event::Error { message, .. } | Event::Done { message, .. } => redact_message(message, key),
        Event::TextDelta { delta, .. } | Event::TextEnd { content: delta, .. } => {
            redact_text(delta, key)
        }
        _ => {}
    }
}

pub(crate) fn redact_text(text: &mut String, key: &str) {
    if text.contains(key) {
        *text = text.replace(key, "<redacted>");
    }
}

pub(crate) fn redact_message(message: &mut AssistantMessage, key: &str) {
    if let Some(text) = &mut message.error_message {
        redact_text(text, key)
    }
    for block in &mut message.content {
        if let Block::Text { text, .. } = block {
            redact_text(text, key)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_shows_for_models_with_long_context_or_off_peak_rates() {
        let mut out = Vec::new();
        for id in [
            "anthropic/claude-haiku-5-5",
            "openai/gpt-6-luna",
            "deepseek/deepseek-v4-flash",
        ] {
            let (provider, slug) = id.split_once('/').unwrap();
            let model = catalog().model(provider, slug);
            assert!(model.is_some(), "{id}");
            push_catalog(&mut out, provider, slug, "", "", model);
        }
        // The plan's models have no API price.
        push_catalog(&mut out, CHATGPT_PROVIDER, "gpt-5.5", "", "", None);
        let prices: Vec<_> = out
            .iter()
            .map(|row| (row.input_usd_per_m, row.output_usd_per_m))
            .collect();
        assert_eq!(
            prices,
            [
                (Some(0.1), Some(0.5)),
                (Some(0.1), Some(0.5)),
                (Some(0.3), Some(1.2)),
                (None, None)
            ]
        );
    }
}
