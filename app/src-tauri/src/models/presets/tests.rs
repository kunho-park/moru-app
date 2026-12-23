use moru_llm::catalog;

use super::*;
use crate::claude_code;
use crate::models::plan::is_plan_provider;
use crate::models::roles::LocalModels;

/// The catalog's view of an id, as `Workbench::resolve_model` has it for
/// public APIs; the plans' and local models have no facts.
fn resolve(id: &str) -> Option<Model> {
    let (provider, model) = id.split_once('/')?;
    if provider == "dashscope" {
        return Some(Model::unlisted(
            provider,
            model,
            moru_llm::Protocol::OpenAiCompletions,
            "",
        ));
    }
    if provider == claude_code::PROVIDER {
        return moru_llm::claude_code::model(model);
    }
    if is_plan_provider(provider) || is_local_provider(provider) {
        return Some(Model::unlisted(
            provider,
            model,
            moru_llm::Protocol::OpenAiCompletions,
            "",
        ));
    }
    catalog().model(provider, model).cloned()
}

fn keys(providers: &[&str]) -> Connections {
    Connections {
        keys: providers.iter().map(|p| (*p).to_owned()).collect(),
        ..Connections::default()
    }
}

#[test]
fn every_ladder_model_is_in_the_catalog_and_can_chat() {
    for family in FAMILIES {
        for id in family.cheap.iter().chain(family.mid).chain(family.top) {
            let full = format!("{}/{id}", family.provider);
            let model = resolve(&full).unwrap_or_else(|| panic!("{full} left the catalog"));
            assert_eq!(Role::LeadModel.refuses(&model), None, "{full}");
        }
    }
}

#[test]
fn balanced_puts_bulk_work_on_the_cheap_step_and_judgment_one_up() {
    let settings = Settings {
        translate_model: "anthropic/claude-haiku-4-5".into(),
        ..Settings::default()
    };
    let (next, kept) = assign(
        BuiltIn::Balanced,
        &settings,
        &keys(&["anthropic"]),
        &Role::ALL,
        resolve,
    );
    assert!(kept.is_empty());
    assert_eq!(next.translate_model, "anthropic/claude-haiku-5-5");
    assert_eq!(next.review_model, "anthropic/claude-haiku-5-5");
    assert_eq!(next.summarize_model, "anthropic/claude-haiku-5-5");
    assert_eq!(next.lead_model, "anthropic/claude-sonnet-5-5");
    assert_eq!(next.terms_model, "anthropic/claude-sonnet-5-5");
    assert_eq!(next.review_merge_model, "anthropic/claude-sonnet-5-5");
    // One provider: nothing to fall back to.
    assert!(next.fallbacks.is_empty());
}

#[test]
fn cheap_and_quality_take_their_steps_and_other_providers_stand_in() {
    let settings = Settings {
        translate_model: "deepseek/deepseek-v4-flash".into(),
        ..Settings::default()
    };
    let connected = keys(&["openai", "deepseek", "anthropic"]);
    let (cheap, _) = assign(BuiltIn::Cheap, &settings, &connected, &Role::ALL, resolve);
    // The translation model's provider first, then the table's order.
    assert_eq!(cheap.translate_model, "deepseek/deepseek-v4-flash");
    assert_eq!(cheap.lead_model, "deepseek/deepseek-v4-flash");
    assert_eq!(
        fallbacks(&cheap, Role::TranslateModel),
        ["anthropic/claude-haiku-5-5", "openai/gpt-6-luna"]
    );
    let (quality, _) = assign(BuiltIn::Quality, &settings, &connected, &Role::ALL, resolve);
    assert_eq!(quality.translate_model, "deepseek/deepseek-v4-pro");
    assert_eq!(quality.lead_model, "deepseek/deepseek-v4-pro");
    assert_eq!(
        fallbacks(&quality, Role::LeadModel),
        ["anthropic/claude-opus-5-5", "openai/gpt-6.2-sol"]
    );
    assert_eq!(quality.summarize_model, "deepseek/deepseek-v4-flash");
}

/// Claude Code with somebody signed in; `billed` for each answer or not.
fn claude(billed: bool) -> Connections {
    Connections {
        claude_code: ["haiku", "sonnet", "opus"]
            .map(|family| format!("claude-code/claude-{family}-5-5"))
            .to_vec(),
        claude_code_billed: billed,
        ..Connections::default()
    }
}

#[test]
fn a_claude_plan_fills_every_role_that_needs_no_tools() {
    let (next, kept) = assign(
        BuiltIn::Balanced,
        &Settings::default(),
        &claude(false),
        &Role::ALL,
        resolve,
    );
    assert_eq!(kept, [Role::LeadModel, Role::SummarizeModel]);
    assert_eq!(next.translate_model, "claude-code/claude-haiku-5-5");
    assert_eq!(next.review_model, "claude-code/claude-haiku-5-5");
    assert_eq!(next.terms_model, "claude-code/claude-sonnet-5-5");
    assert_eq!(next.review_merge_model, "claude-code/claude-sonnet-5-5");
}

#[test]
fn a_claude_code_an_organization_pays_for_stands_in_for_nobody() {
    let deepseek = Settings {
        translate_model: "deepseek/deepseek-v4-flash".into(),
        ..Settings::default()
    };
    for billed in [false, true] {
        let connected = Connections {
            keys: vec!["deepseek".into()],
            ..claude(billed)
        };
        let (next, _) = assign(BuiltIn::Cheap, &deepseek, &connected, &Role::ALL, resolve);
        let offered = fallbacks(&next, Role::TranslateModel);
        assert_eq!(
            offered.contains(&"claude-code/claude-haiku-5-5".into()),
            !billed
        );
    }
    // Where the person put it, it stays in its own family.
    let chosen = Settings {
        translate_model: "claude-code/claude-sonnet-5-5".into(),
        ..Settings::default()
    };
    let (next, _) = assign(BuiltIn::Cheap, &chosen, &claude(true), &Role::ALL, resolve);
    assert_eq!(next.translate_model, "claude-code/claude-haiku-5-5");
}

#[test]
fn a_role_nothing_connected_can_fill_keeps_its_model() {
    let settings = Settings {
        translate_model: "ollama/qwen3:8b".into(),
        lead_model: "ollama/qwen3:8b".into(),
        ..Settings::default()
    };
    let (next, kept) = assign(
        BuiltIn::Balanced,
        &settings,
        &Connections::default(),
        &[Role::TermsModel, Role::ReviewModel],
        resolve,
    );
    assert_eq!(kept, [Role::TermsModel, Role::ReviewModel]);
    assert_eq!(next.terms_model, "");
    assert_eq!(next.translate_model, "ollama/qwen3:8b");
}

#[test]
fn local_only_puts_every_role_on_one_local_model_and_drops_cloud_stand_ins() {
    let mut settings = Settings {
        translate_model: "deepseek/deepseek-v4-flash".into(),
        lead_model: "ollama/qwen3:8b".into(),
        ..Settings::default()
    };
    settings.fallbacks.insert(
        Role::TranslateModel,
        vec!["anthropic/claude-haiku-5-5".into()],
    );
    let mut local = LocalModels::default();
    local.push(
        "ollama".into(),
        vec!["ollama/gemma3".into(), "ollama/qwen3:8b".into()],
    );
    let connected = Connections {
        keys: vec!["deepseek".into()],
        local,
        ..Connections::default()
    };
    let (next, kept) = assign(
        BuiltIn::LocalOnly,
        &settings,
        &connected,
        &Role::ALL,
        resolve,
    );
    assert!(kept.is_empty());
    for role in Role::ALL {
        assert_eq!(role.model(&next), "ollama/qwen3:8b", "{role:?}");
    }
    assert!(next.fallbacks.is_empty());
    // No local runner: nothing changes.
    let (same, kept) = assign(
        BuiltIn::LocalOnly,
        &settings,
        &keys(&["deepseek"]),
        &Role::ALL,
        resolve,
    );
    assert_eq!(kept.len(), 6);
    assert_eq!(same.translate_model, settings.translate_model);
}

#[test]
fn a_chatgpt_plan_is_ordered_by_the_api_prices_of_the_same_models() {
    let listed = |plan: &str| {
        ["gpt-5.5", "gpt-5.4-mini", "gpt-5.6"]
            .map(|id| format!("{plan}/{id}"))
            .to_vec()
    };
    let balanced = |connected: &Connections, translate: &str| {
        let settings = Settings {
            translate_model: translate.into(),
            ..Settings::default()
        };
        assign(BuiltIn::Balanced, &settings, connected, &Role::ALL, resolve).0
    };
    let chatgpt = Connections {
        chatgpt: listed(CHATGPT_PROVIDER),
        ..Connections::default()
    };
    let next = balanced(&chatgpt, "chatgpt/gpt-5.5");
    assert_eq!(next.translate_model, "chatgpt/gpt-5.4-mini");
    assert_eq!(next.lead_model, "chatgpt/gpt-5.6");

    let codex = Connections {
        codex: listed(CODEX_PROVIDER),
        ..Connections::default()
    };
    let next = balanced(&codex, "openai-codex/gpt-5.5");
    assert_eq!(next.translate_model, "openai-codex/gpt-5.4-mini");
    assert_eq!(next.lead_model, "openai-codex/gpt-5.6");

    // Signed in both ways, one stands in for the other.
    let both = Connections {
        chatgpt: chatgpt.chatgpt,
        ..codex
    };
    let next = balanced(&both, "");
    assert_eq!(next.translate_model, "chatgpt/gpt-5.4-mini");
    assert_eq!(
        next.fallbacks[&Role::TranslateModel],
        ["openai-codex/gpt-5.4-mini"]
    );
}

#[test]
fn a_saved_preset_puts_back_what_was_saved_and_skips_what_left_the_catalog() {
    let mut settings = Settings {
        translate_model: "deepseek/deepseek-v4-flash".into(),
        terms_model: "anthropic/claude-sonnet-5-5".into(),
        ..Settings::default()
    };
    settings
        .fallbacks
        .insert(Role::TranslateModel, vec!["openai/gpt-6-luna".into()]);
    let mut saved = snapshot(&settings);
    assert_eq!(
        saved.roles[&Role::TermsModel],
        "anthropic/claude-sonnet-5-5"
    );
    saved
        .roles
        .insert(Role::ReviewModel, "openai/retired-model".into());
    let changed = Settings::default();
    let (next, kept) = restore(&saved, &changed, &Role::ALL, resolve);
    assert_eq!(kept, [Role::ReviewModel]);
    assert_eq!(next.translate_model, "deepseek/deepseek-v4-flash");
    assert_eq!(
        fallbacks(&next, Role::TranslateModel),
        ["openai/gpt-6-luna"]
    );
    assert_eq!(next.terms_model, "anthropic/claude-sonnet-5-5");
    let mut presets = BTreeMap::new();
    presets.insert("밤에 싸게".to_owned(), saved.clone());
    assert!(check_saved(&presets).is_ok());
    presets.insert(" padded".to_owned(), saved);
    assert!(check_saved(&presets).is_err());
}

#[test]
fn a_cloud_preset_leaves_work_a_local_model_does_on_this_computer() {
    let mut settings = Settings {
        translate_model: "ollama/qwen3:8b".into(),
        ..Settings::default()
    };
    let others = [
        Role::TermsModel,
        Role::ReviewModel,
        Role::ReviewMergeModel,
        Role::SummarizeModel,
    ];
    let connected = keys(&["anthropic"]);
    // Terms and reviews follow the local translation; summaries an unset chat.
    let (next, kept) = assign(BuiltIn::Balanced, &settings, &connected, &others, resolve);
    assert_eq!(kept, others);
    for role in others {
        assert_eq!(role.model(&next), "", "{role:?}");
    }
    // A cloud chat model's summaries may go to the cloud; a local one's stay.
    settings.lead_model = "anthropic/claude-sonnet-5-5".into();
    let (next, kept) = assign(BuiltIn::Balanced, &settings, &connected, &others, resolve);
    assert_eq!(kept, others[..3]);
    assert_eq!(next.summarize_model, "anthropic/claude-haiku-5-5");
    settings.lead_model = "ollama/qwen3:8b".into();
    let (_, kept) = assign(BuiltIn::Balanced, &settings, &connected, &others, resolve);
    assert_eq!(kept, others);
    // Every role at once: translation moves to the cloud first, and its
    // followers with it.
    let (next, kept) = assign(
        BuiltIn::Balanced,
        &settings,
        &connected,
        &Role::ALL,
        resolve,
    );
    assert!(kept.is_empty());
    assert_eq!(next.translate_model, "anthropic/claude-haiku-5-5");
    assert_eq!(next.terms_model, "anthropic/claude-sonnet-5-5");
}

#[test]
fn presets_write_review_chains_like_every_other_role() {
    let settings = Settings {
        translate_model: "deepseek/deepseek-v4-flash".into(),
        ..Settings::default()
    };
    let connected = keys(&["openai", "deepseek", "anthropic"]);
    let (next, _) = assign(BuiltIn::Cheap, &settings, &connected, &Role::ALL, resolve);
    // Other providers on the same step stand in for the reviewer and the
    // merger too.
    for role in [Role::ReviewModel, Role::ReviewMergeModel] {
        assert_eq!(role.model(&next), "deepseek/deepseek-v4-flash", "{role:?}");
        assert_eq!(
            fallbacks(&next, role),
            ["anthropic/claude-haiku-5-5", "openai/gpt-6-luna"],
            "{role:?}"
        );
    }
    // A saved preset keeps them and puts them back.
    let saved = snapshot(&next);
    let (restored, _) = restore(&saved, &Settings::default(), &Role::ALL, resolve);
    for role in [Role::ReviewModel, Role::ReviewMergeModel] {
        assert_eq!(saved.fallbacks[&role], fallbacks(&next, role), "{role:?}");
        assert_eq!(
            fallbacks(&restored, role),
            fallbacks(&next, role),
            "{role:?}"
        );
    }
}
