//! The AIs a person can use, and the two models of each that a run needs.

use moru_llm::catalog;
use serde::Serialize;

use super::presets::FAMILIES;
use crate::Workbench;

/// The fast and the strong model of one AI, `provider/model` each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelPair {
    pub fast: String,
    pub strong: String,
}

impl Workbench {
    pub(crate) fn model_pair(&self, provider: &str) -> Option<ModelPair> {
        let family = FAMILIES
            .iter()
            .find(|family| family.provider == provider)?;
        let first = |models: &[&str]| {
            models
                .iter()
                .find(|model| catalog().model(provider, model).is_some())
                .map(|model| format!("{provider}/{model}"))
        };
        Some(ModelPair {
            fast: first(family.cheap)?,
            strong: first(family.mid)?,
        })
    }
}
