//! What AI review answered, kept in the job folder: one line for each run,
//! written as the run ends. A row's last answer counts for as long as the
//! row is as the reviewer read it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::FindingCategory;
use crate::job::{JobDir, JobError};
use crate::review::RowId;
use crate::review::storage::{Baseline, JobStamp};

const FILE: &str = "ai_review.jsonl";

#[derive(Serialize, Deserialize)]
pub(super) struct SavedRun {
    pub job: JobStamp,
    /// The job's ledger version the rows were read under.
    pub ledger: u64,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_model: Option<String>,
    pub rows: Vec<SavedRow>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct SavedRow {
    pub id: RowId,
    pub revision: u64,
    pub baseline: Baseline,
    pub category: FindingCategory,
    /// `None` when the row is fine as it is.
    pub after: Option<String>,
}

pub(super) struct Log(PathBuf);

impl Log {
    pub fn of(job: &JobDir) -> Self {
        Log(job.dir.join(FILE))
    }

    /// Every run on disk; a line a crash cut short is dropped.
    pub fn read(&self) -> Result<Vec<SavedRun>, JobError> {
        let file = match File::open(&self.0) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(self.error(error)),
        };
        let mut runs = Vec::new();
        for line in BufReader::new(file).split(b'\n') {
            let line = line.map_err(|error| self.error(error))?;
            runs.extend(serde_json::from_slice(&line));
        }
        Ok(runs)
    }

    pub fn append(&self, run: &SavedRun) -> Result<(), JobError> {
        let write = || {
            let mut file = OpenOptions::new().create(true).append(true).open(&self.0)?;
            file.write_all(&line(run)?)
        };
        write().map_err(|error| self.error(error))
    }

    pub fn replace(&self, runs: &[SavedRun]) -> Result<(), JobError> {
        let write = || {
            let mut text = Vec::new();
            for run in runs {
                text.extend(line(run)?);
            }
            let part = self.0.with_extension("tmp");
            fs::write(&part, text)?;
            fs::rename(part, &self.0)
        };
        write().map_err(|error| self.error(error))
    }

    fn error(&self, error: io::Error) -> JobError {
        JobError::Io(self.0.clone(), error)
    }
}

fn line(run: &SavedRun) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(run)?;
    line.push(b'\n');
    Ok(line)
}
