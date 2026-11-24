//! Provider resolution and the request details omp has no fixture for:
//! keyless local servers and Ollama's `num_ctx` / `keep_alive`.

mod support;

use futures_util::StreamExt;
use moru_llm::{Message, Protocol, RegistryError, Request, UserContent, client};
use serde_json::json;
use support::MockServer;

fn no_env(_: &str) -> Option<String> {
    None
}

fn request() -> Request {
    Request {
        messages: vec![Message::User(UserContent::from("Translate: Diamond Sword"))],
        num_ctx: Some(16_384),
        keep_alive: Some("30m".into()),
        max_tokens: Some(512),
        session_id: Some("s".into()),
        ..Request::default()
    }
}

#[tokio::test]
async fn local_ollama_runs_keyless_with_num_ctx_and_keep_alive() {
    let body = concat!(
        r#"{"message":{"content":"다이아몬드 검"},"done":false}"#,
        "\n",
        r#"{"message":{"content":""},"done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":4}"#,
        "\n"
    );
    let server = MockServer::start(
        200,
        vec![("content-type".into(), "application/x-ndjson".into())],
        body.into(),
    )
    .await;
    let client = client("ollama", "qwen3:8b")
        .base_url(&server.base)
        .env(no_env)
        .build()
        .expect("ollama needs no key");
    assert_eq!(client.model().protocol, Protocol::OllamaChat);
    let message = client.complete(&request()).await;
    assert_eq!(message.text(), "다이아몬드 검");
    assert_eq!((message.usage.input, message.usage.output), (10, 4));
    let sent = server.captured();
    assert_eq!(sent.path, "/api/chat");
    assert_eq!(sent.header("authorization"), None);
    assert_eq!(
        sent.body["options"],
        json!({"num_predict": 512, "num_ctx": 16_384})
    );
    assert_eq!(sent.body["keep_alive"], "30m");
    assert_eq!(sent.body["model"], "qwen3:8b");
}

#[tokio::test]
async fn openai_compatible_local_servers_and_custom_urls_need_no_key() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    for provider in ["lm-studio", "custom"] {
        let server = MockServer::start(
            200,
            vec![("content-type".into(), "text/event-stream".into())],
            body.into(),
        )
        .await;
        let client = client(provider, "local-model")
            .base_url(format!("{}/v1", server.base))
            .env(no_env)
            .build()
            .expect("keyless");
        let events: Vec<_> = client.stream(&request()).collect().await;
        assert_eq!(
            events.last().and_then(|e| e.message()).map(|m| m.text()),
            Some("ok".into())
        );
        let sent = server.captured();
        assert_eq!(sent.path, "/v1/chat/completions", "{provider}");
        assert_eq!(sent.header("authorization"), None, "{provider}");
    }
}

#[test]
fn keys_come_from_the_provider_env_vars_or_the_caller() {
    let missing = client("deepseek", "deepseek-v4-pro")
        .env(no_env)
        .build()
        .err();
    assert_eq!(
        missing,
        Some(RegistryError::MissingApiKey {
            provider: "deepseek".into(),
            env_vars: vec!["DEEPSEEK_API_KEY".into()],
        })
    );
    let from_env = client("moonshot", "kimi-k2.7-code")
        .env(|name| (name == "KIMI_API_KEY").then(|| "k".to_owned()))
        .build();
    assert!(from_env.is_ok());
    let given = client("deepseek", "deepseek-v4-pro")
        .api_key("sk-test")
        .env(no_env)
        .build();
    assert!(given.is_ok());
    assert_eq!(
        client("nope", "x").env(no_env).build().err(),
        Some(RegistryError::UnknownProvider("nope".into()))
    );
    // A model the catalog lacks rides the provider's usual route.
    let fresh = client("deepseek", "deepseek-v9")
        .api_key("k")
        .env(no_env)
        .resolve_model()
        .unwrap();
    assert_eq!(fresh.protocol, Protocol::OpenAiCompletions);
    assert!(fresh.base_url.contains("deepseek"));
    let ollama = client("ollama", "x")
        .env(|name| (name == "OLLAMA_HOST").then(|| "gpu-box".to_owned()))
        .resolve_model()
        .unwrap();
    assert_eq!(ollama.base_url, "http://gpu-box:11434");
}
