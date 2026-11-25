//! Data-only JSON handlers. Extraction and write-back visit the same text
//! slots; incoming translation keys never determine which fields get edited.

mod select;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::fmt::Write;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::handlers::Handler;
use crate::parsers::Entries;
use crate::parsers::json::{self, Object};
use crate::placeholder::{self, Kind};

pub(super) fn extract(handler: Handler, path: &str, bytes: &[u8]) -> Result<Entries, String> {
    let mut document = load(path, bytes)?;
    let mut entries = Entries::new();
    Walk {
        id: String::new(),
        operation: Operation::Extract(&mut entries),
    }
    .visit(handler, path, &mut document)
    .map_err(|error| format!("{path}: {error}"))?;
    Ok(entries)
}

pub(super) fn apply(
    handler: Handler,
    path: &str,
    bytes: &[u8],
    translated: &Entries,
) -> Result<Vec<u8>, String> {
    let mut document = load(path, bytes)?;
    Walk {
        id: String::new(),
        operation: Operation::Apply(translated),
    }
    .visit(handler, path, &mut document)
    .map_err(|error| format!("{path}: {error}"))?;
    Ok(json::to_pretty(&Value::Object(document), 4).into_bytes())
}

// The lang parser's comment recovery is not string-aware. Remove only real
// comments on the recovery path, so links and quoted template data survive.
static LINE_COMMENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)("(?:\\.|[^"\\])*")|//[^\r\n]*"#).expect("JSON comment pattern")
});

fn load(path: &str, bytes: &[u8]) -> Result<Object, String> {
    let content = std::str::from_utf8(bytes).map_err(|error| format!("{path}: {error}"))?;
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    match serde_json::from_str::<Object>(content) {
        Ok(document) => Ok(document),
        Err(error) => {
            let content = if content.contains("//") {
                LINE_COMMENTS.replace_all(content, "${1}")
            } else {
                Cow::Borrowed(content)
            };
            // Do not serialize the lang parser's synthetic `_root` wrapper.
            if !content.trim_start().starts_with('{') {
                return Err(format!("{path}: expected a JSON object: {error}"));
            }
            json::load_json_content(&content)
                .map_err(|error| format!("{path}: invalid JSON: {error}"))
        }
    }
}

type WalkResult = Result<(), String>;

enum Operation<'a> {
    Extract(&'a mut Entries),
    Apply(&'a Entries),
}

struct Walk<'a> {
    id: String,
    operation: Operation<'a>,
}

#[derive(Clone, Copy)]
enum Text {
    Prose,
    Hermes,
    PatchouliTemplate,
}

impl Walk<'_> {
    fn field(&mut self, key: &str, visit: impl FnOnce(&mut Self) -> WalkResult) -> WalkResult {
        let start = self.id.len();
        if start != 0 {
            self.id.push('.');
        }
        // Keep v1's dotted/indexed ids for ordinary keys. A literal dotted
        // key (e.g. a skill id) must not collide with a nested property.
        if key.is_empty() {
            self.id.push_str(r"\e");
        }
        for ch in key.chars() {
            if matches!(ch, '\\' | '.' | '[' | ']') {
                self.id.push('\\');
            }
            self.id.push(ch);
        }
        let result = visit(self);
        self.id.truncate(start);
        result
    }

    fn items(
        &mut self,
        value: &mut Value,
        mut visit: impl FnMut(&mut Self, &mut Value) -> WalkResult,
    ) -> WalkResult {
        if let Value::Array(items) = value {
            let start = self.id.len();
            for (index, item) in items.iter_mut().enumerate() {
                write!(&mut self.id, "[{index}]").expect("writing to a String");
                let result = visit(self, item);
                self.id.truncate(start);
                result?;
            }
        }
        Ok(())
    }

    fn text(&mut self, value: &mut Value, kind: Text) -> WalkResult {
        let Value::String(source) = value else {
            return Ok(());
        };
        if !kind.accepts(source) {
            return Ok(());
        }
        match &mut self.operation {
            Operation::Extract(entries) => {
                entries.insert(self.id.clone(), source.clone());
            }
            Operation::Apply(translations) => {
                if let Some(target) = translations.get(&self.id)
                    && source.as_str() != target.as_str()
                {
                    if !kind.preserves_markup(source, target) {
                        return Err(format!(
                            "translation of {} changed a markup or link literal",
                            self.id
                        ));
                    }
                    source.clone_from(target);
                }
            }
        }
        Ok(())
    }
}

impl Text {
    fn accepts(self, value: &str) -> bool {
        let value = value.trim();
        if value.is_empty() || is_translation_key(value) || is_resource_reference(value) {
            return false;
        }
        match self {
            Self::Prose => true,
            Self::Hermes => !value.contains("<translate>"),
            Self::PatchouliTemplate => !TEMPLATE_BINDING.is_match(value),
        }
    }

    /// Translations arrive with placeholders already restored. Keep the
    /// exact literals, but allow translated phrases to move intact spans.
    fn preserves_markup(self, source: &str, target: &str) -> bool {
        fn markup(text: &str) -> Option<placeholder::ProtectedText> {
            (text.contains("$(") || text.contains('<')).then(|| placeholder::protect(text))
        }
        fn literals(value: &Option<placeholder::ProtectedText>) -> impl Iterator<Item = &str> {
            value.iter().flat_map(|protected| {
                protected.placeholders.iter().filter_map(|span| {
                    let literal = span.original.as_str();
                    (span.kind == Kind::Tag || literal.starts_with("$(")).then_some(literal)
                })
            })
        }
        let before = markup(source);
        let after = markup(target);
        same_literals(literals(&before), literals(&after))
            && same_literals(link_targets(source), link_targets(target))
            && (!matches!(self, Self::PatchouliTemplate)
                || same_literals(
                    TEMPLATE_VARIABLE.find_iter(source).map(|m| m.as_str()),
                    TEMPLATE_VARIABLE.find_iter(target).map(|m| m.as_str()),
                ))
    }
}

fn same_literals<'a>(
    before: impl Iterator<Item = &'a str>,
    after: impl Iterator<Item = &'a str>,
) -> bool {
    let mut before: Vec<_> = before.collect();
    let mut after: Vec<_> = after.collect();
    if before != after && before.len() == after.len() {
        before.sort_unstable();
        after.sort_unstable();
    }
    before == after
}

static LINK_TARGET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\]\(\s*(?:<([^>\r\n]+)>|([^\s()]+))(?:[ \t]+"[^"\r\n]*")?\s*\)|https?://[^\s<>()\[\]"']+"#)
        .expect("link target pattern")
});
static TEMPLATE_VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"#[A-Za-z0-9_][A-Za-z0-9_.-]*(?:->[a-z]+)*#").expect("template variable pattern")
});
static TEMPLATE_BINDING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A#[A-Za-z0-9_][A-Za-z0-9_.-]*(?:->[a-z]+)*#?\z")
        .expect("template binding pattern")
});

fn link_targets(text: &str) -> impl Iterator<Item = &str> {
    (text.contains("](") || text.contains("://"))
        .then_some(text)
        .into_iter()
        .flat_map(|text| {
            LINK_TARGET.captures_iter(text).map(|captures| {
                if let Some(target) = captures.get(1).or_else(|| captures.get(2)) {
                    target.as_str()
                } else {
                    captures
                        .get(0)
                        .expect("full link match")
                        .as_str()
                        .trim_end_matches(['.', ',', ';', '!', '?'])
                }
            })
        })
}

/// v1's lang-key shape: at least two lettered segments, accepting numeric
/// segments in between. `mod.quests.1.title` is a key; `v1.20.1` is not.
fn is_translation_key(text: &str) -> bool {
    if !text.as_bytes().first().is_some_and(u8::is_ascii_lowercase) {
        return false;
    }
    let mut lettered = 0;
    for segment in text.split('.') {
        let mut has_letter = false;
        if segment.is_empty() {
            return false;
        }
        for byte in segment.bytes() {
            match byte {
                b'a'..=b'z' => has_letter = true,
                b'0'..=b'9' | b'_' => {}
                _ => return false,
            }
        }
        if has_letter {
            lettered += 1;
        }
    }
    lettered >= 2
}

fn is_resource_reference(text: &str) -> bool {
    fn resource_char(b: u8) -> bool {
        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
    }
    if (text.starts_with("https://") || text.starts_with("http://"))
        && !text.contains(char::is_whitespace)
    {
        return true;
    }
    text.split_once(':').is_some_and(|(namespace, path)| {
        !namespace.is_empty()
            && !path.is_empty()
            && namespace.bytes().all(resource_char)
            && path.bytes().all(|b| resource_char(b) || b == b'/')
    })
}
