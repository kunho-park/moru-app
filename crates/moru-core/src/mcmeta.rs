//! A resource pack's `pack.mcmeta`: the format of each release, and the
//! description. That is the default one, in the language the pack translates
//! into, or any other. Either has to fit into the two visual
//! lines the resource-pack screen shows. The screen drops the overflow from
//! the end, where the moru.gg link sits, so the description is trimmed from
//! the front instead.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::font::advance;
use crate::parsers::json::to_pretty;
use crate::text;

/// The client's wrap width.
pub const LINE_WIDTH: usize = 157;
/// The wrap width once the pack list shows a scrollbar (1.21.11+).
pub const SAFE_LINE_WIDTH: usize = 151;
pub const MAX_LINES: usize = 2;
const SECTION: char = '§';

/// Each language's own name and its "latest version at" label, the same
/// wording moru.gg uses for the packs it builds.
const LANGUAGES: [(&str, &str, &str); 18] = [
    ("en_us", "English", "Latest version at"),
    ("ko_kr", "한국어", "최신 버전은"),
    ("ja_jp", "日本語", "最新版は"),
    ("zh_cn", "简体中文", "最新版本见"),
    ("zh_tw", "繁體中文", "最新版本請見"),
    ("de_de", "Deutsch", "Neueste Version auf"),
    ("fr_fr", "Français", "Mises à jour sur"),
    ("es_es", "Español", "Última versión en"),
    ("pt_br", "Português", "Mais recente em"),
    ("it_it", "Italiano", "Ultima versione su"),
    ("ru_ru", "Русский", "Новые версии на"),
    ("uk_ua", "Українська", "Нові версії на"),
    ("pl_pl", "Polski", "Aktualizacje na"),
    ("tr_tr", "Türkçe", "En son sürüm:"),
    ("vi_vn", "Tiếng Việt", "Bản mới nhất tại"),
    ("th_th", "ไทย", "เวอร์ชันล่าสุดที่"),
    ("id_id", "Bahasa Indonesia", "Versi terbaru di"),
    ("nl_nl", "Nederlands", "Nieuwste versie op"),
];

/// A listed language's own name and "latest version at" label. Another
/// variant of a listed language (`es_mx`) borrows its wording.
fn wording(locale: &str) -> Option<(&'static str, &'static str)> {
    let language = locale.split('_').next().unwrap_or_default();
    LANGUAGES
        .iter()
        .find(|(code, ..)| *code == locale)
        .or_else(|| {
            LANGUAGES
                .iter()
                .find(|(code, ..)| code.split('_').next() == Some(language))
        })
        .map(|(_, name, latest)| (*name, *latest))
}

/// The target language's own name (`日本語` for `ja_jp`); `None` for a
/// locale moru has no wording for.
pub fn language_name(target_locale: &str) -> Option<&'static str> {
    wording(&target_locale.to_lowercase()).map(|(name, _)| name)
}

/// The description moru gives a pack: the target language's name (and the
/// modpack version when known), then where to find newer translations.
/// Any locale without wording gets the English label under its own code.
pub fn default_description(target_locale: &str, version: Option<&str>) -> String {
    let locale = target_locale.to_lowercase();
    let (name, latest) = wording(&locale).unwrap_or((locale.as_str(), LANGUAGES[0].2));
    let mut text = format!("§f{name}");
    if let Some(version) = version.map(str::trim).filter(|v| !v.is_empty()) {
        text.push_str(&format!(" §7· §f{version}"));
    }
    text.push_str(&format!("\n§7{latest} §amoru.gg"));
    text
}

/// Rendered width, `§x` formatting pairs skipped.
pub fn text_width(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut total = 0;
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == SECTION && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        total += advance(chars[index]) as usize;
        index += 1;
    }
    total
}

/// The client's visual lines: explicit `\n` breaks and width wraps in one
/// list, wraps preferring the last space (consumed) and else mid-word.
pub fn visual_lines(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut lines = Vec::new();
    let mut current: Vec<char> = Vec::new();
    let mut current_width = 0;
    let mut break_at: Option<usize> = None;
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        if c == '\n' {
            lines.push(current.drain(..).collect());
            current_width = 0;
            break_at = None;
            index += 1;
            continue;
        }
        if c == SECTION && index + 1 < chars.len() {
            current.extend(&chars[index..index + 2]);
            index += 2;
            continue;
        }
        let advance = advance(c) as usize;
        if current_width + advance > width && !current.is_empty() {
            match break_at {
                Some(at) => {
                    lines.push(current[..at].iter().collect());
                    current = current[at + 1..].to_vec();
                }
                None => lines.push(current.drain(..).collect()),
            }
            current_width = text_width(&current.iter().collect::<String>());
            break_at = None;
            continue;
        }
        if c == ' ' {
            break_at = Some(current.len());
        }
        current.push(c);
        current_width += advance;
        index += 1;
    }
    lines.push(current.into_iter().collect());
    lines
}

pub fn fits(text: &str, width: usize, max_lines: usize) -> bool {
    visual_lines(text, width).len() <= max_lines
}

/// Drop leading space-separated tokens until the text fits; keep the last
/// token (the URL) when nothing else does. A fitting text is unchanged.
pub fn fit_description(text: &str) -> String {
    if fits(text, SAFE_LINE_WIDTH, MAX_LINES) {
        return text.to_owned();
    }
    let tokens: Vec<&str> = text.split(' ').collect();
    for start in 1..tokens.len() {
        let candidate = tokens[start..].join(" ");
        if fits(&candidate, SAFE_LINE_WIDTH, MAX_LINES) {
            return candidate;
        }
    }
    tokens.last().copied().unwrap_or("").to_owned()
}

pub const DEFAULT_PACK_FORMAT: u32 = 15;
/// From this format `pack.mcmeta` takes `min_format`/`max_format`
/// instead of `pack_format` (MC 1.21.9).
pub const MINOR_VERSION_ERA_FORMAT: u32 = 65;

/// First release using each resource-pack format, newest first.
const RESOURCE_PACK_FORMATS: &[(&[u32], u32)] = &[
    (&[26, 4], 104),
    (&[26, 3], 97),
    (&[26, 2], 88),
    (&[26, 1], 84),
    (&[1, 21, 11], 75),
    (&[1, 21, 9], 69),
    (&[1, 21, 7], 64),
    (&[1, 21, 6], 63),
    (&[1, 21, 5], 55),
    (&[1, 21, 4], 46),
    (&[1, 21, 2], 42),
    (&[1, 21], 34),
    (&[1, 20, 5], 32),
    (&[1, 20, 3], 22),
    (&[1, 20, 2], 18),
    (&[1, 20], 15),
    (&[1, 19, 4], 13),
    (&[1, 19, 3], 12),
    (&[1, 19], 9),
    (&[1, 18], 8),
    (&[1, 17], 7),
    (&[1, 16, 2], 6),
    (&[1, 15], 5),
    (&[1, 13], 4),
    (&[1, 11], 3),
    (&[1, 9], 2),
    (&[1, 6, 1], 1),
];

/// A whole version string: `1.20.1`, `v26.1`.
static RELEASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\Av?(\d{1,4}(?:\.\d+){0,3})\z").expect("release pattern compiles")
});

/// A `1.x(.y)` release inside a longer string (`Minecraft 1.11.2 Forge`),
/// not glued to other digits; the greedy runs never stop before a digit.
static EMBEDDED_RELEASE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\A|\D)(1\.\d+(?:\.\d+)?)").expect("release pattern compiles"));

fn embedded_release(text: &str) -> Option<&str> {
    EMBEDDED_RELEASE_RE
        .captures(text)
        .and_then(|captures| captures.get(1))
        .map(|found| found.as_str())
}

fn release_tuple(mc_version: &str) -> Option<Vec<u64>> {
    let trimmed = mc_version.trim();
    let release = match RELEASE_RE.captures(trimmed) {
        Some(captures) => captures.get(1).expect("group 1").as_str(),
        None => embedded_release(trimmed)?,
    };
    // Saturating keeps the order: no real version part comes close.
    release
        .split('.')
        .map(|part| {
            part.chars().try_fold(0u64, |acc, c| {
                Some(
                    acc.saturating_mul(10)
                        .saturating_add(u64::from(text::digit_value(c)?)),
                )
            })
        })
        .collect()
}

/// The resource-pack format of a Minecraft version, or `fallback` when the
/// version is unknown or older than resource packs.
pub fn pack_format_for_minecraft_version(mc_version: Option<&str>, fallback: u32) -> u32 {
    let Some(release) = mc_version.and_then(release_tuple) else {
        return fallback;
    };
    RESOURCE_PACK_FORMATS
        .iter()
        .find(|(first, _)| {
            first
                .iter()
                .map(|&n| u64::from(n))
                .cmp(release.iter().copied())
                .is_le()
        })
        .map_or(fallback, |&(_, format)| format)
}

pub fn pack_metadata(pack_format: u32, description: &str) -> String {
    let format = json!(pack_format);
    let mut pack = serde_json::Map::new();
    if pack_format >= MINOR_VERSION_ERA_FORMAT {
        pack.insert("min_format".to_owned(), format.clone());
        pack.insert("max_format".to_owned(), format);
    } else {
        pack.insert("pack_format".to_owned(), format);
    }
    pack.insert(
        "description".to_owned(),
        Value::String(fit_description(description)),
    );
    to_pretty(&json!({"pack": pack}), 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(text_width("모루"), 16);
        assert_eq!(text_width("—"), 9);
        assert_eq!(text_width("한"), 8);
        assert_eq!(text_width("漢"), 9);
        assert_eq!(text_width("§aab"), 12);
    }

    #[test]
    fn explicit_newline_does_not_reserve_a_line() {
        let text = format!("{}\nmoru.gg", "가".repeat(30));
        let lines = visual_lines(&text, SAFE_LINE_WIDTH);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2], "moru.gg");
        assert!(!fits(&text, SAFE_LINE_WIDTH, MAX_LINES));
    }

    #[test]
    fn wrapping_breaks_on_the_last_space_and_consumes_it() {
        let lines = visual_lines("aaaaaaaaaaaa bbbbbbbbbbbb", 100);
        assert_eq!(lines[0], "aaaaaaaaaaaa");
        assert!(lines[1].starts_with('b'));
        let lines = visual_lines(&"a".repeat(40), 60);
        assert!(lines.len() > 1 && lines.iter().all(|line| text_width(line) <= 60));
    }

    #[test]
    fn fitting_keeps_the_url() {
        let fitting = "v4.1.2 / §a모루§7로 번역됨 — §amoru.gg";
        assert_eq!(fit_description(fitting), fitting);
        let long = format!("{} §amoru.gg", "verylongversionprefix ".repeat(12));
        let fitted = fit_description(&long);
        assert!(fitted.ends_with("moru.gg"));
        assert!(fits(&fitted, SAFE_LINE_WIDTH, MAX_LINES));
    }

    #[test]
    fn every_link_line_fits_the_narrow_list() {
        for (code, _, latest) in LANGUAGES {
            let line = format!("§7{latest} §amoru.gg");
            let width = text_width(&line);
            assert!(width <= SAFE_LINE_WIDTH, "{code}: {line:?} is {width}px");
        }
    }

    #[test]
    fn default_description_speaks_the_target_language() {
        assert_eq!(
            default_description("ko_kr", Some("1.2.0")),
            "§f한국어 §7· §f1.2.0\n§7최신 버전은 §amoru.gg"
        );
        assert_eq!(
            default_description("ja_JP", None),
            "§f日本語\n§7最新版は §amoru.gg"
        );
        assert_eq!(
            default_description("es_mx", Some(" ")),
            "§fEspañol\n§7Última versión en §amoru.gg"
        );
        assert_eq!(
            default_description("eo_uy", None),
            "§feo_uy\n§7Latest version at §amoru.gg"
        );
        for (code, ..) in LANGUAGES {
            let text = default_description(code, Some("2.10.3"));
            assert_eq!(fit_description(&text), text, "{code} needs trimming");
        }
    }
}
