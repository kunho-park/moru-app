//! What a provider's refusal says about the account behind it. Providers
//! answer an empty balance, a used-up day and a busy minute with the same
//! status and sometimes the same sentence, but only money clears the first,
//! only time the second, and the third just needs fewer calls at once.

use std::sync::LazyLock;

use moru_llm::retry::{self, Flag};
use regex::Regex;

use crate::job::now_ms;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Limit {
    /// The account needs a top-up, or a plan that serves the model.
    Credit,
    /// A plan's, a day's or a month's allowance is used up. It reopens by
    /// itself, after this many ms when the provider says.
    Window(Option<u64>),
    /// Too much at once, with the provider's wait in ms when it names one.
    Throttled(Option<u64>),
}

/// No per-minute limit asks for a wait this long.
const LONG_WAIT_MS: u64 = 5 * 60 * 1000;

const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;

/// Statuses that reject the request itself. What such an error quotes of a
/// pack's text ("3 per day") is no limit, so only an account's own wording
/// counts there.
const REQUEST_STATUS: [u16; 7] = [400, 401, 404, 409, 412, 413, 422];

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// An empty balance or a cap the person set, in the providers' own words.
static CREDIT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)credit balance is too low|\binsufficient_quota\b|\binsufficient[ _](?:account[ _])?(?:balance|credits?|funds)\b|\bnot[ _]enough[ _](?:balance|credits?)\b|\brequires more credits\b|\bcan only afford\b|\bcredits? (?:is|are|has been|have been) (?:depleted|exhausted|used up)\b|\bused all available credits\b|\b(?:purchase|buy|add) (?:more )?credits\b|\bbilling[ _]hard[ _]limit|\bbilling_(?:error|not_active)\b|\barrearage\b|\baccount is in good standing\b|\bexceeded_current_quota_error\b|\bkey limit exceeded \(total limit\)|余额不足|余额已用完|账户欠费",
    )
});

/// A free tier or plan that serves none of this model.
static NOTHING_ALLOWED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?i)\blimit:?\s*0(?:[^\d.]|$)|"quotaValue"\s*:\s*"?0"?\s*[,}]"#));

/// A limit whose period is longer than a minute.
static WINDOW: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\busage[ _]?limits?\b|\busage_limit_|_usage_limit_|\bfree[-_ ]models[-_ ]per[-_ ]day\b|\b(?:tpd|rpd)\b|\b(?:per[ _-]?day|daily|weekly|monthly|[0-9]+[ -]?hour)\b[^\n]{0,60}\b(?:limit|quota|allowance|cap)\b|\b(?:limit|quota|allowance|cap)\b[^\n]{0,60}\b(?:per[ _-]?day|daily|weekly|monthly)\b|使用上限|사용량 한도",
    )
});

/// The same, in the words an account's own limit has and a pack's text
/// does not.
static ACCOUNT_WINDOW: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\breached your (?:specified )?(?:workspace )?API usage limits\b|\bregain access on\b",
    )
});

static THROTTLED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\brate[ _-]?limit|\btoo many requests\b|\bresource[_ ]exhausted\b|\boverloaded|\bquota\b",
    )
});

/// A provider declining what this request says: a moderation flag, a
/// content filter or a refusal. The next batch may go through on the same
/// account, whatever status it came with.
static CONTENT_REFUSED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)content_policy_violation|\bcontent[ _-]?(?:policy|filter)|\bmoderation\b|\brefusal\b|\bcyber_policy\b|\btrusted access for cyber|\bflagged[ _]input\b|\b(?:input|prompt|request|content) (?:was|has been|is) flagged\b",
    )
});

pub(crate) fn content_refused(id: u32, text: &str) -> bool {
    retry::is(id, Flag::CONTENT_BLOCKED) || CONTENT_REFUSED.is_match(text)
}

/// One request that alone takes more than a minute may hold: it comes with a
/// rate limit's status, and no waiting makes it fit.
static TOO_LARGE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)\brequest too large\b|\btokens must be reduced\b|\breduce your message size\b")
});

pub(crate) fn too_large(text: &str) -> bool {
    TOO_LARGE.is_match(text)
}

/// A refused key in words: Gemini answers one with a plain 400.
static KEY_REFUSED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\bapi key (?:not valid|expired|not found)\b|\b(?:incorrect|invalid)[ _]api[ _]key\b|\binvalid x-api-key\b|\bauthentication_error\b",
    )
});

/// Whether the key, the sign-in or the account behind it was refused:
/// nothing goes through until the person puts it right.
pub(crate) fn account_refused(status: Option<u16>, id: u32, text: &str) -> bool {
    status == Some(401)
        || retry::is(id, Flag::ACCOUNT_POLICY)
        // Elsewhere the words it is told by ("forbidden") may be the pack's.
        || (matches!(status, None | Some(403)) && retry::is(id, Flag::AUTH_FAILED))
        || KEY_REFUSED.is_match(text)
}

/// Gemini's daily quotas, by the ids its errors carry.
static GEMINI_DAILY: LazyLock<Regex> = LazyLock::new(|| pattern(r#""quotaId"\s*:\s*"[^"]*PerDay"#));

/// What `text`, refused with `status`, says about the account; `None` when
/// it is about something else. `id` is moru-llm's classification of it.
pub(crate) fn limit(status: Option<u16>, id: u32, text: &str) -> Option<Limit> {
    let wait = wait_ms(text);
    let long = wait.filter(|wait| *wait >= LONG_WAIT_MS);
    // Two that name money but mean the calls already running.
    if retry::is_dashscope_token_limit_text(text)
        || (matches!(status, None | Some(402 | 429)) && text.contains("in-flight requests"))
    {
        return Some(throttled(wait));
    }
    if status.is_some_and(|status| REQUEST_STATUS.contains(&status)) {
        return if ACCOUNT_WINDOW.is_match(text) {
            Some(Limit::Window(long))
        } else {
            CREDIT.is_match(text).then_some(Limit::Credit)
        };
    }
    let refused = matches!(status, None | Some(402 | 403 | 429));
    if refused {
        // A cap that names when it lifts needs no money, whatever it is of.
        if long.is_some() && (ACCOUNT_WINDOW.is_match(text) || text.contains("reset")) {
            return Some(Limit::Window(long));
        }
        if GEMINI_DAILY.is_match(text) || NOTHING_ALLOWED.is_match(text) {
            return Some(if NOTHING_ALLOWED.is_match(text) {
                Limit::Credit
            } else {
                // The delay it names is the minute's, not the day's.
                Limit::Window(Some(long.unwrap_or_else(|| {
                    let now = now_ms();
                    next_pacific_midnight(now) - now
                })))
            });
        }
        if status == Some(402) || CREDIT.is_match(text) {
            return Some(Limit::Credit);
        }
        if WINDOW.is_match(text) || (status == Some(403) && retry::is_account_scoped_cap_text(text))
        {
            // A window about to reopen is worth waiting out.
            return Some(match wait {
                Some(wait) if wait < LONG_WAIT_MS => Limit::Throttled(Some(wait)),
                wait => Limit::Window(wait),
            });
        }
        // Looser wording about money: a free day's limit offers credits too.
        if retry::is_billing_cap_usage_limit(status, Some(text)) {
            return Some(Limit::Credit);
        }
    }
    (matches!(status, Some(429 | 529))
        || THROTTLED.is_match(text)
        || retry::is(id, Flag::USAGE_LIMIT))
    .then(|| throttled(wait))
}

/// A wait longer than any minute's limit is a window's.
fn throttled(wait: Option<u64>) -> Limit {
    match wait {
        Some(wait) if wait >= LONG_WAIT_MS => Limit::Window(Some(wait)),
        wait => Limit::Throttled(wait),
    }
}

/// The wait the provider names, in ms.
fn wait_ms(text: &str) -> Option<u64> {
    // Chinese providers write a reset without a zone, on Beijing's clock.
    let zone = text.contains("重置").then_some("+08:00");
    retry::extract_retry_hint(None, Some(text), zone)
}

/// The next midnight on the US west coast, when Gemini's daily quotas
/// start over (Unix ms).
fn next_pacific_midnight(now: u64) -> u64 {
    let midnight = ((now - pacific_offset(now)) / DAY_MS + 1) * DAY_MS;
    // The clocks change at two in the morning, so either offset finds the
    // one in force at midnight.
    midnight + pacific_offset(midnight + 8 * HOUR_MS)
}

/// How far the US west coast is behind UTC at `at`: seven hours from the
/// second Sunday of March to the first of November, else eight.
fn pacific_offset(at: u64) -> u64 {
    let day = at / DAY_MS;
    let year = year_of(day);
    // Sunday is 0; day 0 was a Thursday.
    let sunday_from = |day: u64| day + (7 - (day + 4) % 7) % 7;
    let start = (sunday_from(first_day(year, 3)) + 7) * DAY_MS + 10 * HOUR_MS;
    let end = sunday_from(first_day(year, 11)) * DAY_MS + 9 * HOUR_MS;
    if (start..end).contains(&at) {
        7 * HOUR_MS
    } else {
        8 * HOUR_MS
    }
}

fn year_of(day: u64) -> u64 {
    let mut year = 1970 + day / 366;
    while first_day(year + 1, 1) <= day {
        year += 1;
    }
    year
}

/// Days from 1970-01-01 to the first of `month`.
fn first_day(year: u64, month: u64) -> u64 {
    let leaps = |year: u64| year / 4 - year / 100 + year / 400;
    let leap = leaps(year) - leaps(year - 1);
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][month as usize - 1];
    (year - 1970) * 365 + leaps(year - 1) - leaps(1969) + before + if month > 2 { leap } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-03-07T00:00:00Z.
    const MARCH_7: u64 = 1_772_841_600_000;
    /// 2026-10-31T00:00:00Z.
    const OCTOBER_31: u64 = 1_793_404_800_000;

    #[test]
    fn days_are_counted_from_the_epoch() {
        assert_eq!(first_day(1970, 1), 0);
        assert_eq!(first_day(2026, 3) + 6, MARCH_7 / DAY_MS);
        assert_eq!(first_day(2024, 3), first_day(2024, 2) + 29);
        assert_eq!(year_of(first_day(2027, 1) - 1), 2026);
        assert_eq!(year_of(first_day(2028, 12) + 30), 2028);
    }

    #[test]
    fn geminis_day_starts_over_at_midnight_on_the_west_coast() {
        let hours = |day: u64, hour: u64| day + hour * HOUR_MS;
        for (now, midnight) in [
            // Winter: eight hours behind.
            (hours(MARCH_7, 12), hours(MARCH_7, 32)),
            // Midnight on the day the clocks go forward is still winter's.
            (hours(MARCH_7, 7), hours(MARCH_7, 8)),
            (hours(MARCH_7, 24 + 7), hours(MARCH_7, 24 + 8)),
            // The next one is summer's.
            (hours(MARCH_7, 24 + 9), hours(MARCH_7, 48 + 7)),
            // And the other way round in November.
            (hours(OCTOBER_31, 6), hours(OCTOBER_31, 7)),
            (hours(OCTOBER_31, 7), hours(OCTOBER_31, 24 + 7)),
            (hours(OCTOBER_31, 24 + 8), hours(OCTOBER_31, 48 + 8)),
        ] {
            assert_eq!(next_pacific_midnight(now), midnight, "{now}");
        }
    }
}
