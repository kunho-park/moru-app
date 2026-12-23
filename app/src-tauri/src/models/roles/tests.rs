use std::path::Path;
use std::sync::Arc;

use moru_agent::Threshold;
use url::Url;

use super::*;
use crate::{Environment, FolderPurpose, Shell, ToolPickKind};

struct NoShell;

impl Shell for NoShell {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<std::path::PathBuf>, String> {
        unreachable!()
    }
    fn pick_tool_path(
        &self,
        _: ToolPickKind,
        _: &str,
    ) -> Result<Option<std::path::PathBuf>, String> {
        unreachable!()
    }
    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        unreachable!()
    }
    fn open_browser(&self, _: &Url) -> Result<(), String> {
        unreachable!()
    }
}

/// The installed app's host: catalog models resolve without a key.
fn native(root: &Path) -> Workbench {
    Workbench::new(
        root.join("data"),
        Environment::Native {
            example: root.join("example"),
        },
        Arc::new(NoShell),
    )
    .unwrap()
}

fn chain(role: Role, primary: &str, stand_ins: &[&str]) -> Settings {
    let mut settings = Settings::default();
    *role.model_mut(&mut settings) = primary.into();
    settings
        .fallbacks
        .insert(role, stand_ins.iter().map(|id| (*id).to_owned()).collect());
    settings
}

#[test]
fn fallbacks_stay_on_their_models_side_and_follow_the_roles_needs() {
    let temp = tempfile::tempdir().unwrap();
    let wb = native(&temp.path().canonicalize().unwrap());
    let current = Settings::default();
    let check = |settings: &Settings| wb.validate_roles(settings, &current);
    // Up to two other models on the same side.
    assert!(
        check(&chain(
            Role::TranslateModel,
            "deepseek/deepseek-v4-flash",
            &["anthropic/claude-haiku-5-5", "openai/gpt-6-luna"],
        ))
        .is_ok()
    );
    assert!(
        check(&chain(
            Role::TranslateModel,
            "ollama/qwen3:8b",
            &["lm-studio/gemma"]
        ))
        .is_ok()
    );
    // Never local to cloud, and a provider's job never onto a local runner.
    assert_eq!(
        check(&chain(
            Role::TranslateModel,
            "ollama/qwen3:8b",
            &["deepseek/deepseek-v4-flash"]
        )),
        Err("A local model falls back only to local models.".into())
    );
    assert!(
        check(&chain(
            Role::ReviewModel,
            "deepseek/deepseek-v4-flash",
            &["ollama/qwen3:8b"]
        ))
        .is_err()
    );
    // Two at most, never the model itself or the same one twice, never
    // without a model of its own.
    assert!(
        check(&chain(
            Role::TermsModel,
            "openai/gpt-6-luna",
            &[
                "anthropic/claude-haiku-5-5",
                "deepseek/deepseek-v4-flash",
                "google/gemini-2.5-flash"
            ],
        ))
        .is_err()
    );
    assert!(
        check(&chain(
            Role::TermsModel,
            "openai/gpt-6-luna",
            &["openai/gpt-6-luna"]
        ))
        .is_err()
    );
    assert!(
        check(&chain(
            Role::TermsModel,
            "openai/gpt-6-luna",
            &["deepseek/deepseek-v4-flash", "deepseek/deepseek-v4-flash"],
        ))
        .is_err()
    );
    assert!(
        check(&chain(
            Role::TermsModel,
            "",
            &["deepseek/deepseek-v4-flash"]
        ))
        .is_err()
    );
    // A model outside the catalog is refused.
    assert!(
        check(&chain(
            Role::TermsModel,
            "openai/gpt-6-luna",
            &["openai/not-a-model"]
        ))
        .is_err()
    );
}

#[test]
fn a_chat_fallback_needs_tools_and_a_64k_window_like_the_chat_model() {
    let temp = tempfile::tempdir().unwrap();
    let wb = native(&temp.path().canonicalize().unwrap());
    let current = Settings::default();
    // GPT-4 (8K window) cannot hold the chat; a local model's window is
    // unknown and never refuses it.
    let small = chain(
        Role::LeadModel,
        "anthropic/claude-haiku-5-5",
        &["openai/gpt-4"],
    );
    assert_eq!(
        wb.validate_roles(&small, &current),
        Err("The chat model needs a context window of at least 64K tokens.".into())
    );
    // Another role may use it.
    let review = chain(
        Role::ReviewModel,
        "anthropic/claude-haiku-5-5",
        &["openai/gpt-4"],
    );
    assert!(wb.validate_roles(&review, &current).is_ok());
    // An unchanged chain saved before is not checked again.
    assert!(wb.validate_roles(&small, &small).is_ok());
    let lead = Settings {
        lead_model: "openai/gpt-4".into(),
        ..Settings::default()
    };
    assert!(wb.validate_roles(&lead, &current).is_err());
    assert!(wb.validate_roles(&lead, &lead).is_ok());
}

#[test]
fn the_chat_compacts_at_its_own_point_or_half_its_window() {
    let temp = tempfile::tempdir().unwrap();
    let wb = native(&temp.path().canonicalize().unwrap());
    let mut settings = Settings::default();
    assert_eq!(
        compaction(&settings, Role::LeadModel).threshold,
        Threshold::Auto
    );
    settings.compaction.insert(Role::LeadModel, 64_000);
    assert_eq!(
        compaction(&settings, Role::LeadModel).threshold,
        Threshold::Tokens(64_000)
    );
    assert!(wb.validate_roles(&settings, &Settings::default()).is_ok());
    // Out of range, or a role whose calls never grow a conversation.
    settings.compaction.insert(Role::LeadModel, 2_000);
    assert!(wb.validate_roles(&settings, &Settings::default()).is_err());
    let mut terms = Settings::default();
    terms.compaction.insert(Role::TermsModel, 64_000);
    assert!(wb.validate_roles(&terms, &Settings::default()).is_err());
}

#[test]
fn settings_saved_before_roles_had_chains_still_load() {
    let older: Settings = serde_json::from_value(serde_json::json!({
        "lead_model": "", "translate_model": "ollama/fixture", "review_model": "",
        "terms_model": "", "summarize_model": "", "review_merge_model": "",
        "model_efforts": {}, "approved_chat_models": [], "ui_locale": "ko"
    }))
    .unwrap();
    assert!(older.fallbacks.is_empty() && older.presets.is_empty() && older.compaction.is_empty());
    let saved = serde_json::to_value(chain(
        Role::LeadModel,
        "openai/gpt-6-luna",
        &["anthropic/claude-haiku-5-5"],
    ))
    .unwrap();
    assert_eq!(
        saved["fallbacks"],
        serde_json::json!({"lead_model": ["anthropic/claude-haiku-5-5"]})
    );
}
