//! The vendored model and provider catalog (`data/models.json`,
//! `data/rules.json`, see `data/README.md`).
//!
//! `models.json` uses omp's compact encoding (`model-catalog-format.ts`):
//! interned object/array nodes, boolean fields packed into bit masks, per
//! provider constants hoisted out of the rows and one shared `compat` base per
//! protocol with per-row deltas. Providers are decoded on first use.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::types::Effort;

const MODELS_JSON: &str = include_str!("../data/models.json");
pub(crate) const RULES_JSON: &str = include_str!("../data/rules.json");

/// Wire protocol of a model (omp's `api`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    OpenAiCompletions,
    /// OpenRouter: chat completions with OpenRouter's reasoning and routing
    /// fields.
    OpenRouter,
    OpenAiResponses,
    OpenAiCodexResponses,
    AnthropicMessages,
    GoogleGenerativeAi,
    OllamaChat,
    /// Not a server: the person's Claude Code ([`crate::claude_code`]).
    ClaudeCode,
    /// A protocol moru does not speak yet (Bedrock, Vertex, Cursor, …).
    Other(String),
}

impl Protocol {
    pub fn parse(api: &str) -> Protocol {
        match api {
            "openai-completions" => Protocol::OpenAiCompletions,
            "openrouter" => Protocol::OpenRouter,
            "openai-responses" => Protocol::OpenAiResponses,
            "openai-codex-responses" => Protocol::OpenAiCodexResponses,
            "anthropic-messages" => Protocol::AnthropicMessages,
            "google-generative-ai" => Protocol::GoogleGenerativeAi,
            "ollama-chat" => Protocol::OllamaChat,
            "claude-code" => Protocol::ClaudeCode,
            other => Protocol::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Protocol::OpenAiCompletions => "openai-completions",
            Protocol::OpenRouter => "openrouter",
            Protocol::OpenAiResponses => "openai-responses",
            Protocol::OpenAiCodexResponses => "openai-codex-responses",
            Protocol::AnthropicMessages => "anthropic-messages",
            Protocol::GoogleGenerativeAi => "google-generative-ai",
            Protocol::OllamaChat => "ollama-chat",
            Protocol::ClaudeCode => "claude-code",
            Protocol::Other(api) => api,
        }
    }

    pub fn is_supported(&self) -> bool {
        !matches!(self, Protocol::Other(_))
    }
}

impl fmt::Display for Protocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Protocol {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Protocol::parse(&String::deserialize(deserializer)?))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputKind {
    Text,
    Image,
    #[serde(other)]
    Other,
}

/// Per-million-token rates of one pricing tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TokenCost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

/// Rates for the whole request once the prompt passes `input_threshold`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongContextCost {
    #[serde(flatten)]
    pub rates: TokenCost,
    pub input_threshold: f64,
    #[serde(default)]
    pub input_threshold_inclusive: bool,
}

/// Recurring UTC peak interval: weekdays with Sunday = 0, end exclusive.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeakWindow {
    pub weekdays: Vec<u8>,
    pub start_minute: u32,
    pub end_minute: u32,
}

/// A replacement rate card effective from a Unix-millisecond time.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveRate {
    #[serde(flatten)]
    pub rates: TokenCost,
    pub effective_from: f64,
    pub long_context: Option<LongContextCost>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeBasedCost {
    pub off_peak_multiplier: f64,
    #[serde(default)]
    pub peak_windows: Vec<PeakWindow>,
    pub effective_rates: Option<Vec<EffectiveRate>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelCost {
    #[serde(flatten)]
    pub rates: TokenCost,
    pub long_context: Option<LongContextCost>,
    pub time_based: Option<TimeBasedCost>,
}

/// How a model's reasoning is controlled.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Thinking {
    /// `effort`, `budget`, `google-level`, `anthropic-adaptive`,
    /// `anthropic-budget-effort`, …
    pub mode: Option<String>,
    #[serde(deserialize_with = "efforts")]
    pub efforts: Vec<Effort>,
    pub effort_map: BTreeMap<String, String>,
    pub effort_budgets: BTreeMap<String, i64>,
    pub effort_routing: BTreeMap<String, String>,
    pub requires_effort: bool,
    pub suppress_when_off: bool,
    pub supports_display: Option<bool>,
    pub unverified: bool,
}

fn efforts<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Effort>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    Ok(names.iter().filter_map(|name| name.parse().ok()).collect())
}

impl Thinking {
    pub fn mode_is(&self, mode: &str) -> bool {
        self.mode.as_deref() == Some(mode)
    }

    pub fn mapped(&self, effort: Effort) -> Option<&str> {
        self.effort_map.get(effort.as_str()).map(String::as_str)
    }
}

/// One catalog model. Fields the client does not use stay in the JSON and are
/// ignored; `compat` keeps the resolved wire policy for the protocol encoders.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub provider: String,
    #[serde(rename = "api")]
    pub protocol: Protocol,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default)]
    pub input: Vec<InputKind>,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub cost: ModelCost,
    pub thinking: Option<Thinking>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub request_model_id: Option<String>,
    #[serde(default)]
    pub omit_max_output_tokens: bool,
    pub supports_tools: Option<bool>,
    /// `embedding`, `image`, … for non-chat runners; absent for chat models.
    pub kind: Option<String>,
    #[serde(skip)]
    pub compat: Arc<Value>,
}

impl Model {
    pub fn accepts_images(&self) -> bool {
        self.input.contains(&InputKind::Image)
    }

    pub fn is_chat(&self) -> bool {
        self.kind.is_none()
    }

    /// Efforts the model accepts; empty when it does not reason or exposes no dial.
    pub fn efforts(&self) -> &[Effort] {
        match (&self.thinking, self.reasoning) {
            (Some(thinking), true) => &thinking.efforts,
            _ => &[],
        }
    }

    /// Model id sent on the wire.
    pub fn wire_id(&self) -> &str {
        self.request_model_id.as_deref().unwrap_or(&self.id)
    }

    pub fn compat_bool(&self, key: &str) -> bool {
        self.compat
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn compat_str(&self, key: &str) -> Option<&str> {
        self.compat.get(key).and_then(Value::as_str)
    }

    /// A bare model for an id the catalog does not know (a local server's
    /// model, a fresh release): no prices, unknown limits, default compat.
    pub fn unlisted(provider: &str, id: &str, protocol: Protocol, base_url: &str) -> Model {
        Model {
            id: id.to_owned(),
            name: id.to_owned(),
            provider: provider.to_owned(),
            protocol,
            base_url: base_url.to_owned(),
            reasoning: false,
            input: vec![InputKind::Text],
            context_window: None,
            max_tokens: None,
            cost: ModelCost::default(),
            thinking: None,
            headers: BTreeMap::new(),
            request_model_id: None,
            omit_max_output_tokens: false,
            supports_tools: None,
            kind: None,
            compat: Arc::new(Value::Object(Map::new())),
        }
    }
}

/// A provider row from `rules.json`.
#[derive(Clone, Debug, Default)]
pub struct ProviderRule {
    pub id: String,
    pub label: Option<String>,
    pub default_model: Option<String>,
    /// API-key environment variables, in lookup order.
    pub env_vars: Vec<String>,
    /// The provider works without any credential (local servers).
    pub keyless: bool,
}

/// The decoded catalog. Get it with [`catalog`].
pub struct Catalog {
    data: CatalogData,
    nodes: Vec<OnceLock<Value>>,
    providers: Vec<OnceLock<Vec<Model>>>,
    compat_cache: Mutex<HashMap<String, Arc<Value>>>,
    rules: OnceLock<BTreeMap<String, ProviderRule>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogData {
    version: u32,
    keys: Vec<String>,
    boolean_shapes: Vec<Vec<usize>>,
    nodes: Vec<Value>,
    compat: Vec<(String, Value)>,
    providers: Vec<(String, Value, Vec<Value>)>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    Catalog::parse(MODELS_JSON).expect("the vendored models.json is a valid catalog")
});

/// The catalog compiled into the crate.
pub fn catalog() -> &'static Catalog {
    &CATALOG
}

impl Catalog {
    fn parse(json: &str) -> Result<Catalog, String> {
        let data: CatalogData =
            serde_json::from_str(json).map_err(|error| format!("models.json: {error}"))?;
        if data.version != 1 {
            return Err(format!(
                "unsupported model catalog version {}",
                data.version
            ));
        }
        Ok(Catalog {
            nodes: (0..data.nodes.len()).map(|_| OnceLock::new()).collect(),
            providers: (0..data.providers.len()).map(|_| OnceLock::new()).collect(),
            data,
            compat_cache: Mutex::new(HashMap::new()),
            rules: OnceLock::new(),
        })
    }

    /// Provider ids with bundled models, sorted.
    pub fn provider_ids(&self) -> impl Iterator<Item = &str> {
        self.data.providers.iter().map(|row| row.0.as_str())
    }

    /// One provider's models (decoded on first call), or `None`.
    pub fn models(&self, provider: &str) -> Option<&[Model]> {
        let index = self
            .data
            .providers
            .iter()
            .position(|row| row.0 == provider)?;
        Some(self.providers[index].get_or_init(|| self.decode_provider(index)))
    }

    pub fn model(&self, provider: &str, id: &str) -> Option<&Model> {
        self.models(provider)?.iter().find(|model| model.id == id)
    }

    /// Provider rules from `rules.json`, keyed by provider id.
    pub fn rules(&self) -> &BTreeMap<String, ProviderRule> {
        self.rules.get_or_init(|| parse_rules(RULES_JSON))
    }

    pub fn rule(&self, provider: &str) -> Option<&ProviderRule> {
        self.rules().get(provider)
    }

    fn decode_provider(&self, index: usize) -> Vec<Model> {
        let (provider, constants, rows) = &self.data.providers[index];
        let constants = self.decode(constants);
        let mut models = Vec::with_capacity(rows.len());
        for row in rows {
            match self.decode_row(&constants, row) {
                Ok(model) => models.push(model),
                // A row moru cannot read is skipped rather than failing the
                // whole provider; the catalog carries runners (speech, video)
                // whose shapes drift from chat models.
                Err(_) => continue,
            }
        }
        debug_assert!(models.iter().all(|model| &model.provider == provider));
        models
    }

    fn decode_row(&self, constants: &Value, row: &Value) -> Result<Model, String> {
        let fields = row.as_array().ok_or("model row is not an array")?;
        let id = fields
            .first()
            .and_then(Value::as_str)
            .ok_or("model row has no id")?;
        let node = reference(fields.get(1).ok_or("model row has no body")?)
            .ok_or("model row body is not a node")?;
        let mut object = Map::new();
        object.insert("id".into(), Value::String(id.to_owned()));
        if let Value::Object(constants) = constants {
            for (key, value) in constants {
                object.insert(key.clone(), value.clone());
            }
        }
        self.decode_object_into(&mut object, &self.data.nodes[node]);
        let compat = match fields.get(2) {
            Some(delta) => {
                let api = object.get("api").and_then(Value::as_str).unwrap_or("");
                self.compat_for(api, delta)
            }
            None => Arc::new(object.remove("compat").unwrap_or(Value::Null)),
        };
        let mut model: Model = serde_json::from_value(Value::Object(object))
            .map_err(|error| format!("model {id}: {error}"))?;
        model.compat = compat;
        Ok(model)
    }

    /// The protocol's shared compat base with this row's removals and changes.
    fn compat_for(&self, api: &str, delta: &Value) -> Arc<Value> {
        let key = format!("{api}\u{0}{delta}");
        if let Some(cached) = self
            .compat_cache
            .lock()
            .expect("compat cache lock")
            .get(&key)
        {
            return cached.clone();
        }
        let mut compat = self
            .data
            .compat
            .iter()
            .find(|(base_api, _)| base_api == api)
            .map(|(_, base)| self.decode(base))
            .unwrap_or_else(|| Value::Object(Map::new()));
        if let (Value::Object(compat), Some(delta)) = (&mut compat, delta.as_array()) {
            if let Some(removed) = delta.first().and_then(Value::as_array) {
                for key in removed.iter().filter_map(Value::as_u64) {
                    compat.remove(&self.data.keys[key as usize]);
                }
            }
            if let Some(Value::Object(changes)) = delta.get(1).map(|change| self.decode(change)) {
                for (key, value) in changes {
                    compat.insert(key, value);
                }
            }
        }
        let compat = Arc::new(compat);
        self.compat_cache
            .lock()
            .expect("compat cache lock")
            .insert(key, compat.clone());
        compat
    }

    fn decode(&self, value: &Value) -> Value {
        let Some(id) = reference(value) else {
            return match value {
                Value::Array(_) => Value::Null,
                other => other.clone(),
            };
        };
        self.nodes[id]
            .get_or_init(|| {
                let node = &self.data.nodes[id];
                match node.get(0).and_then(Value::as_u64) {
                    Some(1) => Value::Array(
                        node.get(1)
                            .and_then(Value::as_array)
                            .map(|items| items.iter().map(|item| self.decode(item)).collect())
                            .unwrap_or_default(),
                    ),
                    _ => {
                        let mut object = Map::new();
                        self.decode_object_into(&mut object, node);
                        Value::Object(object)
                    }
                }
            })
            .clone()
    }

    fn decode_object_into(&self, object: &mut Map<String, Value>, node: &Value) {
        let empty = Vec::new();
        let properties = node.get(1).and_then(Value::as_array).unwrap_or(&empty);
        for pair in properties.chunks(2) {
            let (Some(key), Some(value)) = (pair[0].as_u64(), pair.get(1)) else {
                continue;
            };
            // `[-1]` marks an explicitly present undefined, which JSON drops.
            if value
                .as_array()
                .is_some_and(|reference| reference.len() == 1 && reference[0].as_i64() == Some(-1))
            {
                continue;
            }
            object.insert(self.data.keys[key as usize].clone(), self.decode(value));
        }
        let shape = node
            .get(2)
            .and_then(Value::as_u64)
            .map(|shape| &self.data.boolean_shapes[shape as usize]);
        let masks = node.get(3).and_then(Value::as_array).unwrap_or(&empty);
        for (bit, key) in shape.into_iter().flatten().enumerate() {
            let word = masks.get(bit / 32).and_then(Value::as_u64).unwrap_or(0);
            let set = (word >> (bit % 32)) & 1 == 1;
            object.insert(self.data.keys[*key].clone(), Value::Bool(set));
        }
    }
}

/// A node reference is a one-element array holding a non-negative index.
fn reference(value: &Value) -> Option<usize> {
    match value.as_array()?.as_slice() {
        [index] => index.as_u64().map(|index| index as usize),
        _ => None,
    }
}

#[derive(Deserialize)]
struct RulesFile {
    providers: BTreeMap<String, RawProviderRule>,
    #[serde(default)]
    auth: RawAuthRules,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProviderRule {
    default_model: Option<String>,
    #[serde(default)]
    env_vars: Vec<String>,
    #[serde(default)]
    allow_unauthenticated: bool,
    discovery: Option<RawDiscovery>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDiscovery {
    label: Option<String>,
    #[serde(default)]
    allow_unauthenticated: bool,
}

#[derive(Default, Deserialize)]
struct RawAuthRules {
    #[serde(default)]
    providers: Vec<RawAuthRule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAuthRule {
    id: String,
    name: Option<String>,
    env: Option<RawAuthEnv>,
    #[serde(default)]
    allows_missing_api_key: bool,
}

#[derive(Deserialize)]
struct RawAuthEnv {
    #[serde(default)]
    vars: Vec<String>,
}

fn parse_rules(json: &str) -> BTreeMap<String, ProviderRule> {
    let file: RulesFile = serde_json::from_str(json).expect("the vendored rules.json parses");
    let mut rules: BTreeMap<String, ProviderRule> = file
        .providers
        .into_iter()
        .map(|(id, raw)| {
            let keyless = raw.allow_unauthenticated
                || raw
                    .discovery
                    .as_ref()
                    .is_some_and(|d| d.allow_unauthenticated);
            let rule = ProviderRule {
                label: raw.discovery.and_then(|discovery| discovery.label),
                default_model: raw.default_model,
                env_vars: raw.env_vars,
                keyless,
                id: id.clone(),
            };
            (id, rule)
        })
        .collect();
    for auth in file.auth.providers {
        let rule = rules
            .entry(auth.id.clone())
            .or_insert_with(|| ProviderRule {
                id: auth.id.clone(),
                ..ProviderRule::default()
            });
        if rule.label.is_none() {
            rule.label = auth.name;
        }
        for var in auth.env.map(|env| env.vars).unwrap_or_default() {
            if !rule.env_vars.contains(&var) {
                rule.env_vars.push(var);
            }
        }
        rule.keyless |= auth.allows_missing_api_key;
    }
    rules
}
