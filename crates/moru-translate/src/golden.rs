//! `golden/prompts.json`: what the engine says to a model for a few made-up
//! calls, word for word. A change here is a change to every translation, so
//! it has to be meant.

use std::path::Path;

use indexmap::IndexMap;
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::golden::{GoldenError, SectionReport, read_fixture};
use serde_json::{Value, json};

use crate::prompt::{
    self, Ask, Line, Messages, Passage, Prompts, QuestionsAsk, Row, SpeechLevel, TermStyle,
    TermsAsk, Tier,
};

pub const PROMPTS_FILE: &str = "prompts.json";
const SECTIONS: [&str; 5] = ["translate", "terms", "names", "questions", "brief"];

fn text<'v>(value: &'v Value, field: &str) -> &'v str {
    value[field].as_str().unwrap_or_default()
}

fn list<'v>(value: &'v Value, field: &str) -> impl Iterator<Item = &'v Value> {
    value[field].as_array().into_iter().flatten()
}

fn style(case: &Value) -> String {
    let speech = SpeechLevel::parse(text(case, "speech_level")).unwrap_or_default();
    let terms = TermStyle::parse(text(case, "term_style")).unwrap_or_default();
    prompt::style_directives(text(case, "target"), speech, terms)
}

fn line(line: &Value) -> Line {
    let field = |name: &str| text(line, name).to_owned();
    if line.get("id").is_some() {
        Line::Row(Row {
            id: field("id"),
            key: String::new(),
            note: field("note"),
            text: field("text"),
        })
    } else if line.get("translated").is_some() {
        Line::Settled {
            source: field("source"),
            translated: field("translated"),
        }
    } else {
        Line::Elsewhere {
            source: field("source"),
        }
    }
}

fn translate(case: &Value) -> Messages {
    let (source, target) = (text(case, "source"), text(case, "target"));
    let rules: Vec<TermRule> = list(case, "rules")
        .map(|rule| {
            let origin = TermOrigin::parse_lenient(text(rule, "origin"));
            let note = rule["note"].as_str().map(str::to_owned);
            TermRule {
                note,
                ..TermRule::new(text(rule, "source"), text(rule, "target"), origin)
            }
        })
        .collect();
    let passages: Vec<Passage> = list(case, "passages")
        .map(|passage| Passage {
            heading: text(passage, "heading").to_owned(),
            lines: list(passage, "lines").map(line).collect(),
        })
        .collect();
    let mut ask = Ask {
        names: String::new(),
        passages,
    };
    let texts: Vec<(String, String)> = ask
        .rows()
        .map(|row| (row.id.clone(), row.text.clone()))
        .collect();
    let texts: Vec<(&str, &str)> = texts
        .iter()
        .map(|(id, text)| (id.as_str(), text.as_str()))
        .collect();
    ask.names = prompt::names_in(source, &rules, &texts);
    let prompts = Prompts::new(Tier::of_model(text(case, "model")), source, target)
        .with_style(&style(case))
        .with_brief(text(case, "brief"));
    let Some(now) = case["now"].as_object() else {
        return prompts.translate(&ask);
    };
    let now: IndexMap<String, String> = now
        .iter()
        .map(|(id, text)| (id.clone(), text.as_str().unwrap_or_default().to_owned()))
        .collect();
    let wrong: IndexMap<String, Vec<String>> = list(case, "wrong")
        .map(|wrong| {
            let id = text(wrong, "id").to_owned();
            (id, vec![text(wrong, "what").to_owned()])
        })
        .collect();
    let again = ask.only(|id| wrong.contains_key(id));
    prompts.repair(&again, &now, &wrong)
}

/// What the engine says for `case` of `section` today.
pub fn said(section: &str, case: &Value) -> Value {
    let (source, target) = (text(case, "source"), text(case, "target"));
    let style = style(case);
    let names = TermsAsk {
        source,
        target,
        style: &style,
        brief: text(case, "brief"),
        official: text(case, "official"),
        decided: text(case, "decided"),
        candidates: text(case, "candidates"),
    };
    let messages = match section {
        "translate" => translate(case),
        "terms" => prompt::terms(&names),
        "names" => prompt::names_again(&names),
        "questions" => prompt::questions(&QuestionsAsk {
            source,
            target,
            decided: text(case, "decided"),
            questions: text(case, "questions"),
        }),
        _ => prompt::brief(source, target, &style, text(case, "sample")),
    };
    json!({"system": messages.system, "user": messages.user})
}

/// Every section of the prompts file recomputed.
pub fn check_dir(dir: &Path) -> Result<Vec<SectionReport>, GoldenError> {
    let cases: Value =
        serde_json::from_str(&read_fixture(dir, PROMPTS_FILE)?).map_err(|error| GoldenError {
            path: dir.join(PROMPTS_FILE),
            message: error.to_string(),
        })?;
    Ok(SECTIONS
        .into_iter()
        .map(|section| {
            let mut report = SectionReport {
                module: "prompts",
                section,
                passed: 0,
                failures: Vec::new(),
            };
            for case in list(&cases, section) {
                let now = said(section, case);
                if now == case["says"] {
                    report.passed += 1;
                    continue;
                }
                let name = text(case, "name");
                for part in ["system", "user"] {
                    let (had, has) = (text(&case["says"], part), text(&now, part));
                    let differs = had.lines().zip(has.lines()).find(|(had, has)| had != has);
                    if let Some((had, has)) = differs {
                        let failure = format!(
                            "prompts.{section} {name}, {part}: expected {had:?} got {has:?}"
                        );
                        report.failures.push(failure);
                    } else if had != has {
                        let failure =
                            format!("prompts.{section} {name}, {part}: longer or shorter");
                        report.failures.push(failure);
                    }
                }
            }
            report
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn the_engine_says_what_it_said() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../golden");
        let reports = super::check_dir(&dir).unwrap();
        for report in &reports {
            assert!(report.failures.is_empty(), "{:#?}", report.failures);
            assert!(report.passed > 0, "{} has no cases", report.section);
        }
    }
}
