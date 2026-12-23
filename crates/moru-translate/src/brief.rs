//! What everyone who works on a job agrees on before the first row: what the
//! pack or map is about and who speaks how. The lead model writes it once
//! from a sample, and every translator and reviewer gets the same one.

use std::fs;
use std::io;

use serde::{Deserialize, Serialize};

use crate::job::{JobDir, JobError};

const BRIEF_FILE: &str = "brief.json";

/// How someone, or a kind of text, sounds in the target language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    pub who: String,
    pub how: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    /// The setting and the story, in a few sentences.
    pub about: String,
    #[serde(default)]
    pub voices: Vec<Voice>,
    /// What holds everywhere, such as how chapter titles are written.
    #[serde(default)]
    pub rules: Vec<String>,
}

impl Brief {
    /// The job's own; `None` before one is written.
    pub fn load(job: &JobDir) -> Result<Option<Brief>, JobError> {
        let path = job.dir.join(BRIEF_FILE);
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
        let path = job.dir.join(BRIEF_FILE);
        let text = serde_json::to_vec_pretty(self).expect("a brief serializes");
        crate::job::write_atomic(&path, &text).map_err(|error| JobError::Io(path, error))
    }
}
