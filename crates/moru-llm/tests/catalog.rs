//! The vendored catalog decodes completely and reads the fields the client
//! needs.

use moru_llm::catalog::{InputKind, Protocol, catalog};
use moru_llm::{Client, Effort, Model, Request};

#[test]
fn every_bundled_model_decodes() {
    let catalog = catalog();
    let providers: Vec<&str> = catalog.provider_ids().collect();
    assert_eq!(providers.len(), 84);
    let total: usize = providers
        .iter()
        .map(|provider| catalog.models(provider).expect("listed provider").len())
        .sum();
    // omp's `getBundledModels` over every provider at commit 6b96042.
    assert_eq!(total, 6237);
}

#[test]
fn model_rows_carry_limits_prices_and_reasoning() {
    let opus = catalog()
        .model("anthropic", "claude-opus-5")
        .expect("claude-opus-5");
    assert_eq!(opus.protocol, Protocol::AnthropicMessages);
    assert_eq!(opus.base_url, "https://api.anthropic.com");
    assert_eq!(opus.context_window, Some(1_000_000));
    assert_eq!(opus.max_tokens, Some(128_000));
    assert_eq!(opus.cost.rates.input, 5.0);
    assert_eq!(opus.cost.rates.output, 25.0);
    assert_eq!(opus.cost.rates.cache_read, 0.5);
    assert_eq!(opus.cost.rates.cache_write, 6.25);
    assert!(opus.reasoning);
    assert_eq!(opus.input, vec![InputKind::Text, InputKind::Image]);
    let thinking = opus.thinking.as_ref().expect("thinking ladder");
    assert!(thinking.mode_is("anthropic-adaptive"));
    assert_eq!(
        thinking.efforts,
        vec![
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::XHigh,
            Effort::Max
        ]
    );
    assert!(opus.compat_bool("officialEndpoint"));

    let luna = catalog()
        .model("openai-codex", "gpt-5.6-luna")
        .expect("codex model");
    let long = luna.cost.long_context.expect("long-context tier");
    assert_eq!(long.input_threshold, 272_000.0);
    assert_eq!(long.rates.input, 0.4);

    let flash = catalog()
        .model("deepseek", "deepseek-flash")
        .expect("deepseek-flash");
    let schedule = flash.cost.time_based.as_ref().expect("peak pricing");
    assert_eq!(schedule.off_peak_multiplier, 0.5);
    assert_eq!(schedule.peak_windows.len(), 2);
    assert_eq!(flash.compat_str("maxTokensField"), Some("max_tokens"));
}

#[test]
fn a_codex_models_levels_are_settings_its_request_carries() {
    let luna = catalog()
        .model("openai-codex", "gpt-6-luna")
        .expect("codex model");
    let levels: Vec<Effort> = luna.configurable_efforts().collect();
    assert!(levels.contains(&Effort::Low) && levels.contains(&Effort::High));
    let request = Request::default();
    for level in levels {
        let wire = Client::new(luna.clone(), Some("a.b.c".into()))
            .with_default_effort(Some(level))
            .wire_request(&request)
            .expect("a level the app offers can be sent");
        assert_eq!(wire.body["reasoning"]["effort"], level.as_str());
    }
}

#[test]
fn rules_name_env_vars_and_keyless_providers() {
    let catalog = catalog();
    let deepseek = catalog.rule("deepseek").expect("deepseek rule");
    assert_eq!(deepseek.env_vars, vec!["DEEPSEEK_API_KEY"]);
    assert_eq!(deepseek.default_model.as_deref(), Some("deepseek-v4-pro"));
    let moonshot = catalog.rule("moonshot").expect("moonshot rule");
    assert_eq!(moonshot.env_vars, vec!["MOONSHOT_API_KEY", "KIMI_API_KEY"]);
    for keyless in ["ollama", "lm-studio", "vllm"] {
        assert!(catalog.rule(keyless).expect(keyless).keyless, "{keyless}");
    }
    assert!(!deepseek.keyless);
    assert_eq!(
        catalog
            .rule("llama.cpp")
            .expect("llama.cpp auth rule")
            .env_vars,
        vec!["LLAMA_CPP_API_KEY"]
    );
}

#[test]
fn public_luna_settings_reach_responses_without_changing_automatic() {
    let luna = catalog().model("openai", "gpt-5.6-luna").unwrap();
    assert_eq!(
        luna.configurable_efforts().collect::<Vec<_>>(),
        [
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::XHigh,
            Effort::Max
        ]
    );
    let client = Client::new(luna.clone(), None);
    let automatic = client.wire_request(&Request::default()).unwrap();
    assert!(automatic.body.get("reasoning").is_none());
    for level in luna.configurable_efforts() {
        let chosen = client.clone().with_default_effort(Some(level));
        let wire = chosen.wire_request(&Request::default()).unwrap();
        assert_eq!(wire.body["reasoning"]["effort"], level.as_str());
        assert_eq!(wire.body["model"], automatic.body["model"]);
        assert_eq!(wire.url, automatic.url);
    }
    let chosen = client.with_default_effort(Some(Effort::High));
    let call = Request {
        reasoning: Some(Effort::Low),
        ..Default::default()
    };
    assert_eq!(
        chosen.wire_request(&call).unwrap().body["reasoning"]["effort"],
        "low"
    );
    let invalid = Request {
        reasoning: Some(Effort::Minimal),
        ..Default::default()
    };
    assert!(chosen.wire_request(&invalid).is_err());
}

#[test]
fn no_dial_for_suppressed_or_boolean_only_controls() {
    for (provider, slug) in [
        ("fireworks", "kimi-k2.6"),
        ("minimax", "MiniMax-M3"),
        ("together", "Qwen/Qwen3.5-397B-A17B"),
    ] {
        let model = catalog().model(provider, slug).unwrap();
        assert!(!model.efforts().is_empty());
        assert!(
            model.configurable_efforts().next().is_none(),
            "{provider}/{slug}"
        );
        let client = Client::new(model.clone(), None).with_default_effort(Some(Effort::High));
        assert!(client.wire_request(&Request::default()).is_err());
    }
}

#[test]
fn ollama_keeps_unlisted_wire_and_explicit_veto_wins_over_settings() {
    let mut model = Model::unlisted(
        "ollama",
        "fixture",
        Protocol::OllamaChat,
        "http://127.0.0.1",
    );
    let translation = Request {
        disable_reasoning_by_default: true,
        ..Default::default()
    };
    let old = Client::new(model.clone(), None)
        .wire_request(&translation)
        .unwrap();
    assert!(old.body.get("think").is_none());
    model.reasoning = true;
    model.thinking = Some(moru_llm::catalog::Thinking {
        efforts: vec![Effort::Medium],
        ..Default::default()
    });
    let client = Client::new(model, None);
    assert_eq!(
        client.wire_request(&translation).unwrap().body["think"],
        false
    );
    let client = client.with_default_effort(Some(Effort::Medium));
    assert_eq!(
        client.wire_request(&translation).unwrap().body["think"],
        "medium"
    );
    let veto = Request {
        disable_reasoning: true,
        ..Default::default()
    };
    assert_eq!(client.wire_request(&veto).unwrap().body["think"], false);
}

#[test]
fn public_dials_follow_the_exact_provider_dialect() {
    for (provider, slug, path, value) in [
        (
            "openrouter",
            "openai/gpt-5.6-luna",
            "/reasoning/effort",
            "high",
        ),
        (
            "anthropic",
            "claude-fable-5",
            "/output_config/effort",
            "high",
        ),
        (
            "google",
            "gemini-3-flash-preview",
            "/generationConfig/thinkingConfig/thinkingLevel",
            "HIGH",
        ),
        ("deepseek", "deepseek-v4-flash", "/reasoning_effort", "high"),
    ] {
        let model = catalog().model(provider, slug).unwrap();
        assert!(model.configurable_efforts().any(|e| e == Effort::High));
        let client = Client::new(model.clone(), None).with_default_effort(Some(Effort::High));
        let wire = client.wire_request(&Request::default()).unwrap();
        assert_eq!(
            wire.body.pointer(path).and_then(|v| v.as_str()),
            Some(value),
            "{provider}/{slug}"
        );
    }
}
