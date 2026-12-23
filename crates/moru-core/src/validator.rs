//! Translation checks: the validator run after restore, and
//! [`check_protected`] / [`strip_invented_formatting`] on protected text
//! before restore.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::placeholder::{self, JAVA_CONVERSIONS, MC_COLOR};

const MAX_LENGTH_RATIO: f64 = 3.0;
const MIN_LENGTH_RATIO: f64 = 0.2;

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).expect("validator pattern compiles")
}

static UNRESTORED_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| compile(r"\{\{[A-Z]+\d*\}\}"));
static JAVA_FORMAT_RE: LazyLock<Regex> =
    LazyLock::new(|| compile(&format!(r"%(?:\d+\$)?[{JAVA_CONVERSIONS}]")));
static NUMBERED_FORMAT_RE: LazyLock<Regex> =
    LazyLock::new(|| compile(&format!(r"%(\d+)\$[{JAVA_CONVERSIONS}]")));
static SECTION_COLOR_RE: LazyLock<Regex> = LazyLock::new(|| compile(&format!("§{MC_COLOR}")));
static AMPERSAND_COLOR_RE: LazyLock<Regex> = LazyLock::new(|| compile(&format!("&{MC_COLOR}")));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueType {
    PlaceholderCount,
    PlaceholderOrder,
    ColorCode,
    KeyMismatch,
    EmptyTranslation,
    Untranslated,
    LengthRatio,
    GlossaryTermMismatch,
    GlossaryNounMismatch,
}

impl IssueType {
    pub fn as_str(self) -> &'static str {
        match self {
            IssueType::PlaceholderCount => "placeholder_count",
            IssueType::PlaceholderOrder => "placeholder_order",
            IssueType::ColorCode => "color_code",
            IssueType::KeyMismatch => "key_mismatch",
            IssueType::EmptyTranslation => "empty_translation",
            IssueType::Untranslated => "untranslated",
            IssueType::LengthRatio => "length_ratio",
            IssueType::GlossaryTermMismatch => "glossary_term_mismatch",
            IssueType::GlossaryNounMismatch => "glossary_noun_mismatch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub issue_type: IssueType,
    pub severity: Severity,
    pub key: String,
    pub message: String,
    pub source_value: Option<String>,
    pub translated_value: Option<String>,
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationResult {
    pub is_valid: bool,
    pub issues: Vec<Issue>,
    pub errors_count: usize,
    pub warnings_count: usize,
}

impl ValidationResult {
    fn from_issues(issues: Vec<Issue>) -> Self {
        let errors_count = issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count();
        let warnings_count = issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .count();
        ValidationResult {
            is_valid: errors_count == 0,
            issues,
            errors_count,
            warnings_count,
        }
    }
}

/// The glossary fields the validator reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Glossary {
    pub term_rules: Vec<TermRule>,
    pub proper_noun_rules: Vec<ProperNounRule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermRule {
    pub target: String,
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProperNounRule {
    pub source_like: String,
    pub preferred: String,
    pub aliases: Vec<String>,
}

fn is_word_byte(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'
}

/// `(?<![a-z0-9_])<alias>(?![a-z0-9_])` searched in `haystack`: the alias
/// must not sit inside a longer ASCII word. Hangul next to it is fine.
fn alias_found(haystack: &str, alias: &str) -> bool {
    let alias = alias.to_lowercase();
    (0..=haystack.len())
        .filter(|&at| haystack.is_char_boundary(at))
        .any(|at| {
            haystack[at..].starts_with(&alias)
                && !haystack[..at].chars().next_back().is_some_and(is_word_byte)
                && !haystack[at + alias.len()..]
                    .chars()
                    .next()
                    .is_some_and(is_word_byte)
        })
}

fn issue(
    issue_type: IssueType,
    severity: Severity,
    key: &str,
    message: String,
    source: Option<&str>,
    translated: Option<&str>,
    suggestion: Option<String>,
) -> Issue {
    Issue {
        issue_type,
        severity,
        key: key.to_owned(),
        message,
        source_value: source.map(str::to_owned),
        translated_value: translated.map(str::to_owned),
        suggestion,
    }
}

/// `TranslationValidator`.
#[derive(Debug, Clone, Default)]
pub struct Validator {
    pub glossary: Option<Glossary>,
}

impl Validator {
    pub fn new(glossary: Option<Glossary>) -> Self {
        Validator { glossary }
    }

    /// `validate(source_data, translated_data)`.
    pub fn validate(
        &self,
        source: &IndexMap<String, String>,
        translated: &IndexMap<String, String>,
    ) -> ValidationResult {
        let mut issues = Vec::new();
        for (key, value) in source {
            if !translated.contains_key(key) {
                issues.push(issue(
                    IssueType::KeyMismatch,
                    Severity::Error,
                    key,
                    format!("Translation missing for key: {key}"),
                    Some(value),
                    None,
                    None,
                ));
            }
        }
        for (key, out) in translated {
            let Some(src) = source.get(key) else {
                issues.push(issue(
                    IssueType::KeyMismatch,
                    Severity::Warning,
                    key,
                    format!("Extra key in translation: {key}"),
                    None,
                    Some(out),
                    None,
                ));
                continue;
            };
            if out.trim().is_empty() {
                issues.push(issue(
                    IssueType::EmptyTranslation,
                    Severity::Error,
                    key,
                    "Translation is empty".to_owned(),
                    Some(src),
                    Some(out),
                    None,
                ));
                continue;
            }
            if out == src && looks_like_text(src) {
                issues.push(issue(
                    IssueType::Untranslated,
                    Severity::Warning,
                    key,
                    "Translation appears unchanged from source".to_owned(),
                    Some(src),
                    Some(out),
                    None,
                ));
            }
            check_placeholder_tokens(&mut issues, key, out);
            {
                let (src, out) = placeholder::without_letter_colours(src, out);
                check_placeholders(&mut issues, key, &src, &out);
                check_color_codes(&mut issues, key, &src, &out);
            }
            check_length_ratio(&mut issues, key, src, out);
            if let Some(glossary) = &self.glossary {
                check_glossary(&mut issues, glossary, key, src, out);
            }
        }
        ValidationResult::from_issues(issues)
    }
}

fn check_placeholder_tokens(issues: &mut Vec<Issue>, key: &str, out: &str) {
    let tokens: Vec<&str> = UNRESTORED_TOKEN_RE
        .find_iter(out)
        .map(|m| m.as_str())
        .collect();
    if !tokens.is_empty() {
        issues.push(issue(
            IssueType::PlaceholderCount,
            Severity::Error,
            key,
            format!("Unrestored placeholder tokens found: {}", tokens.join(", ")),
            None,
            Some(out),
            Some(
                "LLM abbreviated or modified placeholder tokens. Retranslation required."
                    .to_owned(),
            ),
        ));
    }
}

fn check_placeholders(issues: &mut Vec<Issue>, key: &str, src: &str, out: &str) {
    let source_counts = placeholder::count_placeholders(src);
    let translated_counts = placeholder::count_placeholders(out);
    let translated_count = |pattern| {
        translated_counts
            .iter()
            .find(|(p, _)| *p == pattern)
            .map_or(0, |&(_, count)| count)
    };
    for &(pattern, source_count) in &source_counts {
        let count = translated_count(pattern);
        if count != source_count {
            let name = pattern.name();
            issues.push(issue(
                IssueType::PlaceholderCount,
                Severity::Error,
                key,
                format!("Placeholder count mismatch for {name}: source={source_count}, translated={count}"),
                Some(src),
                Some(out),
                Some(format!("Ensure all {name} placeholders are preserved")),
            ));
        }
    }
    for &(pattern, _) in &translated_counts {
        if !source_counts.iter().any(|(p, _)| *p == pattern) {
            issues.push(issue(
                IssueType::PlaceholderCount,
                Severity::Error,
                key,
                format!("Extra {} placeholders in translation", pattern.name()),
                Some(src),
                Some(out),
                None,
            ));
        }
    }
    if let Some(sign) = placeholder::unreadable_format(src, out) {
        issues.push(issue(
            IssueType::PlaceholderCount,
            Severity::Error,
            key,
            format!("The game cannot read '{sign}'"),
            Some(src),
            Some(out),
            Some("Write the percent sign in words".to_owned()),
        ));
    }
    if JAVA_FORMAT_RE.is_match(src) && JAVA_FORMAT_RE.is_match(out) {
        // The values a text shows by their numbers; an unnumbered one is the
        // next. Numbers exist so that a translation can show them in another
        // order, but each as often.
        let values = |text| -> Vec<u32> {
            let mut next = 0;
            let mut values: Vec<u32> = JAVA_FORMAT_RE
                .find_iter(text)
                .map(|found| match NUMBERED_FORMAT_RE.captures(found.as_str()) {
                    Some(number) => number[1].parse().unwrap_or(0),
                    None => {
                        next += 1;
                        next
                    }
                })
                .collect();
            values.sort_unstable();
            values
        };
        let (had, has) = (values(src), values(out));
        if had.len() == has.len() && had != has {
            issues.push(issue(
                IssueType::PlaceholderOrder,
                Severity::Warning,
                key,
                "Numbered placeholder order changed".to_owned(),
                Some(src),
                Some(out),
                None,
            ));
        }
    }
}

fn check_color_codes(issues: &mut Vec<Issue>, key: &str, src: &str, out: &str) {
    for (pattern, label) in [
        (&*SECTION_COLOR_RE, "Color code"),
        (&*AMPERSAND_COLOR_RE, "Ampersand color code"),
    ] {
        let source_count = pattern.find_iter(src).count();
        let count = pattern.find_iter(out).count();
        if source_count != count {
            issues.push(issue(
                IssueType::ColorCode,
                Severity::Error,
                key,
                format!("{label} count mismatch: source={source_count}, translated={count}"),
                Some(src),
                Some(out),
                None,
            ));
        }
    }
}

fn check_length_ratio(issues: &mut Vec<Issue>, key: &str, src: &str, out: &str) {
    if src.is_empty() {
        return;
    }
    let ratio = out.chars().count() as f64 / src.chars().count() as f64;
    let message = if ratio > MAX_LENGTH_RATIO {
        format!("Translation is much longer than source (ratio: {ratio:.1}x)")
    } else if ratio < MIN_LENGTH_RATIO {
        format!("Translation is much shorter than source (ratio: {ratio:.1}x)")
    } else {
        return;
    };
    issues.push(issue(
        IssueType::LengthRatio,
        Severity::Warning,
        key,
        message,
        Some(src),
        Some(out),
        None,
    ));
}

fn check_glossary(issues: &mut Vec<Issue>, glossary: &Glossary, key: &str, src: &str, out: &str) {
    let source_lower = src.to_lowercase();
    for term in &glossary.term_rules {
        if let Some(alias) = term
            .aliases
            .iter()
            .find(|alias| alias_found(&source_lower, alias))
            && !out.contains(&term.target)
        {
            issues.push(issue(
                IssueType::GlossaryTermMismatch,
                Severity::Warning,
                key,
                format!(
                    "Glossary term mismatch: source has '{alias}' but translation doesn't contain '{}'",
                    term.target
                ),
                Some(src),
                Some(out),
                Some(format!("Use glossary term: '{}'", term.target)),
            ));
        }
    }
    for noun in &glossary.proper_noun_rules {
        let candidates = std::iter::once(&noun.source_like).chain(&noun.aliases);
        if let Some(name) = candidates
            .into_iter()
            .find(|name| alias_found(&source_lower, name))
            && !out.contains(&noun.preferred)
        {
            issues.push(issue(
                IssueType::GlossaryNounMismatch,
                Severity::Warning,
                key,
                format!(
                    "Glossary proper noun mismatch: source has '{name}' but translation doesn't contain '{}'",
                    noun.preferred
                ),
                Some(src),
                Some(out),
                Some(format!("Use glossary proper noun: '{}'", noun.preferred)),
            ));
        }
    }
}

/// At least three letters.
pub fn looks_like_text(text: &str) -> bool {
    text.chars().filter(|&c| c.is_alphabetic()).count() >= 3
}

/// Counts of each protected token, in first-seen order.
fn token_counts(text: &str) -> IndexMap<String, usize> {
    let mut counts = IndexMap::new();
    for token in placeholder::tokens(text) {
        *counts.entry(token.to_owned()).or_insert(0) += 1;
    }
    counts
}

/// `Counter(a) - Counter(b)`: positive differences, in `a`'s order.
fn surplus(a: &IndexMap<String, usize>, b: &IndexMap<String, usize>) -> IndexMap<String, usize> {
    a.iter()
        .filter_map(|(token, &count)| {
            let left = count.saturating_sub(b.get(token).copied().unwrap_or(0));
            (left > 0).then(|| (token.clone(), left))
        })
        .collect()
}

/// `check_protected`: every source token kept exactly, none invented.
/// An empty list passes.
pub fn check_protected(source: &str, translated: Option<&str>) -> Vec<String> {
    let Some(translated) = translated else {
        return vec!["missing translation for this key".to_owned()];
    };
    if translated.trim().is_empty() {
        return vec!["translation is empty".to_owned()];
    }
    let src = token_counts(source);
    let out = token_counts(translated);
    let mut missing: Vec<(String, usize)> = surplus(&src, &out).into_iter().collect();
    let mut extra: Vec<(String, usize)> = surplus(&out, &src).into_iter().collect();
    missing.sort();
    extra.sort();
    missing
        .into_iter()
        .map(|(token, count)| {
            format!(
                "placeholder {token} dropped ({count}x); it must appear exactly as in the source"
            )
        })
        .chain(extra.into_iter().map(|(token, count)| {
            format!("placeholder {token} added or duplicated ({count}x); do not invent tokens")
        }))
        .collect()
}

fn replace_n(text: &str, old: &str, new: &str, count: usize) -> String {
    text.replacen(old, new, count)
}

/// `strip_invented_formatting`: drop COLOR/RESET tokens the model added
/// beyond the source counts; any other surplus is left for
/// `check_protected` to fail.
pub fn strip_invented_formatting(source: &str, translated: &str) -> String {
    let src = token_counts(source);
    let mut result = translated.to_owned();
    for (token, count) in surplus(&token_counts(translated), &src) {
        let kind = token[2..].trim_end_matches(|c: char| c == '}' || c.is_ascii_digit());
        if !matches!(kind, "RESET" | "COLOR") {
            continue;
        }
        if src.get(&token).copied().unwrap_or(0) > 0 {
            // A duplicated known token keeps its first occurrence.
            if let Some(at) = result.find(&token) {
                let tail = replace_n(&result[at + token.len()..], &token, "", count);
                result = format!("{}{token}{tail}", &result[..at]);
            }
        } else {
            result = replace_n(&result, &token, "", count);
        }
    }
    result
}

#[cfg(test)]
mod tests;
