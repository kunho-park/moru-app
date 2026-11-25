use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use serde::ser::SerializeSeq;
use serde::{Serialize, Serializer};

use crate::WebError;

/// A maker/model name for public display, not a provider, URL or credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PublicModel(String);

impl PublicModel {
    /// Accepts public maker/model names and recognizes the app's known
    /// routing aliases; unknown custom endpoints should omit the model.
    pub fn new(raw: &str) -> Result<Self, WebError> {
        let invalid = || WebError::InvalidInput("expected a public maker/model name");
        let raw = raw.trim();
        if raw.len() > 128 || raw.contains("://") {
            return Err(invalid());
        }
        // OpenRouter prefixes the public maker and may append a routing
        // label such as `:free` or `:nitro`.
        let raw = raw
            .strip_prefix("openrouter/")
            .map(|model| model.split(':').next().unwrap_or(model))
            .unwrap_or(raw);
        let public = if let Some((maker, model)) = raw.split_once('/') {
            match maker {
                "openai-codex" | "openai-codex-device" => format!("openai/{model}"),
                "antigravity-cli" | "google-antigravity" | "google-gemini-cli" => {
                    format!("google/{model}")
                }
                "ollama" | "ollama-cloud" | "lm-studio" | "vllm" | "llama.cpp" | "litellm" => {
                    "open/local".to_owned()
                }
                _ => moru_core::lock::public_model(raw),
            }
        } else {
            moru_core::lock::public_model(raw)
        };
        let (maker, model) = public.split_once('/').ok_or_else(invalid)?;
        if public.len() > 100
            || !model
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            || !maker.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || !maker
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:+-".contains(&b))
            || matches!(
                maker,
                "codex" | "claude-code" | "gemini-cli" | "agy-cli" | "antigravity"
            )
            || redact(&public).as_ref() != public.as_str()
        {
            return Err(invalid());
        }
        Ok(Self(public))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn maker(&self) -> &str {
        self.0.split_once('/').expect("validated model name").0
    }
}

// This runs before the network boundary. The web service also masks reports
// before storage. No code in the client reads a log or environment for reports.
static REDACTIONS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}", "<email>"),
        (r"\b(?:sk|pk|rk)-(?:[A-Za-z0-9]+-)*[A-Za-z0-9_]{16,}\b", "<redacted>"),
        (r"\bAIza[0-9A-Za-z_-]{30,}\b|\bAKIA[0-9A-Z]{16}\b", "<redacted>"),
        (r"\bgh[pousr]_[A-Za-z0-9]{20,}\b|\bgithub_pat_[A-Za-z0-9_]{20,}\b|\bxox[abprs]-[A-Za-z0-9-]{10,}\b", "<redacted>"),
        (r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b", "<redacted>"),
        (r"(?i)\b(bearer|basic)\s+[a-z0-9._~+/=-]{12,}", "${1} <redacted>"),
        (r#"(?i)\b(api[_-]?key|access[_-]?key|secret|token|password|passwd|authorization|cookie)(["']?\s*[:=]\s*["']?)[^\s"',;&]+"#, "${1}${2}<redacted>"),
        (r#"/(?:home|Users)/[^/\\\s"'<>:]+"#, "~"),
        (r"/root(/|$)", "~${1}"),
        (r#"(?i)\b[A-Z]:[\\/]+(?:Users|Documents and Settings)[\\/]+[^\\/\s"'<>:]+"#, "~"),
    ]
    .into_iter()
    .map(|(pattern, replacement)| (Regex::new(pattern).expect("static redaction regex"), replacement))
    .collect()
});

static LONG_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Za-z0-9_-]{40,}\b").expect("static token regex"));

pub(crate) fn redact(text: &str) -> Cow<'_, str> {
    let mut redacted = Cow::Borrowed(text);
    for (pattern, replacement) in REDACTIONS.iter() {
        if let Cow::Owned(next) = pattern.replace_all(&redacted, *replacement) {
            redacted = Cow::Owned(next);
        }
    }
    let without_tokens = LONG_TOKEN.replace_all(&redacted, |captures: &regex::Captures<'_>| {
        let value = &captures[0];
        if value.bytes().any(|b| b.is_ascii_digit())
            && value.bytes().any(|b| b.is_ascii_alphabetic())
        {
            "<redacted>".to_owned()
        } else {
            value.to_owned()
        }
    });
    if let Cow::Owned(next) = without_tokens {
        return Cow::Owned(next);
    }
    redacted
}

pub(crate) fn text<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&redact(value))
}

pub(crate) fn optional_text<S: Serializer>(
    value: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => text(value, serializer),
        None => serializer.serialize_none(),
    }
}

pub(crate) fn text_list<S: Serializer>(
    values: &[String],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut seq = serializer.serialize_seq(Some(values.len()))?;
    for value in values {
        seq.serialize_element(redact(value).as_ref())?;
    }
    seq.end()
}
