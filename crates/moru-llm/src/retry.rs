//! Error classification and retry hints, ported from omp's
//! `packages/ai/src/error/flags.ts` (`classifyText`, `classifyMessage`),
//! `error/rate-limit.ts`, `utils/retry-after.ts` and the body parser
//! `extractRetryHint` in `packages/utils/src/fetch-retry.ts`.
//!
//! A classification is a `u32`: [`Flag::CLASS`] plus kind bits, or a bare HTTP
//! status when nothing matched. The regular expressions are omp's, rewritten
//! only where Rust's engine has no look-around.

use std::sync::LazyLock;

use regex::Regex;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value};

use crate::cost::now_ms;

/// Classification bits (omp `Flag`).
pub struct Flag;

impl Flag {
    pub const CLASS: u32 = 0x1000;
    pub const THINKING_LOOP: u32 = 0x0001_0000;
    pub const TRANSIENT: u32 = 0x0002_0000;
    pub const TIMEOUT: u32 = 0x0004_0000;
    pub const USAGE_LIMIT: u32 = 0x0008_0000;
    pub const STALE_RESPONSES_ITEM: u32 = 0x0010_0000;
    pub const MALFORMED_FUNCTION_CALL: u32 = 0x0020_0000;
    pub const PROVIDER_FINISH_ERROR: u32 = 0x0040_0000;
    pub const EMPTY_RESPONSE: u32 = 0x0000_2000;
    pub const CONTENT_BLOCKED: u32 = 0x0000_8000;
    pub const ACCOUNT_POLICY: u32 = 0x0000_4000;
    pub const CONTEXT_OVERFLOW: u32 = 0x0080_0000;
    pub const AUTH_FAILED: u32 = 0x0100_0000;
    pub const SILENT_ABORT: u32 = 0x0200_0000;
    pub const USER_INTERRUPT: u32 = 0x0400_0000;
    pub const ABORT: u32 = 0x0800_0000;
    pub const GRAMMAR: u32 = 0x1000_0000;
    pub const FAST_MODE_UNSUPPORTED: u32 = 0x2000_0000;
    pub const OAUTH_EXPIRY: u32 = 0x4000_0000;
    pub const CACHE_CONTROL_UNSUPPORTED: u32 = 0x0000_0800;
    pub const PAYLOAD_REJECTED: u32 = 0x8000_0000;
}

const KIND_MASK: u32 = Flag::THINKING_LOOP
    | Flag::TRANSIENT
    | Flag::TIMEOUT
    | Flag::USAGE_LIMIT
    | Flag::STALE_RESPONSES_ITEM
    | Flag::MALFORMED_FUNCTION_CALL
    | Flag::PROVIDER_FINISH_ERROR
    | Flag::EMPTY_RESPONSE
    | Flag::CONTENT_BLOCKED
    | Flag::ACCOUNT_POLICY
    | Flag::CONTEXT_OVERFLOW
    | Flag::AUTH_FAILED
    | Flag::PAYLOAD_REJECTED
    | Flag::SILENT_ABORT
    | Flag::USER_INTERRUPT
    | Flag::ABORT
    | Flag::GRAMMAR
    | Flag::FAST_MODE_UNSUPPORTED
    | Flag::CACHE_CONTROL_UNSUPPORTED
    | Flag::OAUTH_EXPIRY;

const RETRIABLE_KINDS: u32 = Flag::TRANSIENT
    | Flag::USAGE_LIMIT
    | Flag::THINKING_LOOP
    | Flag::STALE_RESPONSES_ITEM
    | Flag::PROVIDER_FINISH_ERROR
    | Flag::EMPTY_RESPONSE;

macro_rules! re {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pattern).expect(concat!("pattern ", stringify!($name))));
    };
}

pub fn create(kinds: u32) -> u32 {
    kinds | Flag::CLASS
}

pub fn is(id: u32, flag: u32) -> bool {
    id & flag != 0
}

fn is_classified(id: u32) -> bool {
    id & Flag::CLASS != 0
}

fn status_from_id(id: u32) -> Option<u16> {
    (id != 0 && !is_classified(id)).then_some(id as u16)
}

/// Whether a failed attempt may be retried as is.
pub fn retriable(id: u32) -> bool {
    if is(id, Flag::CONTENT_BLOCKED) || is(id, Flag::PAYLOAD_REJECTED) {
        return false;
    }
    if is(id, Flag::MALFORMED_FUNCTION_CALL) {
        return true;
    }
    id & RETRIABLE_KINDS != 0
}

/// `transient|timeout`, `status:429`, `none`, … for logs.
pub fn describe(id: u32) -> String {
    const LABELS: [(u32, &str); 16] = [
        (Flag::THINKING_LOOP, "thinking-loop"),
        (Flag::TRANSIENT, "transient"),
        (Flag::TIMEOUT, "timeout"),
        (Flag::USAGE_LIMIT, "usage-limit"),
        (Flag::STALE_RESPONSES_ITEM, "stale-responses-item"),
        (Flag::MALFORMED_FUNCTION_CALL, "malformed-function-call"),
        (Flag::PROVIDER_FINISH_ERROR, "provider-finish-error"),
        (Flag::EMPTY_RESPONSE, "empty-response"),
        (Flag::CONTENT_BLOCKED, "content-blocked"),
        (Flag::ACCOUNT_POLICY, "account-policy"),
        (Flag::CONTEXT_OVERFLOW, "context-overflow"),
        (Flag::PAYLOAD_REJECTED, "payload-rejected"),
        (Flag::AUTH_FAILED, "auth-failed"),
        (Flag::SILENT_ABORT, "silent-abort"),
        (Flag::USER_INTERRUPT, "user-interrupt"),
        (Flag::ABORT, "abort"),
    ];
    if id == 0 {
        return "none".into();
    }
    if !is_classified(id) {
        return format!("status:{id}");
    }
    let labels: Vec<&str> = LABELS
        .iter()
        .filter(|(flag, _)| is(id, *flag))
        .map(|(_, label)| *label)
        .collect();
    if labels.is_empty() {
        format!("classified:0x{id:x}")
    } else {
        labels.join("|")
    }
}

// ---- overflow, payload, transport -------------------------------------------------

const CONTEXT_OVERFLOW_EVIDENCE: &[&str] = &[
    r"(?i)prompt is too long",
    r"(?i)input is too long for requested model",
    r"(?i)exceeds the context window",
    r"(?i)input token count.*exceeds the maximum",
    r"(?i)maximum prompt length is \d+",
    r"(?i)reduce the length of the messages",
    r"(?i)maximum context length is \d+ tokens",
    r"(?i)exceeds the available context size",
    r"(?i)\bprompt\s*\(\s*\d+\s+tokens\s*\)\s*\+\s*max\s+tokens\s*\(\s*\d+\s*\)\s+exceeds\s+the\s+context\s*\(\s*\d+\s*\)",
    r"(?i)\bprompt\s*\(\s*\d+\s+tokens\s*\)\s+leaves\s+no\s+room\s+to\s+answer\s+in\s+the\s+context\s*\(\s*\d+\s*\)",
    r"(?i)requested tokens?.*exceed.*context (window|length|size)",
    r"(?i)context (window|length|size).*(exceeded|overflow|too small)",
    r"(?i)(prompt|input).*(too long|too large).*(context|n_ctx)",
    r"(?i)requested tokens?.*(exceeds?|greater than).*(n_ctx|context)",
    r"(?i)greater than the context length",
    r"(?i)context window exceeds limit",
    r"(?i)exceeded model token limit",
    r"(?i)context[_ ]length[_ ]exceeded",
    r"(?i)too many tokens",
    r"(?i)token limit exceeded",
    r"(?i)request_too_large[^\n]*\btokens?\b",
    r"(?i)\btokens?\b[^\n]*request_too_large",
    r"(?i)model_context_window_exceeded",
    r"(?i)prompt filled the context window",
    r"(?i)exceeds the limit of \d+ tokens?\b",
    r"(?i)chat history exceeds the \d+-message limit",
];

static CONTEXT_OVERFLOW_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    CONTEXT_OVERFLOW_EVIDENCE
        .iter()
        .map(|pattern| Regex::new(pattern).expect("overflow pattern"))
        .collect()
});

re!(GENERIC_LIMIT_OVERFLOW, r"(?i)exceeds the limit of \d+");
re!(
    OVERFLOW_NO_BODY,
    r"(?i)\b4(00|13)\s*(status code)?\s*\(no body\)"
);

static PAYLOAD_REJECTION_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)\b413\s*(?:status code\s*)?\(no body\)",
        r"(?i)\b413\b[^.\n]{0,120}\b(?:request|payload|entity|body)\b[^.\n]{0,60}\b(?:exceed|too large|limit)",
        r"(?i)request_too_large",
        r"(?i)(?:payload|entity) too large",
        r"(?i)request exceeds the maximum (?:size|number of bytes)",
    ]
    .iter()
    .map(|pattern| Regex::new(pattern).expect("payload pattern"))
    .collect()
});

fn has_token_context_overflow_evidence(text: &str) -> bool {
    CONTEXT_OVERFLOW_PATTERNS
        .iter()
        .any(|pattern| pattern.is_match(text))
}

fn matches_overflow_text(text: &str) -> bool {
    has_token_context_overflow_evidence(text)
        || GENERIC_LIMIT_OVERFLOW.is_match(text)
        || OVERFLOW_NO_BODY.is_match(text)
}

fn matches_payload_rejection_text(text: &str) -> bool {
    PAYLOAD_REJECTION_PATTERNS
        .iter()
        .any(|pattern| pattern.is_match(text))
        && !has_token_context_overflow_evidence(text)
}

re!(
    TIMEOUT_PATTERN,
    r"(?i)\b(?:operation\s+)?timed?\s*out\b|\btimeout\b|\bstream stall(?:ed|s|ing)?\b"
);
re!(TRANSIENT_ENVELOPE, r"(?i)anthropic stream envelope error:");
re!(
    TRANSIENT_ENVELOPE_TRUNCATION,
    r"(?i)before message_(?:start|delta|stop)"
);
re!(STREAM_READ_ERROR, r"(?i)stream[_ -]?read[_ -]?error");
re!(
    PYTHON_HTTP2_STREAM_RESET,
    r"<StreamReset stream_id:\d+, error_code:(?:2|7), remote_reset:True>"
);
re!(
    PYTHON_HTTP_INCOMPLETE_CHUNK,
    r"peer closed connection without sending complete message body \(incomplete chunked read\)"
);
re!(
    CODEX_HTTP_BODY_READ_ERROR,
    r"(?i)\btransport error reading codex response body\b"
);
re!(
    TRANSIENT_TRANSPORT,
    r"(?i)\b(?:no[_ -]?capacity|(?:high|peak)[ _-]?demand|(?:at|over|insufficient)[ _-]?capacity|capacity[ _-]?(?:exceeded|exhausted)|peak[ _-]?load)\b|overloaded|provider.?returned.?error|rate.?limit|too many requests|auth-gateway\s+5\d{2}(?:[:\s]|$)|\b(?:429|500|502|503|504)\b|service.?unavailable|temporar(?:y|ily)[ _-]?unavailable|server.?error|internal.?error|retry your request|network.?error|connection.?error|connection.?refused|unable.?to.?connect\.\s*is the computer able to access the url\?|other side closed|use of closed network connection|fetch failed|upstream.?connect|upstream.?request.?failed|reset before headers|socket hang up|timed? out|timeout|terminated|retry delay|stream stall|no error details in response|HTTP2(?:StreamReset|RefusedStream|EnhanceYourCalm)|nghttp2_(?:internal_error|refused_stream)|stream closed with error code nghttp2_(?:internal_error|refused_stream)|\bE(?:TIMEOUT|NOTFOUND|NETUNREACH|HOSTUNREACH)\b|\bFailedToOpenSocket\b|no internet connection|couldn.?t reach|couldn.?t connect to|tls certificate verification failed|malformed.?function.?call"
);
re!(
    SOCKET_CLOSED_UNEXPECTEDLY,
    r"(?i)\b(?:the\s+)?socket connection (?:was )?closed unexpectedly\b"
);
re!(SOCKET_IS_CLOSED, r"(?i)^(?:error:\s*)?socket is closed\.?$");
re!(
    AUTH_FAILURE,
    r"(?i)\b(?:401|403|unauthorized|forbidden|authentication|auth[_ ]?unavailable|no auth available|(?:invalid|no)[_ ]?api[_ ]?key)\b"
);
re!(
    MALFORMED_FUNCTION_CALL,
    r"(?i)\b(?:malformed[_. ]?(?:function[_. ]?call|response)|unexpected[_. ]?tool[_. ]?call)\b"
);
re!(
    PROVIDER_FINISH_ERROR,
    r"(?i)\bProvider (?:returned error finish_reason|finish_reason:\s*error)\b"
);
re!(
    EMPTY_RESPONSE,
    r"(?i)\bthought-only response without final output\b"
);
re!(
    MALFORMED_RESPONSE_FINISH,
    r"(?i)\bfinish reason:\s*MALFORMED_RESPONSE\b"
);
re!(CONTENT_FILTER, r"(?i)\b(?:incomplete:\s*)?content_filter\b");
re!(
    ACCOUNT_POLICY,
    r"(?i)\bcyber_policy\b|trusted access for cyber"
);
re!(
    ANTHROPIC_ACCOUNT_POLICY,
    r"(?i)\b(?:oauth_not_allowed_for_organization|permission_error)\b|\bOAuth authentication is currently not allowed for this organization\b"
);
re!(
    CODEX_CHATGPT_ACCOUNT_MODEL_POLICY,
    r#"(?i)\bThe ['"]([^'"\r\n]+)['"] model is not supported when using Codex with a ChatGPT account\."#
);
re!(
    CURSOR_PLAN_POLICY_MARKER,
    r"(?i)\bERROR_RATE_LIMITED_CHANGEABLE\b"
);
re!(
    CURSOR_PLAN_POLICY,
    r"(?i)\bNamed models unavailable\b|\bModel unavailable on\b|\bFree plans can only use\b"
);
re!(
    STALE_RESPONSE_ITEM,
    r#"(?i)\bItem with id ['"][^'"]+['"] not found\.?"#
);
re!(STALE_PREVIOUS_RESPONSE, r"(?i)previous[ _]?response");
re!(
    STALE_RESPONSE_DETAIL,
    r"(?i)not[ _]?found|invalid|expired|stale|zero[ _-]?data[ _-]?retention"
);
re!(
    LLAMA_CPP_TOOL_CALL_PARSE,
    r"(?i)failed to parse tool call arguments as json|\[json\.exception\.parse_error\.101\]"
);
re!(
    GENERATION_NAN,
    r"(?is)floating[ _-]?point nan\b.*\bdetected in generation"
);
re!(
    ALIYUN_MM_GATEWAY,
    r"(?i)provided url does not appear to be valid|download multimodal file timed out"
);
re!(GRAMMAR_TOO_LARGE, r"(?i)compiled grammar");
re!(TOO_LARGE, r"(?i)too large");
re!(SCHEMA, r"(?i)schema");
re!(TOO_COMPLEX, r"(?i)too complex");
re!(COMPIL, r"(?i)compil");
re!(INVALID_REQUEST, r"(?i)invalid_request_error");
re!(STRUCTURED_OUTPUTS, r"(?i)structured[_ -]?outputs?");
re!(
    FEATURE_NOT_SUPPORTED,
    r"(?i)not (?:supported|available|enabled)|unsupported|does(?: not|n'?t) support"
);
re!(
    VERTEX_STRUCTURED_OUTPUTS_POLICY,
    r"(?i)\bdisallowed feature\s+structured[_ -]?outputs?\b"
);
re!(
    ANTHROPIC_STRICT_FIELD,
    r"(?i)\btools\.\d+\.custom\.strict\b"
);
re!(
    EXTRA_INPUTS_NOT_PERMITTED,
    r"(?i)extra inputs? (?:are|is) not permitted"
);
re!(
    STRICT_TOOL_SCHEMA_REJECTION,
    r"(?i)invalid schema for function|invalid tool parameters schema"
);
re!(FAST_MODE_SPEED_PARAM, r"(?i)\bspeed\b");
re!(FAST_MODE_NOT_SUPPORTED, r"(?i)not support");
re!(FAST_MODE_RATE_LIMIT, r"(?i)rate_limit_error");
re!(FAST_MODE_ENTITLEMENT, r"(?i)fast mode");
re!(CACHE_CONTROL_FIELD, r"(?i)\bcache_control\b");
re!(
    CACHE_CONTROL_REJECTION,
    r"(?i)\bunexpected\b|\bunrecognized\b|\bnot permitted\b|\bnot allowed\b|\bnot recognized\b|\bnot supported\b|\bunsupported\b|\binvalid[_ ]field\b|\bextra (?:inputs?|fields?)\b"
);
re!(
    CACHE_CONTROL_MEMBER_REFUSAL,
    r"(?i)\b(?:un(?:known|permitted|supported|recognized|expected)|invalid|bad|not (?:an? )?(?:known|valid|accepted|supported|permitted|allowed|recognized))[_ -](?:field|name|param(?:eter)?|argument|key|propert(?:y|ies)|attribute|member|option|input)s?\b"
);
re!(
    CACHE_CONTROL_EMPTY_TEXT,
    r"(?i)empty text block|text content block.*non-(?:empty|whitespace)|text.{0,40}must (?:be non-empty|not be empty)"
);
re!(
    OAUTH_DEFINITIVE_FAILURE,
    r"(?i)invalid_grant|invalid_token|unauthorized_client|\brevoked\b|refresh[\s_]?token.*expired"
);
re!(
    OAUTH_TRANSIENT_FAILURE,
    r"(?i)timeout|network|fetch failed|ECONN(?:REFUSED|RESET)|ETIMEDOUT|ETIMEOUT|ENOTFOUND|ENETUNREACH|EHOSTUNREACH|FailedToOpenSocket|EAI_AGAIN|socket hang up|\b(?:408|425|429|5\d{2})\b|rate.?limit|too many requests|temporar|unavailable|forbidden|permission_denied|cloudflare|captcha"
);
re!(OAUTH_HTTP_AUTH, r"\b401\b");
re!(
    STREAM_PARSE_DIAGNOSTIC,
    r"(?i)(?:json parse error:\s*(?:unterminated string|unexpected end of json input|unexpected end of data|unexpected eof|end of file|eof while parsing|truncated)|json\.parse:\s*(?:unterminated string|unexpected end of data)|unexpected end of json input|unexpected eof|eof while parsing)"
);
re!(
    STREAM_DROP,
    r"(?i)stream disconnected before completion|(?:stream|websocket) closed before response\.completed|stream (?:was )?interrupted|stream ended before (?:terminal (?:chunk|completion event)|message_(?:start|delta|stop))|socket disconnected before secure tls connection"
);

static STATUS_MESSAGE_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)\bstatus(?:_code)?[:=]\s*(\d{3})\b",
        r"(?i)\bstatus\s+(\d{3})\b",
        r"(?i)\bHTTP\s+(\d{3})\b",
        r"(?i)\b(?:error|failed)\s*[:=]?\s*(\d{3})\b",
        r"(?:^|\s)(\d{3})\s+(?:[A-Z][a-z]+(?:\s+[A-Z][a-z]+)*)",
    ]
    .iter()
    .map(|pattern| Regex::new(pattern).expect("status pattern"))
    .collect()
});

/// An HTTP status named in an error message ("429 Too Many Requests",
/// "status: 503", "HTTP 401").
pub fn status_from_text(message: &str) -> Option<u16> {
    STATUS_MESSAGE_PATTERNS.iter().find_map(|pattern| {
        let code: u16 = pattern.captures(message)?.get(1)?.as_str().parse().ok()?;
        (100..=599).contains(&code).then_some(code)
    })
}

fn is_transient_error_text(text: &str) -> bool {
    SOCKET_CLOSED_UNEXPECTEDLY.is_match(text)
        || SOCKET_IS_CLOSED.is_match(text.trim())
        || STREAM_READ_ERROR.is_match(text)
        || PYTHON_HTTP2_STREAM_RESET.is_match(text)
        || PYTHON_HTTP_INCOMPLETE_CHUNK.is_match(text)
        || (TRANSIENT_ENVELOPE.is_match(text) && TRANSIENT_ENVELOPE_TRUNCATION.is_match(text))
        || TRANSIENT_TRANSPORT.is_match(text)
}

fn is_stale_responses_text(text: &str) -> bool {
    STALE_RESPONSE_ITEM.is_match(text)
        || (STALE_PREVIOUS_RESPONSE.is_match(text) && STALE_RESPONSE_DETAIL.is_match(text))
}

/// Every 4xx except the retryable 408 and 429.
fn is_terminal_client_error_status(status: Option<u16>) -> bool {
    status.is_some_and(|status| (400..500).contains(&status) && status != 408 && status != 429)
}

fn normalize_codex_policy_model(model: Option<&str>) -> Option<String> {
    let model = model?;
    let bare = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .trim()
        .to_lowercase();
    (!bare.is_empty() && bare.len() <= 256 && !bare.contains('\0')).then_some(bare)
}

fn is_codex_chatgpt_account_policy_text(
    text: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> bool {
    if provider != Some("openai-codex") {
        return false;
    }
    let denied = CODEX_CHATGPT_ACCOUNT_MODEL_POLICY
        .captures(text)
        .and_then(|captures| captures.get(1))
        .map(|denied| denied.as_str().trim().to_owned());
    let denied = normalize_codex_policy_model(denied.as_deref());
    denied.is_some() && denied == normalize_codex_policy_model(model)
}

fn is_anthropic_account_policy_text(
    text: &str,
    provider: Option<&str>,
    status: Option<u16>,
) -> bool {
    if provider.is_some_and(|provider| provider != "anthropic") {
        return false;
    }
    let status = status.or_else(|| status_from_text(text));
    if status.is_some_and(|status| status != 403) {
        return false;
    }
    ANTHROPIC_ACCOUNT_POLICY.is_match(text)
}

fn matches_strict_tools_rejection(message: &str, status: Option<u16>) -> bool {
    if status != Some(400) {
        return false;
    }
    if ANTHROPIC_STRICT_FIELD.is_match(message) && EXTRA_INPUTS_NOT_PERMITTED.is_match(message) {
        return true;
    }
    if STRUCTURED_OUTPUTS.is_match(message) && FEATURE_NOT_SUPPORTED.is_match(message) {
        return true;
    }
    if VERTEX_STRUCTURED_OUTPUTS_POLICY.is_match(message)
        || STRICT_TOOL_SCHEMA_REJECTION.is_match(message)
    {
        return true;
    }
    if !INVALID_REQUEST.is_match(message) {
        return false;
    }
    let grammar_too_large = GRAMMAR_TOO_LARGE.is_match(message) && TOO_LARGE.is_match(message);
    let schema_too_complex =
        SCHEMA.is_match(message) && TOO_COMPLEX.is_match(message) && COMPIL.is_match(message);
    grammar_too_large || schema_too_complex
}

fn matches_fast_mode_unsupported(message: &str, status: Option<u16>) -> bool {
    match status {
        Some(400) => {
            INVALID_REQUEST.is_match(message)
                && FAST_MODE_SPEED_PARAM.is_match(message)
                && FAST_MODE_NOT_SUPPORTED.is_match(message)
        }
        Some(429) => {
            FAST_MODE_RATE_LIMIT.is_match(message) && FAST_MODE_ENTITLEMENT.is_match(message)
        }
        _ => false,
    }
}

fn matches_cache_control_rejection(message: &str, status: Option<u16>) -> bool {
    status == Some(400)
        && CACHE_CONTROL_FIELD.is_match(message)
        && !CACHE_CONTROL_EMPTY_TEXT.is_match(message)
        && (CACHE_CONTROL_REJECTION.is_match(message)
            || CACHE_CONTROL_MEMBER_REFUSAL.is_match(message))
}

/// Whether an OAuth refresh failure means the grant is dead for good.
pub fn is_oauth_expiry(message: &str) -> bool {
    OAUTH_DEFINITIVE_FAILURE.is_match(message)
        || (OAUTH_HTTP_AUTH.is_match(message) && !OAUTH_TRANSIENT_FAILURE.is_match(message))
}

/// The facts a classification looks at.
#[derive(Clone, Copy, Debug, Default)]
pub struct ErrorFacts<'a> {
    /// The protocol id (`openai-responses`, …).
    pub api: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
    pub message: Option<&'a str>,
    pub status: Option<u16>,
}

/// omp `classifyText`.
fn classify_text(facts: &ErrorFacts<'_>, prior_token_overflow_evidence: bool) -> u32 {
    let mut kinds = 0;
    let status = facts.status;
    if let Some(message) = facts.message.filter(|message| !message.is_empty()) {
        let status_clean = status.or_else(|| status_from_text(message));
        if matches_overflow_text(message) && !is_usage_limit_status(status_clean) {
            kinds |= Flag::CONTEXT_OVERFLOW;
        }
        if matches_payload_rejection_text(message) {
            kinds |= Flag::PAYLOAD_REJECTED;
        }
        if MALFORMED_FUNCTION_CALL.is_match(message) {
            kinds |= Flag::MALFORMED_FUNCTION_CALL;
        }
        if PROVIDER_FINISH_ERROR.is_match(message) {
            kinds |= Flag::PROVIDER_FINISH_ERROR;
        }
        if EMPTY_RESPONSE.is_match(message) {
            kinds |= Flag::EMPTY_RESPONSE | Flag::TRANSIENT;
        }
        if MALFORMED_RESPONSE_FINISH.is_match(message) {
            kinds |= Flag::TRANSIENT;
        }
        if CONTENT_FILTER.is_match(message) {
            kinds |= Flag::CONTENT_BLOCKED;
        }
        if ACCOUNT_POLICY.is_match(message)
            || is_codex_chatgpt_account_policy_text(message, facts.provider, facts.model)
            || (facts.provider == Some("cursor")
                && CURSOR_PLAN_POLICY_MARKER.is_match(message)
                && CURSOR_PLAN_POLICY.is_match(message))
        {
            kinds |= Flag::ACCOUNT_POLICY | Flag::CONTENT_BLOCKED;
        }
        if is_anthropic_account_policy_text(message, facts.provider, status_clean) {
            kinds |= Flag::ACCOUNT_POLICY;
        }
        if AUTH_FAILURE.is_match(message) {
            kinds |= Flag::AUTH_FAILED;
        }
        let opaque = is_opaque_status_body(message);
        let reason = parse_rate_limit_reason(message);
        let billing_402 = status_clean == Some(402) && is_402_billing_cap_body(Some(message));
        let concurrency_excluded =
            reason == RateLimitReason::ConcurrentLimit && status_clean != Some(402);
        if !concurrency_excluded
            && (billing_402
                || matches_usage_limit_text(message)
                || (matches!(status_clean, Some(403) | None)
                    && is_account_scoped_cap_text(message))
                || (is_usage_limit_status(status_clean)
                    && (opaque || reason == RateLimitReason::QuotaExhausted)))
        {
            kinds |= Flag::USAGE_LIMIT;
        }
        if !is_terminal_client_error_status(status_clean) {
            if TIMEOUT_PATTERN.is_match(message) {
                kinds |= Flag::TRANSIENT | Flag::TIMEOUT;
            } else if is_transient_error_text(message) {
                kinds |= Flag::TRANSIENT;
            }
            if STREAM_PARSE_DIAGNOSTIC.is_match(message)
                || STREAM_DROP.is_match(message)
                || CODEX_HTTP_BODY_READ_ERROR.is_match(message)
            {
                kinds |= Flag::TRANSIENT;
            }
        }
        if reason == RateLimitReason::ConcurrentLimit {
            kinds |= Flag::TRANSIENT;
        }
        if matches!(
            facts.api,
            Some("openai-responses") | Some("openai-codex-responses")
        ) && is_stale_responses_text(message)
        {
            kinds |= Flag::STALE_RESPONSES_ITEM;
        }
        if facts.api == Some("openai-codex-responses")
            && message.contains("code=unsupported_native_inflight_message")
        {
            kinds |= Flag::TRANSIENT;
        }
        if status_clean == Some(400)
            && (GENERATION_NAN.is_match(message) || ALIYUN_MM_GATEWAY.is_match(message))
        {
            kinds |= Flag::TRANSIENT;
        }
        if matches_strict_tools_rejection(message, status_clean) {
            kinds |= Flag::GRAMMAR;
        }
        if matches_fast_mode_unsupported(message, status_clean) {
            kinds |= Flag::FAST_MODE_UNSUPPORTED;
        }
        if matches_cache_control_rejection(message, status_clean) {
            kinds |= Flag::CACHE_CONTROL_UNSUPPORTED;
        }
    }
    let status_evidence = status.or_else(|| facts.message.and_then(status_from_text));
    if status_evidence == Some(413)
        && !prior_token_overflow_evidence
        && !facts
            .message
            .is_some_and(has_token_context_overflow_evidence)
    {
        kinds |= Flag::PAYLOAD_REJECTED;
    }
    if status_evidence == Some(402) && facts.message.is_none_or(is_opaque_status_body) {
        kinds |= Flag::USAGE_LIMIT;
    }
    if kinds != 0 {
        return create(kinds);
    }
    match status_evidence {
        Some(401 | 403) => create(Flag::AUTH_FAILED),
        Some(status) => u32::from(status),
        None => 0,
    }
}

/// Classify a failed turn from its message and status (omp `classifyMessage`).
/// `existing` is an earlier classification of the same failure, if any.
pub fn classify_message(facts: &ErrorFacts<'_>, existing: Option<u32>) -> u32 {
    let current_status = facts.status.or_else(|| existing.and_then(status_from_id));
    let existing_overflow_only = existing
        .is_some_and(|id| is(id, Flag::CONTEXT_OVERFLOW) && !is(id, Flag::PAYLOAD_REJECTED));
    let facts = ErrorFacts {
        status: current_status,
        ..*facts
    };
    let text_id = classify_text(&facts, existing_overflow_only);
    let mut kinds = (existing.unwrap_or(0) | text_id) & KIND_MASK;
    if current_status == Some(413)
        && facts
            .message
            .is_some_and(has_token_context_overflow_evidence)
        && text_id & Flag::PAYLOAD_REJECTED == 0
    {
        kinds &= !Flag::PAYLOAD_REJECTED;
    }
    if facts
        .message
        .is_some_and(|message| LLAMA_CPP_TOOL_CALL_PARSE.is_match(message))
    {
        // The local model emits the same malformed tool JSON on every replay.
        kinds &= !Flag::TRANSIENT;
    }
    if kinds != 0 {
        return create(kinds);
    }
    status_from_id(text_id)
        .or_else(|| existing.and_then(status_from_id))
        .or(current_status)
        .map(u32::from)
        .unwrap_or(0)
}

/// Classify an HTTP error response: the structured `code` arm omp applies to
/// `ProviderHttpError`, then the text rules.
pub fn classify_http(status: u16, code: Option<&str>, facts: &ErrorFacts<'_>) -> u32 {
    let message = facts.message.unwrap_or("");
    let mut kinds = 0;
    if code == Some("usage_limit_reached")
        || (code == Some("insufficient_quota") && !is_dashscope_token_limit_text(message))
        || (status == 402
            && (is_402_billing_cap_body(Some(message))
                || code.is_some_and(|code| {
                    !is_opaque_status_body(code) && is_402_billing_cap_body(Some(code))
                })))
    {
        kinds |= Flag::USAGE_LIMIT;
    }
    if matches!(code, Some("overloaded_error") | Some("rate_limit_error")) {
        kinds |= Flag::TRANSIENT;
    }
    if matches!(
        code,
        Some("oauth_not_allowed_for_organization") | Some("permission_error")
    ) || (status == 403 && ANTHROPIC_ACCOUNT_POLICY.is_match(message))
    {
        kinds |= Flag::ACCOUNT_POLICY;
    }
    if (status == 401 || status == 403)
        && !(status == 403 && parse_rate_limit_reason(message) == RateLimitReason::ConcurrentLimit)
    {
        kinds |= Flag::AUTH_FAILED;
    } else if status == 429 {
        if kinds & Flag::USAGE_LIMIT == 0 {
            kinds |= Flag::TRANSIENT;
        }
    } else if status >= 500 {
        kinds |= Flag::TRANSIENT;
    }
    let facts = ErrorFacts {
        status: Some(status),
        ..*facts
    };
    let text = classify_text(&facts, has_token_context_overflow_evidence(message));
    kinds |= text & KIND_MASK;
    let existing = if kinds != 0 {
        create(kinds)
    } else {
        u32::from(status)
    };
    classify_message(&facts, Some(existing))
}

/// Whether a turn ran out of context, by flag or by provider wording.
pub fn is_context_overflow(id: u32, message: Option<&str>, status: Option<u16>) -> bool {
    if is(id, Flag::CONTEXT_OVERFLOW) {
        return true;
    }
    let Some(message) = message.filter(|message| matches_overflow_text(message)) else {
        return false;
    };
    let status = status
        .or_else(|| status_from_id(id))
        .or_else(|| status_from_text(message));
    !is_usage_limit_status(status)
}

// ---- rate limits --------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateLimitReason {
    QuotaExhausted,
    InsufficientG1CreditsBalance,
    RateLimitExceeded,
    ConcurrentLimit,
    ModelCapacityExhausted,
    ServerError,
    Unknown,
}

re!(
    ACCOUNT_RATE_LIMIT,
    r"(?i)\baccount(?:'s)?\b[^\n]{0,80}\brate.?limit\b|\brate.?limit\b[^\n]{0,80}\baccount\b"
);
re!(INSUFFICIENT_BALANCE, r"(?i)insufficient.?balance");
re!(
    CREDITS_EXHAUSTED,
    r"(?i)\b(?:exceed\w*|insufficient|not enough)\b[^\n]{0,40}\bcredits?\b|\bcredits?\b[^\n]{0,40}\b(?:exhausted|depleted)\b"
);
re!(
    ANTHROPIC_CREDITS_REQUIRED,
    r"(?i)\busage credits are required\b|\bcredits_required\b"
);
re!(
    PREPAID_BALANCE_EXHAUSTED,
    r"(?i)\busage_pricing_required\b|\bprepaid balance\b[^\n]{0,40}\b(?:used up|exhausted|depleted)\b"
);
re!(SPEND_LIMIT, r"(?i)spend(?:ing)?[\s_-]?(?:limit|cap)\b");
re!(
    BUDGET_EXCEEDED,
    r"(?i)\bbudget(?:[\s_-]+has[\s_-]+been)?[\s_-]+exceeded\b"
);
re!(
    SUBSCRIPTION_CAP,
    r"(?i)\b(?:subscription|plan|membership)\b[^\n]{0,80}\b(?:rate.?limits?|quota|cap)\b|\b(?:rate.?limits?|quota|cap)\b[^\n]{0,80}\b(?:subscription|plan|membership)\b"
);
re!(
    TRANSIENT_INTERVAL_RATE_LIMIT,
    r"(?i)\bper\s+(?:second|minute)\b"
);
re!(
    OPENROUTER_DAILY_FREE_LIMIT,
    r"(?i)\bfree[-_ ]models[-_ ]per[-_ ]day\b"
);
re!(
    CLINE_PASS_QUOTA,
    r"(?i)clinepass limit|free limit reached on model"
);
re!(RESOURCE_EXHAUSTED, r"(?i)resource.?exhausted");
re!(
    CONCURRENT_LIMIT,
    r"(?i)\btoo many\s+concurren\w*\s+(?:requests?|invocations?)\b|\bconcurren\w*\b[^\n]{0,60}\b(?:limit|quota|exceed\w*|reach\w*)\b|\b(?:limit|quota|exceed\w*|reach\w*)\b[^\n]{0,60}\bconcurren\w*\b|\bconcurren[a-z]*[-_](?:[a-z]+[_-])*(?:limit|quota|exceed\w*|reach\w*)"
);
re!(
    ACCOUNT_SCOPED_403,
    r"(?i)\b(?:overall|account|organization|team|workspace)\b[^\n]{0,40}\b(?:message |request )?rate.?limit\b|\byour\b[^\n]{0,30}\b(?:limit )?will reset\b"
);
re!(
    CN_QUOTA_EXHAUSTED,
    r"(?:使用|用量).{0,30}?上限|(?:额度|配额)已?(?:用|耗)(?:完|尽)|限额.{0,30}重置|余额不足"
);
re!(
    CN_TRANSIENT_CAP,
    r"速率.{0,30}上限|频率.{0,30}上限|每分钟.{0,30}上限|并发.{0,30}上限|使用.{0,30}(?:速率|频率|每分钟|并发).{0,30}上限"
);
re!(
    CN_THROTTLE,
    r"速率(?:限制|过快)|频率(?:过高|过快)|过于频繁|稍后[重再]试"
);
re!(
    DASHSCOPE_TOKEN_LIMIT_DOC,
    r"(?i)error-code[^()\s]*#token-limit"
);
re!(
    DASHSCOPE_TOKEN_LIMIT_MESSAGE,
    r"(?i)\byou exceeded your current quota, please check your plan and billing details\b"
);
re!(
    TPM_RPM_THROTTLE,
    r"(?i)\b(?:tpm|rpm)\b[^\n]{0,40}\b(?:exhaust\w*|exceed\w*|limit\w*|throttl\w*|reach\w*)\b|\b(?:exhaust\w*|exceed\w*|limit\w*|throttl\w*|reach\w*)\b[^\n]{0,40}\b(?:tpm|rpm)\b|\bRateLimitExceeded\.(?:Endpoint)?(?:TPM|RPM)\w*"
);
re!(
    ZERO_ALLOWANCE,
    r"(?i)\bx-ratelimit-limit-[a-z0-9-]+:\s*0(?:[^\d.]|$)"
);
re!(
    ANTIGRAVITY_MODEL_QUOTA,
    r"(?i)\bexhausted your capacity on this model\b"
);
re!(
    USAGE_LIMIT_PATTERN,
    r"(?i)usage.?limit|usage_limit_reached|usage_not_included|limit_reached|quota.?(?:exceeded|reached|insufficient)|额度不足|额度耗尽|resource.?exhausted|exhausted your capacity|quota will reset|insufficient.?(?:balance|quota)|balance.?exhausted|run out of credits|out of credits|out of (?:extra )?usage|spending[- _]?limit|personal-team-blocked|clinepass limit|free limit reached on model|access_terminated_error"
);
re!(
    STATUS_402_QUOTA,
    r"(?i)\b(?:payment(?:\s+is)?[-_.\s]*required|deactivated_workspace|insufficient.?(?:balance|credits?|account.?funds)|requires?\s+more\s+credits|billing[-_.\s]*(?:verification|error|issue)|can only afford)\b"
);
re!(
    BILLING_ERROR_CODE,
    r"(?i)^billing_(?:error|not_configured)$"
);
re!(
    BILLING_ERROR_FIELD,
    r"(?i)\b(?:type|code|param)=billing_(?:error|not_configured)(?:[\s)]|$)"
);
re!(
    OUT_OF_CREDIT,
    r"(?i)\bout of credit|\badd (?:more )?credit|\btop ?up\b"
);
re!(IN_FLIGHT_CREDIT_RESERVATION, r"(?i)\bin-flight requests\b");
re!(INSUFFICIENT_QUOTA_WORD, r"(?i)\binsufficient_quota\b");
re!(OPAQUE_STATUS_DIGITS, r"\b(?:429|402)\b");
re!(
    OPAQUE_FRAMING_WORDS,
    r"(?i)\b(?:http|https|status|error|code|response|message)\b"
);
re!(OPAQUE_NO_BODY, r"(?i)\(?\bno body\b\)?");
re!(OPAQUE_INFORMATIVE, r"(?i)[a-z\d]{3,}");
re!(QUOTA_ZERO, r"^\s*0+(?:\.0+)?\s*$");

const LONG_RATE_LIMIT_DELAY_MS: u64 = 5 * 60 * 1000;

/// The JSON object embedded in an error message, if any.
pub fn parse_json_body(message: &str) -> Option<Map<String, Value>> {
    let start = message.find('{')?;
    let end = message.rfind('}')?;
    if end < start {
        return None;
    }
    match serde_json::from_str(&message[start..=end]) {
        Ok(Value::Object(object)) => Some(object),
        _ => None,
    }
}

/// Structured Google `RESOURCE_EXHAUSTED` bodies decide before any wording.
fn parse_google_rpc_rate_limit_reason(message: &str) -> Option<RateLimitReason> {
    let body = parse_json_body(message)?;
    let error = body.get("error")?.as_object()?;
    let status = error.get("status")?.as_str()?;
    if !status.trim().eq_ignore_ascii_case("RESOURCE_EXHAUSTED") {
        return None;
    }
    let details = error.get("details")?.as_array()?;
    let mut saw_generic_rate_limit = false;
    for detail in details.iter().filter_map(Value::as_object) {
        if detail.get("@type").and_then(Value::as_str)
            != Some("type.googleapis.com/google.rpc.ErrorInfo")
        {
            continue;
        }
        let Some(reason) = detail.get("reason").and_then(Value::as_str) else {
            continue;
        };
        match reason.trim().to_uppercase().as_str() {
            "MODEL_CAPACITY_EXHAUSTED" | "MODEL_CAPACITY_EXCEEDED" => {
                return Some(RateLimitReason::ModelCapacityExhausted);
            }
            "QUOTA_EXHAUSTED" => return Some(RateLimitReason::QuotaExhausted),
            "INSUFFICIENT_G1_CREDITS_BALANCE" => {
                return Some(RateLimitReason::InsufficientG1CreditsBalance);
            }
            "RATE_LIMIT_EXCEEDED" => {
                let error_message = error.get("message").and_then(Value::as_str).unwrap_or("");
                if ANTIGRAVITY_MODEL_QUOTA.is_match(error_message)
                    || ANTIGRAVITY_MODEL_QUOTA.is_match(message)
                {
                    return Some(RateLimitReason::QuotaExhausted);
                }
                saw_generic_rate_limit = true;
            }
            _ => {}
        }
    }
    let mut saw_short_window = false;
    for detail in details.iter().filter_map(Value::as_object) {
        if detail.get("@type").and_then(Value::as_str)
            != Some("type.googleapis.com/google.rpc.QuotaFailure")
        {
            continue;
        }
        let violations = detail.get("violations").and_then(Value::as_array);
        for violation in violations
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
        {
            let quota_value = match violation.get("quotaValue") {
                Some(Value::String(value)) => Some(value.clone()),
                Some(Value::Number(value)) => Some(value.to_string()),
                _ => None,
            };
            if quota_value.is_some_and(|value| QUOTA_ZERO.is_match(&value)) {
                return Some(RateLimitReason::QuotaExhausted);
            }
            let field = |key: &str| {
                violation
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase()
            };
            let combined = format!("{} {}", field("quotaId"), field("quotaMetric"));
            if ["perday", "daily", "per_day"]
                .iter()
                .any(|marker| combined.contains(marker))
            {
                return Some(RateLimitReason::QuotaExhausted);
            }
            if [
                "perminute",
                "per_minute",
                "persecond",
                "per_second",
                "per100seconds",
                "per_100_seconds",
            ]
            .iter()
            .any(|marker| combined.contains(marker))
            {
                saw_short_window = true;
            }
        }
    }
    let by_delay = |delay: Option<u64>| {
        if delay.is_some_and(|delay| delay >= LONG_RATE_LIMIT_DELAY_MS) {
            RateLimitReason::QuotaExhausted
        } else {
            RateLimitReason::RateLimitExceeded
        }
    };
    if saw_short_window || saw_generic_rate_limit {
        return Some(by_delay(extract_retry_hint(None, Some(message), None)));
    }
    let has_retry_info = details.iter().filter_map(Value::as_object).any(|detail| {
        detail.get("@type").and_then(Value::as_str)
            == Some("type.googleapis.com/google.rpc.RetryInfo")
    });
    if has_retry_info && let Some(delay) = extract_retry_hint(None, Some(message), None) {
        return Some(by_delay(Some(delay)));
    }
    None
}

fn is_quota_exhausted_reason(reason: RateLimitReason) -> bool {
    matches!(
        reason,
        RateLimitReason::QuotaExhausted | RateLimitReason::InsufficientG1CreditsBalance
    )
}

/// DashScope/Bailian's per-minute token throttle, worded like a billing error.
pub fn is_dashscope_token_limit_text(message: &str) -> bool {
    DASHSCOPE_TOKEN_LIMIT_DOC.is_match(message) && DASHSCOPE_TOKEN_LIMIT_MESSAGE.is_match(message)
}

fn matches_subscription_cap_text(message: &str) -> bool {
    SUBSCRIPTION_CAP.is_match(message) && !TRANSIENT_INTERVAL_RATE_LIMIT.is_match(message)
}

/// Why a provider said no (omp `parseRateLimitReason`).
pub fn parse_rate_limit_reason(message: &str) -> RateLimitReason {
    if let Some(reason) = parse_google_rpc_rate_limit_reason(message) {
        return reason;
    }
    let lower_with_status = message.to_lowercase();
    let lower = RESOURCE_EXHAUSTED.replace_all(&lower_with_status, "");
    let has_resource_exhausted_status = lower != lower_with_status;
    let lower = lower.as_ref();
    if lower.contains("quota will reset")
        || lower.contains("exhausted your capacity")
        || ZERO_ALLOWANCE.is_match(message)
    {
        return RateLimitReason::QuotaExhausted;
    }
    if CN_QUOTA_EXHAUSTED.is_match(message) && !CN_TRANSIENT_CAP.is_match(message) {
        return RateLimitReason::QuotaExhausted;
    }
    if is_dashscope_token_limit_text(message) {
        return RateLimitReason::RateLimitExceeded;
    }
    if CONCURRENT_LIMIT.is_match(message) {
        return RateLimitReason::ConcurrentLimit;
    }
    if ["capacity", "overloaded", "529", "503"]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return RateLimitReason::ModelCapacityExhausted;
    }
    if ACCOUNT_RATE_LIMIT.is_match(message)
        || SPEND_LIMIT.is_match(message)
        || BUDGET_EXCEEDED.is_match(message)
        || matches_subscription_cap_text(message)
        || OPENROUTER_DAILY_FREE_LIMIT.is_match(message)
        || CLINE_PASS_QUOTA.is_match(message)
        || ANTHROPIC_CREDITS_REQUIRED.is_match(message)
        || PREPAID_BALANCE_EXHAUSTED.is_match(message)
    {
        return RateLimitReason::QuotaExhausted;
    }
    if ["per minute", "rate limit", "too many requests", "presque"]
        .iter()
        .any(|marker| lower.contains(marker))
        || TPM_RPM_THROTTLE.is_match(message)
    {
        return RateLimitReason::RateLimitExceeded;
    }
    if [
        "exhausted",
        "quota",
        "usage limit",
        "run out of credits",
        "out of credits",
        "spending-limit",
        "spending limit",
        "access_terminated_error",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
        || INSUFFICIENT_BALANCE.is_match(message)
        || CREDITS_EXHAUSTED.is_match(message)
    {
        return RateLimitReason::QuotaExhausted;
    }
    if ["500", "internal error", "internal server error"]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return RateLimitReason::ServerError;
    }
    if has_resource_exhausted_status {
        return RateLimitReason::ModelCapacityExhausted;
    }
    RateLimitReason::Unknown
}

/// Backoff for a rate-limit reason (omp `calculateRateLimitBackoffMs`).
/// Capacity waits carry ±15 s of jitter so callers do not stampede.
pub fn rate_limit_backoff_ms(reason: RateLimitReason) -> u64 {
    match reason {
        RateLimitReason::QuotaExhausted
        | RateLimitReason::InsufficientG1CreditsBalance
        | RateLimitReason::Unknown => 30 * 60 * 1000,
        RateLimitReason::RateLimitExceeded => 30 * 1000,
        RateLimitReason::ConcurrentLimit => 5 * 1000,
        RateLimitReason::ModelCapacityExhausted => {
            let jitter = now_ms().unsigned_abs() % 30_000;
            45_000 + jitter
        }
        RateLimitReason::ServerError => 20 * 1000,
    }
}

/// 429 and 402 are account caps when nothing else is known.
pub fn is_usage_limit_status(status: Option<u16>) -> bool {
    matches!(status, Some(429 | 402))
}

/// A body that says nothing beyond its status.
pub fn is_opaque_status_body(message: &str) -> bool {
    let cleaned = OPAQUE_STATUS_DIGITS.replace_all(message, "");
    let cleaned = OPAQUE_FRAMING_WORDS.replace_all(&cleaned, "");
    let cleaned = OPAQUE_NO_BODY.replace_all(&cleaned, "");
    !OPAQUE_INFORMATIVE.is_match(&cleaned)
        && !CN_QUOTA_EXHAUSTED.is_match(&cleaned)
        && !CN_TRANSIENT_CAP.is_match(&cleaned)
        && !CN_THROTTLE.is_match(&cleaned)
}

fn is_402_billing_cap_body(message: Option<&str>) -> bool {
    let Some(message) = message else {
        return true;
    };
    if is_opaque_status_body(message)
        || BILLING_ERROR_CODE.is_match(message)
        || BILLING_ERROR_FIELD.is_match(message)
    {
        return true;
    }
    if let Some(body) = parse_json_body(message) {
        let error = body
            .get("error")
            .and_then(Value::as_object)
            .unwrap_or(&body);
        if ["type", "code", "param"].iter().any(|key| {
            error
                .get(*key)
                .and_then(Value::as_str)
                .is_some_and(|value| BILLING_ERROR_CODE.is_match(value))
        }) {
            return true;
        }
    }
    if STATUS_402_QUOTA.is_match(message) {
        return true;
    }
    let reason = parse_rate_limit_reason(message);
    is_quota_exhausted_reason(reason) || reason == RateLimitReason::ConcurrentLimit
}

/// Usage/quota wording that warrants switching credentials.
pub fn matches_usage_limit_text(message: &str) -> bool {
    if let Some(reason) = parse_google_rpc_rate_limit_reason(message) {
        return is_quota_exhausted_reason(reason);
    }
    if is_dashscope_token_limit_text(message) {
        return false;
    }
    if TPM_RPM_THROTTLE.is_match(message)
        && parse_rate_limit_reason(message) == RateLimitReason::RateLimitExceeded
    {
        return false;
    }
    USAGE_LIMIT_PATTERN.is_match(message)
        || ANTHROPIC_CREDITS_REQUIRED.is_match(message)
        || PREPAID_BALANCE_EXHAUSTED.is_match(message)
        || CREDITS_EXHAUSTED.is_match(message)
        || (CN_QUOTA_EXHAUSTED.is_match(message) && !CN_TRANSIENT_CAP.is_match(message))
        || BUDGET_EXCEEDED.is_match(message)
        || SPEND_LIMIT.is_match(message)
        || ACCOUNT_RATE_LIMIT.is_match(message)
        || matches_subscription_cap_text(message)
        || OPENROUTER_DAILY_FREE_LIMIT.is_match(message)
        || ZERO_ALLOWANCE.is_match(message)
}

/// Account caps delivered on a 403 ("Your limit will reset in …").
pub fn is_account_scoped_cap_text(message: &str) -> bool {
    ACCOUNT_SCOPED_403.is_match(message)
}

/// Whether a failure should burn this credential and move to another
/// (omp `isUsageLimitOutcome`).
pub fn is_usage_limit_outcome(status: Option<u16>, message: Option<&str>) -> bool {
    if let Some(reason) = message.and_then(parse_google_rpc_rate_limit_reason) {
        return is_quota_exhausted_reason(reason);
    }
    if message
        .is_some_and(|message| parse_rate_limit_reason(message) == RateLimitReason::ConcurrentLimit)
        && status != Some(402)
    {
        return false;
    }
    if message.is_some_and(matches_usage_limit_text) {
        return true;
    }
    if matches!(status, Some(403) | None) && message.is_some_and(is_account_scoped_cap_text) {
        return true;
    }
    if status == Some(402) && is_402_billing_cap_body(message) {
        return true;
    }
    if !is_usage_limit_status(status) {
        return false;
    }
    match message {
        None => true,
        Some(message) if is_opaque_status_body(message) => true,
        Some(message) => is_quota_exhausted_reason(parse_rate_limit_reason(message)),
    }
}

/// A cap that only money or a plan change clears; waiting never does.
pub fn is_billing_cap_usage_limit(status: Option<u16>, message: Option<&str>) -> bool {
    let Some(message) = message else {
        return false;
    };
    let reason = parse_rate_limit_reason(message);
    if reason == RateLimitReason::ConcurrentLimit && status != Some(402) {
        return false;
    }
    if is_dashscope_token_limit_text(message) || IN_FLIGHT_CREDIT_RESERVATION.is_match(message) {
        return false;
    }
    if status == Some(402) {
        return is_402_billing_cap_body(Some(message));
    }
    reason == RateLimitReason::InsufficientG1CreditsBalance
        || OUT_OF_CREDIT.is_match(message)
        || INSUFFICIENT_BALANCE.is_match(message)
        || CREDITS_EXHAUSTED.is_match(message)
        || PREPAID_BALANCE_EXHAUSTED.is_match(message)
        || SPEND_LIMIT.is_match(message)
        || ANTHROPIC_CREDITS_REQUIRED.is_match(message)
        || INSUFFICIENT_QUOTA_WORD.is_match(message)
        || ZERO_ALLOWANCE.is_match(message)
}

/// The suffix omp appends to a 429 whose `x-ratelimit-limit-*` header is 0.
pub fn format_zero_allowance_notice(header: &str) -> String {
    format!(
        "({header}: 0 — this plan grants no allowance for the model; switch models or upgrade the plan)"
    )
}

/// The first `x-ratelimit-limit-*` header reporting a zero allowance.
pub fn zero_rate_limit_header(headers: &HeaderMap) -> Option<String> {
    headers.iter().find_map(|(name, value)| {
        (name.as_str().starts_with("x-ratelimit-limit-")
            && value.to_str().is_ok_and(|value| value.trim() == "0"))
        .then(|| name.as_str().to_owned())
    })
}

// ---- retry-after ------------------------------------------------------------------

const RETRY_AFTER_HINT: &str = "retry-after-ms=";

/// The longest wait any rate-limit header asks for (omp
/// `getRetryAfterMsFromHeaders`).
pub fn retry_after_ms_from_headers(headers: &HeaderMap) -> Option<u64> {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let now = now_ms();
    [
        header("retry-after-ms").and_then(parse_positive_ms),
        header("retry-after").and_then(|value| parse_retry_after(value, now)),
        header("x-ratelimit-reset-ms").and_then(|value| parse_reset(value, false, now)),
        header("x-ratelimit-reset").and_then(|value| parse_reset(value, true, now)),
    ]
    .into_iter()
    .flatten()
    .max()
}

fn parse_positive_ms(value: &str) -> Option<u64> {
    let ms: f64 = value.trim().parse().ok()?;
    (ms.is_finite() && ms > 0.0).then(|| ms.ceil() as u64)
}

fn parse_retry_after(value: &str, now: i64) -> Option<u64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(seconds) = trimmed.parse::<f64>() {
        return (seconds.is_finite() && seconds > 0.0).then(|| (seconds * 1000.0).ceil() as u64);
    }
    let at = parse_date_ms(trimmed)?;
    (at > now).then(|| (at - now) as u64)
}

fn parse_reset(value: &str, seconds_unit: bool, now: i64) -> Option<u64> {
    let numeric: f64 = value.parse().ok()?;
    if !numeric.is_finite() || numeric <= 0.0 {
        return None;
    }
    let target = if numeric > 1e12 {
        numeric
    } else if numeric > 1e9 {
        numeric * 1000.0
    } else {
        let scale = if seconds_unit { 1000.0 } else { 1.0 };
        return Some((numeric * scale).ceil() as u64);
    };
    (target > now as f64).then(|| (target - now as f64).ceil() as u64)
}

/// The answering server's clock, from its `Date` header: instants a server
/// names are measured against it, since this computer's may be off.
pub fn server_time_ms(headers: &HeaderMap) -> Option<i64> {
    parse_date_ms(headers.get("date")?.to_str().ok()?.trim())
}

/// [`server_time_ms`], or this computer's clock when the answer has no date.
pub(crate) fn server_now_ms(headers: &HeaderMap) -> i64 {
    server_time_ms(headers).unwrap_or_else(now_ms)
}

/// `message` with a wait of `ms` that [`extract_retry_hint`] reads back.
pub(crate) fn with_retry_after(message: String, ms: u64) -> String {
    format!("{message} {RETRY_AFTER_HINT}{ms}")
}

/// Appends ` retry-after-ms=N` from the response headers, once.
pub fn append_retry_after_hint(message: &str, headers: &HeaderMap) -> String {
    if message.contains(RETRY_AFTER_HINT) {
        return message.to_owned();
    }
    match retry_after_ms_from_headers(headers) {
        Some(ms) => format!("{message} {RETRY_AFTER_HINT}{ms}"),
        None => message.to_owned(),
    }
}

re!(
    GOOGLE_RPC_RESET_DELAY,
    r#"(?i)"quotaResetDelay"\s*:\s*"((?:(\d+(?:\.\d+)?)h)?(?:(\d+(?:\.\d+)?)m)?(?:(\d+(?:\.\d+)?)(ms|s))?)""#
);
re!(
    QUOTA_RESET,
    r"(?i)(?:reset after|resets?\s+in)\s*(?:(\d+)h)?(?:(\d+)m)?(\d+(?:\.\d+)?)(ms|s)\b"
);
re!(PLEASE_RETRY, r"(?i)Please retry in ([0-9.]+)(ms|s)");
re!(
    RETRY_DELAY_FIELD,
    r#"(?i)"retryDelay":\s*"([0-9.]+)(ms|s)""#
);
re!(
    TRY_AGAIN,
    r"(?i)try again (?:in|after)\s+~?\s*([0-9.]+)\s*(ms|seconds?|secs?|s|minutes?|mins?|m|hours?|hrs?|h)\b"
);
// OpenAI and Groq write a longer wait in several units: 7m12s, 1h2m24.2s.
re!(
    TRY_AGAIN_COMPOUND,
    r"(?i)try again (?:in|after)\s+~?\s*((?:\d+(?:\.\d+)?(?:ms|[dhms])){2,})"
);
re!(DURATION_PART, r"(?i)(\d+(?:\.\d+)?)(ms|[dhms])");
re!(
    WILL_RESET_IN,
    r"(?i)(?:will\s+)?resets?\s+in\s+~?\s*([0-9.]+)\s*(ms|sec|s|minutes?|mins?|m|hours?|hrs?|h|days?|d)\b"
);
re!(
    RESET_IN_HR_MIN,
    r"(?i)resets?\s+in\s+~?\s*(\d+(?:\.\d+)?)\s*hr\s*(\d+(?:\.\d+)?)\s*min\b"
);
re!(
    WILL_RESET_AT,
    r#"(?i)\bresets?(?:[ _](?:at|on))?["':=]*\s*["']?([0-9]{4}-[0-9]{2}-[0-9]{2}[ T][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:?[0-9]{2})?)"#
);
// Anthropic's spend limits.
re!(
    REGAIN_ACCESS,
    r"(?i)regain access on\s+([0-9]{4}-[0-9]{2}-[0-9]{2})\s+at\s+([0-9]{2}:[0-9]{2})\s+UTC"
);
re!(
    CN_RESET_AT,
    r"将在\s*([0-9]{4}-[0-9]{2}-[0-9]{2}\s+[0-9]{2}:[0-9]{2}:[0-9]{2})\s*重置"
);
re!(
    GOOGLE_RPC_RESET_TIMESTAMP,
    r#"(?i)"quotaResetTimeStamp":\s*"([0-9]{4}-[0-9]{2}-[0-9]{2}[ T][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?Z)""#
);
re!(
    RETRY_AFTER_MS_BODY,
    r"(?i)\bretry-after-ms\s*[:=]\s*([0-9]+)\b"
);
re!(RETRY_AFTER_BODY, r"(?i)retry-after\s*[:=]\s*([^\s,;]+)");
re!(RESET_MS_BODY, r"(?i)x-ratelimit-reset-ms\s*[:=]\s*(\d+)");
re!(RESET_BODY, r"(?i)x-ratelimit-reset\s*[:=]\s*(\d+)");
re!(HAS_OFFSET, r"(?i)(?:Z|[+-][0-9]{2}:?[0-9]{2})$");

fn unit_to_ms(unit: &str) -> Option<f64> {
    Some(match unit.to_lowercase().as_str() {
        "ms" => 1.0,
        "s" | "sec" | "secs" | "second" | "seconds" => 1000.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_000.0,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000.0,
        "d" | "day" | "days" => 86_400_000.0,
        _ => return None,
    })
}

/// Server-suggested wait in ms, from headers and/or an error body (omp
/// `extractRetryHint`). `Some(0)` means "retry now". `naive_offset`
/// (`+08:00`) reads timezone-less reset stamps as that zone's wall clock.
pub fn extract_retry_hint(
    headers: Option<&HeaderMap>,
    body: Option<&str>,
    naive_offset: Option<&str>,
) -> Option<u64> {
    let now = now_ms();
    if let Some(headers) = headers {
        let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        if let Some(ms) = header("retry-after-ms").and_then(|v| v.trim().parse::<f64>().ok())
            && ms.is_finite()
            && ms >= 0.0
        {
            return Some(ms as u64);
        }
        if let Some(value) = header("retry-after") {
            if let Ok(seconds) = value.trim().parse::<f64>()
                && seconds.is_finite()
            {
                return Some((seconds * 1000.0).max(0.0) as u64);
            }
            if let Some(at) = parse_date_ms(value.trim()) {
                return Some((at - now).max(0) as u64);
            }
        }
        if let Some(value) = header("x-ratelimit-reset-ms").and_then(|v| v.parse::<f64>().ok())
            && value.is_finite()
            && value > 0.0
        {
            if value <= 1e9 {
                return Some(value as u64);
            }
            let target = if value > 1e12 { value } else { value * 1000.0 };
            if target > now as f64 {
                return Some((target - now as f64) as u64);
            }
        }
        if let Some(seconds) = header("x-ratelimit-reset").and_then(|v| v.parse::<i64>().ok()) {
            let delta = seconds * 1000 - now;
            if delta > 0 {
                return Some(delta as u64);
            }
        }
        if let Some(seconds) = header("x-ratelimit-reset-after").and_then(|v| v.parse::<f64>().ok())
            && seconds.is_finite()
            && seconds > 0.0
        {
            return Some((seconds * 1000.0) as u64);
        }
    }
    let body = body?;
    let mut longest: Option<f64> = None;
    let mut longest_naive: Option<f64> = None;
    let mut retry_now = false;
    let consider = |ms: f64, longest: &mut Option<f64>| {
        if ms > 0.0 && longest.is_none_or(|current| ms > current) {
            *longest = Some(ms);
        }
    };
    let number = |captures: &regex::Captures<'_>, index: usize| -> f64 {
        captures
            .get(index)
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0.0)
    };

    let structured = GOOGLE_RPC_RESET_DELAY.captures(body).filter(|captures| {
        captures
            .get(1)
            .is_some_and(|whole| !whole.as_str().is_empty())
    });
    let has_structured = structured.is_some();
    if let Some(captures) = &structured {
        let unit = captures
            .get(5)
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default();
        let ms = (number(captures, 2) * 3_600_000.0
            + number(captures, 3) * 60_000.0
            + number(captures, 4) * if unit == "ms" { 1.0 } else { 1000.0 })
        .floor();
        if ms > 0.0 {
            consider(ms, &mut longest);
        } else {
            retry_now = true;
        }
    }
    if !has_structured && let Some(captures) = QUOTA_RESET.captures(body) {
        let seconds = number(&captures, 3);
        let unit = captures
            .get(4)
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default();
        let sub_minute = if unit == "ms" {
            seconds
        } else {
            seconds * 1000.0
        };
        let total = (number(&captures, 1) * 60.0 + number(&captures, 2)) * 60_000.0 + sub_minute;
        consider(total, &mut longest);
    }
    for pattern in [&*WILL_RESET_AT, &*CN_RESET_AT, &*GOOGLE_RPC_RESET_TIMESTAMP] {
        let Some(stamp) = pattern.captures(body).and_then(|c| c.get(1)) else {
            continue;
        };
        let normalized = stamp.as_str().replacen(' ', "T", 1);
        let has_offset = HAS_OFFSET.is_match(&normalized);
        let full = if has_offset {
            normalized.clone()
        } else {
            format!("{normalized}{}", naive_offset.unwrap_or("Z"))
        };
        if let Some(at) = parse_date_ms(&full).filter(|at| *at > now) {
            if has_offset || naive_offset.is_some() {
                consider((at - now) as f64, &mut longest);
            } else {
                consider((at - now) as f64, &mut longest_naive);
            }
        }
    }
    if let Some(at) = REGAIN_ACCESS
        .captures(body)
        .and_then(|c| parse_iso_ms(&format!("{}T{}:00Z", &c[1], &c[2])))
        .filter(|at| *at > now)
    {
        consider((at - now) as f64, &mut longest);
    }
    if let Some(wait) = TRY_AGAIN_COMPOUND.captures(body).and_then(|c| c.get(1)) {
        let total = DURATION_PART
            .captures_iter(wait.as_str())
            .filter_map(|part| Some(number(&part, 1) * unit_to_ms(&part[2])?))
            .sum();
        consider(total, &mut longest);
    }
    if !has_structured {
        if let Some(captures) = RESET_IN_HR_MIN.captures(body) {
            let (hours, minutes) = (number(&captures, 1), number(&captures, 2));
            if hours >= 0.0 && minutes > 0.0 {
                consider(hours * 3_600_000.0 + minutes * 60_000.0, &mut longest);
            }
        }
        if let Some(captures) = WILL_RESET_IN.captures(body) {
            let value = number(&captures, 1);
            if let Some(unit) = captures.get(2).and_then(|m| unit_to_ms(m.as_str()))
                && value > 0.0
            {
                consider(value * unit, &mut longest);
            }
        }
    }
    if let Some(captures) = RETRY_AFTER_MS_BODY.captures(body) {
        let ms = number(&captures, 1);
        if ms > 0.0 {
            consider(ms, &mut longest);
        } else {
            retry_now = true;
        }
    }
    for pattern in [&*PLEASE_RETRY, &*RETRY_DELAY_FIELD, &*TRY_AGAIN] {
        if let Some(captures) = pattern.captures(body) {
            let value = number(&captures, 1);
            if let Some(unit) = captures.get(2).and_then(|m| unit_to_ms(m.as_str()))
                && value > 0.0
            {
                consider(value * unit, &mut longest);
            }
        }
    }
    let mut consider_clamped = |ms: f64, longest: &mut Option<f64>| {
        if ms > 0.0 {
            consider(ms, longest);
        } else {
            retry_now = true;
        }
    };
    if let Some(value) = RETRY_AFTER_BODY.captures(body).and_then(|c| c.get(1)) {
        if let Ok(seconds) = value.as_str().parse::<f64>() {
            consider_clamped(seconds * 1000.0, &mut longest);
        } else if let Some(at) = parse_date_ms(value.as_str()) {
            consider_clamped((at - now) as f64, &mut longest);
        }
    }
    if let Some(reset) = RESET_MS_BODY.captures(body).map(|c| number(&c, 1)) {
        let delta = if reset > 1e12 {
            reset - now as f64
        } else {
            reset
        };
        consider_clamped(delta, &mut longest);
    }
    if let Some(reset) = RESET_BODY.captures(body).map(|c| number(&c, 1)) {
        let delta = if reset > 1e9 {
            reset * 1000.0 - now as f64
        } else {
            reset * 1000.0
        };
        consider_clamped(delta, &mut longest);
    }
    longest
        .or(longest_naive)
        .map(|ms| ms as u64)
        .or(retry_now.then_some(0))
}

/// Unix ms from an HTTP date or an ISO-8601 instant (`2026-09-01T09:44:51Z`,
/// optional fraction and offset).
fn parse_date_ms(value: &str) -> Option<i64> {
    if let Ok(time) = httpdate::parse_http_date(value) {
        let elapsed = time.duration_since(std::time::UNIX_EPOCH).ok()?;
        return Some(elapsed.as_millis() as i64);
    }
    parse_iso_ms(value)
}

re!(
    ISO_INSTANT,
    r"^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:?\d{2})?$"
);

pub(crate) fn parse_iso_ms(value: &str) -> Option<i64> {
    let captures = ISO_INSTANT.captures(value.trim())?;
    let field = |index: usize| -> Option<i64> { captures.get(index)?.as_str().parse().ok() };
    let (year, month, day) = (field(1)?, field(2)?, field(3)?);
    let (hour, minute, second) = (field(4)?, field(5)?, field(6)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let millis = captures
        .get(7)
        .map(|fraction| {
            let digits: String = fraction
                .as_str()
                .chars()
                .chain("000".chars())
                .take(3)
                .collect();
            digits.parse::<i64>().unwrap_or(0)
        })
        .unwrap_or(0);
    let offset_minutes = match captures.get(8).map(|m| m.as_str()) {
        None | Some("Z") | Some("z") => 0,
        Some(offset) => {
            let sign = if offset.starts_with('-') { -1 } else { 1 };
            let digits: String = offset[1..].chars().filter(char::is_ascii_digit).collect();
            let hours: i64 = digits.get(..2)?.parse().ok()?;
            let minutes: i64 = digits.get(2..4)?.parse().ok()?;
            sign * (hours * 60 + minutes)
        }
    };
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute - offset_minutes) * 60_000 + second * 1000 + millis)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_instants_parse() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso_ms("2026-09-01T09:44:51Z"),
            Some(1_788_255_891_000)
        );
        assert_eq!(
            parse_iso_ms("2026-09-01T17:44:51+08:00"),
            parse_iso_ms("2026-09-01T09:44:51Z")
        );
        assert_eq!(
            parse_iso_ms("2026-09-01T09:44:51.250Z"),
            Some(1_788_255_891_250)
        );
    }
}
