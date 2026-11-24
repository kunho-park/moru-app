//! The vendored catalog decodes completely and reads the fields the client
//! needs.

use moru_llm::Effort;
use moru_llm::catalog::{InputKind, Protocol, catalog};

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
