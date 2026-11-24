//! omp's own cost examples (`packages/ai/test/models-cost.test.ts`) against
//! the same catalog rows.

use moru_llm::catalog::{ModelCost, TokenCost, catalog};
use moru_llm::cost::{calculate_usage_cost, effective_token_cost};
use moru_llm::types::{CacheWriteTtl, Orchestration, Usage};

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-8,
        "expected {expected}, got {actual}"
    );
}

fn flat(input: f64, output: f64, cache_read: f64, cache_write: f64) -> ModelCost {
    ModelCost {
        rates: TokenCost {
            input,
            output,
            cache_read,
            cache_write,
        },
        ..ModelCost::default()
    }
}

fn usage(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Usage {
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        total_tokens: input + output + cache_read + cache_write,
        ..Usage::default()
    }
}

#[test]
fn token_rates_price_every_bucket() {
    let mut usage = usage(1000, 500, 200, 100);
    let cost = calculate_usage_cost(&flat(1000.0, 2000.0, 500.0, 800.0), &mut usage, None);
    close(cost.input, 1.0);
    close(cost.output, 1.0);
    close(cost.cache_read, 0.1);
    close(cost.cache_write, 0.08);
    close(cost.total, 2.18);
    assert_eq!(usage.cost, cost);
}

#[test]
fn orchestration_tokens_are_priced_without_changing_buckets() {
    let mut usage = usage(100, 20, 50, 10);
    usage.orchestration = Some(Orchestration {
        input: 25,
        output: 40,
        cache_read: 5,
    });
    let cost = calculate_usage_cost(&flat(1000.0, 2000.0, 500.0, 800.0), &mut usage, None);
    assert_eq!((usage.input, usage.output, usage.cache_read), (100, 20, 50));
    close(cost.input, 0.125);
    close(cost.output, 0.12);
    close(cost.cache_read, 0.0275);
    close(cost.cache_write, 0.008);
    close(cost.total, 0.2805);
}

#[test]
fn anthropic_cache_write_lifetimes() {
    let opus = &catalog().model("anthropic", "claude-opus-5").unwrap().cost;

    let mut one_hour = usage(0, 0, 0, 344_139);
    one_hour.cache_write_ttl = Some(CacheWriteTtl {
        ephemeral_5m: 0,
        ephemeral_1h: 344_139,
    });
    let cost = calculate_usage_cost(opus, &mut one_hour, None);
    close(cost.cache_write, 3.44139);
    close(cost.total, 3.44139);

    let mut mixed = usage(0, 0, 0, 300);
    mixed.cache_write_ttl = Some(CacheWriteTtl {
        ephemeral_5m: 100,
        ephemeral_1h: 200,
    });
    close(
        calculate_usage_cost(opus, &mut mixed, None).cache_write,
        (6.25 * 100.0 + 10.0 * 200.0) / 1e6,
    );

    let mut partial = usage(0, 0, 0, 1000);
    partial.cache_write_ttl = Some(CacheWriteTtl {
        ephemeral_5m: 0,
        ephemeral_1h: 400,
    });
    close(
        calculate_usage_cost(opus, &mut partial, None).cache_write,
        (10.0 * 400.0 + 6.25 * 600.0) / 1e6,
    );

    let mut flat_rate = usage(0, 0, 0, 1000);
    close(
        calculate_usage_cost(opus, &mut flat_rate, None).cache_write,
        6.25 * 1000.0 / 1e6,
    );
}

#[test]
fn codex_models_price_like_their_openai_rows() {
    let catalog = catalog();
    let mut openai: Vec<_> = catalog.models("openai").unwrap().iter().collect();
    openai.sort_by(|a, b| a.id.cmp(&b.id));
    let shared = openai
        .into_iter()
        .find(|model| {
            model.id.starts_with("gpt-")
                && model.cost.rates.input > 0.0
                && model.cost.rates.output > 0.0
                && catalog.model("openai-codex", &model.id).is_some()
        })
        .expect("a GPT model priced in both catalogs");
    let codex = catalog.model("openai-codex", &shared.id).unwrap();
    assert_eq!(codex.cost, shared.cost);
    let mut reference = usage(1000, 500, 200, 0);
    let mut priced = reference.clone();
    let expected = calculate_usage_cost(&shared.cost, &mut reference, None);
    assert!(expected.total > 0.0);
    assert_eq!(
        calculate_usage_cost(&codex.cost, &mut priced, None),
        expected
    );
}

#[test]
fn long_context_tier_covers_the_whole_request_past_the_threshold() {
    let daybreak = &catalog()
        .model("openai", "daybreak-blue-latest")
        .unwrap()
        .cost;
    let mut short = usage(270_000, 1_000, 1_000, 1_000);
    let cost = calculate_usage_cost(daybreak, &mut short, None);
    close(cost.input, 1.35);
    close(cost.output, 0.03);
    close(cost.cache_read, 0.0005);
    close(cost.cache_write, 0.00625);

    let mut long = usage(270_001, 1_000, 1_000, 1_000);
    let cost = calculate_usage_cost(daybreak, &mut long, None);
    close(cost.input, 2.70001);
    close(cost.output, 0.045);
    close(cost.cache_read, 0.001);
    close(cost.cache_write, 0.0125);
}

#[test]
fn peak_pricing_follows_utc_windows() {
    let flash = &catalog().model("deepseek", "deepseek-flash").unwrap().cost;
    // Monday 2026-11-23 02:00 UTC sits in the 01:00–04:00 weekday peak window.
    let peak = 1_795_399_200_000;
    // The same Monday at 12:00 UTC is off-peak: half price.
    let off_peak = peak + 10 * 3_600_000;
    let mut at_peak = usage(1_000_000, 0, 0, 0);
    let mut at_off_peak = usage(1_000_000, 0, 0, 0);
    close(
        calculate_usage_cost(flash, &mut at_peak, Some(peak)).input,
        0.3,
    );
    close(
        calculate_usage_cost(flash, &mut at_off_peak, Some(off_peak)).input,
        0.15,
    );
    // Without a schedule the time is irrelevant.
    let opus = &catalog().model("anthropic", "claude-opus-5").unwrap().cost;
    assert_eq!(effective_token_cost(opus, Some(peak)), opus.rates);
}
