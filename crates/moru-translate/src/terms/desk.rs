//! Questions made by code, never by the model: what the lanes' answers show
//! a job has not settled. A job keeps its open questions here, one per term
//! and scope, and hands them to the term agent most rows first.
//!
//! - duplicate: one name — the same protected source — came back as two
//!   different translations;
//! - unresolved: a mined candidate nobody decided came back with two
//!   renderings from two batches, read where a rendering can be read without
//!   guessing: a row that is the term itself, or the head of a `Term: …` label;
//! - violation: a row whose term the ledger decided, before its batch was
//!   sent, came back without that rendering.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use indexmap::{IndexMap, IndexSet};
use moru_core::entry::translation_filler;
use moru_core::glossary::miner::{TermCandidate, clean_text, is_name_value, name_key_prefix};
use moru_core::glossary::{LangPair, normalize_key_scope};
use moru_core::quality::{Mention, mention, says};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::ledger::{Ledger, LedgerEntry, LedgerOrigin, LedgerView, TermKey};
use super::{
    MAX_ANSWER_CALLS, QUESTION_ATTEMPTS, QUESTION_WAIT, QUESTIONS_PER_CALL, Reason, Sender,
};
use crate::job::LedgerCall;
use crate::rules::{self, LabelRule};

const EXAMPLES: usize = 2;
const EXAMPLE_CHARS: usize = 120;

/// A row a batch just settled.
pub(crate) struct Row<'r> {
    pub file: &'r str,
    pub key: &'r str,
    pub source: &'r str,
    /// The source as the model saw it, placeholders protected.
    pub protected: &'r str,
    /// The model's answer, placeholders protected.
    pub raw: &'r str,
    /// The answer as the row keeps it.
    pub output: &'r str,
}

/// A question to the term agent.
#[derive(Debug, Clone)]
pub(crate) struct Question {
    pub key: TermKey,
    /// The term as the first row spelled it; the answer spells it the same.
    pub term: String,
    pub reason: Reason,
    /// Each rendering seen, with the rows that used it.
    pub renderings: IndexMap<String, usize>,
    pub rows: IndexSet<(String, String)>,
    pub from: Sender,
    pub since: Instant,
    pub attempts: u8,
    /// A duplicate's protected sources, each with the protected answer that
    /// gave every rendering.
    pub sources: HashMap<String, HashMap<String, String>>,
    pub examples: Vec<String>,
    /// A duplicate's kind of key (`kind_of`); empty for other questions.
    pub kind: String,
    /// Where the decision holds: the ledger entry's key scope.
    pub scope: Vec<String>,
    /// Some rows of the name follow the person's own rules: the decision
    /// holds for exactly the rows asked about.
    pub ruled: bool,
}

impl Question {
    /// The renderings, most rows first, the first seen breaking ties.
    pub fn ranked(&self) -> Vec<String> {
        let mut ranked: Vec<(&String, &usize)> = self.renderings.iter().collect();
        ranked.sort_by_key(|(_, rows)| Reverse(**rows));
        ranked.into_iter().map(|(text, _)| text.clone()).collect()
    }

    fn merge(&mut self, found: Detection) {
        for (rendering, rows) in found.renderings {
            let count = self.renderings.entry(rendering).or_default();
            *count = (*count).max(rows);
        }
        self.rows.extend(found.rows);
        self.ruled |= found.ruled;
        if self.reason == Reason::Duplicate && found.reason == Reason::Duplicate {
            self.scope = if self.ruled {
                normalize_key_scope(self.rows.iter().map(|(_, key)| key.as_str()))
            } else {
                normalize_key_scope(self.scope.iter().chain(&found.scope))
            };
        }
        for (source, answers) in found.sources {
            self.sources.entry(source).or_default().extend(answers);
        }
        for example in found.examples {
            if self.examples.len() < EXAMPLES && !self.examples.contains(&example) {
                self.examples.push(example);
            }
        }
    }
}

/// What a raised question came to.
pub(crate) enum Raised {
    /// Waiting for the term agent.
    Opened(Question),
    /// The person's own glossary settled it, with no call.
    Settled(Question, LedgerEntry),
}

/// What the desk waits for before its next call.
pub(crate) enum Wait {
    /// The wave ended: questions left go in the wave-end calls.
    Closed,
    Now,
    Until(Instant),
    /// Nothing to ask, or no calls left.
    Idle,
}

pub(crate) struct Answered {
    pub question: Question,
    pub entry: LedgerEntry,
}

/// One finding before it becomes or joins a question.
struct Detection {
    key: TermKey,
    term: String,
    reason: Reason,
    renderings: IndexMap<String, usize>,
    rows: Vec<(String, String)>,
    sources: HashMap<String, HashMap<String, String>>,
    examples: Vec<String>,
    kind: String,
    scope: Vec<String>,
    ruled: bool,
    /// The person's rule settles it: its rendering.
    settle: Option<String>,
}

impl Detection {
    fn into_question(self, from: Sender) -> Question {
        Question {
            key: self.key,
            term: self.term,
            reason: self.reason,
            renderings: self.renderings,
            rows: self.rows.into_iter().collect(),
            from,
            since: Instant::now(),
            attempts: 0,
            sources: self.sources,
            examples: self.examples,
            kind: self.kind,
            scope: self.scope,
            ruled: self.ruled,
        }
    }
}

/// The kind of thing a key names: an item and its block are one thing, an
/// entity and an effect of the same name are not, and keys that name
/// nothing are a kind of their own, `""`.
pub(crate) fn kind_of(key: &str) -> String {
    match name_key_prefix(key).map(str::to_lowercase) {
        Some(kind) if kind == "item" || kind == "block" => "object".to_owned(),
        kind => kind.unwrap_or_default(),
    }
}

/// Where a duplicate's decision holds: the keys of its kind, or for keys
/// that name nothing, exactly the rows it was asked about.
pub(crate) fn kind_scope<'r>(
    kind: &str,
    rows: impl Iterator<Item = &'r (String, String)>,
) -> Vec<String> {
    match kind {
        "" => normalize_key_scope(rows.map(|(_, key)| key.as_str())),
        "object" => vec!["block.*".to_owned(), "item.*".to_owned()],
        kind => vec![format!("{kind}.*")],
    }
}

/// One rendering of a watched name or candidate.
#[derive(Default)]
struct Seen {
    /// The first protected answer that gave it.
    raw: String,
    rows: IndexSet<(String, String)>,
    batches: HashSet<u64>,
}

impl Seen {
    fn add(&mut self, row: &Row<'_>, batch: u64) {
        if self.raw.is_empty() {
            row.raw.clone_into(&mut self.raw);
        }
        self.rows.insert((row.file.to_owned(), row.key.to_owned()));
        self.batches.insert(batch);
    }
}

/// The person's glossary for a row: its key's winning rule for a whole
/// term, as `(target, key_scope)`, by the selection prompts use.
pub(crate) type Base<'b> = &'b dyn Fn(&str, &str) -> Option<(String, Vec<String>)>;

/// Where decisions are recorded before anyone sees them: the job's journal.
pub(crate) type Journal<'j> = &'j dyn Fn(LedgerCall, &[LedgerEntry]) -> io::Result<()>;

/// Every rendering one protected name came back as under one kind of key.
/// `Wither` the entity and `Wither` the effect are two names: each is
/// asked about, decided and reconciled apart. Rows that follow the person's
/// own rule count as evidence only; a question is about the other rows.
struct Name {
    term: String,
    outputs: IndexMap<String, Seen>,
    /// Rows following a rule of the person's that covers their key.
    ruled: HashSet<(String, String)>,
}

impl Name {
    fn asked(&self) -> Vec<(String, String)> {
        self.outputs
            .values()
            .flat_map(|seen| seen.rows.iter())
            .filter(|row| !self.ruled.contains(*row))
            .cloned()
            .collect()
    }

    fn disagrees(&self) -> bool {
        self.outputs.len() >= 2 && !self.asked().is_empty()
    }

    fn detection(&self, source: &str, kind: &str) -> Detection {
        let rows = self.asked();
        let ruled = !self.ruled.is_empty();
        let scope = if ruled {
            kind_scope("", rows.iter())
        } else {
            kind_scope(kind, rows.iter())
        };
        // Keys that name nothing merge with the term's other open question.
        let merge = if kind.is_empty() {
            Vec::new()
        } else {
            kind_scope(kind, rows.iter())
        };
        Detection {
            key: (self.term.to_lowercase(), merge),
            term: self.term.clone(),
            reason: Reason::Duplicate,
            renderings: counts(&self.outputs),
            rows,
            sources: HashMap::from([(
                source.to_owned(),
                self.outputs
                    .iter()
                    .map(|(rendering, seen)| (rendering.clone(), seen.raw.clone()))
                    .collect(),
            )]),
            examples: Vec::new(),
            kind: kind.to_owned(),
            scope,
            ruled,
            settle: None,
        }
    }
}

/// A mined candidate nobody decided, and the renderings it was read with.
struct Watch {
    term: String,
    renderings: IndexMap<String, Seen>,
}

impl Watch {
    fn disagrees(&self) -> bool {
        let batches: HashSet<u64> = self
            .renderings
            .values()
            .flat_map(|seen| seen.batches.iter().copied())
            .collect();
        self.renderings.len() >= 2 && batches.len() >= 2
    }

    fn detection(&self) -> Detection {
        Detection {
            key: (self.term.to_lowercase(), Vec::new()),
            term: self.term.clone(),
            reason: Reason::Unresolved,
            renderings: counts(&self.renderings),
            rows: self
                .renderings
                .values()
                .flat_map(|seen| seen.rows.iter().cloned())
                .collect(),
            sources: HashMap::new(),
            examples: Vec::new(),
            kind: String::new(),
            scope: Vec::new(),
            ruled: false,
            settle: None,
        }
    }
}

fn counts(seen: &IndexMap<String, Seen>) -> IndexMap<String, usize> {
    seen.iter()
        .map(|(rendering, seen)| (rendering.clone(), seen.rows.len()))
        .collect()
}

fn example(row: &Row<'_>) -> String {
    let line = format!("{}: {}", row.key, clean_text(row.source));
    match line.char_indices().nth(EXAMPLE_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// The rendering a row shows for `term` without guessing: the whole row
/// when the row is the term and names nothing (a name is a duplicate's
/// business, kind by kind), the head when the row is `term: …`.
fn read_rendering(term: &str, row: &Row<'_>, clean_output: &str) -> Option<String> {
    if clean_text(row.source).to_lowercase() == term.to_lowercase() {
        return (name_key_prefix(row.key).is_none() && !clean_output.is_empty())
            .then(|| clean_output.to_owned());
    }
    let (head, _) = rules::label(row.source)?;
    if rules::normalize(head) != rules::normalize(term) {
        return None;
    }
    let (start, end) = rules::translated_head(row.output)?;
    Some(row.output[start..end].to_owned())
}

#[derive(Default)]
struct State {
    ledger: Ledger,
    view: Arc<LedgerView>,
    answer_calls: usize,
    open: IndexMap<TermKey, Question>,
    /// Every question raised in this run, open or not, by term and reason.
    raised: HashSet<(TermKey, Reason)>,
    /// Duplicates decided: each protected source and kind of key with the
    /// answer its rows get.
    duplicates: Vec<(String, String, String)>,
    /// Questions no answer settled.
    unanswered: Vec<Question>,
    /// By protected source and kind of key.
    names: HashMap<(String, String), Name>,
    watched: HashMap<String, Watch>,
    /// Normalized label head → watched term.
    heads: HashMap<String, String>,
    closed: bool,
}

impl State {
    fn refresh(&mut self) {
        self.view = Arc::new(LedgerView::of(&self.ledger));
    }

    /// Make `found` a question, or add it to the one open for its term.
    fn consider(
        &mut self,
        found: Detection,
        from: &Sender,
        journal: Journal<'_>,
    ) -> io::Result<Option<Raised>> {
        if let Some(open) = self.open.get_mut(&found.key) {
            open.merge(found);
            return Ok(None);
        }
        // A decided term is not asked again: reconcile brings its rows in
        // line. Only a row ignoring the decision is news, unless the person
        // made it: their decision stands.
        let decided = self
            .ledger
            .get(&found.key.0, &found.key.1)
            .filter(|entry| entry.origin != LedgerOrigin::Rule)
            .map(|entry| entry.origin);
        if decided == Some(LedgerOrigin::User)
            || (decided.is_some() && found.reason != Reason::Violation)
            || !self.raised.insert((found.key.clone(), found.reason))
        {
            return Ok(None);
        }
        // The person's rule settles a row that ignored it, within that
        // rule's scope only: journaled first, then the desk sees it.
        if let Some(target) = found.settle.clone() {
            let question = found.into_question(from.clone());
            let mut ledger = self.ledger.clone();
            let entry = ledger.decide(
                &question.term,
                Some(target),
                &question.scope,
                LedgerOrigin::User,
            );
            if let Err(error) = journal(LedgerCall::Settle, std::slice::from_ref(&entry)) {
                self.raised.remove(&(question.key.clone(), question.reason));
                return Err(error);
            }
            self.ledger = ledger;
            self.refresh();
            return Ok(Some(Raised::Settled(question, entry)));
        }
        // Rows under the person's rules never join a question: what is left
        // is the term agent's to decide.
        let question = found.into_question(from.clone());
        self.open.insert(question.key.clone(), question.clone());
        Ok(Some(Raised::Opened(question)))
    }
}

/// A job's open questions and its ledger while it runs.
#[derive(Default)]
pub(crate) struct Desk {
    state: Mutex<State>,
    /// Wakes the term agent: enough questions, or the wave ended.
    pub wake: Notify,
}

impl Desk {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start from the journal's ledger and the answer calls already made.
    pub fn restore(&self, ledger: Ledger, answer_calls: usize) {
        let mut state = self.lock();
        state.ledger = ledger;
        state.answer_calls = answer_calls;
        state.refresh();
    }

    pub fn view(&self) -> Arc<LedgerView> {
        self.lock().view.clone()
    }

    /// Show the label rules among the decisions; they keep their own path.
    pub fn note_label_rules(&self, rules: &[LabelRule]) {
        self.lock().ledger.note_label_rules(rules);
    }

    /// Watch mined candidates nobody decided for disagreeing renderings.
    pub fn watch<'c>(&self, candidates: impl IntoIterator<Item = &'c TermCandidate>) {
        let mut state = self.lock();
        for candidate in candidates {
            if state.view.decides(&candidate.term) {
                continue;
            }
            let term = candidate.term.to_lowercase();
            state
                .heads
                .insert(rules::normalize(&candidate.term), term.clone());
            state.watched.insert(
                term,
                Watch {
                    term: candidate.term.clone(),
                    renderings: IndexMap::new(),
                },
            );
        }
    }

    /// Stop watching what the label rules settled.
    pub fn forget<'s>(&self, heads: impl IntoIterator<Item = &'s str>) {
        let mut state = self.lock();
        for head in heads {
            if let Some(term) = state.heads.remove(&rules::normalize(head)) {
                state.watched.remove(&term);
            }
        }
    }

    /// Read a batch's settled rows. `seen` is the ledger version the batch
    /// was prompted with; `base(key, term)` is the person's glossary's
    /// rendering of a whole term. With `raise` off the rows only count
    /// toward later findings, as a resumed run's journaled rows do.
    #[allow(clippy::too_many_arguments)]
    pub fn observe(
        &self,
        rows: &[Row<'_>],
        from: &Sender,
        batch: u64,
        seen: u64,
        pair: &LangPair,
        base: Base<'_>,
        raise: bool,
        journal: Journal<'_>,
    ) -> io::Result<Vec<Raised>> {
        let mut guard = self.lock();
        let state = &mut *guard;
        let view = state.view.clone();
        let mut found = Vec::new();
        for row in rows {
            // A copy or a blank says nothing about a term; its retry will.
            if translation_filler(&pair.target, row.source, row.output).is_some() {
                continue;
            }
            let source = clean_text(row.source);
            let output = clean_text(row.output);
            if source.chars().count() >= 3 && is_name_value(&source) && !output.is_empty() {
                let kind = kind_of(row.key);
                let covering = base(row.key, &source);
                if let Some((target, scope)) = &covering
                    && !row.output.contains(target.as_str())
                {
                    // This row alone ignored its rule.
                    found.push(Detection {
                        key: (source.to_lowercase(), scope.clone()),
                        term: source.clone(),
                        reason: Reason::Violation,
                        renderings: IndexMap::from([(target.clone(), 0), (output.clone(), 1)]),
                        rows: vec![(row.file.to_owned(), row.key.to_owned())],
                        sources: HashMap::new(),
                        examples: vec![example(row)],
                        kind: String::new(),
                        scope: scope.clone(),
                        ruled: true,
                        settle: Some(target.clone()),
                    });
                } else {
                    let name = state
                        .names
                        .entry((row.protected.to_owned(), kind.clone()))
                        .or_insert_with(|| Name {
                            term: source.clone(),
                            outputs: IndexMap::new(),
                            ruled: HashSet::new(),
                        });
                    name.outputs
                        .entry(output.clone())
                        .or_default()
                        .add(row, batch);
                    if covering.is_some() {
                        name.ruled.insert((row.file.to_owned(), row.key.to_owned()));
                    }
                    if name.disagrees() {
                        let mut detection = name.detection(row.protected, &kind);
                        detection.examples.insert(0, example(row));
                        found.push(detection);
                    }
                }
            }
            let watched = if state.watched.contains_key(&source.to_lowercase()) {
                Some(source.to_lowercase())
            } else {
                rules::label(row.source)
                    .and_then(|(head, _)| state.heads.get(&rules::normalize(head)).cloned())
            };
            if let Some(term) = watched
                && let Some(watch) = state.watched.get_mut(&term)
                && let Some(rendering) = read_rendering(&watch.term, row, &output)
            {
                watch
                    .renderings
                    .entry(rendering)
                    .or_default()
                    .add(row, batch);
                if watch.disagrees() {
                    let mut detection = watch.detection();
                    detection.examples.insert(0, example(row));
                    found.push(detection);
                }
            }
            if view.is_empty() {
                continue;
            }
            let ruled = view
                .select([(row.key, row.source)], || false)
                .unwrap_or_default();
            for rule in &ruled {
                // Any meaning of a word that has two will do.
                let said = ruled
                    .iter()
                    .filter(|other| other.source.eq_ignore_ascii_case(&rule.source))
                    .any(|other| says(&pair.target, row.output, &other.target));
                if view.version_of(rule) > seen
                    || view.origin_of(rule) == Some(LedgerOrigin::User)
                    || mention(&pair.source, &source, rule) != Some(Mention::Firm)
                    || said
                {
                    continue;
                }
                let mut renderings = IndexMap::from([(rule.target.clone(), 0)]);
                if let Some(read) = read_rendering(&rule.source, row, &output) {
                    *renderings.entry(read).or_default() += 1;
                }
                found.push(Detection {
                    key: (rule.source.to_lowercase(), rule.key_scope.clone()),
                    term: rule.source.clone(),
                    reason: Reason::Violation,
                    renderings,
                    rows: vec![(row.file.to_owned(), row.key.to_owned())],
                    sources: HashMap::new(),
                    examples: vec![example(row)],
                    kind: String::new(),
                    scope: rule.key_scope.clone(),
                    ruled: false,
                    settle: None,
                });
            }
        }
        if !raise {
            return Ok(Vec::new());
        }
        let mut raised = Vec::new();
        for detection in found {
            raised.extend(state.consider(detection, from, journal)?);
        }
        Ok(raised)
    }

    /// After the waves: what the rows show that no question has asked yet,
    /// such as disagreements between a resumed run's rows and its new ones.
    pub fn sweep(&self, journal: Journal<'_>) -> io::Result<Vec<Raised>> {
        let mut guard = self.lock();
        let state = &mut *guard;
        let mut found = Vec::new();
        for ((source, kind), name) in &state.names {
            if name.disagrees() {
                found.push(name.detection(source, kind));
            }
        }
        for watch in state.watched.values() {
            if watch.disagrees() {
                found.push(watch.detection());
            }
        }
        let mut raised = Vec::new();
        for detection in found {
            raised.extend(state.consider(detection, &Sender::Checker, journal)?);
        }
        Ok(raised)
    }

    /// A wave starts: the term agent answers as questions come in.
    pub fn open_wave(&self) {
        self.lock().closed = false;
    }

    /// The wave ended: the term agent stops waiting.
    pub fn close_wave(&self) {
        self.lock().closed = true;
        self.wake.notify_one();
    }

    pub fn wait(&self) -> Wait {
        let state = self.lock();
        if state.closed {
            return Wait::Closed;
        }
        if state.answer_calls >= MAX_ANSWER_CALLS || state.open.is_empty() {
            return Wait::Idle;
        }
        if state.open.len() >= QUESTIONS_PER_CALL {
            return Wait::Now;
        }
        let oldest = state.open.values().map(|question| question.since).min();
        match oldest.map(|since| since + QUESTION_WAIT) {
            Some(due) if due > Instant::now() => Wait::Until(due),
            _ => Wait::Now,
        }
    }

    pub fn open_count(&self) -> usize {
        self.lock().open.len()
    }

    /// The next call's questions, most rows first, then the longest
    /// waiting; `None` with nothing open or no calls left.
    pub fn take(&self) -> Option<Vec<Question>> {
        let mut state = self.lock();
        if state.answer_calls >= MAX_ANSWER_CALLS || state.open.is_empty() {
            return None;
        }
        let mut order: Vec<(Reverse<usize>, Instant, TermKey)> = state
            .open
            .values()
            .map(|question| {
                (
                    Reverse(question.rows.len()),
                    question.since,
                    question.key.clone(),
                )
            })
            .collect();
        order.sort_by_key(|(rows, since, _)| (*rows, *since));
        order.truncate(QUESTIONS_PER_CALL);
        Some(
            order
                .into_iter()
                .filter_map(|(_, _, key)| state.open.shift_remove(&key))
                .collect(),
        )
    }

    /// A call that never reached the model gives its questions back.
    pub fn put_back(&self, asked: Vec<Question>) {
        let mut state = self.lock();
        for question in asked {
            state.open.insert(question.key.clone(), question);
        }
    }

    /// Settle one call's questions by `answers` (`1`, `2`, … in the order
    /// they were asked; `None` for an answer that could not be read). A
    /// choice must be one of the question's renderings or the ledger's own,
    /// or `null` to keep the term; a question without a usable answer is
    /// asked once more, then left for review. The call counts either way.
    ///
    /// The decisions are journaled before anything changes: when that
    /// fails, nothing becomes visible and every question is open again.
    pub fn answered(
        &self,
        asked: Vec<Question>,
        answers: Option<&IndexMap<String, Option<String>>>,
        journal: Journal<'_>,
    ) -> io::Result<Vec<Answered>> {
        let mut guard = self.lock();
        let state = &mut *guard;
        let mut ledger = state.ledger.clone();
        let mut duplicates = Vec::new();
        let mut retry = Vec::new();
        let mut settled = Vec::new();
        for (index, question) in asked.iter().enumerate() {
            let choice = answers.and_then(|answers| answers.get(&(index + 1).to_string()));
            let decided = match choice {
                Some(None) => Some(None),
                Some(Some(text)) => {
                    let text = text.trim();
                    let own = ledger
                        .get(&question.key.0, &question.scope)
                        .map(|entry| entry.target().to_owned());
                    (question.renderings.contains_key(text) || own.as_deref() == Some(text))
                        .then(|| Some(text.to_owned()))
                }
                None => None,
            };
            let Some(rendering) = decided else {
                retry.push(index);
                continue;
            };
            for (source, answers) in &question.sources {
                let raw = match &rendering {
                    Some(chosen) => answers.get(chosen).cloned(),
                    None => Some(source.clone()),
                };
                if let Some(raw) = raw {
                    duplicates.push((source.clone(), question.kind.clone(), raw));
                }
            }
            let entry = ledger.decide(
                &question.term,
                rendering,
                &question.scope,
                LedgerOrigin::Answer,
            );
            settled.push((index, entry));
        }
        let entries: Vec<LedgerEntry> = settled.iter().map(|(_, entry)| entry.clone()).collect();
        if let Err(error) = journal(LedgerCall::Answer, &entries) {
            for question in asked {
                state.open.insert(question.key.clone(), question);
            }
            return Err(error);
        }
        state.answer_calls += 1;
        state.ledger = ledger;
        state.duplicates.extend(duplicates);
        let mut asked: Vec<Option<Question>> = asked.into_iter().map(Some).collect();
        for index in retry {
            let Some(mut question) = asked[index].take() else {
                continue;
            };
            question.attempts += 1;
            if question.attempts < QUESTION_ATTEMPTS {
                state.open.insert(question.key.clone(), question);
            } else {
                state.unanswered.push(question);
            }
        }
        state.refresh();
        Ok(settled
            .into_iter()
            .filter_map(|(index, entry)| {
                Some(Answered {
                    question: asked[index].take()?,
                    entry,
                })
            })
            .collect())
    }

    /// Decided duplicates: each protected source and kind of key, and the
    /// answer every such row gets.
    pub fn duplicates(&self) -> Vec<(String, String, String)> {
        self.lock().duplicates.clone()
    }

    /// Questions nobody answered, closed for this run: a note for every row
    /// of a duplicate or unresolved one, which review shows. A violation
    /// needs none; the glossary check reports the row.
    pub fn leftovers(&self) -> HashMap<(String, String), Vec<String>> {
        let mut guard = self.lock();
        let state = &mut *guard;
        let open: Vec<Question> = state.open.drain(..).map(|(_, question)| question).collect();
        state.unanswered.extend(open);
        let mut notes: HashMap<(String, String), Vec<String>> = HashMap::new();
        for question in &state.unanswered {
            if question.reason == Reason::Violation {
                continue;
            }
            let note = format!(
                "Inconsistent term: '{}' was translated as {}",
                question.term,
                question
                    .ranked()
                    .iter()
                    .map(|rendering| format!("'{rendering}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for row in &question.rows {
                notes.entry(row.clone()).or_default().push(note.clone());
            }
        }
        notes
    }
}
