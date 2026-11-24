//! `parsers/json_parser.py`: lang JSON with error recovery (trailing
//! commas, `//` comments), flattened to dotted keys; write-back fills the
//! original structure.

use std::path::Path;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use super::{Entries, ParserError, is_metadata_key};
use crate::pyjson::{self, Json, LoadError};
use crate::pyre;
use crate::pytext;

/// `re.sub(r'("(?:\\?.)*?")|,\s*([]}])', r"\1\2", content)`.
static TRAILING_COMMA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r#"("(?:\\?.)*?")|,[{}]*([\]}}])"#, pyre::SPACE))
        .expect("trailing comma pattern compiles")
});

/// `COMMENT_PATTERN = re.compile(r"^\s*//.*$|//.*$", re.MULTILINE)`.
static COMMENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?m)^[{}]*//.*$|//.*$", pyre::SPACE)).expect("comment pattern compiles")
});

fn as_object(value: Json) -> IndexMap<String, Json> {
    match value {
        Json::Object(map) => map,
        other => IndexMap::from([("_root".to_owned(), other)]),
    }
}

/// `JSONParser._load_json_content`: as-is, then without trailing commas,
/// then without `//` comments. A non-object root is wrapped as `_root`.
///
/// Only decode errors move on to the next attempt; the integer-size
/// `ValueError` escapes at once, as in Python.
pub fn load_json_content(content: &str) -> Result<IndexMap<String, Json>, LoadError> {
    let content = content.replace('\t', " ");
    match pyjson::loads(&content) {
        Ok(value) => return Ok(as_object(value)),
        Err(error) if !error.is_decode() => return Err(error),
        Err(_) => {}
    }
    let fixed = TRAILING_COMMA_RE.replace_all(&content, "${1}${2}");
    match pyjson::loads(&fixed) {
        Ok(value) => return Ok(as_object(value)),
        Err(error) if !error.is_decode() => return Err(error),
        Err(_) => {}
    }
    let cleaned = COMMENT_RE.replace_all(&content, "");
    pyjson::loads(&cleaned).map(as_object)
}

/// The `ValueError` message `load_data` wraps in a `ParseError`.
fn syntax_error(error: LoadError) -> ParserError {
    match error {
        LoadError::Decode { .. } => ParserError::Syntax(format!("Invalid JSON syntax: {error}")),
        LoadError::IntDigits(_) => ParserError::Syntax(error.to_string()),
    }
}

/// `JSONParser._flatten_json`: string leaves under dotted / indexed keys,
/// metadata subtrees pruned.
pub fn flatten(data: &IndexMap<String, Json>) -> Entries {
    let mut result = Entries::new();
    flatten_object(data, "", &mut result);
    result
}

fn child_key(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

fn index_key(prefix: &str, index: usize) -> String {
    format!("{prefix}[{index}]")
}

fn flatten_object(data: &IndexMap<String, Json>, prefix: &str, result: &mut Entries) {
    for (key, value) in data {
        if is_metadata_key(key) {
            continue;
        }
        flatten_value(value, child_key(prefix, key), result);
    }
}

fn flatten_value(value: &Json, key: String, result: &mut Entries) {
    match value {
        Json::Str(text) => {
            result.insert(key, text.clone());
        }
        Json::Object(map) => flatten_object(map, &key, result),
        Json::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                flatten_value(item, index_key(&key, index), result);
            }
        }
        _ => {}
    }
}

/// `JSONParser.parse_text`: flattened strings from raw JSON text.
pub fn parse_text(content: &str) -> Result<Entries, ParserError> {
    load_json_content(content)
        .map(|data| flatten(&data))
        .map_err(syntax_error)
}

/// `JSONParser(path).parse()`.
pub fn parse_file(path: &Path) -> Result<Entries, ParserError> {
    let content = pytext::read_text(path).map_err(ParserError::Read)?;
    parse_text(&content)
}

/// `JSONParser._update_nested_values`: replace string leaves whose
/// flattened key has a translation (metadata keys included).
fn update_nested(value: &mut Json, flat: &Entries, prefix: &str) {
    match value {
        Json::Object(map) => {
            for (key, item) in map.iter_mut() {
                let new_key = child_key(prefix, key);
                update_leaf(item, flat, new_key);
            }
        }
        Json::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                update_leaf(item, flat, index_key(prefix, index));
            }
        }
        _ => {}
    }
}

fn update_leaf(item: &mut Json, flat: &Entries, key: String) {
    match item {
        Json::Str(text) => {
            if let Some(translated) = flat.get(&key) {
                text.clone_from(translated);
            }
        }
        Json::Object(_) | Json::Array(_) => update_nested(item, flat, &key),
        _ => {}
    }
}

/// The text `JSONParser.dump` writes: the original structure (or the flat
/// data, when the original does not load) with translated leaves, indented
/// by four.
pub fn dump_text(original_content: &str, data: &Entries) -> String {
    let mut structure = match load_json_content(original_content) {
        Ok(map) => Json::Object(map),
        Err(_) => pyjson::object_of(data),
    };
    update_nested(&mut structure, data, "");
    pyjson::dumps_indent(&structure, 4)
}

/// `JSONParser(path, original_path).dump(data)`.
pub fn dump_file(
    path: &Path,
    original_path: Option<&Path>,
    data: &Entries,
) -> Result<(), ParserError> {
    let source = original_path.unwrap_or(path);
    let original = pytext::read_text(source).map_err(ParserError::Read)?;
    pytext::write_text(path, &dump_text(&original, data)).map_err(ParserError::Write)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(pairs: &[(&str, &str)]) -> Entries {
        pairs
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    #[test]
    fn recovers_trailing_commas_and_comments() {
        assert_eq!(
            parse_text("{\"a\": \"x\",\n}").unwrap(),
            entries(&[("a", "x")])
        );
        assert_eq!(
            parse_text("{\n  // note\n  \"a\": \"x\" // tail\n}").unwrap(),
            entries(&[("a", "x")])
        );
        assert!(matches!(
            parse_text("{\"a\": }"),
            Err(ParserError::Syntax(_))
        ));
    }

    #[test]
    fn flattens_nested_and_prunes_metadata() {
        let parsed = parse_text(
            r#"{"_comment":"x","a":{"b":"1","_meta":{"c":"2"},"l":["p",{"q":"r"},3]},"n":1}"#,
        )
        .unwrap();
        assert_eq!(
            parsed,
            entries(&[("a.b", "1"), ("a.l[0]", "p"), ("a.l[1].q", "r")])
        );
    }

    #[test]
    fn top_level_array_is_a_metadata_root() {
        assert!(parse_text(r#"["a","b"]"#).unwrap().is_empty());
    }

    #[test]
    fn dump_fills_the_original_structure() {
        let text = dump_text(
            r#"{"a":"A","n":{"b":"B","k":2}}"#,
            &entries(&[("n.b", "비"), ("zzz", "ignored")]),
        );
        assert_eq!(
            text,
            "{\n    \"a\": \"A\",\n    \"n\": {\n        \"b\": \"비\",\n        \"k\": 2\n    }\n}"
        );
        assert_eq!(
            dump_text("not json", &entries(&[("a", "가")])),
            "{\n    \"a\": \"가\"\n}"
        );
    }
}
