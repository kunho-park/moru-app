//! Batch endpoints against a local server playing Anthropic's and OpenAI's
//! documented responses: what goes out is the streaming call's body, what
//! comes back is the turn that call would have produced, at batch prices.

mod support;

use moru_llm::batch::{BatchClient, BatchState, Route, batch_cost};
use moru_llm::cost::calculate_usage_cost;
use moru_llm::retry::{self, Flag};
use moru_llm::{Client, Message, Model, Request, StopReason, Usage, UserContent, catalog};
use serde_json::{Value, json};

use support::SequenceServer;

/// Key-shaped values are assembled at run time, never written out.
fn anthropic_key() -> String {
    ["sk", "ant", "api03", "batch", "test"].join("-")
}

fn openai_key() -> String {
    ["sk", "proj", "batch", "test"].join("-")
}

fn model(provider: &str, id: &str, base: &str) -> Model {
    let mut model = catalog()
        .model(provider, id)
        .unwrap_or_else(|| panic!("{provider}/{id} is in the catalog"))
        .clone();
    model.base_url = base.to_owned();
    model
}

/// A lane call: the translation prompt, v1's sampling, the job's session.
fn request(user: &str) -> Request {
    Request {
        system: vec!["You translate Minecraft text.".into()],
        messages: vec![Message::User(UserContent::Text(user.into()))],
        max_tokens: Some(8192),
        temperature: Some(0.3),
        session_id: Some("job-1".into()),
        ..Request::default()
    }
}

fn without_streaming(mut body: Value) -> Value {
    let params = body.as_object_mut().expect("a JSON object body");
    params.remove("stream");
    params.remove("stream_options");
    body
}

fn priced(model: &Model, input: u64, output: u64) -> f64 {
    let mut usage = Usage {
        input,
        output,
        ..Usage::default()
    };
    calculate_usage_cost(&batch_cost(model), &mut usage, None).total
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-12
}

fn jsonl(lines: &[Value]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

#[tokio::test]
async fn anthropic_submit_sends_the_streaming_body_without_stream() {
    let server = SequenceServer::start(vec![(
        200,
        json!({
            "id": "msgbatch_01", "type": "message_batch", "processing_status": "in_progress",
            "request_counts": {"processing": 1, "succeeded": 0, "errored": 0, "canceled": 0, "expired": 0},
            "ended_at": null, "created_at": "2026-11-26T00:00:00Z", "expires_at": "2026-11-27T00:00:00Z",
            "cancel_initiated_at": null, "results_url": null,
        })
        .to_string(),
    )])
    .await;
    let client = Client::new(
        model("anthropic", "claude-haiku-5-5", &server.base),
        Some(anthropic_key()),
    );
    let batch = BatchClient::for_client(&client).expect("an API key on Anthropic's route");
    assert_eq!(batch.route(), Route::Anthropic);
    let request = request("[[ ## entries ## ]]\n{\"a\": \"Diamond\"}");
    let wire = client.wire_request(&request).unwrap();
    let item = batch.render(&request).unwrap();
    assert_eq!(item.body(), &without_streaming(wire.body.clone()));
    assert_eq!(item.custom_id.len(), 32);
    assert!(item.custom_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(batch.render(&request).unwrap().custom_id, item.custom_id);
    assert_ne!(
        batch.render(&self::request("other")).unwrap().custom_id,
        item.custom_id
    );

    // The same request twice goes out once.
    let status = batch.submit(&[item.clone(), item.clone()]).await.unwrap();
    assert_eq!(status.id, "msgbatch_01");
    assert_eq!(status.state, BatchState::Running);
    assert_eq!((status.done, status.total), (0, 1));

    let sent = &server.requests()[0];
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.path, "/v1/messages/batches");
    assert_eq!(sent.header("x-api-key"), Some(anthropic_key().as_str()));
    assert_eq!(sent.header("anthropic-version"), Some("2023-06-01"));
    let beta = wire
        .headers
        .iter()
        .find(|(name, _)| name == "anthropic-beta")
        .map(|(_, value)| value.as_str());
    assert_eq!(sent.header("anthropic-beta"), beta);
    assert_ne!(sent.header("accept"), Some("text/event-stream"));
    assert_eq!(
        sent.body,
        json!({"requests": [{"custom_id": item.custom_id, "params": item.body()}]})
    );
}

#[tokio::test]
async fn anthropic_results_become_the_turns_their_calls_would_end_with() {
    let message = json!({
        "id": "msg_01", "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
        "content": [
            {"type": "thinking", "thinking": "Names stay.", "signature": "sig"},
            {"type": "text", "text": "{\"translations\": {\"a\": \"다이아몬드\"}}"},
        ],
        "stop_reason": "end_turn", "stop_sequence": null,
        "usage": {"input_tokens": 1200, "output_tokens": 40, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0},
    });
    let results = jsonl(&[
        json!({"custom_id": "ok", "result": {"type": "succeeded", "message": message}}),
        json!({"custom_id": "busy", "result": {"type": "errored", "error": {"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}}}),
        json!({"custom_id": "bad", "result": {"type": "errored", "error": {"type": "error", "error": {"type": "invalid_request_error", "message": "max_tokens: too large"}}}}),
        json!({"custom_id": "late", "result": {"type": "expired"}}),
        json!({"custom_id": "stopped", "result": {"type": "canceled"}}),
    ]);
    let server = SequenceServer::start(vec![
        (
            200,
            json!({
                "id": "msgbatch_01", "type": "message_batch", "processing_status": "ended",
                "request_counts": {"processing": 0, "succeeded": 1, "errored": 2, "canceled": 1, "expired": 1},
                "results_url": "https://elsewhere.example/results",
            })
            .to_string(),
        ),
        (200, results),
    ])
    .await;
    let model = model("anthropic", "claude-haiku-5-5", &server.base);
    let client = Client::new(model.clone(), Some(anthropic_key()));
    let batch = BatchClient::for_client(&client).unwrap();

    let status = batch.status("msgbatch_01").await.unwrap();
    assert_eq!(status.state, BatchState::Ended);
    assert_eq!((status.done, status.total), (5, 5));
    let results = batch.results(&status).await.unwrap();
    let by_id = |id: &str| {
        &results
            .iter()
            .find(|result| result.custom_id == id)
            .unwrap_or_else(|| panic!("a result for {id}"))
            .message
    };

    let ok = by_id("ok");
    assert_eq!(ok.stop_reason, StopReason::Stop);
    assert_eq!(ok.text(), "{\"translations\": {\"a\": \"다이아몬드\"}}");
    assert_eq!(ok.response_id.as_deref(), Some("msg_01"));
    assert_eq!((ok.usage.input, ok.usage.output), (1200, 40));
    assert!(close(ok.usage.cost.total, priced(&model, 1200, 40)));
    assert!(close(
        ok.usage.cost.total * 2.0,
        (1200.0 * model.cost.rates.input + 40.0 * model.cost.rates.output) / 1e6
    ));

    let busy = by_id("busy");
    assert_eq!(busy.stop_reason, StopReason::Error);
    assert_eq!(busy.error_status, Some(529));
    assert!(retry::is(busy.error_id.unwrap(), Flag::TRANSIENT));
    let bad = by_id("bad");
    assert_eq!(bad.error_status, Some(400));
    assert!(!retry::is(bad.error_id.unwrap(), Flag::TRANSIENT));
    assert!(
        bad.error_message
            .as_deref()
            .unwrap()
            .contains("max_tokens: too large")
    );
    for unrun in ["late", "stopped"] {
        let turn = by_id(unrun);
        assert_eq!(turn.stop_reason, StopReason::Error);
        assert!(retry::is(turn.error_id.unwrap(), Flag::TRANSIENT));
    }

    let sent = server.requests();
    assert_eq!(
        (sent[0].method.as_str(), sent[0].path.as_str()),
        ("GET", "/v1/messages/batches/msgbatch_01")
    );
    // The documented endpoint, never the URL the batch points at.
    assert_eq!(sent[1].path, "/v1/messages/batches/msgbatch_01/results");
    let key = anthropic_key();
    assert!(
        sent.iter()
            .all(|request| request.header("x-api-key") == Some(key.as_str()))
    );
}

#[tokio::test]
async fn anthropic_cancel_stops_the_batch() {
    let server = SequenceServer::start(vec![(
        200,
        json!({
            "id": "msgbatch_01", "type": "message_batch", "processing_status": "canceling",
            "request_counts": {"processing": 3, "succeeded": 0, "errored": 0, "canceled": 0, "expired": 0},
        })
        .to_string(),
    )])
    .await;
    let client = Client::new(
        model("anthropic", "claude-haiku-5-5", &server.base),
        Some(anthropic_key()),
    );
    let status = BatchClient::for_client(&client)
        .unwrap()
        .cancel("msgbatch_01")
        .await
        .unwrap();
    assert_eq!(status.state, BatchState::Canceling);
    let sent = &server.requests()[0];
    assert_eq!(
        (sent.method.as_str(), sent.path.as_str()),
        ("POST", "/v1/messages/batches/msgbatch_01/cancel")
    );
}

#[tokio::test]
async fn openai_submit_uploads_the_requests_then_creates_the_batch() {
    let server = SequenceServer::start(vec![
        (
            200,
            json!({"id": "file-abc", "object": "file", "bytes": 1, "filename": "moru-batch.jsonl", "purpose": "batch"})
                .to_string(),
        ),
        (
            200,
            json!({
                "id": "batch_abc", "object": "batch", "endpoint": "/v1/responses", "status": "validating",
                "input_file_id": "file-abc", "completion_window": "24h", "output_file_id": null, "error_file_id": null,
                "request_counts": {"total": 0, "completed": 0, "failed": 0},
            })
            .to_string(),
        ),
    ])
    .await;
    let client = Client::new(
        model("openai", "gpt-6-luna", &format!("{}/v1", server.base)),
        Some(openai_key()),
    );
    let batch = BatchClient::for_client(&client).expect("an API key on OpenAI's route");
    assert_eq!(batch.route(), Route::OpenAi);
    let first = request("first");
    let second = request("second");
    let items = [
        batch.render(&first).unwrap(),
        batch.render(&second).unwrap(),
    ];
    let status = batch.submit(&items).await.unwrap();
    assert_eq!(status.id, "batch_abc");
    assert_eq!(status.state, BatchState::Running);

    let sent = server.requests();
    assert_eq!(
        (sent[0].method.as_str(), sent[0].path.as_str()),
        ("POST", "/v1/files")
    );
    let bearer = format!("Bearer {}", openai_key());
    assert_eq!(sent[0].header("authorization"), Some(bearer.as_str()));
    let content_type = sent[0].header("content-type").unwrap();
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .expect("a multipart upload");
    let form = String::from_utf8(sent[0].raw.clone()).unwrap();
    let parts: Vec<&str> = form.split(&format!("--{boundary}")).collect();
    assert!(parts[1].contains("name=\"purpose\"\r\n\r\nbatch\r\n"));
    assert!(parts[2].contains("filename=\"moru-batch.jsonl\""));
    let file = parts[2].split_once("\r\n\r\n").unwrap().1;
    let lines: Vec<Value> = file
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    for (line, (item, request)) in lines.iter().zip(items.iter().zip([&first, &second])) {
        let wire = client.wire_request(request).unwrap();
        assert_eq!(
            line,
            &json!({
                "custom_id": item.custom_id,
                "method": "POST",
                "url": "/v1/responses",
                "body": without_streaming(wire.body),
            })
        );
    }
    assert!(lines[0]["body"].get("stream").is_none());

    assert_eq!(
        (sent[1].method.as_str(), sent[1].path.as_str()),
        ("POST", "/v1/batches")
    );
    assert_eq!(sent[1].header("authorization"), Some(bearer.as_str()));
    assert_eq!(
        sent[1].body,
        json!({"input_file_id": "file-abc", "endpoint": "/v1/responses", "completion_window": "24h"})
    );
}

#[tokio::test]
async fn openai_results_read_the_output_and_error_files() {
    let response = json!({
        "id": "resp_1", "object": "response", "status": "completed", "model": "gpt-6-luna",
        "output": [
            {"id": "rs_1", "type": "reasoning", "summary": [{"type": "summary_text", "text": "Keep names."}]},
            {"id": "msg_1", "type": "message", "role": "assistant", "status": "completed",
             "content": [{"type": "output_text", "text": "{\"translations\": {\"a\": \"금\"}}", "annotations": []}]},
        ],
        "usage": {"input_tokens": 1000, "input_tokens_details": {"cached_tokens": 0},
                  "output_tokens": 50, "output_tokens_details": {"reasoning_tokens": 10}, "total_tokens": 1050},
    });
    let output = jsonl(&[json!({
        "id": "batch_req_1", "custom_id": "ok",
        "response": {"status_code": 200, "request_id": "req_1", "body": response}, "error": null,
    })]);
    let errors = jsonl(&[
        json!({
            "id": "batch_req_2", "custom_id": "bad",
            "response": {"status_code": 400, "request_id": "req_2",
                         "body": {"error": {"message": "Unsupported parameter: 'temperature'.", "type": "invalid_request_error", "param": "temperature", "code": null}}},
            "error": null,
        }),
        json!({
            "id": "batch_req_3", "custom_id": "late", "response": null,
            "error": {"code": "batch_expired", "message": "This request could not be executed before the completion window expired."},
        }),
    ]);
    let server = SequenceServer::start(vec![
        (
            200,
            json!({
                "id": "batch_abc", "object": "batch", "status": "expired",
                "output_file_id": "file-out", "error_file_id": "file-err",
                "request_counts": {"total": 3, "completed": 1, "failed": 2},
            })
            .to_string(),
        ),
        (200, output),
        (200, errors),
    ])
    .await;
    let model = model("openai", "gpt-6-luna", &format!("{}/v1", server.base));
    let client = Client::new(model.clone(), Some(openai_key()));
    let batch = BatchClient::for_client(&client).unwrap();
    let status = batch.status("batch_abc").await.unwrap();
    assert_eq!(status.state, BatchState::Ended);
    assert_eq!((status.done, status.total), (3, 3));
    assert_eq!(status.failure, None);
    let results = batch.results(&status).await.unwrap();
    assert_eq!(results.len(), 3);

    let ok = &results[0].message;
    assert_eq!(results[0].custom_id, "ok");
    assert_eq!(ok.stop_reason, StopReason::Stop);
    assert_eq!(ok.text(), "{\"translations\": {\"a\": \"금\"}}");
    assert_eq!((ok.usage.input, ok.usage.output), (1000, 50));
    assert_eq!(ok.usage.reasoning_tokens, Some(10));
    assert!(close(ok.usage.cost.total, priced(&model, 1000, 50)));

    let bad = &results[1].message;
    assert_eq!(results[1].custom_id, "bad");
    assert_eq!(bad.error_status, Some(400));
    assert!(
        bad.error_message
            .as_deref()
            .unwrap()
            .contains("Unsupported parameter")
    );
    let late = &results[2].message;
    assert_eq!(late.stop_reason, StopReason::Error);
    assert!(retry::is(late.error_id.unwrap(), Flag::TRANSIENT));

    let sent = server.requests();
    assert_eq!(sent[0].path, "/v1/batches/batch_abc");
    assert_eq!(sent[1].path, "/v1/files/file-out/content");
    assert_eq!(sent[2].path, "/v1/files/file-err/content");
}

#[tokio::test]
async fn openai_says_why_a_whole_batch_failed() {
    let server = SequenceServer::start(vec![(
        200,
        json!({
            "id": "batch_abc", "object": "batch", "status": "failed",
            "errors": {"object": "list", "data": [{"code": "invalid_json_line", "message": "Line 1 is not valid JSON.", "line": 1}]},
            "request_counts": {"total": 0, "completed": 0, "failed": 0},
        })
        .to_string(),
    )])
    .await;
    let client = Client::new(
        model("openai", "gpt-6-luna", &format!("{}/v1", server.base)),
        Some(openai_key()),
    );
    let status = BatchClient::for_client(&client)
        .unwrap()
        .status("batch_abc")
        .await
        .unwrap();
    assert_eq!(status.state, BatchState::Ended);
    assert_eq!(
        status.failure.as_deref(),
        Some("invalid_json_line: Line 1 is not valid JSON.")
    );
}

#[tokio::test]
async fn a_refused_call_says_whether_to_try_again() {
    let server = SequenceServer::start(vec![
        (
            429,
            json!({"type": "error", "error": {"type": "rate_limit_error", "message": "Too many batches"}})
                .to_string(),
        ),
        (
            401,
            json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}})
                .to_string(),
        ),
    ])
    .await;
    let client = Client::new(
        model("anthropic", "claude-haiku-5-5", &server.base),
        Some(anthropic_key()),
    );
    let batch = BatchClient::for_client(&client).unwrap();
    let throttled = batch.status("msgbatch_01").await.unwrap_err();
    assert_eq!(throttled.status, Some(429));
    assert!(throttled.transient);
    let refused = batch.status("msgbatch_01").await.unwrap_err();
    assert_eq!(refused.status, Some(401));
    assert!(!refused.transient);
    // An id that would address another endpoint never goes out.
    assert!(batch.status("../files").await.is_err());
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn only_an_api_key_on_a_provider_route_has_a_batch_endpoint() {
    let anthropic = model("anthropic", "claude-haiku-5-5", "https://api.anthropic.com");
    assert!(
        BatchClient::for_client(&Client::new(anthropic.clone(), Some(anthropic_key()))).is_some()
    );
    // A Claude subscription token, or no key at all.
    let subscription = ["sk", "ant", "oat01", "subscription"].join("-");
    assert!(BatchClient::for_client(&Client::new(anthropic.clone(), Some(subscription))).is_none());
    assert!(BatchClient::for_client(&Client::new(anthropic, None)).is_none());
    // An aggregator, and a subscription's own route.
    for provider in ["openrouter", "openai-codex"] {
        let routed = catalog()
            .models(provider)
            .and_then(|models| models.first())
            .unwrap_or_else(|| panic!("{provider} models"))
            .clone();
        assert_eq!(Route::of(&routed), None);
        assert!(BatchClient::for_client(&Client::new(routed, Some("routed-key".into()))).is_none());
    }
}

#[test]
fn batches_cost_half_unless_the_catalog_lists_a_batch_row() {
    let model = model("openai", "gpt-6-luna", "https://api.openai.com/v1");
    let cost = batch_cost(&model);
    assert!(close(cost.rates.input, model.cost.rates.input / 2.0));
    assert!(close(cost.rates.output, model.cost.rates.output / 2.0));
    assert!(close(
        cost.rates.cache_read,
        model.cost.rates.cache_read / 2.0
    ));
    assert!(close(
        cost.rates.cache_write,
        model.cost.rates.cache_write / 2.0
    ));
    // An aggregator lists its batch variants as rows of their own.
    let listed = catalog()
        .model("openrouter", "openai/gpt-6-luna:batch")
        .expect("OpenRouter's batch row")
        .cost
        .clone();
    let row = catalog().model("openrouter", "openai/gpt-6-luna").unwrap();
    assert_eq!(batch_cost(row), listed);
}
