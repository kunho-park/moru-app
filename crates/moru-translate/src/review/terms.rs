use moru_core::glossary::TermRule;
use serde::{Deserialize, Serialize};

use super::{
    Review, ReviewError, ReviewPreview, RowId, storage, validate, validated_change, visit_scope,
};

/// The displayed reading and its exact key scope are the selection, not a free-form rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReviewTerm {
    pub source: String,
    pub target: String,
    pub key_scope: Vec<String>,
}

impl ReviewTerm {
    pub(super) fn matches(&self, term: &TermRule) -> bool {
        self.source == term.source && self.target == term.target && self.key_scope == term.key_scope
    }
}

impl Review<'_> {
    /// Readings the job's batches were prompted with, never the game's
    /// interface strings its glossary keeps only for the record.
    pub fn terms(&self, query: &str) -> Result<Vec<ReviewTerm>, ReviewError> {
        let _lock = storage::lock_job(self.job)?;
        let glossary = self.glossary(&storage::load_record(self.job)?)?;
        let query = query.trim().to_lowercase();
        let mut seen = std::collections::HashSet::new();
        Ok(glossary
            .index()
            .rules()
            .iter()
            .filter(|&r| {
                (query.is_empty()
                    || r.source.to_lowercase().contains(&query)
                    || r.target.to_lowercase().contains(&query))
                    && seen.insert((&r.source, &r.target, &r.key_scope))
            })
            .take(100)
            .map(|r| ReviewTerm {
                source: r.source.clone(),
                target: r.target.clone(),
                key_scope: r.key_scope.clone(),
            })
            .collect())
    }

    /// Repair an observed target spelling to the job's canonical reading. A
    /// matching target alone is not enough: the same rule must win for this
    /// source and key (including aliases, boundaries and scoped homographs).
    pub fn propose_term_replace(
        &self,
        term: &ReviewTerm,
        find: &str,
        rows: Option<&[RowId]>,
    ) -> Result<ReviewPreview, ReviewError> {
        if find.trim().is_empty() {
            return Err(ReviewError::InvalidSelection("find text must not be empty"));
        }
        let snapshot = self.snapshot()?;
        let glossary = self.glossary(&snapshot.record)?;
        if !glossary.index().rules().iter().any(|r| term.matches(r)) {
            return Err(ReviewError::InvalidSelection(
                "select a reading from this job's glossary",
            ));
        }
        let state = snapshot.journal.replay()?;
        state.check_bases(&snapshot.files)?;
        let mut preview = ReviewPreview::new(&snapshot.record);
        preview.term = Some(term.clone());
        visit_scope(&snapshot.files, rows, |file, key, base| {
            let current = state.current(file, key, base);
            let Some(before) = current.translated.filter(|text| text.contains(find)) else {
                return;
            };
            if find == term.target {
                return;
            }
            let terms = glossary.terms_for(&glossary.pair, [(key, &base.source)]);
            if !terms.iter().any(|r| term.matches(r)) {
                return;
            }
            let Some(after) = repair(before, find, &term.target) else {
                return;
            };
            let issues = validate::candidate_with_terms(
                terms,
                &glossary.pair,
                file,
                key,
                &base.source,
                &after,
            );
            preview.changes.push(validated_change(
                base.id(file, key),
                base,
                &current,
                after,
                issues,
            ));
        })?;
        Ok(preview.judged(&snapshot.files, &state))
    }
}

/// Never turn an already-canonical “The Void” into “The The Void” when
/// correcting other occurrences of “Void” on the same line.
fn repair(before: &str, find: &str, target: &str) -> Option<String> {
    if !target.contains(find) {
        return Some(before.replace(find, target));
    }
    let mut fixed = String::new();
    let mut consumed = 0;
    let mut canonical = before.match_indices(target).peekable();
    for (at, _) in before.match_indices(find) {
        while canonical
            .next_if(|(start, _)| start + target.len() <= at)
            .is_some()
        {}
        if canonical
            .peek()
            .is_some_and(|(start, _)| *start <= at && at + find.len() <= start + target.len())
        {
            continue;
        }
        fixed.push_str(&before[consumed..at]);
        fixed.push_str(target);
        consumed = at + find.len();
    }
    if consumed == 0 {
        return None;
    }
    fixed.push_str(&before[consumed..]);
    Some(fixed)
}

#[test]
fn preserves_correct_occurrences_on_partially_repaired_rows() {
    assert_eq!(
        repair("The Void, Void", "Void", "The Void").as_deref(),
        Some("The Void, The Void")
    );
    assert_eq!(repair("The Void", "Void", "The Void"), None);
}
