//! What a map's rows get wrong only together, judged when a change is
//! offered and again when it is saved: see [`world::conflicts`].

use std::collections::HashMap;

use moru_core::world;

use super::storage::{BaseFiles, State};
use super::{ReviewIssue, ReviewPreview, RowId};
use crate::lane::EntryStatus;

/// The rows among `changes`, each with its new text, that the map can't take
/// beside the others.
pub(super) fn conflicts<'a>(
    files: &'a BaseFiles,
    state: &'a State<'_>,
    changes: impl Iterator<Item = (&'a RowId, &'a str)>,
) -> HashMap<&'a RowId, ReviewIssue> {
    let mut maps: HashMap<&str, HashMap<&str, (&RowId, &str)>> = HashMap::new();
    for (id, text) in changes.filter(|(id, _)| world::is_rows(&id.file)) {
        maps.entry(&id.file)
            .or_default()
            .insert(&id.key, (id, text));
    }
    let mut found = HashMap::new();
    for (file, changed) in maps {
        let Some(rows) = files.get(file) else {
            continue;
        };
        let text = |key: &str| {
            if let Some((_, text)) = changed.get(key) {
                return Some(*text);
            }
            // A failed row keeps its source in the copy.
            let row = state.current(file, key, rows.get(key)?);
            row.translated
                .filter(|_| !matches!(row.status, EntryStatus::Failed | EntryStatus::Pending))
        };
        let sources = rows
            .iter()
            .map(|(key, row)| (key.as_str(), row.source.as_str()));
        for (key, refusal) in world::conflicts(file, sources, text) {
            if let Some((id, _)) = changed.get(key) {
                let issue = ReviewIssue {
                    code: "file_format".to_owned(),
                    message: refusal.to_string(),
                    blocking: true,
                };
                found.insert(*id, issue);
            }
        }
    }
    found
}

impl ReviewPreview {
    /// The preview with every change a map can't take blocked.
    pub(super) fn judged(mut self, files: &BaseFiles, state: &State<'_>) -> Self {
        let changes = self
            .changes
            .iter()
            .map(|change| (&change.id, change.after.as_str()));
        let mut conflicts = conflicts(files, state, changes);
        if conflicts.is_empty() {
            return self;
        }
        let issues: Vec<Option<ReviewIssue>> = self
            .changes
            .iter()
            .map(|change| conflicts.remove(&change.id))
            .collect();
        for (change, issue) in self.changes.iter_mut().zip(issues) {
            change.issues.extend(issue);
        }
        self
    }
}
