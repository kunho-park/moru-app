//! `parsers/lang.py`: Minecraft 1.12 `key=value` files, with the
//! `#PARSE_ESCAPES` directive honoured on read and echoed on write.

use std::path::Path;

use super::{Entries, ParserError, is_metadata_key};
use crate::pyjson::{self, Json};
use crate::pyre;
use crate::pytext;

pub const PARSE_ESCAPES_DIRECTIVE: &str = "#PARSE_ESCAPES";

fn is_directive(line: &str) -> bool {
    pytext::upper(pyre::strip(line)) == PARSE_ESCAPES_DIRECTIVE
}

/// `LangParser.parse_text`.
pub fn parse_text(text: &str) -> Entries {
    let lines = pytext::splitlines(text);
    let parse_escapes = lines.iter().any(|line| is_directive(line));
    let mut mapping = Entries::new();
    for line in lines {
        let line = pyre::strip(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = pyre::strip(key);
        let value = pyre::strip(value);
        if is_metadata_key(key) {
            continue;
        }
        let parsed = if parse_escapes {
            match pyjson::loads(&format!("\"{value}\"")) {
                Ok(Json::Str(unescaped)) => unescaped,
                _ => value.to_owned(),
            }
        } else {
            value.to_owned()
        };
        mapping.insert(key.to_owned(), parsed);
    }
    mapping
}

/// `LangParser(path).parse()`.
pub fn parse_file(path: &Path) -> Result<Entries, ParserError> {
    let text = pytext::read_text(path).map_err(ParserError::Read)?;
    Ok(parse_text(&text))
}

/// `LangParser._has_parse_escapes_directive`: any text-mode line of the
/// file, stripped, is the directive. An unreadable file has none.
pub fn has_parse_escapes_directive(source: &Path) -> bool {
    pytext::read_text(source)
        .map(|text| text.split('\n').any(is_directive))
        .unwrap_or(false)
}

/// The text `LangParser.dump` writes: sorted `key=value` lines, the
/// directive first when the source declared it.
pub fn dump_text(data: &Entries, parse_escapes: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    if parse_escapes {
        lines.push(PARSE_ESCAPES_DIRECTIVE.to_owned());
        lines.push(String::new());
    }
    let mut items: Vec<(&String, &String)> = data.iter().collect();
    items.sort();
    for (key, value) in items {
        let escaped = if parse_escapes {
            let mut quoted = String::new();
            pyjson::encode_str(value, &mut quoted);
            quoted[1..quoted.len() - 1].to_owned()
        } else {
            value.replace('\r', "\\r").replace('\n', "\\n")
        };
        lines.push(format!("{key}={escaped}"));
    }
    lines.join("\n")
}

/// `LangParser(path, original_path).dump(data)`.
pub fn dump_file(
    path: &Path,
    original_path: Option<&Path>,
    data: &Entries,
) -> Result<(), ParserError> {
    let parse_escapes = has_parse_escapes_directive(original_path.unwrap_or(path));
    pytext::write_text(path, &dump_text(data, parse_escapes)).map_err(ParserError::Write)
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

    // tests/test_lang_parser.py
    #[test]
    fn plain_lang_keeps_backslash_escapes_literal() {
        assert_eq!(
            parse_text("message=Line\\nTwo\n"),
            entries(&[("message", "Line\\nTwo")])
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
        assert_eq!(
            pytext::splitlines(&dumped),
            ["path=C:\\\\mods", "quote=Say \"hi\""]
        );
    }

    #[test]
    fn unparseable_escapes_keep_the_raw_value() {
        let parsed = parse_text("#PARSE_ESCAPES\na=x\"y\nb=\\q\n_c=skip\nnoequals\n");
        assert_eq!(parsed, entries(&[("a", "x\"y"), ("b", "\\q")]));
    }
}
