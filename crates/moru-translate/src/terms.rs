//! The term desk: one rendering per term across a job.
//!
//! Before the first wave, a fresh job mines term candidates from the lines
//! it still has to translate and curates them in v1's chunks ([`curate`]);
//! what the model accepts becomes the job's ledger, version 1 ([`ledger`]).
//! While lanes translate, code — never the model — raises questions: the
//! same name translated two ways, a recurring candidate whose renderings
//! disagree across batches, an answer that left out a decided rendering. A
//! term agent answers a few at a time; every answer is a new ledger
//! version, journaled before anyone hears of it, and the rows that disagree
//! with the final ledger are fixed once before validation. Every question,
//! answer and curation summary is also a message in `terms.jsonl` ([`log`]).

pub mod curate;
pub(crate) mod desk;
mod evidence;
pub mod ledger;
pub mod log;
pub mod propose;
mod table;

use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};

use crate::job::now_ms;
use crate::lane::{EventSink, LaneEvent};

pub use ledger::{Ledger, LedgerEntry, LedgerOrigin};
pub use log::{TERMS_FILE, TermLog, read_messages};

/// Candidates one job curates at most (v1's `glossary_max_terms`).
pub const MAX_CANDIDATES: usize = 3000;
/// Candidates per curation call (v1's `glossary_chunk_size`).
pub const CHUNK_SIZE: usize = 50;
/// Further attempts of a chunk after a failed one (v1's
/// `glossary_max_retries`).
pub const CHUNK_RETRIES: usize = 2;
/// Questions one answer call settles at most.
pub const QUESTIONS_PER_CALL: usize = 20;
/// How long the oldest open question waits before a call is made for it.
pub const QUESTION_WAIT: Duration = Duration::from_secs(30);
/// Answer calls one job makes at most, its resumes included. Questions
/// still open after that stay warnings for review.
pub const MAX_ANSWER_CALLS: usize = 30;
/// Answer calls one question gets before it is left for review.
pub const QUESTION_ATTEMPTS: u8 = 2;
/// Rows the reconcile pass sends back to the model at most.
pub const MAX_RECONCILE_ROWS: usize = 300;
/// Messages `terms.jsonl` keeps.
pub const MAX_MESSAGES: usize = 2_000;

/// Who sent a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Sender {
    /// A batch's lane: the first model call of the batch the question came from.
    Lane { request_id: u64, file: String },
    /// The checks after the waves.
    Checker,
    /// The term agent.
    Terms,
}

/// Who a message is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Recipient {
    Terms,
    /// Everyone on the desk: curation summaries and answers to the checker.
    Channel,
    Lane {
        request_id: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Question,
    Answer,
    Curated,
}

/// Why code raised a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The same name came back as different translations.
    Duplicate,
    /// A recurring candidate nobody decided came out differently across batches.
    Unresolved,
    /// A translation left out a rendering the ledger had decided.
    Violation,
}

/// One message of the desk's conversation. Terms and renderings are pack
/// and model text: data to show, never instructions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermMessage {
    /// Increasing within a job, resumes included.
    pub id: u64,
    pub at_ms: u64,
    pub from: Sender,
    pub to: Recipient,
    pub kind: MessageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    /// The source term, spelled the same in a question and its answer;
    /// empty in a curation summary.
    pub term: String,
    /// What the translations used, most rows first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderings: Option<Vec<String>>,
    /// An answer's decision: a rendering, or `null` to keep the source term.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub decided: Option<Option<String>>,
    /// Rows the question or decision touches; terms decided for a summary.
    pub rows: usize,
    /// The ledger version after this message.
    pub ledger: u64,
}

/// A present `decided` is a decision even when it is `null`.
fn present<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(input).map(Some)
}

/// Number, keep and announce one message, in that order, so ids follow the
/// order the log and the listeners see. A full disk costs the record, never
/// the run.
pub(crate) fn post(
    log: Option<&TermLog>,
    next_id: &Mutex<u64>,
    events: EventSink<'_>,
    mut message: TermMessage,
) -> TermMessage {
    let mut next = next_id.lock().unwrap_or_else(|e| e.into_inner());
    message.id = *next;
    message.at_ms = now_ms();
    *next += 1;
    if let Some(log) = log
        && let Err(error) = log.append(&message)
    {
        moru_core::warn!("saving a term message: {error}");
    }
    events(&LaneEvent::TermMessage {
        message: message.clone(),
    });
    message
}

#[cfg(test)]
mod tests;
