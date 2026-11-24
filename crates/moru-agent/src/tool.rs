//! Tools the model can call, ported from omp's `AgentTool`
//! (`packages/agent/src/types.ts`) and its argument validation
//! (`agent/src/tool-arguments.ts`, `ai/src/utils/validation.ts`).
//!
//! A tool validates the model's arguments in [`AgentTool::prepare`] and hands
//! back a [`PreparedCall`]: how it may be scheduled, which approval it needs
//! and the future that runs it. A validation error is not a failure of the
//! run: it goes back to the model as the tool's result, as in omp.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use moru_llm::Part;
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

/// How a call may share a batch with the other calls of the same turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Concurrency {
    /// Runs alongside the other shared calls (the default).
    #[default]
    Shared,
    /// Runs alone: earlier calls finish first, later calls wait for it.
    Exclusive,
}

/// What a call touches; approval gates decide by it. omp treats an
/// undeclared tier as `exec`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Read,
    Write,
    #[default]
    Exec,
}

/// A tool's say in the approval gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalPolicy {
    Allow,
    /// Never runs; the model is told it was blocked.
    Deny,
    /// Ask even where the tier would be approved without asking.
    Prompt,
}

/// omp's `ToolApprovalDecision` object form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Approval {
    pub tier: Tier,
    /// Shown with the approval prompt.
    pub reason: Option<String>,
    pub policy: Option<ApprovalPolicy>,
}

impl Approval {
    pub fn tier(tier: Tier) -> Self {
        Approval {
            tier,
            ..Approval::default()
        }
    }
}

/// What a tool returns: content for the model, details for people.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolOutput {
    pub content: Vec<Part>,
    pub details: Option<Value>,
    /// A failure the tool reported without erroring out (omp `isError`).
    pub is_error: bool,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        ToolOutput {
            content: vec![Part::Text(text.into())],
            ..ToolOutput::default()
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        ToolOutput {
            is_error: true,
            ..ToolOutput::text(text)
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    /// Concatenated text content.
    pub fn text_content(&self) -> String {
        self.content
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                Part::Image { .. } => None,
            })
            .collect()
    }
}

/// A tool that failed; its message becomes the result the model reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError(pub String);

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ToolError {}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        ToolError(message)
    }
}

impl From<&str> for ToolError {
    fn from(message: &str) -> Self {
        ToolError(message.to_owned())
    }
}

/// Streams partial results while a tool runs (omp `onUpdate`).
pub type UpdateSink = Arc<dyn Fn(ToolOutput) + Send + Sync>;

/// The future a prepared call runs: `(tool call id, cancel, on_update)`.
pub type RunCall = Box<
    dyn FnOnce(
            String,
            CancellationToken,
            UpdateSink,
        ) -> BoxFuture<'static, Result<ToolOutput, ToolError>>
        + Send,
>;

/// How the tool is presented to the model.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    /// A human-readable name for the UI.
    pub label: String,
    pub description: String,
    /// JSON Schema of the arguments object.
    pub parameters: Value,
}

impl ToolSpec {
    pub fn to_llm(&self) -> moru_llm::Tool {
        moru_llm::Tool {
            name: self.name.clone(),
            description: self.description.clone(),
            parameters: self.parameters.clone(),
            strict: None,
        }
    }
}

/// A validated call, ready to schedule.
pub struct PreparedCall {
    pub concurrency: Concurrency,
    pub approval: Approval,
    /// Whether queued steering may cancel this call mid-run, or skip it before
    /// it starts (omp `interruptible`). Only for calls that merely wait.
    pub interruptible: bool,
    pub run: RunCall,
}

pub trait AgentTool: Send + Sync {
    fn spec(&self) -> &ToolSpec;

    /// Validates the arguments the model sent. `Err` is the text the model
    /// reads back instead of a result.
    fn prepare(&self, arguments: &Map<String, Value>) -> Result<PreparedCall, String>;
}

/// The usual way to write a tool: typed parameters with a derived schema.
pub trait TypedTool: Send + Sync + 'static {
    type Params: JsonSchema + DeserializeOwned + Send + 'static;

    fn name(&self) -> &str;

    fn label(&self) -> &str {
        self.name()
    }

    fn description(&self) -> &str;

    fn concurrency(&self, _params: &Self::Params) -> Concurrency {
        Concurrency::Shared
    }

    fn approval(&self, _params: &Self::Params) -> Approval {
        Approval::default()
    }

    fn interruptible(&self, _params: &Self::Params) -> bool {
        false
    }

    /// Runs the call. `cancel` fires when the run is aborted (or, for an
    /// interruptible call, when steering arrives); `on_update` streams partial
    /// results to the UI.
    fn execute(
        &self,
        id: String,
        params: Self::Params,
        cancel: CancellationToken,
        on_update: UpdateSink,
    ) -> impl Future<Output = Result<ToolOutput, ToolError>> + Send;
}

/// Wraps a [`TypedTool`] for the loop.
pub fn typed<T: TypedTool>(tool: T) -> Arc<dyn AgentTool> {
    let spec = ToolSpec {
        name: tool.name().to_owned(),
        label: tool.label().to_owned(),
        description: tool.description().to_owned(),
        parameters: parameters_schema::<T::Params>(),
    };
    Arc::new(Typed {
        tool: Arc::new(tool),
        spec,
    })
}

struct Typed<T> {
    tool: Arc<T>,
    spec: ToolSpec,
}

impl<T: TypedTool> AgentTool for Typed<T> {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn prepare(&self, arguments: &Map<String, Value>) -> Result<PreparedCall, String> {
        let params = validate_arguments::<T::Params>(&self.spec.name, arguments)?;
        let tool = self.tool.clone();
        Ok(PreparedCall {
            concurrency: tool.concurrency(&params),
            approval: tool.approval(&params),
            interruptible: tool.interruptible(&params),
            run: Box::new(move |id, cancel, on_update| {
                Box::pin(async move { tool.execute(id, params, cancel, on_update).await })
            }),
        })
    }
}

/// A plain JSON Schema for `P`: inlined, without `$schema` or `title`, which
/// providers reject or ignore.
pub fn parameters_schema<P: JsonSchema>() -> Value {
    let generator = SchemaSettings::draft07()
        .with(|settings| {
            settings.inline_subschemas = true;
            settings.meta_schema = None;
        })
        .into_generator();
    let mut schema = generator.into_root_schema_for::<P>().to_value();
    if let Value::Object(object) = &mut schema {
        object.remove("title");
        object.remove("$schema");
    }
    schema
}

/// Longest string kept per field when arguments are echoed in an error.
const MAX_ERROR_ARG_STRING_LENGTH: usize = 256;
/// Raw argument text kept in a parse-error message (omp `boundRawToolArguments`).
const MAX_RAW_ARGUMENTS: usize = 2000;

/// Parses arguments into `P`, with omp's error texts for the model.
pub fn validate_arguments<P: DeserializeOwned>(
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<P, String> {
    if let Some(parse_error) = arguments.get("__parseError") {
        let raw = arguments
            .get("__rawJson")
            .and_then(Value::as_str)
            .unwrap_or("");
        let parse_error = parse_error
            .as_str()
            .map_or_else(|| parse_error.to_string(), str::to_owned);
        return Err(format!(
            "Validation failed for tool \"{tool}\": Tool call arguments are not valid JSON.\nParse Error: {parse_error}\nRaw JSON:\n{}",
            truncate_chars(raw, MAX_RAW_ARGUMENTS)
        ));
    }
    serde_json::from_value(Value::Object(arguments.clone())).map_err(|error| {
        let received = truncate_args(&Value::Object(arguments.clone()));
        format!(
            "Validation failed for tool \"{tool}\":\n{error}\n\nReceived arguments:\n{}",
            serde_json::to_string_pretty(&received).unwrap_or_default()
        )
    })
}

fn truncate_chars(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((cut, _)) => format!(
            "{}… [truncated {} chars]",
            &text[..cut],
            text.chars().count() - limit
        ),
        None => text.to_owned(),
    }
}

fn truncate_args(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(truncate_chars(text, MAX_ERROR_ARG_STRING_LENGTH)),
        Value::Array(items) => Value::Array(items.iter().map(truncate_args).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, field)| (key.clone(), truncate_args(field)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize, JsonSchema)]
    #[allow(dead_code)]
    struct Lookup {
        /// The term to look up.
        term: String,
        limit: Option<u32>,
    }

    #[test]
    fn schemas_are_plain_objects() {
        let schema = parameters_schema::<Lookup>();
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["required"], serde_json::json!(["term"]));
        assert_eq!(
            schema["properties"]["term"]["description"],
            "The term to look up."
        );
        assert!(schema.get("$schema").is_none() && schema.get("title").is_none());
    }

    #[test]
    fn validation_errors_read_like_omp() {
        let args: Map<String, Value> = serde_json::from_str(r#"{"limit":"ten"}"#).unwrap();
        let error = validate_arguments::<Lookup>("lookup", &args).err().unwrap();
        assert!(
            error.starts_with("Validation failed for tool \"lookup\":\n"),
            "{error}"
        );
        assert!(
            error.contains("Received arguments:\n{\n  \"limit\": \"ten\"\n}"),
            "{error}"
        );

        let broken = moru_llm::json::parse_tool_call_arguments("{\"term\": tru");
        let error = validate_arguments::<Lookup>("lookup", &broken)
            .err()
            .unwrap();
        assert!(
            error.contains("Tool call arguments are not valid JSON."),
            "{error}"
        );
    }
}
