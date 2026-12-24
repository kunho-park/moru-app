//! What a model has to be told about a language: its name, and what goes
//! wrong most often when a game is translated into it.

use std::borrow::Cow;

use super::Tier;

/// The English name of a Minecraft locale's language.
pub fn language(locale: &str) -> Cow<'static, str> {
    let locale = locale.to_ascii_lowercase();
    let name = match locale.as_str() {
        "en_us" => "English",
        "en_gb" => "British English",
        "es_es" => "Spanish as written in Spain",
        "es_mx" => "Mexican Spanish",
        "es_ar" => "Argentinian Spanish",
        "fr_ca" => "Canadian French",
        "pt_br" => "Brazilian Portuguese",
        "pt_pt" => "European Portuguese",
        "sr_cs" => "Serbian in Latin letters",
        "sr_sp" => "Serbian in Cyrillic letters",
        "zh_cn" => "Simplified Chinese",
        "zh_tw" => "Traditional Chinese as written in Taiwan",
        "zh_hk" => "Traditional Chinese as written in Hong Kong",
        "lzh" => "Classical Chinese",
        _ => match code(&locale) {
            "af" => "Afrikaans",
            "ar" => "Arabic",
            "az" => "Azerbaijani",
            "be" => "Belarusian",
            "bg" => "Bulgarian",
            "bs" => "Bosnian",
            "ca" => "Catalan",
            "cs" => "Czech",
            "cy" => "Welsh",
            "da" => "Danish",
            "de" => "German",
            "el" => "Greek",
            "en" => "English",
            "eo" => "Esperanto",
            "es" => "Spanish",
            "et" => "Estonian",
            "eu" => "Basque",
            "fa" => "Persian",
            "fi" => "Finnish",
            "fil" => "Filipino",
            "fr" => "French",
            "ga" => "Irish",
            "gl" => "Galician",
            "he" => "Hebrew",
            "hi" => "Hindi",
            "hr" => "Croatian",
            "hu" => "Hungarian",
            "hy" => "Armenian",
            "id" => "Indonesian",
            "is" => "Icelandic",
            "it" => "Italian",
            "ja" => "Japanese",
            "ka" => "Georgian",
            "kk" => "Kazakh",
            "kn" => "Kannada",
            "ko" => "Korean",
            "la" => "Latin",
            "lt" => "Lithuanian",
            "lv" => "Latvian",
            "mk" => "Macedonian",
            "mn" => "Mongolian",
            "ms" => "Malay",
            "mt" => "Maltese",
            "nl" => "Dutch",
            "no" | "nb" => "Norwegian Bokmål",
            "nn" => "Norwegian Nynorsk",
            "pl" => "Polish",
            "pt" => "Portuguese",
            "ro" => "Romanian",
            "ru" => "Russian",
            "sk" => "Slovak",
            "sl" => "Slovenian",
            "sq" => "Albanian",
            "sv" => "Swedish",
            "ta" => "Tamil",
            "th" => "Thai",
            "tr" => "Turkish",
            "tt" => "Tatar",
            "uk" => "Ukrainian",
            "uz" => "Uzbek",
            "vi" => "Vietnamese",
            _ => return Cow::Owned(format!("the language of Minecraft's locale {locale}")),
        },
    };
    Cow::Borrowed(name)
}

fn code(locale: &str) -> &str {
    locale.split('_').next().unwrap_or(locale)
}

const KOREAN_VOICE: &str = "- Unless the pack's own notes say otherwise, explanations, quests, guide books and messages end in -합니다/-입니다. Instructions end in -하세요, and so do the goals of advancements, as in the game itself (`등불 40개를 모으세요`), a short line with its full stop too. Titles, buttons and labels end in a noun, a task's title in a noun or -기 without 을/를 (`등불 40개 모으기`, `저장`).
- Whoever talks keeps one level: 반말 (-어, -지) among friends and family, from children, in jokes and when somebody talks to himself; -어요 or -습니다 where one is polite to a guest, a customer or an audience. A diary is in -다 (`비가 왔다`), or in 반말 where it chats with its reader. A notice ends in a noun or -하십시오 (`출입 금지`).";
const KOREAN: &str = "- Leave out what Korean leaves out: 당신, 너, 그것, 그녀, 이것은. The plural -들 only where it matters.
- No English in Korean words: not `~에 의해`, `~을 가지고 있다`, `~하는 것이 가능하다`, `~되어진다`, `~할 수 있게 해 준다`, but the verb a Korean would use. Say what happens, not what a thing grants or provides: `체력이 서서히 회복됩니다`, not `체력 재생을 제공합니다`; `더 빨리 달립니다`, not `이동 속도 증가를 부여합니다`. Short sentences in Korean order, with the condition first.
- A particle fits the sound before it. After `{{ARG}}` or `{{VAR}}`, which may end either way, write both: `{{ARG}}을(를)`, `{{ARG}}이(가)`, `{{ARG}}(으)로`. Not in what somebody says: there the particle is left out (`{{ARG}} 봤어?`).
- Counting: number, then unit, behind the thing: `열쇠 3개`, `늑대 두 마리`.
- A map that people download and play is a 맵 (`이 맵`, `맵 제작자`), never a 지도: that is the item. A modpack is a 모드팩.
- How someone died is told as the game tells it: `{{ARG1}}이(가) {{ARG2}}에게 {{ARG3}}(으)로 살해당했습니다`. Where 에게 doesn't go with the verb, the killer is the subject: `{{ARG2}}이(가) {{ARG1}}을(를) 불태웠습니다`.";
const KOREAN_NAMES: &str = "- Write what is only a sound in Hangul as it is pronounced, the names of characters too, but not user names. Do not mix halves: a name is translated whole or written by sound whole, unless that is how players say it. Mods and brands keep their own letters.
- A weapon called Blade is a 검; 칼날 is only its edge.
- No hyphens or middle dots; a space between the words of a name (`서리 망치`).";

const JAPANESE_VOICE: &str = "- Unless the pack's own notes say otherwise, explanations, quests, guide books and messages are in です・ます, a short line with its full stop too. Names, titles, buttons, tasks and the goals of advancements end in a noun or a plain verb, as in the game itself（`灯籠を40個集める`、`保存`）.
- Whoever talks keeps one level and one first person: plain speech among friends and family, from children, in jokes and when somebody talks to himself; です・ます where one is polite to a guest, a customer or an audience. A diary is in plain past（`雨が降った`）, a notice ends in a noun（`立入禁止`）.";
const JAPANESE: &str = "- Leave out what Japanese leaves out: あなた、それ、彼、彼女. No 〜することができます where 〜できます or the verb alone will do; no passive that only copies English.
- 、。！？「」 in full width, digits in half width, no spaces between Japanese words.
- Counting with the right counter: `鍵を3本`、`オオカミ2匹`.
- A map that people download and play is a マップ, never a 地図: that is the item.";
const JAPANESE_NAMES: &str = "- Katakana for what the Japanese game or its players write in katakana, and for what is only a sound; everyday words in kanji (`霜の槌`, not a string of katakana for plain words). A name is one or the other as a whole where possible. ・ only between the parts of a person's name.";

const CHINESE_VOICE: &str = "- Unless the pack's own notes say otherwise, the player is 你, never 您, and explanations are plain and short. Tasks, goals and buttons begin with a verb（`收集40盏灯笼`、`保存`）.
- Dialogue is spoken language, with the particles its speaker would use（吧、啊、呢）. A diary is short and plain, a notice has four to six characters（`禁止入内`）.";
const SIMPLIFIED: &str = "- Simplified characters and the wording of mainland China and of the game's official 简体中文.
- Leave out what Chinese leaves out: 你的, 它, 这个, 一个, 可以, 将, 当…时. No chains of 的, no 进行 with a verb, no 被 that only copies English.
- ，。！？：；“”（） in full width, no space between Chinese and numbers or tokens.
- Counting with the right measure word: `3把钥匙`、`两只狼`.";
const SIMPLIFIED_NAMES: &str = "- Two to five characters where the meaning fits in them, built like the game's own names (`末影珍珠`、`下界合金锭`). Translate the meaning; use sound only for what has none.";
const TRADITIONAL: &str = "- Traditional characters and the wording of Taiwan and of the game's official 繁體中文: 物品欄, 伺服器, 設定, 品質, 滑鼠, 螢幕, and not 物品欄位, 服務器, 設置, 質量, 鼠標, 屏幕.
- Leave out what Chinese leaves out: 你的, 它, 這個, 一個, 可以, 將, 當…時. No chains of 的, no 進行 with a verb, no 被 that only copies English.
- ，。！？：；「」（） in full width, no space between Chinese and numbers or tokens.
- Counting with the right measure word: `3把鑰匙`、`兩隻狼`.";
const TRADITIONAL_NAMES: &str = "- Two to five characters where the meaning fits in them, built like the game's own names (`終界珍珠`、`獄髓錠`). Translate the meaning; use sound only for what has none.";

const ENGLISH_VOICE: &str = "- Unless the pack's own notes say otherwise, speak to the player as `you`, in plain, lively sentences with contractions. Tasks and goals begin with a verb. Dialogue sounds like its speaker, a diary like notes to oneself, a notice has two or three words (`No Entry`).";
const ENGLISH: &str = "- Names, titles and buttons in Title Case, everything else in sentence case.
- Write what the original means, not its order or its honorifics: no `please` for a polite ending, no `it is said that` for a hearsay ending. Supply the subject English needs from the scene.";
const ENGLISH_NAMES: &str = "- Title Case, two or three words, the way the game names things: `Frost Hammer`, `Block of Amber`. Translate what the words mean; romanize only what is a name of a person or a place, or only a sound.";

const GERMAN: &str = "- The player is `du`. Buttons and tasks in the infinitive (`Speichern`, `40 Laternen sammeln`), explanations as sentences.
- Names as German compounds, not English word order (`Frosthammer`, not `Frost Hammer`); no Title Case. „…“ as quotation marks.
- Word a sentence so that a value the game fills in needs no case or gender.";
const FRENCH: &str = "- The player is `vous`. Buttons and tasks in the infinitive (`Enregistrer`, `Collecter 40 lanternes`). Only the first word of a title has a capital.
- A space before `!`, `?`, `:` and `;`, and « … » as quotation marks.
- Word a sentence so that a value the game fills in needs no gender or article.";
const SPANISH: &str = "- The player is `tú`, or `vos` and `ustedes` where the country says so. Buttons and tasks in the infinitive. Only the first word of a title has a capital. `¿…?` and `¡…!`.
- Word a sentence so that a value the game fills in needs no gender or article.";
const PORTUGUESE: &str = "- The player is `você`. Buttons and tasks in the infinitive or as the official translation has them. Only the first word of a title has a capital.
- Word a sentence so that a value the game fills in needs no gender or article.";
const RUSSIAN: &str = "- The player is `вы`, in lower case. Buttons and tasks in the infinitive (`Собрать 40 фонарей`). Only the first word of a title has a capital, «…» as quotation marks.
- Word a sentence so that a value the game fills in needs no case: `Собрано: {{ARG}}`.";
const OTHER: &str = "- Take the game's official translation as the model for how the player is addressed, for capitals and punctuation, and for how buttons and tasks are worded.
- Word a sentence so that a value the game fills in needs no case, gender or article.";

/// Notes for whoever translates into the language of `locale`.
pub(super) fn notes(locale: &str, tier: Tier) -> &'static str {
    // A small model follows the one thing that shows in every row.
    if tier == Tier::Local {
        return voice_notes(locale);
    }
    macro_rules! joined {
        ($($part:expr),+) => {{
            static TEXT: std::sync::LazyLock<String> =
                std::sync::LazyLock::new(|| [$($part),+].join("\n"));
            &TEXT
        }};
    }
    match code(locale) {
        "ko" => joined!(KOREAN_VOICE, KOREAN, KOREAN_NAMES),
        "ja" => joined!(JAPANESE_VOICE, JAPANESE, JAPANESE_NAMES),
        "zh" if locale.eq_ignore_ascii_case("zh_cn") => {
            joined!(CHINESE_VOICE, SIMPLIFIED, SIMPLIFIED_NAMES)
        }
        "zh" => joined!(CHINESE_VOICE, TRADITIONAL, TRADITIONAL_NAMES),
        "en" => joined!(ENGLISH_VOICE, ENGLISH, ENGLISH_NAMES),
        _ => voice_notes(locale),
    }
}

/// How a text in the language of `locale` speaks to the player.
pub(super) fn voice_notes(locale: &str) -> &'static str {
    match code(locale) {
        "ko" => KOREAN_VOICE,
        "ja" => JAPANESE_VOICE,
        "zh" => CHINESE_VOICE,
        "en" => ENGLISH_VOICE,
        "de" => GERMAN,
        "fr" => FRENCH,
        "es" => SPANISH,
        "pt" => PORTUGUESE,
        "ru" => RUSSIAN,
        _ => OTHER,
    }
}

/// How the language of `locale` makes names.
pub(super) fn name_notes(locale: &str) -> &'static str {
    match code(locale) {
        "ko" => KOREAN_NAMES,
        "ja" => JAPANESE_NAMES,
        "zh" if locale.eq_ignore_ascii_case("zh_cn") => SIMPLIFIED_NAMES,
        "zh" => TRADITIONAL_NAMES,
        "en" => ENGLISH_NAMES,
        "de" => {
            "- German compounds (`Frosthammer`), hyphens only where a compound would be hard to read, a capital for each noun."
        }
        _ => {
            "- The grammar of the language: its word order, its gender, its capitals, in the form a list of items shows."
        }
    }
}
