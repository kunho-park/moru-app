//! What the review asks its models, and how it reads their answers.

use std::fmt::Write;

use indexmap::IndexMap;
use serde_json::{Map, Value};

use super::names::Question;
use crate::json_repair;
use crate::prompt::{
    self, Ask, Messages, ParseError, Prompts, QuestionsAsk, Rendering, Tier, quoted,
};
use crate::review::FindingCategory;

/// A reason is a note beside a row, not an essay.
const MAX_REASON_CHARS: usize = 200;

/// What the calls of one review say alike, so a provider caches it.
pub(super) struct Frame<'a> {
    source: &'a str,
    target: &'a str,
    review: Prompts,
    /// What is refused goes back to a translator, with a translator's
    /// instructions.
    redo: Prompts,
}

impl<'a> Frame<'a> {
    /// For calls to `model`. `style` is what the person asked for.
    pub fn new(
        model: &str,
        source: &'a str,
        target: &'a str,
        style: &str,
        brief: Option<&str>,
    ) -> Self {
        let tier = Tier::of_model(model);
        let told = |prompts: Prompts| {
            prompts
                .with_style(style)
                .with_brief(brief.unwrap_or_default())
        };
        Frame {
            source,
            target,
            review: told(Prompts::reviewing(tier, source, target)),
            redo: told(Prompts::new(tier, source, target)),
        }
    }

    /// Read rows over; `now` and `wrong` by row number.
    pub fn review(
        &self,
        ask: &Ask,
        now: &IndexMap<String, String>,
        wrong: &IndexMap<String, Vec<String>>,
    ) -> Messages {
        self.review.review(ask, now, wrong)
    }

    /// Translate rows again whose translation `now` is refused.
    pub fn redo(
        &self,
        ask: &Ask,
        now: &IndexMap<String, String>,
        wrong: &IndexMap<String, Vec<String>>,
    ) -> Messages {
        self.redo.repair(ask, now, wrong)
    }

    /// Settle what things are called. `decided` lists the names that share
    /// lines with them.
    pub fn settle(&self, questions: &[Question], decided: &str) -> Messages {
        let mut listed = String::new();
        for (index, question) in questions.iter().enumerate() {
            let _ = write!(
                listed,
                "{}. {} — so far ",
                index + 1,
                quoted(&question.thing.name)
            );
            for (at, option) in question.options.iter().enumerate() {
                if at > 0 {
                    listed.push_str(" / ");
                }
                listed.push_str(&quoted(&option.rendering));
                let lines = option.lines;
                let _ = match option.reasons.join("; ") {
                    why if why.is_empty() => write!(listed, " (in {lines} rows)"),
                    why => write!(listed, " (in {lines} rows, suggested: {})", quoted(&why)),
                };
            }
            for (source, text) in &question.examples {
                let _ = write!(listed, "; {} → {}", quoted(source), quoted(text));
            }
            listed.push('\n');
        }
        prompt::questions(&QuestionsAsk {
            source: self.source,
            target: self.target,
            decided,
            questions: &listed,
        })
    }
}

/// A corrected row of an answer, by its place among those asked about.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub at: usize,
    pub category: FindingCategory,
    pub text: String,
    pub reason: Option<String>,
}

/// A name of an answer.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Name {
    pub name: String,
    pub rendering: String,
    pub reason: Option<String>,
}

fn reason(value: &Value) -> Option<String> {
    let text = value.get("why")?.as_str()?;
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short = text.chars().take(MAX_REASON_CHARS).collect::<String>();
    (!short.is_empty()).then_some(short)
}

fn category(value: &Value) -> FindingCategory {
    value
        .get("kind")
        .and_then(|kind| serde_json::from_value(kind.clone()).ok())
        .unwrap_or(FindingCategory::Translation)
}

/// The corrected rows and the renamed things of a reviewer's answer about
/// the rows numbered `ids`. A row it does not know, or that says nothing,
/// costs that row only.
pub(super) fn read_review(answer: &str, ids: &[String]) -> Result<(Vec<Line>, Vec<Name>), String> {
    let mut answer = match json_repair::parse(answer) {
        Some(Value::Object(object)) => object,
        // Some models leave the object out and answer with the rows alone.
        Some(rows @ Value::Array(_)) => Map::from_iter([("rows".to_owned(), rows)]),
        _ => return Err("the answer holds no JSON".to_owned()),
    };
    let numbered = |object: &Map<String, Value>| {
        !object.is_empty() && object.keys().all(|key| key == "names" || ids.contains(key))
    };
    let names = answer.remove("names");
    let rows = match answer.remove("rows") {
        Some(rows) => rows,
        // Or the word for them.
        None if numbered(&answer) => Value::Object(answer),
        None if names.is_some() && answer.is_empty() => Value::Null,
        None => return Err("the answer has no `rows`".to_owned()),
    };
    let rows: Vec<(String, Value)> = match rows {
        Value::Null => Vec::new(),
        Value::Object(rows) => rows.into_iter().collect(),
        Value::Array(rows) => rows
            .into_iter()
            .filter_map(|row| {
                let id = match row.get("id").or_else(|| row.get("row"))? {
                    Value::String(id) => id.clone(),
                    id => id.to_string(),
                };
                Some((id, row))
            })
            .collect(),
        _ => return Err("`rows` holds no rows".to_owned()),
    };
    // The last word on a row counts.
    let mut lines: Vec<Line> = Vec::new();
    for (id, row) in rows {
        let text = row.as_str().or_else(|| row.get("text")?.as_str());
        let Some((at, text)) = ids
            .iter()
            .position(|known| *known == id.trim())
            .zip(text.filter(|text| !text.trim().is_empty()))
        else {
            continue;
        };
        lines.retain(|line| line.at != at);
        lines.push(Line {
            at,
            category: category(&row),
            text: text.to_owned(),
            reason: reason(&row),
        });
    }
    lines.sort_unstable_by_key(|line| line.at);
    let names = match names {
        Some(Value::Array(names)) => names
            .iter()
            .filter_map(|value| {
                Some(Name {
                    name: value.get("name")?.as_str()?.trim().to_owned(),
                    rendering: value.get("to")?.as_str()?.trim().to_owned(),
                    reason: reason(value),
                })
            })
            .filter(|name| !name.name.is_empty() && !name.rendering.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    Ok((lines, names))
}

/// The rows translated again, by their places among those numbered `ids`.
pub(super) fn read_redo(answer: &str, ids: &[String]) -> Result<Vec<(usize, String)>, String> {
    let said = |error: ParseError| error.to_string();
    let texts = prompt::parse_translations(answer).map_err(said)?;
    let rows: Vec<(usize, String)> = texts
        .into_iter()
        .filter(|(_, text)| !text.trim().is_empty())
        .filter_map(|(id, text)| Some((ids.iter().position(|known| *known == id)?, text)))
        .collect();
    if rows.is_empty() {
        return Err("the answer translates no row".to_owned());
    }
    Ok(rows)
}

/// The name chosen for each question that got one of its own.
pub(super) fn read_settled(
    answer: &str,
    questions: &[Question],
) -> Result<Vec<Option<Rendering>>, String> {
    let mut decided = prompt::parse_decisions(answer).map_err(|error| error.to_string())?;
    let chosen: Vec<Option<Rendering>> = questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let said = decided.swap_remove(&(index + 1).to_string())?;
            let mut options = question.options.iter();
            let known = |said: &Rendering| options.any(|option| option.rendering == said.to);
            said.into_iter().next().filter(known)
        })
        .collect();
    if chosen.iter().all(Option::is_none) {
        return Err("the answer settles no name".to_owned());
    }
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::super::names::Choice;
    use super::super::sheet::Thing;
    use super::*;

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn a_reviewers_answer_costs_only_the_rows_it_gets_wrong() {
        let ids = ids(&["1", "2", "3.1", "3.2"]);
        let answer = "Here you go:\n```json\n{\"rows\": {\
            \"2\": {\"kind\": \"terminology\", \"text\": \"불씨 코어\", \"why\": \"이름이\\n달라요\"},\
            \"3.1\": {\"kind\": \"tone\", \"text\": \"무게: {{ARG}} kg\"},\
            \"9\": {\"text\": \"없는 줄\"}, \"1\": {}, \"3.2\": {\"text\": \" \"}},\
            \"names\": [{\"name\": \"Ember Core\", \"to\": \"불씨 코어\"}, {\"name\": \"x\"}]}\n```";
        let (lines, names) = read_review(answer, &ids).unwrap();
        assert_eq!(
            lines,
            [
                Line {
                    at: 1,
                    category: FindingCategory::Terminology,
                    text: "불씨 코어".into(),
                    reason: Some("이름이 달라요".into()),
                },
                Line {
                    at: 2,
                    category: FindingCategory::Translation,
                    text: "무게: {{ARG}} kg".into(),
                    reason: None,
                },
            ]
        );
        assert_eq!(names.len(), 1);
        let texts = |answer: &str| -> Vec<(usize, String)> {
            let (lines, _) = read_review(answer, &ids).unwrap();
            lines.into_iter().map(|line| (line.at, line.text)).collect()
        };
        // What models make of the format, as long as it is clear.
        for answer in [
            r#"{"rows": [{"id": 2, "text": "핵"}], "names": []}"#,
            r#"[{"id": "2", "text": "핵"}]"#,
            r#"{"2": {"text": "핵"}, "names": []}"#,
            r#"{"2": "핵"}"#,
        ] {
            assert_eq!(texts(answer), [(1, "핵".to_owned())], "{answer}");
        }
        for answer in [
            "[]",
            r#"{"rows": {}, "names": []}"#,
            r#"{"rows": null}"#,
            r#"{"names": []}"#,
        ] {
            assert_eq!(texts(answer), [], "{answer}");
        }
        for answer in ["Everything is right.", r#"{"changes": []}"#, "{}"] {
            assert!(read_review(answer, &ids).is_err(), "{answer}");
        }
    }

    #[test]
    fn only_a_name_that_was_offered_settles_a_question() {
        let question = |name: &str, options: &[&str]| Question {
            thing: Thing {
                name: name.into(),
                kind: "object".into(),
            },
            scope: Vec::new(),
            options: options
                .iter()
                .map(|option| Choice {
                    rendering: (*option).into(),
                    lines: 1,
                    reasons: Vec::new(),
                })
                .collect(),
            examples: Vec::new(),
        };
        let questions = [
            question("Ember Core", &["불씨 핵", "불씨 코어"]),
            question("Light", &["빛", "무게"]),
            question("Create", &["크리에이트", "창조"]),
        ];
        let answer = r#"{"1": {"why": "모드의 핵", "to": "불씨 코어"}, "2": "하중", "3": null}"#;
        let ember = Rendering {
            to: "불씨 코어".into(),
            when: None,
            fault: None,
            why: Some("모드의 핵".into()),
        };
        let settled = read_settled(answer, &questions).unwrap();
        assert_eq!(settled, [Some(ember), None, None]);
        assert!(read_settled("{}", &questions).is_err());
    }
}
