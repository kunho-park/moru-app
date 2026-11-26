//! OpenAI's Batch API: the requests as a JSONL file uploaded with purpose
//! `batch`, a batch over that file for the endpoint the route uses, results
//! in an output file and failures in an error file.

use reqwest::Method;
use serde_json::{Value, json};

use super::{BatchClient, BatchError, BatchRequest, BatchResult, BatchState, BatchStatus, parse};
use crate::catalog::Model;
use crate::cost::now_ms;
use crate::http::{Failure, Frame};
use crate::types::AssistantMessage;
use crate::wire::openai_responses::{Dialect, Stream};

pub(super) async fn submit(
    client: &BatchClient,
    headers: &[(String, String)],
    endpoint: &str,
    requests: &[&BatchRequest],
) -> Result<BatchStatus, BatchError> {
    let mut lines = String::new();
    for request in requests {
        let line = json!({
            "custom_id": request.custom_id,
            "method": "POST",
            "url": endpoint,
            "body": request.body,
        });
        lines.push_str(&line.to_string());
        lines.push('\n');
    }
    // JSON text never holds a raw line break, so the boundary cannot occur
    // inside the file.
    let boundary = format!("moru-{}", uuid::Uuid::new_v4().simple());
    let form = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\nbatch\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"moru-batch.jsonl\"\r\n\
         Content-Type: application/jsonl\r\n\r\n{lines}\r\n--{boundary}--\r\n"
    );
    let content_type = format!("multipart/form-data; boundary={boundary}");
    let text = client
        .call(
            Method::POST,
            &format!("{}/files", client.base()),
            headers,
            Some((&content_type, form.into_bytes())),
        )
        .await?;
    let file = parse(&text, "an uploaded file")?;
    let file_id = file["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| BatchError::new("The uploaded batch file has no id."))?;
    let body = json!({
        "input_file_id": file_id,
        "endpoint": endpoint,
        "completion_window": "24h",
    })
    .to_string();
    let text = client
        .call(
            Method::POST,
            &format!("{}/batches", client.base()),
            headers,
            Some(("application/json", body.into_bytes())),
        )
        .await?;
    status_of(&text)
}

pub(super) async fn status(client: &BatchClient, id: &str) -> Result<BatchStatus, BatchError> {
    let url = format!("{}/batches/{id}", client.base());
    let text = client
        .call(Method::GET, &url, &client.auth_headers(), None)
        .await?;
    status_of(&text)
}

pub(super) async fn cancel(client: &BatchClient, id: &str) -> Result<BatchStatus, BatchError> {
    let url = format!("{}/batches/{id}/cancel", client.base());
    let text = client
        .call(Method::POST, &url, &client.auth_headers(), None)
        .await?;
    status_of(&text)
}

pub(super) async fn results(
    client: &BatchClient,
    status: &BatchStatus,
) -> Result<Vec<BatchResult>, BatchError> {
    let mut out = Vec::new();
    for file in [&status.output_file, &status.error_file]
        .into_iter()
        .flatten()
    {
        let file = super::checked_id(file)?;
        let url = format!("{}/files/{file}/content", client.base());
        let text = client
            .call(Method::GET, &url, &client.auth_headers(), None)
            .await?;
        out.extend(
            text.lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter_map(|line| result(client, &line)),
        );
    }
    Ok(out)
}

fn status_of(text: &str) -> Result<BatchStatus, BatchError> {
    let batch = parse(text, "a batch")?;
    let id = batch["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| BatchError::new("The batch has no id."))?;
    let status = batch["status"].as_str().unwrap_or("");
    let state = match status {
        "completed" | "expired" | "cancelled" | "failed" => BatchState::Ended,
        "cancelling" => BatchState::Canceling,
        _ => BatchState::Running,
    };
    let count = |name: &str| batch["request_counts"][name].as_u64().unwrap_or(0);
    let failure = (status == "failed").then(|| {
        let reasons: Vec<String> = batch["errors"]["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|error| {
                let message = error["message"].as_str()?;
                Some(match error["code"].as_str() {
                    Some(code) => format!("{code}: {message}"),
                    None => message.to_owned(),
                })
            })
            .collect();
        if reasons.is_empty() {
            "The batch input was rejected.".to_owned()
        } else {
            reasons.join("; ")
        }
    });
    let file = |name: &str| {
        batch[name]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    Ok(BatchStatus {
        done: count("completed") + count("failed"),
        total: count("total"),
        failure,
        output_file: file("output_file_id"),
        error_file: file("error_file_id"),
        ..BatchStatus::new(id, state)
    })
}

fn result(client: &BatchClient, line: &Value) -> Option<BatchResult> {
    let custom_id = line["custom_id"].as_str()?.to_owned();
    let response = &line["response"];
    let message = if response.is_object() {
        let status = response["status_code"].as_u64().unwrap_or(0);
        let status = u16::try_from(status).unwrap_or(0);
        if (200..300).contains(&status) {
            decode(&client.priced, &response["body"])
        } else {
            client.http_error_turn(status, &response["body"])
        }
    } else {
        let error = &line["error"];
        let code = error["code"].as_str().unwrap_or("");
        let text = error["message"]
            .as_str()
            .unwrap_or("The batch request failed.");
        let message = if code.is_empty() {
            text.to_owned()
        } else {
            format!("{code}: {text}")
        };
        // An expired or cancelled request never ran.
        if matches!(code, "batch_expired" | "batch_cancelled") {
            client.unrun_turn(message)
        } else {
            client.error_turn(Failure {
                code: (!code.is_empty()).then(|| code.to_owned()),
                ..Failure::new(message)
            })
        }
    };
    Some(BatchResult { custom_id, message })
}

/// A finished response as the stream that would have carried it.
fn decode(model: &Model, body: &Value) -> AssistantMessage {
    let frame = |data: Value| Frame {
        event: None,
        data: data.to_string(),
    };
    let mut frames = vec![frame(json!({
        "type": "response.created",
        "response": {"id": body["id"]},
    }))];
    for (index, item) in body["output"].as_array().into_iter().flatten().enumerate() {
        frames.push(frame(json!({
            "type": "response.output_item.added",
            "output_index": index,
            "item": item,
        })));
        frames.push(frame(json!({
            "type": "response.output_item.done",
            "output_index": index,
            "item": item,
        })));
    }
    frames.push(frame(
        json!({"type": "response.completed", "response": body}),
    ));
    super::replay(
        Box::new(Stream::new(model.clone(), now_ms(), Dialect::Responses)),
        frames,
    )
}
