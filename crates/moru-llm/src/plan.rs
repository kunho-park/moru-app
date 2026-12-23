//! How much of a subscription's limits is used, as its provider says it with
//! the answers. Nothing is asked for it, and what nobody says is not known.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long one of a plan's limits counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Span {
    /// Some hours.
    Session,
    Week,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Used {
    /// Of the limit, 0 to 100.
    pub percent: f64,
    /// When it starts over (Unix ms).
    pub resets_ms: Option<u64>,
}

static SEEN: Mutex<BTreeMap<(String, Span), Used>> = Mutex::new(BTreeMap::new());

/// What `provider` said last about each limit of the account it answers for.
pub fn used(provider: &str) -> BTreeMap<Span, Used> {
    let seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    seen.iter()
        .filter(|((of, _), _)| of == provider)
        .map(|((_, span), used)| (*span, *used))
        .collect()
}

fn note(provider: &str, span: Span, percent: Option<f64>, resets_s: Option<f64>) {
    let Some(percent) = percent.filter(|percent| percent.is_finite()) else {
        return;
    };
    let used = Used {
        percent: percent.clamp(0.0, 100.0),
        resets_ms: resets_s
            .filter(|at| *at > 0.0)
            .map(|at| (at * 1_000.0) as u64),
    };
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    seen.insert((provider.to_owned(), span), used);
}

/// An answer of the ChatGPT backend.
pub fn read_headers(provider: &str, headers: &HeaderMap) {
    for (window, usual) in [("primary", Span::Session), ("secondary", Span::Week)] {
        let number = |what: &str| -> Option<f64> {
            let value = headers.get(format!("x-codex-{window}-{what}"))?;
            value.to_str().ok()?.trim().parse().ok()
        };
        // Some plans have the week alone, and it comes first then.
        let span = match number("window-minutes") {
            Some(minutes) if minutes > 24.0 * 60.0 => Span::Week,
            Some(minutes) if minutes > 0.0 => Span::Session,
            _ => usual,
        };
        note(provider, span, number("used-percent"), number("reset-at"));
    }
}

/// Claude Code's `rate_limit_info`: the limit that counts now, and with newer
/// ones each of them.
pub(crate) fn read_claude(provider: &str, info: &Value) {
    let each = info["unifiedWindows"].as_object();
    let named = info["rateLimitType"].as_str().map(|name| (name, info));
    let windows = each
        .into_iter()
        .flatten()
        .map(|(name, window)| (name.as_str(), window));
    for (name, window) in named.into_iter().chain(windows) {
        let span = match name {
            "five_hour" => Span::Session,
            "seven_day" => Span::Week,
            _ => continue,
        };
        let percent = window["utilization"].as_f64().map(|part| part * 100.0);
        note(provider, span, percent, window["resetsAt"].as_f64());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn at(percent: f64, resets_ms: Option<u64>) -> Used {
        Used { percent, resets_ms }
    }

    #[test]
    fn each_provider_says_it_in_its_own_way() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("x-codex-primary-used-percent", "12.5"),
            ("x-codex-primary-window-minutes", "300"),
            ("x-codex-primary-reset-at", "1800000000"),
            ("x-codex-secondary-used-percent", "3"),
        ] {
            headers.insert(name, value.parse().unwrap());
        }
        read_headers("plan-test-codex", &headers);
        let said = used("plan-test-codex");
        assert_eq!(said[&Span::Session], at(12.5, Some(1_800_000_000_000)));
        assert_eq!(said[&Span::Week], at(3.0, None));

        // A plan with nothing but its week.
        headers.insert("x-codex-primary-window-minutes", "10080".parse().unwrap());
        headers.remove("x-codex-secondary-used-percent");
        read_headers("plan-test-week", &headers);
        assert_eq!(
            used("plan-test-week").into_keys().collect::<Vec<_>>(),
            [Span::Week]
        );

        read_claude(
            "plan-test-claude",
            &json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": 1_800_000_000, "utilization": 0.23,
                "unifiedWindows": {"seven_day": {"utilization": 0.4}, "overage": {"utilization": 1}}}),
        );
        let said = used("plan-test-claude");
        assert_eq!(said[&Span::Session], at(23.0, Some(1_800_000_000_000)));
        assert_eq!(said[&Span::Week], at(40.0, None));
        // Most answers say only that they are allowed.
        read_claude("plan-test-quiet", &json!({"status": "allowed"}));
        assert!(used("plan-test-quiet").is_empty());
    }
}
