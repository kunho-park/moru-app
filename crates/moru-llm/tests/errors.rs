//! Error classification and retry hints against omp's own examples
//! (`packages/ai/test/error-id.test.ts`, `rate-limit-utils.test.ts`,
//! `packages/utils/test/fetch-retry.test.ts`).

use moru_llm::retry::{
    self, ErrorFacts, Flag, RateLimitReason, classify_http, classify_message, extract_retry_hint,
    is_billing_cap_usage_limit, is_usage_limit_outcome, parse_rate_limit_reason,
    retry_after_ms_from_headers,
};
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::json;

fn classify(message: &str) -> u32 {
    classify_with(
        message,
        None,
        "anthropic-messages",
        "anthropic",
        "claude-sonnet-4-5",
    )
}

fn classify_with(
    message: &str,
    status: Option<u16>,
    api: &str,
    provider: &str,
    model: &str,
) -> u32 {
    classify_message(
        &ErrorFacts {
            api: Some(api),
            provider: Some(provider),
            model: Some(model),
            message: Some(message),
            status,
        },
        None,
    )
}

#[test]
fn timeouts_are_transient() {
    let id = classify("provider stream stall timeout");
    assert!(retry::is(id, Flag::TRANSIENT));
    assert!(retry::is(id, Flag::TIMEOUT));
    assert!(retry::is(id, Flag::CLASS));
    let both = classify("read timed out: unexpected EOF");
    assert!(retry::is(both, Flag::TIMEOUT) && retry::is(both, Flag::TRANSIENT));
}

#[test]
fn transport_failures_retry() {
    let id = classify_with(
        "Error Code stream_read_error: stream_read_error",
        None,
        "openai-responses",
        "openai",
        "gpt-5",
    );
    assert!(retry::retriable(id));
    for message in [
        "Unable to connect. Is the computer able to access the url?",
        "Socket is closed",
        "read tcp 127.0.0.1:9426->127.0.0.1:9050: use of closed network connection",
        "Codex error event: <StreamReset stream_id:1283, error_code:2, remote_reset:True> (code=api_error)",
        "Codex error event: <StreamReset stream_id:1283, error_code:7, remote_reset:True> (code=api_error)",
    ] {
        let id = classify(message);
        assert!(retry::is(id, Flag::TRANSIENT), "{message}");
        assert!(retry::retriable(id), "{message}");
    }
}

#[test]
fn codex_body_read_failures_follow_the_status() {
    let message = "Transport error reading Codex response body: error decoding response body";
    let id = classify(message);
    assert!(retry::is(id, Flag::TRANSIENT));
    assert!(!retry::is(id, Flag::USAGE_LIMIT));
    for status in [400, 401, 403] {
        let id = classify_with(
            message,
            Some(status),
            "anthropic-messages",
            "anthropic",
            "m",
        );
        assert!(!retry::retriable(id), "{status}");
        let prefixed = classify(&format!("{status} {message}"));
        assert!(!retry::retriable(prefixed), "prefixed {status}");
    }
    for status in [408, 429, 500] {
        let id = classify_with(
            message,
            Some(status),
            "anthropic-messages",
            "anthropic",
            "m",
        );
        assert!(retry::retriable(id), "{status}");
    }
}

#[test]
fn unrelated_failures_do_not_retry() {
    for message in [
        "error decoding response body",
        "Anthropic stream error (api_error): invalid response",
        "Failed to parse tool call arguments as JSON",
        "Anthropic stream error (authentication_error): 401 Unauthorized",
        "truncated",
        "end of file",
    ] {
        let id = classify(message);
        assert!(!retry::is(id, Flag::TRANSIENT), "{message}");
        assert!(!retry::retriable(id), "{message}");
    }
}

#[test]
fn truncation_retries_unless_a_terminal_4xx_carries_it() {
    for message in [
        "unexpected EOF",
        "unexpected end of json input",
        "eof while parsing",
    ] {
        assert!(retry::retriable(classify(message)), "{message}");
    }
    assert!(!retry::retriable(classify_with(
        "unexpected EOF",
        Some(400),
        "anthropic-messages",
        "anthropic",
        "m"
    )));
    assert!(!retry::retriable(classify("HTTP 400: unexpected EOF")));
    assert!(!retry::retriable(classify(
        "400 Bad Request: eof while parsing"
    )));
    for status in [408, 429] {
        assert!(retry::retriable(classify_with(
            "unexpected EOF",
            Some(status),
            "anthropic-messages",
            "anthropic",
            "m"
        )));
    }
}

#[test]
fn stream_drops_retry() {
    for message in [
        "stream error: stream disconnected before completion: stream closed before response.completed",
        "Upstream response stream was interrupted",
        "Upstream stream ended before terminal chunk",
        "Client network socket disconnected before secure TLS connection was established",
        "Provider error (Dots3 Note Preview (Kilo)): stream interrupted",
    ] {
        let id = classify(message);
        assert!(retry::is(id, Flag::TRANSIENT), "{message}");
        assert!(retry::retriable(id), "{message}");
    }
    let denied = classify_with(
        "Provider error (Dots3 Note Preview (Kilo)): stream interrupted",
        Some(400),
        "anthropic-messages",
        "anthropic",
        "m",
    );
    assert!(!retry::retriable(denied));
    let closed = classify_with(
        "stream closed before response.completed",
        Some(400),
        "anthropic-messages",
        "anthropic",
        "m",
    );
    assert!(!retry::is(closed, Flag::TRANSIENT));
}

#[test]
fn transport_wording_on_a_terminal_4xx_stays_terminal() {
    let body = "Upstream request failed: This Go model requires Global regions. Select Global in your workspace's Privacy settings to use it. (type=server_error)";
    let denied = classify_with(
        &format!("400 {body}"),
        Some(400),
        "anthropic-messages",
        "anthropic",
        "m",
    );
    assert!(!retry::retriable(denied));
    for status in [408, 429, 503] {
        let id = classify_with(
            &format!("{status} {body}"),
            Some(status),
            "anthropic-messages",
            "anthropic",
            "m",
        );
        assert!(retry::retriable(id), "{status}");
    }
}

#[test]
fn temporary_unavailability_is_transient() {
    for message in [
        "The service is temporarily unavailable, please try again later",
        "Model temporarily_unavailable",
        "Temporary unavailable: capacity",
    ] {
        assert!(retry::retriable(classify(message)), "{message}");
    }
    let plan = classify_with(
        "403 This model is temporarily unavailable on your plan",
        Some(403),
        "anthropic-messages",
        "anthropic",
        "m",
    );
    assert!(!retry::retriable(plan));
}

#[test]
fn auth_content_and_policy_denials() {
    let auth = classify("Unable to connect: 401 Unauthorized");
    assert!(retry::is(auth, Flag::AUTH_FAILED));
    assert!(!retry::is(auth, Flag::TRANSIENT));
    assert!(!retry::retriable(auth));

    let filtered = classify_with(
        "Provider returned error finish_reason: content_filter",
        None,
        "openai-responses",
        "openrouter",
        "m",
    );
    assert!(retry::is(filtered, Flag::CONTENT_BLOCKED));
    assert!(retry::is(filtered, Flag::PROVIDER_FINISH_ERROR));
    assert!(retry::is(filtered, Flag::TRANSIENT));
    assert!(!retry::retriable(filtered));

    let cyber = classify_with(
        "Codex error event: This content was flagged for possible cybersecurity risk. Join Trusted Access for Cyber. (code=cyber_policy)",
        None,
        "openai-codex-responses",
        "openai-codex",
        "gpt-5.6-sol",
    );
    assert!(retry::is(cyber, Flag::ACCOUNT_POLICY) && retry::is(cyber, Flag::CONTENT_BLOCKED));
    assert!(!retry::retriable(cyber));

    let denial = "The 'gpt-daybreak-blue-latest' model is not supported when using Codex with a ChatGPT account. (code=invalid_request_error)";
    let matched = classify_with(
        denial,
        Some(400),
        "openai-codex-responses",
        "openai-codex",
        "gpt-daybreak-blue-latest",
    );
    assert!(retry::is(matched, Flag::ACCOUNT_POLICY) && retry::is(matched, Flag::CONTENT_BLOCKED));
    for (provider, model) in [
        ("openrouter", "gpt-daybreak-blue-latest"),
        ("openai-codex", "gpt-5.3-codex"),
    ] {
        let id = classify_with(denial, Some(400), "openai-codex-responses", provider, model);
        assert!(!retry::is(id, Flag::ACCOUNT_POLICY), "{provider}/{model}");
    }
}

#[test]
fn usage_limits_and_overflow() {
    assert!(retry::is(
        classify("usage limit reached"),
        Flag::USAGE_LIMIT
    ));
    let overflow = classify("prompt is too long: 250000 tokens > 200000 maximum");
    assert!(retry::is(overflow, Flag::CONTEXT_OVERFLOW));
    assert!(retry::is_context_overflow(overflow, None, None));
    // A 429 worded like an overflow is a throughput cap, not window excess.
    let throttled = classify_with(
        "429 Too many tokens, please wait",
        Some(429),
        "anthropic-messages",
        "anthropic",
        "m",
    );
    assert!(!retry::is(throttled, Flag::CONTEXT_OVERFLOW));
    assert_eq!(retry::describe(0), "none");
    assert_eq!(retry::describe(429), "status:429");
    assert_eq!(
        retry::describe(retry::create(Flag::TRANSIENT | Flag::TIMEOUT)),
        "transient|timeout"
    );
}

#[test]
fn http_codes_classify_like_provider_http_errors() {
    let facts = |message: &'static str| ErrorFacts {
        api: Some("anthropic-messages"),
        provider: Some("anthropic"),
        model: Some("claude-sonnet-5"),
        message: Some(message),
        status: None,
    };
    let throttle = classify_http(429, Some("rate_limit_error"), &facts("429 slow down"));
    assert!(retry::is(throttle, Flag::TRANSIENT) && !retry::is(throttle, Flag::USAGE_LIMIT));
    let plan = classify_http(
        429,
        Some("usage_limit_reached"),
        &facts("You have hit your ChatGPT usage limit."),
    );
    assert!(retry::is(plan, Flag::USAGE_LIMIT));
    assert!(retry::is(
        classify_http(401, None, &facts("401 invalid x-api-key")),
        Flag::AUTH_FAILED
    ));
    assert!(retry::retriable(classify_http(
        503,
        None,
        &facts("503 overloaded")
    )));
}

#[test]
fn rate_limit_reasons() {
    use RateLimitReason::*;
    let cases: &[(&str, RateLimitReason)] = &[
        (
            "Cloud Code Assist API error (429): Quota exceeded for aiplatform.googleapis.com",
            QuotaExhausted,
        ),
        (
            "clinepass limit reached for this window. please try again later.",
            QuotaExhausted,
        ),
        (
            "free limit reached on model deepseek/deepseek-v4-flash. try again in 42 minutes",
            QuotaExhausted,
        ),
        (
            "Cloud Code Assist API error (429): Resource has been exhausted (e.g. check quota).",
            QuotaExhausted,
        ),
        ("resource exhausted", ModelCapacityExhausted),
        (
            "Connect error resource_exhausted: Error",
            ModelCapacityExhausted,
        ),
        (
            "Connect error resource_exhausted: Quota exceeded for this account",
            QuotaExhausted,
        ),
        ("Requests per minute limit reached", RateLimitExceeded),
        ("Number of concurrent requests exceeded", ConcurrentLimit),
        (
            "Maximum concurrent invocation limit reached",
            ConcurrentLimit,
        ),
        ("concurrent_limit_exceeded", ConcurrentLimit),
        ("concurrency_quota_exceeded", ConcurrentLimit),
        ("Too many concurrent requests", ConcurrentLimit),
        ("Rate limit reached for gpt-4o", RateLimitExceeded),
        ("Your quota will reset at 07-28", QuotaExhausted),
        ("Service overloaded 529", ModelCapacityExhausted),
        ("Internal Server Error (500)", ServerError),
        ("Something completely unexpected happened", Unknown),
        ("已达到 5 小时的使用上限", QuotaExhausted),
        ("您的限额将在 2026-08-06 20:06:00 重置", QuotaExhausted),
        ("额度已用完，请充值", QuotaExhausted),
        ("账户余额不足", QuotaExhausted),
        ("429 已达到速率限制", Unknown),
        ("每分钟请求数已达上限，请稍后重试", Unknown),
        ("API 使用频率已达上限", Unknown),
        ("429 inference exceeds tpm/rpm limit", RateLimitExceeded),
        (
            "429 (code=RateLimitExceeded.EndpointTPMExceeded)",
            RateLimitExceeded,
        ),
        (
            "Codex error event: The usage limit has been reached (code=usage_limit_reached)",
            QuotaExhausted,
        ),
        (
            "401 Insufficient balance. Manage your billing here: https://opencode.ai/workspace/demo",
            QuotaExhausted,
        ),
    ];
    for (message, expected) in cases {
        assert_eq!(parse_rate_limit_reason(message), *expected, "{message}");
    }
    assert_ne!(
        parse_rate_limit_reason("Concurrent invocation is not supported"),
        ConcurrentLimit
    );
}

#[test]
fn dashscope_throttle_is_not_an_account_quota() {
    let throttle = "429 You exceeded your current quota, please check your plan and billing details. For details, see: https://help.aliyun.com/zh/model-studio/error-code#token-limit (type=insufficient_quota param=insufficient_quota)";
    assert_eq!(
        parse_rate_limit_reason(throttle),
        RateLimitReason::RateLimitExceeded
    );
    assert!(!is_usage_limit_outcome(Some(429), Some(throttle)));
    let openai = "429 You exceeded your current quota, please check your plan and billing details. For details, see: https://platform.openai.com/account/usage (type=insufficient_quota)";
    assert_eq!(
        parse_rate_limit_reason(openai),
        RateLimitReason::QuotaExhausted
    );
    assert!(is_usage_limit_outcome(Some(429), Some(openai)));
}

fn google_rpc_429(reason: &str, retry_delay: Option<&str>, message: &str) -> String {
    let mut details = vec![json!({
        "@type": "type.googleapis.com/google.rpc.ErrorInfo",
        "reason": reason,
        "domain": "cloudcode-pa.googleapis.com",
    })];
    if let Some(delay) = retry_delay {
        details.push(
            json!({"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": delay}),
        );
    }
    format!(
        "Cloud Code Assist API error (429): {}",
        json!({"error": {"code": 429, "message": message, "status": "RESOURCE_EXHAUSTED", "details": details}})
    )
}

fn google_quota_failure_429(violations: serde_json::Value, retry_delay: &str) -> String {
    let details = json!([
        {"@type": "type.googleapis.com/google.rpc.QuotaFailure", "violations": violations},
        {"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": retry_delay},
    ]);
    format!(
        "Cloud Code Assist API error (429): {}",
        json!({"error": {"code": 429, "message": "Resource has been exhausted (e.g. check quota).", "status": "RESOURCE_EXHAUSTED", "details": details}})
    )
}

#[test]
fn structured_google_quota_bodies() {
    let body = google_rpc_429(
        "QUOTA_EXHAUSTED",
        Some("21600s"),
        "The model has no capacity available; retry another request later.",
    );
    assert_eq!(
        parse_rate_limit_reason(&body),
        RateLimitReason::QuotaExhausted
    );
    assert!(is_usage_limit_outcome(Some(429), Some(&body)));

    let short = google_rpc_429("RATE_LIMIT_EXCEEDED", Some("30s"), "Too many requests");
    assert_eq!(
        parse_rate_limit_reason(&short),
        RateLimitReason::RateLimitExceeded
    );
    assert!(!is_usage_limit_outcome(Some(429), Some(&short)));

    let long = google_rpc_429("RATE_LIMIT_EXCEEDED", Some("21600s"), "Too many requests");
    assert_eq!(
        parse_rate_limit_reason(&long),
        RateLimitReason::QuotaExhausted
    );
    let threshold = google_rpc_429("RATE_LIMIT_EXCEEDED", Some("300s"), "Too many requests");
    assert_eq!(
        parse_rate_limit_reason(&threshold),
        RateLimitReason::QuotaExhausted
    );

    let credits = google_rpc_429(
        "INSUFFICIENT_G1_CREDITS_BALANCE",
        None,
        "Credit balance is unavailable",
    );
    assert_eq!(
        parse_rate_limit_reason(&credits),
        RateLimitReason::InsufficientG1CreditsBalance
    );
    assert!(is_usage_limit_outcome(Some(429), Some(&credits)));
    assert!(is_billing_cap_usage_limit(Some(429), Some(&credits)));

    let capacity = google_rpc_429(
        "MODEL_CAPACITY_EXHAUSTED",
        Some("10s"),
        "Resource has been exhausted (e.g. check quota).",
    );
    assert_eq!(
        parse_rate_limit_reason(&capacity),
        RateLimitReason::ModelCapacityExhausted
    );
    assert!(!is_usage_limit_outcome(Some(429), Some(&capacity)));

    let per_minute = google_quota_failure_429(
        json!([{"quotaId": "GenerateContentRequestsPerMinutePerProjectPerModel", "quotaMetric": "Generate Content API requests"}]),
        "20s",
    );
    assert_eq!(
        parse_rate_limit_reason(&per_minute),
        RateLimitReason::RateLimitExceeded
    );
    let daily = google_quota_failure_429(
        json!([
            {"quotaId": "GenerateContentRequestsPerMinutePerProjectPerModel", "quotaMetric": "Generate Content API requests"},
            {"quotaId": "GenerateContentRequestsPerDayPerProject", "quotaMetric": "Generate Content API requests"},
        ]),
        "20s",
    );
    assert_eq!(
        parse_rate_limit_reason(&daily),
        RateLimitReason::QuotaExhausted
    );
    let zero = google_quota_failure_429(
        json!([{"quotaId": "GenerateContentRequestsPerMinutePerProjectPerModel", "quotaValue": "0"}]),
        "15s",
    );
    assert_eq!(
        parse_rate_limit_reason(&zero),
        RateLimitReason::QuotaExhausted
    );
    assert_eq!(
        parse_rate_limit_reason("Cloud Code Assist API error (429): Too many requests"),
        RateLimitReason::RateLimitExceeded
    );
}

#[test]
fn retry_hints_from_bodies() {
    let hint = |body: &str| extract_retry_hint(None, Some(body), None);
    assert_eq!(
        hint("Your limit will reset in 13 minutes"),
        Some(13 * 60_000)
    );
    assert_eq!(hint("will reset in 2h"), Some(2 * 3_600_000));
    assert_eq!(
        hint(
            "429 5-hour usage limit reached. Resets in 45min. To continue using this model now, enable usage from your available balance"
        ),
        Some(45 * 60_000)
    );
    assert_eq!(
        hint("429 5-hour usage limit reached. Resets in 2hr 15min. To continue"),
        Some((2 * 60 + 15) * 60_000)
    );
    assert_eq!(
        hint("429 Weekly usage limit reached. Resets in 3 days."),
        Some(3 * 86_400_000)
    );
    assert_eq!(
        hint("Cloud Code Assist API error (429): Individual quota reached. Resets in 71h48m47s."),
        Some(((71 * 60 + 48) * 60 + 47) * 1000)
    );
    assert_eq!(
        hint(r#"{"metadata":{"quotaResetDelay":"17h48m25.5s"}}"#),
        Some(64_105_500)
    );
    assert_eq!(
        hint(r#"{"metadata":{"quotaResetDelay":"835.150299ms"}}"#),
        Some(835)
    );
    for (delay, expected) in [
        ("30m", 1_800_000),
        ("1h", 3_600_000),
        ("1.5h", 5_400_000),
        ("1h30m", 5_400_000),
    ] {
        let body = format!(
            r#"Cloud Code Assist API error (429): {{"error":{{"status":"RESOURCE_EXHAUSTED","message":"Resets in 3h0m0s.","details":[{{"metadata":{{"quotaResetDelay":"{delay}"}}}}]}}}}"#
        );
        assert_eq!(hint(&body), Some(expected), "{delay}");
    }
    assert_eq!(
        hint(r#"{"details":[{"retryDelay":"5s"},{"metadata":{"quotaResetDelay":"3600s"}}]}"#),
        Some(3_600_000)
    );
    assert_eq!(
        hint("Please retry in 5s. Your limit will reset in 13 minutes"),
        Some(13 * 60_000)
    );
    assert_eq!(
        hint("429 quota exceeded. Your limit will reset in 5 minutes. retry-after-ms=3600000"),
        Some(3_600_000)
    );
    assert_eq!(
        hint("429 quota exceeded. reset in 5 minutes; retry-after=3600"),
        Some(3_600_000)
    );
    assert!(
        hint("rate limited, x-ratelimit-reset=9999999999").is_some_and(|ms| ms > 8_000_000_000_000)
    );
    assert_eq!(
        hint(
            r#"429 {"type":"error","error":{"type":"rate_limit_error","code":"1310"}} retry-after-ms=98497000"#
        ),
        Some(98_497_000)
    );
    assert_eq!(
        hint("429 quota exceeded. retry-after-ms: 7200000"),
        Some(7_200_000)
    );
    assert_eq!(
        hint("429 quota exceeded. retry-after-ms = 7200000"),
        Some(7_200_000)
    );
    assert_eq!(hint("429 quota exceeded. retry-after-ms=0"), Some(0));
    assert_eq!(hint("rate limited; retry-after=0"), Some(0));
    assert_eq!(
        hint("429 quota exceeded. reset in 5 minutes. retry-after-ms=0"),
        Some(5 * 60_000)
    );
    assert_eq!(hint("Your limit will reset at 2001-01-01 00:00:00"), None);
    for (wait, expected) in [
        ("900ms", 900),
        ("7m12s", 432_000),
        ("6m0s", 360_000),
        ("1h2m24.2s", 3_744_200),
        ("83 min", 4_980_000),
    ] {
        assert_eq!(
            hint(&format!(
                "429 Rate limit reached. Please try again in {wait}. Visit"
            )),
            Some(expected),
            "{wait}"
        );
    }
    assert_eq!(
        hint("request reached organization max RPM: 3, please try again after 1 seconds"),
        Some(1_000)
    );
    // Dates, however they are introduced; 2099-01-01 in Unix ms.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let new_year = 4_070_908_800_000 - now.as_millis() as u64;
    for text in [
        "You will regain access on 2099-01-01 at 00:00 UTC.",
        "$5.02 of $5.00 used; resets 2099-01-01T00:00:00.000Z.",
        r#"{"limit":5,"resets_at":"2099-01-01T00:00:00Z"}"#,
        "Your limit will reset at 2099-01-01 00:00:00",
    ] {
        let wait = hint(text).unwrap_or_default();
        assert!(wait.abs_diff(new_year) < 5_000, "{text}: {wait}");
    }
    let naive = extract_retry_hint(
        None,
        Some("已达到使用上限。您的限额将在 2099-09-01 09:44:51 重置。"),
        Some("+08:00"),
    );
    assert!(naive.is_some_and(|ms| ms > 1_000_000));
}

#[test]
fn retry_after_headers() {
    let mut headers = HeaderMap::new();
    headers.insert("retry-after", HeaderValue::from_static("7"));
    assert_eq!(retry_after_ms_from_headers(&headers), Some(7_000));
    headers.insert("retry-after-ms", HeaderValue::from_static("1500"));
    headers.insert("x-ratelimit-reset-ms", HeaderValue::from_static("800"));
    assert_eq!(retry_after_ms_from_headers(&headers), Some(7_000));
    headers.insert("retry-after-ms", HeaderValue::from_static("9000"));
    assert_eq!(retry_after_ms_from_headers(&headers), Some(9_000));
    assert_eq!(
        retry::append_retry_after_hint("429 slow down", &headers),
        "429 slow down retry-after-ms=9000"
    );
    assert_eq!(extract_retry_hint(Some(&headers), None, None), Some(9_000));
    let mut zero = HeaderMap::new();
    zero.insert(
        "x-ratelimit-limit-req-minute",
        HeaderValue::from_static("0"),
    );
    assert_eq!(
        retry::zero_rate_limit_header(&zero).as_deref(),
        Some("x-ratelimit-limit-req-minute")
    );
    let notice = retry::format_zero_allowance_notice("x-ratelimit-limit-req-minute");
    assert_eq!(
        parse_rate_limit_reason(&format!("429 Rate limit exceeded {notice}")),
        RateLimitReason::QuotaExhausted
    );
}
