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
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::lines::Frame;

/// Minecraft colour and format codes after `§` or `&`: a letter in either
/// case, or a colour of one's own.
pub const MC_COLOR: &str = r"(?:#[0-9A-Fa-f]{6}|(?i:[0-9a-fk-or]))";

/// The letters that end a format specifier in `java.util.Formatter`. C's `%i`
/// and `%p` are not among them, and Minecraft's own formatter reads only `%s`
/// and `%%`, so "0.2%p" and "25%ige" are prose.
pub const JAVA_CONVERSIONS: &str = "sdfxXobeEgGaAcChHn";

/// The protection patterns, in overlap-priority order: when two patterns
/// match overlapping spans, the earlier one keeps its match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// Patchouli guidebook macros: `$(li)`, `$(l:entry/path)`, `$()`, and
    /// `/$`, which the book turns into `$()` before it reads any command.
    /// First on purpose: the game's parser (`BookTextParser.COMMAND_PATTERN`,
    /// `\$\(([^)]*)\)`) treats the whole span as one atomic command.
    PatchouliMacro,
    /// KubeJS template interpolation `${...}`; ahead of
    /// [`Pattern::NamedPlaceholder`] so the `$` stays inside the token.
    JsTemplate,
    /// `%player%`, as plugins and some mods write a name to fill in; ahead of
    /// [`Pattern::JavaFormat`], which would read `%s` in `%supporter%`.
    PercentName,
    /// Java format specifiers: `%s`, `%d`, `%1$s`, `%%`.
    JavaFormat,
    /// Minecraft colour codes: `§a`, `§r`, and `§#3AADE4`.
    McColorSection,
    /// The same as quest books and chat plugins write them: `&a`, `&r`,
    /// `&#3AADE4`.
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
    pub const ALL: [Pattern; 9] = [
        Pattern::PatchouliMacro,
        Pattern::JsTemplate,
        Pattern::PercentName,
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
            Pattern::PercentName => "percent_name",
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

    fn matches(self, text: &str) -> regex::Matches<'static, '_> {
        let prose = match self {
            // `/$` closes what a `$(…)` opened; without one, "$5/$10" is a
            // price.
            Pattern::PatchouliMacro => !text.contains("$("),
            Pattern::XmlTags => is_shown_tag(text),
            _ => false,
        };
        self.regex().find_iter(if prose { "" } else { text })
    }
}

/// Whether `text` is only a word in angle brackets, `<unnamed>`: a tag with
/// nothing to format is what the player sees.
fn is_shown_tag(text: &str) -> bool {
    let word = text.trim().strip_prefix('<');
    let word = word.and_then(|rest| rest.strip_suffix('>'));
    word.is_some_and(|word| {
        word.chars().all(char::is_alphabetic)
            && !matches!(word, "reset" | "newline")
            && (word.len() > 3 || !word.is_ascii())
    })
}

static PATTERN_REGEXES: LazyLock<[Regex; 9]> = LazyLock::new(|| {
    let space = r"\s";
    let word = r"\w";
    let tag_name = format!(r"[A-Za-z][{word}:.\-]*");
    let xml_tags = [
        // whitespace-free tags: <b>, </b>, <color=red>, <#FF0000>, <br/>.
        // A name begins in Latin letters: <未設定> is a word.
        format!(r"<(?:[A-Za-z]|[^>{space}\p{{L}}])[^>{space}]*>"),
        // attribute tags — every attribute carries =value
        format!(
            r#"{tag_name}(?:[{space}]+{tag_name}[{space}]*=[{space}]*(?:"[^"]*"|'[^']*'|[^{space}>]+))+[{space}]*/?>"#
        ),
        // spaced self-closing tag: <br />
        format!(r"{tag_name}[{space}]*/>"),
    ];
    let sources = [
        r"/\$|\$\([^)]*\)".to_owned(),
        r"\$\{[^{}]*\}".to_owned(),
        r"%[A-Za-z_]{3,}%".to_owned(),
        format!(r"%(?:\d+\$)?[{JAVA_CONVERSIONS}%]"),
        format!("§{MC_COLOR}"),
        format!("&{MC_COLOR}"),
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
    // Most lines have none of what a pattern begins with.
    if !text.contains(['$', '%', '§', '&', '{', '<', '\\']) || is_shown_tag(text) {
        return Cow::Borrowed(text);
    }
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
        Pattern::PatchouliMacro if original == PATCHOULI_RESET => Kind::Reset,
        Pattern::PatchouliMacro => classify_patchouli(&original[2..original.len() - 1]),
        Pattern::JsTemplate | Pattern::PercentName | Pattern::NamedPlaceholder => Kind::Var,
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
    /// Of a format specifier a model sees by its number.
    value: Option<Value>,
}

/// Which value the game puts at a format specifier: the lines of a text are
/// filled in one by one, and what has no number takes the next.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Value {
    line: usize,
    place: usize,
    /// What is made of it: `s`, `d`, `.1f`.
    form: String,
    is_numbered: bool,
}

impl Value {
    fn is_same(&self, other: &Value) -> bool {
        (self.line, self.place, &self.form) == (other.line, other.place, &other.form)
    }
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
    shown: Shown,
    /// Of a text of several lines ([`crate::lines`]), what is around them.
    frame: Option<Box<Frame>>,
}

/// What of a text `protected` shows other than tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// Nothing.
    Tokens,
    /// Each `%%` as the percent sign the game prints for it.
    Percents,
    /// None of the codes, which colour the text letter by letter:
    /// [`ProtectedText::restore`] spreads them over the translation.
    Letters,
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
        && chars.next().is_some_and(|c| JAVA_CONVERSIONS.contains(c))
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
    /// into indexed literals (`%k$s`), or into the plain ones where they stand
    /// in their own order. Returns the rewritten text and the consumed token,
    /// or `None` when the numbering is absent or incomplete.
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
        let in_order = numbered
            .iter()
            .map(|form| translated.find(form.as_str()))
            .is_sorted();
        let mut result = translated.to_owned();
        for (index, form) in numbered.iter().enumerate() {
            let literal = if in_order {
                collapsed.literal.clone()
            } else {
                format!("%{}${conversion}", index + 1)
            };
            result = result.replace(form.as_str(), &literal);
        }
        Some((result, collapsed.token))
    }

    /// Restore the literals in a translation. Strict: every token must occur
    /// exactly as often as in the protected source, and nothing token-shaped
    /// may remain. The one repair is per-occurrence numbering of a collapsed
    /// positional argument (see [`ProtectedText::collapsed_positional_arg`]).
    pub fn restore(&self, translated: &str) -> Result<String, PlaceholderError> {
        let broken = || PlaceholderError {
            original: self.original.clone(),
        };
        let mut result = translated.to_owned();
        match self.shown {
            Shown::Tokens => {}
            Shown::Percents => {
                result = result.replace(PERCENT, "%").replace(['%', '％'], PERCENT);
                if result.matches(PERCENT).count() != self.original.matches(PERCENT).count() {
                    return Err(broken());
                }
            }
            Shown::Letters if TOKEN_RE.is_match(translated) || translated.trim().is_empty() => {
                return Err(broken());
            }
            Shown::Letters => return Ok(spread(&self.original, translated)),
        }
        // (token, literal, expected count), in first-seen order.
        let mut tokens: Vec<(&str, &str, usize)> = Vec::new();
        for placeholder in &self.placeholders {
            match tokens.iter_mut().find(|(t, _, _)| *t == placeholder.token) {
                Some(entry) => entry.2 += 1,
                None => tokens.push((&placeholder.token, &placeholder.original, 1)),
            }
        }

        if let Some((resolved, consumed)) = self.resolve_collapsed_arg(&result) {
            result = resolved;
            tokens.retain(|(t, _, _)| *t != consumed);
        }

        let moved = self.moved_values(&result);
        for (token, literal, _) in &mut tokens {
            if let Some((_, numbered)) = moved.iter().find(|(moved, _)| moved == token) {
                *literal = numbered;
            }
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
            return Err(broken());
        }
        Ok(result)
    }

    /// The tokens of values without a number that stand in another order in
    /// `translated` than the game counts them, each with a literal that says
    /// which it is.
    fn moved_values(&self, translated: &str) -> Vec<(&str, String)> {
        let values: Vec<(&Placeholder, &Value)> = self
            .placeholders
            .iter()
            .rev()
            .filter_map(|code| Some((code, code.value.as_ref()?)))
            .filter(|(_, value)| !value.is_numbered)
            .collect();
        let of_one_line = values.chunk_by(|(_, one), (_, next)| one.line == next.line);
        let moved = of_one_line.filter(|line| {
            let places = line.iter().map(|(code, _)| translated.find(&code.token));
            !places.is_sorted()
        });
        moved
            .flatten()
            .map(|(code, value)| {
                let Value { place, form, .. } = value;
                (code.token.as_str(), format!("%{place}${form}"))
            })
            .collect()
    }

    /// `text`, a translation as its file has it, the way a model sees this
    /// one: the codes the two share as this one's tokens, and of a value the
    /// token of the one the game puts there. A code this one does not have
    /// stays as it is.
    pub fn told(&self, text: &str) -> String {
        if TOKEN_RE.is_match(text) {
            return text.to_owned();
        }
        let by_line = self.frame.is_some();
        let mut own = shielded(text, by_line);
        if own.placeholders.is_empty() && !self.placeholders.is_empty() {
            // Coloured letter by letter, unlike its source.
            own = tokenized(
                text,
                &wide_spans(text),
                Shown::Tokens,
                Values::Each { by_line },
            );
        }
        let mut left: Vec<&Placeholder> = self.placeholders.iter().rev().collect();
        let mut out = String::with_capacity(own.protected.len());
        let mut rest = own.protected.as_str();
        for code in own.placeholders.iter().rev() {
            let Some((before, after)) = rest.split_once(code.token.as_str()) else {
                break;
            };
            out.push_str(before);
            let known = left
                .iter()
                .position(|known| match (&known.value, &code.value) {
                    (Some(known), Some(value)) => known.is_same(value),
                    _ => known.original == code.original,
                });
            match known {
                Some(at) => out.push_str(&left.remove(at).token),
                None => out.push_str(&code.original),
            }
            rest = after;
        }
        out.push_str(rest);
        out
    }

    /// How many lines the text has as rows of its file.
    pub fn lines(&self) -> usize {
        self.frame.as_ref().map_or(1, |frame| frame.len())
    }

    pub(crate) fn frame(&self) -> Option<&Frame> {
        self.frame.as_deref()
    }

    /// `restored`, a translation of a text of several lines, in the lines of
    /// its source. `Err` says what a line lacks, for whoever writes it.
    pub fn laid_out(&self, restored: &str) -> Result<String, String> {
        let Some(frame) = &self.frame else {
            return Ok(restored.to_owned());
        };
        frame.laid_out(restored).map_err(|unlike| {
            let mut message = unlike.to_string();
            for placeholder in &self.placeholders {
                message = message.replace(&placeholder.original, &placeholder.token);
            }
            message
        })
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

/// Every literal to protect as `(byte start, literal, kind)`, in order.
fn spans(text: &str) -> Vec<(usize, &str, Kind)> {
    spans_by(|pattern| pattern.matches(text))
}

/// [`spans`], with the specifiers that say how a number is written.
fn wide_spans(text: &str) -> Vec<(usize, &str, Kind)> {
    static WIDE_RE: LazyLock<Regex> = LazyLock::new(|| {
        let written = r"(?:[+#,]|[-0]?\d+)?(?:\.\d+)?";
        Regex::new(&format!(r"%(?:\d+\$)?(?:{written}[{JAVA_CONVERSIONS}]|%)"))
            .expect("wide format pattern compiles")
    });
    let mut spans = spans_by(|pattern| match pattern {
        Pattern::JavaFormat => WIDE_RE.find_iter(text),
        _ => pattern.matches(text),
    });
    // "+10%,decreases" is prose.
    spans.retain(|(start, literal, _)| {
        let next = text[start + literal.len()..].chars().next();
        !literal.starts_with("%,") || !next.is_some_and(char::is_lowercase)
    });
    spans
}

fn spans_by<'t>(
    find: impl Fn(Pattern) -> regex::Matches<'static, 't>,
) -> Vec<(usize, &'t str, Kind)> {
    let mut matches: Vec<(usize, &str, Kind)> = Vec::new();
    for pattern in Pattern::ALL {
        for found in find(pattern) {
            let (start, end) = (found.start(), found.end());
            if matches
                .iter()
                .any(|&(at, literal, _)| start < at + literal.len() && at < end)
            {
                continue;
            }
            matches.push((start, found.as_str(), classify(pattern, found.as_str())));
        }
    }
    matches.sort_by_key(|&(start, _, _)| start);
    matches
}

/// The percent sign of a format string.
const PERCENT: &str = "%%";

/// A stretch of a text, by what its reader sees of it. The stretches of a
/// text are all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece<'t> {
    Text(&'t str),
    /// Nothing: a colour, a style, a link.
    Code(&'t str),
    /// Something the game fills in.
    Value(&'t str),
    /// The end of a line.
    Break(&'t str),
}

pub fn pieces(text: &str) -> Vec<Piece<'_>> {
    if !text.contains(['§', '&', '%', '$', '{', '<', '\\']) {
        return vec![Piece::Text(text)];
    }
    let mut out = Vec::new();
    let mut copied = 0;
    for (start, literal, kind) in spans(text) {
        if literal == PERCENT {
            // One of the two is what shows.
            out.push(Piece::Text(&text[copied..=start]));
            out.push(Piece::Code(&literal[1..]));
        } else {
            if start > copied {
                out.push(Piece::Text(&text[copied..start]));
            }
            out.push(match kind {
                Kind::Color | Kind::Reset => Piece::Code(literal),
                Kind::Arg | Kind::Var => Piece::Value(literal),
                Kind::Br => Piece::Break(literal),
                Kind::Tag if literal.to_ascii_lowercase().starts_with("<br") => {
                    Piece::Break(literal)
                }
                Kind::Tag => Piece::Code(literal),
            });
        }
        copied = start + literal.len();
    }
    if copied < text.len() {
        out.push(Piece::Text(&text[copied..]));
    }
    out
}

/// `text` as its reader sees it: format codes are gone, and a space stands
/// where the game puts a value or breaks the line. Names are looked for in
/// this: in `an &cEmber Core&r` the raw text has a word `cEmber`.
pub fn plain(text: &str) -> Cow<'_, str> {
    let pieces = pieces(text);
    if let [Piece::Text(text)] = pieces[..] {
        return Cow::Borrowed(text);
    }
    let shown = pieces.iter().map(|piece| match piece {
        Piece::Text(text) => text,
        Piece::Code(_) => "",
        Piece::Value(_) | Piece::Break(_) => " ",
    });
    Cow::Owned(shown.collect())
}

/// `text` on one line, to be read beside others: like [`plain`], with a `…`
/// for what the game fills in.
pub fn outline(text: &str) -> String {
    let pieces = pieces(text);
    let shown = pieces.iter().map(|piece| match piece {
        Piece::Text(text) => text,
        Piece::Code(_) => "",
        Piece::Value(_) => "…",
        Piece::Break(_) => " ",
    });
    let shown: String = shown.collect();
    shown.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One or more colour codes in a row.
static CODES_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!("(?:[§&]{MC_COLOR})+")).expect("colour run pattern compiles")
});

/// Colour runs a text needs before it can be coloured letter by letter.
const MIN_LETTER_CODES: usize = 3;

/// The bare text of a title that has a colour code before every letter or
/// two, as gradients and rainbows do. Codes between the letters of a word
/// tell a model nothing, and a translation has other letters.
fn letterwise(text: &str) -> Option<String> {
    let codes: Vec<_> = CODES_RE.find_iter(text).collect();
    if codes.len() < MIN_LETTER_CODES {
        return None;
    }
    let letters = |piece: &str| piece.chars().filter(|c| !c.is_whitespace()).count();
    let mut bare = text[..codes[0].start()].to_owned();
    let mut coloured = 0;
    for (index, code) in codes.iter().enumerate() {
        let end = codes.get(index + 1).map_or(text.len(), |next| next.start());
        let piece = &text[code.end()..end];
        if letters(piece) > 2 {
            return None;
        }
        coloured += letters(piece);
        bare.push_str(piece);
    }
    (coloured >= MIN_LETTER_CODES && !has_placeholder(&bare)).then_some(bare)
}

fn is_letterwise(text: &str) -> bool {
    letterwise(text).is_some()
}

/// `source` and `target` without their colours when every letter of the
/// source has its own and the target has no other ones: a translation has
/// other letters, and so more or fewer codes.
pub fn without_letter_colours<'t>(
    source: &'t str,
    target: &'t str,
) -> (Cow<'t, str>, Cow<'t, str>) {
    let as_they_are = (Cow::Borrowed(source), Cow::Borrowed(target));
    if !is_letterwise(source) {
        return as_they_are;
    }
    let codes = |text: &'t str| CODES_RE.find_iter(text).map(|code| code.as_str());
    let known: Vec<&str> = codes(source).collect();
    let mut own = codes(target).peekable();
    if own.peek().is_none() || !own.all(|code| known.contains(&code)) {
        return as_they_are;
    }
    (
        CODES_RE.replace_all(source, ""),
        CODES_RE.replace_all(target, ""),
    )
}

/// `translated` in the colours of `source`, a letterwise text: in its one
/// colour, or with those of a gradient spread evenly over its letters.
fn spread(source: &str, translated: &str) -> String {
    let codes: Vec<_> = CODES_RE.find_iter(source).collect();
    let closing = codes
        .last()
        .filter(|last| source[last.end()..].trim().is_empty())
        .map(|last| last.as_str());
    let opening = &codes[..codes.len() - usize::from(closing.is_some())];
    let letters = translated.chars().filter(|c| !c.is_whitespace()).count();
    let one = opening
        .iter()
        .all(|code| code.as_str() == opening[0].as_str());
    let colours = if one { 1 } else { opening.len() };
    let mut out = String::with_capacity(source.len() + translated.len());
    let (mut last, mut letter) = (None, 0);
    for c in translated.chars() {
        if !c.is_whitespace() {
            let colour = letter * colours / letters;
            if last != Some(colour) {
                out.push_str(opening[colour].as_str());
                last = Some(colour);
            }
            letter += 1;
        }
        out.push(c);
    }
    out.push_str(closing.unwrap_or_default());
    out
}

/// How a row goes to a model: [`protect`]ed, but with the percent signs its
/// reader sees, with a number for each of several values, so that it can put
/// them where they belong, and without codes that colour it letter by letter.
pub fn shield(text: &str) -> ProtectedText {
    shielded(text, false)
}

/// [`shield`]. `by_line`: the game fills in each line for itself.
fn shielded(text: &str, by_line: bool) -> ProtectedText {
    if let Some(protected) = letterwise(text) {
        return ProtectedText {
            original: text.to_owned(),
            protected,
            placeholders: Vec::new(),
            shown: Shown::Letters,
            frame: None,
        };
    }
    signed(text, by_line)
}

/// `text`, the lines of `original` as one, with what is around them.
pub(crate) fn framed(original: String, text: &str, frame: Frame) -> ProtectedText {
    ProtectedText {
        original,
        frame: Some(Box::new(frame)),
        ..signed(text, true)
    }
}

/// [`shielded`] for a text that is not coloured letter by letter.
fn signed(text: &str, by_line: bool) -> ProtectedText {
    let each = Values::Each { by_line };
    let mut spans = wide_spans(text);
    let percents = spans.iter().filter(|span| span.1 == PERCENT).count();
    // A `%` on its own beside a `%%` could not be told from it on the way
    // back.
    let signs = text.matches('%').count();
    let in_spans: usize = spans.iter().map(|span| span.1.matches('%').count()).sum();
    if percents == 0 || signs != in_spans {
        return tokenized(text, &spans, Shown::Tokens, each);
    }
    spans.retain(|span| span.1 != PERCENT);
    let mut text = tokenized(text, &spans, Shown::Percents, each);
    text.protected = text.protected.replace(PERCENT, "%");
    text
}

/// Replace placeholders with tokens.
///
/// Tokens are numbered per kind only when one text mixes two or more
/// distinct literals of that kind; the number then identifies the literal,
/// in first-appearance order, and repeats of one literal share one token.
pub fn protect(text: &str) -> ProtectedText {
    tokenized(text, &spans(text), Shown::Tokens, Values::ByLiteral)
}

/// Which format specifiers have a token in common.
#[derive(Clone, Copy)]
enum Values {
    /// Those that are written the same.
    ByLiteral,
    /// Those that show the same value.
    Each { by_line: bool },
}

/// What the game puts at each of `spans`; `None` where that is no value.
fn values_of(text: &str, spans: &[(usize, &str, Kind)], by_line: bool) -> Vec<Option<Value>> {
    let (mut line, mut next, mut read) = (0, 0, 0);
    let value = |&(start, literal, kind): &(usize, &str, Kind)| {
        if by_line {
            let breaks = text[read..start].matches('\n').count();
            if breaks > 0 {
                (line, next) = (line + breaks, 0);
            }
            read = start;
        }
        let form = literal.strip_prefix('%')?;
        if kind != Kind::Arg || matches!(form, "%" | "n") {
            return None;
        }
        let numbered = form.split_once('$');
        let numbered = numbered.and_then(|(place, form)| Some((place.parse().ok()?, form)));
        let (place, form) = numbered.unwrap_or_else(|| {
            next += 1;
            (next, form)
        });
        Some(Value {
            line,
            place,
            form: form.to_owned(),
            is_numbered: numbered.is_some(),
        })
    };
    spans.iter().map(value).collect()
}

/// Whether the game puts the same values into both, each as often and written
/// the same, wherever they stand.
pub(crate) fn has_same_values(source: &str, candidate: &str) -> bool {
    let values = |text: &str| {
        let values = values_of(text, &wide_spans(text), false).into_iter();
        let mut values: Vec<_> = values.flatten().map(|it| (it.place, it.form)).collect();
        values.sort_unstable();
        values
    };
    values(source) == values(candidate)
}

/// A value that `target` has beyond those of `source`: the game has nothing to
/// put there and shows the `%s`.
pub fn added_value<'t>(source: &str, target: &'t str) -> Option<&'t str> {
    let given = values_of(source, &wide_spans(source), false);
    let given = given.iter().flatten().count();
    let spans = wide_spans(target);
    let values = values_of(target, &spans, false);
    let mut values = values
        .iter()
        .zip(&spans)
        .filter(|(value, _)| value.is_some());
    values.nth(given).map(|(_, (_, literal, _))| *literal)
}

/// Whether `candidate` has the codes of `source`, and each value as often and
/// written the same, in whatever order they stand. `by_line`: the game fills
/// in each line for itself.
pub fn has_same_codes(source: &str, candidate: &str, by_line: bool) -> bool {
    let codes = |text: &str| {
        let spans = wide_spans(text);
        let values = values_of(text, &spans, by_line).into_iter();
        let code = |(value, span): (Option<Value>, &(usize, &str, Kind))| match value {
            Some(value) => format!("{}:%{}${}", value.line, value.place, value.form),
            None => span.1.to_owned(),
        };
        let mut codes: Vec<String> = values.zip(&spans).map(code).collect();
        codes.sort_unstable();
        codes
    };
    codes(source) == codes(candidate)
}

fn tokenized(
    text: &str,
    matches: &[(usize, &str, Kind)],
    shown: Shown,
    values: Values,
) -> ProtectedText {
    let values = match values {
        Values::ByLiteral => vec![None; matches.len()],
        Values::Each { by_line } => values_of(text, matches, by_line),
    };
    // A value is told from others by its place, all else by how it is written.
    let known = |at: usize| match &values[at] {
        Some(value) => ("", value.line, value.place),
        None => (matches[at].1, 0, 0),
    };
    let mut literals_by_kind: Vec<(Kind, Vec<_>)> = Vec::new();
    for (at, &(_, _, kind)) in matches.iter().enumerate() {
        let known = known(at);
        match literals_by_kind.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, seen)) if seen.contains(&known) => {}
            Some((_, seen)) => seen.push(known),
            None => literals_by_kind.push((kind, vec![known])),
        }
    }

    let mut protected = String::with_capacity(text.len());
    let mut placeholders = Vec::with_capacity(matches.len());
    let mut copied = 0;
    let mut chars_before = 0;
    for (at, &(start, original, kind)) in matches.iter().enumerate() {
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
                .position(|l| *l == known(at))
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
            value: values[at].clone(),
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
        shown,
        frame: None,
    }
}

/// A percent sign of `target` that a text with values must not have: the
/// game reads `%p` as a value it does not know, can do nothing with one that
/// stands alone or makes a number of what is none, and shows the line raw.
/// What `source` has too is left to whoever wrote it.
pub fn unreadable_format<'t>(source: &'t str, target: &'t str) -> Option<&'t str> {
    static SIGN_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"%%|%(?:\d+\$)?[A-Za-z]|%").expect("percent sign pattern compiles")
    });
    let signs = |text: &'t str| {
        SIGN_RE
            .find_iter(text)
            .map(|sign| sign.as_str())
            .filter(|sign| *sign != PERCENT)
    };
    let kind = |sign: &str| sign.chars().next_back().unwrap_or('%');
    let given: Vec<char> = signs(source).map(kind).collect();
    if !given.iter().any(|c| JAVA_CONVERSIONS.contains(*c)) {
        return None;
    }
    let unknown = signs(target).find(|sign| kind(sign) != 's' && !given.contains(&kind(sign)));
    unknown.or_else(|| {
        // `%d day ago by %s` turned round without numbers.
        let sources = values_of(source, &wide_spans(source), false);
        let spans = wide_spans(target);
        let values = values_of(target, &spans, false);
        let mut misread = values.iter().zip(&spans).filter(|(value, _)| {
            value.as_ref().is_some_and(|value| {
                let mut given = sources.iter().flatten();
                let given = given.find(|given| given.place == value.place);
                kind(&value.form) != 's'
                    && given.is_some_and(|given| kind(&given.form) != kind(&value.form))
            })
        });
        misread.next().map(|(_, (_, literal, _))| *literal)
    })
}

pub fn has_placeholder(text: &str) -> bool {
    Pattern::ALL
        .iter()
        .any(|pattern| pattern.matches(text).next().is_some())
}

/// Count every pattern's matches on its own (no overlap removal), in
/// pattern order, leaving out patterns with no match.
pub fn count_placeholders(text: &str) -> Vec<(Pattern, usize)> {
    Pattern::ALL
        .into_iter()
        .map(|pattern| (pattern, pattern.matches(text).count()))
        .filter(|&(_, count)| count > 0)
        .collect()
}

/// The macro a guidebook closes a style with.
const PATCHOULI_RESET: &str = "/$";

/// Put back the `/$` a translation broke, when only one reading is left: a
/// lone `$` regains its slash, `/$(li)` the `$` it lost, and prose glued on
/// in brackets a space (`/$(note)`). A repair counts only if it leaves
/// exactly the source's macros; any other translation comes back unchanged.
pub fn repair<'a>(source: &str, target: &'a str) -> Cow<'a, str> {
    if !source.contains(PATCHOULI_RESET) || !target.contains('$') {
        return Cow::Borrowed(target);
    }
    fn macros(text: &str) -> Vec<&str> {
        Pattern::PatchouliMacro
            .matches(text)
            .map(|m| m.as_str())
            .collect()
    }
    let mut expected = macros(source);
    if !expected.contains(&PATCHOULI_RESET) {
        return Cow::Borrowed(target);
    }
    let command = |text: &str| {
        expected
            .iter()
            .find(|m| **m != PATCHOULI_RESET && text.starts_with(**m))
            .map(|m| m.len())
    };
    let spaced = !source.contains("/$(");
    let mut edits: Vec<(Range<usize>, &str)> = Vec::new();
    let mut lone = false;
    let mut at = 0;
    while let Some(found) = target[at..].find('$') {
        let dollar = at + found;
        let tail = &target[dollar..];
        if target[at..dollar].ends_with('/') {
            at = dollar + 1;
            if let Some(len) = command(tail) {
                edits.push((at..at, "$"));
                at = dollar + len;
            } else if spaced && tail.starts_with("$(") {
                edits.push((at..at, " "));
            }
        } else if let Some(len) = command(tail) {
            at = dollar + len;
        } else {
            lone = true;
            let (len, reset) = if tail.starts_with("$()") {
                (3, PATCHOULI_RESET)
            } else if tail.starts_with("$(") {
                (1, "/$ ")
            } else {
                (1, PATCHOULI_RESET)
            };
            edits.push((dollar..dollar + len, reset));
            at = dollar + len;
        }
    }
    // A price in the source: a lone `$` in the translation may be that one.
    let dollars = |text: &str| text.matches('$').count();
    if edits.is_empty()
        || (lone && dollars(source) > expected.iter().copied().map(dollars).sum::<usize>())
    {
        return Cow::Borrowed(target);
    }
    let mut repaired = String::with_capacity(target.len() + edits.len());
    let mut copied = 0;
    for (span, text) in edits {
        repaired.push_str(&target[copied..span.start]);
        repaired.push_str(text);
        copied = span.end;
    }
    repaired.push_str(&target[copied..]);
    let mut actual = macros(&repaired);
    expected.sort_unstable();
    actual.sort_unstable();
    if actual == expected {
        Cow::Owned(repaired)
    } else {
        Cow::Borrowed(target)
    }
}

/// [`repair`] on an owned text, which it copies only to change it.
pub fn repaired(source: &str, target: String) -> String {
    match repair(source, &target) {
        Cow::Owned(fixed) => fixed,
        Cow::Borrowed(_) => target,
    }
}

#[cfg(test)]
mod tests;
