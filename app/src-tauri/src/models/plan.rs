//! A plan as a model provider, whichever sign-in reached it: which models
//! count against one, and the ones a ChatGPT account lists.

use moru_llm::catalog::InputKind;
use moru_llm::http::Failure;
use moru_llm::{
    AssistantMessage, DoneReason, Effort, ErrorReason, Event, Model, Protocol, StopReason, catalog,
    retry,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{CHATGPT_PROVIDER, rated, valid_chatgpt_model_id};
use crate::claude_code;
use crate::signin::{Cause, Problem, named};

/// ChatGPT through the Codex sign-in.
pub(crate) const CODEX_PROVIDER: &str = moru_llm::auth::codex::PROVIDER;
/// The sign-ins to a ChatGPT plan.
pub(crate) const PLANS: [&str; 2] = [CHATGPT_PROVIDER, CODEX_PROVIDER];

pub(crate) fn is_plan_provider(provider: &str) -> bool {
    PLANS.contains(&provider)
}

/// Whether calls to `model` count against a plan instead of billing money.
/// Claude Code's do unless somebody pays for each answer: then they have the
/// price ([`claude_code::Claude::model`]).
pub(crate) fn is_plan(model: &Model) -> bool {
    is_plan_provider(&model.provider) || (model.provider == claude_code::PROVIDER && !rated(model))
}

/// A model of the Codex sign-in, known to this build or not. The plan pays, so
/// it has no price.
pub(crate) fn codex_model(id: &str) -> Model {
    match catalog().model(CODEX_PROVIDER, id) {
        Some(model) => Model {
            cost: Default::default(),
            ..model.clone()
        },
        None => Model::unlisted(CODEX_PROVIDER, id, Protocol::OpenAiCodexResponses, ""),
    }
}

/// A model of the official sign-in. What it takes is what the same model takes
/// at OpenAI, until the account's own list says ([`PlanModel::input`]).
pub(crate) fn chatgpt_model(id: &str) -> Model {
    let known = ["openai", CODEX_PROVIDER]
        .into_iter()
        .find_map(|provider| catalog().model(provider, id));
    let mut model = Model::unlisted(
        CHATGPT_PROVIDER,
        id,
        Protocol::Other("chatgpt-plan-responses".into()),
        "",
    );
    if let Some(known) = known {
        model.input = known.input.clone();
    }
    model
}

/// One model the signed-in account lists.
pub(crate) struct PlanModel {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) efforts: Vec<Effort>,
    pub(crate) context_window: Option<u64>,
    /// `None` where the list doesn't say.
    pub(crate) input: Option<Vec<InputKind>>,
}

impl PlanModel {
    pub(crate) fn sees(&self) -> bool {
        match &self.input {
            Some(input) => input.contains(&InputKind::Image),
            None => chatgpt_model(&self.id).accepts_images(),
        }
    }
}

const UNREADABLE: Problem = Problem::new(Cause::Failed, "ChatGPT 모델 목록을 읽을 수 없어요.");

/// The models an account's list offers, in its order. `private` text never
/// comes out of it.
pub(crate) fn rows(
    mut body: Value,
    private: impl Fn(&str) -> bool,
) -> Result<Vec<PlanModel>, Problem> {
    let rows = body
        .as_object_mut()
        .and_then(|body| body.remove("models"))
        .and_then(|rows| match rows {
            Value::Array(rows) => Some(rows),
            _ => None,
        })
        .ok_or(UNREADABLE)?;
    let mut result = Vec::<PlanModel>::new();
    for mut row in rows {
        if row["visibility"] != "list" {
            continue;
        }
        let row = row.as_object_mut().ok_or(UNREADABLE)?;
        let id = take_string(row, "slug").filter(|id| valid_chatgpt_model_id(id) && !private(id));
        let name = take_string(row, "display_name").filter(|name| {
            !name.trim().is_empty()
                && name.len() <= 200
                && !name.chars().any(char::is_control)
                && !private(name)
        });
        let (id, name) = (id.ok_or(UNREADABLE)?, name.ok_or(UNREADABLE)?);
        if !result.iter().any(|previous| previous.id == id) {
            result.push(PlanModel {
                efforts: efforts(&id, row.get("supported_reasoning_levels")),
                context_window: row.get("context_window").and_then(Value::as_u64),
                input: row.get("input_modalities").and_then(inputs),
                id,
                name,
            });
        }
    }
    Ok(result)
}

/// The listed model `id`, if it takes `effort`.
pub(crate) fn select(
    rows: Vec<PlanModel>,
    id: &str,
    effort: Option<Effort>,
) -> Result<PlanModel, Problem> {
    let row = rows
        .into_iter()
        .find(|row| row.id == id)
        .ok_or(Problem::new(
            Cause::Model,
            "연결한 ChatGPT 계정에서 사용할 수 없는 모델이에요. 모델을 다시 선택해요.",
        ))?;
    if effort.is_some_and(|effort| !row.efforts.contains(&effort)) {
        return Err(Problem::new(
            Cause::Failed,
            "이 ChatGPT 모델이 지원하지 않는 추론 강도예요. 설정에서 다시 선택해요.",
        ));
    }
    Ok(row)
}

/// Ends `message` with `failure`.
pub(crate) fn fail(message: &mut AssistantMessage, failure: Failure) {
    let failure = named(failure);
    message.content.clear();
    message.stop_reason = if failure.aborted {
        StopReason::Aborted
    } else {
        StopReason::Error
    };
    message.error_status = failure.status;
    message.error_id = Some(if failure.flags == 0 {
        failure.classify(message.protocol.as_str(), &message.provider, &message.model)
    } else {
        retry::create(failure.flags)
    });
    message.error_message = Some(failure.message);
}

/// The event a turn's stream ends with.
pub(crate) fn last_event(message: AssistantMessage) -> Event {
    match message.stop_reason {
        StopReason::Error => Event::Error {
            reason: ErrorReason::Error,
            message,
        },
        StopReason::Aborted => Event::Error {
            reason: ErrorReason::Aborted,
            message,
        },
        StopReason::ToolUse => Event::Done {
            reason: DoneReason::ToolUse,
            message,
        },
        StopReason::Length => Event::Done {
            reason: DoneReason::Length,
            message,
        },
        StopReason::Stop => Event::Done {
            reason: DoneReason::Stop,
            message,
        },
    }
}

fn inputs(advertised: &Value) -> Option<Vec<InputKind>> {
    let kinds = advertised.as_array()?.iter();
    let kinds: Vec<InputKind> = kinds
        .filter_map(|kind| InputKind::deserialize(kind).ok())
        .collect();
    (!kinds.is_empty()).then_some(kinds)
}

fn efforts(id: &str, advertised: Option<&Value>) -> Vec<Effort> {
    // The live ladder wins even if empty, malformed or entirely new to moru.
    if let Some(levels) = advertised {
        let mut efforts = Vec::new();
        if let Some(levels) = levels.as_array() {
            for level in levels {
                let name = level.as_str().or_else(|| level.get("effort")?.as_str());
                if let Some(effort) = Effort::ALL.into_iter().find(|e| Some(e.as_str()) == name)
                    && !efforts.contains(&effort)
                {
                    efforts.push(effort);
                }
            }
        }
        return efforts;
    }
    // A missing ladder (not a missing model) can borrow known wire levels
    // from the exact public OpenAI Responses model. Never infer entitlement.
    let Some(model) = catalog().model("openai", id).filter(|model| {
        model.protocol == Protocol::OpenAiResponses && model.wire_id() == id && model.reasoning
    }) else {
        return Vec::new();
    };
    let Some(thinking) = model
        .thinking
        .as_ref()
        .filter(|t| t.mode_is("effort") && !t.unverified)
    else {
        return Vec::new();
    };
    thinking
        .efforts
        .iter()
        .copied()
        .filter(|e| {
            !thinking.effort_routing.contains_key(e.as_str())
                && thinking.mapped(*e).is_none_or(|wire| wire == e.as_str())
        })
        .collect()
}

pub(crate) fn take_string(map: &mut Map<String, Value>, key: &str) -> Option<String> {
    match map.remove(key)? {
        Value::String(text) => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const PRIVATE: &str = "fixture-private-not-a-credential";

    #[test]
    fn a_codex_model_has_no_price_even_where_the_catalog_states_one() {
        let listed = catalog().model(CODEX_PROVIDER, "gpt-6-luna").unwrap();
        assert!(listed.cost.rates.output > 0.0);
        for id in ["gpt-6-luna", "gpt-99-luna"] {
            let model = codex_model(id);
            assert_eq!(model.cost, Default::default());
            assert_eq!(model.protocol, Protocol::OpenAiCodexResponses);
            assert!(is_plan(&model));
        }
    }

    #[test]
    fn only_live_visible_models_in_server_order() {
        let list = rows(
            json!({"models": [
                {"slug":"gpt-z", "display_name":"Default", "visibility":"list"},
                {"slug":"gpt-secret", "display_name":PRIVATE, "visibility":"hidden"},
                {"slug":"gpt-a", "display_name":"Other", "visibility":"list", "context_window":272000},
                {"slug":"gpt-z", "display_name":"Duplicate", "visibility":"list"}
            ]}),
            |text| text.contains(PRIVATE),
        )
        .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((&*list[0].id, &*list[0].name), ("gpt-z", "Default"));
        assert_eq!((&*list[1].id, &*list[1].name), ("gpt-a", "Other"));
        assert_eq!(list[1].context_window, Some(272_000));
        for invalid in ["", "../model", "openai/submodel", "gpt name", "gpt\t"] {
            assert!(!valid_chatgpt_model_id(invalid));
        }
        assert!(rows(json!({"data":[]}), |_| false).is_err());
        assert!(
            rows(
                json!({"models":[
                    {"slug":"gpt-a", "display_name":PRIVATE, "visibility":"list"}
                ]}),
                |text| text.contains(PRIVATE)
            )
            .is_err()
        );
    }

    #[test]
    fn whether_a_model_sees_is_told_by_the_account_or_else_known_here() {
        let listed = |modalities: Value| {
            let row = json!({"slug":"gpt-6-luna", "display_name":"Luna", "visibility":"list",
                "input_modalities": modalities});
            let mut rows = rows(json!({"models": [row]}), |_| false).unwrap();
            rows.remove(0).input
        };
        assert_eq!(
            listed(json!(["text", "image"])),
            Some(vec![InputKind::Text, InputKind::Image])
        );
        assert_eq!(listed(json!(["text"])), Some(vec![InputKind::Text]));
        for silent in [json!([]), Value::Null, json!("image")] {
            assert_eq!(listed(silent), None);
        }
        assert!(chatgpt_model("gpt-6-luna").accepts_images());
        assert!(!chatgpt_model("gpt-99-luna").accepts_images());
    }

    #[test]
    fn absent_ladder_uses_only_exact_public_responses_model() {
        use Effort::{High, Low, Max, Medium, XHigh};
        for slug in ["gpt-5.6-luna", "gpt-6-luna"] {
            assert_eq!(efforts(slug, None), [Low, Medium, High, XHigh, Max]);
        }
        // No prefix guesses, catalog-only aliases, or unrelated protocols.
        for slug in [
            "gpt-6-luna-future",
            "gpt-5.6-luna-pro",
            "gpt-6-luna-decisions",
        ] {
            assert!(efforts(slug, None).is_empty());
        }
        // Never use the fallback if the account sent a ladder of its own.
        for levels in [
            json!([]),
            Value::Null,
            json!("low"),
            json!(["none", "ultra", {"effort":"new-value"}, {"description":"high"}]),
        ] {
            assert!(efforts("gpt-6-luna", Some(&levels)).is_empty());
        }
    }

    #[test]
    fn a_connection_takes_a_listed_model_and_a_level_it_has() {
        let list = || {
            rows(
                json!({"models": [
                    {"slug":"gpt-6-luna", "display_name":"Luna", "visibility":"list",
                     "supported_reasoning_levels":[{"effort":"high","description":"Thorough"},
                     "new-effort","low",{"effort":"high"}]},
                    {"slug":"gpt-5.6-luna", "display_name":"Earlier Luna", "visibility":"hidden"}
                ]}),
                |_| false,
            )
            .unwrap()
        };
        let row = select(list(), "gpt-6-luna", None).unwrap();
        assert_eq!(row.efforts, [Effort::High, Effort::Low]);
        assert!(select(list(), "gpt-6-luna", Some(Effort::Low)).is_ok());
        assert!(select(list(), "gpt-6-luna", Some(Effort::Max)).is_err());
        assert!(select(list(), "gpt-5.6-luna", None).is_err());
    }
}
