//! Which translations the writer of a file takes. The check after a model's
//! answer and the review screen both ask here, so a row can't pass one of
//! them and stay out of the export.

use crate::handlers::{self, Handler};

/// What the writer of one source file takes for its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowRule(Option<Handler>);

impl RowRule {
    /// The rule of the file at `path`.
    pub fn of(path: &str) -> Self {
        RowRule(handlers::handler_for(path).filter(|&handler| handler == Handler::World))
    }

    /// Whether the file may refuse anything at all.
    pub fn applies(self) -> bool {
        self.0.is_some()
    }

    /// Why the writer leaves `target` out of the slot `key`, which holds
    /// `source`: one line per reason, none when it writes it.
    pub fn refusals(self, path: &str, key: &str, source: &str, target: &str) -> Vec<String> {
        if self.0.is_none() || target == source {
            return Vec::new();
        }
        if target.trim().is_empty() {
            return vec!["translation is empty".to_owned()];
        }
        crate::world::refusal(path, key, source, target)
            .map(|refusal| refusal.to_string())
            .into_iter()
            .collect()
    }
}
