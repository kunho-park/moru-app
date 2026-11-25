//! Placeholder protection for translation.
//!
//! [`protect`] replaces every format code, colour code, tag, macro and
//! escape in a source string with a semantic token (`{{COLOR1}}`, `{{ARG}}`,
//! `{{BR}}`, …) so the model cannot corrupt it, and
//! [`ProtectedText::restore`] puts the literals back after translation with
//! a strict per-token count check.
//!
//! Positions are reported in Unicode scalar values, never bytes.

use std::borrow::Cow;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

/// Minecraft colour and format codes after `§` or `&`, in either case.
pub const MC_COLOR_CODE: &str = r"(?i:[0-9a-fk-or])";

/// The protection patterns, in overlap-priority order: when two patterns
/// match overlapping spans, the earlier one keeps its match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// Patchouli guidebook macros: `$(li)`, `$(l:entry/path)`, `$()`.
    /// First on purpose: the game's parser (`BookTextParser.COMMAND_PATTERN`,
    /// `\$\(([^)]*)\)`) treats the whole span as one atomic command.
    PatchouliMacro,
    /// KubeJS template interpolation `${...}`; ahead of
    /// [`Pattern::NamedPlaceholder`] so the `$` stays inside the token.
    JsTemplate,
    /// Java format specifiers: `%s`, `%d`, `%1$s`, `%%`.
    JavaFormat,
    /// Minecraft colour codes: `§a`, `§r`.
    McColorSection,
    /// Alternative colour codes: `&a`, `&r`.
    McColorAmpersand,
    /// Named placeholders: `{player}`.
    NamedPlaceholder,
    /// XML-like tags: `<b>`, `<font color="red">`, `<br />` — prose in angle
    /// brackets stays translatable.
    XmlTags,
    /// Escaped newline/carriage return/tab: `\n`, `\r`, `\t`.
    SpecialChars,
}

impl Pattern {
    /// Every pattern in priority order.
    pub const ALL: [Pattern; 8] = [
        Pattern::PatchouliMacro,
        Pattern::JsTemplate,
        Pattern::JavaFormat,
        Pattern::McColorSection,
        Pattern::McColorAmpersand,
        Pattern::NamedPlaceholder,
        Pattern::XmlTags,
        Pattern::SpecialChars,
    ];

    /// The pattern's name in reports and prompts.
    pub fn name(self) -> &'static str {
        match self {
            Pattern::PatchouliMacro => "patchouli_macro",
            Pattern::JsTemplate => "js_template",
            Pattern::JavaFormat => "java_format",
            Pattern::McColorSection => "mc_color_section",
            Pattern::McColorAmpersand => "mc_color_ampersand",
            Pattern::NamedPlaceholder => "named_placeholder",
            Pattern::XmlTags => "xml_tags",
            Pattern::SpecialChars => "special_chars",
        }
    }

    fn regex(self) -> &'static Regex {
        &PATTERN_REGEXES[self as usize]
    }
}

static PATTERN_REGEXES: LazyLock<[Regex; 8]> = LazyLock::new(|| {
    let space = r"\s";
    let word = r"\w";
    let tag_name = format!(r"[A-Za-z][{word}:.\-]*");
    let xml_tags = [
        // whitespace-free tags: <b>, </b>, <color=red>, <#FF0000>, <br/>
        format!(r"<[^>{space}]+>"),
        // attribute tags — every attribute carries =value
        format!(
            r#"{tag_name}(?:[{space}]+{tag_name}[{space}]*=[{space}]*(?:"[^"]*"|'[^']*'|[^{space}>]+))+[{space}]*/?>"#
        ),
        // spaced self-closing tag: <br />
        format!(r"{tag_name}[{space}]*/>"),
    ];
    let sources = [
        r"\$\([^)]*\)".to_owned(),
        r"\$\{[^{}]*\}".to_owned(),
        r"%(?:\d+\$)?[sdifxXobeEgGaAcChHnp%]".to_owned(),
        format!("§{MC_COLOR_CODE}"),
        format!("&{MC_COLOR_CODE}"),
        r"\{[^}]+\}".to_owned(),
        format!("{}|<{}|<{}", xml_tags[0], xml_tags[1], xml_tags[2]),
        r"\\[nrt]".to_owned(),
    ];
    sources.map(|source| Regex::new(&source).expect("placeholder pattern compiles"))
});

/// Any protected token: `{{COLOR}}`, `{{RESET}}`, `{{ARG1}}`, `{{VAR2}}`.
static TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{[A-Z]+\d*\}\}").expect("token pattern compiles"));

/// Every protected token in `text`, in order (`TOKEN_RE.findall`).
pub fn tokens(text: &str) -> impl Iterator<Item = &str> {
    TOKEN_RE.find_iter(text).map(|m| m.as_str())
}

/// An entry's displayed text, ignoring the same control syntax we protect
/// for the model. Unformatted input is borrowed, not copied.
pub(crate) fn visible_text(text: &str) -> Cow<'_, str> {
    static NOISE: LazyLock<Regex> = LazyLock::new(|| {
        let mut joined = TOKEN_RE.as_str().to_owned();
        for pattern in Pattern::ALL {
            joined.push('|');
            joined.push_str(pattern.regex().as_str());
        }
        Regex::new(&joined).expect("visible text pattern compiles")
    });
    NOISE.replace_all(text, "")
}

/// Patchouli macro bodies rendered as a line break or list bullet.
static PATCHOULI_BREAK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:br2?|2br|p|li\d?)\z").expect("patchouli break pattern compiles")
});

/// Semantic token kinds, so the model knows WHAT each token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Color,
    Reset,
    Arg,
    Var,
    Tag,
    Br,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Color => "COLOR",
            Kind::Reset => "RESET",
            Kind::Arg => "ARG",
            Kind::Var => "VAR",
            Kind::Tag => "TAG",
            Kind::Br => "BR",
        }
    }
}

/// Kind for the body of a `$(...)` macro, following `BookTextParser`'s own
/// dispatch onto the kinds the translator prompt documents.
fn classify_patchouli(body: &str) -> Kind {
    if matches!(body, "" | "reset" | "clear" | "nocolor") {
        return Kind::Reset;
    }
    if PATCHOULI_BREAK_RE.is_match(body) {
        return Kind::Br;
    }
    if matches!(body, "/l" | "/t" | "/c") {
        return Kind::Tag;
    }
    // "l:entry" is a link but bare "l" is bold.
    if let Some((name, _)) = body.split_once(':')
        && !name.is_empty()
    {
        return if name == "k" { Kind::Var } else { Kind::Tag };
    }
    if body == "playername" {
        return Kind::Var;
    }
    Kind::Color
}

fn classify(pattern: Pattern, original: &str) -> Kind {
    match pattern {
        Pattern::McColorSection | Pattern::McColorAmpersand => {
            let code = original.chars().nth(1).expect("colour code has two chars");
            if code.to_lowercase().eq(['r']) {
                Kind::Reset
            } else {
                Kind::Color
            }
        }
        Pattern::PatchouliMacro => classify_patchouli(&original[2..original.len() - 1]),
        Pattern::JsTemplate | Pattern::NamedPlaceholder => Kind::Var,
        Pattern::JavaFormat => Kind::Arg,
        Pattern::XmlTags => Kind::Tag,
        Pattern::SpecialChars => Kind::Br,
    }
}

/// One protected literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    /// The literal as it appears in the source.
    pub original: String,
    /// The token that replaced it.
    pub token: String,
    pub kind: Kind,
    /// Start of the literal in the source, in scalar values.
    pub position: usize,
}

/// Restoration found a missing, surplus or unknown token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceholderError {
    pub original: String,
}

impl fmt::Display for PlaceholderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Placeholder validation failed for original text: '{}'",
            self.original
        )
    }
}

impl std::error::Error for PlaceholderError {}

/// Text with placeholders replaced by tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedText {
    pub original: String,
    pub protected: String,
    /// Placeholders from the LAST position to the first.
    pub placeholders: Vec<Placeholder>,
}

/// The ARG token that stands for several distinct positional arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollapsedArg {
    pub token: String,
    pub literal: String,
    pub occurrences: usize,
}

/// An unindexed java specifier consumes the NEXT argument.
fn is_positional_arg(literal: &str) -> bool {
    let mut chars = literal.chars();
    chars.next() == Some('%')
        && chars
            .next()
            .is_some_and(|c| "sdifxXobeEgGaAcChHnp".contains(c))
        && chars.next().is_none()
}

impl ProtectedText {
    /// `Some` when the source collapsed two or more distinct unindexed
    /// arguments ("Added %s to %s") into one shared token.
    pub fn collapsed_positional_arg(&self) -> Option<CollapsedArg> {
        let mut found: Option<CollapsedArg> = None;
        for placeholder in self.placeholders.iter().filter(|p| p.kind == Kind::Arg) {
            match &mut found {
                None => {
                    found = Some(CollapsedArg {
                        token: placeholder.token.clone(),
                        literal: placeholder.original.clone(),
                        occurrences: 1,
                    });
                }
                Some(collapsed) if collapsed.token != placeholder.token => return None,
                Some(collapsed) => collapsed.occurrences += 1,
            }
        }
        found.filter(|c| c.occurrences >= 2 && is_positional_arg(&c.literal))
    }

    /// Rewrite per-occurrence `{{ARGk}}` numbering over a collapsed `{{ARG}}`
    /// into indexed literals (`%k$s`). Returns the rewritten text and the
    /// consumed token, or `None` when the numbering is absent or incomplete.
    fn resolve_collapsed_arg(&self, translated: &str) -> Option<(String, String)> {
        let collapsed = self.collapsed_positional_arg()?;
        if translated.contains(&collapsed.token) {
            return None;
        }
        let numbered: Vec<String> = (1..=collapsed.occurrences)
            .map(|index| format!("{{{{ARG{index}}}}}"))
            .collect();
        if numbered
            .iter()
            .any(|form| translated.matches(form.as_str()).count() != 1)
        {
            return None;
        }
        let conversion = collapsed.literal.chars().nth(1).expect("specifier char");
        let mut result = translated.to_owned();
        for (index, form) in numbered.iter().enumerate() {
            result = result.replace(form.as_str(), &format!("%{}${conversion}", index + 1));
        }
        Some((result, collapsed.token))
    }

    /// Restore the literals in a translation. Strict: every token must occur
    /// exactly as often as in the protected source, and nothing token-shaped
    /// may remain. The one repair is per-occurrence numbering of a collapsed
    /// positional argument (see [`ProtectedText::collapsed_positional_arg`]).
    pub fn restore(&self, translated: &str) -> Result<String, PlaceholderError> {
        // (token, literal, expected count), in first-seen order.
        let mut tokens: Vec<(&str, &str, usize)> = Vec::new();
        for placeholder in &self.placeholders {
            match tokens.iter_mut().find(|(t, _, _)| *t == placeholder.token) {
                Some(entry) => entry.2 += 1,
                None => tokens.push((&placeholder.token, &placeholder.original, 1)),
            }
        }

        let mut result = translated.to_owned();
        if let Some((resolved, consumed)) = self.resolve_collapsed_arg(&result) {
            result = resolved;
            tokens.retain(|(t, _, _)| *t != consumed);
        }

        // Longest token first so a numbered form is never corrupted by
        // replacing a shorter one; equal lengths keep their order.
        tokens.sort_by_key(|(token, _, _)| std::cmp::Reverse(token.chars().count()));
        let mut has_issues = false;
        for (token, literal, expected) in tokens {
            if result.matches(token).count() != expected {
                has_issues = true;
                continue;
            }
            result = result.replace(token, literal);
        }

        if has_issues || TOKEN_RE.is_match(&result) {
            return Err(PlaceholderError {
                original: self.original.clone(),
            });
        }
        Ok(result)
    }

    /// True when the text is nothing but tokens and whitespace.
    pub fn is_only_placeholders(&self) -> bool {
        if self.placeholders.is_empty() {
            return false;
        }
        let mut rest = self.protected.clone();
        for placeholder in &self.placeholders {
            rest = rest.replace(&placeholder.token, "");
        }
        rest.trim().is_empty()
    }
}

/// Replace placeholders with tokens.
///
/// Tokens are numbered per kind only when one text mixes two or more
/// distinct literals of that kind; the number then identifies the literal,
/// in first-appearance order, and repeats of one literal share one token.
pub fn protect(text: &str) -> ProtectedText {
    // (byte start, literal, kind)
    let mut matches: Vec<(usize, &str, Kind)> = Vec::new();
    let mut claimed: Vec<(usize, usize)> = Vec::new();
    for pattern in Pattern::ALL {
        for found in pattern.regex().find_iter(text) {
            let (start, end) = (found.start(), found.end());
            if claimed
                .iter()
                .any(|&(c_start, c_end)| start < c_end && c_start < end)
            {
                continue;
            }
            claimed.push((start, end));
            matches.push((start, found.as_str(), classify(pattern, found.as_str())));
        }
    }
    matches.sort_by_key(|&(start, _, _)| start);

    let mut literals_by_kind: Vec<(Kind, Vec<&str>)> = Vec::new();
    for &(_, original, kind) in &matches {
        match literals_by_kind.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, seen)) if seen.contains(&original) => {}
            Some((_, seen)) => seen.push(original),
            None => literals_by_kind.push((kind, vec![original])),
        }
    }

    let mut protected = String::with_capacity(text.len());
    let mut placeholders = Vec::with_capacity(matches.len());
    let mut copied = 0;
    let mut chars_before = 0;
    for &(start, original, kind) in &matches {
        let literals = &literals_by_kind
            .iter()
            .find(|(k, _)| *k == kind)
            .expect("kind recorded above")
            .1;
        let token = if literals.len() == 1 {
            format!("{{{{{}}}}}", kind.as_str())
        } else {
            let number = literals
                .iter()
                .position(|l| *l == original)
                .expect("literal")
                + 1;
            format!("{{{{{}{number}}}}}", kind.as_str())
        };
        chars_before += text[copied..start].chars().count();
        protected.push_str(&text[copied..start]);
        protected.push_str(&token);
        placeholders.push(Placeholder {
            original: original.to_owned(),
            token,
            kind,
            position: chars_before,
        });
        chars_before += original.chars().count();
        copied = start + original.len();
    }
    protected.push_str(&text[copied..]);
    placeholders.reverse();

    ProtectedText {
        original: text.to_owned(),
        protected,
        placeholders,
    }
}

pub fn has_placeholder(text: &str) -> bool {
    Pattern::ALL
        .iter()
        .any(|pattern| pattern.regex().is_match(text))
}

/// Count every pattern's matches on its own (no overlap removal), in
/// pattern order, leaving out patterns with no match.
pub fn count_placeholders(text: &str) -> Vec<(Pattern, usize)> {
    Pattern::ALL
        .into_iter()
        .map(|pattern| (pattern, pattern.regex().find_iter(text).count()))
        .filter(|&(_, count)| count > 0)
        .collect()
}

#[cfg(test)]
mod tests;
