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

use super::{Picks, Reasons};
use crate::handlers::Handler;
use crate::parsers::Entries;
use crate::parsers::json::{self, Object};
use crate::placeholder::{self, Kind, ProtectedText};

pub(super) fn extract(handler: Handler, path: &str, bytes: &[u8]) -> Result<Entries, String> {
    let mut entries = Entries::new();
    walk(handler, path, bytes, &mut |id, text| {
        entries.insert(id.to_owned(), text.clone());
    })?;
    Ok(entries)
}

pub(super) fn apply(
    handler: Handler,
    path: &str,
    bytes: &[u8],
    picks: &mut Picks<'_>,
) -> Result<Vec<u8>, String> {
    let document = walk(handler, path, bytes, &mut |id, text| {
        if let Some(target) = picks.take(id, text) {
            target.clone_into(text);
        }
    })?;
    Ok(json::to_pretty(&Value::Object(document), 4).into_bytes())
}

/// The document after every text slot went through `slot`.
fn walk(
    handler: Handler,
    path: &str,
    bytes: &[u8],
    slot: &mut dyn FnMut(&str, &mut String),
) -> Result<Object, String> {
    let mut document = load(path, bytes)?;
    Walk {
        id: String::new(),
        slot,
    }
    .visit(handler, path, &mut document)
    .map_err(|error| format!("{path}: {error}"))?;
    Ok(document)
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

struct Walk<'a> {
    id: String,
    slot: &'a mut dyn FnMut(&str, &mut String),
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
        if let Value::String(text) = value
            && kind.accepts(text)
        {
            (self.slot)(&self.id, text);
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
}

/// Translations arrive with placeholders already restored: every macro, tag
/// and link target has to come back exactly, wherever the words put it.
pub(super) fn check(
    handler: Handler,
    key: &str,
    source: &str,
    target: &str,
    reasons: &mut Reasons,
) {
    let (before, after) = (markup(source), markup(target));
    reasons.literals(
        literals(source, before.as_ref()),
        literals(target, after.as_ref()),
    );
    if handler == Handler::Patchouli && key.starts_with("components[") {
        let variables = |text| TEMPLATE_VARIABLE.find_iter(text).map(|m| m.as_str());
        reasons.literals(variables(source), variables(target));
    }
}

fn markup(text: &str) -> Option<ProtectedText> {
    (text.contains("$(") || text.contains('<')).then(|| placeholder::protect(text))
}

fn literals<'a>(text: &'a str, markup: Option<&'a ProtectedText>) -> impl Iterator<Item = &'a str> {
    let spans = move || {
        markup
            .into_iter()
            .flat_map(|markup| &markup.placeholders)
            .filter(|span| {
                span.kind == Kind::Tag || span.original.starts_with("$(") || span.original == "/$"
            })
            .map(|span| span.original.as_str())
    };
    // A link inside a macro or tag changes with it.
    let links = link_targets(text).filter(move |link| !spans().any(|span| span.contains(link)));
    spans().chain(links)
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
