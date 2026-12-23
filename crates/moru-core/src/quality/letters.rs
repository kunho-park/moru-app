//! Letters and words that a translation should not have: those of the source,
//! or of a third language.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{Flaw, FlawKind};
use crate::glossary::LangPair;
use crate::script::{SIMPLIFIED, Script, TRADITIONAL};

/// Simplified characters no Japanese text has either.
const NOT_JAPANESE: &str = "们这说时过发对为东车门见长马鸟鱼龙风飞书买卖读语话请谁调谈论记计许设试该详误谢让认识讲经给还进远运选边达级红绿纸线组织终结绝统维缩总绕动务劳势励战戏观欢权难";

/// Words of the source language that any language of the game keeps.
pub(super) const KEPT: [&str; 26] = [
    "mods",
    "modpack",
    "modpacks",
    "datapack",
    "tick",
    "ticks",
    "config",
    "http",
    "https",
    "json",
    "toml",
    "minecraft",
    "forge",
    "fabric",
    "neoforge",
    "quilt",
    "discord",
    "github",
    "patreon",
    "jade",
    "true",
    "false",
    "null",
    "shift",
    "ctrl",
    "boss",
];

/// What stands for itself: `'random'`, `/create overlay reset`, `%player%`.
static LITERAL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"'[^'\n]+'|"[^"\n]+"|`[^`\n]+`|/[a-z][\w-]*(?: [a-z][\w-]*)*|%\w+%"#)
        .expect("quoted literal pattern compiles")
});

/// Whether a name has letters of another language in it, `ナ` in a Korean
/// one. A line may show a letter alone, a name has no use for one. What is
/// all as in the source keeps its letters.
pub fn is_mixed(pair: &LangPair, source: &str, name: &str) -> bool {
    let (own, given) = (Script::of(&pair.target), Script::of(&pair.source));
    let strange = |c: char| {
        Script::of_char(c).is_some_and(|script| {
            !belongs(script, own) && (belongs(script, given) || !source.contains(c))
        })
    };
    name != source
        && (name.chars().any(strange) || wrong_characters(&pair.target, source, name).is_some())
}

pub(super) fn foreign(pair: &LangPair, source: &str, translated: &str, flaws: &mut Vec<Flaw>) {
    let own = Script::of(&pair.target);
    let given = Script::of(&pair.source);
    let mut run = String::new();
    let mut script = None;
    let mut before = None;
    let ours = |script: Option<Script>| script.is_some_and(|script| belongs(script, own));
    // One more turn than letters ends the last run.
    for c in translated.chars().map(Some).chain([None]) {
        let next = c.and_then(Script::of_char);
        if next.is_some() && next == script {
            run.extend(c);
            continue;
        }
        // One letter alone may be a sign; in a word it is a slip.
        let slip = || ours(before) || ours(next);
        if let Some(script) = script
            && (run.chars().count() >= 2 || slip())
            && !belongs(script, own)
        {
            let copied = source.contains(&run);
            if Some(script) == given || !copied {
                let kind = if Some(script) == given {
                    FlawKind::Untranslated
                } else {
                    FlawKind::Script
                };
                flaws.push(Flaw {
                    kind,
                    about: run.clone(),
                });
            }
        }
        run.clear();
        run.extend(c);
        before = script;
        script = next;
    }
    if let Some(about) = wrong_characters(&pair.target, source, translated) {
        flaws.push(Flaw {
            kind: FlawKind::Script,
            about,
        });
    }
    // Between two languages in Latin letters a word tells nothing, and a row
    // without a letter of its language is another matter than a word in it.
    let translated_at_all = translated
        .chars()
        .filter_map(Script::of_char)
        .any(|script| belongs(script, own));
    if translated_at_all && given.is_none() {
        let left = left_words(source, translated);
        if !left.is_empty() {
            flaws.push(Flaw {
                kind: FlawKind::Untranslated,
                about: left,
            });
        }
    }
}

fn belongs(script: Script, own: Option<Script>) -> bool {
    own == Some(script) || own == Some(Script::Kana) && script == Script::Han
}

/// Characters of the other way to write Chinese, at least two different ones
/// unless Japanese has none of them at all.
fn wrong_characters(locale: &str, source: &str, translated: &str) -> Option<String> {
    let (wrong, least) = match locale {
        "zh_cn" => (TRADITIONAL, 2),
        "zh_tw" | "zh_hk" => (SIMPLIFIED, 2),
        "ja_jp" => (NOT_JAPANESE, 1),
        _ => return None,
    };
    let found: HashSet<char> = translated
        .chars()
        .filter(|c| wrong.contains(*c) && !source.contains(*c))
        .collect();
    (found.len() >= least).then(|| {
        translated
            .chars()
            .filter(|c| found.contains(c))
            .take(8)
            .collect()
    })
}

/// Lower-case words of the source still in the translation, the longest run
/// of them. Names have capitals, and IDs and addresses other marks.
fn left_words(source: &str, translated: &str) -> String {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| c.is_whitespace() || (!c.is_ascii() && c.is_alphabetic()))
            .map(|word| word.trim_matches(|c: char| c.is_ascii_punctuation() || !c.is_ascii()))
            .map(str::to_owned)
            .collect()
    };
    let translated = LITERAL_RE.replace_all(translated, "\n");
    let theirs: HashSet<String> = words(source).into_iter().collect();
    let is_left = |word: &str| {
        word.len() >= 4
            && word.bytes().all(|byte| byte.is_ascii_lowercase())
            && !KEPT.contains(&word)
            && theirs.contains(word)
    };
    let mut longest: Vec<String> = Vec::new();
    let mut run: Vec<String> = Vec::new();
    for word in words(&translated) {
        if is_left(&word) {
            run.push(word);
            if run.len() > longest.len() {
                longest.clone_from(&run);
            }
        } else {
            run.clear();
        }
    }
    longest.join(" ")
}
