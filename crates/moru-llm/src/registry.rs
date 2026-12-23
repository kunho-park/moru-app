//! Provider + model + credential → [`Client`] (omp
//! `coding-agent/src/config/model-registry.ts`: a model is usable with a
//! caller key, an environment variable, a stored key or login from an
//! [`AuthStore`], or a keyless provider).
//!
//! Local servers (Ollama, LM Studio, vLLM, llama.cpp, LiteLLM, any
//! OpenAI-compatible URL) have no catalog rows; their models are whatever the
//! server serves, so any id resolves to an unlisted model on the server's
//! protocol.
//!
//! `claude-code` is no server at all but the person's own program
//! ([`crate::claude_code`]); it is looked for, and asked who is signed in,
//! when a client is built.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::auth::{AuthStore, CLAUDE_TOKEN, default_data_dir, is_claude_token};
use crate::catalog::{Model, Protocol, catalog};
use crate::claude_code::{self, ClaudeCode, Pick};
use crate::client::Client;

/// The provider id for "an OpenAI-compatible server at this URL".
pub const CUSTOM_PROVIDER: &str = "custom";

type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Why a client could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    UnknownProvider(String),
    /// No catalog row and no way to guess the protocol (no base URL).
    UnknownModel {
        provider: String,
        model: String,
    },
    UnsupportedProtocol {
        provider: String,
        model: String,
        protocol: String,
    },
    MissingApiKey {
        provider: String,
        env_vars: Vec<String>,
    },
    /// The credential store could not be read.
    Credential {
        provider: String,
        message: String,
    },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::UnknownProvider(provider) => write!(f, "unknown provider `{provider}`"),
            RegistryError::UnknownModel { provider, model } => {
                write!(f, "`{provider}` has no model `{model}` in the catalog")
            }
            RegistryError::UnsupportedProtocol {
                provider,
                model,
                protocol,
            } => write!(
                f,
                "`{provider}/{model}` speaks `{protocol}`, which moru does not support yet"
            ),
            RegistryError::MissingApiKey { provider, env_vars } if env_vars.is_empty() => {
                write!(f, "`{provider}` needs an API key")
            }
            RegistryError::MissingApiKey { provider, env_vars } => write!(
                f,
                "`{provider}` needs an API key: set {} or pass one",
                env_vars.join(" or ")
            ),
            RegistryError::Credential { provider, message } => {
                write!(f, "`{provider}` credentials: {message}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// A local server moru knows how to reach without a catalog row.
struct LocalServer {
    protocol: Protocol,
    base_url: String,
}

/// Where a keyless local provider listens, honouring the same environment
/// variables omp reads.
fn local_server(provider: &str, env: &EnvLookup) -> Option<LocalServer> {
    let configured = |name: &str| {
        env(name)
            .map(|value| value.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let (protocol, base_url) = match provider {
        "ollama" => (
            Protocol::OllamaChat,
            configured("OLLAMA_BASE_URL")
                .or_else(|| configured("OLLAMA_HOST").and_then(|host| normalize_ollama_host(&host)))
                .unwrap_or_else(|| "http://127.0.0.1:11434".into()),
        ),
        "lm-studio" => (
            Protocol::OpenAiCompletions,
            configured("LM_STUDIO_BASE_URL").unwrap_or_else(|| "http://127.0.0.1:1234/v1".into()),
        ),
        "vllm" => (
            Protocol::OpenAiCompletions,
            "http://127.0.0.1:8000/v1".into(),
        ),
        "llama.cpp" => (
            Protocol::OpenAiCompletions,
            format!(
                "{}/v1",
                configured("LLAMA_CPP_BASE_URL")
                    .unwrap_or_else(|| "http://127.0.0.1:8080".into())
                    .trim_end_matches('/')
                    .trim_end_matches("/v1")
            ),
        ),
        "litellm" => (
            Protocol::OpenAiCompletions,
            configured("LITELLM_BASE_URL").unwrap_or_else(|| "http://localhost:4000/v1".into()),
        ),
        CUSTOM_PROVIDER => (Protocol::OpenAiCompletions, String::new()),
        _ => return None,
    };
    Some(LocalServer { protocol, base_url })
}

/// `OLLAMA_HOST` may be `host`, `host:port`, `:port` or a URL.
fn normalize_ollama_host(value: &str) -> Option<String> {
    let candidate = if value.contains("://") {
        value.to_owned()
    } else if let Some(rest) = value.strip_prefix("//") {
        format!("http://{rest}")
    } else if value.starts_with(':') {
        format!("http://127.0.0.1{value}")
    } else {
        format!("http://{value}")
    };
    let (scheme, rest) = candidate.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = rest.split('/').next()?;
    if host.is_empty() {
        return None;
    }
    let has_port = host
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.chars().all(|c| c.is_ascii_digit()));
    if !has_port && scheme == "http" {
        Some(format!("http://{host}:11434"))
    } else {
        Some(format!("{scheme}://{host}"))
    }
}

/// What a provider looks like to moru.
#[derive(Clone, Debug)]
pub struct ProviderInfo {
    pub id: String,
    pub label: Option<String>,
    pub protocol: Option<Protocol>,
    pub base_url: Option<String>,
    pub env_vars: Vec<String>,
    pub keyless: bool,
    pub model_count: usize,
}

/// Every provider moru can name: catalog providers, rule-only providers and
/// the local servers.
pub fn providers() -> Vec<ProviderInfo> {
    let env: EnvLookup = Arc::new(|name: &str| std::env::var(name).ok());
    let mut ids: Vec<String> = catalog().provider_ids().map(str::to_owned).collect();
    for local in [
        "ollama",
        "lm-studio",
        "vllm",
        "llama.cpp",
        "litellm",
        claude_code::PROVIDER,
    ] {
        if !ids.iter().any(|id| id == local) {
            ids.push(local.to_owned());
        }
    }
    ids.sort();
    ids.iter().map(|id| provider_info(id, &env)).collect()
}

fn dominant_route(models: &[Model]) -> Option<(Protocol, String)> {
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for model in models
        .iter()
        .filter(|model| model.is_chat() && model.protocol.is_supported())
    {
        *counts
            .entry((model.protocol.as_str().to_owned(), model.base_url.clone()))
            .or_default() += 1;
    }
    counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|((protocol, base_url), _)| (Protocol::parse(&protocol), base_url))
}

/// The models moru can list for `provider`; none for a server that has its
/// own.
pub fn models(provider: &str) -> Option<&'static [Model]> {
    if provider == claude_code::PROVIDER {
        return Some(claude_code::models());
    }
    catalog().models(provider)
}

/// `id` (`provider/model`) with the model's full name in place of a short one,
/// for whatever outlives today: `claude-code/haiku` is another model next year.
pub fn full_name(id: &str) -> String {
    id.split_once('/')
        .filter(|(provider, _)| *provider == claude_code::PROVIDER)
        .and_then(|(provider, name)| Some(format!("{provider}/{}", claude_code::model(name)?.id)))
        .unwrap_or_else(|| id.to_owned())
}

fn provider_info(id: &str, env: &EnvLookup) -> ProviderInfo {
    let rule = catalog().rule(id);
    let models = models(id).unwrap_or_default();
    let local = local_server(id, env);
    let route = dominant_route(models);
    ProviderInfo {
        id: id.to_owned(),
        label: rule.and_then(|rule| rule.label.clone()),
        protocol: local
            .as_ref()
            .map(|local| local.protocol.clone())
            .or_else(|| route.as_ref().map(|route| route.0.clone())),
        base_url: local
            .as_ref()
            .map(|local| local.base_url.clone())
            .filter(|url| !url.is_empty())
            .or_else(|| route.map(|route| route.1)),
        env_vars: rule.map(|rule| rule.env_vars.clone()).unwrap_or_default(),
        keyless: local.is_some()
            || id == claude_code::PROVIDER
            || rule.is_some_and(|rule| rule.keyless),
        model_count: models.len(),
    }
}

/// Builds a [`Client`] for `provider/model`.
pub struct ClientBuilder {
    provider: String,
    model: String,
    api_key: Option<String>,
    base_url: Option<String>,
    env: EnvLookup,
    auth: Option<AuthStore>,
}

/// Starts building a client; see [`ClientBuilder::build`].
pub fn client(provider: &str, model: &str) -> ClientBuilder {
    ClientBuilder {
        provider: provider.to_owned(),
        model: model.to_owned(),
        api_key: None,
        base_url: None,
        env: Arc::new(|name: &str| std::env::var(name).ok()),
        auth: None,
    }
}

impl ClientBuilder {
    /// Use this key instead of the provider's environment variables.
    pub fn api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into()).filter(|key: &String| !key.trim().is_empty());
        self
    }

    /// Talk to this server instead of the catalog's (a proxy, a LAN box, the
    /// `custom` provider's URL).
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = Some(url.into()).filter(|url: &String| !url.trim().is_empty());
        self
    }

    /// Read environment variables through `lookup` (tests, sandboxes).
    pub fn env(mut self, lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        self.env = Arc::new(lookup);
        self
    }

    /// Fall back to this store's API keys and logins when the environment
    /// has no key.
    pub fn auth(mut self, store: &AuthStore) -> Self {
        self.auth = Some(store.clone());
        self
    }

    /// The model this builder resolves to, without a credential check.
    pub fn resolve_model(&self) -> Result<Model, RegistryError> {
        if self.provider == claude_code::PROVIDER {
            return claude_code::model(&self.model).ok_or_else(|| RegistryError::UnknownModel {
                provider: self.provider.clone(),
                model: self.model.clone(),
            });
        }
        let catalog = catalog();
        let local = local_server(&self.provider, &self.env);
        let rule = catalog.rule(&self.provider);
        let listed = catalog.models(&self.provider);
        if local.is_none() && rule.is_none() && listed.is_none() {
            return Err(RegistryError::UnknownProvider(self.provider.clone()));
        }
        let mut model = match catalog.model(&self.provider, &self.model) {
            Some(model) => model.clone(),
            None => {
                let (protocol, base_url) = match (&local, listed.and_then(dominant_route)) {
                    (Some(local), _) => (local.protocol.clone(), local.base_url.clone()),
                    (None, Some(route)) => route,
                    (None, None) => {
                        return Err(RegistryError::UnknownModel {
                            provider: self.provider.clone(),
                            model: self.model.clone(),
                        });
                    }
                };
                Model::unlisted(&self.provider, &self.model, protocol, &base_url)
            }
        };
        if let Some(base_url) = &self.base_url {
            model.base_url = base_url.clone();
        }
        if model.base_url.is_empty() {
            return Err(RegistryError::UnknownModel {
                provider: self.provider.clone(),
                model: self.model.clone(),
            });
        }
        if !model.protocol.is_supported() {
            return Err(RegistryError::UnsupportedProtocol {
                provider: self.provider.clone(),
                model: self.model.clone(),
                protocol: model.protocol.as_str().to_owned(),
            });
        }
        Ok(model)
    }

    /// The person's Claude Code with `model`, if it is ready.
    fn claude_code(&self, model: Model) -> Result<Client, RegistryError> {
        let failed = |message: String| RegistryError::Credential {
            provider: self.provider.clone(),
            message,
        };
        let data = match &self.auth {
            Some(store) => Some(store.data_dir().to_owned()),
            None => default_data_dir(&self.env, std::env::home_dir().as_deref()),
        }
        .ok_or_else(|| failed("no data directory: set MORU_DATA_DIR".into()))?;
        let code = ClaudeCode::new(data.join(claude_code::PROVIDER), Pick::Installed);
        let account = code
            .status_blocking()
            .account
            .map_err(|trouble| failed(trouble.to_string()))?;
        Ok(code.client(model, account))
    }

    pub fn build(self) -> Result<Client, RegistryError> {
        let model = self.resolve_model()?;
        if model.protocol == Protocol::ClaudeCode {
            return self.claude_code(model);
        }
        let rule = catalog().rule(&self.provider);
        let env_vars = rule.map(|rule| rule.env_vars.clone()).unwrap_or_default();
        let from_env = || {
            env_vars
                .iter()
                .find_map(|name| (self.env)(name).filter(|value| !value.trim().is_empty()))
        };
        let mut key = self.api_key.clone().or_else(from_env);
        if key.is_none()
            && let Some(store) = &self.auth
        {
            key = store.stored_api_key(&self.provider).map_err(|error| {
                RegistryError::Credential {
                    provider: self.provider.clone(),
                    message: error.to_string(),
                }
            })?;
            if key.is_none()
                && let Some(source) = store.credential_source(&self.provider)
            {
                return Ok(Client::with_credential_source(model, source));
            }
        }
        if key.as_deref().is_some_and(is_claude_token) {
            return Err(RegistryError::Credential {
                provider: self.provider,
                message: CLAUDE_TOKEN.into(),
            });
        }
        let keyless = local_server(&self.provider, &self.env).is_some()
            || rule.is_some_and(|rule| rule.keyless);
        if key.is_none() && !keyless {
            return Err(RegistryError::MissingApiKey {
                provider: self.provider,
                env_vars,
            });
        }
        Ok(Client::new(model, key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_host_forms() {
        assert_eq!(
            normalize_ollama_host("box").as_deref(),
            Some("http://box:11434")
        );
        assert_eq!(
            normalize_ollama_host(":9999").as_deref(),
            Some("http://127.0.0.1:9999")
        );
        assert_eq!(
            normalize_ollama_host("https://ollama.lan").as_deref(),
            Some("https://ollama.lan")
        );
        assert_eq!(normalize_ollama_host("ftp://x"), None);
    }
}
