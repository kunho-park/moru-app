//! What a job makes of the refusals providers really send. Each body goes
//! through the wire code of its protocol first, as in a run.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread;

use moru_llm::{Client, Model, Protocol, Request};
use moru_translate::PauseReason;
use moru_translate::job::now_ms;
use moru_translate::translator::{CallError, classify};

const NEW_YEAR_2099: u64 = 4_070_908_800_000;
const NEW_YEAR_2099_SECONDS: u64 = NEW_YEAR_2099 / 1000;
const MINUTE: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reopens {
    In(u64),
    At(u64),
    Unknown,
    /// Gemini's daily quotas: the next midnight on the US west coast.
    PacificMidnight,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sorted {
    /// Only a top-up clears it.
    Credit,
    /// A plan's or a quota's window that reopens by itself.
    Window(Reopens),
    /// Too much at once: fewer calls, after a wait when one is named.
    Throttled(Option<u64>),
    /// The key or the sign-in was refused.
    Account,
    /// The same call again, soon.
    Retry,
    /// The batch's own problem.
    Batch,
}
use Reopens::{At, In, PacificMidnight, Unknown};
use Sorted::{Account, Batch, Credit, Retry, Throttled, Window};

/// One request answered with `status`, `headers` and `body`.
fn refusing(status: u16, headers: &str, body: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let extra: String = headers
        .split_terminator('\n')
        .map(|header| format!("{header}\r\n"))
        .collect();
    let response = format!(
        "HTTP/1.1 {status} Refused\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}",
        body.len()
    );
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = BufReader::new(&mut stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        request.read_exact(&mut vec![0; length]).unwrap();
        stream.write_all(response.as_bytes()).unwrap();
    });
    base
}

fn protocol(provider: &str) -> Protocol {
    match provider {
        "anthropic" => Protocol::AnthropicMessages,
        "google" => Protocol::GoogleGenerativeAi,
        "openai" => Protocol::OpenAiResponses,
        "openai-codex" => Protocol::OpenAiCodexResponses,
        _ => Protocol::OpenAiCompletions,
    }
}

async fn sort(provider: &str, status: u16, headers: &str, body: &str) -> CallError {
    let base = refusing(status, headers, body);
    let model = Model::unlisted(provider, "fixture", protocol(provider), &base);
    let request = Request {
        messages: vec![moru_llm::Message::User(moru_llm::UserContent::Text(
            "hi".into(),
        ))],
        ..Request::default()
    };
    let turn = Client::new(model, Some("fixture".into()))
        .complete(&request)
        .await;
    assert_eq!(turn.error_status, Some(status), "{turn:?}");
    classify(&turn)
}

fn matches(error: &CallError, expected: Sorted, asked: u64) -> bool {
    // A ChatGPT plan's error rounds its wait to a minute.
    let slack = MINUTE / 2 + 1_000;
    let near = |at: u64, wait: u64| (asked + wait..=now_ms() + wait).contains(&at);
    match (error, expected) {
        (CallError::Quota(pause), Credit) => {
            pause.reason == PauseReason::Credit && pause.resume_at_ms.is_none()
        }
        (CallError::Quota(pause), Account) => {
            pause.reason == PauseReason::AccountRefused && pause.resume_at_ms.is_none()
        }
        (CallError::Quota(pause), Window(reopens)) => {
            pause.reason == PauseReason::Quota
                && match (pause.resume_at_ms, reopens) {
                    (None, Unknown) => true,
                    (Some(at), In(wait)) => near(at, wait),
                    (Some(at), At(expected)) => at.abs_diff(expected) <= slack,
                    (Some(at), PacificMidnight) => {
                        // Midnight there is 7 or 8 in the morning UTC.
                        let hour = 60 * MINUTE;
                        at > asked && at < asked + 25 * hour && [7, 8].contains(&(at / hour % 24))
                    }
                    _ => false,
                }
        }
        (
            CallError::Transport {
                rate_limited: true,
                retry_after_ms,
                ..
            },
            Throttled(wait),
        ) => match (retry_after_ms, wait) {
            (None, None) => true,
            (Some(got), Some(wait)) => got.abs_diff(wait) <= slack,
            _ => false,
        },
        (
            CallError::Transport {
                rate_limited: false,
                ..
            },
            Retry,
        ) => true,
        (CallError::Output(_), Batch) => true,
        _ => false,
    }
}

const GEMINI_DAILY: &str = r#"{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details. For more information on this error, head to: https://ai.google.dev/gemini-api/docs/rate-limits. \n* Quota exceeded for metric: generativelanguage.googleapis.com/generate_content_free_tier_requests, limit: 20, model: gemini-3-flash\nPlease retry in 34.074824224s.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.Help","links":[{"description":"Learn more about Gemini API quotas","url":"https://ai.google.dev/gemini-api/docs/rate-limits"}]},{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaMetric":"generativelanguage.googleapis.com/generate_content_free_tier_requests","quotaId":"GenerateRequestsPerDayPerProjectPerModel-FreeTier","quotaDimensions":{"location":"global","model":"gemini-3-flash"},"quotaValue":"20"}]},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"34s"}]}}"#;

#[tokio::test]
async fn every_providers_refusal_is_read_for_what_clears_it() {
    let gemini_minute = GEMINI_DAILY.replace("PerDay", "PerMinute");
    let gemini_long = GEMINI_DAILY.replace("34s", "15070s");
    let gemini_none = GEMINI_DAILY
        .replace("limit: 20", "limit: 0")
        .replace(r#""quotaValue":"20""#, r#""quotaValue":"0""#);
    let codex_reset = format!(
        r#"{{"error":{{"type":"usage_limit_reached","message":"The usage limit has been reached","plan_type":"plus","resets_at":{NEW_YEAR_2099_SECONDS},"limit_window_minutes":300}}}}"#
    );
    let openrouter_reset = format!(
        "X-RateLimit-Limit: 50\nX-RateLimit-Remaining: 0\nX-RateLimit-Reset: {NEW_YEAR_2099}"
    );
    let openrouter_soon = format!("X-RateLimit-Reset: {}", now_ms() + 20_000);
    let cases: Vec<(&str, u16, &str, &str, Sorted)> = vec![
        // Anthropic: API credit, the account's own spend limits, bursts.
        (
            "anthropic",
            400,
            "",
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits."},"request_id":"req_1"}"#,
            Credit,
        ),
        (
            "anthropic",
            402,
            "",
            r#"{"type":"error","error":{"type":"billing_error","message":"There's an issue with your organization's billing or payment information."}}"#,
            Credit,
        ),
        (
            "anthropic",
            429,
            "",
            r#"{"type":"error","error":{"details":{"error_code":"enforced_spend_limit_reached"},"type":"rate_limit_error","message":"You have reached your API usage limits: your organization has crossed its monthly API usage threshold, set based on your organization's API tier. You will regain access on 2099-01-01 at 00:00 UTC."}}"#,
            Window(At(NEW_YEAR_2099)),
        ),
        (
            "anthropic",
            400,
            "",
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"You have reached your specified workspace API usage limits. You will regain access on 2099-01-01 at 00:00 UTC."}}"#,
            Window(At(NEW_YEAR_2099)),
        ),
        (
            "anthropic",
            429,
            "retry-after: 17",
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"This request would exceed your organization's rate limit of 50,000 input tokens per minute (org: 1, model: claude-haiku-5-5). For details, refer to: https://docs.claude.com/en/api/rate-limits. You can see the response headers for current usage. Please reduce the prompt length or the maximum tokens requested, or try again later. You may also contact sales at https://www.anthropic.com/contact-sales to discuss your options for a rate limit increase."}}"#,
            Throttled(Some(17_000)),
        ),
        (
            "anthropic",
            429,
            "",
            r#"{"type":"error","error":{"details":{"error_code":"ramp_limit_exceeded"},"type":"rate_limit_error","message":"This request would exceed your organization's acceleration limit. Please increase your usage gradually and try again later."}}"#,
            Throttled(None),
        ),
        (
            "anthropic",
            429,
            "retry-after: 12843",
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"This request would exceed your account's rate limit. Please try again later."}}"#,
            Window(In(12_843_000)),
        ),
        (
            "anthropic",
            529,
            "",
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            Throttled(None),
        ),
        // OpenAI: the same status for credit, a daily cap and a minute's.
        (
            "openai",
            429,
            "",
            r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details. For more information on this error, read the docs: https://platform.openai.com/docs/guides/error-codes/api-errors.","type":"insufficient_quota","param":null,"code":"insufficient_quota"}}"#,
            Credit,
        ),
        (
            "openai",
            400,
            "",
            r#"{"error":{"message":"Billing hard limit has been reached.","type":"billing_limit_user_error","param":null,"code":"billing_hard_limit_reached"}}"#,
            Credit,
        ),
        (
            "openai",
            429,
            "",
            r#"{"error":{"message":"Rate limit reached for gpt-4o-mini in organization org-1 on tokens per min (TPM): Limit 200000, Used 195000, Requested 8000. Please try again in 900ms. Visit https://platform.openai.com/account/rate-limits to learn more. You can increase your rate limit by adding a payment method to your account at https://platform.openai.com/account/billing.","type":"tokens","param":null,"code":"rate_limit_exceeded"}}"#,
            Throttled(Some(900)),
        ),
        (
            "openai",
            429,
            "",
            r#"{"error":{"message":"Rate limit reached for gpt-4o-mini in organization org-1 on requests per day (RPD): Limit 200, Used 200, Requested 1. Please try again in 7m12s. Visit https://platform.openai.com/account/rate-limits to learn more.","type":"requests","param":null,"code":"rate_limit_exceeded"}}"#,
            Window(In(432_000)),
        ),
        (
            "openai",
            429,
            "",
            r#"{"error":{"message":"Request too large for gpt-4o in organization org-1 on tokens per min (TPM): Limit 30000, Requested 41250. The input or output tokens must be reduced in order to run successfully. Visit https://platform.openai.com/account/rate-limits to learn more.","type":"tokens","param":null,"code":"rate_limit_exceeded"}}"#,
            Batch,
        ),
        (
            "openai",
            503,
            "",
            r#"{"error":{"message":"The server is currently overloaded with other requests. Sorry about that! You can retry your request.","type":"server_error","param":null,"code":null}}"#,
            Throttled(None),
        ),
        // A ChatGPT plan: only the window that is out says when.
        (
            "openai-codex",
            429,
            "",
            &codex_reset,
            Window(At(NEW_YEAR_2099)),
        ),
        (
            "openai-codex",
            429,
            "",
            r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached","plan_type":"plus"}}"#,
            Window(Unknown),
        ),
        (
            "chatgpt",
            429,
            "",
            r#"{"error":{"message":"Usage limit exceeded","type":"rate_limit_error","param":null,"code":"subscription_sharing_usage_limit_exceeded"}}"#,
            Window(Unknown),
        ),
        // Gemini: OpenAI's wording for something else; its short delay is no
        // daily quota's reset.
        ("google", 429, "", GEMINI_DAILY, Window(PacificMidnight)),
        ("google", 429, "", &gemini_long, Window(In(15_070_000))),
        ("google", 429, "", &gemini_minute, Throttled(Some(34_075))),
        ("google", 429, "", &gemini_none, Credit),
        (
            "google",
            402,
            "",
            r#"{"error":{"code":402,"message":"Your prepayment credits are depleted. Please go to AI Studio at https://ai.studio/projects to manage your project and billing.","status":"RESOURCE_EXHAUSTED"}}"#,
            Credit,
        ),
        (
            "google",
            503,
            "",
            r#"{"error":{"code":503,"message":"The model is overloaded. Please try again later.","status":"UNAVAILABLE"}}"#,
            Throttled(None),
        ),
        // OpenRouter: its own balance, a free model's day and minute, a
        // key's cap, and what running requests already hold.
        (
            "openrouter",
            402,
            "",
            r#"{"error":{"message":"Insufficient credits. Add more using https://openrouter.ai/settings/credits","code":402}}"#,
            Credit,
        ),
        (
            "openrouter",
            402,
            "",
            r#"{"error":{"message":"This request requires more credits, or fewer max_tokens. You requested up to 8192 tokens, but can only afford 1200. To increase, visit https://openrouter.ai/settings/credits and upgrade to a paid account","code":402,"metadata":{"provider_name":null}},"user_id":"user_1"}"#,
            Credit,
        ),
        (
            "openrouter",
            402,
            "retry-after: 3",
            r#"{"error":{"code":402,"message":"This request would exceed your available credits given your current in-flight requests. Retry after in-flight requests settle, or add credits.","metadata":{"reason":"in_flight_budget_exhausted","limit_source":"openrouter_in_flight_budget"}}}"#,
            Throttled(Some(3_000)),
        ),
        (
            "openrouter",
            429,
            &openrouter_reset,
            r#"{"error":{"message":"Rate limit exceeded: free-models-per-day. Add 10 credits to unlock 1000 free model requests per day","code":429,"metadata":{"error_type":"rate_limit_exceeded"}},"user_id":"user_1"}"#,
            Window(At(NEW_YEAR_2099)),
        ),
        (
            "openrouter",
            429,
            &openrouter_soon,
            r#"{"error":{"message":"Rate limit exceeded: free-models-per-min. ","code":429},"user_id":"user_1"}"#,
            Throttled(Some(20_000)),
        ),
        (
            "openrouter",
            403,
            "",
            r#"{"error":{"code":403,"message":"Key limit exceeded (weekly limit). Manage it using https://openrouter.ai/settings/keys. $5.02 of $5.00 used; resets 2099-01-01T00:00:00.000Z.","metadata":{"limit_source":"openrouter_key_limit","resets_at":"2099-01-01T00:00:00.000Z"}}}"#,
            Window(At(NEW_YEAR_2099)),
        ),
        (
            "openrouter",
            403,
            "",
            r#"{"error":{"message":"Key limit exceeded (total limit). Manage it using https://openrouter.ai/settings/keys","code":403}}"#,
            Credit,
        ),
        (
            "openrouter",
            429,
            "",
            r#"{"error":{"message":"Provider returned error","code":429,"metadata":{"raw":"fixture:free is temporarily rate-limited upstream. Please retry shortly","provider_name":"Chutes"}}}"#,
            Throttled(None),
        ),
        // The rest of the providers a person can save a key for.
        (
            "deepseek",
            402,
            "",
            r#"{"error":{"message":"Insufficient Balance","type":"unknown_error","param":null,"code":"invalid_request_error"}}"#,
            Credit,
        ),
        (
            "dashscope",
            429,
            "",
            r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details. For more information on this error, read the docs: https://help.aliyun.com/zh/model-studio/error-code#token-limit","type":"insufficient_quota","param":null,"code":"insufficient_quota"}}"#,
            Throttled(None),
        ),
        (
            "dashscope",
            400,
            "",
            r#"{"error":{"message":"Access denied, please make sure your account is in good standing. For details, see: https://help.aliyun.com/zh/model-studio/error-code#overdue-payment","type":"Arrearage","param":null,"code":"Arrearage"}}"#,
            Credit,
        ),
        (
            "moonshot",
            429,
            "",
            r#"{"error":{"message":"Your account org-1 <ak-1> is suspended due to insufficient balance, please recharge your account or check your plan and billing details","type":"exceeded_current_quota_error"}}"#,
            Credit,
        ),
        (
            "moonshot",
            429,
            "",
            r#"{"error":{"message":"Your account org-1 <ak-1> request reached organization max RPM: 3, please try again after 1 seconds","type":"rate_limit_reached_error"}}"#,
            Throttled(Some(1_000)),
        ),
        (
            "zai",
            429,
            "",
            r#"{"error":{"code":"1113","message":"余额不足或无可用资源包,请充值。"}}"#,
            Credit,
        ),
        (
            "zai",
            429,
            "",
            // Beijing's clock.
            r#"{"error":{"code":"1308","message":"已达到 5 小时的使用上限。您的限额将在 2099-01-01 08:00:00 重置。"}}"#,
            Window(At(NEW_YEAR_2099)),
        ),
        (
            "xai",
            429,
            "",
            r#"{"code":"The caller does not have permission to execute the specified operation","error":"Your team 1 has either used all available credits or reached its monthly spending limit. To continue making API requests, please purchase more credits or raise your spending limit."}"#,
            Credit,
        ),
        (
            "groq",
            429,
            "retry-after: 3745",
            r#"{"error":{"message":"Rate limit reached for model `llama-3.3-70b-versatile` in organization `org_1` service tier `on_demand` on tokens per day (TPD): Limit 100000, Used 99335, Requested 5000. Please try again in 1h2m24.2s. Need more tokens? Upgrade to Dev Tier today at https://console.groq.com/settings/billing","type":"tokens","code":"rate_limit_exceeded"}}"#,
            Window(In(3_745_000)),
        ),
        (
            "groq",
            429,
            "",
            r#"{"error":{"message":"Rate limit reached for model `llama-3.3-70b-versatile` in organization `org_1` service tier `on_demand` on tokens per minute (TPM): Limit 6000, Used 5500, Requested 1500. Please try again in 1m10.5s. Need more tokens? Upgrade to Dev Tier today at https://console.groq.com/settings/billing","type":"tokens","code":"rate_limit_exceeded"}}"#,
            Throttled(Some(70_500)),
        ),
        (
            "mistral",
            429,
            "",
            r#"{"object":"error","message":"Requests rate limit exceeded","type":"rate_limited","param":null,"code":"1300"}"#,
            Throttled(None),
        ),
        // Keys and sign-ins refused mid-run.
        (
            "anthropic",
            401,
            "",
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
            Account,
        ),
        (
            "openai",
            403,
            "",
            r#"{"error":{"code":"unsupported_country_region_territory","message":"Country, region, or territory not supported","param":null,"type":"request_forbidden"}}"#,
            Account,
        ),
        (
            "google",
            400,
            "",
            r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"API_KEY_INVALID","domain":"googleapis.com"}]}}"#,
            Account,
        ),
        // A 403 about what one batch says.
        (
            "openrouter",
            403,
            "",
            r#"{"error":{"code":403,"message":"fixture requires moderation on OpenAI. Your input was flagged for \"violence\". No credits were charged.","metadata":{"reasons":["violence"],"flagged_input":"Kill the king"}}}"#,
            Batch,
        ),
        // No words at all.
        ("custom", 402, "", "", Credit),
        ("custom", 429, "", "", Throttled(None)),
        (
            "custom",
            500,
            "",
            r#"{"error":{"message":"Internal server error"}}"#,
            Retry,
        ),
        // The pack's own text in an error is no limit.
        (
            "custom",
            400,
            "",
            r#"{"error":{"message":"Unsupported value in input: 'Daily Quest: usage limit 3 per day, rate limit shared, quota 5'","type":"invalid_request_error"}}"#,
            Batch,
        ),
        (
            "custom",
            422,
            "",
            r#"{"error":{"message":"input[3]: 'You need 10 more credits to top up the daily quota' failed validation"}}"#,
            Batch,
        ),
        (
            "custom",
            400,
            "",
            r#"{"error":{"message":"Unsupported value in input: 'Forbidden Arcanus: 403 unauthorized souls'"}}"#,
            Batch,
        ),
    ];
    let mut wrong = Vec::new();
    for (provider, status, headers, body, expected) in &cases {
        let asked = now_ms();
        let error = sort(provider, *status, headers, body).await;
        if !matches(&error, *expected, asked) {
            wrong.push(format!("{provider} {status} {expected:?}: {error:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The person's own Claude Code says the same in lines of its own.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn claude_codes_refusals_are_read_the_same_way() {
    use std::os::unix::fs::PermissionsExt;

    use moru_llm::claude_code::{ClaudeCode, Pick, model};

    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("claude");
    let fake = include_str!("../../moru-llm/src/claude_code/fake.sh");
    std::fs::write(&program, fake).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("version"), "2.1.353 (Claude Code)\n").unwrap();
    let plan = r#"{ "loggedIn": true, "authMethod": "claude.ai", "subscriptionType": "pro" }"#;
    std::fs::write(dir.path().join("status.json"), plan).unwrap();
    let code = ClaudeCode::with_environment(
        dir.path().join("work"),
        Pick::Program(program),
        vec![("PATH".into(), std::env::var_os("PATH").unwrap())],
        None,
    );
    let account = code.status().await.account.unwrap();
    let client = code.client(model("haiku").unwrap(), account);

    let mut wrong = Vec::new();
    for (case, expected) in [
        ("window", Window(At(now_ms() + 90 * MINUTE))),
        ("credit", Credit),
        ("throttled", Throttled(None)),
        ("overloaded", Throttled(None)),
        ("server-error", Retry),
        ("offline", Retry),
        ("dies", Retry),
        ("signed-out", Account),
        ("forbidden", Account),
        ("no-model", Account),
        ("too-old", Account),
        ("too-long", Batch),
        ("refusal", Batch),
    ] {
        let asked = now_ms();
        let request = Request {
            messages: vec![moru_llm::Message::User(moru_llm::UserContent::Text(
                format!("Compass [[{case}]]"),
            ))],
            ..Request::default()
        };
        let error = classify(&client.complete(&request).await);
        if !matches(&error, expected, asked) {
            wrong.push(format!("{case} {expected:?}: {error:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
