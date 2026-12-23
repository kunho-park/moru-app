//! Decide whether an installed entry needs machine translation. These are
//! conservative reuse rules, not a judgment of a translator's wording.

use std::sync::LazyLock;

use regex::Regex;

use crate::placeholder::visible_text;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryAction<'a> {
    /// Genuine installed localization; keep the raw value, not its normalized form.
    Reuse(&'a str),
    /// No linguistic work. Keep the installed literal when present, otherwise the source.
    Literal(Option<&'a str>),
    Translate,
}

/// Scan previews and the translation lane use the same per-entry decision.
pub fn classify_entry<'a>(
    target_locale: &str,
    key: &str,
    source: &str,
    target: Option<&'a str>,
) -> EntryAction<'a> {
    // A file patched in place stands as its own translation.
    let in_place = target == Some(source);
    let source = visible_text(source);
    let target = target.filter(|text| !text.trim().is_empty());
    let visible_target = target.map(visible_text);
    if let (Some(raw), Some(visible)) = (target, visible_target.as_deref())
        && (filler(target_locale, &source, visible).is_none()
            || in_place && written_in(target_locale, visible))
    {
        return EntryAction::Reuse(raw);
    }
    if is_literal(key, source.trim()) {
        // A placeholder-only target may be an intentional formatting change
        // to a placeholder-only source, not a replacement for visible text.
        let literal = target.filter(|_| {
            source.trim().is_empty() || visible_target.is_some_and(|text| !text.trim().is_empty())
        });
        return EntryAction::Literal(literal);
    }
    EntryAction::Translate
}

/// Whether source text is in the target language already, as a patch that
/// translates quests and scripts in place leaves it. Judged by script, so
/// never for two languages that share one.
pub fn in_target_language(source_locale: &str, target_locale: &str, text: &str) -> bool {
    !text.is_ascii()
        && match (Script::of(source_locale), Script::of(target_locale)) {
            // Japanese is written with Chinese characters too.
            (Some(Script::Kana), Some(Script::Han)) => false,
            (source, target) => target.is_some() && source != target,
        }
        && written_in(target_locale, &visible_text(text))
}

/// Whether at least a third of the words use the script of `locale`: names
/// stay in their own script, a credit in another one is not a translation.
fn written_in(locale: &str, text: &str) -> bool {
    let Some(script) = Script::of(locale) else {
        return false;
    };
    let (mut own, mut words) = (0usize, 0usize);
    for word in text
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| !word.is_empty())
    {
        words += 1;
        let mut found = false;
        for letter in word.chars().filter_map(Script::of_char) {
            if script == Script::Han && matches!(letter, Script::Kana | Script::Hangul) {
                return false;
            }
            found |= letter == script;
        }
        own += usize::from(found);
    }
    own > 0 && own * 3 >= words
}

/// The scripts that tell a language on sight. Latin tells nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Hangul,
    Kana,
    Han,
    Cyrillic,
    Greek,
    Hebrew,
    Arabic,
    Thai,
    Devanagari,
    Armenian,
    Georgian,
    Tamil,
    Kannada,
}

impl Script {
    fn of(locale: &str) -> Option<Self> {
        let locale = locale.to_ascii_lowercase();
        if locale == "sr_sp" {
            return Some(Self::Cyrillic);
        }
        Some(match locale.split('_').next()? {
            "ko" => Self::Hangul,
            "ja" => Self::Kana,
            "zh" | "lzh" => Self::Han,
            "ru" | "uk" | "be" | "bg" | "mk" | "kk" | "ba" | "tt" | "cv" | "mn" | "rpr" => {
                Self::Cyrillic
            }
            "el" => Self::Greek,
            "he" | "yi" => Self::Hebrew,
            "ar" | "fa" => Self::Arabic,
            "th" => Self::Thai,
            "hi" => Self::Devanagari,
            "hy" => Self::Armenian,
            "ka" => Self::Georgian,
            "ta" => Self::Tamil,
            "kn" => Self::Kannada,
            _ => return None,
        })
    }

    fn of_char(c: char) -> Option<Self> {
        Some(match c {
            '\u{1100}'..='\u{11FF}'
            | '\u{3131}'..='\u{318E}'
            | '\u{A960}'..='\u{A97C}'
            | '\u{AC00}'..='\u{D7FB}' => Self::Hangul,
            // The long-vowel mark and the middle dot also decorate other text.
            '\u{3041}'..='\u{3096}'
            | '\u{309D}'..='\u{309F}'
            | '\u{30A1}'..='\u{30FA}'
            | '\u{30FD}'..='\u{30FF}'
            | '\u{31F0}'..='\u{31FF}'
            | '\u{FF66}'..='\u{FF6F}'
            | '\u{FF71}'..='\u{FF9D}' => Self::Kana,
            '\u{3005}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3134F}' => Self::Han,
            '\u{0400}'..='\u{052F}' => Self::Cyrillic,
            '\u{0370}'..='\u{03FF}' => Self::Greek,
            '\u{0590}'..='\u{05FF}' => Self::Hebrew,
            '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' => Self::Arabic,
            '\u{0E01}'..='\u{0E7F}' => Self::Thai,
            '\u{0900}'..='\u{097F}' => Self::Devanagari,
            '\u{0531}'..='\u{058F}' => Self::Armenian,
            '\u{10A0}'..='\u{10FF}' => Self::Georgian,
            '\u{0B80}'..='\u{0BFF}' => Self::Tamil,
            '\u{0C80}'..='\u{0CFF}' => Self::Kannada,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationFiller {
    BlankOrCopied,
    EnglishProse,
}

/// Classify restored target text without judging terminology or fluency.
/// Invariant keys are handled separately by [`classify_entry`].
pub fn translation_filler(
    target_locale: &str,
    source: &str,
    target: &str,
) -> Option<TranslationFiller> {
    filler(target_locale, &visible_text(source), &visible_text(target))
}

fn filler(target_locale: &str, source: &str, target: &str) -> Option<TranslationFiller> {
    if target.trim().is_empty() {
        return Some(TranslationFiller::BlankOrCopied);
    }
    let korean = target_locale.eq_ignore_ascii_case("ko_kr");
    if korean && !target.is_ascii() && HANGUL.is_match(target) {
        return None;
    }
    if same_words(source, target) {
        return Some(TranslationFiller::BlankOrCopied);
    }
    (korean && looks_like_english_prose(target)).then_some(TranslationFiller::EnglishProse)
}

fn same_words(left: &str, right: &str) -> bool {
    let mut left = left.split_whitespace();
    let mut right = right.split_whitespace();
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if same_word(a, b) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn same_word(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
        || ((!left.is_ascii() || !right.is_ascii())
            && left
                .chars()
                .flat_map(char::to_lowercase)
                .eq(right.chars().flat_map(char::to_lowercase)))
}

static HANGUL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Hangul}").expect("Hangul script pattern"));
static ALPHANUMERIC_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[A-Z]{1,4}[-_]?[0-9]+[A-Z0-9]{0,4}\z").expect("alphanumeric code pattern")
});

fn is_literal(key: &str, text: &str) -> bool {
    // Credits and fixed labels documented by the translation prompts. Don't
    // guess whether an arbitrary Title Case phrase is a name or an item label.
    (key.starts_with("painting.") && key.ends_with(".author"))
        || key.starts_with("jukebox_song.minecraft.")
        || key.strip_prefix("key.keyboard.world.").is_some_and(|slot| {
            !slot.is_empty()
                && slot.bytes().all(|byte| byte.is_ascii_digit())
                && text.strip_prefix("World ") == Some(slot)
        })
        || looks_like_identifier(text)
        || ALPHANUMERIC_CODE.is_match(text)
        || text
            .split(|c: char| !c.is_alphabetic() && c != '°')
            .filter(|word| !word.is_empty() && *word != "°")
            .all(technical_word)
}

// A lang-key reference or a namespaced ID. The same syntax includes dotted
// versions, already covered by the nonlinguistic text check above.
fn looks_like_identifier(text: &str) -> bool {
    (text.contains('.') || text.contains(':'))
        && text.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b':' | b'-')
        })
        && text.split(['.', '/', ':']).all(|part| !part.is_empty())
}

fn technical_word(word: &str) -> bool {
    // Known notation, rather than treating all uppercase tokens (ON, OFF,
    // YES, NO, IRON, …) as acronyms. The same rules cover e.g. "32 RF/t".
    matches!(
        word,
        "AE" | "DPS"
            | "EMI"
            | "EU"
            | "FE"
            | "FPS"
            | "GPU"
            | "HP"
            | "HUD"
            | "ID"
            | "JEI"
            | "NBT"
            | "RF"
            | "REI"
            | "RGB"
            | "TPS"
            | "UI"
            | "UUID"
            | "XP"
            | "kFE"
            | "kRF"
            | "mB"
            | "B"
            | "KB"
            | "MB"
            | "GB"
            | "TB"
            | "KiB"
            | "MiB"
            | "GiB"
            | "mm"
            | "cm"
            | "m"
            | "km"
            | "ft"
            | "mg"
            | "g"
            | "kg"
            | "mL"
            | "L"
            | "ms"
            | "µs"
            | "μs"
            | "ns"
            | "s"
            | "min"
            | "h"
            | "t"
            | "px"
            | "Hz"
            | "kHz"
            | "MHz"
            | "GHz"
            | "J"
            | "kJ"
            | "W"
            | "kW"
            | "V"
            | "mV"
            | "°C"
            | "°F"
    )
}

fn looks_like_english_prose(text: &str) -> bool {
    // Use strong language clues, not "no Hangul" or "has Latin letters".
    // Tentative cases (names, identifier-headed labels and mixed scripts)
    // stay as written by the translator.
    let mut words = text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| word.bytes().any(|byte| byte.is_ascii_alphabetic()));
    let Some(first) = words.next() else {
        return false;
    };
    if !first.bytes().all(|byte| byte.is_ascii_alphabetic())
        || text.chars().any(|c| !c.is_ascii() && c.is_alphabetic())
    {
        return false;
    }
    const ACTIONS: &[&str] = &[
        "click", "collect", "craft", "enable", "equip", "hold", "open", "place", "press", "read",
        "right", "select", "shift", "use", "welcome",
    ];
    const SUBJECTS: &[&str] = &["i", "it", "these", "they", "this", "we", "you"];
    const CONNECTIVES: &[&str] = &[
        "a", "an", "and", "are", "by", "can", "for", "from", "has", "if", "is", "of", "on", "that",
        "the", "this", "to", "was", "when", "will", "with", "you", "your",
    ];
    let contains =
        |set: &[&str], word: &str| set.iter().any(|item| item.eq_ignore_ascii_case(word));
    let action = contains(ACTIONS, first);
    let subject = contains(SUBJECTS, first);
    let mut markers = contains(CONNECTIVES, first) as usize;
    let mut body_words = 0;
    let mut lower_content = false;
    for word in words {
        body_words += 1;
        if contains(CONNECTIVES, word) {
            markers += 1;
        } else if word.bytes().all(|byte| byte.is_ascii_lowercase()) {
            lower_content = true;
        }
        if lower_content && (action || (body_words >= 2 && (subject || markers >= 2))) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{EntryAction, classify_entry, in_target_language};

    #[test]
    fn text_patched_in_place_is_told_by_the_target_languages_script() {
        for (source, target, text) in [
            ("en_us", "ko_kr", "§6첫 번째 나무§r를 캐세요"),
            ("en_us", "ko_kr", "Create: 톱니바퀴"),
            ("en_us", "ja_jp", "Create で歯車を作ろう"),
            ("en_us", "zh_cn", "制作 Create 齿轮"),
            ("en_us", "ru_ru", "Добыть дерево"),
            ("en_us", "th_th", "ยินดีต้อนรับ"),
            ("ko_kr", "zh_tw", "製作齒輪"),
            ("zh_cn", "ja_jp", "歯車を作ろう"),
            ("ru_ru", "ko_kr", "나무 캐기"),
        ] {
            assert!(in_target_language(source, target, text), "{target}: {text}");
            assert_eq!(
                classify_entry(target, "quest.title", text, Some(text)),
                EntryAction::Reuse(text),
                "{target}: {text}"
            );
        }
        for (source, target, text) in [
            ("en_us", "ko_kr", "Punch a tree"),
            // A credit or a language name inside another language's sentence.
            (
                "en_us",
                "ko_kr",
                "Translated by 홍길동, thanks to everyone who helped",
            ),
            ("en_us", "ko_kr", "§a%s§r"),
            // Languages that share a script cannot be told apart.
            ("ru_ru", "uk_ua", "Добыть дерево"),
            ("zh_tw", "zh_cn", "製作齒輪"),
            ("ja_jp", "zh_cn", "石炭"),
            ("en_us", "de_de", "Holz hacken"),
            ("ko_kr", "en_us", "나무 캐기"),
            // Kana says Japanese, not Chinese.
            ("en_us", "zh_cn", "歯車を作ろう"),
        ] {
            assert!(
                !in_target_language(source, target, text),
                "{target}: {text}"
            );
        }
    }

    #[test]
    fn recognizes_existing_korean_without_rewriting_control_codes() {
        for target in [
            "§6JEI에서 %s를 찾아요§r",
            "&AKEI 상태&r",
            "$(l:item)JEI 안내$()",
        ] {
            assert_eq!(
                classify_entry(
                    "ko_kr",
                    "guide.instructions",
                    "Find %s in JEI",
                    Some(target)
                ),
                EntryAction::Reuse(target),
            );
        }
        assert_eq!(
            classify_entry("ko_kr", "item.example.hybrid", "RF 충전", Some("RF 충전")),
            EntryAction::Reuse("RF 충전"),
        );
    }

    #[test]
    fn english_fallbacks_are_not_existing_korean_translations() {
        for fallback in [
            None,
            Some("  \t"),
            Some("§a$(br)\u{a0}%s§r"),
            Some("&AREAD THE <b>BOOK</b>&R"),
            Some("Press the key to read it."),
            Some("You can open the guide here"),
            Some("Click here"),
            Some("This machine transfers energy"),
        ] {
            assert_eq!(
                classify_entry("ko_kr", "guide.open", "Read the book", fallback),
                EntryAction::Translate,
                "{fallback:?}",
            );
        }
        assert_eq!(
            classify_entry(
                "de_de",
                "guide.open",
                "Read the book",
                Some("Lies das Buch")
            ),
            EntryAction::Reuse("Lies das Buch"),
        );
        assert_eq!(
            classify_entry(
                "en_us",
                "guide.open",
                "Lies das Buch",
                Some("You can read the book")
            ),
            EntryAction::Reuse("You can read the book"),
        );
    }

    #[test]
    fn skips_only_clear_literals_not_ordinary_uppercase_words() {
        for literal in [
            "  ",
            "§a%s§r",
            "12,345.6%",
            "§e32 RF/t§r",
            "25 °C",
            "JEI",
            "C418",
            "minecraft:book",
            "1.20.1",
        ] {
            assert_eq!(
                classify_entry("ko_kr", "status", literal, None),
                EntryAction::Literal(None)
            );
        }
        for label in ["ON", "OFF", "ON/OFF", "IN", "NO", "GOLD", "Options..."] {
            assert_eq!(
                classify_entry("ko_kr", "status", label, Some(label)),
                EntryAction::Translate
            );
        }
        assert_eq!(
            classify_entry(
                "ko_kr",
                "painting.example.moon.author",
                "Vincent van Gogh",
                Some("Vincent van Gogh")
            ),
            EntryAction::Literal(Some("Vincent van Gogh")),
        );
        assert_eq!(
            classify_entry(
                "ko_kr",
                "screen.quest.title",
                "A Legendary Journey",
                Some("The Legend of Zelda")
            ),
            EntryAction::Reuse("The Legend of Zelda"),
        );
        assert_eq!(
            classify_entry("ko_kr", "format", "%s", Some("§b%s§r")),
            EntryAction::Literal(Some("§b%s§r")),
        );
    }
}
