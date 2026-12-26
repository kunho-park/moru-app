//! Content-handler routing: which handler owns a file, by its path.
//!
//! Only claim a path when a template-aware reader and writer can handle it.

use crate::parsers::{Entries, Format, ParserError, SUPPORTED_EXTENSIONS};

/// One handler, in priority order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Handler {
    /// The text of a Minecraft map, which is in its save and not in a file.
    World,
    FtbQuests,
    KubeJsDisplayName,
    Menu,
    Datapack,
    Guide,
    Patchouli,
    Origins,
    PuffishSkills,
    TConstruct,
    TheVaultQuest,
    BetterQuesting,
    Heracles,
    Language,
}

/// `(relative root, file_type)` for every place a pack can be installed.
pub const PACK_ROOTS: [(&str, &str); 6] = [
    ("resourcepacks", "resourcepacks"),
    ("openloader/resources", "resourcepacks"),
    ("paxi/resourcepacks", "resourcepacks"),
    ("datapacks", "datapacks"),
    ("openloader/data", "datapacks"),
    ("paxi/datapacks", "datapacks"),
];

/// Directory fragments a jar member must contain to be read.
const DIR_FILTER_WHITELIST: [&str; 6] = [
    "lang/",
    "assets/",
    "data/",
    "kubejs/",
    "config/",
    "patchouli_books/",
];

/// Jar directories that never hold text, except in the advancements, loot
/// tables and structures the datapack handler claims before this filter.
const EXCLUDED_JAR_DIRS: [&str; 16] = [
    "/recipes/",
    "/tags/",
    "/loot_tables/",
    "/advancements/",
    "/structures/",
    "/worldgen/",
    "/dimension/",
    "/dimension_type/",
    "\\recipes\\",
    "\\tags\\",
    "\\loot_tables\\",
    "\\advancements\\",
    "\\structures\\",
    "\\worldgen\\",
    "\\dimension\\",
    "\\dimension_type\\",
];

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
    pub const REGISTRY: [Handler; 14] = [
        Handler::World,
        Handler::FtbQuests,
        Handler::KubeJsDisplayName,
        Handler::Menu,
        Handler::Datapack,
        Handler::Guide,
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
            Handler::World => "map",
            Handler::FtbQuests => "ftbquests",
            Handler::KubeJsDisplayName => "kubejs_display_name",
            Handler::Menu => "menu",
            Handler::Datapack => "datapack",
            Handler::Guide => "guide",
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
            Handler::World => crate::world::is_rows(&path[1..]),
            Handler::Menu => crate::structured::menu::accepts(path),
            Handler::Datapack => crate::structured::datapack::accepts(path),
            Handler::Guide => crate::structured::guide::accepts(path),
            Handler::FtbQuests => {
                (matches!(suffix().as_str(), ".snbt" | ".nbt" | ".json5")
                    && any_in(&["/ftbquests/", "/config/ftbquests/"]))
                    || ftb_object_text_locale(path).is_some()
            }
            Handler::KubeJsDisplayName => {
                path.to_lowercase().contains("/kubejs/")
                    && matches!(suffix().as_str(), ".js" | ".ts")
            }
            Handler::Patchouli => any_in(&["/patchouli_books/"]),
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
    if is_language_file(path) {
        return Some(Handler::Language);
    }
    Handler::REGISTRY
        .into_iter()
        .find(|handler| handler.can_handle(path))
}

/// A Minecraft locale code (`[a-z0-9_]+`).
pub fn is_locale(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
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

/// Whether it is at the place the game has for language files,
/// `assets/<mod>/lang/<code>.json`. The mod may be called what another handler
/// looks for, as Origins is.
fn is_language_file(path: &str) -> bool {
    let assets = path.rsplit(['/', '\\']).nth(3);
    lang_filename_locale(path).is_some()
        && assets.is_some_and(|folder| folder.eq_ignore_ascii_case("assets"))
}

/// The locale slot in `lang/<code>.json` or `.lang`. A regionless code like
/// `bar` is meaningful here, not when it happens to name a mod or a folder.
pub(crate) fn lang_filename_locale(path: &str) -> Option<std::ops::Range<usize>> {
    let (dir, file) = path.rsplit_once(['/', '\\'])?;
    if !dir.rsplit(['/', '\\']).next()?.eq_ignore_ascii_case("lang") {
        return None;
    }
    let (code, ext) = file.rsplit_once('.')?;
    let quest_table = (ext.eq_ignore_ascii_case("snbt") || ext.eq_ignore_ascii_case("json5"))
        && dir
            .rsplit(['/', '\\'])
            .nth(1)
            .is_some_and(|s| s.eq_ignore_ascii_case("quests"))
        && dir
            .rsplit(['/', '\\'])
            .nth(2)
            .is_some_and(|s| s.eq_ignore_ascii_case("ftbquests"));
    if !ext.eq_ignore_ascii_case("json") && !ext.eq_ignore_ascii_case("lang") && !quest_table {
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

/// Legacy FTB Quests resolves the selected locale by object ID, not chapter name.
fn ftb_object_text_locale(path: &str) -> Option<std::ops::Range<usize>> {
    let mut parts = path.rsplit(['/', '\\']);
    let file = parts.next()?;
    let (id, ext) = file.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("txt")
        || id.len() != 8
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let locale = parts.next()?;
    if !is_locale(locale)
        || !parts.next()?.eq_ignore_ascii_case("text")
        || parts.next()?.is_empty()
        || !parts.next()?.eq_ignore_ascii_case("ftbquests")
        || !parts.next()?.eq_ignore_ascii_case("config")
    {
        return None;
    }
    let end = path.len() - file.len() - 1;
    Some(end - locale.len()..end)
}

/// Locale slots for pairing and target paths. Bare words such as `bar` or
/// `tok` must not turn a namespace, mod jar, or item ID into a locale.
pub(crate) fn path_locale(path: &str) -> Option<std::ops::Range<usize>> {
    if let Some(range) = lang_filename_locale(path).or_else(|| ftb_object_text_locale(path)) {
        return Some(range);
    }
    let mut at = 0;
    let mut seen = "";
    let mut after_book = false;
    let mut expect_locale = false;
    for part in path.split(['/', '\\']) {
        if expect_locale {
            let lower = part.to_ascii_lowercase();
            let recognized = if let Some((lang, region)) = lower.split_once('_') {
                (2..=4).contains(&lang.len())
                    && (2..=4).contains(&region.len())
                    && lang
                        .bytes()
                        .chain(region.bytes())
                        .all(|c| c.is_ascii_alphabetic())
            } else {
                matches!(
                    lower.as_str(),
                    "bar"
                        | "brb"
                        | "enp"
                        | "enws"
                        | "esan"
                        | "isv"
                        | "ksh"
                        | "lmo"
                        | "lzh"
                        | "nah"
                        | "ovd"
                        | "pls"
                        | "qid"
                        | "rpr"
                        | "sxu"
                        | "szl"
                        | "tok"
                        | "vro"
                )
            };
            if recognized {
                return Some(at..at + part.len());
            }
        }
        expect_locale = after_book || part.eq_ignore_ascii_case("lang");
        after_book = part.eq_ignore_ascii_case("patchouli_books")
            || (seen.eq_ignore_ascii_case("tconstruct") && part.eq_ignore_ascii_case("book"));
        at += part.len() + 1;
        seen = part;
    }
    None
}

/// Byte ranges of locale-shaped chunks: `xx_yy` not preceded by a letter
/// or digit and followed by `/`, `\`, `.` or the end.
pub(crate) fn locale_chunks(text: &str) -> Vec<(usize, usize)> {
    if let Some(range) = path_locale(text) {
        return vec![(range.start, range.end)];
    }
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at + 5 <= bytes.len() {
        let boundary =
            at == 0 || !(bytes[at - 1].is_ascii_lowercase() || bytes[at - 1].is_ascii_digit());
        let end = at + 5;
        if boundary
            && locale_at(bytes, at)
            && matches!(bytes.get(end), None | Some(b'/' | b'\\' | b'.'))
        {
            found.push((at, end));
            at = end;
        } else {
            at += 1;
        }
    }
    found
}

pub(crate) fn locale_at(bytes: &[u8], at: usize) -> bool {
    bytes.get(at..at + 5).is_some_and(|chunk| match chunk {
        [a, b, b'_', c, d] => [a, b, c, d].iter().all(|x| x.is_ascii_lowercase()),
        _ => false,
    })
}

/// Whether a jar member is worth reading: a supported extension, inside a
/// folder that can hold text, outside the data folders that never do.
pub(crate) fn should_read_from_jar(entry: &str) -> bool {
    if crate::structured::datapack::accepts(entry) || crate::structured::guide::accepts(entry) {
        return true;
    }
    let Some((stem, extension)) = file_name(entry).rsplit_once('.') else {
        return false;
    };
    if stem.is_empty()
        || !SUPPORTED_EXTENSIONS
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(&ext[1..]))
    {
        return false;
    }
    let lowered = entry.to_lowercase();
    if EXCLUDED_JAR_DIRS.iter().any(|dir| lowered.contains(dir)) {
        return false;
    }
    DIR_FILTER_WHITELIST.iter().any(|dir| lowered.contains(dir))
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
        assert_eq!(
            handler_for("mods/a.jar!/assets/origins/lang/en_us.json"),
            Some(Handler::Language)
        );
        assert_eq!(
            handler_for("patchouli_books/b/ko_kr/e.json"),
            Some(Handler::Patchouli)
        );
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
