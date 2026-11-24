//! Tool-call argument parsing (omp `utils/tool-call-arguments.ts`).

use serde_json::{Map, Value};

/// Raw argument text kept in a parse-error diagnostic.
const INVALID_ARGUMENTS_RAW_LIMIT: usize = 512;

/// Final arguments of a streamed tool call. Empty text is `{}`; text that is
/// not JSON even after closing what the stream left open becomes the
/// `__parseError`/`__rawJson` diagnostic omp uses, so a broken call never runs
/// with half its keys.
pub fn parse_tool_call_arguments(raw: &str) -> Map<String, Value> {
    if raw.trim().is_empty() {
        return Map::new();
    }
    let error = match serde_json::from_str::<Value>(raw) {
        Ok(value) => return into_object(value),
        Err(error) => error,
    };
    if let Some(value) =
        repair(raw).and_then(|repaired| serde_json::from_str::<Value>(&repaired).ok())
    {
        return into_object(value);
    }
    let mut diagnostic = Map::new();
    diagnostic.insert("__parseError".into(), Value::String(error.to_string()));
    diagnostic.insert("__rawJson".into(), Value::String(bound_raw(raw)));
    diagnostic
}

fn into_object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        Value::Null => Map::new(),
        other => {
            let mut wrapped = Map::new();
            wrapped.insert("value".into(), other);
            wrapped
        }
    }
}

fn bound_raw(raw: &str) -> String {
    let chars = raw.chars().count();
    if chars <= INVALID_ARGUMENTS_RAW_LIMIT {
        return raw.to_owned();
    }
    let head: String = raw.chars().take(INVALID_ARGUMENTS_RAW_LIMIT).collect();
    format!(
        "{head}… [truncated {} chars]",
        chars - INVALID_ARGUMENTS_RAW_LIMIT
    )
}

/// Closes an unterminated string and open containers, and drops trailing
/// commas — the damage a cut-off stream or a sloppy model leaves.
fn repair(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len() + 8);
    let mut stack = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for ch in raw.chars() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                trim_trailing_comma(&mut out);
                if stack.pop() != Some(ch) {
                    return None;
                }
            }
            _ => {}
        }
        out.push(ch);
    }
    if in_string {
        if escaped {
            out.pop();
        }
        out.push('"');
    }
    while let Some(close) = stack.pop() {
        trim_trailing_comma(&mut out);
        let trimmed = out.trim_end();
        if trimmed.ends_with(':') {
            out.truncate(trimmed.len());
            out.push_str("null");
        }
        out.push(close);
    }
    Some(out)
}

fn trim_trailing_comma(out: &mut String) {
    let trimmed_len = out.trim_end().len();
    if out[..trimmed_len].ends_with(',') {
        out.truncate(trimmed_len - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_repairs() {
        assert_eq!(Value::Object(parse_tool_call_arguments("")), json!({}));
        assert_eq!(
            Value::Object(parse_tool_call_arguments(r#"{"term":"Head"}"#)),
            json!({"term": "Head"})
        );
        assert_eq!(
            Value::Object(parse_tool_call_arguments(r#"{"term":"He"#)),
            json!({"term": "He"})
        );
        assert_eq!(
            Value::Object(parse_tool_call_arguments(r#"{"a":[1,2,],"b":"#)),
            json!({"a": [1, 2], "b": null})
        );
        let broken = parse_tool_call_arguments("not json");
        assert!(broken.contains_key("__parseError"));
        assert_eq!(broken["__rawJson"], "not json");
    }
}
