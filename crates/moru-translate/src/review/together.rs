//! What a map's names get wrong only together, judged when a change is
//! offered and again when it is saved: see [`world::conflicts`].

use std::borrow::Cow;
use std::collections::HashMap;

use indexmap::IndexMap;
use moru_core::world;

use super::storage::{BaseFiles, State};
use super::{ReviewIssue, ReviewPreview, RowId, validate};
use crate::lane::EntryStatus;

struct Name {
    source: String,
    /// What the copy calls it, once it has a translation the copy can take.
    text: Option<String>,
}

/// A map's names as its copy would have them; empty for a modpack.
pub(super) struct Names(IndexMap<String, Name>);

impl Names {
    pub(super) fn of(files: &BaseFiles, state: &State<'_>) -> Self {
        let rows = files.get(world::NAMES).into_iter().flatten();
        let names = rows.map(|(key, base)| {
            let row = state.current(world::NAMES, key, base);
            let kept = matches!(row.status, EntryStatus::Failed | EntryStatus::Pending);
            let name = Name {
                source: base.source.clone(),
                text: row.translated.filter(|_| !kept).map(Cow::into_owned),
            };
            (key.clone(), name)
        });
        Self(names.collect())
    }

    /// The rows among `changes`, each with its new text, that the map can't
    /// take beside its other names.
    pub(super) fn conflicts<'a>(
        &self,
        changes: impl Iterator<Item = (&'a RowId, &'a str)>,
    ) -> HashMap<&'a RowId, ReviewIssue> {
        if self.0.is_empty() {
            return HashMap::new();
        }
        let changed: HashMap<&str, (&RowId, &str)> = changes
            .filter(|(id, _)| id.file == world::NAMES)
            .map(|(id, text)| (id.key.as_str(), (id, text)))
            .collect();
        let sources = self
            .0
            .iter()
            .map(|(key, name)| (key.as_str(), name.source.as_str()));
        let text = |key: &str| match changed.get(key) {
            Some((_, text)) => Some(*text),
            None => self.0.get(key)?.text.as_deref(),
        };
        world::conflicts(world::NAMES, sources, text)
            .into_iter()
            .filter_map(|(key, refusal)| {
                let (id, _) = changed.get(key)?;
                Some((*id, validate::refused(refusal.to_string())))
            })
            .collect()
    }

    /// Count `text` as what the row is called from here on.
    pub(super) fn give(&mut self, id: &RowId, text: &str) {
        if id.file == world::NAMES
            && let Some(name) = self.0.get_mut(&id.key)
        {
            name.text = Some(text.to_owned());
        }
    }

    /// Block the changes in `preview` that conflict, and count the others as
    /// given.
    pub(super) fn judge(&mut self, preview: &mut ReviewPreview) {
        if self.0.is_empty() {
            return;
        }
        let sound = |issues: &[ReviewIssue]| issues.iter().all(|issue| !issue.blocking);
        let offered = preview
            .changes
            .iter()
            .filter(|change| sound(&change.issues))
            .map(|change| (&change.id, change.after.as_str()));
        let mut conflicts = self.conflicts(offered);
        let issues: Vec<Option<ReviewIssue>> = preview
            .changes
            .iter()
            .map(|change| conflicts.remove(&change.id))
            .collect();
        for (change, issue) in preview.changes.iter_mut().zip(issues) {
            change.issues.extend(issue);
            if sound(&change.issues) {
                self.give(&change.id, &change.after);
            }
        }
    }
}

impl ReviewPreview {
    pub(super) fn judged(mut self, files: &BaseFiles, state: &State<'_>) -> Self {
        Names::of(files, state).judge(&mut self);
        self
    }
}
