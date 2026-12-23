//! What was translated of one file, and what that file is called and says in
//! the other language.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;

use crate::handlers;
use crate::lock::Origin;
use crate::parsers::{self, Entries, Format};
use crate::text;

fn locale_case_style(token: &str) -> &'static str {
    if text::is_lower(token) {
        return "lower";
    }
    if text::is_upper(token) {
        return "upper";
    }
    let parts: Vec<&str> = token.split('_').collect();
    if let [lang, region] = parts.as_slice()
        && text::is_lower(lang)
        && text::is_upper(region)
    {
        return "pascal_locale";
    }
    "mixed"
}

fn apply_case_style(target_locale: &str, style: &str) -> String {
    let lowered = target_locale.to_lowercase();
    match style {
        "upper" => lowered.to_uppercase(),
        "pascal_locale" => match lowered.split_once('_') {
            Some((lang, region)) if !region.contains('_') => {
                format!("{lang}_{}", region.to_uppercase())
            }
            _ => lowered,
        },
        _ => lowered,
    }
}

static ALNUM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\A[a-z0-9]\z").expect("alnum pattern compiles"));

fn is_alnum(c: Option<char>) -> bool {
    c.is_some_and(|c| ALNUM_RE.is_match(c.encode_utf8(&mut [0u8; 4])))
}

/// Every standalone, case-insensitive occurrence of the source locale
/// becomes the target, in the same case style when `preserve_case`.
pub fn replace_locale_in_path(
    path: &str,
    source_locale: &str,
    target_locale: &str,
    preserve_case: bool,
) -> String {
    if source_locale.is_empty() {
        return path.to_owned();
    }
    if let Some(range) = handlers::path_locale(path)
        && path[range.clone()].eq_ignore_ascii_case(source_locale)
    {
        let replacement = if preserve_case {
            apply_case_style(target_locale, locale_case_style(&path[range.clone()]))
        } else {
            target_locale.to_lowercase()
        };
        let mut out = path.to_owned();
        out.replace_range(range, &replacement);
        return out;
    }
    let pattern = Regex::new(&format!("(?i){}", regex::escape(source_locale)))
        .expect("an escaped locale compiles");
    let mut out = String::with_capacity(path.len());
    let mut last = 0;
    let mut at = 0;
    while let Some(found) = pattern.find_at(path, at) {
        let standalone = !is_alnum(path[..found.start()].chars().next_back())
            && !is_alnum(path[found.end()..].chars().next());
        if !standalone {
            at = found.start()
                + path[found.start()..]
                    .chars()
                    .next()
                    .map_or(1, char::len_utf8);
            continue;
        }
        out.push_str(&path[last..found.start()]);
        if preserve_case {
            out.push_str(&apply_case_style(
                target_locale,
                locale_case_style(found.as_str()),
            ));
        } else {
            out.push_str(&target_locale.to_lowercase());
        }
        last = found.end();
        at = found.end();
    }
    out.push_str(&path[last..]);
    out
}

/// One source file's translations, ready to route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileOutput {
    /// A scan path, relative to the modpack root (`mods/m.jar!/…` for an
    /// archive member), or an absolute path to a loose file.
    pub source_path: String,
    /// Entries this run produced.
    pub fresh: Entries,
    /// `fresh` plus the translations the modpack already had.
    pub full: Entries,
    pub namespace: String,
    /// The source text of each key. Only keys found here go into
    /// `moru.lock`; with no source text anywhere, no lock is written.
    pub source: Entries,
    /// Who translated a key, and with which model. Keys not listed count
    /// as [`Origin::Model`] with
    /// [`OutputConfig::model`](crate::output::OutputConfig::model).
    pub origins: IndexMap<String, (Origin, Option<String>)>,
}

/// A translation its file's writer refused
/// ([`RowRule`](crate::output::RowRule)); the slot keeps its source text and
/// the rest of the file is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedRow {
    pub source_path: String,
    pub key: String,
    pub reasons: Vec<String>,
}

/// `original` translated, on top of the target language's own file when there
/// is one.
pub(crate) fn localized(
    format: Format,
    original: &str,
    target: Option<&str>,
    full: &Entries,
) -> String {
    match (format, target) {
        (Format::Json, Some(target)) => {
            parsers::json::dump_preserving_target(original, target, full)
        }
        (Format::Lang, Some(target)) => {
            parsers::lang::dump_preserving_target(original, target, full)
        }
        (_, None) => format.dump_text(original, full),
    }
}

/// The language file called `name`; `None` when that isn't one.
pub(crate) fn language_file(
    name: &str,
    original: &str,
    target: Option<&str>,
    full: &Entries,
) -> Option<String> {
    Format::for_path(name).map(|format| localized(format, original, target, full))
}
