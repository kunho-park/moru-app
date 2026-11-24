//! Turn cost from usage and the catalog rate card, ported from omp's
//! `calculateUsageCost` (`packages/catalog/src/models.ts`) and the dated-card
//! lookup in `pricing.ts`.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::catalog::{LongContextCost, ModelCost, TimeBasedCost, TokenCost};
use crate::types::{Cost, Usage};

const MS_PER_DAY: i64 = 86_400_000;

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Prices `usage` in place and returns the cost. `timestamp_ms` is the request
/// time (Unix ms); only time-based rate cards look at it, defaulting to now.
pub fn calculate_usage_cost(
    cost: &ModelCost,
    usage: &mut Usage,
    timestamp_ms: Option<i64>,
) -> Cost {
    let orchestration = usage.orchestration.unwrap_or_default();
    let prompt_input = usage.input
        + usage.cache_read
        + usage.cache_write
        + orchestration.input
        + orchestration.cache_read;
    let pricing_time = cost
        .time_based
        .as_ref()
        .map(|_| timestamp_ms.unwrap_or_else(now_ms));
    let rates = resolve_token_cost(cost, prompt_input, pricing_time);
    let multiplier = time_based_multiplier(cost.time_based.as_ref(), pricing_time);
    let per_token = |rate: f64| rate / 1_000_000.0;
    let mut result = Cost {
        input: per_token(rates.input) * (usage.input + orchestration.input) as f64 * multiplier,
        output: per_token(rates.output) * (usage.output + orchestration.output) as f64 * multiplier,
        cache_read: per_token(rates.cache_read)
            * (usage.cache_read + orchestration.cache_read) as f64
            * multiplier,
        cache_write: cache_write_cost(&rates, usage) * multiplier,
        total: 0.0,
    };
    result.total = result.input + result.output + result.cache_read + result.cache_write;
    usage.cost = result;
    result
}

/// Prices a fully uncached prompt of `prompt_tokens`.
pub fn calculate_uncached_input_cost(
    cost: &ModelCost,
    prompt_tokens: u64,
    timestamp_ms: Option<i64>,
) -> f64 {
    let pricing_time = cost
        .time_based
        .as_ref()
        .map(|_| timestamp_ms.unwrap_or_else(now_ms));
    let rates = resolve_token_cost(cost, prompt_tokens, pricing_time);
    rates.input / 1_000_000.0
        * prompt_tokens as f64
        * time_based_multiplier(cost.time_based.as_ref(), pricing_time)
}

/// The base rate card in force at `timestamp_ms` (no long-context tier, no
/// peak multiplier), for price displays.
pub fn effective_token_cost(cost: &ModelCost, timestamp_ms: Option<i64>) -> TokenCost {
    resolve_token_cost(cost, 0, Some(timestamp_ms.unwrap_or_else(now_ms)))
}

fn resolve_token_cost(cost: &ModelCost, prompt_input: u64, timestamp_ms: Option<i64>) -> TokenCost {
    let due = timestamp_ms.and_then(|time| due_effective_rate(cost.time_based.as_ref(), time));
    let (rates, long_context) = match due {
        Some(card) => (card.rates, card.long_context.as_ref()),
        None => (cost.rates, cost.long_context.as_ref()),
    };
    match long_context {
        Some(tier) if reaches_threshold(tier, prompt_input) => tier.rates,
        _ => rates,
    }
}

fn reaches_threshold(tier: &LongContextCost, prompt_input: u64) -> bool {
    let prompt = prompt_input as f64;
    prompt > tier.input_threshold
        || (tier.input_threshold_inclusive && prompt == tier.input_threshold)
}

fn due_effective_rate(
    schedule: Option<&TimeBasedCost>,
    timestamp_ms: i64,
) -> Option<&crate::catalog::EffectiveRate> {
    let mut due: Option<&crate::catalog::EffectiveRate> = None;
    for card in schedule?.effective_rates.as_deref().unwrap_or_default() {
        if card.effective_from <= timestamp_ms as f64
            && due.is_none_or(|current| card.effective_from > current.effective_from)
        {
            due = Some(card);
        }
    }
    due
}

fn is_peak(schedule: &TimeBasedCost, timestamp_ms: i64) -> bool {
    // The Unix epoch was a Thursday.
    let day = timestamp_ms.div_euclid(MS_PER_DAY);
    let weekday = (day + 4).rem_euclid(7) as u8;
    let minute = ((timestamp_ms - day * MS_PER_DAY) / 60_000) as u32;
    schedule.peak_windows.iter().any(|window| {
        minute >= window.start_minute
            && minute < window.end_minute
            && window.weekdays.contains(&weekday)
    })
}

fn time_based_multiplier(schedule: Option<&TimeBasedCost>, timestamp_ms: Option<i64>) -> f64 {
    match (schedule, timestamp_ms) {
        (Some(schedule), Some(time)) if !is_peak(schedule, time) => schedule.off_peak_multiplier,
        _ => 1.0,
    }
}

/// Cache writes at the 5-minute rate, except Anthropic's reported 1-hour share
/// at twice the base input rate. Tokens the breakdown misses stay at the flat
/// rate so a partial breakdown never makes writes free.
fn cache_write_cost(rates: &TokenCost, usage: &Usage) -> f64 {
    let rate_5m = rates.cache_write / 1_000_000.0;
    let Some(ttl) = usage.cache_write_ttl else {
        return rate_5m * usage.cache_write as f64;
    };
    let residual = usage
        .cache_write
        .saturating_sub(ttl.ephemeral_5m)
        .saturating_sub(ttl.ephemeral_1h);
    rate_5m * (ttl.ephemeral_5m + residual) as f64
        + rates.input * 2.0 / 1_000_000.0 * ttl.ephemeral_1h as f64
}
