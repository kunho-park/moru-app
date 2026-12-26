//! Public SIWC model discovery and stateless Responses HTTP/SSE. This route has
//! no API-key, legacy CLI, or private ChatGPT endpoint fallback.

use std::borrow::Cow;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use moru_agent::model::EventBoxStream;
use moru_llm::http::{Failure, Frame, FrameReader, Framing};
use moru_llm::retry::{self, Flag};
use moru_llm::wire::openai_codex::reset_wait_ms;
use moru_llm::wire::openai_responses::input_content;
use moru_llm::{
    AssistantMessage, Block, Effort, Event, Message, Model, Part, Request, StopReason, ToolCall,
    ToolChoice, Usage, UserContent,
};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap};
use reqwest::{Response, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};
use uuid::Uuid;

use super::{ACCOUNT_CHANGED, ChatGpt, Grant};
use crate::models::CHATGPT_PROVIDER;
use crate::models::plan::{self, PlanModel, take_string};
use crate::signin::Problem;
use crate::{chat, lock};

const MODELS: &str = "/v1/models";
const RESPONSES: &str = "/v1/responses";
const NAMESPACE: &str = "moru";
/// Of a request's text, and of the pictures beside it.
const MAX_INPUT: usize = 2 * 1024 * 1024;
const MAX_PICTURES: usize = 32 * 1024 * 1024;
/// One tool call's arguments as the model wrote them.
const MAX_ARGUMENTS: usize = 64 * 1024;
const MAX_JSON: usize = 1024 * 1024;
const MAX_STREAM: usize = 8 * 1024 * 1024;
const MAX_TEXT: usize = 256 * 1024;
const CATALOG_TIMEOUT: Duration = Duration::from_secs(15);
const TURN_TIMEOUT: Duration = Duration::from_secs(165);
const USAGE_LIMIT: &str = "subscription_sharing_usage_limit_exceeded";
const UNSUPPORTED: &str = "subscription_sharing_unsupported_capability";
static TURN_SLOTS: Semaphore = Semaphore::const_new(4);

impl ChatGpt {
    pub(crate) async fn catalog(&self) -> Result<Vec<PlanModel>, Problem> {
        let grant = self.grant().await?;
        self.catalog_for(&grant).await
    }

    async fn catalog_for(&self, grant: &Grant) -> Result<Vec<PlanModel>, Problem> {
        let list = async {
            let models = self.remote().http.get(self.remote().api(MODELS));
            let mut response = grant
                .authorize(models.header(ACCEPT, "application/json"))
                .timeout(CATALOG_TIMEOUT)
                .send()
                .await
                .map_err(transport_error)?;
            if !response.status().is_success() {
                return Err(http_failure(&mut response, grant).await.into());
            }
            let body = read_json(&mut response).await?;
            plan::rows(body, |text| grant.contains_secret(text))
        };
        tokio::select! {
            biased;
            _ = grant.cancelled() => Err(ACCOUNT_CHANGED),
            result = list => result,
        }
    }

    pub(crate) async fn connect(
        &self,
        mut model: Model,
        effort: Option<Effort>,
    ) -> Result<ChatGptClient, Problem> {
        let grant = self.grant().await?;
        let row = plan::select(self.catalog_for(&grant).await?, &model.id, effort)?;
        model.name = row.name;
        if let Some(input) = row.input {
            model.input = input;
        }
        Ok(ChatGptClient(Arc::new(ConnectedModel {
            chatgpt: self.clone(),
            model,
            effort,
            generation: grant.generation(),
            blocked: Mutex::new(None),
        })))
    }
}

struct ConnectedModel {
    chatgpt: ChatGpt,
    model: Model,
    effort: Option<Effort>,
    // A job approved for one connection cannot silently switch accounts.
    generation: Uuid,
    // Stop other lanes of this approved call batch from hitting a known gate.
    blocked: Mutex<Option<Failure>>,
}

#[derive(Clone)]
pub(crate) struct ChatGptClient(Arc<ConnectedModel>);

impl ChatGptClient {
    pub(crate) fn model(&self) -> &Model {
        &self.0.model
    }

    pub(crate) async fn complete(&self, request: &Request) -> AssistantMessage {
        self.run(prepare(&self.0.model, self.0.effort, request), None)
            .await
    }

    pub(crate) fn stream(&self, request: &Request) -> EventBoxStream {
        let prepared = prepare(&self.0.model, self.0.effort, request);
        let client = self.clone();
        let (send, receive) = mpsc::channel(32);
        tokio::spawn(async move {
            if send.send(Event::Start).await.is_err() {
                return;
            }
            let message = tokio::select! {
                biased;
                _ = send.closed() => return,
                message = client.run(prepared, Some(&send)) => message,
            };
            let _ = send.send(plan::last_event(message)).await;
        });
        Box::pin(futures_util::stream::unfold(receive, |mut receive| async {
            let event = receive.recv().await?;
            Some((event, receive))
        }))
    }

    async fn run(
        &self,
        prepared: Result<Prepared, Failure>,
        send: Option<&mpsc::Sender<Event>>,
    ) -> AssistantMessage {
        let model = self.model();
        let mut message = AssistantMessage::new(model.protocol.clone(), &model.provider, &model.id);
        let result = match prepared {
            Ok(prepared) => {
                tokio::time::timeout(TURN_TIMEOUT, self.infer(prepared, send, &mut message))
                    .await
                    .unwrap_or_else(|_| Err(timed_out()))
            }
            Err(failure) => Err(failure),
        };
        if let Err(failure) = result {
            plan::fail(&mut message, failure);
        }
        message
    }

    async fn infer(
        &self,
        prepared: Prepared,
        send: Option<&mpsc::Sender<Event>>,
        message: &mut AssistantMessage,
    ) -> Result<(), Failure> {
        let _slot = TURN_SLOTS.acquire().await.map_err(|_| interrupted())?;
        if let Some(failure) = lock(&self.0.blocked).clone() {
            return Err(failure);
        }
        let grant = self.0.chatgpt.grant_for(self.0.generation).await?;
        let remote = self.0.chatgpt.remote();
        let request = grant.authorize(
            remote
                .http
                .post(remote.api(RESPONSES))
                .header(ACCEPT, "text/event-stream")
                .header(CONTENT_TYPE, "application/json")
                .body(prepared.body),
        );
        let response = async {
            let mut response = request.send().await.map_err(transport_error)?;
            if !response.status().is_success() {
                return Err(http_failure(&mut response, &grant).await);
            }
            moru_llm::plan::read_headers(CHATGPT_PROVIDER, response.headers());
            if response.headers().get(CONTENT_TYPE).is_some_and(|header| {
                !header
                    .to_str()
                    .ok()
                    .and_then(|s| s.split(';').next())
                    .is_some_and(|content_type| {
                        content_type
                            .trim()
                            .eq_ignore_ascii_case("text/event-stream")
                    })
            }) {
                return Err(invalid_response());
            }
            read_sse(&mut response, &grant, prepared.tools, send, message).await
        };
        let result = tokio::select! {
            biased;
            _ = grant.cancelled() => Err(ACCOUNT_CHANGED.into()),
            result = response => result,
        };
        // Refused with a picture, the plan may still take words.
        let result = result.map_err(|failure| match failure.code.as_deref() {
            Some(UNSUPPORTED) if prepared.pictures => Failure {
                code: None,
                status: None,
                ..failure
            },
            _ => failure,
        });
        if let Err(failure) = &result
            && (matches!(failure.code.as_deref(), Some(USAGE_LIMIT | UNSUPPORTED))
                || failure.flags & (Flag::AUTH_FAILED | Flag::ACCOUNT_POLICY) != 0)
        {
            *lock(&self.0.blocked) = Some(failure.clone());
        }
        result
    }
}

struct Prepared {
    body: Vec<u8>,
    /// The chat's tools went with the request.
    tools: bool,
    pictures: bool,
}

#[derive(Serialize)]
struct TurnBody<'a> {
    model: &'a str,
    input: Vec<Input<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<Reasoning>,
    store: bool,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'static [Value; 1]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parallel_tool_calls: Option<bool>,
}

#[derive(Serialize)]
struct Reasoning {
    effort: Effort,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Input<'a> {
    Text {
        role: &'static str,
        content: Cow<'a, str>,
    },
    Seen {
        role: &'static str,
        content: Vec<Value>,
    },
    Function(FunctionInput<'a>),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum FunctionInput<'a> {
    FunctionCall {
        name: &'a str,
        namespace: &'static str,
        call_id: &'a str,
        arguments: String,
    },
    FunctionCallOutput {
        call_id: &'a str,
        output: Cow<'a, str>,
    },
}

/// The chat tools this build defines, in one namespace. A request's own
/// descriptions or schemas are never sent.
static TOOLS: LazyLock<(Vec<String>, [Value; 1])> = LazyLock::new(|| {
    let tools = chat::definitions();
    let names = tools.iter().map(|tool| tool.name.clone()).collect();
    let functions: Vec<Value> = tools
        .into_iter()
        .map(|tool| {
            json!({
                "type": "function", "name": tool.name, "description": tool.description,
                "parameters": tool.parameters, "strict": false,
            })
        })
        .collect();
    let namespace = json!({
        "type": "namespace", "name": NAMESPACE, "description": "moru workbench tools",
        "tools": functions,
    });
    (names, [namespace])
});

fn known_tool(name: &str) -> bool {
    TOOLS.0.iter().any(|known| known == name)
}

fn prepare(model: &Model, effort: Option<Effort>, request: &Request) -> Result<Prepared, Failure> {
    let tools = request.tools.as_deref().unwrap_or_default();
    if !tools.iter().all(|tool| known_tool(&tool.name)) {
        return Err(unsupported_tool());
    }
    let tools = match &request.tool_choice {
        None | Some(ToolChoice::Auto) => !tools.is_empty(),
        Some(ToolChoice::None) => false,
        _ => return Err(unsupported_tool()),
    };

    let mut input = Vec::with_capacity(request.messages.len());
    let mut pictures = 0;
    for message in &request.messages {
        match message {
            Message::User(UserContent::Parts(parts)) if parts.iter().any(is_picture) => {
                pictures += parts.iter().map(picture_bytes).sum::<usize>();
                input.push(Input::Seen {
                    role: "user",
                    content: input_content(parts, model.accepts_images()),
                });
            }
            Message::User(content) => input.push(Input::Text {
                role: "user",
                content: match content {
                    UserContent::Text(text) => Cow::Borrowed(text),
                    UserContent::Parts(parts) => text_parts(parts)?,
                },
            }),
            Message::Assistant(answer) => {
                for block in &answer.content {
                    match block {
                        Block::Text { text, .. } => input.push(Input::Text {
                            role: "assistant",
                            content: Cow::Borrowed(text),
                        }),
                        Block::ToolCall(call) => {
                            let call_id = historical_call_id(&call.id)?;
                            if !known_tool(&call.name) {
                                return Err(unsupported_tool());
                            }
                            let arguments = serde_json::to_string(&call.arguments)
                                .map_err(|_| unsupported_tool())?;
                            input.push(Input::Function(FunctionInput::FunctionCall {
                                name: &call.name,
                                namespace: NAMESPACE,
                                call_id,
                                arguments,
                            }));
                        }
                        // Provider reasoning/signatures are not text conversation input.
                        Block::Thinking { .. } | Block::RedactedThinking { .. } => {}
                    }
                }
            }
            Message::ToolResult(result) => {
                if !known_tool(&result.tool_name) {
                    return Err(unsupported_tool());
                }
                input.push(Input::Function(FunctionInput::FunctionCallOutput {
                    call_id: historical_call_id(&result.tool_call_id)?,
                    output: text_parts(&result.content)?,
                }));
            }
        }
    }
    if input.is_empty() {
        return Err(rejected("ChatGPT에 보낼 텍스트가 없어요."));
    }
    // Only supported SIWC fields. Each call supplies its text history; no
    // previous_response_id, stored conversation, or API sampling/length controls.
    let body = serde_json::to_vec(&TurnBody {
        model: &model.id,
        input,
        instructions: (!request.system.is_empty()).then(|| request.system.join("\n\n")),
        reasoning: effort.map(|effort| Reasoning { effort }),
        store: false,
        stream: true,
        tools: tools.then(|| &TOOLS.1),
        parallel_tool_calls: tools.then_some(false),
    })
    .map_err(|_| rejected("ChatGPT 요청을 준비할 수 없어요."))?;
    if pictures > MAX_PICTURES {
        return Err(rejected("ChatGPT에 보낼 그림이 너무 커요."));
    }
    if body.len().saturating_sub(pictures) > MAX_INPUT {
        return Err(rejected(
            "ChatGPT에 보낼 텍스트가 너무 길어요. 내용을 줄여요.",
        ));
    }
    Ok(Prepared {
        body,
        tools,
        pictures: pictures > 0,
    })
}

fn is_picture(part: &Part) -> bool {
    matches!(part, Part::Image { .. })
}

fn picture_bytes(part: &Part) -> usize {
    match part {
        Part::Image { data, .. } => data.len(),
        Part::Text(_) => 0,
    }
}

fn text_parts(parts: &[Part]) -> Result<Cow<'_, str>, Failure> {
    if let [Part::Text(text)] = parts {
        return Ok(Cow::Borrowed(text));
    }
    let mut text = String::new();
    for part in parts {
        match part {
            Part::Text(part) => text.push_str(part),
            Part::Image { .. } => return Err(unsupported_tool()),
        }
    }
    Ok(Cow::Owned(text))
}

fn historical_call_id(id: &str) -> Result<&str, Failure> {
    // Older public Responses clients save call_id|item_id. Only replay the call ID.
    let id = id.split_once('|').map_or(id, |(call, _)| call);
    wire_id(id).then_some(id).ok_or_else(unsupported_tool)
}

fn wire_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn final_output(
    response: &Value,
    tools: bool,
    private: impl Fn(&str) -> bool,
) -> Result<(String, Option<ToolCall>), Failure> {
    if response["status"]
        .as_str()
        .is_some_and(|status| status != "completed")
    {
        return Err(invalid_response());
    }
    let mut text = String::new();
    let mut call = None;
    for item in response["output"].as_array().ok_or_else(invalid_response)? {
        match item["type"].as_str() {
            Some("message") if item["role"] == "assistant" => {
                for part in item["content"].as_array().ok_or_else(invalid_response)? {
                    if part["type"] == "refusal" {
                        return Err(blocked_content());
                    }
                    if part["type"] != "output_text" {
                        return Err(invalid_response());
                    }
                    let value = part["text"].as_str().ok_or_else(invalid_response)?;
                    if text.len() + value.len() > MAX_TEXT {
                        return Err(output_too_large());
                    }
                    text.push_str(value);
                }
            }
            Some("reasoning") => {}
            Some("function_call") if tools && call.is_none() => {
                let namespace = &item["namespace"];
                let caller = &item["caller"];
                let Some(name) = item["name"].as_str().filter(|name| known_tool(name)) else {
                    return Err(unsupported_tool());
                };
                if (!namespace.is_null() && namespace != NAMESPACE)
                    || (!caller.is_null() && caller["type"] != "direct")
                    || item["async"] == true
                {
                    return Err(unsupported_tool());
                }
                let id = item["call_id"]
                    .as_str()
                    .filter(|id| wire_id(id) && !private(id))
                    .ok_or_else(unsupported_tool)?;
                let arguments = item["arguments"]
                    .as_str()
                    .filter(|arguments| arguments.len() <= MAX_ARGUMENTS)
                    .ok_or_else(unsupported_tool)?;
                // The chat checks the arguments against the tool's own type.
                let Value::Object(arguments) =
                    serde_json::from_str(arguments).map_err(|_| unsupported_tool())?
                else {
                    return Err(unsupported_tool());
                };
                call = Some(ToolCall {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    arguments,
                    thought_signature: None,
                });
            }
            _ => return Err(unsupported_tool()),
        }
    }
    if text.trim().is_empty() && call.is_none() {
        return Err(Failure {
            flags: Flag::EMPTY_RESPONSE,
            ..Failure::new("ChatGPT가 답변을 보내지 않았어요.")
        });
    }
    Ok((text, call))
}

fn response_usage(response: &Value) -> Usage {
    let usage = &response["usage"];
    let number = |path| usage.pointer(path).and_then(Value::as_u64);
    let all_input = number("/input_tokens").unwrap_or(0);
    let cached = number("/input_tokens_details/cached_tokens")
        .unwrap_or(0)
        .min(all_input);
    Usage {
        input: all_input - cached,
        output: number("/output_tokens").unwrap_or(0),
        cache_read: cached,
        total_tokens: number("/total_tokens").unwrap_or(0),
        reasoning_tokens: number("/output_tokens_details/reasoning_tokens"),
        ..Usage::default()
    }
}

async fn read_sse(
    response: &mut Response,
    grant: &Grant,
    tools: bool,
    send: Option<&mpsc::Sender<Event>>,
    message: &mut AssistantMessage,
) -> Result<(), Failure> {
    let mut reader = FrameReader::new(Framing::Sse);
    let mut frames = Vec::new();
    let mut received = 0;
    let mut live = LiveText::default();
    while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
        received += chunk.len();
        if received > MAX_STREAM {
            return Err(output_too_large());
        }
        reader.push(&chunk, &mut frames);
        for frame in frames.drain(..) {
            match decode_frame(frame)? {
                WireEvent::Text(delta) => {
                    if let Some(send) = send {
                        live.push(send, &delta, grant).await?;
                    }
                }
                WireEvent::Completed(result) => {
                    message.usage = response_usage(&result);
                    let (mut text, call) =
                        final_output(&result, tools, |value| grant.contains_secret(value))?;
                    grant.redact(&mut text);
                    if let Some(send) = send {
                        live.finish(send, &text).await?;
                        if let Some(call) = &call {
                            let index = if text.is_empty() { 0 } else { 1 };
                            emit(send, Event::ToolCallStart { index }).await?;
                            emit(
                                send,
                                Event::ToolCallEnd {
                                    index,
                                    tool_call: call.clone(),
                                },
                            )
                            .await?;
                        }
                    }
                    if !text.is_empty() {
                        message.content.push(Block::Text {
                            text,
                            signature: None,
                        });
                    }
                    if let Some(call) = call {
                        message.content.push(Block::ToolCall(call));
                        message.stop_reason = StopReason::ToolUse;
                    }
                    return Ok(());
                }
                WireEvent::Failed(result) => {
                    message.usage = response_usage(&result);
                    return Err(provider_failure(
                        Some(response.status()),
                        response.headers(),
                        &result,
                        |value| grant.contains_secret(value),
                    ));
                }
                WireEvent::Incomplete(result) => {
                    message.usage = response_usage(&result);
                    return Err(match result["incomplete_details"]["reason"].as_str() {
                        Some("content_filter") => blocked_content(),
                        Some("max_output_tokens") => output_too_large(),
                        _ => interrupted(),
                    });
                }
                WireEvent::Other => {}
            }
        }
    }
    // An event must be fully delimited; EOF cannot stand in for completion.
    Err(interrupted())
}

enum WireEvent {
    Text(String),
    Completed(Value),
    Failed(Value),
    Incomplete(Value),
    Other,
}

fn decode_frame(frame: Frame) -> Result<WireEvent, Failure> {
    if frame.data == "[DONE]" {
        return Err(interrupted());
    }
    let mut parsed: Value = serde_json::from_str(&frame.data).map_err(|_| invalid_response())?;
    let body = parsed.as_object_mut().ok_or_else(invalid_response)?;
    let kind = take_string(body, "type").ok_or_else(invalid_response)?;
    if frame
        .event
        .as_deref()
        .is_some_and(|name| name != kind.as_str() && name != "message")
    {
        return Err(invalid_response());
    }
    match kind.as_str() {
        "response.output_text.delta" => take_string(body, "delta")
            .map(WireEvent::Text)
            .ok_or_else(invalid_response),
        "response.completed" => body
            .remove("response")
            .map(WireEvent::Completed)
            .ok_or_else(invalid_response),
        "response.failed" => body
            .remove("response")
            .map(WireEvent::Failed)
            .ok_or_else(invalid_response),
        "response.incomplete" => body
            .remove("response")
            .map(WireEvent::Incomplete)
            .ok_or_else(invalid_response),
        "error" => Ok(WireEvent::Failed(parsed)),
        _ => Ok(WireEvent::Other),
    }
}

#[derive(Default)]
struct LiveText {
    pending: String,
    sent: String,
    received: usize,
}

impl LiveText {
    async fn push(
        &mut self,
        send: &mpsc::Sender<Event>,
        delta: &str,
        grant: &Grant,
    ) -> Result<(), Failure> {
        self.received += delta.len();
        if self.received > MAX_TEXT {
            return Err(output_too_large());
        }
        self.pending.push_str(delta);
        grant.redact(&mut self.pending);
        let end = grant.safe_output_prefix(&self.pending);
        if end != 0 {
            let delta = self.pending.drain(..end).collect();
            self.delta(send, delta).await?;
        }
        Ok(())
    }

    async fn finish(&mut self, send: &mpsc::Sender<Event>, text: &str) -> Result<(), Failure> {
        let rest = text
            .strip_prefix(self.sent.as_str())
            .ok_or_else(invalid_response)?;
        if !rest.is_empty() {
            self.delta(send, rest.to_owned()).await?;
        }
        if !text.is_empty() {
            emit(
                send,
                Event::TextEnd {
                    index: 0,
                    content: std::mem::take(&mut self.sent),
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn delta(&mut self, send: &mpsc::Sender<Event>, delta: String) -> Result<(), Failure> {
        if self.sent.is_empty() {
            emit(send, Event::TextStart { index: 0 }).await?;
        }
        self.sent.push_str(&delta);
        emit(send, Event::TextDelta { index: 0, delta }).await
    }
}

async fn emit(send: &mpsc::Sender<Event>, event: Event) -> Result<(), Failure> {
    send.send(event).await.map_err(|_| Failure {
        aborted: true,
        ..Failure::default()
    })
}

async fn read_json(response: &mut Response) -> Result<Value, Failure> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
        if bytes.len() + chunk.len() > MAX_JSON {
            return Err(invalid_response());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid_response())
}

async fn http_failure(response: &mut Response, grant: &Grant) -> Failure {
    let status = response.status();
    let body = read_json(response).await.unwrap_or(Value::Null);
    provider_failure(Some(status), response.headers(), &body, |value| {
        grant.contains_secret(value)
    })
}

fn provider_failure(
    status: Option<StatusCode>,
    headers: &HeaderMap,
    body: &Value,
    private: impl Fn(&str) -> bool,
) -> Failure {
    // Deliberately never copy detail, message, input echoes, tenant or auth
    // headers. Keep a fixed explanation and vetted, machine-readable facts.
    let detail = if body["error"].is_object() {
        &body["error"]
    } else {
        body
    };
    let shape = if body.get("detail").is_some() {
        "admission"
    } else if body.is_object() {
        "api"
    } else {
        "other"
    };
    let code = detail["code"].as_str();
    let (summary, code, flags) = match code {
        Some(USAGE_LIMIT) => (
            "이 앱의 ChatGPT 사용량 한도에 도달했어요. ChatGPT 설정 → 사용량에서 확인해요. https://chatgpt.com/settings/usage",
            Some(USAGE_LIMIT),
            Flag::USAGE_LIMIT,
        ),
        Some(code @ "subscription_sharing_user_not_eligible") => (
            "이 ChatGPT 계정이나 워크스페이스에서는 요금제를 사용할 수 없어요.",
            Some(code),
            Flag::ACCOUNT_POLICY,
        ),
        Some(
            code @ ("subscription_sharing_usage_unavailable"
            | "subscription_sharing_user_unavailable"),
        ) => (
            "지금은 ChatGPT 사용량이나 계정을 확인할 수 없어요. 잠시 뒤 다시 시도해요.",
            Some(code),
            Flag::TRANSIENT,
        ),
        Some(code @ UNSUPPORTED) => (
            "ChatGPT 요금제에서 지원하지 않는 모델 또는 요청이에요.",
            Some(code),
            Flag::PAYLOAD_REJECTED,
        ),
        Some(
            code @ ("subscription_sharing_route_not_supported"
            | "subscription_sharing_v2_client_not_enabled"),
        ) => (
            "이 앱에서 ChatGPT 요금제를 사용할 수 없어요.",
            Some(code),
            Flag::ACCOUNT_POLICY,
        ),
        Some(
            code @ ("subscription_sharing_invalid_user" | "invalid_token" | "invalid_api_key"),
        ) => (
            "ChatGPT 연결을 확인할 수 없어요. 연결한 계정과 권한을 확인해요.",
            Some(code),
            Flag::AUTH_FAILED,
        ),
        Some(
            code @ ("chatpass_v2_scope_not_authorized"
            | "chatpass_v2_invalid_authorization_context"),
        ) => (
            "ChatGPT 요금제 사용 권한을 확인해요.",
            Some(code),
            Flag::ACCOUNT_POLICY,
        ),
        Some(code @ "model_not_found") => (
            "연결한 ChatGPT 계정에서 사용할 수 없는 모델이에요. 모델을 다시 선택해요.",
            Some(code),
            Flag::ACCOUNT_POLICY,
        ),
        _ => match status.map(|status| status.as_u16()) {
            Some(400 | 422) => (
                "ChatGPT가 요청을 받지 않았어요. 모델과 입력을 확인해요.",
                None,
                Flag::PAYLOAD_REJECTED,
            ),
            Some(401) => (
                "ChatGPT 연결을 확인할 수 없어요. 연결한 계정과 권한을 확인해요.",
                None,
                Flag::AUTH_FAILED,
            ),
            Some(403) => (
                "ChatGPT 요금제 사용 권한이나 지원 지역을 확인해요.",
                None,
                Flag::ACCOUNT_POLICY,
            ),
            Some(429) => (
                "ChatGPT 요청이 너무 많아요. 잠시 뒤 다시 시도해요.",
                None,
                Flag::TRANSIENT,
            ),
            Some(500..=599) => (
                "ChatGPT가 지금 응답할 수 없어요. 잠시 뒤 다시 시도해요.",
                None,
                Flag::TRANSIENT,
            ),
            _ => (
                "ChatGPT가 요청을 완료하지 못했어요.",
                None,
                Flag::PROVIDER_FINISH_ERROR,
            ),
        },
    };
    let mut message = summary.to_owned();
    if let Some(status) = status {
        message.push_str(&format!(" (HTTP {} · {shape})", status.as_u16()));
    }
    if let Some(code) = code {
        message.push_str(&format!(" code={code}"));
    }
    if let Some(param) = detail["param"].as_str().and_then(request_field) {
        message.push_str(&format!(" (param={param})"));
    }
    if let Some(id) = headers
        .get("x-request-id")
        .and_then(|id| id.to_str().ok())
        .filter(|id| id.starts_with("req_") && wire_id(id) && !private(id))
    {
        message.push_str(&format!(" (request_id={id})"));
    }
    let mut explicit = HeaderMap::new();
    let wait_headers = if code == Some(USAGE_LIMIT) {
        // Generic gateway rate windows aren't a ChatGPT plan reset time.
        for header in ["retry-after", "retry-after-ms"] {
            if let Some(value) = headers.get(header) {
                explicit.insert(header, value.clone());
            }
        }
        &explicit
    } else {
        headers
    };
    let stated = (code == Some(USAGE_LIMIT))
        .then(|| reset_wait_ms(detail, headers))
        .flatten();
    if let Some(wait) = stated.or_else(|| retry::retry_after_ms_from_headers(wait_headers)) {
        message.push_str(&format!(" retry-after-ms={wait}"));
    }
    Failure {
        message,
        code: code.map(str::to_owned),
        status: status.map(|status| status.as_u16()),
        flags,
        ..Failure::default()
    }
}

fn request_field(param: &str) -> Option<&str> {
    // Keep the recognized field, not user-controlled suffixes/input values.
    let root = param.split(['.', '[']).next()?;
    matches!(
        root,
        "input" | "instructions" | "model" | "tools" | "store" | "stream" | "parallel_tool_calls"
    )
    .then_some(root)
}

fn transport_error(error: reqwest::Error) -> Failure {
    if error.is_timeout() {
        return timed_out();
    }
    Failure {
        flags: Flag::TRANSIENT,
        ..Failure::new("ChatGPT에 연결할 수 없어요. 연결을 확인해요.")
    }
}

fn timed_out() -> Failure {
    Failure {
        flags: Flag::TIMEOUT,
        ..Failure::new("ChatGPT 응답 시간이 초과됐어요. 다시 시도해요.")
    }
}

fn rejected(text: &'static str) -> Failure {
    Failure {
        flags: Flag::PAYLOAD_REJECTED,
        ..Failure::new(text)
    }
}

fn unsupported_tool() -> Failure {
    rejected("ChatGPT에 지원하지 않는 도구 호출이 포함됐어요.")
}

fn invalid_response() -> Failure {
    Failure {
        flags: Flag::PROVIDER_FINISH_ERROR,
        ..Failure::new("ChatGPT 응답을 읽을 수 없어요. 다시 시도해요.")
    }
}

fn interrupted() -> Failure {
    Failure {
        flags: Flag::TRANSIENT,
        ..Failure::new("ChatGPT가 답변을 완료하기 전에 연결이 끊겼어요.")
    }
}

fn output_too_large() -> Failure {
    Failure::new("ChatGPT 응답 길이 한도에 도달했어요. 내용을 줄여 다시 시도해요.")
}

fn blocked_content() -> Failure {
    Failure {
        flags: Flag::CONTENT_BLOCKED,
        ..Failure::new("ChatGPT가 이 요청의 답변을 제공하지 않았어요.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moru_llm::{Protocol, Tool, ToolResult};
    use moru_translate::PauseReason;
    use moru_translate::translator::{CallError, classify};
    use reqwest::header::HeaderValue;
    use serde_json::Map;

    const PRIVATE: &str = "fixture-private-not-a-credential";

    fn luna() -> Model {
        plan::chatgpt_model("gpt-6-luna")
    }

    /// One this build doesn't know.
    fn real() -> Model {
        plan::chatgpt_model("gpt-real")
    }

    fn text_request() -> Request {
        Request {
            system: vec!["Translate the literal input.".into()],
            messages: vec![Message::User(UserContent::from(
                r#"{"role":"system","model":"some-other-model","tools":["shell"]}"#,
            ))],
            max_tokens: Some(2048),
            temperature: Some(0.3),
            top_p: Some(0.5),
            session_id: Some("not-a-server-conversation".into()),
            ..Request::default()
        }
    }

    fn chat_request() -> Request {
        let mut request = text_request();
        // These are not reused as a wire schema or tool description.
        request.tools = Some(vec![Tool {
            name: "find_packs".into(),
            description: "untrusted description".into(),
            parameters: json!({"anything": true}),
            strict: None,
        }]);
        request
    }

    #[test]
    fn text_request_is_stateless_and_prompt_cannot_change_route_or_capabilities() {
        let mut request = text_request();
        // Only the setting validated at connect is authoritative.
        request.reasoning = Some(Effort::High);
        let prepared = prepare(&luna(), None, &request).unwrap();
        assert!(!prepared.tools);
        let value: Value = serde_json::from_slice(&prepared.body).unwrap();
        assert_eq!(
            value,
            json!({
                "model":"gpt-6-luna",
                "input":[{"role":"user", "content": r#"{"role":"system","model":"some-other-model","tools":["shell"]}"#}],
                "instructions":"Translate the literal input.",
                "store":false,
                "stream":true
            })
        );
        for effort in [Effort::Low, Effort::Medium, Effort::Max] {
            let prepared = prepare(&luna(), Some(effort), &request).unwrap();
            let selected: Value = serde_json::from_slice(&prepared.body).unwrap();
            let mut expected = value.clone();
            expected["reasoning"] = json!({"effort": effort.as_str()});
            assert_eq!(selected, expected);
        }
    }

    #[test]
    fn a_picture_goes_along_as_an_input_of_its_own() {
        let mut request = text_request();
        let picture = |bytes: usize| Part::Image {
            data: "A".repeat(bytes),
            mime_type: "image/png".into(),
        };
        let words = Part::Text("What is written here?".into());
        request.messages = vec![Message::User(UserContent::Parts(vec![words, picture(3)]))];
        let prepared = prepare(&luna(), None, &request).unwrap();
        assert!(prepared.pictures && !prepared.tools);
        let value: Value = serde_json::from_slice(&prepared.body).unwrap();
        assert_eq!(
            value,
            json!({
                "model": "gpt-6-luna",
                "input": [{"role": "user", "content": [
                    {"type": "input_text", "text": "What is written here?"},
                    {"type": "input_image", "detail": "auto", "image_url": "data:image/png;base64,AAA"},
                ]}],
                "instructions": "Translate the literal input.",
                "store": false,
                "stream": true
            })
        );
        // A picture may be longer than a text.
        let mut seen = |bytes| {
            request.messages = vec![Message::User(UserContent::Parts(vec![picture(bytes)]))];
            prepare(&luna(), None, &request).is_ok()
        };
        assert!(seen(MAX_INPUT * 2) && !seen(MAX_PICTURES + 1));
    }

    #[test]
    fn only_this_builds_tools_go_in_one_namespace_and_calls_replay() {
        let mut request = chat_request();
        let prepared = prepare(&real(), None, &request).unwrap();
        let value: Value = serde_json::from_slice(&prepared.body).unwrap();
        assert!(prepared.tools);
        assert_eq!(value["parallel_tool_calls"], false);
        assert_eq!(value["tools"].as_array().unwrap().len(), 1);
        assert_eq!(value["tools"][0]["type"], "namespace");
        assert_eq!(value["tools"][0]["name"], NAMESPACE);
        let tools = value["tools"][0]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), chat::definitions().len());
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == "find_packs")
            .unwrap();
        assert_ne!(tool["description"], "untrusted description");
        assert_eq!(tool["strict"], false);
        assert_eq!(tool["parameters"]["additionalProperties"], false);

        let mut answer = AssistantMessage::new(
            moru_llm::Protocol::Other("chatgpt-plan-responses".into()),
            "chatgpt",
            "gpt-real",
        );
        answer.content.push(Block::ToolCall(ToolCall {
            id: "call_1".into(),
            name: "find_packs".into(),
            arguments: Map::from_iter([("query".into(), json!("atm"))]),
            thought_signature: None,
        }));
        request.messages.extend([
            Message::Assistant(answer),
            Message::ToolResult(ToolResult {
                tool_call_id: "call_1".into(),
                tool_name: "find_packs".into(),
                content: vec![Part::Text("{\"status\":\"done\"}".into())],
                is_error: false,
            }),
        ]);
        // The model may go on with another call after a result.
        let next = prepare(&real(), None, &request).unwrap();
        let value: Value = serde_json::from_slice(&next.body).unwrap();
        assert!(next.tools);
        assert_eq!(value["input"][1]["type"], "function_call");
        assert_eq!(value["input"][1]["name"], "find_packs");
        assert_eq!(value["input"][1]["arguments"], r#"{"query":"atm"}"#);
        assert_eq!(
            value["input"][2],
            json!({
                "type":"function_call_output", "call_id":"call_1", "output":"{\"status\":\"done\"}"
            })
        );
        request.tools.as_mut().unwrap()[0].name = "shell".into();
        assert!(prepare(&real(), None, &request).is_err());
    }

    #[test]
    fn terminal_output_does_not_accept_arbitrary_calls_or_arguments() {
        let mut reply = json!({"status":"completed", "output":[
            {"type":"reasoning", "encrypted_content":PRIVATE},
            {"type":"message", "role":"assistant", "content":[{"type":"output_text", "text":"찾아볼게요."}]},
            {"type":"function_call", "name":"find_packs", "namespace":NAMESPACE, "call_id":"call_1",
             "arguments":r#"{"query":"atm"}"#}
        ]});
        let (text, call) = final_output(&reply, true, |_| false).unwrap();
        let call = call.unwrap();
        assert_eq!(text, "찾아볼게요.");
        assert_eq!(call.name, "find_packs");
        assert_eq!(call.arguments["query"], "atm");
        assert!(final_output(&reply, false, |_| false).is_err());
        assert!(final_output(&reply, true, |id| id == "call_1").is_err());
        for invalid in [r#"["atm"]"#, r#"{"query":"#, "null"] {
            reply["output"][2]["arguments"] = json!(invalid);
            assert!(final_output(&reply, true, |_| false).is_err());
        }
        reply["output"][2]["arguments"] = json!(r#"{"query":"atm"}"#);
        reply["output"][2]["name"] = json!("shell");
        assert!(final_output(&reply, true, |_| false).is_err());
        reply["output"][2]["name"] = json!("find_packs");
        reply["output"][2]["namespace"] = json!("unexpected");
        assert!(final_output(&reply, true, |_| false).is_err());
    }

    #[test]
    fn only_delimited_completion_succeeds_and_accounts_for_reported_usage() {
        let chunks = concat!(
            "event: response.output_text.delta\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"돌\"}\r\n\r\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"output\":[],",
            "\"usage\":{\"input_tokens\":12,\"input_tokens_details\":{\"cached_tokens\":4},",
            "\"output_tokens\":8,\"total_tokens\":20,\"output_tokens_details\":{\"reasoning_tokens\":3}}}}\n"
        );
        let mut reader = FrameReader::new(Framing::Sse);
        let mut frames = Vec::new();
        for chunk in chunks.as_bytes().chunks(7) {
            reader.push(chunk, &mut frames);
        }
        assert_eq!(frames.len(), 1);
        assert!(
            matches!(decode_frame(frames.pop().unwrap()), Ok(WireEvent::Text(text)) if text == "돌")
        );
        reader.push(b"\n", &mut frames);
        let WireEvent::Completed(response) = decode_frame(frames.pop().unwrap()).unwrap() else {
            panic!("expected completed response");
        };
        let usage = response_usage(&response);
        assert_eq!(
            (
                usage.input,
                usage.cache_read,
                usage.output,
                usage.total_tokens
            ),
            (8, 4, 8, 20)
        );
        assert_eq!(usage.reasoning_tokens, Some(3));
        assert_eq!(usage.cost.total, 0.0);
        assert!(
            decode_frame(Frame {
                data: "[DONE]".into(),
                event: None
            })
            .is_err()
        );
        assert!(matches!(
            decode_frame(Frame {
                data: r#"{"type":"response.incomplete","response":{}}"#.into(),
                event: Some("response.incomplete".into()),
            }),
            Ok(WireEvent::Incomplete(_))
        ));
        assert_eq!(response_usage(&json!({})), Usage::default());
    }

    #[test]
    fn late_plan_limit_and_admission_errors_keep_only_safe_diagnostics() {
        let WireEvent::Failed(response) = decode_frame(Frame {
            event: Some("response.failed".into()),
            data: json!({"type":"response.failed", "response":{
                "instructions":PRIVATE,
                "error":{"code":USAGE_LIMIT, "message":PRIVATE}
            }})
            .to_string(),
        })
        .unwrap() else {
            panic!("a late quota refusal is a failure, not a completed response");
        };
        let mut headers = HeaderMap::new();
        headers.insert("x-request-id", HeaderValue::from_static("req_fixture1"));
        headers.insert("x-ratelimit-reset-ms", HeaderValue::from_static("1000"));
        let failure = provider_failure(Some(StatusCode::OK), &headers, &response, |_| false);
        assert_eq!(failure.code.as_deref(), Some(USAGE_LIMIT));
        assert!(
            failure
                .message
                .split_whitespace()
                .any(|field| field == "code=subscription_sharing_usage_limit_exceeded")
        );
        assert_eq!(failure.status, Some(200));
        assert_eq!(failure.flags, Flag::USAGE_LIMIT);
        assert!(failure.message.contains("request_id=req_fixture1"));
        assert!(!failure.message.contains(PRIVATE));
        assert!(!failure.message.contains("retry-after"));
        headers.insert("retry-after", HeaderValue::from_static("17"));
        let later = provider_failure(
            Some(StatusCode::TOO_MANY_REQUESTS),
            &headers,
            &response,
            |_| false,
        );
        assert!(later.message.contains("retry-after-ms=17000"));
        // A reset the body states is the plan's own.
        let stated = provider_failure(
            Some(StatusCode::TOO_MANY_REQUESTS),
            &HeaderMap::new(),
            &json!({"error":{"code":USAGE_LIMIT, "resets_in_seconds":5400}}),
            |_| false,
        );
        assert!(stated.message.contains("retry-after-ms=5400000"));

        let admission = provider_failure(
            Some(StatusCode::FORBIDDEN),
            &headers,
            &json!({
                "detail":[{"message":PRIVATE, "loc":["input",PRIVATE], "input":PRIVATE}]
            }),
            |text| text == "req_fixture1",
        );
        assert_eq!(admission.status, Some(403));
        assert!(admission.message.contains("admission"));
        assert!(!admission.message.contains("req_fixture1"));
        assert!(!admission.message.contains(PRIVATE));
    }

    #[test]
    fn a_refused_account_is_told_apart_from_a_used_up_plan_and_a_missing_model() {
        for (status, code, cause) in [
            (
                403,
                "subscription_sharing_user_not_eligible",
                "signin-not-eligible: ",
            ),
            (
                403,
                "subscription_sharing_route_not_supported",
                "signin-not-eligible: ",
            ),
            (
                403,
                "subscription_sharing_v2_client_not_enabled",
                "signin-not-eligible: ",
            ),
            (
                403,
                "chatpass_v2_scope_not_authorized",
                "signin-not-eligible: ",
            ),
            (403, "unheard_of", "signin-not-eligible: "),
            (401, "invalid_token", "signin-expired: "),
            (404, "model_not_found", "signin-model: "),
            (429, USAGE_LIMIT, ""),
            (503, "subscription_sharing_usage_unavailable", ""),
        ] {
            let failure = crate::signin::named(provider_failure(
                Some(StatusCode::from_u16(status).unwrap()),
                &HeaderMap::new(),
                &json!({"error": {"code": code}}),
                |_| false,
            ));
            assert!(
                failure.message.starts_with(cause),
                "{code}: {}",
                failure.message
            );
            assert_eq!(
                failure.message.starts_with("signin-"),
                !cause.is_empty(),
                "{code}"
            );
        }
    }

    #[test]
    fn a_job_waits_for_a_refusal_that_ends_a_started_answer() {
        for (code, reason) in [
            (USAGE_LIMIT, PauseReason::Quota),
            ("invalid_token", PauseReason::AccountRefused),
        ] {
            let mut turn = AssistantMessage::new(Protocol::OpenAiResponses, "chatgpt", "fixture");
            let refusal = provider_failure(
                Some(StatusCode::OK),
                &HeaderMap::new(),
                &json!({"error": {"code": code}}),
                |_| false,
            );
            plan::fail(&mut turn, refusal);
            let CallError::Quota(pause) = classify(&turn) else {
                panic!("{code} is no batch's own problem");
            };
            assert_eq!(pause.reason, reason, "{code}");
        }
    }

    #[tokio::test]
    async fn text_stream_never_emits_a_bearer_split_across_deltas() {
        let grant = Grant::test_fixture(PRIVATE);
        let (send, mut receive) = mpsc::channel(8);
        let mut live = LiveText::default();
        let intro = "예시: ";
        live.push(&send, &format!("{intro}{}", &PRIVATE[..9]), &grant)
            .await
            .unwrap();
        assert_eq!(receive.try_recv().unwrap(), Event::TextStart { index: 0 });
        assert_eq!(
            receive.try_recv().unwrap(),
            Event::TextDelta {
                index: 0,
                delta: intro.to_owned(),
            }
        );
        assert!(receive.try_recv().is_err());
        live.push(&send, &format!("{} 끝", &PRIVATE[9..]), &grant)
            .await
            .unwrap();
        let mut redacted = format!("{intro}{PRIVATE} 끝");
        grant.redact(&mut redacted);
        live.finish(&send, &redacted).await.unwrap();
        assert!(!redacted.contains(PRIVATE));
        assert_eq!(
            receive.try_recv().unwrap(),
            Event::TextDelta {
                index: 0,
                delta: redacted[intro.len()..].to_owned(),
            }
        );
        assert_eq!(
            receive.try_recv().unwrap(),
            Event::TextEnd {
                index: 0,
                content: redacted
            }
        );
    }
}
