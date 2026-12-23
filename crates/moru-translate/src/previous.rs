//! A pack update starts from the previous version's translation: a row whose
//! source text is the one an earlier `moru.lock` was made from keeps that
//! translation, once the checks a fresh answer goes through accept it, and
//! reaches neither the model nor the translation memory. Changed and new
//! rows go to the lanes as before.
//!
//! The earlier translation is, in this order: a finished job for another
//! version of the pack, the newest moru.gg translation of an older version,
//! and, for packs translated before `moru.lock` existed, an older version's
//! folder with its translation installed (v1's old-folder comparison). The
//! rows are decided once, before the job asks to spend anything, and kept
//! with the job, so a resumed run takes exactly the same rows.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::time::Instant;

use moru_core::archive;
use moru_core::entry::{EntryAction, classify_entry, translation_filler};
use moru_core::glossary::LangPair;
use moru_core::lock::{self, Lock, LockEntry, Origin, SourceFile};
use moru_core::output::{self, OutputConfig, RowRule};
use moru_core::parsers::Entries;
use moru_core::placeholder;
use moru_core::validator::{Severity, Validator};
use moru_core::world::patch::Patch;
use serde::{Deserialize, Serialize};

use crate::job::{JobDir, JobError, JobState, UsageTotals, source_digest, write_atomic};
use crate::lane::{EntryResult, EntryStatus, LaneFile, LaneOutcome, Stats, Stop};
use crate::texts;

/// The decision, kept in the job's folder.
pub const FILE_NAME: &str = "previous.json";
const VERSION: u32 = 1;

/// Where an earlier translation comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A finished job of this app for another version of the pack.
    Job,
    /// The newest moru.gg translation of an older version.
    Site,
    /// An older version's folder and the translation installed in it.
    Folder,
}

/// One earlier translation, as a lock.
#[derive(Debug, Clone)]
pub struct Source {
    pub kind: Kind,
    /// The pack version it was made for, when known.
    pub version: Option<String>,
    pub lock: Lock,
}

impl Source {
    /// What an older version's folder has installed (its resource packs, its
    /// overrides, a mod's own files) against the source text it shipped.
    /// Who wrote an installed line is unknown; like a memory hit it was there
    /// before the run, so the lock says `tm`.
    pub fn folder(
        root: &Path,
        files: &[LaneFile],
        naming: &OutputConfig,
        version: Option<String>,
        stop: impl Fn() -> bool,
    ) -> Option<Source> {
        let mut lock = Lock::new(&naming.source_locale, &naming.target_locale);
        for file in files {
            if stop() {
                return None;
            }
            let Some(id) = output::file_id(naming, &file.path, &file.namespace) else {
                continue;
            };
            // Like an export's lock: the first file with a name keeps it.
            if lock.files().contains_key(&id) {
                continue;
            }
            let entries: Vec<_> = file
                .source
                .iter()
                .filter_map(|(key, text)| {
                    let installed = file.existing.get(key)?;
                    let real = matches!(
                        classify_entry(&naming.target_locale, key, text, Some(installed)),
                        EntryAction::Reuse(_)
                    );
                    real.then(|| {
                        let entry = LockEntry::new(text, installed.as_str(), Origin::Tm, None);
                        (key.clone(), entry)
                    })
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            let Ok(bytes) = archive::read_path_over(root, &file.path, naming.overlay.as_deref())
            else {
                continue;
            };
            lock.insert_file(id, &bytes, entries);
        }
        Some(Source {
            kind: Kind::Folder,
            version,
            lock,
        })
    }
}

/// How a job's lock names the files of a scan of `modpack`.
pub fn naming(modpack: &str, pair: &LangPair, minecraft_version: Option<&str>) -> OutputConfig {
    let mut config = OutputConfig::new(modpack, "");
    config.source_locale.clone_from(&pair.source);
    config.target_locale.clone_from(&pair.target);
    config.pack_format =
        output::pack_format_for_minecraft_version(minecraft_version, config.pack_format);
    config
}

/// One row kept from an earlier translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// [`source_digest`] of the source text it translates.
    pub source: String,
    pub text: String,
    /// Who made it, carried into this job's lock.
    #[serde(with = "origin_name")]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// What one source gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub rows: usize,
}

/// The rows a job keeps from earlier translations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Previous {
    version: u32,
    /// The sources tried, in order, and how many rows each gave.
    pub sources: Vec<Taken>,
    /// Lane file path → key → row.
    rows: BTreeMap<String, BTreeMap<String, Row>>,
}

impl Default for Previous {
    fn default() -> Self {
        Previous {
            version: VERSION,
            sources: Vec::new(),
            rows: BTreeMap::new(),
        }
    }
}

/// A scanned file's rows the lane would translate, under its lock name.
struct Named<'a> {
    file: &'a LaneFile,
    id: String,
    rows: Entries,
}

impl Previous {
    /// Which rows of `files` the sources translate, trying them in order: a
    /// row goes to the first source whose lock has its unchanged source text
    /// with a translation that passes. `None` when stopped.
    pub fn decide<'a>(
        sources: &[Source],
        files: impl IntoIterator<Item = &'a LaneFile>,
        naming: &OutputConfig,
        stop: impl Fn() -> bool,
    ) -> Option<Previous> {
        let target = naming.target_locale.as_str();
        let mut named = Vec::new();
        // Files with one name share it in a lock; the first text of a key
        // is the one compared, as the first file is the one a lock keeps.
        let mut scanned: BTreeMap<String, Entries> = BTreeMap::new();
        for file in files {
            if stop() {
                return None;
            }
            let Some(id) = output::file_id(naming, &file.path, &file.namespace) else {
                continue;
            };
            let rows: Entries = file
                .source
                .iter()
                .filter(|(key, text)| {
                    let existing = file.existing.get(*key).map(String::as_str);
                    classify_entry(target, key, text, existing) == EntryAction::Translate
                })
                .map(|(key, text)| (key.clone(), text.clone()))
                .collect();
            if rows.is_empty() {
                continue;
            }
            let compared = scanned.entry(id.clone()).or_default();
            for (key, text) in &rows {
                compared.entry(key.clone()).or_insert_with(|| text.clone());
            }
            named.push(Named { file, id, rows });
        }
        let current: BTreeMap<&str, SourceFile> = scanned
            .iter()
            .map(|(id, rows)| (id.as_str(), SourceFile::without_bytes(rows.clone())))
            .collect();

        let mut previous = Previous::default();
        for source in sources {
            if stop() {
                return None;
            }
            // A lock for another language pair has nothing for this one.
            let Ok(plans) = lock::plan(
                current.iter().map(|(id, file)| (*id, file)),
                &source.lock,
                &naming.source_locale,
                target,
            ) else {
                continue;
            };
            let mut taken = 0;
            for Named { file, id, rows } in &named {
                if stop() {
                    return None;
                }
                let (Some(plan), Some(locked)) = (plans.get(id), source.lock.files().get(id))
                else {
                    continue;
                };
                let offered = |key: &str| {
                    let same = rows.get(key) == scanned[id].get(key);
                    plan.reuse
                        .get(key)
                        .filter(|_| same && !previous.covers(&file.path, key))
                };
                for (key, text) in passing(target, &file.path, rows, offered) {
                    let entry = &locked.entries()[plan.lines.get(&key).unwrap_or(&key)];
                    let row = Row {
                        source: source_digest(&rows[&key]),
                        text,
                        origin: entry.origin(),
                        model: entry.model().map(str::to_owned),
                    };
                    previous
                        .rows
                        .entry(file.path.clone())
                        .or_default()
                        .insert(key, row);
                    taken += 1;
                }
            }
            previous.sources.push(Taken {
                kind: source.kind,
                version: source.version.clone(),
                rows: taken,
            });
        }
        Some(previous)
    }

    /// The rows of a map's `files` that somebody else's `patch` translates,
    /// each once the checks a fresh answer goes through accept it.
    /// `fingerprint` is the map's own.
    pub fn of_map(
        patch: &Patch,
        files: &[LaneFile],
        fingerprint: &str,
        pair: &LangPair,
    ) -> Previous {
        let mut previous = Previous::default();
        let same = |theirs: &str, own: &str| theirs.eq_ignore_ascii_case(own);
        if !same(&patch.source, &pair.source) || !same(&patch.target, &pair.target) {
            return previous;
        }
        let texts: Vec<(&str, &Entries)> = files
            .iter()
            .map(|file| (file.path.as_str(), &file.source))
            .collect();
        let mut offered: Vec<(Entries, Entries)> = Vec::new();
        offered.resize_with(files.len(), Default::default);
        for (file, at, row) in patch.fit(&texts, fingerprint).rows {
            let LaneFile {
                source, existing, ..
            } = &files[file];
            let Some((key, own)) = source.get_index(at) else {
                continue;
            };
            let existing = existing.get(key).map(String::as_str);
            if classify_entry(&pair.target, key, own, existing) != EntryAction::Translate {
                continue;
            }
            let (new, same) = &mut offered[file];
            match &row.text {
                Some(text) => new.insert(key.clone(), text.clone()),
                // Whoever translated it left it as it is.
                None => same.insert(key.clone(), own.clone()),
            };
        }
        let mut rows = 0;
        for (file, (new, same)) in files.iter().zip(offered) {
            // A text can be part new and part as it was.
            let offered = |key: &str| new.get(key).or_else(|| same.get(key));
            let passed = passing(&pair.target, &file.path, &file.source, offered);
            let mut kept: Entries = passed.into_iter().collect();
            kept.extend(same);
            if kept.is_empty() {
                continue;
            }
            rows += kept.len();
            let row = |(key, text): (String, String)| {
                let row = Row {
                    source: source_digest(&file.source[&key]),
                    text,
                    origin: Origin::Model,
                    model: patch.model.clone(),
                };
                (key, row)
            };
            let kept = kept.into_iter().map(row).collect();
            previous.rows.insert(file.path.clone(), kept);
        }
        previous.sources.push(Taken {
            kind: Kind::Site,
            version: None,
            rows,
        });
        previous
    }

    /// `files` as a job's term work sees them: a kept row counts as a
    /// translation the pack has installed, so its names bind new rows the
    /// way the pack's own do (one rendering per name) and it is not mined
    /// for terms again.
    pub fn as_installed(&self, files: &[LaneFile]) -> Vec<LaneFile> {
        files
            .iter()
            .map(|file| {
                let mut file = file.clone();
                for (key, row) in self.rows.get(&file.path).into_iter().flatten() {
                    if file
                        .source
                        .get(key)
                        .is_some_and(|text| source_digest(text) == row.source)
                    {
                        file.existing.insert(key.clone(), row.text.clone());
                    }
                }
                file
            })
            .collect()
    }

    /// The translation to keep for `row` while its source is still the same:
    /// of a text, when there is one of every line.
    pub(crate) fn text(&self, row: texts::Row<'_>) -> Option<String> {
        self.rows.get(row.file)?;
        row.whole(|key, source| Some(&self.get(row.file, key, source)?.text))
    }

    /// Rows kept, over every file.
    pub fn reused(&self) -> usize {
        self.rows.values().map(BTreeMap::len).sum()
    }

    /// Whether `key` of `file` was decided, whatever its source text now.
    pub fn covers(&self, file: &str, key: &str) -> bool {
        self.row(file, key).is_some()
    }

    /// The decided row, whatever its source text now.
    pub fn row(&self, file: &str, key: &str) -> Option<&Row> {
        self.rows.get(file)?.get(key)
    }

    /// The row to keep for `key` of `file` while its source text is still
    /// `source`.
    pub fn get(&self, file: &str, key: &str, source: &str) -> Option<&Row> {
        self.row(file, key)
            .filter(|row| row.source == source_digest(source))
    }

    /// The decision kept with the job in `dir`, if one was made.
    pub fn load(dir: &Path) -> Result<Option<Previous>, JobError> {
        let path = dir.join(FILE_NAME);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(JobError::Io(path, error)),
        };
        let previous: Previous = serde_json::from_slice(&bytes)
            .map_err(|error| JobError::Corrupt(path.clone(), error.to_string()))?;
        if previous.version != VERSION {
            return Err(JobError::Corrupt(
                path,
                format!(
                    "written in format {}, this moru reads {VERSION}",
                    previous.version
                ),
            ));
        }
        Ok(Some(previous))
    }

    pub fn save(&self, dir: &Path) -> Result<(), JobError> {
        let path = dir.join(FILE_NAME);
        let bytes = serde_json::to_vec(self).expect("a decision serializes");
        write_atomic(&path, &bytes).map_err(|error| JobError::Io(path, error))
    }
}

/// Bring `job` to its end with the rows `previous` keeps and nothing else:
/// what it does not cover stays in the source language. Asks no model.
pub fn finish(job: &mut JobDir, files: &[LaneFile], previous: &Previous) -> Result<(), JobError> {
    let started = Instant::now();
    let mut entries = Vec::new();
    for file in files {
        for (key, source) in &file.source {
            let existing = file.existing.get(key).map(String::as_str);
            let (text, status) = match classify_entry(&job.record.target, key, source, existing) {
                EntryAction::Reuse(existing) => (Some(existing.to_owned()), EntryStatus::Skipped),
                EntryAction::Literal(existing) => {
                    let text = existing.unwrap_or(source).to_owned();
                    (Some(text), EntryStatus::Skipped)
                }
                EntryAction::Translate => match previous.get(&file.path, key, source) {
                    Some(row) => (Some(row.text.clone()), EntryStatus::Previous),
                    None => (None, EntryStatus::Failed),
                },
            };
            entries.push(EntryResult {
                file: file.path.clone(),
                key: key.clone(),
                source_text: source.clone(),
                translated_text: text,
                status,
                errors: Vec::new(),
            });
        }
    }
    let stats = Stats::of(&entries, files.len(), 0, UsageTotals::default(), started);
    let outcome = LaneOutcome {
        entries,
        stats,
        stop: Stop::Completed,
    };
    previous.save(&job.dir)?;
    let journal = &job.checkpoint;
    journal
        .start(crate::run::checkpoint_header(&job.record))
        .and_then(|()| journal.record_end(JobState::Completed.as_str(), None, None))
        .map_err(|error| JobError::Io(journal.path().to_owned(), error))?;
    crate::result::write(job, &outcome)?;
    job.record.state = JobState::Completed;
    job.save()
}

/// The offered rows the checks a fresh answer goes through accept: no
/// broken placeholder or colour code, nothing the writer of `path` refuses,
/// and no copied or untranslated text. Of a text that is several rows all
/// pass or none.
fn passing<'o>(
    target: &str,
    path: &str,
    rows: &Entries,
    offered: impl Fn(&str) -> Option<&'o String>,
) -> Vec<(String, String)> {
    let (texts, lines) = texts::joined(path, rows);
    let rule = RowRule::of(path);
    let mut offers: Vec<(texts::Row<'_>, String)> = Vec::new();
    let (mut sources, mut translations) = (Entries::new(), Entries::new());
    for (key, source) in &texts {
        let row = texts::Row {
            file: path,
            rule,
            key,
            source,
            lines: texts::keys(Some(&lines), key),
        };
        let text = row.whole(|key, source| Some(placeholder::repair(source, offered(key)?)));
        let Some(text) = text else {
            continue;
        };
        if let Ok((source, text)) = row.beside(&text) {
            sources.insert(key.clone(), source.into_owned());
            translations.insert(key.clone(), text.into_owned());
        }
        offers.push((row, text));
    }
    if offers.is_empty() {
        return Vec::new();
    }
    let broken: HashSet<String> = Validator::new(None)
        .validate(&sources, &translations)
        .issues
        .into_iter()
        .filter(|issue| issue.severity == Severity::Error)
        .map(|issue| issue.key)
        .collect();
    let passed = offers.iter().filter(|(row, text)| {
        !broken.contains(row.key)
            && translation_filler(target, row.source, text).is_none()
            && row.refusals(text).is_empty()
    });
    passed
        .filter_map(|(row, text)| row.split(text))
        .flatten()
        .map(|(key, _, text)| (key.to_owned(), text.to_owned()))
        .collect()
}

mod origin_name {
    use moru_core::lock::Origin;
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(origin: &Origin, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(origin.as_str())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Origin, D::Error> {
        let name = String::deserialize(deserializer)?;
        Origin::parse(&name).ok_or_else(|| D::Error::custom(format!("unknown origin `{name}`")))
    }
}

#[cfg(test)]
mod tests;
