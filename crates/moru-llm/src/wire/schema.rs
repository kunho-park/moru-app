//! Tool parameter schemas on the wire.
//!
//! omp runs every schema through a large normalizer (`utils/schema/*`). moru's
//! tools are its own, small and already plain JSON Schema, so only the two
//! transforms providers insist on are kept: OpenAI strict mode (every object
//! closed, every property required) and Anthropic's closed objects.

use serde_json::{Map, Value};

/// The schema with `additionalProperties: false` on every object, when it can
/// be strict at all: objects whose properties are not all required cannot,
/// and the tool is then sent without `strict`.
pub fn strict(schema: &Value) -> Option<Value> {
    let mut schema = schema.clone();
    close_objects(&mut schema, true).then_some(schema)
}

/// Anthropic closes every object schema; optional properties stay optional.
pub fn anthropic(schema: &Value) -> Value {
    let mut object = schema.as_object().cloned().unwrap_or_default();
    object.insert("type".into(), Value::String("object".into()));
    if !object.get("properties").is_some_and(Value::is_object) {
        object.insert("properties".into(), Value::Object(Map::new()));
    }
    let required: Vec<Value> = object
        .get("required")
        .and_then(Value::as_array)
        .map(|required| {
            required
                .iter()
                .filter(|name| name.is_string())
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    object.insert("required".into(), Value::Array(required));
    let mut schema = Value::Object(object);
    close_objects(&mut schema, false);
    schema
}

/// Adds `additionalProperties: false` to object nodes. With `require_all`,
/// reports whether every property of every object is required.
fn close_objects(node: &mut Value, require_all: bool) -> bool {
    let Some(object) = node.as_object_mut() else {
        return true;
    };
    let mut strict_ok = true;
    let is_object = object.get("type").and_then(Value::as_str) == Some("object")
        || object.contains_key("properties");
    if is_object {
        if require_all {
            let required: Vec<&str> = object
                .get("required")
                .and_then(Value::as_array)
                .map(|names| names.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let all_required = object
                .get("properties")
                .and_then(Value::as_object)
                .is_none_or(|properties| {
                    properties
                        .keys()
                        .all(|key| required.contains(&key.as_str()))
                });
            strict_ok &= all_required;
            if object
                .get("additionalProperties")
                .is_some_and(|value| value != &Value::Bool(false))
            {
                strict_ok = false;
            }
        }
        object
            .entry("additionalProperties")
            .or_insert(Value::Bool(false));
    }
    if let Some(Value::Object(properties)) = object.get_mut("properties") {
        for property in properties.values_mut() {
            strict_ok &= close_objects(property, require_all);
        }
    }
    for key in ["items", "anyOf", "oneOf", "allOf", "prefixItems"] {
        match object.get_mut(key) {
            Some(Value::Array(items)) => {
                for item in items {
                    strict_ok &= close_objects(item, require_all);
                }
            }
            Some(item @ Value::Object(_)) => strict_ok &= close_objects(item, require_all),
            _ => {}
        }
    }
    for key in ["$defs", "definitions"] {
        if let Some(Value::Object(definitions)) = object.get_mut(key) {
            for definition in definitions.values_mut() {
                strict_ok &= close_objects(definition, require_all);
            }
        }
    }
    strict_ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_needs_every_property_required() {
        let all = json!({"type":"object","properties":{"a":{"type":"string"}},"required":["a"]});
        assert_eq!(
            strict(&all),
            Some(
                json!({"type":"object","properties":{"a":{"type":"string"}},"required":["a"],"additionalProperties":false})
            )
        );
        let optional = json!({"type":"object","properties":{"a":{"type":"string"}}});
        assert_eq!(strict(&optional), None);
    }
}
