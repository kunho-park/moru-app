//! Language-file parsers (`engine/src/moru_engine/parsers`): lang JSON and
//! legacy `.lang`, read into flat `key → text` maps and written back.

pub mod json;
pub mod lang;

use std::fmt;
use std::io;
use std::path::Path;

use indexmap::IndexMap;

/// Flat translatable strings in file order.
pub type Entries = IndexMap<String, String>;

/// `parsers.base.is_metadata_key`: any dot segment starting with `_` is a
/// note to the pack author (`"_comment"`, `"tooltips._comment"`), never
/// text.
pub fn is_metadata_key(key: &str) -> bool {
    key.split('.').any(|segment| segment.starts_with('_'))
}

/// `ParseError` / `DumpError`: the message after Python's
/// `"Failed to parse {path}: "` / `"Failed to dump to {path}: "` prefix.
#[derive(Debug)]
pub enum ParserError {
    Read(io::Error),
    /// Content that no recovery step makes valid; the message is Python's.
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

/// Which parser `BaseParser.create_parser` picks for a file, by suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Lang,
}

impl Format {
    /// The lang formats among the parser registry's suffixes.
    pub fn for_path(path: &Path) -> Option<Format> {
        Format::for_suffix(&crate::pypath::suffix(&path.to_string_lossy()))
    }

    pub fn for_suffix(suffix: &str) -> Option<Format> {
        match crate::pytext::lower(suffix).as_str() {
            ".json" => Some(Format::Json),
            ".lang" => Some(Format::Lang),
            _ => None,
        }
    }

    /// `parse_text`: entries from contents already in memory (JSON
    /// recovery and comment keys included, `#PARSE_ESCAPES` honoured).
    pub fn parse_text(self, text: &str) -> Result<Entries, ParserError> {
        match self {
            Format::Json => json::parse_text(text),
            Format::Lang => Ok(lang::parse_text(text)),
        }
    }

    /// `parser.parse()`.
    pub fn parse(self, path: &Path) -> Result<Entries, ParserError> {
        match self {
            Format::Json => json::parse_file(path),
            Format::Lang => lang::parse_file(path),
        }
    }

    /// `parser.dump(data)` with `original_path` as the template.
    pub fn dump(
        self,
        path: &Path,
        original_path: Option<&Path>,
        data: &Entries,
    ) -> Result<(), ParserError> {
        match self {
            Format::Json => json::dump_file(path, original_path, data),
            Format::Lang => lang::dump_file(path, original_path, data),
        }
    }
}

/// Every suffix `BaseParser.get_supported_extensions()` lists, in
/// registration order (`parsers/__init__.py` import order).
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
