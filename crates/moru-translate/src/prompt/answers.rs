//! Reading what a model answered. Models wrap an object in prose, a code
//! fence or another object, number rows as they like, and small ones forget
//! that it was to be JSON; as long as it is clear which row a text is for,
//! it counts.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::json_repair;

/// An answer that nothing could be read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ParseError {}

fn unreadable(answer: &str) -> ParseError {
    let shown: String = answer.chars().take(200).collect();
    ParseError {
        message: format!("the answer has no translations: {shown}"),
    }
}

/// `3` out of `3`, `"3"`, `#3`, `3.` and `row 3`; `None` for what is no
/// number of a row.
fn row_id(key: &str) -> Option<String> {
    let id = key
        .trim()
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .trim_end_matches(|c: char| !c.is_ascii_digit());
    (!id.is_empty()
        && id.chars().all(|c| c.is_ascii_digit() || c == '.')
        && key.chars().filter(|c| c.is_alphabetic()).count() <= 4)
        .then(|| id.to_owned())
}

/// The object of the answer that has rows in it: itself, or the one inside
/// `{"translations": {…}}`.
fn rows(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(object) if object.keys().any(|key| row_id(key).is_some()) => Some(object),
        Value::Object(object) => object.into_iter().find_map(|(_, inner)| match inner {
            Value::Object(_) | Value::Array(_) => rows(inner),
            Value::String(text) => rows(json_repair::parse(&text)?),
            _ => None,
        }),
        // `[{"id": "1", "translation": "…"}, …]`
        Value::Array(items) => {
            let mut object = Map::new();
            for item in items {
                match item {
                    Value::Object(mut item) => {
                        let id = ["id", "row", "number", "key", "n"]
                            .iter()
                            .find_map(|name| item.remove(*name));
                        match id {
                            Some(id) => {
                                let id = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
                                object.insert(id, Value::Object(item));
                            }
                            // `[{"1": "…"}, {"2": "…"}]`
                            None => object.extend(item),
                        }
                    }
                    _ => return None,
                }
            }
            object
                .keys()
                .any(|key| row_id(key).is_some())
                .then_some(object)
        }
        _ => None,
    }
}

/// The text of a row, bare or in an object with whatever else was said.
fn text_of(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Object(mut object) => {
            let named = ["translation", "translated", "text", "target", "to"]
                .iter()
                .find_map(|name| object.remove(*name));
            match named {
                Some(value) => text_of(value),
                None if object.len() == 1 => text_of(object.into_iter().next()?.1),
                None => None,
            }
        }
        Value::Null | Value::Array(_) => None,
    }
}

/// `1: "…"`, `1. …` or `1 [title] "…"`, a line for each row.
static LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?m)^\s*"?(\d+(?:\.\d+)?)"?\s*(?:\[[^\]\n]*\]\s*)?[:.)=\-–→]*\s*(\S.*?)\s*,?\s*$"#,
    )
    .expect("answer line pattern compiles")
});

/// The answer's object, for a call that wants one.
pub fn parse_object(answer: &str) -> Result<Map<String, Value>, ParseError> {
    match json_repair::parse(answer) {
        Some(Value::Object(object)) => Ok(object),
        _ => Err(unreadable(answer)),
    }
}

/// The translations of an answer by row number. A row without a text is
/// left out, as one the model forgot is.
pub fn parse_translations(answer: &str) -> Result<IndexMap<String, String>, ParseError> {
    if let Some(rows) = json_repair::parse(answer).and_then(rows) {
        let read = rows
            .into_iter()
            .filter_map(|(key, value)| Some((row_id(&key)?, text_of(value)?)));
        return Ok(read.collect());
    }
    let lines: IndexMap<String, String> = LINE_RE
        .captures_iter(answer)
        .map(|line| {
            let text = &line[2];
            let text = serde_json::from_str(text).unwrap_or_else(|_| text.to_owned());
            (line[1].to_owned(), text)
        })
        .collect();
    if lines.is_empty() {
        return Err(unreadable(answer));
    }
    Ok(lines)
}

/// One rendering of a term.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rendering {
    pub to: String,
    /// The meaning it is for when there are two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Why it is called so, in a few words for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What was wrong with the name before, where the settled ones are read
    /// over: `sense`, `kind`, `sound`, `same`, `family` or `unsayable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault: Option<String>,
}

/// A reason stands beside a name, not instead of it.
const MAX_WHY_CHARS: usize = 60;

/// The decisions of a call on terms by number: its renderings, none for
/// what is no term. A number that is not there was not decided.
pub fn parse_decisions(answer: &str) -> Result<IndexMap<String, Vec<Rendering>>, ParseError> {
    let rows = json_repair::parse(answer)
        .and_then(rows)
        .ok_or_else(|| unreadable(answer))?;
    Ok(rows
        .into_iter()
        .filter_map(|(key, value)| {
            let renderings = match value {
                Value::Array(items) => items.into_iter().filter_map(rendering).collect(),
                value => rendering(value).into_iter().collect(),
            };
            Some((row_id(&key)?, renderings))
        })
        .collect())
}

fn rendering(value: Value) -> Option<Rendering> {
    let said = |name: &str| {
        let said = value.get(name)?.as_str()?;
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        (!said.is_empty()).then_some(said)
    };
    let when = said("when");
    let why = said("why").map(|why| why.chars().take(MAX_WHY_CHARS).collect());
    let fault = said("fault");
    text_of(value).map(|to| Rendering {
        to,
        when,
        why,
        fault,
    })
}

/// What a call that reads names over wants changed, by number. Of a name that
/// stays it only says what the name says, or nothing.
pub fn parse_changes(answer: &str) -> Result<IndexMap<String, Rendering>, ParseError> {
    let rows = match json_repair::parse(answer) {
        Some(Value::Object(object)) if object.is_empty() => return Ok(IndexMap::new()),
        answered => answered.and_then(rows).ok_or_else(|| unreadable(answer))?,
    };
    Ok(rows
        .into_iter()
        .filter(|(_, value)| value.get("to").is_some())
        .filter_map(|(key, value)| Some((row_id(&key)?, rendering(value)?)))
        .collect())
}
