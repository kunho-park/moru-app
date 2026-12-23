//! One batch through the model: translate, then repair what the checks
//! refuse.
//!
//! A repair is one call for every row of the batch that needs it: those that
//! were not answered, those that lost a token or that their file's writer
//! refuses, and, once, those that the rules of [`moru_core::quality`] find
//! fault with. A new answer is kept unless it is worse than the one before.
//! A repair call that never went out because the job stopped admitting calls
//! ends the repairs: the answers so far are kept, the rest stay failing.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use indexmap::IndexMap;
use moru_core::validator::{check_protected, strip_invented_formatting};
use moru_llm::retry::{self, Flag};
use moru_llm::{AssistantMessage, StopReason};

use crate::job::{Pause, PauseReason, now_ms};
use crate::lane::{
    EventSink, LaneEvent, ReplySample, RequestSample, WorkerFailure, WorkerStage, WorkerStatus,
};
use crate::limits::{self, Limit};
use crate::model::{self, BoxFuture, TranslationModel};
use crate::prompt::{self, Ask, Messages, Prompts, Row};

/// Why a model call gave no usable answer.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// The provider account is out of capacity or refused, or the job's
    /// budget is spent; the job stops resumably.
    Quota(Pause),
    /// The server could not serve the call now (timeout, dropped connection,
    /// 429, 5xx): retry the same batch with less load, never split it.
    Transport {
        message: String,
        /// A throttling refusal, with the provider's wait when it gave one.
        rate_limited: bool,
        retry_after_ms: Option<u64>,
        /// The server answered, if only with an error of its own.
        reached: bool,
    },
    /// The model answered, but not in shape: split the batch and ask again.
    Output(String),
    Aborted,
}

/// Statuses meaning "retry later", never "your request was wrong".
const TRANSPORT_STATUS: [u16; 8] = [408, 409, 425, 429, 500, 502, 503, 504];

/// Sorts a failed call: what the account behind it is out of
/// ([`crate::limits`]), a failure on the way there, or an answer the batch
/// itself is to blame for.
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
            reached: false,
        };
    }
    // A plan can refuse in the middle of an answer that began with a 200.
    let status = message.error_status.filter(|status| *status >= 400);
    let id = message.error_id.unwrap_or(0);
    // The one call that tried was refused: the run ends on it.
    if model::probe::is_closed(message) {
        let throttled = matches!(limits::limit(status, id, &text), Some(Limit::Throttled(_)));
        return CallError::Quota(Pause {
            reason: if throttled {
                PauseReason::RateLimit
            } else {
                PauseReason::Unreachable
            },
            resume_at_ms: None,
            detail: String::new(),
        });
    }
    let out = |reason, reopens_ms: Option<u64>| {
        CallError::Quota(Pause {
            reason,
            resume_at_ms: reopens_ms.map(|wait| now_ms().saturating_add(wait)),
            detail: text.chars().take(500).collect(),
        })
    };
    if limits::content_refused(id, &text) || limits::too_large(&text) {
        return CallError::Output(text);
    }
    match limits::limit(status, id, &text) {
        Some(Limit::Credit) => return out(PauseReason::Credit, None),
        // Without a time from the provider there is none to show.
        Some(Limit::Window(reopens_ms)) => return out(PauseReason::Quota, reopens_ms),
        Some(Limit::Throttled(retry_after_ms)) => {
            return CallError::Transport {
                message: text,
                rate_limited: true,
                retry_after_ms,
                reached: true,
            };
        }
        None if limits::account_refused(status, id, &text) => {
            return out(PauseReason::AccountRefused, None);
        }
        None => {}
    }
    // An empty answer is the batch's problem, as it was in v1.
    let transient = !retry::is(id, Flag::EMPTY_RESPONSE)
        && (retry::is(id, Flag::TRANSIENT) || retry::is(id, Flag::TIMEOUT));
    if transient || status.is_some_and(|s| TRANSPORT_STATUS.contains(&s)) {
        return CallError::Transport {
            retry_after_ms: retry::extract_retry_hint(None, Some(&text), None),
            message: text,
            rate_limited: false,
            reached: status.is_some(),
        };
    }
    CallError::Output(if text.is_empty() {
        "the model returned an error without a message".to_owned()
    } else {
        text
    })
}

/// What a call and its repairs came to, by row number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchAnswer {
    pub translations: IndexMap<String, String>,
    /// The rows that cannot be used, with why; one without a translation
    /// was never answered.
    pub failed: IndexMap<String, Vec<String>>,
    /// Rows that were asked for once more for having come back as they were.
    pub retried: HashSet<String>,
}

/// What is wrong with an answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Why the row cannot be used like this.
    pub errors: Vec<String>,
    /// What should be better about it.
    pub flaws: Vec<String>,
    /// The source came back.
    pub copied: bool,
}

impl Verdict {
    pub fn error(message: impl Into<String>) -> Self {
        Verdict {
            errors: vec![message.into()],
            ..Verdict::default()
        }
    }

    fn weight(&self) -> (usize, usize) {
        (self.errors.len(), self.flaws.len())
    }
}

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
                CallError::Quota(pause) => match pause.reason {
                    PauseReason::Budget => WorkerFailure::Budget,
                    PauseReason::Credit => WorkerFailure::Credit,
                    PauseReason::AccountRefused => WorkerFailure::AccountRefused,
                    _ => WorkerFailure::Quota,
                },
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

/// A repair call nobody took: admission closed while it waited, or the
/// job's budget or the provider's account is out. The batch keeps what it
/// already paid for; the refusal's pause is raised by whoever saw the call
/// ([`Translator::on_call`]).
fn unsent(error: &CallError, admission_closed: bool) -> bool {
    match error {
        CallError::Quota(_) => true,
        CallError::Aborted
        | CallError::Transport {
            rate_limited: true, ..
        } => admission_closed,
        _ => false,
    }
}

/// Judges the answer to a row by the row's number, given every answer the
/// call has so far.
pub type Check<'a> = &'a (dyn Fn(&str, &IndexMap<String, String>) -> Verdict + Send + Sync);

/// Where a call the provider refused for sending too much at once waits
/// for its next try.
pub trait Pace: Send + Sync {
    /// `false` when the run ends first: the refusal stands.
    fn readmit(&self, retry_after_ms: Option<u64>) -> BoxFuture<'_, bool>;
}

/// Told of the answers, by their number, that a call's repair leaves alone.
pub type OnKept<'a> = dyn Fn(&[(&str, &str)]) + Send + Sync + 'a;

pub struct Translator<'a> {
    pub model: &'a dyn TranslationModel,
    pub model_id: &'a str,
    pub prompts: &'a Prompts,
    /// Passes over the rows that cannot be used; what should only be better
    /// gets the first of them.
    pub max_refine: usize,
    pub session: &'a str,
    pub check: Check<'a>,
    /// After every call, once the job's meter counted it.
    pub on_call: &'a (dyn Fn(&AssistantMessage) + Send + Sync),
    /// The answers that stand, by row number, before the others are asked
    /// for again.
    pub on_kept: &'a OnKept<'a>,
    /// Without one, a throttled call fails like any the server dropped.
    pub pace: Option<&'a dyn Pace>,
}

/// One call's rows, and who hears of it.
struct Call<'c, 'e> {
    ask: &'c Ask,
    stage: WorkerStage,
    events: Option<&'c WorkerEvents<'e>>,
}

impl Translator<'_> {
    async fn call(&self, messages: Messages) -> Result<String, CallError> {
        let request = model::request(self.model_id, &messages, self.session);
        loop {
            let message = self.model.complete(&request).await;
            (self.on_call)(&message);
            if !matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
                return Ok(message.text());
            }
            let error = classify(&message);
            // The same call again, so what its batch already has stands.
            if let CallError::Transport {
                rate_limited: true,
                retry_after_ms,
                ..
            } = &error
                && let Some(pace) = self.pace
                && pace.readmit(*retry_after_ms).await
            {
                continue;
            }
            return Err(error);
        }
    }

    /// One call: its rows' answers, each with its verdict. A number nobody
    /// asked for is left out. `now` has the answers of the calls before.
    async fn answers(
        &self,
        call: Call<'_, '_>,
        messages: Messages,
        mut now: IndexMap<String, String>,
    ) -> Result<IndexMap<String, (String, Verdict)>, CallError> {
        let rows: Vec<&Row> = call.ask.rows().collect();
        let mut shown = ActiveCall::start(
            call.events,
            call.stage,
            rows.len(),
            rows.iter().map(|row| (row.key.as_str(), row.text.as_str())),
        );
        let text = shown.receive(self.call(messages).await)?;
        let mut answer = shown.receive(
            prompt::parse_translations(&text).map_err(|error| CallError::Output(error.message)),
        )?;
        let samples = shown.replies(
            rows.iter()
                .map(|row| (row.key.as_str(), answer.get(&row.id).map(String::as_str))),
        );
        let answered: Vec<&str> = rows
            .iter()
            .filter_map(|row| {
                let text = answer.swap_remove(&row.id)?;
                now.insert(row.id.clone(), strip_invented_formatting(&row.text, &text));
                Some(row.id.as_str())
            })
            .collect();
        let judged: IndexMap<String, (String, Verdict)> = answered
            .into_iter()
            .map(|id| (id.to_owned(), (now[id].clone(), (self.check)(id, &now))))
            .collect();
        let missing = unanswered();
        let errors: Vec<Option<&Vec<String>>> = rows
            .iter()
            .map(|row| match judged.get(&row.id) {
                Some((_, verdict)) => (!verdict.errors.is_empty()).then_some(&verdict.errors),
                None => Some(&missing),
            })
            .collect();
        let failed = errors.iter().flatten().count();
        shown.validated(rows.len(), failed, samples, errors.into_iter());
        Ok(judged)
    }

    /// Translate the rows of `ask`, then repair what the checks refuse. A
    /// call that fails, fails the whole batch.
    pub async fn run(&self, ask: &Ask) -> Result<BatchAnswer, CallError> {
        self.run_observed(ask, WorkerStage::Translate, None, || false)
            .await
    }

    pub(crate) async fn run_observed(
        &self,
        ask: &Ask,
        stage: WorkerStage,
        events: Option<&WorkerEvents<'_>>,
        admission_closed: impl Fn() -> bool + Sync,
    ) -> Result<BatchAnswer, CallError> {
        let call = Call { ask, stage, events };
        let mut answers = self
            .answers(call, self.prompts.translate(ask), IndexMap::new())
            .await?;
        let mut retried = HashSet::new();
        for pass in 0..self.max_refine {
            // By number: what is wrong with it, nothing for a row that was
            // never answered.
            let wrong: IndexMap<String, Vec<String>> = ask
                .rows()
                .filter_map(|row| {
                    let problems = match answers.get(&row.id) {
                        None => Vec::new(),
                        Some((_, verdict)) if !verdict.errors.is_empty() => verdict.errors.clone(),
                        Some((_, verdict)) if pass == 0 && !verdict.flaws.is_empty() => {
                            verdict.flaws.clone()
                        }
                        Some(_) => return None,
                    };
                    Some((row.id.clone(), problems))
                })
                .collect();
            if wrong.is_empty() || admission_closed() {
                break;
            }
            if pass == 0 {
                let kept: Vec<(&str, &str)> = answers
                    .iter()
                    .filter(|(id, _)| !wrong.contains_key(*id))
                    .map(|(id, (text, _))| (id.as_str(), text.as_str()))
                    .collect();
                (self.on_kept)(&kept);
            }
            let now: IndexMap<String, String> = answers
                .iter()
                .map(|(id, (text, _))| (id.clone(), text.clone()))
                .collect();
            let again = ask.only(|id| wrong.contains_key(id), &now);
            let unanswered = wrong.keys().all(|id| !answers.contains_key(id));
            let (stage, messages) = if unanswered {
                (WorkerStage::Missing, self.prompts.translate(&again))
            } else {
                (
                    WorkerStage::Refine,
                    self.prompts.repair(&again, &now, &wrong),
                )
            };
            let call = Call {
                ask: &again,
                stage,
                events,
            };
            let fixed = match self.answers(call, messages, now).await {
                Ok(fixed) => fixed,
                // The answers so far are paid for and stay.
                Err(error) if unsent(&error, admission_closed()) => break,
                // One that cannot be read put nothing right.
                Err(CallError::Output(_)) => IndexMap::new(),
                Err(error) => return Err(error),
            };
            for id in wrong.keys() {
                if answers.get(id).is_some_and(|(_, verdict)| verdict.copied) {
                    retried.insert(id.clone());
                }
            }
            for (id, (text, verdict)) in fixed {
                let better = answers
                    .get(&id)
                    .is_none_or(|(_, before)| verdict.weight() <= before.weight());
                if better {
                    answers.insert(id, (text, verdict));
                }
            }
        }
        let mut result = BatchAnswer {
            retried,
            ..BatchAnswer::default()
        };
        for row in ask.rows() {
            match answers.swap_remove(&row.id) {
                Some((text, verdict)) => {
                    if !verdict.errors.is_empty() {
                        result.failed.insert(row.id.clone(), verdict.errors);
                    }
                    result.translations.insert(row.id.clone(), text);
                }
                None => {
                    result.failed.insert(row.id.clone(), unanswered());
                }
            }
        }
        Ok(result)
    }
}

/// The problem of a row its call has no answer for.
fn unanswered() -> Vec<String> {
    check_protected("", None)
}

#[cfg(test)]
mod tests {
    use moru_llm::{AssistantMessage, Protocol, StopReason};

    use super::{CallError, classify};
    use crate::job::{PauseReason, now_ms};

    fn error(status: Option<u16>, text: &str) -> AssistantMessage {
        let mut message = AssistantMessage::new(Protocol::OpenAiCompletions, "p", "m");
        message.stop_reason = StopReason::Error;
        message.error_status = status;
        message.error_message = Some(text.to_owned());
        message
    }

    /// What the desktop's own sign-ins write into their error text.
    #[test]
    fn a_plans_limit_reopens_when_its_error_says_and_else_at_no_known_time() {
        let reopens = |text: &str| {
            let before = now_ms();
            let CallError::Quota(pause) = classify(&error(Some(429), text)) else {
                panic!("a plan limit must pause the job: {text}")
            };
            assert_eq!(pause.reason, PauseReason::Quota, "{text}");
            pause.resume_at_ms.map(|at| (at - before) / 1000)
        };
        assert_eq!(
            reopens("code=subscription_sharing_usage_limit_exceeded"),
            None
        );
        let limit = "You have hit your ChatGPT usage limit (plus plan).";
        assert_eq!(reopens(limit), None);
        assert_eq!(
            reopens(&format!("{limit} Try again in ~83 min.")),
            Some(4980)
        );
        assert_eq!(
            reopens(&format!(
                "{limit} Try again in ~83 min. retry-after-ms=4981000"
            )),
            Some(4981)
        );
        // Three minutes are worth waiting out rather than pausing.
        assert!(matches!(
            classify(&error(Some(429), &format!("{limit} Try again in ~3 min."))),
            CallError::Transport {
                rate_limited: true,
                retry_after_ms: Some(180_000),
                ..
            }
        ));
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
                reached: false,
            }
        );
    }
}
