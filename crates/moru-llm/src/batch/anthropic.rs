//! Anthropic Message Batches: one JSON request with every item's `params`,
//! results as JSONL from the batch's `results` endpoint. A batch keeps no
//! tag of ours, so a lost one is told by its size among the batches made
//! after the submit.

use reqwest::Method;
use serde_json::{Map, Value, json};

use super::{BatchClient, BatchError, BatchResult, BatchState, BatchStatus, parse};
use crate::catalog::Model;
use crate::cost::now_ms;
use crate::http::Frame;
use crate::retry::parse_iso_ms;
use crate::types::{AssistantMessage, Request};
use crate::wire::anthropic::Stream;

fn batches(client: &BatchClient) -> String {
    format!("{}/v1/messages/batches", client.base())
}

/// One item of the batch: `{"custom_id":…,"params":…}`.
pub(super) fn push_item(out: &mut String, custom_id: &str, params: &str) {
    out.push_str("{\"custom_id\":");
    super::push_json_str(out, custom_id);
    out.push_str(",\"params\":");
    out.push_str(params);
    out.push('}');
}

pub(super) async fn submit(
    client: &BatchClient,
    requests: &[Request],
    tag: &str,
) -> Result<BatchStatus, BatchError> {
    let mut body = String::from("{\"requests\":[");
    let mut headers = None;
    for item in client.items(requests) {
        if headers.is_some() {
            body.push(',');
        }
        let id = super::custom_id(tag, &item.custom_id).expect("submit checked the tag");
        push_item(&mut body, &id, &item.body);
        headers.get_or_insert(item.headers);
    }
    let Some(headers) = headers else {
        return Err(super::no_requests());
    };
    body.push_str("]}");
    let deadline = client.deadlines.upload_for(body.len());
    let text = client
        .call(
            Method::POST,
            &batches(client),
            &headers,
            Some(("application/json", body.into_bytes())),
            deadline,
            true,
        )
        .await?;
    super::created(status_of(&text))
}

/// A page of `limit` of the workspace's batches, newest first, after
/// `after`.
pub(super) fn list_url(client: &BatchClient, after: Option<&str>, limit: usize) -> String {
    let mut url = format!("{}?limit={limit}", batches(client));
    if let Some(after) = after {
        url.push_str("&after_id=");
        url.push_str(after);
    }
    url
}

pub(super) async fn status(client: &BatchClient, id: &str) -> Result<BatchStatus, BatchError> {
    let url = format!("{}/{id}", batches(client));
    let text = client
        .plain(Method::GET, &url, client.deadlines.call)
        .await?;
    status_of(&text)
}

pub(super) async fn cancel(client: &BatchClient, id: &str) -> Result<BatchStatus, BatchError> {
    let url = format!("{}/{id}/cancel", batches(client));
    let text = client
        .plain(Method::POST, &url, client.deadlines.call)
        .await?;
    status_of(&text)
}

/// Read from the documented endpoint rather than the batch's `results_url`,
/// which would get the key wherever it points.
pub(super) async fn results(client: &BatchClient, id: &str) -> Result<String, BatchError> {
    let url = format!("{}/{id}/results", batches(client));
    client
        .plain(Method::GET, &url, client.deadlines.download)
        .await
}

fn status_of(text: &str) -> Result<BatchStatus, BatchError> {
    batch_of(&parse(text, "a message batch")?)
}

pub(super) fn batch_of(batch: &Value) -> Result<BatchStatus, BatchError> {
    let id = batch["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| BatchError::new("The message batch has no id."))?;
    let state = match batch["processing_status"].as_str() {
        Some("ended") => BatchState::Ended,
        Some("canceling") => BatchState::Canceling,
        _ => BatchState::Running,
    };
    let count = |name: &str| batch["request_counts"][name].as_u64().unwrap_or(0);
    let done = count("succeeded") + count("errored") + count("canceled") + count("expired");
    Ok(BatchStatus {
        done,
        total: done + count("processing"),
        // RFC 3339, such as `2024-09-24T18:37:24.100435Z`.
        created_ms: batch["created_at"]
            .as_str()
            .and_then(parse_iso_ms)
            .and_then(|ms| u64::try_from(ms).ok()),
        ..BatchStatus::new(id, state)
    })
}

pub(super) fn result(client: &BatchClient, line: &Value) -> Option<BatchResult> {
    let custom_id = line["custom_id"].as_str()?.to_owned();
    let result = &line["result"];
    let message = match result["type"].as_str() {
        Some("succeeded") => decode(&client.priced, &result["message"]),
        Some("errored") => {
            let error = &result["error"];
            let kind = error
                .pointer("/error/type")
                .and_then(Value::as_str)
                .unwrap_or("api_error");
            client.http_error_turn(error_status(kind), error)
        }
        Some("expired") => client.unrun_turn("The batch expired before this request ran.".into()),
        Some("canceled") => {
            client.unrun_turn("The batch was cancelled before this request ran.".into())
        }
        _ => client.unrun_turn(format!("The batch gave this request no outcome: {result}")),
    };
    Some(BatchResult { custom_id, message })
}

/// The HTTP status Anthropic answers each error type with.
fn error_status(kind: &str) -> u16 {
    match kind {
        "invalid_request_error" => 400,
        "authentication_error" => 401,
        "billing_error" => 402,
        "permission_error" => 403,
        "not_found_error" => 404,
        "request_too_large" => 413,
        "rate_limit_error" => 429,
        "timeout_error" => 504,
        "overloaded_error" => 529,
        _ => 500,
    }
}

/// A finished message as the stream that would have carried it.
fn decode(model: &Model, message: &Value) -> AssistantMessage {
    let frame = |data: Value| Frame {
        event: data["type"].as_str().map(str::to_owned),
        data: data.to_string(),
    };
    let usage = message.get("usage").cloned().unwrap_or(Value::Null);
    let mut frames = vec![frame(json!({
        "type": "message_start",
        "message": {"id": message["id"], "usage": usage},
    }))];
    for (index, block) in message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut start = block.clone();
        let text = (block["type"] == "text").then(|| block["text"].clone());
        if text.is_some() {
            start["text"] = json!("");
        }
        frames.push(frame(json!({
            "type": "content_block_start",
            "index": index,
            "content_block": start,
        })));
        if let Some(text) = text {
            frames.push(frame(json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {"type": "text_delta", "text": text},
            })));
        }
        frames.push(frame(json!({"type": "content_block_stop", "index": index})));
    }
    let mut delta = Map::new();
    delta.insert("stop_reason".into(), message["stop_reason"].clone());
    if let Some(details) = message.get("stop_details") {
        delta.insert("stop_details".into(), details.clone());
    }
    frames.push(frame(
        json!({"type": "message_delta", "delta": delta, "usage": usage}),
    ));
    frames.push(frame(json!({"type": "message_stop"})));
    super::replay(Box::new(Stream::new(model.clone(), now_ms())), frames)
}
