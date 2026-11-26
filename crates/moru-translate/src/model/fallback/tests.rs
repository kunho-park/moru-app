use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::model::{Reply, ScriptedModel, request};
use crate::prompt::Messages;

fn messages() -> Messages {
    Messages {
        system: "system".into(),
        user: "user".into(),
    }
}

fn chain(members: &[&Arc<ScriptedModel>], give_up: Duration) -> FallbackModel {
    let boxed =
        |model: &Arc<ScriptedModel>| Box::new(Arc::clone(model)) as Box<dyn TranslationModel>;
    FallbackModel::new(
        ChainRole::Translate,
        boxed(members[0]),
        members[1..].iter().map(|model| boxed(model)).collect(),
        give_up,
    )
}

fn answering(id: &str, text: &'static str) -> Arc<ScriptedModel> {
    Arc::new(ScriptedModel::new(id, move |_| Reply::text(text)))
}

fn failing(id: &str, status: Option<u16>, error: &'static str) -> Arc<ScriptedModel> {
    Arc::new(ScriptedModel::new(id, move |_| Reply::error(status, error)))
}

async fn ask(model: &FallbackModel) -> AssistantMessage {
    model
        .complete(&request(&model.id(), &messages(), "job"))
        .await
}

const LONG: Duration = Duration::from_secs(3600);

#[tokio::test]
async fn a_route_failure_moves_the_call_and_the_rest_of_the_run_to_the_next_model() {
    for (status, error, cause) in [
        (
            Some(402),
            "Payment required: insufficient credit",
            SwitchCause::Quota,
        ),
        (
            Some(429),
            "You exceeded your daily quota",
            SwitchCause::Quota,
        ),
        (Some(401), "Incorrect API key provided", SwitchCause::Auth),
        (Some(403), "Forbidden", SwitchCause::Auth),
        // OpenRouter's account-level block of a provider, not a moderation flag.
        (
            Some(403),
            "The request is prohibited due to a violation of provider Terms Of Service.",
            SwitchCause::Auth,
        ),
        (Some(404), "Not Found", SwitchCause::ModelGone),
        (
            Some(400),
            "model \"qwen3:8b\" not found, try pulling it first",
            SwitchCause::ModelGone,
        ),
        (
            None,
            "The model `gpt-4-32k` has been deprecated",
            SwitchCause::ModelGone,
        ),
    ] {
        let primary = failing("a/primary", status, error);
        let fallback = answering("b/fallback", "from the fallback");
        let model = chain(&[&primary, &fallback], LONG);
        let answer = ask(&model).await;
        assert_eq!(answer.text(), "from the fallback", "{error}");
        assert_eq!(
            model.take_switches(),
            [ModelSwitch {
                role: ChainRole::Translate,
                from: "a/primary".into(),
                to: "b/fallback".into(),
                cause,
            }],
            "{error}"
        );
        // Sticky: the primary is not asked again in this run.
        assert_eq!(ask(&model).await.text(), "from the fallback");
        assert_eq!(primary.requests().len(), 1, "{error}");
        assert_eq!(fallback.requests().len(), 2, "{error}");
        assert_eq!(model.current(), "b/fallback");
        // The chain still answers as the job's model, and each move is
        // reported once.
        assert_eq!(model.id(), "a/primary");
        assert!(model.take_switches().is_empty());
    }
}

#[tokio::test]
async fn the_calls_own_problems_never_move_the_chain() {
    for (status, error) in [
        (Some(400), "Invalid request: messages must not be empty"),
        (
            Some(400),
            "Unsupported value: 'temperature' does not support 0.3 with this model.",
        ),
        (None, "the model returned an error without a message"),
        (Some(413), "Request entity too large"),
        // A refusal of what this batch says: the next one may go through.
        (
            Some(403),
            "Your request was flagged by moderation (content_policy_violation)",
        ),
        (Some(403), "The provider declined to answer (refusal)"),
        (
            None,
            "Provider returned error finish_reason: content_filter",
        ),
    ] {
        let primary = failing("a/primary", status, error);
        let fallback = answering("b/fallback", "unused");
        // However long these last, the route is not what fails.
        let model = chain(&[&primary, &fallback], Duration::ZERO);
        let answer = ask(&model).await;
        assert_eq!(answer.stop_reason, StopReason::Error, "{error}");
        assert_eq!(answer.error_message.as_deref(), Some(error));
        assert!(fallback.requests().is_empty(), "{error}");
        assert!(model.take_switches().is_empty(), "{error}");
    }
}

#[tokio::test]
async fn throttling_moves_on_only_once_it_lasts_as_long_as_the_lane_would_wait() {
    let primary = failing("a/primary", Some(429), "Rate limit reached, try again");
    let fallback = answering("b/fallback", "ok");
    // Under the lane's wait the error goes back to the lane, which backs off.
    let patient = chain(&[&primary, &fallback], LONG);
    for _ in 0..3 {
        assert_eq!(ask(&patient).await.stop_reason, StopReason::Error);
    }
    assert!(fallback.requests().is_empty());
    assert!(patient.take_switches().is_empty());

    let brief = chain(&[&primary, &fallback], Duration::from_millis(40));
    assert_eq!(ask(&brief).await.stop_reason, StopReason::Error);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(ask(&brief).await.text(), "ok");
    let switches = brief.take_switches();
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0].cause, SwitchCause::Capacity);
}

#[tokio::test]
async fn an_answer_between_refusals_starts_the_wait_over() {
    let calls = AtomicUsize::new(0);
    let primary = Arc::new(ScriptedModel::new("a/primary", move |_| {
        // Refused, answered, refused: never refused for the whole wait.
        if calls.fetch_add(1, Ordering::Relaxed) == 1 {
            Reply::text("fine")
        } else {
            Reply::error(Some(503), "Service Unavailable: overloaded")
        }
    }));
    let fallback = answering("b/fallback", "ok");
    let model = chain(&[&primary, &fallback], Duration::from_millis(50));
    assert_eq!(ask(&model).await.stop_reason, StopReason::Error);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(ask(&model).await.text(), "fine");
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(ask(&model).await.stop_reason, StopReason::Error);
    assert!(fallback.requests().is_empty());
}

#[tokio::test]
async fn the_last_model_failing_returns_its_error() {
    let primary = failing("a/primary", Some(402), "insufficient credit");
    let second = failing("b/second", Some(401), "invalid x-api-key");
    let third = failing("c/third", Some(402), "insufficient balance");
    let model = chain(&[&primary, &second, &third], LONG);
    let answer = ask(&model).await;
    assert_eq!(
        answer.error_message.as_deref(),
        Some("insufficient balance")
    );
    let moves: Vec<_> = model
        .take_switches()
        .into_iter()
        .map(|switch| (switch.to, switch.cause))
        .collect();
    assert_eq!(
        moves,
        [
            ("b/second".to_owned(), SwitchCause::Quota),
            ("c/third".to_owned(), SwitchCause::Auth),
        ]
    );
    // Nothing further to move to: the next call stays on the last model.
    ask(&model).await;
    assert_eq!(third.requests().len(), 2);
    assert!(model.take_switches().is_empty());
}

/// A model that would not connect.
struct Unconnected(&'static str);

impl TranslationModel for Unconnected {
    fn id(&self) -> String {
        self.0.to_owned()
    }

    fn complete<'a>(&'a self, _: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(async move { unconnected(self.0, "Save an API key for x in Settings first.") })
    }
}

#[tokio::test]
async fn a_model_that_will_not_connect_is_passed_over() {
    let quota = failing("a/primary", Some(402), "insufficient credit");
    let last = answering("c/last", "from the last");
    let boxed =
        |model: &Arc<ScriptedModel>| Box::new(Arc::clone(model)) as Box<dyn TranslationModel>;
    let model = FallbackModel::new(
        ChainRole::Review,
        boxed(&quota),
        vec![Box::new(Unconnected("x/unconnected")), boxed(&last)],
        LONG,
    );
    assert_eq!(ask(&model).await.text(), "from the last");
    let moves: Vec<_> = model
        .take_switches()
        .into_iter()
        .map(|switch| (switch.role, switch.to, switch.cause))
        .collect();
    assert_eq!(
        moves,
        [
            (
                ChainRole::Review,
                "x/unconnected".to_owned(),
                SwitchCause::Quota
            ),
            (
                ChainRole::Review,
                "c/last".to_owned(),
                SwitchCause::Unconnected
            ),
        ]
    );
    // The model itself, too; alone, it gives its reason back.
    let model = FallbackModel::new(
        ChainRole::ReviewMerge,
        Box::new(Unconnected("x/unconnected")),
        vec![boxed(&last)],
        LONG,
    );
    assert_eq!(ask(&model).await.text(), "from the last");
    assert_eq!(model.take_switches()[0].cause, SwitchCause::Unconnected);
    let alone = FallbackModel::new(
        ChainRole::Review,
        Box::new(Unconnected("x/unconnected")),
        Vec::new(),
        LONG,
    );
    let answer = ask(&alone).await;
    assert_eq!(answer.stop_reason, StopReason::Error);
    assert_eq!(
        answer.error_message.as_deref(),
        Some("Save an API key for x in Settings first.")
    );
    assert!(alone.take_switches().is_empty());
}

#[tokio::test]
async fn a_call_sent_before_a_move_goes_to_the_new_model_without_another_move() {
    let primary = Arc::new(ScriptedModel::new("a/primary", |_| {
        Reply::error(Some(402), "insufficient credit").after(Duration::from_millis(20))
    }));
    let fallback = answering("b/fallback", "ok");
    let model = chain(&[&primary, &fallback], LONG);
    let (first, second, third) = tokio::join!(ask(&model), ask(&model), ask(&model));
    for answer in [first, second, third] {
        assert_eq!(answer.text(), "ok");
    }
    assert_eq!(model.take_switches().len(), 1);
    assert_eq!(fallback.requests().len(), 3);
}

#[tokio::test]
async fn the_model_that_takes_over_gets_the_call_as_it_takes_it() {
    let primary = failing("openai/gpt-5-mini", Some(401), "Unauthorized");
    let fallback = answering("ollama/qwen3:8b", "ok");
    let model = chain(&[&primary, &fallback], LONG);
    ask(&model).await;
    let sent = &primary.requests()[0];
    assert_eq!(sent.temperature, None);
    assert_eq!(sent.num_ctx, None);
    let moved = &fallback.requests()[0];
    assert_eq!(moved.temperature, Some(0.3));
    assert_eq!(moved.num_ctx, Some(32768));
    assert!(moved.disable_reasoning_by_default);
    // Everything else is the same call.
    assert_eq!(moved.system, sent.system);
    assert_eq!(moved.messages, sent.messages);
    assert_eq!(moved.session_id, sent.session_id);
    assert_eq!(moved.max_tokens, sent.max_tokens);
}

#[tokio::test]
async fn a_new_run_starts_from_the_first_model_again() {
    let primary = failing("a/primary", Some(402), "insufficient credit");
    let fallback = answering("b/fallback", "ok");
    let first_run = chain(&[&primary, &fallback], LONG);
    ask(&first_run).await;
    assert_eq!(first_run.current(), "b/fallback");
    let resumed = chain(&[&primary, &fallback], LONG);
    assert_eq!(resumed.current(), "a/primary");
    ask(&resumed).await;
    assert_eq!(primary.requests().len(), 2);
}
