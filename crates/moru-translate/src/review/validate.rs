use indexmap::IndexMap;
use moru_core::glossary::{LangPair, TermOrigin, TermRule, store::RunGlossary, vanilla};
use moru_core::output::RowRule;
use moru_core::placeholder::{self, Kind, ProtectedText};
use moru_core::validator::{self, Severity, Validator};

use super::ReviewIssue;
use super::storage::BaseRow;

pub(super) fn candidate(
    glossary: &RunGlossary,
    file: &str,
    key: &str,
    base: &BaseRow,
    after: &str,
) -> Vec<ReviewIssue> {
    // Selecting independently for each key is important: e.g. the entity
    // Wither and the effect Wither must not require each other's target.
    let terms = glossary.terms_for(&glossary.pair, [(key, &base.source)]);
    candidate_with_terms(terms, &glossary.pair, file, key, base, after)
}

/// As in the lane, the game's names hold only on the game's own keys: mod
/// text may say `Stone` its own way without a warning on the row.
pub(super) fn candidate_with_terms(
    mut terms: Vec<TermRule>,
    pair: &LangPair,
    file: &str,
    key: &str,
    base: &BaseRow,
    after: &str,
) -> Vec<ReviewIssue> {
    if !vanilla::game(&pair.source).is_some_and(|game| game.defines(key)) {
        terms.retain(|term| term.origin != TermOrigin::Vanilla);
    }
    check(&for_terms(terms), base.rule, file, key, &base.source, after)
}

/// Whether a saved message says placeholders or colour codes were counted
/// and differ.
pub(super) fn is_miscount(message: &str) -> bool {
    message.contains(" count mismatch")
        || (message.starts_with("Extra ") && message.ends_with(" placeholders in translation"))
}

/// Whether a row failed because an earlier check counted its placeholders
/// wrong ("0.2%p" as a specifier) and today's checks find nothing.
pub(super) fn only_miscounted(
    rule: RowRule,
    file: &str,
    key: &str,
    source: &str,
    text: &str,
    errors: &[String],
) -> bool {
    errors.iter().any(|message| is_miscount(message))
        && check(&Validator::default(), rule, file, key, source, text)
            .iter()
            .all(|issue| !issue.blocking)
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

pub(crate) fn check(
    validator: &Validator,
    rule: RowRule,
    file: &str,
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
            // A missed glossary term stays a warning on the row, as in the
            // lane: bundled terms flag good lines too, and refusing them
            // would keep a failed row from ever being filled.
            blocking: issue.severity == Severity::Error,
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
    let refusals = rule.refusals(file, key, source, after);
    issues.extend(refusals.into_iter().map(refused));
    issues
}

pub(super) const FILE_FORMAT: &str = "file_format";

/// A text the row's file can't hold.
pub(crate) fn refused(message: String) -> ReviewIssue {
    ReviewIssue {
        code: FILE_FORMAT.to_owned(),
        message,
        blocking: true,
    }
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
pub(crate) fn preserves_literals(source: &ProtectedText, candidate: &ProtectedText) -> bool {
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

#[cfg(test)]
mod tests {
    use moru_core::glossary::{LangPair, TermOrigin, TermRule, store::RunGlossary};
    use moru_core::output::RowRule;

    use super::candidate;
    use crate::lane::EntryStatus;
    use crate::review::storage::BaseRow;

    #[test]
    fn only_the_games_own_keys_are_held_to_its_names() {
        let glossary = RunGlossary::new(
            LangPair::new("en_us", "ko_kr"),
            vec![
                TermRule::new("Diamond", "다이아몬드", TermOrigin::Vanilla),
                TermRule::new("Drill", "드릴", TermOrigin::Manual),
            ],
        );
        let file = "mods/drills.jar!/assets/drills/lang/en_us.json";
        let codes = |key, source: &str, after| -> Vec<String> {
            let base = BaseRow {
                source: source.to_owned(),
                translated: None,
                status: EntryStatus::Pending,
                errors: Vec::new(),
                rule: RowRule::of(file),
            };
            candidate(&glossary, file, key, &base, after)
                .into_iter()
                .map(|issue| issue.code)
                .collect()
        };
        assert!(codes("item.drills.diamond_drill", "Diamond Drill", "다이아 드릴").is_empty());
        assert_eq!(
            codes("item.drills.diamond_drill", "Diamond Drill", "다이아 송곳"),
            ["glossary_term_mismatch"]
        );
        assert_eq!(
            codes("item.minecraft.diamond", "Diamond", "다이아"),
            ["glossary_term_mismatch"]
        );
    }
}
