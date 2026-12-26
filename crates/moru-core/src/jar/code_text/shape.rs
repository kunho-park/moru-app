//! What a text looks like: something to read, or a name for the program.

use std::sync::LazyLock;

use regex::Regex;

/// Two letters in a row, in any script.
pub fn has_word(text: &str) -> bool {
    let mut after_letter = false;
    text.chars().any(|c| {
        let is_word = after_letter && c.is_alphabetic();
        after_letter = c.is_alphabetic();
        is_word
    })
}

/// Whether there is no space in it.
pub fn is_single(text: &str) -> bool {
    !text.trim().contains(char::is_whitespace)
}

/// Whether a text without a space is a word as somebody writes one, such as
/// `Unknown` or `Resetting...`, and not `PlayerEvents` or `Thigh_R`.
pub fn is_word(text: &str) -> bool {
    let word = text.trim_matches(|c: char| !c.is_alphanumeric());
    let mut letters = word.chars();
    let starts = letters
        .next()
        .is_some_and(|c| c.is_uppercase() || c.is_alphabetic() && !c.is_ascii());
    starts
        && letters.clone().next().is_some()
        && letters.all(|c| c.is_lowercase() || c.is_alphabetic() && !c.is_ascii())
}

/// Colours, and the places for values, which hold letters nobody reads. The
/// One Probe has keys as `{*key*}` and styles as `{=style=}`.
static NO_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"§.|%(?:\d+\$)?[-+#0,( ]*\d*(?:\.\d+)?[a-zA-Z%]|\{(?:\w*|\*[^*{}]*\*|=[^={}]*=)\}|\\u[0-9a-fA-F]{4}|\x01",
    )
    .expect("place pattern compiles")
});

/// What only a program reads, however it is written.
static CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        ^(?:
            [\#@]?[a-z0-9_.\-]+:[a-z0-9_./\-\x01%]+         # an ID
          | [\w$\-%]+(?:\.[\w$\-\x01%]+)+[.:]?           # a name with dots
          | [\w./\\\-%\x01]*[/\\.][\w\-%\x01]+\.[a-z0-9]{2,6} # a file
          | [\w\-%.\x01]+\.(?:json5?|png|toml|txt|nbt|ogg|class|java|zip|jar|lang|properties|cfg|md|ya?ml|xml|mca|dat|snbt|js)
          | (?i:https?|file|jar|mailto|jdbc):\S*
          | www\.\S+
          | [\w<>$]*\(\S*\)(?:[BCDFIJSZV]|\[*L\S+;)         # a method
          | L[\w/$]+;
          | [\w$]+(?:/[\w$]+){2,}                          # a class
          | !?/[a-z]\S*(?:\s.*)?                           # a command
          | [a-z]+(?:[A-Z][a-z0-9]*)+                      # camelCase
          | [a-z0-9]+(?:[_\-][a-z0-9\x01]+)+               # snake_case
          | [A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+                  # A_CONSTANT
          | [\w\-%\x01]*\*?\.[a-z0-9]{2,5}                 # files of a kind
          | [IVXLCDM]{1,6}                                 # a Roman number
          | [\#0-9A-Fa-f\x01x]*[\#0-9\x01][\#0-9A-Fa-f\x01x]* # a number, a colour
          | [A-F]+|[A-F][a-f]|[a-f]{1,2}|[a-f]{6}|[a-f]{8}      # and one without digits
          | (?:q|query|v|variable|t|temp|c|context|math)\.\w.*  # MoLang
          | (?:[^\s=,]+|\w+=[^\s,]+)(?:\ \w+=[^\s,]+)+          # properties
        )$",
    )
    .expect("code pattern compiles")
});

/// Whether there is something to translate in a text the code shows.
pub fn is_translatable(text: &str) -> bool {
    let text = text.trim();
    (!CODE.is_match(text) || explains(text)) && has_word(&NO_WORDS.replace_all(text, " "))
}

/// A line of help that begins with its command: `/cu log: post links to logs`.
fn explains(text: &str) -> bool {
    let said = text.split_once(": ").or_else(|| text.split_once(" - "));
    text.starts_with('/') && said.is_some_and(|(_, said)| said.trim().contains(' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_told_from_a_name() {
        for name in [
            "PlayerEvents",
            "Thigh_R",
            "id",
            "UNKNOWN",
            "Phase1",
            "a.b",
            "x",
        ] {
            assert!(!is_word(name), "{name}");
        }
        for word in ["Unknown", "Resetting...", "[Socket]", "속도", " Close "] {
            assert!(is_word(word) && is_single(word), "{word}");
        }
        assert!(!is_single("Two words"));
    }

    #[test]
    fn only_words_are_translated() {
        for code in [
            "§a%s",
            "%d%%",
            "{0}",
            "{*tooltip.lootr.chest*}",
            "block.create.shaft",
            "net/minecraft/world/Level",
            "r.%d.%d.mca",
            "XIV",
            "#FF00AA",
            "ffccee",
            "q.bedrock_stateful('cufant', 'cry')",
            "v.pokemon.max_hp * 0.33",
            "Bulbasaur level=10",
            "species=\"\u{1}\" level=\u{1} shiny=yes",
            "FFEEDD",
            "FE",
            "/dh help",
            "https://moru.gg/a",
            "epicDrop",
            "armor_negation",
            "DAMAGE_LAYERS",
            "*.png",
            "%s.csh",
            "Lcom/foo/Bar;",
            "config/create.toml",
            "0x1F",
            "minecraft:stone",
            "gui.%s.tab",
            "getName()Ljava/lang/String;",
        ] {
            assert!(!is_translatable(code), "{code}");
        }
        for text in [
            "/cu log: post links to logs",
            "Speed: \u{1}",
            "Speed:",
            "Quit",
            "startup",
            "Add",
            "Axe",
            "Facade",
            "B=bold, I=italic",
            "v. good",
            "dead",
            "Run '/dh help' for more",
            "e.g. a pump",
            "§aOn",
            "Eff: %s%%",
            "{=ok=}Ready",
            "Are you sure?",
            "AE2 configuration reloaded",
            "No Train with id \u{1}[...] was found",
        ] {
            assert!(is_translatable(text), "{text}");
        }
    }
}
