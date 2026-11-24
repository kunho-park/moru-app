//! Language-file parsers: lang JSON and legacy `.lang`, read into flat
//! `key → text` maps and written back.

pub mod json;
pub mod lang;

use std::fmt;
use std::io;
use std::path::Path;

use indexmap::IndexMap;

/// Flat translatable strings in file order.
pub type Entries = IndexMap<String, String>;

/// Any dot segment starting with `_` is a note to the pack author
/// (`"_comment"`, `"tooltips._comment"`), never text.
pub fn is_metadata_key(key: &str) -> bool {
    key.split('.').any(|segment| segment.starts_with('_'))
}

#[derive(Debug)]
pub enum ParserError {
    Read(io::Error),
    /// Content that no recovery step makes valid.
    Syntax(String),
    Write(io::Error),
}

impl fmt::Display for ParserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParserError::Read(error) => write!(f, "Could not read file: {error}"),
            ParserError::Syntax(message) => f.write_str(message),
            ParserError::Write(error) => write!(f, "Could not write file: {error}"),
        }
    }
}

impl std::error::Error for ParserError {}

/// Which parser reads a file, by suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Lang,
}

impl Format {
    /// The format a file name's extension selects, in any case.
    pub fn for_path(path: impl AsRef<Path>) -> Option<Format> {
        let extension = path.as_ref().extension()?.to_str()?;
        if extension.eq_ignore_ascii_case("json") {
            Some(Format::Json)
        } else if extension.eq_ignore_ascii_case("lang") {
            Some(Format::Lang)
        } else {
            None
        }
    }

    /// Entries from contents already in memory (JSON recovery and comment
    /// keys included, `#PARSE_ESCAPES` honoured).
    pub fn parse_text(self, text: &str) -> Result<Entries, ParserError> {
        match self {
            Format::Json => json::parse_text(text),
            Format::Lang => Ok(lang::parse_text(text)),
        }
    }

    pub fn parse(self, path: &Path) -> Result<Entries, ParserError> {
        let bytes = std::fs::read(path).map_err(ParserError::Read)?;
        self.parse_text(&crate::text::decode(&bytes))
    }

    /// The text of `data` in this format, shaped after `original` (the
    /// source file's text: its JSON structure, its `.lang` escape
    /// directive).
    pub fn dump_text(self, original: &str, data: &Entries) -> String {
        match self {
            Format::Json => json::dump_text(original, data),
            Format::Lang => lang::dump_text(data, lang::has_parse_escapes_directive(original)),
        }
    }

    /// [`Format::dump_text`] written to `path`.
    pub fn dump(self, path: &Path, original: &str, data: &Entries) -> Result<(), ParserError> {
        std::fs::write(path, self.dump_text(original, data)).map_err(ParserError::Write)
    }
}

/// Every extension some content handler reads.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    ".js", ".ts", ".json5", ".json", ".lang", ".nbt", ".dat", ".snbt", ".txt", ".xml",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_keys_are_leading_underscore_segments() {
        assert!(is_metadata_key("_comment"));
        assert!(is_metadata_key("tooltips._comment"));
        assert!(!is_metadata_key("block.minecraft.oak_log"));
        assert!(!is_metadata_key("tab_all"));
    }
}
