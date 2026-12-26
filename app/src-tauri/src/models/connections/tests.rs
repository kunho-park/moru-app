use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::signin::fake::{Fake, Reply};
use crate::{Environment, FolderPurpose, Shell, ToolPickKind};

fn listed(ids: &[&str]) -> Vec<CatalogEntry> {
    let mut rows = Vec::new();
    for id in ids {
        let (provider, name) = id.split_once('/').unwrap();
        super::super::push_catalog(&mut rows, provider, name, name, "", None);
    }
    rows
}

fn both(model: &str) -> Option<ModelPair> {
    Some(ModelPair {
        fast: model.into(),
        strong: model.into(),
        pictures: None,
    })
}

#[test]
fn a_server_without_ranks_uses_the_model_in_use_or_the_first_that_talks() {
    let runner = listed(&[
        "ollama/nomic-embed-text:latest",
        "ollama/qwen3:8b",
        "ollama/gemma3:12b",
    ]);
    assert_eq!(only(&runner, "", true), both("ollama/qwen3:8b"));
    assert_eq!(
        only(&runner, "ollama/gemma3:12b", true),
        both("ollama/gemma3:12b")
    );
    // A model that is gone, and one of somebody else's.
    for used in ["ollama/removed:1b", "deepseek/deepseek-v4-flash"] {
        assert_eq!(only(&runner, used, true), both("ollama/qwen3:8b"));
    }
    assert_eq!(only(&runner[..1], "", true), None);

    // A gateway's first model is no choice of anybody's.
    let gateway = listed(&["custom/a", "custom/b"]);
    assert_eq!(only(&gateway, "", false), None);
    assert_eq!(only(&gateway, "custom/b", false), both("custom/b"));
    assert_eq!(only(&gateway[1..], "", false), both("custom/b"));
}

#[test]
fn an_account_is_named_by_what_is_known_of_it() {
    let email = || Some("player@example.com".to_owned());
    for (email, plan, shown) in [
        (email(), Some("plus"), Some("player@example.com · Plus")),
        (email(), None, Some("player@example.com")),
        (None, Some("max"), Some("Max")),
        (None, None, None),
    ] {
        assert_eq!(label(email, plan).as_deref(), shown);
    }
}

#[test]
fn a_problem_says_what_state_it_leaves() {
    for (cause, state) in [
        (Cause::Expired, AiState::Expired),
        (Cause::Consent, AiState::NeedsConsent),
        (Cause::Network, AiState::Offline),
        (Cause::NotEligible, AiState::Failed),
    ] {
        let row = AiConnection::new(CODEX_PROVIDER, AiKind::Plan, AiState::Ready);
        let stopped = row.stopped(Problem::new(cause, "왜"));
        assert_eq!(stopped.state, state);
        let detail = stopped.detail.unwrap();
        assert!(
            detail.starts_with("signin-") && detail.ends_with(": 왜"),
            "{detail}"
        );
    }
}

#[test]
fn the_pair_of_a_plan_is_its_quick_model_and_the_step_above() {
    let ids = |provider: &str, models: &[&str]| -> Vec<String> {
        models
            .iter()
            .map(|model| format!("{provider}/{model}"))
            .collect()
    };
    let pair = |fast: &str, strong: &str, pictures: Option<&str>| {
        Some(ModelPair {
            fast: fast.into(),
            strong: strong.into(),
            pictures: pictures.map(Into::into),
        })
    };
    let codex = ids(
        CODEX_PROVIDER,
        &["gpt-6.2-sol", "gpt-6.1-terra", "gpt-6-luna"],
    );
    assert_eq!(
        pair_of(&codex),
        pair(
            "openai-codex/gpt-6-luna",
            "openai-codex/gpt-6.1-terra",
            Some("openai-codex/gpt-6.2-sol")
        )
    );
    let claude = ids(
        claude_code::PROVIDER,
        &["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"],
    );
    assert_eq!(
        pair_of(&claude),
        pair(
            "claude-code/claude-haiku-5-5",
            "claude-code/claude-sonnet-5-5",
            Some("claude-code/claude-opus-5-5")
        )
    );
    // An account with one model does all of it with that one.
    let one = ids(CODEX_PROVIDER, &["gpt-9-new"]);
    assert_eq!(
        pair_of(&one),
        pair("openai-codex/gpt-9-new", "openai-codex/gpt-9-new", None)
    );
    assert_eq!(pair_of(&[]), None);
}

struct NoShell;

impl Shell for NoShell {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn open_browser(&self, _: &Url) -> Result<(), String> {
        Ok(())
    }
}

#[tokio::test]
async fn what_answers_comes_first_and_its_pair_is_kept() {
    let server = Fake::start(|request| match request.path.as_str() {
        "/api/tags" => Reply::json(200, json!({"models": [{"name": "qwen3:8b"}]})),
        "/gateway/models" => Reply::json(200, json!({"data": [{"id": "a"}, {"id": "b"}]})),
        _ => Reply::json(404, json!({})),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let wb = Workbench::new(
        dir.path().join("data"),
        Environment::Portable {
            fixture: dir.path().to_path_buf(),
            model_origin: Some(Url::parse(&server.origin).unwrap()),
            web_origin: None,
        },
        Arc::new(NoShell),
    )
    .unwrap();
    wb.set_custom_server(format!("{}/gateway", server.origin), None)
        .await
        .unwrap();
    wb.change_settings(|settings| settings.claude_path = "/opt/claude".into())
        .unwrap();
    // The one in use shows even though it does not run.
    let used = Settings {
        translate_model: "vllm/anything".into(),
        ..Settings::default()
    };
    let saved = wb.save_settings(used).await.unwrap();
    assert_eq!(
        saved.claude_path, "/opt/claude",
        "only its own command changes it"
    );

    let found = wb.ai_connections().await.unwrap();
    let shown: Vec<_> = found
        .iter()
        .map(|row| (&*row.provider, row.kind, row.state))
        .collect();
    assert_eq!(
        shown,
        [
            ("custom", AiKind::Key, AiState::Ready),
            ("ollama", AiKind::Local, AiState::Ready),
            ("vllm", AiKind::Local, AiState::Offline),
        ]
    );
    assert_eq!(found[0].models, None, "which of the two, nobody can say");
    assert!(found[2].detail.is_some());
    assert_eq!(wb.model_pair("ollama"), both("ollama/qwen3:8b"));

    // One nobody was asked about has the pair this build knows.
    let known = wb.model_pair("anthropic").unwrap();
    assert_eq!(known.fast, "anthropic/claude-haiku-5-5");
    assert_eq!(known.strong, "anthropic/claude-sonnet-5-5");
    assert_eq!(
        wb.model_pair("dashscope").unwrap().fast,
        "dashscope/qwen-plus"
    );
    let codex = wb.model_pair(CODEX_PROVIDER).unwrap();
    assert!(codex.fast.ends_with("-luna"), "{codex:?}");
    assert_eq!(wb.model_pair("groq"), None);
}
