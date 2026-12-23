//! What a job's last run left of its rows, in the job's folder. The review
//! is written over these rows ([`crate::review`]) and never changes them.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::time::Instant;

use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::handlers::{Handler, handler_for};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::job::{JobDir, JobError, JobOptions, RESULT_FILE, UsageTotals, source_digest};
use crate::lane::{EntryResult, EntryStatus, LaneFile, LaneOutcome, Stats, Stop};

/// How the file starts: enough to know what the job delivers without
/// reading its rows ([`digest`]).
#[derive(Debug, Serialize, Deserialize)]
struct Front {
    digest: String,
    scope: String,
}

#[derive(Serialize)]
struct Written<'a> {
    front: Front,
    job: &'a str,
    stop: &'a Stop,
    stats: &'a Stats,
    entries: Vec<&'a EntryResult>,
}

#[derive(Deserialize)]
struct Stored {
    job: String,
    #[serde(default)]
    stop: Option<StoredStop>,
    entries: Vec<EntryResult>,
}

#[derive(Deserialize)]
struct StoredStop {
    state: String,
}

impl Stored {
    fn is_complete(&self) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|stop| stop.state == "completed")
    }
}

fn read(job: &JobDir) -> Result<Option<Stored>, JobError> {
    let path = job.dir.join(RESULT_FILE);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(JobError::Io(path, error)),
    };
    let stored: Stored = serde_json::from_reader(BufReader::new(file))
        .map_err(|error| JobError::Corrupt(path.clone(), error.to_string()))?;
    if stored.job != job.record.id {
        return Err(JobError::Corrupt(
            path,
            "result belongs to another job".to_owned(),
        ));
    }
    Ok(Some(stored))
}

/// Keep `outcome` as the job's result. Rows of the files the job leaves out
/// for now stay as the run before had them: what review made of them still
/// holds when they come back.
pub(crate) fn write(job: &JobDir, outcome: &LaneOutcome) -> Result<(), JobError> {
    let options = &job.record.options;
    let covered: HashSet<&str> = outcome
        .entries
        .iter()
        .map(|entry| entry.file.as_str())
        .collect();
    let left: Vec<EntryResult> = match read(job) {
        Ok(Some(stored)) => stored
            .entries
            .into_iter()
            .filter(|entry| {
                options.leaves_out(&entry.file) && !covered.contains(entry.file.as_str())
            })
            .collect(),
        // An unreadable one is what this replaces.
        _ => Vec::new(),
    };
    job.write_result(&Written {
        front: Front {
            digest: digest_of(&outcome.entries),
            scope: scope_of(options),
        },
        job: &job.record.id,
        stop: &outcome.stop,
        stats: &outcome.stats,
        entries: outcome.entries.iter().chain(&left).collect(),
    })
}

/// The last run's rows for `files`, when it translated every one of them as
/// they are now: nothing is left for a translator.
pub(crate) fn settled(job: &JobDir, files: &[LaneFile]) -> Result<Option<LaneOutcome>, JobError> {
    let started = Instant::now();
    let Some(stored) = read(job)? else {
        return Ok(None);
    };
    if !stored.is_complete() {
        return Ok(None);
    }
    let mut rows: HashMap<&str, HashMap<&str, usize>> = HashMap::new();
    for (index, entry) in stored.entries.iter().enumerate() {
        rows.entry(&entry.file)
            .or_default()
            .insert(&entry.key, index);
    }
    let mut picked = Vec::new();
    let mut count = 0;
    for file in files.iter().filter(|file| !file.source.is_empty()) {
        count += 1;
        let Some(keys) = rows.get(file.path.as_str()) else {
            return Ok(None);
        };
        for (key, source) in &file.source {
            let index = keys.get(key.as_str()).copied().filter(|&index| {
                let entry = &stored.entries[index];
                entry.source_text == *source && entry.status != EntryStatus::Pending
            });
            let Some(index) = index else {
                return Ok(None);
            };
            picked.push(index);
        }
    }
    drop(rows);
    let mut entries: Vec<Option<EntryResult>> = stored.entries.into_iter().map(Some).collect();
    let entries: Vec<EntryResult> = picked
        .into_iter()
        .filter_map(|index| entries[index].take())
        .collect();
    let left_out = job.record.options.left_out.lines;
    let stats = Stats::of(&entries, count, left_out, UsageTotals::default(), started);
    Ok(Some(LaneOutcome {
        entries,
        stats,
        stop: Stop::Completed,
    }))
}

/// One short text for the rows a job delivers, another one as soon as a
/// source or a translation among them is another. Their order says nothing.
fn digest_of<'a>(entries: impl IntoIterator<Item = &'a EntryResult>) -> String {
    let mut sum = 0u128;
    for entry in entries {
        let text = match entry.status {
            EntryStatus::Failed | EntryStatus::Pending => None,
            _ => entry.translated_text.as_deref(),
        };
        let mut row = Sha256::new();
        for part in [
            entry.file.as_str(),
            &entry.key,
            &entry.source_text,
            text.unwrap_or_default(),
        ] {
            row.update((part.len() as u64).to_le_bytes());
            row.update(part);
        }
        let hash = row.finalize();
        sum = sum.wrapping_add(u128::from_le_bytes(
            hash[..16].try_into().expect("sixteen of its bytes"),
        ));
    }
    format!("{sum:032x}")
}

fn scope_of(options: &JobOptions) -> String {
    let scope = serde_json::to_string(&(&options.scope, &options.left_out.jars));
    source_digest(&scope.expect("a scope serializes"))
}

/// The files of a finished job as its last run left them, for a review of
/// what was translated whatever became of the pack since. `None` before a run
/// came to its end.
pub fn finished_files(job: &JobDir) -> Result<Option<Vec<LaneFile>>, JobError> {
    let Some(stored) = read(job)?.filter(Stored::is_complete) else {
        return Ok(None);
    };
    let mut files: IndexMap<String, LaneFile> = IndexMap::new();
    for entry in stored.entries {
        if job.record.options.leaves_out(&entry.file) {
            continue;
        }
        let file = files.entry(entry.file).or_insert_with_key(|path| LaneFile {
            path: path.clone(),
            handler: handler_for(path)
                .unwrap_or(Handler::Language)
                .name()
                .to_owned(),
            // Only an export asks for it, and reads the pack then.
            namespace: String::new(),
            source: Entries::new(),
            existing: Entries::new(),
        });
        if entry.status == EntryStatus::Skipped
            && let Some(text) = entry.translated_text
        {
            file.existing.insert(entry.key.clone(), text);
        }
        file.source.insert(entry.key, entry.source_text);
    }
    Ok(Some(files.into_values().collect()))
}

/// [`digest_of`] the job's result as its scope is now; `None` without one.
/// Only a result from before it said so, or one whose job left out something
/// else since, is read whole for it.
pub(crate) fn digest(job: &JobDir) -> Result<Option<String>, JobError> {
    let options = &job.record.options;
    let path = job.dir.join(RESULT_FILE);
    if let Some(front) = front(&path).map_err(|error| JobError::Io(path, error))?
        && front.scope == scope_of(options)
    {
        return Ok(Some(front.digest));
    }
    Ok(read(job)?.map(|stored| {
        digest_of(
            stored
                .entries
                .iter()
                .filter(|entry| !options.leaves_out(&entry.file)),
        )
    }))
}

fn front(path: &Path) -> io::Result<Option<Front>> {
    const BYTES: u64 = 512;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .trim_start_matches('{')
        .trim_start()
        .strip_prefix("\"front\": ")
        // Only the first value of the cut text is read.
        .and_then(|rest| serde_json::Deserializer::from_str(rest).into_iter().next())
        .and_then(Result::ok))
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;

    use super::*;
    use crate::job::{JobRecord, JobState};
    use crate::scope::Scope;

    fn row(file: &str, key: &str, text: &str) -> EntryResult {
        EntryResult {
            file: file.into(),
            key: key.into(),
            source_text: format!("source of {key}"),
            translated_text: Some(text.into()),
            status: EntryStatus::Passed,
            errors: Vec::new(),
        }
    }

    fn outcome(entries: Vec<EntryResult>) -> LaneOutcome {
        LaneOutcome {
            stats: Stats::default(),
            entries,
            stop: Stop::Completed,
        }
    }

    fn file(path: &str, keys: &[&str]) -> LaneFile {
        LaneFile {
            path: path.into(),
            handler: "lang".into(),
            namespace: "x".into(),
            source: keys
                .iter()
                .map(|key| ((*key).to_owned(), format!("source of {key}")))
                .collect(),
            existing: IndexMap::new(),
        }
    }

    fn job(root: &Path) -> JobDir {
        JobDir::create(
            root,
            JobRecord {
                id: "demo".into(),
                modpack: "/packs/demo".into(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: "test/model".into(),
                options: JobOptions::default(),
                state: JobState::Running,
                pause: None,
                usage: UsageTotals::default(),
                created_ms: 1,
                updated_ms: 1,
            },
        )
        .unwrap()
    }

    #[test]
    fn a_left_out_files_rows_wait_and_come_back_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path());
        let (a, b) = ("config/a.json", "config/b.json");
        let both = outcome(vec![row(a, "one", "하나"), row(b, "two", "둘")]);
        write(&job, &both).unwrap();
        let whole = digest(&job).unwrap().unwrap();

        // `b` is left out: what is delivered is another thing, run or not.
        job.record.options.scope = Some(Scope {
            files: [b.to_owned()].into(),
            ..Scope::default()
        });
        let less = digest(&job).unwrap().unwrap();
        assert_ne!(less, whole);
        write(&job, &outcome(vec![row(a, "one", "하나")])).unwrap();
        assert_eq!(digest(&job).unwrap().unwrap(), less);
        assert!(settled(&job, &[file(a, &["one"])]).unwrap().is_some());

        // Back again, nothing is left to translate and nothing changed.
        job.record.options.scope = None;
        let files = [file(b, &["two"]), file(a, &["one"])];
        let back = settled(&job, &files).unwrap().unwrap();
        assert_eq!(back.entries, [row(b, "two", "둘"), row(a, "one", "하나")]);
        assert_eq!(digest(&job).unwrap().unwrap(), whole);

        // A row the result does not have, or not with this source, is work.
        assert!(
            settled(&job, &[file(a, &["one", "three"])])
                .unwrap()
                .is_none()
        );
        let mut changed = file(a, &["one"]);
        changed.source["one"] = "another".into();
        assert!(settled(&job, &[changed]).unwrap().is_none());
    }

    #[test]
    fn a_result_from_before_it_said_what_it_holds_is_read_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let job = job(dir.path());
        assert_eq!(digest(&job).unwrap(), None);
        let rows = vec![row("a.json", "one", "하나")];
        job.write_result(&serde_json::json!({
            "job": "demo", "artifact": null, "stop": {"state": "completed"},
            "stats": Stats::default(), "entries": rows,
        }))
        .unwrap();
        let old = digest(&job).unwrap().unwrap();
        write(&job, &outcome(rows)).unwrap();
        assert_eq!(digest(&job).unwrap().unwrap(), old);
    }
}
