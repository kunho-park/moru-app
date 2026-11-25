//! One batch through the model: translate, then repair what the
//! deterministic checks reject (v1's `BatchTranslator`).
//!
//! Missing keys are asked again together; entries whose placeholders broke
//! are refined one by one with the checker's errors, up to `max_refine`
//! passes. A refine result is kept only when it improves the entry.

use indexmap::IndexMap;
use moru_core::validator::{check_protected, strip_invented_formatting};
use moru_llm::retry::{self, Flag};
use moru_llm::{AssistantMessage, StopReason};

use crate::job::{Pause, PauseReason, UsageTotals, now_ms};
use crate::model::{self, TranslationModel};
use crate::prompt::{self, Prompts, RefineInputs, TranslateInputs};

/// Why a model call gave no usable answer.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// The provider account is out of capacity; the job stops resumably.
    Quota(Pause),
    /// The server could not serve the call now (timeout, dropped connection,
    /// 429, 5xx): retry the same batch with less load, never split it.
    Transport {
        message: String,
        /// A throttling refusal, with the provider's wait when it gave one.
        rate_limited: bool,
        retry_after_ms: Option<u64>,
    },
    /// The model answered, but not in shape: split the batch and ask again.
    Output(String),
    Aborted,
}

/// Account-capacity phrases (v1 `_QUOTA_MARKERS`): only time or a top-up
/// clears these.
const QUOTA_MARKERS: [&str; 12] = [
    "insufficient_quota",
    "credit balance is too low",
    "insufficient credit",
    "insufficient balance",
    "insufficient_balance",
    "payment required",
    "perday",
    "per day",
    "per_day",
    "daily",
    "usage limit",
    "사용량 한도",
];

/// Throttling phrases (v1 `_RATE_MARKERS`): the window may reopen by itself.
const RATE_MARKERS: [&str; 6] = [
    "rate limit",
    "rate_limit",
    "too many requests",
    "resource_exhausted",
    "resource exhausted",
    "quota",
];

/// Statuses meaning "retry later", never "your request was wrong".
const TRANSPORT_STATUS: [u16; 8] = [408, 409, 425, 429, 500, 502, 503, 504];

/// How long to wait before trying the provider again: its own hint, else
/// moru-llm's backoff for the kind of limit it reported.
fn retry_after_ms(text: &str) -> Option<u64> {
    retry::extract_retry_hint(None, Some(text), None)
}

/// Sorts a failed call into quota, transport and output failures, the way
/// v1's `provider_limit` and `is_transport_error` did, with moru-llm's
/// classification for what LiteLLM's exception types used to say.
pub fn classify(message: &AssistantMessage) -> CallError {
    if message.stop_reason == StopReason::Aborted {
        return CallError::Aborted;
    }
    let text = message.error_message.clone().unwrap_or_default();
    let lower = text.to_lowercase();
    let status = message.error_status;
    let id = message.error_id.unwrap_or(0);
    if message.provider == "chatgpt"
        && text
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')'))
            .any(|field| field == "code=subscription_sharing_usage_limit_exceeded")
    {
        return CallError::Quota(Pause {
            reason: PauseReason::Quota,
            resume_at_ms: retry_after_ms(&text).map(|delay| now_ms().saturating_add(delay)),
            detail: text.chars().take(500).collect(),
        });
    }
    let quota = status == Some(402)
        || QUOTA_MARKERS.iter().any(|marker| lower.contains(marker))
        || retry::is_billing_cap_usage_limit(status, Some(&text));
    if quota {
        let wait = retry_after_ms(&text)
            .unwrap_or_else(|| retry::rate_limit_backoff_ms(retry::parse_rate_limit_reason(&text)));
        return CallError::Quota(Pause {
            reason: PauseReason::Quota,
            resume_at_ms: Some(now_ms() + wait),
            detail: text.chars().take(500).collect(),
        });
    }
    let rate_limited = status == Some(429)
        || retry::is(id, Flag::USAGE_LIMIT)
        || RATE_MARKERS.iter().any(|marker| lower.contains(marker));
    // An empty answer is the batch's problem, as it was in v1.
    let transient = !retry::is(id, Flag::EMPTY_RESPONSE)
        && (retry::is(id, Flag::TRANSIENT) || retry::is(id, Flag::TIMEOUT));
    if rate_limited || transient || status.is_some_and(|s| TRANSPORT_STATUS.contains(&s)) {
        return CallError::Transport {
            message: text.clone(),
            rate_limited,
            retry_after_ms: retry_after_ms(&text),
        };
    }
    CallError::Output(if text.is_empty() {
        "the model returned an error without a message".to_owned()
    } else {
        text
    })
}

/// Translations and the keys still failing, with their errors.
pub type BatchAnswer = (IndexMap<String, String>, IndexMap<String, Vec<String>>);

pub struct Translator<'a> {
    pub model: &'a dyn TranslationModel,
    pub model_id: &'a str,
    pub prompts: &'a Prompts,
    pub source_lang: &'a str,
    pub target_lang: &'a str,
    pub style: &'a str,
    pub max_refine: usize,
    pub session: &'a str,
    /// Every finished call's usage, before its answer is used.
    pub on_usage: &'a (dyn Fn(&UsageTotals) + Send + Sync),
}

impl Translator<'_> {
    async fn call(&self, messages: prompt::Messages) -> Result<String, CallError> {
        let request = model::request(self.model_id, &messages, self.session);
        let message = self.model.complete(&request).await;
        (self.on_usage)(&UsageTotals::of_call(&message.usage));
        if message.stop_reason == StopReason::Error || message.stop_reason == StopReason::Aborted {
            return Err(classify(&message));
        }
        Ok(message.text())
    }

    async fn translate(
        &self,
        context: &str,
        glossary: &str,
        entries: &IndexMap<String, String>,
    ) -> Result<IndexMap<String, String>, CallError> {
        let messages = self.prompts.translate(&TranslateInputs {
            source_lang: self.source_lang,
            target_lang: self.target_lang,
            context,
            glossary,
            style_directives: self.style,
            entries,
        });
        let answer = self.call(messages).await?;
        prompt::parse_translations(&answer).map_err(|error| CallError::Output(error.message))
    }

    async fn refine(
        &self,
        source: &str,
        bad: &str,
        errors: &str,
        glossary: &str,
    ) -> Result<String, CallError> {
        let messages = self.prompts.refine(&RefineInputs {
            source,
            bad_translation: bad,
            validation_errors: errors,
            glossary,
            target_lang: self.target_lang,
        });
        let answer = self.call(messages).await?;
        prompt::parse_fixed_translation(&answer).map_err(|error| CallError::Output(error.message))
    }

    /// Translate `entries`, then repair failures. Any call failing fails
    /// the whole batch, as one module call did in v1.
    pub async fn run(
        &self,
        context: &str,
        glossary: &str,
        entries: &IndexMap<String, String>,
    ) -> Result<BatchAnswer, CallError> {
        let answer = self.translate(context, glossary, entries).await?;
        let (mut translations, mut failed) = initial_state(entries, answer);
        for _ in 0..self.max_refine {
            if failed.is_empty() {
                break;
            }
            let mut still_failed: IndexMap<String, Vec<String>> = IndexMap::new();
            let missing: IndexMap<String, String> = failed
                .keys()
                .filter(|key| !translations.contains_key(*key))
                .map(|key| (key.clone(), entries[key].clone()))
                .collect();
            if !missing.is_empty() {
                let answer = self.translate(context, glossary, &missing).await?;
                let (retried, retry_failed) = initial_state(&missing, answer);
                translations.extend(retried);
                still_failed.extend(retry_failed);
            }
            for (key, errors) in failed.iter().filter(|(key, _)| !missing.contains_key(*key)) {
                let bad = translations.get(key).cloned().unwrap_or_default();
                let fixed = self
                    .refine(&entries[key], &bad, &errors.join("; "), glossary)
                    .await?;
                apply_fix(
                    entries,
                    &mut translations,
                    &mut still_failed,
                    key,
                    errors,
                    fixed,
                );
            }
            failed = still_failed;
        }
        Ok((translations, failed))
    }
}

/// Drop keys the model invented, strip formatting tokens it added, and
/// collect what the deterministic check rejects.
fn initial_state(
    entries: &IndexMap<String, String>,
    answer: IndexMap<String, String>,
) -> BatchAnswer {
    let translations: IndexMap<String, String> = answer
        .into_iter()
        .filter_map(|(key, value)| {
            let source = entries.get(&key)?;
            let value = strip_invented_formatting(source, &value);
            Some((key, value))
        })
        .collect();
    let failed = entries
        .iter()
        .filter_map(|(key, source)| {
            let errors = check_protected(source, translations.get(key).map(String::as_str));
            (!errors.is_empty()).then(|| (key.clone(), errors))
        })
        .collect();
    (translations, failed)
}

/// Keep a refine result only when it has fewer errors than before.
fn apply_fix(
    entries: &IndexMap<String, String>,
    translations: &mut IndexMap<String, String>,
    still_failed: &mut IndexMap<String, Vec<String>>,
    key: &str,
    errors: &[String],
    fixed: String,
) {
    let fixed = strip_invented_formatting(&entries[key], &fixed);
    let new_errors = check_protected(&entries[key], Some(&fixed));
    if new_errors.is_empty() || new_errors.len() < errors.len() {
        let value = if fixed.is_empty() {
            translations.get(key).cloned().unwrap_or_default()
        } else {
            fixed
        };
        translations.insert(key.to_owned(), value);
    }
    if !new_errors.is_empty() {
        still_failed.insert(key.to_owned(), new_errors);
    }
}

#[cfg(test)]
mod tests {
    use moru_llm::{AssistantMessage, Protocol, StopReason};

    use super::{CallError, classify};
    use crate::job::PauseReason;

    fn error(status: Option<u16>, text: &str) -> AssistantMessage {
        let mut message = AssistantMessage::new(Protocol::OpenAiCompletions, "p", "m");
        message.stop_reason = StopReason::Error;
        message.error_status = status;
        message.error_message = Some(text.to_owned());
        message
    }

    #[test]
    fn quota_pauses_with_a_resume_time() {
        let CallError::Quota(pause) = classify(&error(
            Some(429),
            "You exceeded your current quota: insufficient_quota",
        )) else {
            panic!("not a quota");
        };
        assert_eq!(pause.reason, PauseReason::Quota);
        assert!(pause.resume_at_ms.is_some());
        assert!(matches!(
            classify(&error(Some(402), "Payment Required")),
            CallError::Quota(_)
        ));
    }

    #[test]
    fn chatgpt_plan_limits_do_not_invent_a_reset_time() {
        let mut failure = error(Some(429), "code=subscription_sharing_usage_limit_exceeded");
        failure.provider = "chatgpt".into();
        let CallError::Quota(pause) = classify(&failure) else {
            panic!("a plan limit must pause the job")
        };
        assert_eq!(pause.reason, PauseReason::Quota);
        assert_eq!(pause.resume_at_ms, None);
    }

    #[test]
    fn throttling_and_server_errors_are_transport() {
        assert!(matches!(
            classify(&error(Some(429), "Too Many Requests")),
            CallError::Transport {
                rate_limited: true,
                ..
            }
        ));
        assert!(matches!(
            classify(&error(Some(503), "server busy, please try again.")),
            CallError::Transport {
                rate_limited: false,
                ..
            }
        ));
    }

    #[test]
    fn a_bad_request_is_the_batch_problem() {
        assert!(matches!(
            classify(&error(Some(400), "invalid request: max_tokens too large")),
            CallError::Output(_)
        ));
    }
}
