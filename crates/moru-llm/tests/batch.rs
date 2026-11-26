//! Batch endpoints against a local server playing Anthropic's and OpenAI's
//! documented responses: what goes out is the streaming call's body, what
//! comes back is the turn that call would have produced, at batch prices.

mod support;

use std::time::{Duration, Instant};

use moru_llm::batch::{
    BatchClient, BatchLimits, BatchRequest, BatchState, CUSTOM_ID_MAX, DIGEST_CHARS, Deadlines,
    Lookup, Newest, Route, batch_cost, custom_id, split_custom_id,
};

/// A submission's id, as the driver names them.
const TAG: &str = "0123456789abcdef0123456789abcdef";
use moru_llm::cost::calculate_usage_cost;
use moru_llm::retry::{self, Flag};
use moru_llm::{Client, Effort, Message, Model, Request, StopReason, Usage, UserContent, catalog};
use serde_json::{Value, json};

use support::{Reply, SequenceServer};

/// 2026-11-26T10:00:00Z.
const TEN_AM_MS: u64 = 1_795_687_200_000;
const MINUTE_MS: u64 = 60_000;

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

fn anthropic_batch(base: &str) -> BatchClient {
    let client = Client::new(
        model("anthropic", "claude-haiku-5-5", base),
        Some(anthropic_key()),
    );
    BatchClient::for_client(&client).expect("an API key on Anthropic's route")
}

fn openai_batch(base: &str) -> BatchClient {
    let client = Client::new(
        model("openai", "gpt-6-luna", &format!("{base}/v1")),
        Some(openai_key()),
    );
    BatchClient::for_client(&client).expect("an API key on OpenAI's route")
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

/// A page of a newest-first listing.
fn page(data: Vec<Value>, more: bool) -> String {
    json!({
        "data": data,
        "has_more": more,
        "first_id": data[0]["id"],
        "last_id": data[data.len() - 1]["id"],
    })
    .to_string()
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
    // The workbench's client: it refuses an effort the model cannot take.
    let client = Client::new(
        model("anthropic", "claude-haiku-5-5", &server.base),
        Some(anthropic_key()),
    )
    .with_default_effort(None);
    let batch = BatchClient::for_client(&client).expect("an API key on Anthropic's route");
    assert_eq!(batch.route(), Route::Anthropic);
    let request = request("[[ ## entries ## ]]\n{\"a\": \"Diamond\"}");
    let wire = client.wire_request(&request).unwrap();
    let item = batch.render(&request).unwrap();
    assert_eq!(item.body(), without_streaming(wire.body.clone()));
    assert_eq!(item.custom_id.len(), DIGEST_CHARS);
    assert!(item.custom_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(batch.render(&request).unwrap().custom_id, item.custom_id);
    assert_ne!(
        batch.render(&self::request("other")).unwrap().custom_id,
        item.custom_id
    );
    let unbuilt = Request {
        reasoning: Some(Effort::Minimal),
        ..request.clone()
    };
    assert!(batch.render(&unbuilt).is_err());

    // With nothing to send, nothing goes out.
    assert!(batch.submit(&[], TAG).await.is_err());
    assert!(
        batch
            .submit(std::slice::from_ref(&unbuilt), TAG)
            .await
            .is_err()
    );
    // The same request twice goes out once; one that cannot be built is left out.
    let status = batch
        .submit(&[request.clone(), unbuilt, request.clone()], TAG)
        .await
        .unwrap();
    assert_eq!(status.id, "msgbatch_01");
    assert_eq!(status.state, BatchState::Running);
    assert_eq!((status.done, status.total), (0, 1));
    assert_eq!(status.created_ms, Some(1_795_651_200_000));
    // Anthropic keeps no tag.
    assert_eq!(status.tag, None);

    let sent = server.requests();
    assert_eq!(sent.len(), 1);
    let sent = &sent[0];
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
        json!({"requests": [{"custom_id": format!("{TAG}-{}", item.custom_id), "params": item.body()}]})
    );
    // The submission's id names each request, within what the providers take.
    let sent_id = sent.body["requests"][0]["custom_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(sent_id.len() <= CUSTOM_ID_MAX);
    assert!(
        sent_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    );
    assert_eq!(
        split_custom_id(&sent_id),
        (Some(TAG), item.custom_id.as_str())
    );
    // An id from a build before that is a bare digest a character longer.
    let old = format!("{}0", item.custom_id);
    assert_eq!(split_custom_id(&old), (None, item.custom_id.as_str()));
    // A tag that cannot name a request sends nothing.
    assert_eq!(custom_id("job-1/1", &item.custom_id), None);
    assert!(
        batch
            .submit(std::slice::from_ref(&request), "job-1/1")
            .await
            .is_err()
    );
    assert_eq!(server.requests().len(), 1);
    // The item's share of the upload, the separator after it included.
    assert_eq!(sent.raw.len(), "{\"requests\":[]}".len() + item.bytes() - 1);
    assert_eq!(
        item.input_tokens(),
        (item.body().to_string().len() as u64).div_ceil(2)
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
    // As the provider wrote them, with a line that cannot be read.
    let raw = format!(
        "{}not a result\n{}",
        jsonl(&[
            json!({"custom_id": "ok", "result": {"type": "succeeded", "message": message}}),
            json!({"custom_id": "busy", "result": {"type": "errored", "error": {"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}}}),
            json!({"custom_id": "bad", "result": {"type": "errored", "error": {"type": "error", "error": {"type": "invalid_request_error", "message": "max_tokens: too large"}}}}),
        ]),
        jsonl(&[
            json!({"custom_id": "late", "result": {"type": "expired"}}),
            json!({"custom_id": "stopped", "result": {"type": "canceled"}}),
        ]),
    );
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
        (200, raw.clone()),
    ])
    .await;
    let model = model("anthropic", "claude-haiku-5-5", &server.base);
    let client = Client::new(model.clone(), Some(anthropic_key()));
    let batch = BatchClient::for_client(&client).unwrap();

    let status = batch.status("msgbatch_01").await.unwrap();
    assert_eq!(status.state, BatchState::Ended);
    assert_eq!((status.done, status.total), (5, 5));
    assert_eq!(batch.results(&status).await.unwrap(), raw);
    let results = batch.decode(&raw);
    assert_eq!(results.len(), 5);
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
    let status = anthropic_batch(&server.base)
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

/// An Anthropic message batch as a listing shows it.
fn message_batch(id: &str, created_at: &str, requests: u64) -> Value {
    json!({
        "id": id, "type": "message_batch", "processing_status": "in_progress",
        "request_counts": {"processing": requests, "succeeded": 0, "errored": 0, "canceled": 0, "expired": 0},
        "ended_at": null, "created_at": created_at, "expires_at": "2026-11-27T10:00:00Z",
        "cancel_initiated_at": null, "results_url": null,
    })
}

/// A lost submit of `requests` requests, listed just after
/// `msgbatch_anchor` at ten.
fn after_anchor<'a>(requests: u64, known: &'a [String]) -> Lookup<'a> {
    Lookup {
        tag: "job-1/3",
        requests,
        after: Some("msgbatch_anchor"),
        created_by_ms: Some(TEN_AM_MS + 15 * MINUTE_MS),
        known,
    }
}

#[tokio::test]
async fn anthropic_find_tells_a_lost_batch_by_its_size_among_those_made_after_the_submit() {
    let newest = page(
        vec![
            // Made later than an upload takes, by the provider's clock.
            message_batch("msgbatch_later", "2026-11-26T10:30:00Z", 3),
            // Another size.
            message_batch("msgbatch_other", "2026-11-26T10:00:30Z", 4),
            // Accounted for already.
            message_batch("msgbatch_known", "2026-11-26T10:00:20Z", 3),
            // No readable time: told by its place alone.
            message_batch("msgbatch_undated", "yesterday", 3),
        ],
        true,
    );
    let older = page(
        vec![
            // The oldest of that size made since; its time has an offset.
            message_batch("msgbatch_ours", "2026-11-26T19:00:05.100435+09:00", 3),
            // The newest batch when the submit went out: the rest are older,
            // and the listing stops here.
            message_batch("msgbatch_anchor", "2026-11-26T09:00:00Z", 3),
            message_batch("msgbatch_old", "2026-11-26T08:00:00Z", 3),
        ],
        true,
    );
    let server = SequenceServer::start(
        [(200, newest), (200, older)]
            .iter()
            .cycle()
            .take(6)
            .cloned()
            .collect(),
    )
    .await;
    let client = anthropic_batch(&server.base);
    let mut known = vec!["msgbatch_known".to_owned()];
    let found = client
        .find(&after_anchor(3, &known))
        .await
        .unwrap()
        .expect("a batch of that size made since");
    assert_eq!(found.id, "msgbatch_ours");
    assert_eq!(found.created_ms, Some(TEN_AM_MS + 5_100));
    let sent = server.requests();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        (sent[0].method.as_str(), sent[0].path.as_str()),
        ("GET", "/v1/messages/batches?limit=100")
    );
    assert_eq!(
        sent[1].path,
        "/v1/messages/batches?limit=100&after_id=msgbatch_undated"
    );
    let key = anthropic_key();
    assert!(
        sent.iter()
            .all(|request| request.header("x-api-key") == Some(key.as_str()))
    );

    // With that one accounted for, the one with no readable time is next.
    known.push("msgbatch_ours".to_owned());
    let found = client
        .find(&after_anchor(3, &known))
        .await
        .unwrap()
        .expect("another batch of that size made since");
    assert_eq!(found.id, "msgbatch_undated");

    // No batch of another size.
    let found = client.find(&after_anchor(5, &known)).await.unwrap();
    assert_eq!(found, None);
    assert_eq!(server.requests().len(), 6);
}

#[tokio::test]
async fn a_listing_that_cannot_tell_is_unknown_rather_than_not_found() {
    let last = page(
        vec![message_batch("msgbatch_a", "2026-11-26T10:00:05Z", 3)],
        false,
    );
    let endless = page(
        vec![message_batch("msgbatch_b", "2026-11-26T10:00:05Z", 2)],
        true,
    );
    let mut replies = vec![(200, last.clone())];
    replies.extend(std::iter::repeat_n((200, endless), 10));
    replies.push((200, last));
    let server = SequenceServer::start(replies).await;
    let client = anthropic_batch(&server.base);

    // The batch that was newest is no longer listed: older batches cannot
    // be told from newer ones.
    let gone = client.find(&after_anchor(3, &[])).await.unwrap_err();
    assert!(!gone.transient && !gone.uncertain, "{gone:?}");
    assert!(gone.message.contains("no longer lists"), "{}", gone.message);
    // More batches since than a lookup reads.
    let endless = client.find(&after_anchor(3, &[])).await.unwrap_err();
    assert!(!endless.transient, "{endless:?}");
    assert!(
        endless.message.contains("more than 1000"),
        "{}",
        endless.message
    );
    assert_eq!(server.requests().len(), 11);

    // Before a provider's first batch, everything it lists is newer.
    let found = client
        .find(&Lookup {
            after: None,
            created_by_ms: None,
            ..after_anchor(3, &[])
        })
        .await
        .unwrap();
    assert_eq!(found.map(|batch| batch.id).as_deref(), Some("msgbatch_a"));
}

#[tokio::test]
async fn newest_reads_the_top_of_the_listing_and_the_providers_clock() {
    let server = SequenceServer::script(vec![
        Reply::Dated(
            200,
            "Thu, 26 Nov 2026 10:00:00 GMT",
            page(
                vec![message_batch("msgbatch_top", "2026-11-26T09:59:00Z", 3)],
                true,
            ),
        ),
        Reply::Answer(
            200,
            json!({"data": [], "has_more": false, "first_id": null, "last_id": null}).to_string(),
        ),
    ])
    .await;
    let client = anthropic_batch(&server.base);
    assert_eq!(
        client.newest().await.unwrap(),
        Newest {
            id: Some("msgbatch_top".into()),
            at_ms: Some(TEN_AM_MS),
        }
    );
    assert_eq!(server.requests()[0].path, "/v1/messages/batches?limit=1");
    // None listed, and no clock given.
    assert_eq!(client.newest().await.unwrap(), Newest::default());
}

#[tokio::test]
async fn batch_calls_go_over_the_transport_they_are_given() {
    let late = || {
        Reply::Late(
            Duration::from_millis(400),
            200,
            json!({"data": [], "has_more": false, "first_id": null, "last_id": null}).to_string(),
        )
    };
    let server = SequenceServer::script(vec![late(), late()]).await;
    // The model's transport gives up on an answer that starts late, as the
    // app's read timeout does with a long upload.
    let impatient = reqwest::Client::builder()
        .read_timeout(Duration::from_millis(100))
        .build()
        .unwrap();
    let client = Client::with_http_client(
        model("anthropic", "claude-haiku-5-5", &server.base),
        Some(anthropic_key()),
        impatient,
    );
    let batch = BatchClient::for_client(&client).unwrap();
    let error = batch.newest().await.unwrap_err();
    assert!(error.transient, "{error:?}");
    // Without one, a call waits as long as its own deadline allows.
    let batch = batch.with_http(reqwest::Client::new());
    assert_eq!(batch.newest().await.unwrap(), Newest::default());
}

#[tokio::test]
async fn openai_submit_uploads_the_requests_then_creates_the_tagged_batch() {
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
                "created_at": TEN_AM_MS / 1000, "metadata": {"moru_submission": "job-1/3"},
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
    let status = batch
        .submit(&[first.clone(), second.clone()], TAG)
        .await
        .unwrap();
    assert_eq!(status.id, "batch_abc");
    assert_eq!(status.state, BatchState::Running);
    assert_eq!(status.tag.as_deref(), Some("job-1/3"));
    assert_eq!(status.created_ms, Some(TEN_AM_MS));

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
    let file = file
        .strip_suffix("\r\n")
        .expect("the file ends before the closing boundary");
    // Each item's share of the file, its line break included.
    assert_eq!(
        file.len(),
        items.iter().map(BatchRequest::bytes).sum::<usize>()
    );
    let lines: Vec<Value> = file
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    for (line, (item, request)) in lines.iter().zip(items.iter().zip([&first, &second])) {
        let wire = client.wire_request(request).unwrap();
        assert_eq!(
            line,
            &json!({
                "custom_id": format!("{TAG}-{}", item.custom_id),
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
        json!({
            "input_file_id": "file-abc", "endpoint": "/v1/responses", "completion_window": "24h",
            "metadata": {"moru_submission": TAG},
        })
    );
}

#[tokio::test]
async fn openai_find_matches_the_submit_tag_across_pages() {
    let at = TEN_AM_MS / 1000;
    let batch = |id: &str, created_at: u64, tag: Option<&str>| {
        json!({
            "id": id, "object": "batch", "endpoint": "/v1/responses", "status": "in_progress",
            "input_file_id": "file-abc", "completion_window": "24h", "created_at": created_at,
            "metadata": tag.map(|tag| json!({"moru_submission": tag})),
            "request_counts": {"total": 2, "completed": 0, "failed": 0},
        })
    };
    let server = SequenceServer::start(vec![
        (
            200,
            page(
                vec![
                    batch("batch_new", at + 60, Some("job-2/1")),
                    batch("batch_untagged", at + 30, None),
                ],
                true,
            ),
        ),
        (
            200,
            page(
                vec![
                    batch("batch_abc", at, Some("job-1/3")),
                    // A batch from the same submit, accounted for already.
                    batch("batch_seen", at - 5, Some("job-1/3")),
                ],
                false,
            ),
        ),
    ])
    .await;
    let known = ["batch_seen".to_owned()];
    let found = openai_batch(&server.base)
        .find(&Lookup {
            tag: "job-1/3",
            requests: 2,
            after: Some("batch_older"),
            created_by_ms: None,
            known: &known,
        })
        .await
        .unwrap()
        .expect("the batch the submit tagged");
    assert_eq!(found.id, "batch_abc");
    assert_eq!(found.tag.as_deref(), Some("job-1/3"));
    assert_eq!(found.created_ms, Some(TEN_AM_MS));

    let sent = server.requests();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        (sent[0].method.as_str(), sent[0].path.as_str()),
        ("GET", "/v1/batches?limit=100")
    );
    assert_eq!(sent[1].path, "/v1/batches?limit=100&after=batch_untagged");
    let bearer = format!("Bearer {}", openai_key());
    assert!(
        sent.iter()
            .all(|request| request.header("authorization") == Some(bearer.as_str()))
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
    // The output file's last line ends without a line break.
    let output = json!({
        "id": "batch_req_1", "custom_id": "ok",
        "response": {"status_code": 200, "request_id": "req_1", "body": response}, "error": null,
    })
    .to_string();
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
        (200, output.clone()),
        (200, errors.clone()),
    ])
    .await;
    let model = model("openai", "gpt-6-luna", &format!("{}/v1", server.base));
    let client = Client::new(model.clone(), Some(openai_key()));
    let batch = BatchClient::for_client(&client).unwrap();
    let status = batch.status("batch_abc").await.unwrap();
    assert_eq!(status.state, BatchState::Ended);
    assert_eq!((status.done, status.total), (3, 3));
    assert_eq!(status.failure, None);
    let raw = batch.results(&status).await.unwrap();
    // Every line stays whole.
    assert_eq!(raw, format!("{output}\n{errors}"));
    let results = batch.decode(&raw);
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
    let status = openai_batch(&server.base)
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
    let batch = anthropic_batch(&server.base);
    let throttled = batch.status("msgbatch_01").await.unwrap_err();
    assert_eq!(throttled.status, Some(429));
    assert!(throttled.transient);
    assert!(!throttled.uncertain);
    let refused = batch.status("msgbatch_01").await.unwrap_err();
    assert_eq!(refused.status, Some(401));
    assert!(!refused.transient);
    // An id that would address another endpoint never goes out.
    assert!(batch.status("../files").await.is_err());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn only_a_create_whose_outcome_is_unknown_is_uncertain() {
    let broken = json!({"type": "error", "error": {"type": "api_error", "message": "Internal server error"}})
        .to_string();
    let invalid = json!({"type": "error", "error": {"type": "invalid_request_error", "message": "requests: too many items"}})
        .to_string();
    let overloaded =
        json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}})
            .to_string();
    let server = SequenceServer::script(vec![
        Reply::Answer(500, broken.clone()),
        Reply::Answer(400, invalid),
        Reply::Answer(529, overloaded),
        Reply::Answer(503, "upstream connect error".into()),
        Reply::Answer(200, json!({"type": "message_batch"}).to_string()),
        Reply::Truncated(200, "{\"id\": \"msgbatch_01\"".into()),
        Reply::Answer(500, broken),
    ])
    .await;
    let batch = anthropic_batch(&server.base);
    let requests = [request("first")];

    // A server error can come after the batch was made.
    let failed = batch.submit(&requests, TAG).await.unwrap_err();
    assert_eq!(failed.status, Some(500));
    assert!(failed.transient && failed.uncertain, "{failed:?}");
    // A refusal made nothing.
    let refused = batch.submit(&requests, TAG).await.unwrap_err();
    assert_eq!(refused.status, Some(400));
    assert!(!refused.transient && !refused.uncertain, "{refused:?}");
    // Overloaded: turned away before anything was made, and worth a retry.
    let overloaded = batch.submit(&requests, TAG).await.unwrap_err();
    assert_eq!(overloaded.status, Some(529));
    assert!(
        overloaded.transient && !overloaded.uncertain,
        "{overloaded:?}"
    );
    // Unavailable may come from a proxy that passed the request on.
    let unavailable = batch.submit(&requests, TAG).await.unwrap_err();
    assert_eq!(unavailable.status, Some(503));
    assert!(
        unavailable.transient && unavailable.uncertain,
        "{unavailable:?}"
    );
    // An answer that is not a batch, or one cut short, may come from a
    // batch that exists.
    let unreadable = batch.submit(&requests, TAG).await.unwrap_err();
    assert!(
        unreadable.uncertain && !unreadable.transient,
        "{unreadable:?}"
    );
    let cut = batch.submit(&requests, TAG).await.unwrap_err();
    assert!(cut.uncertain && cut.transient, "{cut:?}");
    // Only the call that creates a batch is ever uncertain.
    let status = batch.status("msgbatch_01").await.unwrap_err();
    assert_eq!(status.status, Some(500));
    assert!(status.transient && !status.uncertain, "{status:?}");
}

#[tokio::test]
async fn an_openai_upload_that_fails_created_nothing() {
    let broken = json!({"error": {"message": "The server had an error.", "type": "server_error", "param": null, "code": null}})
        .to_string();
    let server = SequenceServer::start(vec![
        (500, broken.clone()),
        (
            200,
            json!({"id": "file-abc", "object": "file", "purpose": "batch"}).to_string(),
        ),
        (500, broken),
    ])
    .await;
    let batch = openai_batch(&server.base);
    let requests = [request("first")];
    // The input file is not a batch.
    let upload = batch.submit(&requests, TAG).await.unwrap_err();
    assert_eq!(upload.status, Some(500));
    assert!(upload.transient && !upload.uncertain, "{upload:?}");
    // The batch over it may have been made.
    let create = batch.submit(&requests, TAG).await.unwrap_err();
    assert_eq!(create.status, Some(500));
    assert!(create.transient && create.uncertain, "{create:?}");
    let sent = server.requests();
    assert_eq!(sent[0].path, "/v1/files");
    assert_eq!(sent[2].path, "/v1/batches");
}

#[tokio::test]
async fn a_connection_that_never_opened_sent_nothing() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let error = anthropic_batch(&base)
        .submit(&[request("first")], TAG)
        .await
        .unwrap_err();
    assert!(error.transient && !error.uncertain, "{error:?}");
}

#[tokio::test]
async fn a_provider_that_never_answers_fails_the_call_in_time() {
    let server = SequenceServer::script(vec![Reply::Silent, Reply::Silent]).await;
    let short = Duration::from_millis(200);
    let batch = anthropic_batch(&server.base).with_deadlines(Deadlines {
        call: short,
        download: short,
        upload: short,
        upload_bytes_per_s: 1 << 30,
    });
    let started = Instant::now();
    let error = batch.status("msgbatch_01").await.unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
    assert!(error.transient && !error.uncertain, "{error:?}");
    assert!(
        error.message.contains("did not answer in time"),
        "{}",
        error.message
    );
    // A create that got no answer may still have made its batch.
    let started = Instant::now();
    let error = batch.submit(&[request("first")], TAG).await.unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
    assert!(error.transient && error.uncertain, "{error:?}");
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn batches_stay_under_what_the_providers_take() {
    assert_eq!(
        anthropic_batch("https://api.anthropic.com").limits(),
        BatchLimits {
            requests: 10_000,
            bytes: 32 << 20,
            input_tokens: None,
        }
    );
    assert_eq!(
        openai_batch("https://api.openai.com").limits(),
        BatchLimits {
            requests: 10_000,
            bytes: 32 << 20,
            input_tokens: Some(2_500_000),
        }
    );
    assert_eq!(
        Deadlines::default(),
        Deadlines {
            call: Duration::from_secs(30),
            download: Duration::from_secs(120),
            upload: Duration::from_secs(60),
            upload_bytes_per_s: 128 << 10,
        }
    );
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
