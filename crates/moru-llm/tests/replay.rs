//! Protocol replay: each fixture holds a response stream and what omp's own
//! stream code produced for it (`fixtures/record.ts`). The client talks to a
//! local server that plays the stream back; the events and the request the
//! client sent must match omp's.

mod support;

use std::path::PathBuf;

use futures_util::StreamExt;
use serde_json::Value;

use support::{MockServer, diff, event_json, request_from_fixture, url_path};

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).expect("fixture is JSON")
}

/// Where moru's error text says more than omp's: a ChatGPT usage limit keeps
/// the wait its body states, which omp drops.
const LONGER_ERRORS: [(&str, &str, &str); 1] = [(
    "openai_codex_http_429",
    "You have hit your ChatGPT usage limit.",
    "You have hit your ChatGPT usage limit. Try again in ~60 min. retry-after-ms=3600000",
)];

/// Request fields omp fills from per-process random state (Codex telemetry).
const VOLATILE_BODY_FIELDS: [&str; 1] = ["client_metadata"];

async fn replay(name: &str) {
    let fixture = fixture(name);
    let scenario = &fixture["scenario"];
    let expect = &fixture["expect"];
    let response = &scenario["response"];
    let headers: Vec<(String, String)> = match response["headers"].as_object() {
        Some(headers) => headers
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str().unwrap_or("").to_owned()))
            .collect(),
        None => vec![("content-type".into(), "text/event-stream".into())],
    };
    let server = MockServer::start(
        response["status"].as_u64().unwrap_or(200) as u16,
        headers,
        response["body"].as_str().unwrap_or("").to_owned(),
    )
    .await;

    let provider = scenario["provider"].as_str().unwrap();
    let model_id = scenario["model"].as_str().unwrap();
    let recorded_url = expect["request"]["url"].as_str().unwrap_or("");
    let mut model = moru_llm::catalog()
        .model(provider, model_id)
        .unwrap_or_else(|| panic!("{provider}/{model_id} is in the vendored catalog"))
        .clone();
    let base_path = url_path(&model.base_url).trim_end_matches('/').to_owned();
    model.base_url = format!("{}{}", server.base, base_path);
    let api_key = scenario["options"]["apiKey"].as_str().map(str::to_owned);
    let client = moru_llm::Client::new(model, api_key);
    let request = request_from_fixture(&scenario["context"], &scenario["options"]);

    let events: Vec<Value> = client
        .stream(&request)
        .map(|event| event_json(&event))
        .collect()
        .await;
    // Error texts may name the server; put the recorded origin back.
    let origin = &recorded_url[..recorded_url.len() - url_path(recorded_url).len()];
    let events: Vec<Value> = serde_json::from_str(
        &serde_json::to_string(&events)
            .unwrap()
            .replace(&server.base, origin),
    )
    .unwrap();
    let mut expected_events = expect["events"]
        .as_array()
        .expect("recorded events")
        .clone();
    for (_, omp, moru) in LONGER_ERRORS
        .iter()
        .filter(|(fixture, ..)| *fixture == name)
    {
        let message = expected_events
            .iter_mut()
            .find_map(|event| event.pointer_mut("/message/errorMessage"))
            .expect("a recorded error");
        assert_eq!(message, omp, "{name}: omp's own text");
        *message = Value::from(*moru);
    }
    if let Some(found) = diff(
        &Value::Array(expected_events),
        &Value::Array(events.clone()),
        "events",
    ) {
        panic!(
            "{name}: events differ from omp: {found}\n\nmoru produced:\n{}",
            serde_json::to_string_pretty(&events).unwrap()
        );
    }

    let captured = server.captured();
    assert_eq!(captured.method, "POST", "{name}: method");
    assert_eq!(captured.path, url_path(recorded_url), "{name}: URL path");
    let mut expected_body = expect["request"]["body"].clone();
    let mut actual_body = captured.body.clone();
    for field in VOLATILE_BODY_FIELDS {
        if let Some(body) = expected_body.as_object_mut() {
            body.remove(field);
        }
        if let Some(body) = actual_body.as_object_mut() {
            body.remove(field);
        }
    }
    if let Some(found) = diff(&expected_body, &actual_body, "body") {
        panic!(
            "{name}: request body differs from omp: {found}\n\nmoru sent:\n{}",
            serde_json::to_string_pretty(&actual_body).unwrap()
        );
    }
    for (header, value) in expect["request"]["headers"]
        .as_object()
        .into_iter()
        .flatten()
    {
        // omp identifies itself to Codex as `omp`; moru as `moru`.
        let expected = if header == "originator" {
            "moru"
        } else {
            value.as_str().unwrap_or("")
        };
        assert_eq!(
            captured.header(header),
            Some(expected),
            "{name}: header {header}"
        );
    }
}

macro_rules! replay_tests {
    ($($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() {
                replay(stringify!($name)).await;
            }
        )*
    };
}

replay_tests!(
    openai_completions_text,
    openai_completions_tools,
    openai_completions_content_filter,
    openai_completions_http_429,
    openrouter_reasoning,
    openai_responses_tools,
    openai_responses_incomplete,
    openai_responses_failed,
    openai_responses_http_401,
    openai_codex_text,
    openai_codex_error,
    openai_codex_http_429,
    anthropic_tools_thinking,
    anthropic_refusal,
    anthropic_error_frame,
    anthropic_http_429,
    google_tools_thinking,
    google_safety,
    google_http_429,
    ollama_thinking_text,
    openai_completions_reasoning_replay,
    openai_completions_kimi_synthetic,
    anthropic_budget_forced_tool,
    anthropic_budget_thinking,
    anthropic_error_after_text,
    google_budget_thinking,
    openai_responses_error_after_text,
    ollama_tools,
    ollama_stream_error,
    ollama_http_500,
    openai_completions_picture,
    openrouter_picture,
    openai_responses_picture,
    openai_codex_picture,
    anthropic_picture,
    google_picture,
    ollama_picture,
);
