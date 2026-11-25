//! The glossary CSV both the app and moru.gg read and write:
//! `source,target,key_scope,origin`, patterns inside one `key_scope` cell
//! joined by `;`.

use super::{TermOrigin, TermRule, normalize_key_scope};

/// Separator written between patterns in one `key_scope` cell. A comma is
/// the CSV delimiter, and moru-web splits the cell on `;`.
pub const KEY_SCOPE_SEPARATOR: &str = ";";

/// Minimal quoted CSV: `""` escapes, commas and newlines inside quotes,
/// CRLF. Rows with only blank cells are dropped.
pub fn parse(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            row.push(std::mem::take(&mut field));
        } else if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(ch);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    rows
}

fn field(value: &str) -> String {
    if value.contains(['"', ',', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// A `key_scope` cell. Lenient in: files the old app wrote joined patterns
/// with `", "`, moru-web writes `;`, and a real pattern holds neither a
/// comma nor whitespace.
pub fn parse_key_scope(cell: &str) -> Vec<String> {
    normalize_key_scope(cell.split(|c: char| c == ';' || c == ',' || c.is_whitespace()))
}

/// The CSV text of `terms`, header first.
pub fn build(terms: &[TermRule]) -> String {
    let mut lines = vec!["source,target,key_scope,origin".to_owned()];
    for term in terms {
        lines.push(
            [
                field(&term.source),
                field(&term.target),
                field(&term.key_scope.join(KEY_SCOPE_SEPARATOR)),
                field(term.origin.as_str()),
            ]
            .join(","),
        );
    }
    lines.join("\n")
}

/// Terms from parsed rows. Named columns when a header row has `source` and
/// `target`; otherwise columns 0 and 1 of a headerless `source,target`
/// file, imported unscoped and manual. Rows missing either side are
/// skipped. The origin column is kept, so a round trip does not turn
/// synced rows into manual copies.
pub fn terms(rows: &[Vec<String>]) -> Vec<TermRule> {
    let header: Vec<String> = rows
        .first()
        .map(|row| row.iter().map(|cell| cell.trim().to_lowercase()).collect())
        .unwrap_or_default();
    let position = |name: &str| header.iter().position(|cell| cell == name);
    let (start, source_at, target_at, scope_at, origin_at) =
        match (position("source"), position("target")) {
            (Some(source), Some(target)) => {
                (1, source, target, position("key_scope"), position("origin"))
            }
            _ => (0, 0, 1, None, None),
        };
    let cell = |row: &[String], at: usize| {
        row.get(at)
            .map_or("", |value| value.as_str())
            .trim()
            .to_owned()
    };
    rows.iter()
        .skip(start)
        .filter_map(|row| {
            let source = cell(row, source_at);
            let target = cell(row, target_at);
            if source.is_empty() || target.is_empty() {
                return None;
            }
            let origin = origin_at.map_or(TermOrigin::Manual, |at| {
                TermOrigin::parse_lenient(&cell(row, at))
            });
            let scope = scope_at
                .map(|at| parse_key_scope(&cell(row, at)))
                .unwrap_or_default();
            Some(TermRule::new(source, target, origin).with_scope(scope))
        })
        .collect()
}
