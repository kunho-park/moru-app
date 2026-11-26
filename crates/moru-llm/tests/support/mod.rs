//! A one-shot local HTTP server and the fixture plumbing shared by the tests.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use moru_llm::{
    AssistantMessage, Block, Effort, Event, Message, Part, Protocol, Request, StopReason, Tool,
    ToolCall, ToolChoice, ToolResult, UserContent,
};

/// What the client sent.
#[derive(Clone, Debug, Default)]
pub struct Captured {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    /// The body as sent, for bodies that are not JSON.
    pub raw: Vec<u8>,
}

impl Captured {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Serves one canned response and records the request it answered.
pub struct MockServer {
    pub base: String,
    captured: Arc<Mutex<Option<Captured>>>,
}

impl MockServer {
    pub async fn start(status: u16, headers: Vec<(String, String)>, body: String) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let captured = Arc::new(Mutex::new(None));
        let slot = captured.clone();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let Some(request) = read_request(&mut socket).await else {
                return;
            };
            *slot.lock().expect("capture lock") = Some(request);
            let mut head = format!("HTTP/1.1 {status} Mock\r\n");
            for (key, value) in &headers {
                head.push_str(&format!("{key}: {value}\r\n"));
            }
            head.push_str(&format!(
                "content-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            ));
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(body.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
        MockServer { base, captured }
    }

    pub fn captured(&self) -> Captured {
        self.captured
            .lock()
            .expect("capture lock")
            .clone()
            .expect("the client sent a request")
    }
}

/// What a [`SequenceServer`] does with one request.
pub enum Reply {
    /// Answers with this status and JSON body.
    Answer(u16, String),
    /// Answers with this status, `date` header and JSON body.
    Dated(u16, &'static str, String),
    /// Answers with this status and JSON body once this long has passed.
    Late(Duration, u16, String),
    /// Starts this answer, announcing more body than it sends, and hangs up.
    Truncated(u16, String),
    /// Never answers and keeps the connection open.
    Silent,
}

/// Plays canned replies in order, one per request, and records every
/// request it got.
pub struct SequenceServer {
    pub base: String,
    requests: Arc<Mutex<Vec<Captured>>>,
}

impl SequenceServer {
    pub async fn start(responses: Vec<(u16, String)>) -> SequenceServer {
        let replies = responses
            .into_iter()
            .map(|(status, body)| Reply::Answer(status, body))
            .collect();
        SequenceServer::script(replies).await
    }

    /// Plays `replies` in order, one per request.
    pub async fn script(replies: Vec<Reply>) -> SequenceServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        tokio::spawn(async move {
            let mut held = Vec::new();
            for reply in replies {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let Some(request) = read_request(&mut socket).await else {
                    return;
                };
                log.lock().expect("capture lock").push(request);
                let (status, body, announced, date) = match reply {
                    Reply::Answer(status, body) => {
                        let length = body.len();
                        (status, body, length, None)
                    }
                    Reply::Dated(status, date, body) => {
                        let length = body.len();
                        (status, body, length, Some(date))
                    }
                    Reply::Late(after, status, body) => {
                        tokio::time::sleep(after).await;
                        let length = body.len();
                        (status, body, length, None)
                    }
                    Reply::Truncated(status, body) => {
                        let length = body.len() + 64;
                        (status, body, length, None)
                    }
                    Reply::Silent => {
                        held.push(socket);
                        continue;
                    }
                };
                let date = date.map_or(String::new(), |date| format!("date: {date}\r\n"));
                let head = format!(
                    "HTTP/1.1 {status} Mock\r\ncontent-type: application/json\r\ncontent-length: {announced}\r\n{date}connection: close\r\n\r\n"
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(body.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
            if !held.is_empty() {
                // Later connections are refused; the silent ones stay open
                // until the test ends.
                drop(listener);
                std::future::pending::<()>().await;
            }
        });
        SequenceServer { base, requests }
    }

    pub fn requests(&self) -> Vec<Captured> {
        self.requests.lock().expect("capture lock").clone()
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<Captured> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split(' ');
    let method = request_line.next().unwrap_or("").to_owned();
    let path = request_line.next().unwrap_or("").to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_lowercase(), value.trim().to_owned()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(key, _)| key == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < length {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Some(Captured {
        method,
        path,
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        raw: body,
    })
}

/// The scheme-and-host-less part of a URL.
pub fn url_path(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.find('/').map_or("/", |index| &rest[index..])
}

fn effort(value: &Value) -> Option<Effort> {
    value.as_str().and_then(|name| name.parse().ok())
}

fn parts(value: &Value) -> Vec<Part> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| match part["type"].as_str() {
            Some("text") => Some(Part::Text(part["text"].as_str().unwrap_or("").to_owned())),
            Some("image") => Some(Part::Image {
                data: part["data"].as_str().unwrap_or("").to_owned(),
                mime_type: part["mimeType"].as_str().unwrap_or("").to_owned(),
            }),
            _ => None,
        })
        .collect()
}

/// An omp `Context` + options (as the fixtures spell them) as a moru request.
pub fn request_from_fixture(context: &Value, options: &Value) -> Request {
    let messages = context["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|message| match message["role"].as_str() {
            Some("user") => Message::User(match &message["content"] {
                Value::String(text) => UserContent::Text(text.clone()),
                other => UserContent::Parts(parts(other)),
            }),
            Some("toolResult") => Message::ToolResult(ToolResult {
                tool_call_id: message["toolCallId"].as_str().unwrap_or("").to_owned(),
                tool_name: message["toolName"].as_str().unwrap_or("").to_owned(),
                content: parts(&message["content"]),
                is_error: message["isError"].as_bool().unwrap_or(false),
            }),
            _ => {
                let mut turn = AssistantMessage::new(
                    Protocol::parse(message["api"].as_str().unwrap_or("")),
                    message["provider"].as_str().unwrap_or(""),
                    message["model"].as_str().unwrap_or(""),
                );
                turn.stop_reason = match message["stopReason"].as_str() {
                    Some("toolUse") => StopReason::ToolUse,
                    Some("length") => StopReason::Length,
                    Some("error") => StopReason::Error,
                    _ => StopReason::Stop,
                };
                turn.content = message["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|block| match block["type"].as_str() {
                        Some("text") => Some(Block::Text {
                            text: block["text"].as_str().unwrap_or("").to_owned(),
                            signature: block["textSignature"].as_str().map(str::to_owned),
                        }),
                        Some("thinking") => Some(Block::Thinking {
                            thinking: block["thinking"].as_str().unwrap_or("").to_owned(),
                            signature: block["thinkingSignature"].as_str().map(str::to_owned),
                        }),
                        Some("toolCall") => Some(Block::ToolCall(ToolCall {
                            id: block["id"].as_str().unwrap_or("").to_owned(),
                            name: block["name"].as_str().unwrap_or("").to_owned(),
                            arguments: block["arguments"].as_object().cloned().unwrap_or_default(),
                            thought_signature: block["thoughtSignature"]
                                .as_str()
                                .map(str::to_owned),
                        })),
                        _ => None,
                    })
                    .collect();
                Message::Assistant(turn)
            }
        })
        .collect();
    let tools = context["tools"].as_array().map(|tools| {
        tools
            .iter()
            .map(|tool| Tool {
                name: tool["name"].as_str().unwrap_or("").to_owned(),
                description: tool["description"].as_str().unwrap_or("").to_owned(),
                parameters: tool["parameters"].clone(),
                strict: tool["strict"].as_bool(),
            })
            .collect()
    });
    Request {
        system: context["systemPrompt"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|prompt| prompt.as_str().map(str::to_owned))
            .collect(),
        messages,
        tools,
        reasoning: effort(&options["reasoning"]),
        max_tokens: options["maxTokens"].as_u64(),
        tool_choice: match options["toolChoice"].as_str() {
            Some("auto") => Some(ToolChoice::Auto),
            Some("none") => Some(ToolChoice::None),
            Some("required") | Some("any") => Some(ToolChoice::Required),
            _ => None,
        },
        session_id: options["sessionId"].as_str().map(str::to_owned),
        ..Request::default()
    }
}

fn tool_call_json(call: &ToolCall) -> Value {
    let id = if is_generated_id(&call.id) {
        "<generated>".to_owned()
    } else {
        call.id.clone()
    };
    json!({"id": id, "name": call.name, "arguments": Value::Object(call.arguments.clone())})
}

/// Gemini ids moru makes up: `<name>_<unix ms>_<n>`.
fn is_generated_id(id: &str) -> bool {
    let mut pieces = id.rsplitn(3, '_');
    let counter = pieces.next().unwrap_or("");
    let millis = pieces.next().unwrap_or("");
    pieces.next().is_some()
        && !counter.is_empty()
        && counter.chars().all(|c| c.is_ascii_digit())
        && millis.len() >= 10
        && millis.chars().all(|c| c.is_ascii_digit())
}

fn message_json(message: &AssistantMessage) -> Value {
    let content: Vec<Value> = message
        .content
        .iter()
        .map(|block| match block {
            Block::Text { text, .. } => json!({"type": "text", "text": text}),
            Block::Thinking {
                thinking,
                signature,
            } => {
                let mut block = Map::new();
                block.insert("type".into(), json!("thinking"));
                block.insert("thinking".into(), json!(thinking));
                if let Some(signature) = signature.as_deref().filter(|s| !s.is_empty()) {
                    block.insert("signature".into(), json!(signature));
                }
                Value::Object(block)
            }
            Block::RedactedThinking { .. } => json!({"type": "redactedThinking"}),
            Block::ToolCall(call) => {
                let mut value = tool_call_json(call);
                value["type"] = json!("toolCall");
                value
            }
        })
        .collect();
    let usage = &message.usage;
    let mut out = Map::new();
    out.insert("stopReason".into(), json!(message.stop_reason.as_str()));
    out.insert("content".into(), Value::Array(content));
    out.insert(
        "usage".into(),
        json!({
            "input": usage.input,
            "output": usage.output,
            "cacheRead": usage.cache_read,
            "cacheWrite": usage.cache_write,
            "totalTokens": usage.total_tokens,
            "cost": {
                "input": usage.cost.input,
                "output": usage.cost.output,
                "cacheRead": usage.cost.cache_read,
                "cacheWrite": usage.cost.cache_write,
                "total": usage.cost.total,
            },
        }),
    );
    if let Some(id) = &message.response_id {
        out.insert("responseId".into(), json!(id));
    }
    if let Some(error) = &message.error_message {
        out.insert("errorMessage".into(), json!(error));
    }
    if let Some(status) = message.error_status {
        out.insert("errorStatus".into(), json!(status));
    }
    Value::Object(out)
}

/// An event in the fixtures' JSON shape.
pub fn event_json(event: &Event) -> Value {
    match event {
        Event::Start => json!({"type": "start"}),
        Event::TextStart { index } => json!({"type": "text_start", "index": index}),
        Event::TextDelta { index, delta } => {
            json!({"type": "text_delta", "index": index, "delta": delta})
        }
        Event::TextEnd { index, content } => {
            json!({"type": "text_end", "index": index, "content": content})
        }
        Event::ThinkingStart { index } => json!({"type": "thinking_start", "index": index}),
        Event::ThinkingDelta { index, delta } => {
            json!({"type": "thinking_delta", "index": index, "delta": delta})
        }
        Event::ThinkingEnd { index, content } => {
            json!({"type": "thinking_end", "index": index, "content": content})
        }
        Event::ToolCallStart { index } => json!({"type": "toolcall_start", "index": index}),
        Event::ToolCallDelta { index, delta } => {
            json!({"type": "toolcall_delta", "index": index, "delta": delta})
        }
        Event::ToolCallEnd { index, tool_call } => {
            json!({"type": "toolcall_end", "index": index, "toolCall": tool_call_json(tool_call)})
        }
        Event::Done { reason, message } => {
            json!({"type": "done", "reason": reason.as_str(), "message": message_json(message)})
        }
        Event::Error { reason, message } => {
            json!({"type": "error", "reason": reason.as_str(), "message": message_json(message)})
        }
    }
}

/// JSON equality with floats compared to 1e-12 relative error; the first
/// difference as a path.
pub fn diff(expected: &Value, actual: &Value, path: &str) -> Option<String> {
    match (expected, actual) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (
                a.as_f64().unwrap_or(f64::NAN),
                b.as_f64().unwrap_or(f64::NAN),
            );
            let close = a == b || (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1e-300);
            (!close).then(|| format!("{path}: expected {a}, got {b}"))
        }
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys()) {
                let (left, right) = (a.get(key), b.get(key));
                match (left, right) {
                    (Some(left), Some(right)) => {
                        if let Some(found) = diff(left, right, &format!("{path}.{key}")) {
                            return Some(found);
                        }
                    }
                    (None, None) => {}
                    _ => {
                        return Some(format!(
                            "{path}.{key}: expected {}, got {}",
                            left.map_or("nothing".into(), Value::to_string),
                            right.map_or("nothing".into(), Value::to_string)
                        ));
                    }
                }
            }
            None
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Some(format!(
                    "{path}: expected {} items, got {}\nexpected {}\ngot      {}",
                    a.len(),
                    b.len(),
                    expected,
                    actual
                ));
            }
            a.iter()
                .zip(b)
                .enumerate()
                .find_map(|(index, (left, right))| diff(left, right, &format!("{path}[{index}]")))
        }
        _ => (expected != actual).then(|| format!("{path}: expected {expected}, got {actual}")),
    }
}
