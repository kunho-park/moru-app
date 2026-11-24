//! Content-handler routing (`handlers/base.py` `create_default_registry`).
//!
//! The scanner keeps a file only when some handler claims it, so every
//! handler's `can_handle` is reproduced here to classify files the way v1
//! does. Extraction is ported for the language handler (lang JSON and
//! `.lang`); the quest/book/script handlers (FTB Quests, Patchouli, KubeJS,
//! quest JSON) are classified only.

use std::path::Path;

use crate::parsers::{Entries, Format, ParserError};
use crate::pypath;
use crate::pytext;

/// One registered handler, in registry order (priority, then
/// registration).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Handler {
    FtbQuests,
    KubeJsDisplayName,
    Patchouli,
    Origins,
    PuffishSkills,
    TConstruct,
    TheVaultQuest,
    BetterQuesting,
    Heracles,
    Language,
}

impl Handler {
    /// `create_default_registry().handlers`, highest priority first; equal
    /// priorities keep registration order (`list.sort` is stable).
    pub const REGISTRY: [Handler; 10] = [
        Handler::FtbQuests,
        Handler::KubeJsDisplayName,
        Handler::Patchouli,
        Handler::Origins,
        Handler::PuffishSkills,
        Handler::TConstruct,
        Handler::TheVaultQuest,
        Handler::BetterQuesting,
        Handler::Heracles,
        Handler::Language,
    ];

    /// `ContentHandler.name`.
    pub fn name(self) -> &'static str {
        match self {
            Handler::FtbQuests => "ftbquests",
            Handler::KubeJsDisplayName => "kubejs_display_name",
            Handler::Patchouli => "patchouli",
            Handler::Origins => "origins",
            Handler::PuffishSkills => "puffish_skills",
            Handler::TConstruct => "tconstruct",
            Handler::TheVaultQuest => "the_vault_quest",
            Handler::BetterQuesting => "betterquesting",
            Handler::Heracles => "heracles",
            Handler::Language => "language",
        }
    }

    /// `handler.can_handle(Path(path))`.
    pub fn can_handle(self, path: &str) -> bool {
        let path = pypath::normalize(path);
        let lowered = || pytext::lower(&path.replace('\\', "/"));
        let suffix = || pytext::lower(&pypath::suffix(&path));
        let any_in = |patterns: &[&str]| {
            let lowered = lowered();
            patterns.iter().any(|pattern| lowered.contains(pattern))
        };
        match self {
            Handler::FtbQuests => {
                matches!(suffix().as_str(), ".snbt" | ".nbt" | ".json5")
                    && any_in(&["/ftbquests/", "/config/ftbquests/"])
            }
            Handler::KubeJsDisplayName => {
                // `path.as_posix()` keeps backslashes on POSIX.
                let normalized = pytext::lower(&path);
                let in_kubejs =
                    normalized.starts_with("kubejs/") || normalized.contains("/kubejs/");
                in_kubejs && matches!(suffix().as_str(), ".js" | ".ts")
            }
            Handler::Patchouli => any_in(&["/patchouli_books/"]) && patchouli_language_ok(&path),
            Handler::Origins => any_in(&["/origins/", "/powers/", "/origin_layers/"]),
            Handler::PuffishSkills => {
                any_in(&["/puffish_skills/categories/"])
                    && matches!(
                        pypath::name(&path).as_str(),
                        "definitions.json" | "category.json"
                    )
            }
            Handler::TConstruct => any_in(&["/tconstruct/book/"]),
            Handler::TheVaultQuest => suffix() == ".json" && any_in(&["/config/the_vault/quest/"]),
            Handler::BetterQuesting => {
                suffix() == ".json"
                    && (pytext::lower(&pypath::name(&path)) == "defaultquests.json"
                        || any_in(&["/betterquesting/"]))
            }
            Handler::Heracles => suffix() == ".json" && any_in(&["/heracles/quests/"]),
            Handler::Language => {
                let name = pytext::lower(&pypath::name(&path));
                match suffix().as_str() {
                    ".json" => is_locale_basename(&name),
                    ".lang" => is_locale_basename(&name) || lowered().contains("/lang/"),
                    _ => false,
                }
            }
        }
    }
}

/// `HandlerRegistry.get_handler`: the first handler claiming the path.
pub fn handler_for(path: &str) -> Option<Handler> {
    Handler::REGISTRY
        .into_iter()
        .find(|handler| handler.can_handle(path))
}

/// Python `$` without MULTILINE: the end, or just before a final `\n`.
fn at_end(rest: &str) -> bool {
    rest.is_empty() || rest == "\n"
}

fn is_locale_chunk(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 5
        && bytes[0].is_ascii_lowercase()
        && bytes[1].is_ascii_lowercase()
        && bytes[2] == b'_'
        && bytes[3].is_ascii_lowercase()
        && bytes[4].is_ascii_lowercase()
}

/// `^[a-z]{2}_[a-z]{2}$`.
pub fn is_locale_part(part: &str) -> bool {
    part.len() >= 5 && part.is_char_boundary(5) && is_locale_chunk(&part[..5]) && at_end(&part[5..])
}

/// `LanguageHandler._LOCALE_BASENAME_RE`: `^[a-z]{2}_[a-z]{2}\.(?:json|lang)$`.
fn is_locale_basename(name: &str) -> bool {
    if name.len() < 5 || !name.is_char_boundary(5) || !is_locale_chunk(&name[..5]) {
        return false;
    }
    let rest = &name[5..];
    [".json", ".lang"]
        .iter()
        .any(|ext| rest.strip_prefix(ext).is_some_and(at_end))
}

/// `PatchouliHandler.can_handle` past the path pattern: the first locale
/// folder after `patchouli_books` must be `en_us`; no locale folder is fine.
fn patchouli_language_ok(path: &str) -> bool {
    let unified = path.replace('\\', "/");
    let parts: Vec<&str> = unified.split('/').collect();
    let Some(index) = parts.iter().position(|&part| part == "patchouli_books") else {
        return false;
    };
    match parts[index + 1..].iter().find(|part| is_locale_part(part)) {
        Some(part) => *part == "en_us",
        None => true,
    }
}

/// `LanguageHandler.extract`: the parser picked by suffix; a file that
/// does not parse yields nothing (v1 logs the error and moves on).
pub fn extract_language(path: &Path) -> Result<Entries, ParserError> {
    match Format::for_path(path) {
        Some(format) => format.parse(path),
        None => Ok(Entries::new()),
    }
}

/// [`extract_language`] for contents already read: `name` only picks the
/// parser. Pass text decoded the way v1 reads files — lossy UTF-8 with
/// universal newlines ([`pytext::universal_newlines`]) for files on disk,
/// lossy UTF-8 alone for zip members.
pub fn extract_language_text(name: &str, text: &str) -> Result<Entries, ParserError> {
    match Format::for_suffix(&pypath::suffix(name)) {
        Some(format) => format.parse_text(text),
        None => Ok(Entries::new()),
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn extraction_from_contents_picks_the_parser_by_name() {
        let json =
            extract_language_text("assets/x/lang/en_us.json", r#"{"a": "A", "_c": "skip",}"#)
                .unwrap();
        assert_eq!(
            json.into_iter().collect::<Vec<_>>(),
            [("a".to_owned(), "A".to_owned())]
        );
        let lang = extract_language_text("en_US.lang", "#PARSE_ESCAPES\nb=x\\ny\n").unwrap();
        assert_eq!(lang["b"], "x\ny");
        assert!(
            extract_language_text("notes.txt", "a=b")
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_order_decides_overlaps() {
        assert_eq!(
            handler_for("/p/kubejs/assets/a/lang/en_us.json"),
            Some(Handler::Language)
        );
        assert_eq!(
            handler_for("/p/config/ftbquests/quests/c.snbt"),
            Some(Handler::FtbQuests)
        );
        assert_eq!(
            handler_for("/p/kubejs/server_scripts/x.js"),
            Some(Handler::KubeJsDisplayName)
        );
        assert_eq!(
            handler_for("/p/data/x/origins/a.png"),
            Some(Handler::Origins)
        );
        assert_eq!(handler_for("/p/patchouli_books/b/ko_kr/e.json"), None);
        assert_eq!(
            handler_for("/p/patchouli_books/b/en_us/e.json"),
            Some(Handler::Patchouli)
        );
        assert_eq!(handler_for("/p/config/foo.json"), None);
        assert_eq!(
            handler_for("/p/resources/bq/lang/en_US.lang"),
            Some(Handler::Language)
        );
        assert_eq!(
            handler_for("/p/x/defaultquests.json"),
            Some(Handler::BetterQuesting)
        );
    }
}
