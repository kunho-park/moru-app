//! One batch through the model: translate, then repair what the
//! deterministic checks reject (v1's `BatchTranslator`).
//!
//! Missing keys are asked again together; entries whose placeholders broke
//! are refined one by one with the checker's errors, up to `max_refine`
//! passes. A refine result is kept only when it improves the entry. In slow
//! mode a pass's calls go out at once, as one round of a remote batch. A
//! repair call that never went out because the job stopped admitting calls
//! ends the repairs: the answers so far are kept, the rest stay failing.

use std::sync::atomic::{AtomicU64, Ordering};

use indexmap::IndexMap;
use moru_core::validator::{check_protected, strip_invented_formatting};
use moru_llm::retry::{self, Flag};
use moru_llm::{AssistantMessage, StopReason};

use crate::job::{Pause, PauseReason, now_ms};
use crate::lane::{
    EventSink, LaneEvent, ReplySample, RequestSample, WorkerFailure, WorkerStage, WorkerStatus,
};
use crate::model::{self, TranslationModel};
use crate::prompt::{self, Prompts, RefineInputs, TranslateInputs};

/// Why a model call gave no usable answer.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// The provider account, or the job's budget, is out of capacity; the
    /// job stops resumably.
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
    if crate::budget::is_refusal(message) {
        return CallError::Quota(Pause {
            reason: PauseReason::Budget,
            resume_at_ms: None,
            detail: text,
        });
    }
    // Never sent: nothing goes through a model that would not connect until
    // its key or sign-in is back, as with a route that is down.
    if model::fallback::is_unconnected(message) {
        return CallError::Transport {
            message: text,
            rate_limited: false,
            retry_after_ms: None,
        };
    }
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

pub(crate) struct WorkerEvents<'a> {
    pub file: &'a str,
    pub ids: &'a AtomicU64,
    pub sink: EventSink<'a>,
    /// The batch's first request, which the term desk names its questions by.
    pub first: &'a std::sync::OnceLock<u64>,
}

const SAMPLE_COUNT: usize = 3;

fn preview(text: &str) -> String {
    match text.char_indices().nth(160) {
        Some((end, _)) => {
            let mut out = String::with_capacity(end + '…'.len_utf8());
            out.push_str(&text[..end]);
            out.push('…');
            out
        }
        None => text.to_owned(),
    }
}

/// One actual model request, not the enclosing batch (which can split or
/// make repair calls). Dropping its future on cancellation still closes it.
struct ActiveCall<'a> {
    delivery: Option<(EventSink<'a>, u64)>,
}

impl<'a> ActiveCall<'a> {
    fn start<'s>(
        events: Option<&WorkerEvents<'a>>,
        stage: WorkerStage,
        entries: usize,
        inputs: impl Iterator<Item = (&'s str, &'s str)>,
    ) -> Self {
        let delivery = events.map(|events| {
            let request_id = events.ids.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = events.first.set(request_id);
            let samples: Vec<_> = inputs
                .take(SAMPLE_COUNT)
                .map(|(key, source)| RequestSample {
                    key: preview(key),
                    source: preview(source),
                })
                .collect();
            (events.sink)(&LaneEvent::BatchStarted {
                request_id,
                file: events.file.to_owned(),
                key: samples
                    .first()
                    .map(|item| item.key.clone())
                    .unwrap_or_default(),
                entries,
                stage,
                samples,
            });
            (events.sink, request_id)
        });
        Self { delivery }
    }

    fn receive<T>(&mut self, result: Result<T, CallError>) -> Result<T, CallError> {
        result.inspect_err(|error| {
            let reason = match error {
                CallError::Quota(pause) if pause.reason == PauseReason::Budget => {
                    WorkerFailure::Budget
                }
                CallError::Quota(_) => WorkerFailure::Quota,
                CallError::Transport { .. } => WorkerFailure::Transport,
                CallError::Output(_) => WorkerFailure::Output,
                CallError::Aborted => return, // Drop emits cancelled.
            };
            self.finish(WorkerStatus::Error, Some(reason), Vec::new());
        })
    }

    fn replies<'s>(
        &self,
        values: impl Iterator<Item = (&'s str, Option<&'s str>)>,
    ) -> Vec<ReplySample> {
        if self.delivery.is_none() {
            return Vec::new();
        }
        values
            .take(SAMPLE_COUNT)
            .map(|(key, value)| ReplySample {
                key: preview(key),
                translated: value.map(preview),
                errors: Vec::new(),
            })
            .collect()
    }

    fn validated<'s>(
        mut self,
        entries: usize,
        failed: usize,
        mut samples: Vec<ReplySample>,
        errors: impl Iterator<Item = Option<&'s Vec<String>>>,
    ) {
        for (sample, errors) in samples.iter_mut().zip(errors) {
            if let Some(errors) = errors {
                sample.errors = errors
                    .iter()
                    .take(SAMPLE_COUNT)
                    .map(|e| preview(e))
                    .collect();
            }
        }
        let status = if failed == 0 {
            WorkerStatus::Success
        } else if failed == entries {
            WorkerStatus::Error
        } else {
            WorkerStatus::Partial
        };
        self.finish(
            status,
            (failed != 0).then_some(WorkerFailure::Validation),
            samples,
        );
    }

    fn finish(
        &mut self,
        status: WorkerStatus,
        reason: Option<WorkerFailure>,
        samples: Vec<ReplySample>,
    ) {
        if let Some((sink, request_id)) = self.delivery.take() {
            sink(&LaneEvent::BatchFinished {
                request_id,
                status,
                reason,
                samples,
            });
        }
    }
}

impl Drop for ActiveCall<'_> {
    fn drop(&mut self) {
        self.finish(WorkerStatus::Cancelled, None, Vec::new());
    }
}

/// A repair call that never went out: admission closed while it waited, or
/// the job's budget refused it. The batch keeps what it already paid for;
/// the refusal's pause is raised by whoever saw the call
/// ([`Translator::on_call`]).
fn unsent(error: &CallError, admission_closed: bool) -> bool {
    match error {
        CallError::Aborted => admission_closed,
        CallError::Quota(pause) => pause.reason == PauseReason::Budget,
        _ => false,
    }
}

/// What is wrong with an answer by its key, once its tokens are all there.
pub type Refusals<'a> = &'a (dyn Fn(&str, &str) -> Vec<String> + Send + Sync);

pub struct Translator<'a> {
    pub model: &'a dyn TranslationModel,
    pub model_id: &'a str,
    pub prompts: &'a Prompts,
    pub source_lang: &'a str,
    pub target_lang: &'a str,
    pub style: &'a str,
    pub max_refine: usize,
    pub session: &'a str,
    /// What the file's writer would refuse: repaired like a broken
    /// placeholder, with these as the errors.
    pub refusals: Refusals<'a>,
    /// After every call, once the job's meter counted it.
    pub on_call: &'a (dyn Fn(&AssistantMessage) + Send + Sync),
    /// Send each repair pass's calls at once rather than one after another.
    pub together: bool,
}

/// What one repair pass works from.
struct Pass<'p, 'e> {
    context: &'p str,
    glossary: &'p str,
    entries: &'p IndexMap<String, String>,
    events: Option<&'p WorkerEvents<'e>>,
    admission_closed: &'p (dyn Fn() -> bool + Sync + 'p),
}

/// The keys still failing after a pass, and whether a call came back unsent
/// because admission closed.
type Repaired = (IndexMap<String, Vec<String>>, bool);

impl Translator<'_> {
    async fn call(&self, messages: prompt::Messages) -> Result<String, CallError> {
        let request = model::request(self.model_id, &messages, self.session);
        let message = self.model.complete(&request).await;
        (self.on_call)(&message);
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
        stage: WorkerStage,
        events: Option<&WorkerEvents<'_>>,
    ) -> Result<BatchAnswer, CallError> {
        let messages = self.prompts.translate(&TranslateInputs {
            source_lang: self.source_lang,
            target_lang: self.target_lang,
            context,
            glossary,
            style_directives: self.style,
            entries,
        });
        let mut call = ActiveCall::start(
            events,
            stage,
            entries.len(),
            entries.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        );
        let text = call.receive(self.call(messages).await)?;
        let answer = call.receive(
            prompt::parse_translations(&text).map_err(|error| CallError::Output(error.message)),
        )?;
        let samples = call.replies(
            entries
                .keys()
                .map(|k| (k.as_str(), answer.get(k).map(String::as_str))),
        );
        let (translations, failed) = initial_state(entries, answer, self.refusals);
        call.validated(
            entries.len(),
            failed.len(),
            samples,
            entries.keys().map(|k| failed.get(k)),
        );
        Ok((translations, failed))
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
        self.run_observed(
            context,
            glossary,
            entries,
            WorkerStage::Translate,
            None,
            || false,
        )
        .await
    }

    pub(crate) async fn run_observed(
        &self,
        context: &str,
        glossary: &str,
        entries: &IndexMap<String, String>,
        stage: WorkerStage,
        events: Option<&WorkerEvents<'_>>,
        admission_closed: impl Fn() -> bool + Sync,
    ) -> Result<BatchAnswer, CallError> {
        let (mut translations, mut failed) = self
            .translate(context, glossary, entries, stage, events)
            .await?;
        for _ in 0..self.max_refine {
            if failed.is_empty() || admission_closed() {
                break;
            }
            let pass = Pass {
                context,
                glossary,
                entries,
                events,
                admission_closed: &admission_closed,
            };
            let (still_failed, stopped) = if self.together {
                self.repair_together(&pass, &mut translations, &failed)
                    .await?
            } else {
                self.repair_in_turn(&pass, &mut translations, &failed)
                    .await?
            };
            failed = still_failed;
            if stopped {
                break;
            }
        }
        Ok((translations, failed))
    }

    /// v1's pass: the missing keys' call, then one refine call per key.
    async fn repair_in_turn(
        &self,
        pass: &Pass<'_, '_>,
        translations: &mut IndexMap<String, String>,
        failed: &IndexMap<String, Vec<String>>,
    ) -> Result<Repaired, CallError> {
        let mut still_failed: IndexMap<String, Vec<String>> = IndexMap::new();
        let missing = missing_of(pass.entries, translations, failed);
        let mut stopped = false;
        if !missing.is_empty() {
            match self
                .translate(
                    pass.context,
                    pass.glossary,
                    &missing,
                    WorkerStage::Missing,
                    pass.events,
                )
                .await
            {
                Ok((retried, retry_failed)) => {
                    translations.extend(retried);
                    still_failed.extend(retry_failed);
                }
                Err(error) if unsent(&error, (pass.admission_closed)()) => {
                    stopped = true;
                    still_failed.extend(still_missing(failed, &missing));
                }
                Err(error) => return Err(error),
            }
        }
        for (key, errors) in failed.iter().filter(|(key, _)| !missing.contains_key(*key)) {
            if stopped || (pass.admission_closed)() {
                still_failed.insert(key.clone(), errors.clone());
                continue;
            }
            let source = pass.entries[key].as_str();
            let mut call = ActiveCall::start(
                pass.events,
                WorkerStage::Refine,
                1,
                std::iter::once((key.as_str(), source)),
            );
            let fixed = match self
                .refine(
                    source,
                    &translations[key],
                    &errors.join("; "),
                    pass.glossary,
                )
                .await
            {
                Err(error) if unsent(&error, (pass.admission_closed)()) => {
                    stopped = true;
                    still_failed.insert(key.clone(), errors.clone());
                    continue;
                }
                fixed => call.receive(fixed)?,
            };
            let samples = call.replies(std::iter::once((key.as_str(), Some(fixed.as_str()))));
            self.apply_fix(
                pass.entries,
                translations,
                &mut still_failed,
                key,
                errors,
                fixed,
            );
            let errors = still_failed.get(key);
            call.validated(
                1,
                usize::from(errors.is_some()),
                samples,
                std::iter::once(errors),
            );
        }
        Ok((still_failed, stopped))
    }

    /// The same pass with every call out at once: in slow mode it is one
    /// round of a remote batch, not one round per key.
    async fn repair_together(
        &self,
        pass: &Pass<'_, '_>,
        translations: &mut IndexMap<String, String>,
        failed: &IndexMap<String, Vec<String>>,
    ) -> Result<Repaired, CallError> {
        let mut still_failed: IndexMap<String, Vec<String>> = IndexMap::new();
        let missing = missing_of(pass.entries, translations, failed);
        let wrong: Vec<(&String, &Vec<String>)> = failed
            .iter()
            .filter(|(key, _)| !missing.contains_key(*key))
            .collect();
        let retry = async {
            if missing.is_empty() {
                return None;
            }
            Some(
                self.translate(
                    pass.context,
                    pass.glossary,
                    &missing,
                    WorkerStage::Missing,
                    pass.events,
                )
                .await,
            )
        };
        let current: &IndexMap<String, String> = translations;
        let refines = futures_util::future::join_all(wrong.iter().map(|(key, errors)| {
            let source = pass.entries[*key].as_str();
            let bad = current[*key].as_str();
            async move {
                let call = ActiveCall::start(
                    pass.events,
                    WorkerStage::Refine,
                    1,
                    std::iter::once((key.as_str(), source)),
                );
                let fixed = self
                    .refine(source, bad, &errors.join("; "), pass.glossary)
                    .await;
                (call, fixed)
            }
        }));
        let (retried, fixes) = futures_util::future::join(retry, refines).await;
        // Answers apply in v1's order: the missing keys, then each refine.
        let mut stopped = false;
        match retried {
            None => {}
            Some(Ok((retried, retry_failed))) => {
                translations.extend(retried);
                still_failed.extend(retry_failed);
            }
            Some(Err(CallError::Aborted)) if (pass.admission_closed)() => {
                stopped = true;
                still_failed.extend(still_missing(failed, &missing));
            }
            Some(Err(error)) => return Err(error),
        }
        for ((key, errors), (mut call, fixed)) in wrong.into_iter().zip(fixes) {
            let fixed = match fixed {
                Err(error) if unsent(&error, (pass.admission_closed)()) => {
                    stopped = true;
                    still_failed.insert(key.clone(), errors.clone());
                    continue;
                }
                fixed => call.receive(fixed)?,
            };
            let samples = call.replies(std::iter::once((key.as_str(), Some(fixed.as_str()))));
            self.apply_fix(
                pass.entries,
                translations,
                &mut still_failed,
                key,
                errors,
                fixed,
            );
            let errors = still_failed.get(key);
            call.validated(
                1,
                usize::from(errors.is_some()),
                samples,
                std::iter::once(errors),
            );
        }
        Ok((still_failed, stopped))
    }

    /// Keep a refine result only when it has fewer errors than before.
    fn apply_fix(
        &self,
        entries: &IndexMap<String, String>,
        translations: &mut IndexMap<String, String>,
        still_failed: &mut IndexMap<String, Vec<String>>,
        key: &str,
        errors: &[String],
        fixed: String,
    ) {
        let fixed = strip_invented_formatting(&entries[key], &fixed);
        let new_errors = answer_errors(&entries[key], key, Some(&fixed), self.refusals);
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
}

/// Failing keys without any answer: asked again together.
fn missing_of(
    entries: &IndexMap<String, String>,
    translations: &IndexMap<String, String>,
    failed: &IndexMap<String, Vec<String>>,
) -> IndexMap<String, String> {
    failed
        .keys()
        .filter(|key| !translations.contains_key(*key))
        .map(|key| (key.clone(), entries[key].clone()))
        .collect()
}

/// The missing keys' errors, for a pass whose missing call never went out.
fn still_missing(
    failed: &IndexMap<String, Vec<String>>,
    missing: &IndexMap<String, String>,
) -> Vec<(String, Vec<String>)> {
    failed
        .iter()
        .filter(|(key, _)| missing.contains_key(*key))
        .map(|(key, errors)| (key.clone(), errors.clone()))
        .collect()
}

/// What is wrong with an answer: its tokens first, then what the writer of
/// its file refuses.
fn answer_errors(
    source: &str,
    key: &str,
    answer: Option<&str>,
    refusals: Refusals<'_>,
) -> Vec<String> {
    let errors = check_protected(source, answer);
    match answer {
        Some(answer) if errors.is_empty() => refusals(key, answer),
        _ => errors,
    }
}

/// Drop keys the model invented, strip formatting tokens it added, and
/// collect what the deterministic checks reject.
fn initial_state(
    entries: &IndexMap<String, String>,
    answer: IndexMap<String, String>,
    refusals: Refusals<'_>,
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
            let answer = translations.get(key).map(String::as_str);
            let errors = answer_errors(source, key, answer, refusals);
            (!errors.is_empty()).then(|| (key.clone(), errors))
        })
        .collect();
    (translations, failed)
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

    #[test]
    fn a_model_that_would_not_connect_is_a_route_down_not_a_bad_answer() {
        let unsent = crate::model::fallback::unconnected(
            "anthropic/claude-haiku-5-5",
            "Save an API key for anthropic in Settings first.",
        );
        assert_eq!(
            classify(&unsent),
            CallError::Transport {
                message: "Save an API key for anthropic in Settings first.".into(),
                rate_limited: false,
                retry_after_ms: None,
            }
        );
    }
}
