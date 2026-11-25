//! Content-handler routing: which handler owns a file, by its path.
//!
//! The scanner keeps a file only when some handler claims it. Extraction
//! exists for the language handler (lang JSON and `.lang`); the quest,
//! book and script handlers (FTB Quests, Patchouli, KubeJS, quest JSON)
//! are classified only.

use crate::parsers::{Entries, Format, ParserError};

/// One handler, in priority order.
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

/// The last path component.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The lowercased extension with its dot (`.json`), or empty.
pub fn suffix(path: &str) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => name[dot..].to_lowercase(),
        _ => String::new(),
    }
}

impl Handler {
    /// Highest priority first: the first handler that claims a path owns
    /// it.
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

    /// Whether the handler reads the file at `path`, a scan path
    /// (`config/x.json`, `mods/a.jar!/assets/…`) or an absolute one.
    pub fn can_handle(self, path: &str) -> bool {
        // Patterns are written for a path below some folder (`/config/…`),
        // so a modpack-relative path gets a leading slash.
        let rooted;
        let path = if path.starts_with('/') {
            path
        } else {
            rooted = format!("/{path}");
            &rooted
        };
        let lowered = || path.replace('\\', "/").to_lowercase();
        let any_in = |patterns: &[&str]| {
            let lowered = lowered();
            patterns.iter().any(|pattern| lowered.contains(pattern))
        };
        let suffix = || suffix(path);
        let name = file_name(path);
        match self {
            Handler::FtbQuests => {
                matches!(suffix().as_str(), ".snbt" | ".nbt" | ".json5")
                    && any_in(&["/ftbquests/", "/config/ftbquests/"])
            }
            Handler::KubeJsDisplayName => {
                path.to_lowercase().contains("/kubejs/")
                    && matches!(suffix().as_str(), ".js" | ".ts")
            }
            Handler::Patchouli => any_in(&["/patchouli_books/"]) && patchouli_language_ok(path),
            Handler::Origins => any_in(&["/origins/", "/powers/", "/origin_layers/"]),
            Handler::PuffishSkills => {
                any_in(&["/puffish_skills/categories/"])
                    && matches!(name, "definitions.json" | "category.json")
            }
            Handler::TConstruct => any_in(&["/tconstruct/book/"]),
            Handler::TheVaultQuest => suffix() == ".json" && any_in(&["/config/the_vault/quest/"]),
            Handler::BetterQuesting => {
                suffix() == ".json"
                    && (name.to_lowercase() == "defaultquests.json"
                        || any_in(&["/betterquesting/"]))
            }
            Handler::Heracles => suffix() == ".json" && any_in(&["/heracles/quests/"]),
            Handler::Language => {
                let name = name.to_lowercase();
                match suffix().as_str() {
                    ".json" => is_locale_basename(&name) || lang_filename_locale(path).is_some(),
                    ".lang" => is_locale_basename(&name) || lowered().contains("/lang/"),
                    _ => false,
                }
            }
        }
    }
}

/// The first handler claiming the path.
pub fn handler_for(path: &str) -> Option<Handler> {
    Handler::REGISTRY
        .into_iter()
        .find(|handler| handler.can_handle(path))
}

/// `xx_yy`: two lowercase ASCII letters, `_`, two more.
pub fn is_locale_part(part: &str) -> bool {
    let bytes = part.as_bytes();
    bytes.len() == 5
        && bytes[0].is_ascii_lowercase()
        && bytes[1].is_ascii_lowercase()
        && bytes[2] == b'_'
        && bytes[3].is_ascii_lowercase()
        && bytes[4].is_ascii_lowercase()
}

/// `xx_yy.json` or `xx_yy.lang`.
fn is_locale_basename(name: &str) -> bool {
    name.split_at_checked(5)
        .is_some_and(|(locale, rest)| is_locale_part(locale) && matches!(rest, ".json" | ".lang"))
}

/// The locale slot in `lang/<code>.json` or `.lang`. A regionless code like
/// `bar` is meaningful here, not when it happens to name a mod or a folder.
pub(crate) fn lang_filename_locale(path: &str) -> Option<std::ops::Range<usize>> {
    let (dir, file) = path.rsplit_once(['/', '\\'])?;
    if !dir.rsplit(['/', '\\']).next()?.eq_ignore_ascii_case("lang") {
        return None;
    }
    let (code, ext) = file.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("json") && !ext.eq_ignore_ascii_case("lang") {
        return None;
    }
    let (language, subtag) = code
        .split_once('_')
        .map_or((code, None), |(s, t)| (s, Some(t)));
    if !(2..=4).contains(&language.len())
        || !language.bytes().all(|c| c.is_ascii_alphabetic())
        || subtag.is_some_and(|s| {
            !(2..=4).contains(&s.len()) || !s.bytes().all(|c| c.is_ascii_alphanumeric())
        })
    {
        return None;
    }
    let start = dir.len() + 1;
    Some(start..start + code.len())
}

/// Past the path pattern, a Patchouli book file counts when the first
/// locale folder after `patchouli_books` is `en_us`, or there is none.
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

/// The language handler's entries for a file's text; `name` picks the
/// parser. A file no lang parser reads yields nothing.
pub fn extract_language_text(name: &str, text: &str) -> Result<Entries, ParserError> {
    match Format::for_path(file_name(name)) {
        Some(format) => format.parse_text(text),
        None => Ok(Entries::new()),
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn registry_order_decides_overlaps() {
        assert_eq!(
            handler_for("kubejs/assets/a/lang/en_us.json"),
            Some(Handler::Language)
        );
        assert_eq!(
            handler_for("config/ftbquests/quests/c.snbt"),
            Some(Handler::FtbQuests)
        );
        assert_eq!(
            handler_for("kubejs/server_scripts/x.js"),
            Some(Handler::KubeJsDisplayName)
        );
        assert_eq!(
            handler_for("mods/a.jar!/data/x/origins/a.png"),
            Some(Handler::Origins)
        );
        assert_eq!(handler_for("patchouli_books/b/ko_kr/e.json"), None);
        assert_eq!(
            handler_for("patchouli_books/b/en_us/e.json"),
            Some(Handler::Patchouli)
        );
        assert_eq!(handler_for("config/foo.json"), None);
        assert_eq!(
            handler_for("resources/bq/lang/en_US.lang"),
            Some(Handler::Language)
        );
        assert_eq!(
            handler_for("x/defaultquests.json"),
            Some(Handler::BetterQuesting)
        );
        assert_eq!(
            handler_for("config/the_vault/quest/a.json"),
            Some(Handler::TheVaultQuest)
        );
    }

    #[test]
    fn suffixes_and_names() {
        assert_eq!(suffix("a/b.JSON"), ".json");
        assert_eq!(suffix("a/.json"), "");
        assert_eq!(suffix("a/b."), "");
        assert_eq!(file_name("mods/a.jar!/x/y.json"), "y.json");
    }
}
