use indexmap::IndexMap;
use moru_core::glossary::{TermRule, store::RunGlossary};
use moru_core::placeholder::{self, Kind, ProtectedText};
use moru_core::validator::{self, IssueType, Severity, Validator};

use super::ReviewIssue;

pub(super) fn candidate(
    glossary: &RunGlossary,
    key: &str,
    source: &str,
    after: &str,
) -> Vec<ReviewIssue> {
    // Selecting independently for each key is important: e.g. the entity
    // Wither and the effect Wither must not require each other's target.
    let terms = glossary.terms_for(&glossary.pair, [(key, source)]);
    candidate_with_terms(terms, key, source, after)
}

pub(super) fn candidate_with_terms(
    terms: Vec<TermRule>,
    key: &str,
    source: &str,
    after: &str,
) -> Vec<ReviewIssue> {
    check(&for_terms(terms), key, source, after)
}

pub(super) fn for_terms(terms: Vec<TermRule>) -> Validator {
    let glossary = (!terms.is_empty()).then(|| validator::Glossary {
        term_rules: terms
            .into_iter()
            .map(|term| {
                let mut aliases: Vec<_> = std::iter::once(term.source)
                    .chain(term.aliases)
                    .map(|alias| alias.to_lowercase())
                    .collect();
                aliases.sort_unstable();
                aliases.dedup();
                validator::TermRule {
                    target: term.target,
                    aliases,
                }
            })
            .collect(),
        proper_noun_rules: Vec::new(),
    });
    Validator::new(glossary)
}

pub(super) fn check(
    validator: &Validator,
    key: &str,
    source: &str,
    after: &str,
) -> Vec<ReviewIssue> {
    let report = validator.validate(
        &IndexMap::from([(key.to_owned(), source.to_owned())]),
        &IndexMap::from([(key.to_owned(), after.to_owned())]),
    );
    let mut issues: Vec<_> = report
        .issues
        .into_iter()
        .map(|issue| ReviewIssue {
            code: issue.issue_type.as_str().to_owned(),
            message: issue.message,
            // Terminology is advisory for unattended runs, but a saved
            // review may not discard the job's explicit per-key terms.
            blocking: issue.severity == Severity::Error
                || matches!(
                    issue.issue_type,
                    IssueType::GlossaryTermMismatch | IssueType::GlossaryNounMismatch
                ),
        })
        .collect();
    if report.errors_count == 0
        && !preserves_literals(&placeholder::protect(source), &placeholder::protect(after))
    {
        issues.push(ReviewIssue {
            code: "placeholder_literal".to_owned(),
            message: "Keep the source placeholder values and unnumbered argument order".to_owned(),
            blocking: true,
        });
    }
    issues
}

fn positional_args(text: &ProtectedText) -> impl Iterator<Item = &str> {
    text.placeholders.iter().rev().filter_map(|placeholder| {
        let literal = placeholder.original.as_str();
        (placeholder.kind == Kind::Arg && literal.len() == 2 && literal != "%%" && literal != "%n")
            .then_some(literal)
    })
}

fn literals(text: &ProtectedText) -> Vec<&str> {
    let mut values: Vec<_> = text
        .placeholders
        .iter()
        .map(|p| p.original.as_str())
        .collect();
    values.sort_unstable();
    values
}

/// The lane sends labels that bind to exact literals, not just a regex
/// category. A manual edit has no labels, so compare the literals directly.
fn preserves_literals(source: &ProtectedText, candidate: &ProtectedText) -> bool {
    if source.placeholders.len() != candidate.placeholders.len() {
        return false;
    }
    let mut expected = literals(source);
    let actual = literals(candidate);
    if expected == actual {
        return positional_args(source).eq(positional_args(candidate));
    }

    // The v1 restorer permits repeated unnumbered copies of one argument
    // type to become explicit %1$s, %2$s, … so languages can reorder them.
    let Some(collapsed) = source.collapsed_positional_arg() else {
        return false;
    };
    let conversion = &collapsed.literal[1..];
    let numbered: Vec<_> = (1..=collapsed.occurrences)
        .map(|index| format!("%{index}${conversion}"))
        .collect();
    expected.retain(|literal| *literal != collapsed.literal);
    expected.extend(numbered.iter().map(String::as_str));
    expected.sort_unstable();
    expected == actual
}
