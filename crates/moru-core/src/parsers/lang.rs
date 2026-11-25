//! Minecraft 1.12 `key=value` files, with the `#PARSE_ESCAPES` directive
//! honoured on read and echoed on write.
//!
//! Reading follows the game: one entry per line (`\n`, `\r\n` or `\r`),
//! `#` starts a comment, the first `=` splits key from value and both are
//! trimmed. Under `#PARSE_ESCAPES` (anywhere in the file) values are JSON
//! string escapes; a value that does not unescape is kept as written.

use super::{Entries, is_metadata_key};

pub const PARSE_ESCAPES_DIRECTIVE: &str = "#PARSE_ESCAPES";

fn is_directive(line: &str) -> bool {
    line.trim().to_uppercase() == PARSE_ESCAPES_DIRECTIVE
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r'])
}

/// Whether any line of `text` is the escape directive.
pub fn has_parse_escapes_directive(text: &str) -> bool {
    lines(text).any(is_directive)
}

pub fn parse_text(text: &str) -> Entries {
    let parse_escapes = has_parse_escapes_directive(text);
    let mut mapping = Entries::new();
    for line in lines(text) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if is_metadata_key(key) {
            continue;
        }
        let parsed = if parse_escapes {
            serde_json::from_str::<String>(&format!("\"{value}\""))
                .unwrap_or_else(|_| value.to_owned())
        } else {
            value.to_owned()
        };
        mapping.insert(key.to_owned(), parsed);
    }
    mapping
}

/// Sorted `key=value` lines, the directive first when the source declared
/// it.
pub fn dump_text(data: &Entries, parse_escapes: bool) -> String {
    dump_entries(data.iter(), parse_escapes)
}

pub(crate) fn dump_preserving_target(original: &str, target: &str, data: &Entries) -> String {
    let existing = parse_text(target);
    dump_entries(
        data.iter()
            .chain(existing.iter().filter(|(key, _)| !data.contains_key(*key))),
        has_parse_escapes_directive(original) || has_parse_escapes_directive(target),
    )
}

fn dump_entries<'a>(
    items: impl Iterator<Item = (&'a String, &'a String)>,
    parse_escapes: bool,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    if parse_escapes {
        lines.push(PARSE_ESCAPES_DIRECTIVE.to_owned());
        lines.push(String::new());
    }
    let mut items: Vec<_> = items.collect();
    items.sort();
    for (key, value) in items {
        let escaped = if parse_escapes {
            let quoted = serde_json::to_string(value).expect("a string always serializes");
            quoted[1..quoted.len() - 1].to_owned()
        } else {
            value.replace('\r', "\\r").replace('\n', "\\n")
        };
        lines.push(format!("{key}={escaped}"));
    }
    lines.join("\n")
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
    fn plain_lang_keeps_backslash_escapes_literal() {
        assert_eq!(
            parse_text("message=Line\\nTwo\r\nother = x \rlast=y"),
            entries(&[("message", "Line\\nTwo"), ("other", "x"), ("last", "y")])
        );
    }

    #[test]
    fn parse_escapes_directive_is_honored_anywhere() {
        let source = "# generated header\nplain=One\n#PARSE_ESCAPES\nmessage=Line\\nTwo\n";
        assert_eq!(parse_text(source)["message"], "Line\nTwo");
        let dumped = dump_text(
            &entries(&[("plain", "하나"), ("message", "첫 줄\n둘째 줄")]),
            true,
        );
        assert!(dumped.starts_with("#PARSE_ESCAPES\n"));
        assert!(dumped.contains("message=첫 줄\\n둘째 줄"));
    }

    #[test]
    fn plain_lang_dump_does_not_json_escape_quotes_or_paths() {
        let dumped = dump_text(
            &entries(&[("quote", "Say \"hi\""), ("path", "C:\\\\mods")]),
            false,
        );
        assert_eq!(dumped, "path=C:\\\\mods\nquote=Say \"hi\"");
    }

    #[test]
    fn unparseable_escapes_keep_the_raw_value() {
        let parsed = parse_text("#PARSE_ESCAPES\na=x\"y\nb=\\q\n_c=skip\nnoequals\n");
        assert_eq!(parsed, entries(&[("a", "x\"y"), ("b", "\\q")]));
    }
}
