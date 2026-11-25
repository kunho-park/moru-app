//! Parse JS/TS without running it. Only rewrite literal text in documented
//! display positions; leave executable expressions in the original script.

use crate::{parsers::Entries, placeholder};
use std::ops::Range;
use tree_sitter::{Node, Parser, Tree};

mod context;
mod text;

use text::{Candidate, Field, candidates, raw_text};

#[cfg(test)]
mod tests;

const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024;
const MAX_SCRIPT_DEPTH: u32 = 512;

pub(super) fn extract(path: &str, bytes: &[u8]) -> Result<Entries, String> {
    inspect(path, bytes, false).map(|(entries, _)| entries)
}

/// Gather editable literals and manual review locations in one syntax parse.
pub(crate) fn scan(path: &str, bytes: &[u8]) -> Result<(Entries, Vec<String>), String> {
    inspect(path, bytes, true)
}

#[cfg(test)]
pub(crate) fn dynamic_candidates(path: &str, bytes: &[u8]) -> Result<Vec<String>, String> {
    scan(path, bytes).map(|(_, review)| review)
}

fn inspect(
    path: &str,
    bytes: &[u8],
    review_dynamic: bool,
) -> Result<(Entries, Vec<String>), String> {
    let source = script_source(bytes)?;
    let tree = parse(&mut parser(path)?, source)?;
    let mut entries = Entries::new();
    let mut review = Vec::new();
    visit(&tree, source, |site, ordinal| {
        if let Some(reason) = site.review {
            if review_dynamic {
                review.push(format!(
                    "line {}: {} — {reason}",
                    site.node.start_position().row + 1,
                    site.field.review_name()
                ));
            }
        } else if let Some(text) = raw_text(source, site.node) {
            entries.insert(key(site.field, ordinal), text.to_owned());
        }
        Ok(())
    })?;
    Ok((entries, review))
}

pub(super) fn apply(path: &str, bytes: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    let source = script_source(bytes)?;
    let mut parser = parser(path)?;
    let tree = parse(&mut parser, source)?;
    let mut output = String::new();
    let mut copied = 0;
    visit(&tree, source, |site, ordinal| {
        if site.review.is_some() {
            return Ok(());
        }
        let Some(original) = raw_text(source, site.node) else {
            return Ok(());
        };
        let key = key(site.field, ordinal);
        let Some(text) = translated
            .get(&key)
            .filter(|text| text.as_str() != original)
        else {
            return Ok(());
        };
        let body = body_range(site.node);
        if body.start < copied {
            return Err("overlapping KubeJS text slots".into());
        }
        if !same_placeholders(original, text) {
            return Err(format!("{key}: protected placeholders changed"));
        }
        if copied == 0 {
            output.reserve(source.len());
        }
        output.push_str(&source[copied..body.start]);
        write_body(&mut output, source, site.node, text)
            .map_err(|error| format!("{key}: {error}"))?;
        copied = body.end;
        Ok(())
    })?;
    if copied == 0 {
        return Ok(bytes.to_vec());
    }
    output.push_str(&source[copied..]);
    if output.len() > MAX_SCRIPT_BYTES {
        return Err("translated KubeJS script exceeds 16 MiB".into());
    }
    // The input uses raw JS escapes for legacy compatibility. Check that a
    // translation hasn't e.g. introduced an incomplete Unicode escape.
    parse(&mut parser, &output)?;
    Ok(output.into_bytes())
}

fn script_source(bytes: &[u8]) -> Result<&str, String> {
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err("KubeJS script exceeds 16 MiB".into());
    }
    std::str::from_utf8(bytes).map_err(|error| format!("invalid KubeJS UTF-8: {error}"))
}

fn parser(path: &str) -> Result<Parser, String> {
    let mut parser = Parser::new();
    let language = match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some(ext) if ext.eq_ignore_ascii_case("ts") => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        Some(ext) if ext.eq_ignore_ascii_case("js") => tree_sitter_javascript::LANGUAGE,
        _ => return Err("unsupported KubeJS file extension".into()),
    };
    parser
        .set_language(&language.into())
        .map_err(|error| format!("could not load KubeJS syntax grammar: {error}"))?;
    Ok(parser)
}

fn parse(parser: &mut Parser, source: &str) -> Result<Tree, String> {
    let tree = parser
        .parse(source, None)
        .ok_or("could not parse KubeJS script")?;
    let mut node = tree.root_node();
    if node.has_error() {
        let mut cursor = node.walk();
        while !node.is_error() && !node.is_missing() {
            let Some(child) = node.children(&mut cursor).find(Node::has_error) else {
                break;
            };
            node = child;
        }
        let pos = node.start_position();
        return Err(format!(
            "invalid KubeJS syntax at {}:{}",
            pos.row + 1,
            pos.column + 1
        ));
    }
    Ok(tree)
}

fn key(field: Field, ordinal: usize) -> String {
    format!("{}.{ordinal:04}", field.key())
}

fn visit(
    tree: &Tree,
    source: &str,
    mut visit: impl FnMut(Candidate<'_>, usize) -> Result<(), String>,
) -> Result<(), String> {
    let mut ordinals = [0; Field::COUNT];
    for site in candidates(tree, source)? {
        let ordinal = &mut ordinals[site.field as usize];
        if site.has_slot() {
            *ordinal += 1;
        }
        visit(site, *ordinal)?;
    }
    Ok(())
}

fn body_range(literal: Node<'_>) -> Range<usize> {
    literal.start_byte() + 1..literal.end_byte() - 1
}

fn same_placeholders(original: &str, translated: &str) -> bool {
    // Plain prose doesn't need placeholder matching or allocation.
    let marker = ['$', '%', '§', '&', '{', '<', '\\'];
    if !original.contains(marker) && !translated.contains(marker) {
        return true;
    }
    let mut before = placeholder::protect(original).placeholders;
    let mut after = placeholder::protect(translated).placeholders;
    if before.len() != after.len() {
        return false;
    }
    before.sort_unstable_by(|a, b| a.original.cmp(&b.original));
    after.sort_unstable_by(|a, b| a.original.cmp(&b.original));
    before
        .iter()
        .zip(&after)
        .all(|(a, b)| a.original == b.original)
}

fn write_body(
    output: &mut String,
    source: &str,
    literal: Node<'_>,
    mut remaining: &str,
) -> Result<(), &'static str> {
    let quote = char::from(source.as_bytes()[literal.start_byte()]);
    let mut escaped = false;
    while let Some(c) = remaining.chars().next() {
        if quote == '`' && !escaped && remaining.starts_with("${") {
            return Err("unexpected template interpolation");
        }
        if let Some(replacement) = match c {
            '\n' => Some("\\n"),
            '\r' => Some("\\r"),
            '\u{2028}' => Some("\\u2028"),
            '\u{2029}' => Some("\\u2029"),
            _ => None,
        } {
            output.push_str(replacement);
        } else {
            if c == quote && !escaped {
                output.push('\\');
            }
            output.push(c);
        }
        escaped = c == '\\' && !escaped;
        remaining = &remaining[c.len_utf8()..];
    }
    if escaped {
        output.push('\\');
    }
    Ok(())
}
