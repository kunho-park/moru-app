//! Display strings a mod hardcodes in Java, where no lang file can reach.
//!
//! Some mods build player-facing text with `Component.literal("…")`
//! instead of a key in `assets/<ns>/lang/en_us.json`. No language-file
//! tool, resource pack or hand translation can change that text, and
//! players read the English that remains as a moru bug, so the scan names
//! it instead.
//!
//! The report is deliberately narrow. A jar's constant pool holds
//! thousands of strings, almost all logger messages, registry ids, NBT keys
//! and resource paths; a prose heuristic over them measured about 14%
//! precision, and a list that is wrong six times in seven teaches people to
//! ignore it. Two shapes are reported:
//!
//! * **component**: the literal parses as a serialized text component
//!   (`{"text": …}`, `{"extra": […]}`), Mojang's wire format for display
//!   text, which a logger message never has. 22 of 22 across 49 real jars,
//!   none in the 47 that do not hardcode.
//! * **associated**: a multi-word literal in a class that already produced
//!   a component hit. That class is proven to hardcode display text, so
//!   its short Title Case labels (book titles, boss names) are display
//!   text too; alone they are indistinguishable from internal constants.
//!
//! Three exclusions carry the precision and none is optional:
//!
//! * Only `CONSTANT_String` entries are literals; method names, field names
//!   and descriptors share the Utf8 pool.
//! * Lang *providers* are muted: a datagen class such as `ENUSProvider`
//!   holds book text as literals because it generates `en_us.json`. This
//!   rule alone removed 123 wrong findings from two mods in the sample.
//! * A candidate the mod's own `en_us` already holds is dropped: exactly, as
//!   a substring (javac splits `"a " + x` into fragments), or by its
//!   placeholder-normalised head (a provider's `%1$s` is substituted by the
//!   time it reaches the lang file).

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::class_file::parse_constant_pool;
use crate::archive::Archive;

/// Hard ceiling on the strings kept for one mod: a pathological jar cannot
/// turn the scan record into megabytes. [`HardcodedMod::count`] keeps the
/// real number.
pub const MAX_STRINGS_PER_MOD: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardcodedKind {
    /// A serialized text component.
    Component,
    /// A multi-word label in a class that produced a component.
    Associated,
}

/// One display string found in compiled code rather than a lang file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardcodedString {
    /// The English as players see it.
    pub text: String,
    /// The declaring class entry, e.g. `com/example/mod/Books.class`.
    pub class_name: String,
    pub kind: HardcodedKind,
}

/// What one jar's classes hold, kept with the scan record: `count` strings
/// (an empty list when it hardcodes nothing) and the version its metadata
/// declares.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardcodedVerdict {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strings: Vec<HardcodedString>,
    /// Before the per-mod ceiling.
    #[serde(default)]
    pub count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The source locale whose lang files the strings were checked against.
    #[serde(default)]
    pub locale: String,
}

/// One mod with display text no language file can reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardcodedMod {
    pub mod_id: String,
    /// The jar's path relative to the modpack.
    pub jar: String,
    pub version: Option<String>,
    /// Components first, then by class and text; at most
    /// [`MAX_STRINGS_PER_MOD`].
    pub strings: Vec<HardcodedString>,
    pub count: usize,
}

// ---------------------------------------------------------------------------
// class-level context

/// Build-time language and book generators: their literals *become* the
/// shipped `en_us.json` (Occultism's `ENUSProvider`, Malum's `MalumLang`).
static LANG_PROVIDER_CLASS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(Lang(uage)?(Provider|Gen\w*)?|ENUSProvider|[A-Z]\w*Lang|BookProvider|\w*TranslationProvider)$",
    )
    .expect("provider pattern compiles")
});

const LANG_PROVIDER_REFS: [&str; 6] = [
    "LanguageProvider.add",
    "LanguageProvider.<init>",
    "RegistrateLangProvider",
    "LangProvider.add",
    "AbstractLanguageProvider",
    "TranslationBuilder.add",
];

/// Third-party code vendored into the jar: its strings belong upstream and
/// are nothing the pack's players or author can act on.
static VENDOR_PACKAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(org/(yaml|apache|slf4j|objectweb|antlr|joml|checkerframework|jetbrains|intellij|reactivestreams|jline|graalvm|w3c|xml|json)|com/(google|mojang|electronwill|fasterxml|typesafe|sun|ibm)|io/(netty|github/classgraph)|kotlin|kotlinx|scala|joptsimple|it/unimi|blue/endless|net/jpountz|javax|jakarta)|/(shadow\w*|shaded|repack\w*|libs?|vendor)/",
    )
    .expect("vendor pattern compiles")
});

/// The mod's own package roots: the fewest `depth`-segment prefixes that
/// cover `cover` of its classes. Shading defeats a fixed denylist
/// (cloth-config relocates Jankson under its own root), so the mod's home
/// comes from where most of its classes live.
pub fn own_packages<'a>(
    class_names: impl IntoIterator<Item = &'a str>,
    depth: usize,
    cover: f64,
) -> HashSet<String> {
    // First-seen order breaks ties, as the counter it was measured with did.
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for name in class_names {
        let Some((folders, _)) = name.rsplit_once('/') else {
            continue;
        };
        let package = folders.split('/').take(depth).collect::<Vec<_>>().join("/");
        match at.get(&package) {
            Some(&index) => counts[index].1 += 1,
            None => {
                at.insert(package.clone(), counts.len());
                counts.push((package, 1));
            }
        }
    }
    let total: usize = counts.iter().map(|(_, hits)| hits).sum();
    let mut keep = HashSet::new();
    if total == 0 {
        return keep;
    }
    counts.sort_by_key(|&(_, hits)| std::cmp::Reverse(hits));
    let mut seen = 0;
    for (package, hits) in counts {
        keep.insert(package);
        seen += hits;
        if seen as f64 / total as f64 >= cover {
            break;
        }
    }
    keep
}

fn is_foreign(name: &str, own: &HashSet<String>) -> bool {
    VENDOR_PACKAGE.is_match(name)
        || (!own.is_empty()
            && !own.iter().any(|package| {
                name.strip_prefix(package.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            }))
}

fn is_lang_provider(name: &str, refs: &std::collections::BTreeSet<String>) -> bool {
    let declaring = name
        .strip_suffix(".class")
        .map_or(name, |stem| stem.rsplit('/').next().unwrap_or(stem));
    LANG_PROVIDER_CLASS.is_match(declaring)
        || refs.iter().any(|reference| {
            LANG_PROVIDER_REFS
                .iter()
                .any(|marker| reference.contains(marker))
        })
}

// ---------------------------------------------------------------------------
// the mod's own English, indexed for the three ways a literal matches it

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"%\d*\$?[sdfx]|\{\}|\x01").expect("placeholder pattern compiles"));
static WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("whitespace pattern compiles"));
const PREFIX_LEN: usize = 40;
/// Real class files are far smaller; a larger member is not worth reading.
const CLASS_LIMIT: u64 = 16 * 1024 * 1024;
/// The largest lang file and loader metadata file read for the finder.
const LANG_LIMIT: u64 = 32 * 1024 * 1024;
const METADATA_LIMIT: u64 = 1024 * 1024;
const SUBSTRING_MIN: usize = 12;

/// Membership over one mod's `en_us` values. A literal differs from the
/// string it produces in two legitimate ways: javac splits
/// `"Total: " + n + " items"` into fragments that sit *inside* a value, and
/// a datagen literal carries `%1$s` where the value carries the substituted
/// text, so only the part before the first substitution compares.
pub struct LangIndex {
    exact: HashSet<String>,
    blob: String,
    prefixes: HashSet<String>,
}

fn collapse(text: &str) -> String {
    let lowered = strip(text).to_lowercase();
    strip(&WHITESPACE.replace_all(&lowered, " ")).to_owned()
}

fn first_chars(text: &str, n: usize) -> &str {
    text.char_indices()
        .nth(n)
        .map_or(text, |(at, _)| &text[..at])
}

/// The literal up to its first placeholder: the span that survives
/// substitution unchanged.
fn stable_head(text: &str) -> String {
    let mut collapsed = collapse(text);
    if let Some(found) = PLACEHOLDER.find(&collapsed) {
        collapsed.truncate(found.start());
    }
    collapsed
}

impl LangIndex {
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut exact = HashSet::new();
        let mut normalized = Vec::new();
        let mut prefixes = HashSet::new();
        for value in values {
            let lowered = strip(value).to_lowercase();
            exact.insert(lowered.clone());
            normalized.push(lowered);
            let collapsed = collapse(value);
            if collapsed.chars().count() >= PREFIX_LEN {
                prefixes.insert(first_chars(&collapsed, PREFIX_LEN).to_owned());
            }
        }
        // NUL joins the values so a candidate cannot match across two.
        let blob = normalized.join("\0");
        LangIndex {
            exact,
            blob,
            prefixes,
        }
    }

    pub fn contains(&self, text: &str) -> bool {
        let lowered = strip(text).to_lowercase();
        if self.exact.contains(&lowered) {
            return true;
        }
        if lowered.chars().count() >= SUBSTRING_MIN && self.blob.contains(&lowered) {
            return true;
        }
        let head = stable_head(text);
        head.chars().count() >= PREFIX_LEN && self.prefixes.contains(first_chars(&head, PREFIX_LEN))
    }
}

static LANG_ENTRY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^assets/([\w.\-]+)/lang/([a-z]{2}_[a-z]{2})\.json$")
        .expect("lang entry pattern compiles")
});

/// Every string value in the jar's own `locale` JSON lang files.
fn source_lang_values<R: Read + Seek>(zip: &mut Archive<R>, locale: &str) -> Vec<String> {
    let mut values = Vec::new();
    for index in 0..zip.member_count() {
        let matches = zip.member_name(index).is_some_and(|name| {
            LANG_ENTRY
                .captures(&name)
                .is_some_and(|found| &found[2] == locale)
        });
        if !matches {
            continue;
        }
        let mut bytes = Vec::new();
        if zip.read_index_into(index, &mut bytes, LANG_LIMIT).is_err() {
            continue;
        }
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) {
            values.extend(map.into_iter().filter_map(|(_, value)| match value {
                Value::String(text) => Some(text),
                _ => None,
            }));
        }
    }
    values
}

// ---------------------------------------------------------------------------
// candidate classification

/// Keys that make a JSON object a Minecraft text component.
const COMPONENT_KEYS: [&str; 15] = [
    "text",
    "extra",
    "translate",
    "color",
    "italic",
    "bold",
    "underlined",
    "obfuscated",
    "strikethrough",
    "font",
    "hoverEvent",
    "clickEvent",
    "score",
    "selector",
    "keybind",
];

/// A literal can be a component only when it holds one of these, so a
/// class whose bytes hold none is skipped before its pool is parsed.
static COMPONENT_MARKER: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(r#""(?:text|extra|translate)""#).expect("marker pattern compiles")
});

/// `"text":"…"` payloads of a component literal that does not parse: a
/// concatenation template or an embedded control character.
static PARTIAL_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""text"\s*:\s*"((?:[^"\\]|\\.)*)""#).expect("partial text pattern compiles")
});

static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z][A-Za-z'\x{2019}\-]*").expect("word pattern compiles"));

// Shapes that are never display text, for associated literals.
static RESOURCE_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9_.\-/]+:[a-z0-9_.\-/]+$").expect("resource id pattern compiles")
});
static DOTTED_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z_$][\w$]*(\.[\w$]+)+$").expect("dotted id pattern compiles")
});
static FILE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^[\w./\-]+\.(json|png|toml|txt|nbt|ogg|mcmeta|class|java|zip|jar|lang|properties|cfg|md|yml|yaml|xml|obj|vsh|fsh|glsl)$",
    )
    .expect("file path pattern compiles")
});
static DESCRIPTOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\(.*\)[BCDFIJSZVL\[]|^L[\w/$]+;$").expect("descriptor pattern compiles")
});
static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(https?|file|jar|mailto|jdbc):|^www\.").expect("url pattern compiles")
});
/// Three or more path segments, e.g. `net/minecraft/world`.
static JVM_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\w$]+/[\w$]+/[\w$]+").expect("jvm path pattern compiles"));

const MIN_COMPONENT_WORDS: usize = 3;
const MIN_ASSOCIATED_WORDS: usize = 2;

enum Component {
    Parsed(Value),
    /// Recognisable, but not JSON.
    Partial,
}

fn parse_component(text: &str) -> Option<Component> {
    let stripped = text.trim();
    if !stripped.starts_with(['{', '[']) {
        return None;
    }
    if !["\"text\"", "\"extra\"", "\"translate\""]
        .iter()
        .any(|marker| stripped.contains(marker))
    {
        return None;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(stripped) else {
        return Some(Component::Partial);
    };
    fn component_keys(value: &Value) -> bool {
        match value {
            Value::Object(map) => COMPONENT_KEYS.iter().any(|key| map.contains_key(*key)),
            Value::Array(items) => items.first().is_some_and(component_keys),
            _ => false,
        }
    }
    component_keys(&parsed).then_some(Component::Parsed(parsed))
}

/// A parsed component flattened to the English it displays.
pub fn component_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(component_text).collect(),
        Value::Object(map) => {
            let mut text = match map.get("text") {
                Some(Value::String(text)) => text.clone(),
                _ => String::new(),
            };
            if let Some(Value::Array(extra)) = map.get("extra") {
                for item in extra {
                    text.push_str(&component_text(item));
                }
            }
            if let Some(Value::Object(hover)) = map.get("hoverEvent") {
                // A present `contents` wins even when it is null.
                let contents = match hover.get("contents") {
                    Some(contents) => contents,
                    None => hover.get("value").unwrap_or(&Value::Null),
                };
                if !contents.is_null() {
                    text.push(' ');
                    text.push_str(&component_text(contents));
                }
            }
            text
        }
        _ => String::new(),
    }
}

/// Python's `str.strip()`: Unicode whitespace plus the ASCII separators
/// it also counts as space.
fn strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

/// The display English of a hardcoded component literal. A component whose
/// only content is `translate` is a *reference* to a lang key, the opposite
/// of a hardcode, and falls out on the word count.
fn component_hit(literal: &str, lang: &LangIndex) -> Option<String> {
    let text = match parse_component(literal)? {
        Component::Partial => PARTIAL_TEXT
            .captures_iter(literal)
            .map(|found| found[1].to_owned())
            .collect::<String>(),
        Component::Parsed(value) => component_text(&value),
    };
    let text = strip(&text);
    if WORD.find_iter(text).count() < MIN_COMPONENT_WORDS || lang.contains(text) {
        return None;
    }
    Some(text.to_owned())
}

/// A display label riding along in a class proven to hardcode. A single
/// word is ambiguous with the NBT keys and registry names beside book text
/// in the same class (`title`, `author`, `pages`), so only multi-word text
/// qualifies.
fn associated_hit(literal: &str, lang: &LangIndex) -> Option<String> {
    let text = strip(literal);
    let chars = text.chars().count();
    if chars < 6 || text.contains('\x01') {
        return None;
    }
    if URL.is_match(text) || DESCRIPTOR.is_match(text) {
        return None;
    }
    if RESOURCE_ID.is_match(text) || DOTTED_ID.is_match(text) || FILE_PATH.is_match(text) {
        return None;
    }
    if !text.contains(' ') || JVM_PATH.is_match(text) {
        return None;
    }
    if WORD.find_iter(text).count() < MIN_ASSOCIATED_WORDS {
        return None;
    }
    // Mostly-symbol payloads: format templates, separators, ASCII art.
    let letters = text
        .chars()
        .filter(|c| c.is_alphabetic() || c.is_whitespace())
        .count();
    if (letters as f64) / (chars as f64) < 0.8 || lang.contains(text) {
        return None;
    }
    Some(text.to_owned())
}

// ---------------------------------------------------------------------------
// one jar

/// The jar's display strings compiled into its classes, in the order
/// reported: components first, then by class and text; at most
/// [`MAX_STRINGS_PER_MOD`], with the real count. `None` once `interrupted`
/// says so. A class that cannot be read or parsed is skipped: the finding
/// is an extra, never a reason to fail a scan.
pub fn find_hardcoded<R: Read + Seek>(
    zip: &mut Archive<R>,
    source_locale: &str,
    interrupted: &dyn Fn() -> bool,
) -> Option<(Vec<HardcodedString>, usize)> {
    let classes: Vec<(usize, String)> = (0..zip.member_count())
        .filter_map(|index| {
            let name = zip.member_name(index)?;
            (name.ends_with(".class") && !name.ends_with('/')).then(|| (index, name.into_owned()))
        })
        .collect();
    if classes.is_empty() {
        return Some((Vec::new(), 0));
    }
    let own = own_packages(classes.iter().map(|(_, name)| name.as_str()), 3, 0.6);
    let mut lang = None;

    // Pass 1: component hits, keeping each hit class's other literals so
    // the associated pass needs no second parse.
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut proven: Vec<(String, Vec<String>)> = Vec::new();
    let mut bytes = Vec::new();
    for (index, name) in &classes {
        if interrupted() {
            return None;
        }
        if is_foreign(name, &own) {
            continue;
        }
        if zip
            .read_index_into(*index, &mut bytes, CLASS_LIMIT)
            .is_err()
            || !COMPONENT_MARKER.is_match(&bytes)
        {
            continue;
        }
        let Some(parsed) = parse_constant_pool(&bytes) else {
            continue;
        };
        let lang = lang.get_or_insert_with(|| {
            let values = source_lang_values(zip, source_locale);
            LangIndex::new(values.iter().map(String::as_str))
        });
        let mut rest = Vec::new();
        let mut hit = false;
        let mut hits = Vec::new();
        for (at, literal) in parsed.literals.into_iter().enumerate() {
            if at % 256 == 255 && interrupted() {
                return None;
            }
            match component_hit(&literal, lang) {
                Some(text) => {
                    hit = true;
                    hits.push(text);
                }
                None => rest.push(literal),
            }
        }
        // Only a class with a hit could contribute, so the provider check
        // waits for one; the outcome is the same as checking first.
        if !hit || is_lang_provider(name, &parsed.refs) {
            continue;
        }
        for text in hits {
            if seen.insert(text.clone()) {
                found.push(HardcodedString {
                    text,
                    class_name: name.clone(),
                    kind: HardcodedKind::Component,
                });
            }
        }
        proven.push((name.clone(), rest));
    }
    if found.is_empty() {
        return Some((Vec::new(), 0));
    }
    let lang = lang.expect("a hit built the index");
    // Pass 2: guilt by association, only inside classes proven above.
    for (name, literals) in proven {
        for (at, literal) in literals.into_iter().enumerate() {
            if at % 256 == 255 && interrupted() {
                return None;
            }
            if let Some(text) = associated_hit(&literal, &lang)
                && seen.insert(text.clone())
            {
                found.push(HardcodedString {
                    text,
                    class_name: name.clone(),
                    kind: HardcodedKind::Associated,
                });
            }
        }
    }
    found.sort_by(|a, b| (a.kind, &a.class_name, &a.text).cmp(&(b.kind, &b.class_name, &b.text)));
    let count = found.len();
    found.truncate(MAX_STRINGS_PER_MOD);
    Some((found, count))
}

/// The version the jar's loader metadata declares for `mod_id`, with a
/// Forge `${file.jarVersion}` resolved from the manifest.
pub fn declared_version<R: Read + Seek>(zip: &mut Archive<R>, mod_id: &str) -> Option<String> {
    let mut read = |name: &str| zip.read_capped(name, METADATA_LIMIT).ok().flatten();
    let clean = |version: &str| {
        let version = version.trim();
        (!version.is_empty() && !version.contains("${")).then(|| version.to_owned())
    };
    let json = |bytes: Vec<u8>| -> Option<Value> {
        let bytes = bytes
            .strip_prefix(b"\xEF\xBB\xBF")
            .unwrap_or(&bytes)
            .to_vec();
        serde_json::from_slice(&bytes).ok()
    };
    if let Some(fabric) = read("fabric.mod.json").and_then(json)
        && fabric["id"].as_str() == Some(mod_id)
    {
        return fabric["version"].as_str().and_then(clean);
    }
    if let Some(quilt) = read("quilt.mod.json").and_then(json)
        && quilt["quilt_loader"]["id"].as_str() == Some(mod_id)
    {
        return quilt["quilt_loader"]["version"].as_str().and_then(clean);
    }
    for entry in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        let Some(bytes) = read(entry) else {
            continue;
        };
        let Ok(data) = crate::text::decode(&bytes).parse::<toml::Table>() else {
            continue;
        };
        let Some(toml::Value::Array(mods)) = data.get("mods") else {
            continue;
        };
        for item in mods {
            let Some(table) = item.as_table() else {
                continue;
            };
            if table.get("modId").and_then(toml::Value::as_str) != Some(mod_id) {
                continue;
            }
            let version = table.get("version").and_then(toml::Value::as_str)?;
            if version.trim() == "${file.jarVersion}" {
                let manifest = crate::text::decode(&read("META-INF/MANIFEST.MF")?);
                return manifest.lines().find_map(|line| {
                    line.strip_prefix("Implementation-Version:")
                        .and_then(&clean)
                });
            }
            return clean(version);
        }
    }
    if let Some(Value::Array(mods)) = read("mcmod.info").and_then(json) {
        return mods
            .iter()
            .find(|item| item["modid"].as_str() == Some(mod_id))
            .and_then(|item| item["version"].as_str())
            .and_then(clean);
    }
    None
}

#[cfg(test)]
mod tests;
