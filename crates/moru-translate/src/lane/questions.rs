//! The lane's side of the term desk: the questions its batches raise, the
//! term agent that answers them while the waves run, and the reconcile pass
//! that brings the rows in line with the final ledger.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io;
use std::sync::Mutex;

use indexmap::IndexMap;
use moru_core::quality::{Mention, mention, says};

use super::waves::{At, Layout};
use super::{Bindings, Lane, LaneEvent, Prepared, Wave};
use crate::answer;
use crate::budget::{Role, RunModel};
use crate::graph::TranslationGraph;
use crate::job::{LedgerCall, Pause, PauseReason};
use crate::model::{self, TranslationModel};
use crate::prompt::{self, Messages, QuestionsAsk};
use crate::terms::desk::{Question, Raised, Row, Wait, kind_of};
use crate::terms::{
    self, LedgerEntry, MAX_RECONCILE_ROWS, MessageKind, Recipient, Sender, TermLog, TermMessage,
};
use crate::throttle::{self, Dropped};
use crate::translator::{CallError, classify};

impl<'a> Lane<'a> {
    /// Answer term questions with `model` (the translation model when
    /// `None`) and keep the conversation in `log`.
    pub fn with_terms(
        mut self,
        model: Option<&'a dyn TranslationModel>,
        log: Option<&'a TermLog>,
    ) -> Self {
        self.term_model = model.map(|model| RunModel::new(model, Role::Terms, self.control));
        self.term_log = log;
        self.next_message = Mutex::new(log.map_or(1, TermLog::next_id));
        self
    }

    fn questions_on(&self) -> bool {
        self.config.options.term_questions
    }

    pub(super) fn post(&self, message: TermMessage) -> TermMessage {
        terms::post(self.term_log, &self.next_message, self.events, message)
    }

    /// Before the waves: the journal's ledger, and with questions on, the
    /// candidates they watch and what a resumed run's rows already show.
    /// `None` when stopped.
    pub(super) fn prepare_terms(&self, prepared: &[Prepared<'_>]) -> Option<()> {
        let saved = self
            .resume
            .map(|state| state.terms(self.pair()))
            .unwrap_or_default();
        self.desk.restore(saved.ledger, saved.answer_calls);
        if !self.questions_on() {
            return Some(());
        }
        let known = self
            .terms
            .known(self.pair())
            .map_or(&[][..], |index| index.rules());
        // A resumed run's rows count: nobody may have asked about them yet.
        let rows = prepared.iter().flat_map(|file| {
            file.to_translate
                .keys()
                .chain(file.translated.keys())
                .map(move |key| (key.as_str(), file.source[key].as_str()))
        });
        let mined = terms::curate::mine(&self.pair().source, rows, known, self.probe("graph"))?;
        self.desk.watch(&mined);
        for (index, file) in prepared.iter().enumerate() {
            let rows: Vec<Row<'_>> = file
                .translated
                .iter()
                .map(|(key, text)| {
                    let protected = &file.protected[key];
                    Row {
                        file: file.rel,
                        key,
                        source: &file.source[key],
                        protected: &protected.protected,
                        // A journaled row kept no protected answer; one
                        // without placeholders reads the same either way.
                        raw: if protected.placeholders.is_empty() {
                            text.as_str()
                        } else {
                            ""
                        },
                        output: text,
                    }
                })
                .collect();
            let batch = u64::MAX - index as u64;
            // Counting rows decides nothing, so nothing is journaled here.
            let counted = self.desk.observe(
                &rows,
                &Sender::Checker,
                batch,
                0,
                self.pair(),
                &|key, term| self.base_reading(key, term),
                false,
                &|_, _| Ok(()),
            );
            debug_assert!(counted.is_ok_and(|raised| raised.is_empty()));
            if self.stopping() {
                return None;
            }
        }
        Some(())
    }

    /// The person's glossary's winning rule for `term` as a whole at `key`,
    /// as `(target, key_scope)`: the same per-key selection prompts use.
    fn base_reading(&self, key: &str, term: &str) -> Option<(String, Vec<String>)> {
        let rule = crate::sources::covering_rule(self.terms.index(self.pair())?, key, term)?;
        Some((rule.target, rule.key_scope))
    }

    /// A row the person's own rule covers with another rendering than
    /// `target` keeps that rule's rendering.
    fn ruled_otherwise(&self, key: &str, term: &str, target: &str) -> bool {
        self.terms
            .index(self.pair())
            .is_some_and(|index| crate::sources::ruled_otherwise(index, key, term, target))
    }

    /// Read a finished batch's rows (`key`, the model's protected answer)
    /// for questions; `seen` is the ledger version its prompt carried.
    pub(super) fn observe(
        &self,
        file: &Prepared<'_>,
        answered: &[(String, String)],
        request: Option<u64>,
        seen: u64,
    ) {
        if !self.questions_on() || answered.is_empty() {
            return;
        }
        let rows: Vec<Row<'_>> = answered
            .iter()
            .filter_map(|(key, raw)| {
                Some(Row {
                    file: file.rel,
                    key,
                    source: &file.source[key],
                    protected: &file.protected[key].protected,
                    raw,
                    output: file.translated.get(key)?,
                })
            })
            .collect();
        let from = match request {
            Some(request_id) => Sender::Lane {
                request_id,
                file: file.rel.to_owned(),
            },
            None => Sender::Checker,
        };
        let raised = self.desk.observe(
            &rows,
            &from,
            request.unwrap_or(0),
            seen,
            self.pair(),
            &|key, term| self.base_reading(key, term),
            true,
            &|call, entries| self.record_ledger(call, entries),
        );
        self.raise(raised);
    }

    /// The job's journal gets a ledger change before anyone is told.
    fn record_ledger(&self, call: LedgerCall, entries: &[LedgerEntry]) -> io::Result<()> {
        match self.checkpoint {
            Some(checkpoint) => checkpoint.record_ledger(self.pair(), call, entries),
            None => Ok(()),
        }
    }

    /// The journal could not be written: stop resumably, as a provider out
    /// of capacity stops the job, with nothing unrecorded announced.
    pub(super) fn journal_failed(&self, error: &io::Error) {
        self.interrupt(Pause {
            reason: PauseReason::Journal,
            resume_at_ms: None,
            detail: error.to_string(),
        });
    }

    /// Announce raised questions and the ones the person's glossary settled
    /// (already journaled); a journal that failed stops the run.
    fn raise(&self, raised: io::Result<Vec<Raised>>) {
        let raised = match raised {
            Ok(raised) => raised,
            Err(error) => {
                self.journal_failed(&error);
                return;
            }
        };
        for raised in raised {
            match raised {
                Raised::Opened(question) => {
                    let ledger = self.desk.view().version;
                    self.post(question_message(&question, ledger));
                }
                Raised::Settled(question, entry) => {
                    self.post(question_message(&question, entry.version - 1));
                    self.post(answer_message(&question, &entry));
                }
            }
        }
        if self.desk.open_count() >= terms::QUESTIONS_PER_CALL {
            self.desk.wake.notify_one();
        }
    }

    /// After the waves: what no question has asked yet.
    pub(super) fn sweep(&self) {
        if self.questions_on() {
            let raised = self
                .desk
                .sweep(&|call, entries| self.record_ledger(call, entries));
            self.raise(raised);
        }
    }

    /// Run `wave` with the term agent answering beside it.
    pub(super) async fn with_desk(&self, wave: impl Future<Output = ()>) {
        if !self.questions_on() {
            wave.await;
            return;
        }
        self.desk.open_wave();
        let wave = async {
            wave.await;
            self.desk.close_wave();
        };
        tokio::join!(wave, self.term_agent());
    }

    /// Answer when 20 questions are open or the oldest has waited 30 s.
    async fn term_agent(&self) {
        loop {
            if self.stopping() {
                return;
            }
            match self.desk.wait() {
                Wait::Closed => return,
                Wait::Now => {
                    self.answer_call().await;
                }
                Wait::Until(due) => {
                    tokio::select! {
                        () = self.desk.wake.notified() => {}
                        () = tokio::time::sleep_until(due) => {}
                        () = self.control.stopped() => return,
                    }
                }
                Wait::Idle => {
                    tokio::select! {
                        () = self.desk.wake.notified() => {}
                        () = self.control.stopped() => return,
                    }
                }
            }
        }
    }

    /// A wave ended: answer what is open, as far as the calls allow.
    pub(super) async fn answer_open(&self) {
        if !self.questions_on() {
            return;
        }
        while !self.stopping() && self.desk.open_count() > 0 {
            if !self.answer_call().await {
                break;
            }
        }
    }

    /// One answer call. `false` when no call was made: nothing open, no
    /// calls left, or the job stopping.
    async fn answer_call(&self) -> bool {
        let Some(asked) = self.desk.take() else {
            return false;
        };
        let ledger = self.desk.view();
        let terms: Vec<(&str, &str)> = asked
            .iter()
            .map(|question| {
                let key = question.rows.first().map_or("", |(_, key)| key.as_str());
                (key, question.term.as_str())
            })
            .collect();
        let (decided, _) = self
            .names_for(&terms, &Bindings::default(), &ledger)
            .unwrap_or_default();
        let messages = prompt::questions(&QuestionsAsk {
            source: &self.pair().source,
            target: &self.pair().target,
            decided: &decided,
            questions: &listed(&asked),
        });
        let mut permit = tokio::select! {
            permit = self.limiter.acquire() => permit,
            () = self.control.stopped() => {
                self.desk.put_back(asked);
                return false;
            }
        };
        if self.stopping() {
            self.desk.put_back(asked);
            return false;
        }
        let mut passed = self.limiter.passed();
        let reply = loop {
            let reply = tokio::select! {
                biased;
                () = self.control.cancelled() => Err(CallError::Aborted),
                reply = self.term_call(&messages) => reply,
            };
            let next = match reply {
                Err(CallError::Transport {
                    rate_limited: true,
                    retry_after_ms,
                    ..
                }) => self.readmit(permit, retry_after_ms).await,
                Err(CallError::Transport { reached, .. }) => {
                    drop(permit);
                    let policy = &self.config.transport;
                    match throttle::dropped(&self.limiter, &mut passed, reached, policy) {
                        Dropped::WithTheRest(delay) => tokio::select! {
                            permit = self.limiter.acquire_after(delay) => Some(permit),
                            () = self.control.stopped() => None,
                        },
                        // It still counts toward the cap, so a provider that
                        // keeps failing cannot keep the run asking.
                        Dropped::Alone(delay) => {
                            tokio::select! {
                                () = tokio::time::sleep(delay) => {}
                                () = self.control.stopped() => {}
                            }
                            break None;
                        }
                        Dropped::Pause(pause) => {
                            self.interrupt(pause);
                            None
                        }
                    }
                }
                Err(CallError::Quota(_) | CallError::Aborted) => None,
                Err(CallError::Output(_)) => break None,
                Ok(text) => break Some(text),
            };
            match next {
                Some(next) => permit = next,
                None => {
                    self.desk.put_back(asked);
                    return false;
                }
            }
        };
        let answers = reply.and_then(|text| prompt::parse_decisions(&text).ok());
        let whys: HashMap<String, String> = asked
            .iter()
            .enumerate()
            .filter_map(|(at, question)| {
                let said = answers.as_ref()?.get(&(at + 1).to_string())?;
                Some((question.term.clone(), said.first()?.why.clone()?))
            })
            .collect();
        // `None` keeps the source text.
        let answers: Option<IndexMap<String, Option<String>>> = answers.map(|answers| {
            let chosen = answers.into_iter();
            chosen
                .map(|(id, renderings)| (id, renderings.into_iter().next().map(|one| one.to)))
                .collect()
        });
        // Durable before anyone is told; a failed write leaves the questions
        // open and nothing new visible.
        let settled = match self
            .desk
            .answered(asked, answers.as_ref(), &|call, entries| {
                self.record_ledger(call, entries)
            }) {
            Ok(settled) => settled,
            Err(error) => {
                self.journal_failed(&error);
                return false;
            }
        };
        for done in &settled {
            self.post(answer_message(&done.question, &done.entry));
            let target = done.entry.target();
            let used = done.question.ranked().first().map(ToString::to_string);
            self.emit(LaneEvent::Named {
                source: done.question.term.clone(),
                target: target.to_owned(),
                before: used.filter(|used| used != target),
                why: whys.get(&done.question.term).cloned(),
                rows: done.question.rows.len(),
            });
        }
        !self.stopping()
    }

    async fn term_call(&self, messages: &Messages) -> Result<String, CallError> {
        let model = self.term_model.as_ref().unwrap_or(&self.model).get();
        let request = model::request(&model.id(), messages, &self.config.session);
        let message = model.complete(&request).await;
        self.called(&message);
        if matches!(
            message.stop_reason,
            moru_llm::StopReason::Error | moru_llm::StopReason::Aborted
        ) {
            return Err(classify(&message));
        }
        Ok(message.text())
    }

    // --- reconcile ------------------------------------------------------------------

    /// Bring the rows in line with the final ledger, once: every row of a
    /// decided duplicate gets the decided answer, checked again by the
    /// validation after; rows whose source holds a decided term and whose
    /// answer lacks its rendering go back to the model with the decision in
    /// their glossary, at most [`MAX_RECONCILE_ROWS`] of them.
    pub(super) async fn reconcile(
        &self,
        prepared: &mut [Prepared<'_>],
        layout: &Layout<'_>,
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
    ) {
        // A decision covers its kind of key only: the effect `Wither` keeps
        // its own answer when the entity's is decided.
        let duplicates: HashMap<(String, String), String> = self
            .desk
            .duplicates()
            .into_iter()
            .map(|(source, kind, raw)| ((source, kind), raw))
            .collect();
        if !duplicates.is_empty() {
            for file in prepared.iter_mut() {
                tokio::task::yield_now().await;
                if self.stopping() {
                    return;
                }
                let mut changed = Vec::new();
                for (key, text) in &file.translated {
                    let (row, protected) = (file.row(key), &file.protected[key]);
                    // A name is no text of several lines.
                    if row.count() > 1 {
                        continue;
                    }
                    let slot = (protected.protected.clone(), kind_of(key));
                    let Some(raw) = duplicates.get(&slot) else {
                        continue;
                    };
                    let labels = &bindings.labels;
                    let Ok(restored) = answer::finished(self.pair(), labels, row, protected, raw)
                    else {
                        continue;
                    };
                    let term = moru_core::glossary::miner::clean_text(row.source);
                    if self.ruled_otherwise(key, &term, &restored) {
                        continue;
                    }
                    if restored != *text {
                        changed.extend(row.journaled(&restored));
                    }
                }
                // Journaled first: a row the journal never got stays as it was.
                if let Some(checkpoint) = self.checkpoint
                    && let Err(error) = checkpoint.record_batch(file.rel, &changed, false)
                {
                    self.journal_failed(&error);
                    return;
                }
                for (key, _, restored) in changed {
                    file.translated.insert(key, restored);
                }
            }
        }
        let ledger = self.desk.view();
        if ledger.is_empty() {
            return;
        }
        // A row's own names as the ledger has them now, all in its answer?
        let agrees = |file: &Prepared<'_>, key: &str| {
            let source = &file.source[key];
            let decided = ledger.select([(key, source)], || false).unwrap_or_default();
            let Some(text) = file.translated.get(key).filter(|_| !decided.is_empty()) else {
                return true;
            };
            let seen = moru_core::glossary::miner::clean_text(source);
            decided.iter().all(|rule| {
                mention(&self.pair().source, &seen, rule) != Some(Mention::Firm)
                    || decided
                        .iter()
                        .filter(|other| other.source.eq_ignore_ascii_case(&rule.source))
                        .any(|other| says(&self.pair().target, text, &other.target))
                    || self.ruled_otherwise(key, &rule.source, &rule.target)
            })
        };
        let mut again = HashSet::new();
        let mut before: Vec<(usize, String, String)> = Vec::new();
        for (index, file) in prepared.iter_mut().enumerate() {
            tokio::task::yield_now().await;
            let differ: Vec<String> = file
                .translated
                .keys()
                .take_while(|_| !self.stopping())
                .filter(|key| !agrees(file, key))
                .take(MAX_RECONCILE_ROWS - before.len())
                .cloned()
                .collect();
            for key in differ {
                let Some(row) = file.source.get_index_of(&key) else {
                    continue;
                };
                let Some(text) = file.translated.shift_remove(&key) else {
                    continue;
                };
                file.to_translate
                    .insert(key.clone(), file.protected[&key].protected.clone());
                again.insert(At { file: index, row });
                before.push((index, key, text));
            }
        }
        if again.is_empty() {
            return;
        }
        // Sent once. An answer that still lacks a decided rendering, or none
        // at all, leaves the row as it was; the checks report it.
        self.wave(
            prepared,
            Wave::Reconcile,
            Some(&again),
            layout,
            graph,
            bindings,
        )
        .await;
        let mut kept: IndexMap<usize, Vec<(String, String, String)>> = IndexMap::new();
        for (index, key, text) in before {
            let file = &mut prepared[index];
            if file.translated.contains_key(&key) && agrees(file, &key) {
                continue;
            }
            // A failed second try is no failure: the row keeps its answer.
            file.to_translate.shift_remove(&key);
            file.entries.retain(|entry| entry.key != key);
            kept.entry(index)
                .or_default()
                .extend(file.row(&key).journaled(&text));
            file.translated.insert(key, text);
        }
        for (index, rows) in kept {
            if let Some(checkpoint) = self.checkpoint
                && let Err(error) = checkpoint.record_batch(prepared[index].rel, &rows, false)
            {
                self.journal_failed(&error);
            }
        }
    }

    /// Questions nobody answered become warnings on their rows.
    pub(super) fn leave_notes(&self, prepared: &mut [Prepared<'_>]) {
        let mut notes = self.desk.leftovers();
        if notes.is_empty() {
            return;
        }
        for file in prepared.iter_mut() {
            let keys: Vec<(String, String)> = notes
                .keys()
                .filter(|(rel, _)| *rel == file.rel)
                .cloned()
                .collect();
            for slot in keys {
                if let Some(list) = notes.remove(&slot) {
                    file.notes.entry(slot.1).or_default().extend(list);
                }
            }
        }
    }
}

fn question_message(question: &Question, ledger: u64) -> TermMessage {
    TermMessage {
        id: 0,
        at_ms: 0,
        from: question.from.clone(),
        to: Recipient::Terms,
        kind: MessageKind::Question,
        reason: Some(question.reason),
        term: question.term.clone(),
        renderings: Some(question.ranked()),
        decided: None,
        rows: question.rows.len(),
        ledger,
    }
}

fn answer_message(question: &Question, entry: &LedgerEntry) -> TermMessage {
    TermMessage {
        id: 0,
        at_ms: 0,
        from: Sender::Terms,
        to: match &question.from {
            Sender::Lane { request_id, .. } => Recipient::Lane {
                request_id: *request_id,
            },
            _ => Recipient::Channel,
        },
        kind: MessageKind::Answer,
        reason: Some(question.reason),
        term: question.term.clone(),
        renderings: None,
        decided: Some(entry.rendering.clone()),
        rows: question.rows.len(),
        ledger: entry.version,
    }
}

/// The questions as the term agent reads them, a numbered line each. A text
/// is quoted, so whatever is in it stays data.
fn listed(asked: &[Question]) -> String {
    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    let mut lines = String::new();
    for (index, question) in asked.iter().enumerate() {
        let renderings: Vec<String> = question.ranked().iter().map(|text| quoted(text)).collect();
        let _ = write!(
            lines,
            "{}. {} — so far {}",
            index + 1,
            quoted(&question.term),
            renderings.join(" / ")
        );
        for example in &question.examples {
            let _ = write!(lines, "; {}", quoted(example));
        }
        lines.push('\n');
    }
    lines
}
