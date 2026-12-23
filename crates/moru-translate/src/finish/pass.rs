//! One reviewing of a job, as its journal holds it. Every answer is a record
//! before anything is done with it, and what becomes of the rows is worked
//! out from the records and the rows as they were: a run that stopped
//! anywhere goes on from here, asks nothing twice and comes to the same end.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::review::FindingCategory;

/// What of a row was read: its source text and the translation it had then.
pub(super) fn seen(source: &str, text: &str) -> String {
    use std::fmt::Write;

    let mut digest = Sha256::new();
    digest.update(source);
    digest.update([0x1f]);
    digest.update(text);
    let mut out = String::with_capacity(12);
    for byte in &digest.finalize()[..6] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The rows of one call, each with what was read of it ([`seen`]).
pub(crate) type ReadRows = IndexMap<String, IndexMap<String, String>>;

/// A reviewer's correction of one row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Found {
    pub file: String,
    pub key: String,
    pub category: FindingCategory,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A name a reviewer wants called something else everywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Renaming {
    pub name: String,
    pub rendering: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A refused row, translated once more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Redone {
    pub file: String,
    pub key: String,
    /// What it was asked with: the source, and what was wrong with what.
    pub asked: String,
    /// `None` when no usable answer came.
    pub text: Option<String>,
}

/// Something a reviewer asked for that the review did not do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declined {
    /// The row; empty for a name they want changed everywhere.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// The thing whose name it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The text or the name they wanted, and why.
    pub wanted: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What speaks against it.
    pub why: Vec<String>,
}

/// A step of a review, as it is journaled.
pub(crate) enum PassRecord<'a> {
    /// `whole`: it reads the kept rows too, not only the run's own. `again`:
    /// also what was read before.
    Begun {
        id: &'a str,
        whole: bool,
        again: bool,
    },
    /// One call's answer.
    Read {
        rows: &'a ReadRows,
        found: &'a [Found],
        names: &'a [Renaming],
    },
    /// Everything to read was asked about; for this many rows no usable
    /// answer came.
    AllRead { unread: usize },
    /// One call of a round of redoing.
    Redone { round: u8, rows: &'a [Redone] },
    /// Every row is settled; next they go into the job's review. How many
    /// rows were to be read and were not, how many things got one name, and
    /// what reviewers did not get.
    Settled {
        unread: usize,
        named: usize,
        declined: &'a [Declined],
    },
    /// Everything it settled is in the job's review and result.
    Over { id: &'a str },
}

impl PassRecord<'_> {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            PassRecord::Begun { .. } => "pass",
            PassRecord::Read { .. } => "read",
            PassRecord::AllRead { .. } => "read_end",
            PassRecord::Redone { .. } => "redone",
            PassRecord::Settled { .. } => "settled",
            PassRecord::Over { .. } => "pass_end",
        }
    }

    pub(crate) fn fields(&self) -> Value {
        match self {
            PassRecord::Begun { id, whole, again } => {
                json!({ "id": id, "whole": whole, "again": again })
            }
            PassRecord::Read { rows, found, names } => {
                let mut fields = json!({ "rows": rows });
                if !found.is_empty() {
                    fields["found"] = json!(found);
                }
                if !names.is_empty() {
                    fields["names"] = json!(names);
                }
                fields
            }
            PassRecord::AllRead { unread } => json!({ "unread": unread }),
            PassRecord::Redone { round, rows } => json!({ "round": round, "rows": rows }),
            PassRecord::Settled {
                unread,
                named,
                declined,
            } => {
                let mut fields = json!({ "unread": unread, "named": named });
                if !declined.is_empty() {
                    fields["declined"] = json!(declined);
                }
                fields
            }
            PassRecord::Over { id } => json!({ "id": id }),
        }
    }
}

/// The last reviewing of a job, read back from its journal.
#[derive(Debug, Clone, Default)]
pub(crate) struct Pass {
    pub(super) id: String,
    pub(super) whole: bool,
    pub(super) again: bool,
    /// Rows somebody read, those of earlier reviews included unless this one
    /// reads them again.
    pub(super) read: HashMap<String, HashMap<String, String>>,
    /// How many rows had no usable answer, once all were asked about. What
    /// is decided from then on changes what the checks say, never what is
    /// read.
    pub(super) all_read: Option<usize>,
    pub(super) found: Vec<Found>,
    pub(super) names: Vec<Renaming>,
    /// Things somebody was asked to name: in lower case, with their kind.
    pub(crate) asked: HashSet<(String, String)>,
    /// By round.
    pub(super) redone: Vec<(u8, Redone)>,
    pub(super) unread: usize,
    /// Things that got one name, here and in the reviews it goes on from.
    pub(super) named: usize,
    pub(super) named_before: usize,
    /// What reviewers asked for and did not get, in the reviews it goes on
    /// from too.
    pub(super) declined: Vec<Declined>,
    pub(super) over: bool,
    /// The run it was over in came to its end too: the next review is new.
    pub(super) closed: bool,
}

impl Pass {
    /// The review after `earlier`, which goes on from what that one knew
    /// unless it reads everything `again`.
    pub(super) fn begun(id: &str, whole: bool, again: bool, earlier: Option<Pass>) -> Pass {
        let earlier = earlier.filter(|_| !again).unwrap_or_default();
        Pass {
            id: id.to_owned(),
            whole,
            again,
            read: earlier.read,
            asked: earlier.asked,
            redone: earlier.redone,
            named_before: earlier.named_before + earlier.named,
            declined: earlier.declined,
            ..Pass::default()
        }
    }

    /// Whether what `file` and `key` have now was read.
    pub(super) fn has_read(&self, file: &str, key: &str, seen: &str) -> bool {
        self.read
            .get(file)
            .and_then(|keys| keys.get(key))
            .is_some_and(|read| read == seen)
    }

    pub(crate) fn is_open(&self) -> bool {
        !self.over
    }

    /// Whether it still has rows to read: it is under way, or its money ran
    /// out first.
    pub(crate) fn goes_on(&self) -> bool {
        self.is_open() || self.unread > 0
    }

    /// Whether somebody read `key` of `file`, whatever it said then.
    pub(crate) fn knows(&self, file: &str, key: &str) -> bool {
        self.read
            .get(file)
            .is_some_and(|keys| keys.contains_key(key))
    }

    /// Take in one journal record. A field another build wrote its own way
    /// costs that field, never the review.
    pub(crate) fn replay(pass: &mut Option<Pass>, mut record: Map<String, Value>) {
        fn field<T: serde::de::DeserializeOwned + Default>(
            record: &mut Map<String, Value>,
            name: &str,
        ) -> T {
            record
                .remove(name)
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default()
        }
        let kind: String = field(&mut record, "t");
        if kind == "pass" {
            let id: String = field(&mut record, "id");
            let (whole, again) = (field(&mut record, "whole"), field(&mut record, "again"));
            *pass = Some(Pass::begun(&id, whole, again, pass.take()));
            return;
        }
        let Some(pass) = pass else {
            return;
        };
        match kind.as_str() {
            "read" => pass.take_read(
                field(&mut record, "rows"),
                field(&mut record, "found"),
                field(&mut record, "names"),
            ),
            "read_end" => pass.all_read = Some(field(&mut record, "unread")),
            "redone" => {
                let round = field(&mut record, "round");
                pass.take_redone(round, field(&mut record, "rows"));
            }
            "settled" => {
                pass.unread = field(&mut record, "unread");
                pass.named = field(&mut record, "named");
                pass.declined
                    .extend(field::<Vec<_>>(&mut record, "declined"));
            }
            "pass_end" => pass.over = true,
            _ => {}
        }
    }

    pub(super) fn take_read(&mut self, rows: ReadRows, found: Vec<Found>, names: Vec<Renaming>) {
        let mut again = HashSet::new();
        for (file, keys) in rows {
            let read = self.read.entry(file.clone()).or_default();
            for (key, seen) in keys {
                if read.insert(key.clone(), seen).is_some() {
                    again.insert((file.clone(), key));
                }
            }
        }
        // Whoever reads a row again reads what became of it since.
        if !again.is_empty() {
            let left = |file: &str, key: &str| !again.contains(&(file.to_owned(), key.to_owned()));
            self.found.retain(|found| left(&found.file, &found.key));
            self.declined.retain(|found| left(&found.file, &found.key));
        }
        self.found.extend(found);
        self.names.extend(names);
    }

    pub(super) fn take_redone(&mut self, round: u8, rows: Vec<Redone>) {
        self.redone.extend(rows.into_iter().map(|row| (round, row)));
    }

    /// The run it was part of ended with nothing left to do.
    pub(crate) fn run_completed(&mut self) {
        self.closed = self.over;
    }
}
