use std::borrow::Cow;
use std::collections::HashMap;

use indexmap::IndexMap;
use moru_core::glossary::{TermOrigin, TermRule, store::RunGlossary, vanilla};
use moru_core::lines;
use moru_core::placeholder::{self, Kind, ProtectedText};
use moru_core::validator::{self, Severity, Validator};

use super::storage::{BaseFiles, State};
use super::{ReviewIssue, RowId};
use crate::texts::Row;

/// What the checks say of each of `changes`, a row of `files` and its new
/// text. A line of a text is judged with its others, as they are or as they
/// become too.
pub(super) fn changes(
    glossary: &RunGlossary,
    files: &BaseFiles,
    state: &State<'_>,
    changes: &[(&RowId, &str)],
) -> Vec<Vec<ReviewIssue>> {
    let given: HashMap<(&str, &str), &str> = changes
        .iter()
        .map(|(id, after)| ((id.file.as_str(), id.key.as_str()), *after))
        .collect();
    let judge = |(id, after): &(&RowId, &str)| {
        let (file, rows) = (id.file.as_str(), &files[&id.file]);
        let base = &rows[&id.key];
        let alone = || candidate(glossary, base.row(file, &id.key), after);
        let Some(text) = &base.text else {
            return alone();
        };
        let line = |key: &String| match given.get(&(file, key.as_str())) {
            Some(after) => Some(Cow::Borrowed(*after)),
            None => state.current(file, key, &rows[key]).delivered(),
        };
        let after: Option<Vec<Cow<'_, str>>> = text.lines.iter().map(line).collect();
        // While another one has no translation, it has to do by itself.
        let Some(after) = after else {
            return alone();
        };
        let source = lines::joined(text.lines.iter().map(|key| rows[key].source.as_str()));
        let row = Row {
            file,
            rule: base.rule,
            key: &text.lines[0],
            source: &source,
            lines: &text.lines,
        };
        let after = lines::joined(after.iter().map(|line| &**line));
        candidate(glossary, row, &after)
    };
    changes.iter().map(judge).collect()
}

fn candidate(glossary: &RunGlossary, row: Row<'_>, after: &str) -> Vec<ReviewIssue> {
    let pair = &glossary.pair;
    // Selecting independently for each key is important: e.g. the entity
    // Wither and the effect Wither must not require each other's target.
    let mut terms = glossary.terms_for(pair, [(row.key, row.source)]);
    // As in the lane, the game's names hold only on the game's own keys: mod
    // text may say `Stone` its own way without a warning on the row.
    if !vanilla::game(&pair.source).is_some_and(|game| game.defines(row.key)) {
        terms.retain(|term| term.origin != TermOrigin::Vanilla);
    }
    if !row.lines.is_empty() {
        // A name may go on in the next line.
        let after = lines::flowing(&pair.target, after);
        terms.retain(|term| !after.contains(&term.target));
    }
    check(&for_terms(terms), row, after)
}

/// Whether a saved message says placeholders or colour codes were counted
/// and differ.
pub(super) fn is_miscount(message: &str) -> bool {
    message.contains(" count mismatch")
        || (message.starts_with("Extra ") && message.ends_with(" placeholders in translation"))
}

/// Whether a row failed because an earlier check counted its placeholders
/// wrong ("0.2%p" as a specifier) and today's checks find nothing.
pub(super) fn only_miscounted(row: Row<'_>, text: &str, errors: &[String]) -> bool {
    errors.iter().any(|message| is_miscount(message))
        && check(&Validator::default(), row, text)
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

pub(crate) fn check(validator: &Validator, row: Row<'_>, after: &str) -> Vec<ReviewIssue> {
    let refusals = || row.refusals(after).into_iter().map(refused);
    let Ok((source, said)) = row.beside(after) else {
        return refusals().collect();
    };
    let (source, said) = (source.into_owned(), said.into_owned());
    let same = preserves_literals(&placeholder::protect(&source), &placeholder::protect(&said));
    let report = validator.validate(
        &IndexMap::from([(row.key.to_owned(), source)]),
        &IndexMap::from([(row.key.to_owned(), said)]),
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
    if report.errors_count == 0 && !same {
        issues.push(ReviewIssue {
            code: "placeholder_literal".to_owned(),
            message: "Keep the source placeholder values and unnumbered argument order".to_owned(),
            blocking: true,
        });
    }
    issues.extend(refusals());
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
    use crate::texts::Row;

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
            let row = Row {
                file,
                rule: RowRule::of(file),
                key,
                source,
                lines: &[],
            };
            candidate(&glossary, row, after)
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
