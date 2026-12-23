//! The part of a run after its translators: reviewers read the whole result
//! scene by scene, what they find is settled without asking anyone, and what
//! still breaks a rule is translated again. A row nothing could settle keeps
//! its source text.

use std::collections::BTreeMap;
use std::fs;
use std::io;

use moru_core::quality::FlawKind;
use serde::{Deserialize, Serialize};

use crate::job::{JobDir, JobError};
use crate::model::TranslationModel;
use crate::review::FindingCategory;

const QUALITY_FILE: &str = "quality.json";

/// How much of a finished translation reviewers read again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDepth {
    /// Nothing; jobs from before there was a choice.
    #[default]
    Off,
    /// Rows a check flagged.
    Flagged,
    /// Every sentence, and names a check flagged.
    Full,
}

impl ReviewDepth {
    pub fn is_off(&self) -> bool {
        *self == ReviewDepth::Off
    }
}

/// Who reads the translation over.
#[derive(Clone, Copy, Default)]
pub struct Reviewers<'a> {
    /// `None` asks the translation model.
    pub reviewer: Option<&'a dyn TranslationModel>,
    /// Settles what reviewers disagree on; `None` asks the reviewer.
    pub merger: Option<&'a dyn TranslationModel>,
}

/// What became of a job's rows, for the person and for moru.gg.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quality {
    /// Rows of the result, and how many of them a reviewer read.
    pub rows: usize,
    pub read: usize,
    /// Rows changed after the first translation, by why.
    pub corrected: BTreeMap<FindingCategory, usize>,
    /// Rows translated again because a check or a reviewer refused them.
    pub redone: usize,
    /// Rows that keep their source text.
    pub kept_source: usize,
    /// What checks still find in the result.
    pub open: BTreeMap<FlawKind, usize>,
}

impl Quality {
    pub fn load(job: &JobDir) -> Result<Option<Quality>, JobError> {
        let path = job.dir.join(QUALITY_FILE);
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(JobError::Io(path, error)),
        };
        serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| JobError::Corrupt(path, error.to_string()))
    }

    pub fn save(&self, job: &JobDir) -> Result<(), JobError> {
        let path = job.dir.join(QUALITY_FILE);
        let text = serde_json::to_vec_pretty(self).expect("quality serializes");
        crate::job::write_atomic(&path, &text).map_err(|error| JobError::Io(path, error))
    }
}
