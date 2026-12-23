//! Lang JSON, flattened to dotted keys; write-back fills the original
//! structure.
//!
//! Mod authors ship hand-edited JSON, so reading is lenient in the ways
//! real files need: a byte-order mark is ignored, tabs read as spaces (a
//! raw tab inside a string would otherwise reject the file), and when the
//! text does not parse, trailing commas, then `//` comments, then both at
//! once are removed before trying again. A key given twice keeps its first
//! position and its last value, as Minecraft's own loader ends up with the
//! last value.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::{Entries, ParserError, is_metadata_key};

/// A string (kept) or a comma right before `]`/`}` (dropped).
static TRAILING_COMMA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"("(?:\\?.)*?")|,\s*([\]}])"#).expect("trailing comma pattern compiles")
});

static COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*//.*$|//.*$").expect("comment pattern compiles"));

pub type Object = Map<String, Value>;

fn as_object(value: Value) -> Object {
    match value {
        Value::Object(map) => map,
        other => Object::from_iter([("_root".to_owned(), other)]),
    }
}

/// `content` without its comments; a `//` inside a string, such as a link,
/// is text.
fn without_comments(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                out.push(c);
                out.extend(chars.next());
                continue;
            }
            '"' => quoted = !quoted,
            '/' if !quoted && chars.peek() == Some(&'/') => {
                while chars.next_if(|&c| c != '\n').is_some() {}
                continue;
            }
            '/' if !quoted && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

/// The document as an object: as written, then without trailing commas,
/// then without `//` comments, then without either. A non-object root sits
/// under `_root`, a metadata key, so it yields no entries.
pub fn load_json_content(content: &str) -> Result<Object, serde_json::Error> {
    let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let content = content.replace('\t', " ");
    if let Ok(value) = serde_json::from_str(&content) {
        return Ok(as_object(value));
    }
    let fixed = TRAILING_COMMA_RE.replace_all(&content, "${1}${2}");
    if let Ok(value) = serde_json::from_str(&fixed) {
        return Ok(as_object(value));
    }
    let cleaned = COMMENT_RE.replace_all(&content, "");
    if let Ok(value) = serde_json::from_str(&cleaned) {
        return Ok(as_object(value));
    }
    let bare = without_comments(&content);
    serde_json::from_str(&TRAILING_COMMA_RE.replace_all(&bare, "${1}${2}")).map(as_object)
}

/// String leaves under dotted / indexed keys, metadata subtrees pruned.
pub fn flatten(data: &Object) -> Entries {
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

fn flatten_object(data: &Object, prefix: &str, result: &mut Entries) {
    for (key, value) in data {
        if is_metadata_key(key) {
            continue;
        }
        flatten_value(value, child_key(prefix, key), result);
    }
}

fn flatten_value(value: &Value, key: String, result: &mut Entries) {
    match value {
        Value::String(text) => {
            result.insert(key, text.clone());
        }
        Value::Object(map) => flatten_object(map, &key, result),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                flatten_value(item, index_key(&key, index), result);
            }
        }
        _ => {}
    }
}

/// Flattened strings from raw JSON text.
pub fn parse_text(content: &str) -> Result<Entries, ParserError> {
    load_json_content(content)
        .map(|data| flatten(&data))
        .map_err(|error| ParserError::Syntax(format!("Invalid JSON syntax: {error}")))
}

/// Replace string leaves whose flattened key has a translation (metadata
/// keys included).
fn update_nested(value: &mut Value, flat: &Entries, prefix: &str) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                update_leaf(item, flat, child_key(prefix, key));
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                update_leaf(item, flat, index_key(prefix, index));
            }
        }
        _ => {}
    }
}

fn update_leaf(item: &mut Value, flat: &Entries, key: String) {
    match item {
        Value::String(text) => {
            if let Some(translated) = flat.get(&key) {
                text.clone_from(translated);
            }
        }
        Value::Object(_) | Value::Array(_) => update_nested(item, flat, &key),
        _ => {}
    }
}

/// Pretty JSON with the given indent; non-ASCII text is written as is.
pub fn to_pretty(value: &Value, indent: usize) -> String {
    use serde::Serialize;
    let indent = " ".repeat(indent);
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut out = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    value
        .serialize(&mut serializer)
        .expect("a Value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// A flat string mapping as a JSON object, in order.
pub fn object_of<'a>(entries: impl IntoIterator<Item = (&'a String, &'a String)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// The original structure (or the flat data, when the original does not
/// load) with translated leaves, indented by four.
pub fn dump_text(original_content: &str, data: &Entries) -> String {
    dump(original_content, data, None)
}

/// An override replaces the entire locale file, unlike an in-game pack
/// stack. Keep target-only fields and leave untranslated slots as installed.
pub(crate) fn dump_preserving_target(original: &str, target: &str, data: &Entries) -> String {
    dump(original, data, load_json_content(target).ok())
}

fn dump(original_content: &str, data: &Entries, target: Option<Object>) -> String {
    let mut structure = match load_json_content(original_content) {
        Ok(map) => Value::Object(map),
        Err(_) => object_of(data),
    };
    if let Some(target) = target {
        merge_target(&mut structure, Value::Object(target));
    }
    update_nested(&mut structure, data, "");
    to_pretty(&structure, 4)
}

fn merge_target(original: &mut Value, target: Value) {
    match (original, target) {
        (Value::Object(original), Value::Object(target)) => {
            for (key, value) in target {
                if is_metadata_key(&key) {
                    continue;
                }
                match original.entry(key) {
                    serde_json::map::Entry::Occupied(mut entry) => {
                        merge_target(entry.get_mut(), value);
                    }
                    serde_json::map::Entry::Vacant(entry) => {
                        entry.insert(value);
                    }
                }
            }
        }
        (Value::Array(original), Value::Array(target)) => {
            for (index, item) in target.into_iter().enumerate() {
                if let Some(value) = original.get_mut(index) {
                    merge_target(value, item);
                } else {
                    original.push(item);
                }
            }
        }
        (original @ Value::String(_), target @ Value::String(_)) => *original = target,
        _ => {}
    }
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
        assert_eq!(
            parse_text(
                "{ /* \"old\": */\n  \"a\": \"see \\\"https://x.net\\\"\", // a link, kept\n  \"b\": \"y\", // tail\n}"
            )
            .unwrap(),
            entries(&[("a", "see \"https://x.net\""), ("b", "y")])
        );
        assert!(matches!(
            parse_text("{\"a\": }"),
            Err(ParserError::Syntax(_))
        ));
    }

    #[test]
    fn bom_tabs_and_duplicate_keys() {
        assert_eq!(
            parse_text("\u{FEFF}{\"a\": \"x\"}").unwrap(),
            entries(&[("a", "x")])
        );
        assert_eq!(
            parse_text("{\"a\": \"x\ty\"}").unwrap(),
            entries(&[("a", "x y")])
        );
        assert_eq!(
            parse_text(r#"{"a": "1", "b": "2", "a": "3"}"#).unwrap(),
            entries(&[("a", "3"), ("b", "2")])
        );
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
