//! Turn cost from usage and the catalog rate card, ported from omp's
//! `calculateUsageCost` (`packages/catalog/src/models.ts`) and the dated-card
//! lookup in `pricing.ts`.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::catalog::{LongContextCost, ModelCost, TimeBasedCost, TokenCost};
use crate::types::{Block, Cost, Message, Part, Request, Usage, UserContent};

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

/// Every image a prompt carries counts as this many tokens: above what the
/// providers bill for their largest accepted image.
const IMAGE_TOKENS: u64 = 6_400;
/// Role markers and separators around each message.
const MESSAGE_TOKENS: u64 = 16;

/// The most tokens `request`'s prompt can come to, without the model's
/// tokenizer: a byte-level tokenizer never makes more tokens than the text
/// has UTF-8 bytes. Each message adds its framing, each image a full-size
/// image's worth.
pub fn prompt_token_bound(request: &Request) -> u64 {
    let mut bytes = 0u64;
    let mut extra = 0u64;
    let mut text = |value: &str| bytes += value.len() as u64;
    for system in &request.system {
        text(system);
    }
    for tool in request.tools.iter().flatten() {
        text(&tool.name);
        text(&tool.description);
        text(&tool.parameters.to_string());
    }
    let mut parts = |parts: &[Part], text: &mut dyn FnMut(&str)| {
        for part in parts {
            match part {
                Part::Text(value) => text(value),
                Part::Image { .. } => extra += IMAGE_TOKENS,
            }
        }
    };
    for message in &request.messages {
        match message {
            Message::User(UserContent::Text(value)) => text(value),
            Message::User(UserContent::Parts(list)) => parts(list, &mut text),
            Message::ToolResult(result) => {
                text(&result.tool_call_id);
                text(&result.tool_name);
                parts(&result.content, &mut text);
            }
            Message::Assistant(turn) => {
                for block in &turn.content {
                    match block {
                        Block::Text { text: value, .. } => text(value),
                        Block::Thinking { thinking, .. } => text(thinking),
                        Block::RedactedThinking { data } => text(data),
                        Block::ToolCall(call) => {
                            text(&call.name);
                            text(&Value::Object(call.arguments.clone()).to_string());
                        }
                    }
                }
            }
        }
    }
    let messages = request.system.len() + request.messages.len();
    bytes + extra + messages as u64 * MESSAGE_TOKENS
}

/// The most a call can cost: `prompt_tokens` at the dearer of the input and
/// cache-write rates (a cold cache writes the whole prompt; one-hour
/// retention writes at twice the input rate), `output_tokens` at the output
/// rate, from the rate card and long-context tier in force and never with
/// an off-peak discount.
pub fn ceiling_usd(
    cost: &ModelCost,
    prompt_tokens: u64,
    output_tokens: u64,
    long_retention: bool,
    timestamp_ms: Option<i64>,
) -> f64 {
    let pricing_time = cost
        .time_based
        .as_ref()
        .map(|_| timestamp_ms.unwrap_or_else(now_ms));
    let rates = resolve_token_cost(cost, prompt_tokens, pricing_time);
    let mut prompt = rates.input.max(rates.cache_write);
    if long_retention {
        prompt = prompt.max(rates.input * 2.0);
    }
    (prompt * prompt_tokens as f64 + rates.output * output_tokens as f64) / 1_000_000.0
}

/// The base rate card in force at `timestamp_ms` (no long-context tier, no
/// peak multiplier), for price displays.
pub fn effective_token_cost(cost: &ModelCost, timestamp_ms: Option<i64>) -> TokenCost {
    resolve_token_cost(cost, 0, Some(timestamp_ms.unwrap_or_else(now_ms)))
}

/// The rates a call with a `prompt_tokens` prompt bills at `cost` at most:
/// the card in force at `timestamp_ms` (now when `None`), never with an
/// off-peak discount, and its long-context tier only when the prompt
/// reaches it — the rates [`ceiling_usd`] holds a call at.
pub fn call_token_cost(
    cost: &ModelCost,
    prompt_tokens: u64,
    timestamp_ms: Option<i64>,
) -> TokenCost {
    resolve_token_cost(
        cost,
        prompt_tokens,
        Some(timestamp_ms.unwrap_or_else(now_ms)),
    )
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
