//! `golden/prompts/runs.json`: every message v1 sent while translating the
//! fixture modpack with a recording fake model, four runs (Korean, Japanese
//! and German on hosted models, Korean on a local one). Each call is
//! re-rendered from its recorded inputs and compared byte for byte.
//! `golden/prompts/curate.json` holds v1's glossary curation call the same
//! way: DSPy's own rendering of `CurateGlossaryTerms` for a few inputs.

use std::collections::HashMap;
use std::path::Path;

use indexmap::IndexMap;
use moru_core::glossary::filter::render_terms_with;
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::golden::{GoldenError, SectionReport, read_fixture};
use serde_json::Value;

use crate::prompt::{
    self, CurateInputs, Messages, Prompts, RefineInputs, SpeechLevel, TermStyle, Tier,
    TranslateInputs,
};

pub const PROMPTS_FILE: &str = "prompts/runs.json";
pub const CURATE_FILE: &str = "prompts/curate.json";

/// v1 styled every rule a run could carry this way; the golden holds no
/// other style.
const RULE_STYLE: &str = "용어 고정";

fn error(path: &Path, message: impl Into<String>) -> GoldenError {
    GoldenError {
        path: path.to_path_buf(),
        message: message.into(),
    }
}

/// The glossary text of recorded v1 rules (`aliases`, `term_ko`,
/// `key_scope`, `preferred_style`, `notes`).
fn glossary(rules: &[Value]) -> Result<String, String> {
    let mut parsed = Vec::new();
    let mut notes: HashMap<(String, String, Vec<String>), String> = HashMap::new();
    for rule in rules {
        let strings = |field: &str| -> Vec<String> {
            rule[field]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|i| i.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        if rule["preferred_style"].as_str() != Some(RULE_STYLE) {
            return Err(format!("unexpected rule style in {rule}"));
        }
        let aliases = strings("aliases");
        let Some((source, rest)) = aliases.split_first() else {
            return Err(format!("rule without aliases: {rule}"));
        };
        let target = rule["term_ko"].as_str().unwrap_or_default().to_owned();
        let scope = strings("key_scope");
        notes.insert(
            (source.clone(), target.clone(), scope.clone()),
            rule["notes"].as_str().unwrap_or_default().to_owned(),
        );
        parsed.push(TermRule {
            source: source.clone(),
            target,
            aliases: rest.to_vec(),
            origin: TermOrigin::Manual,
            from_mod: false,
            key_scope: scope,
        });
    }
    Ok(render_terms_with(&parsed, |rule| {
        notes
            .get(&(
                rule.source.clone(),
                rule.target.clone(),
                rule.key_scope.clone(),
            ))
            .cloned()
            .unwrap_or_default()
    }))
}

fn first_difference(expected: &str, actual: &str) -> String {
    let at = expected
        .char_indices()
        .zip(actual.chars())
        .find(|((_, a), b)| a != b)
        .map(|((at, _), _)| at)
        .unwrap_or_else(|| expected.len().min(actual.len()));
    let show = |text: &str| -> String {
        let start = text.floor_char_boundary(at.saturating_sub(40));
        text[start..].chars().take(120).collect()
    };
    format!("expected …{:?} got …{:?}", show(expected), show(actual))
}

fn render(run: &Value, call: &Value, prompts: &Prompts) -> Result<Messages, String> {
    let inputs = &call["inputs"];
    let text = |field: &str| inputs[field].as_str().unwrap_or_default().to_owned();
    let glossary = glossary(
        inputs["glossary_rules"]
            .as_array()
            .map_or(&[][..], Vec::as_slice),
    )?;
    match call["signature"].as_str() {
        Some("TranslateEntries") => {
            let speech = SpeechLevel::parse(run["speech_level"].as_str().unwrap_or("auto"))
                .ok_or("unknown speech level")?;
            let terms = TermStyle::parse(run["term_style"].as_str().unwrap_or("auto"))
                .ok_or("unknown term style")?;
            let target = text("target_lang");
            let style = prompt::style_directives(&target, speech, terms);
            let entries: IndexMap<String, String> =
                serde_json::from_value(inputs["entries"].clone()).map_err(|e| e.to_string())?;
            Ok(prompts.translate(&TranslateInputs {
                source_lang: &text("source_lang"),
                target_lang: &target,
                context: &text("context"),
                glossary: &glossary,
                style_directives: &style,
                entries: &entries,
            }))
        }
        Some("RefineTranslation") => Ok(prompts.refine(&RefineInputs {
            source: &text("source"),
            bad_translation: &text("bad_translation"),
            validation_errors: &text("validation_errors"),
            glossary: &glossary,
            target_lang: &text("target_lang"),
        })),
        other => Err(format!("unknown signature {other:?}")),
    }
}

/// Re-render every recorded call of `dir/prompts/runs.json` and
/// `dir/prompts/curate.json`.
pub fn check_dir(dir: &Path) -> Result<Vec<SectionReport>, GoldenError> {
    let path = dir.join(PROMPTS_FILE);
    let root: Value = serde_json::from_str(&read_fixture(dir, PROMPTS_FILE)?)
        .map_err(|e| error(&path, e.to_string()))?;
    let systems = root["systems"]
        .as_array()
        .ok_or_else(|| error(&path, "missing `systems`"))?;
    let runs = root["runs"]
        .as_array()
        .ok_or_else(|| error(&path, "missing `runs`"))?;
    let mut translate = SectionReport {
        module: "prompts",
        section: "translate",
        passed: 0,
        failures: Vec::new(),
    };
    let mut refine = SectionReport {
        section: "refine",
        ..translate.clone()
    };
    for run in runs {
        let name = run["name"].as_str().unwrap_or_default();
        let model = run["model"].as_str().unwrap_or_default();
        let source = run["source"].as_str().unwrap_or_default();
        let target = run["target"].as_str().unwrap_or_default();
        let prompts = Prompts::new(Tier::of_model(model), source, target);
        if prompts.artifact() != run["artifact"].as_str() {
            translate.failures.push(format!(
                "prompts.{name}: artifact {:?}, v1 used {}",
                prompts.artifact(),
                run["artifact"]
            ));
        }
        let calls = run["calls"]
            .as_array()
            .ok_or_else(|| error(&path, "run without `calls`"))?;
        for (index, call) in calls.iter().enumerate() {
            let report = if call["signature"] == "RefineTranslation" {
                &mut refine
            } else {
                &mut translate
            };
            let system = call["system"]
                .as_u64()
                .and_then(|i| systems.get(i as usize))
                .and_then(Value::as_str)
                .ok_or_else(|| error(&path, "call without a system message"))?;
            let user = call["user"].as_str().unwrap_or_default();
            let label = format!("prompts.{name}[{index}]");
            match render(run, call, &prompts) {
                Err(message) => report.failures.push(format!("{label}: {message}")),
                Ok(messages) if messages.system != system => report.failures.push(format!(
                    "{label} system: {}",
                    first_difference(system, &messages.system)
                )),
                Ok(messages) if messages.user != user => report.failures.push(format!(
                    "{label} user: {}",
                    first_difference(user, &messages.user)
                )),
                Ok(_) => report.passed += 1,
            }
        }
    }
    Ok(vec![translate, refine, check_curate(dir)?])
}

fn check_curate(dir: &Path) -> Result<SectionReport, GoldenError> {
    let path = dir.join(CURATE_FILE);
    let root: Value = serde_json::from_str(&read_fixture(dir, CURATE_FILE)?)
        .map_err(|e| error(&path, e.to_string()))?;
    let calls = root["calls"]
        .as_array()
        .ok_or_else(|| error(&path, "missing `calls`"))?;
    let mut report = SectionReport {
        module: "prompts",
        section: "curate",
        passed: 0,
        failures: Vec::new(),
    };
    for (index, call) in calls.iter().enumerate() {
        let input = |field: &str| call["inputs"][field].as_str().unwrap_or_default();
        let messages = prompt::curate(&CurateInputs {
            candidates: input("candidates"),
            existing_glossary: input("existing_glossary"),
            target_lang: input("target_lang"),
            feedback: input("feedback"),
        });
        let label = format!("prompts.curate[{index}]");
        let system = call["system"].as_str().unwrap_or_default();
        let user = call["user"].as_str().unwrap_or_default();
        if messages.system != system {
            report.failures.push(format!(
                "{label} system: {}",
                first_difference(system, &messages.system)
            ));
        } else if messages.user != user {
            report.failures.push(format!(
                "{label} user: {}",
                first_difference(user, &messages.user)
            ));
        } else {
            report.passed += 1;
        }
    }
    Ok(report)
}
