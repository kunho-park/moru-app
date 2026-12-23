//! Curation, v1's glossary extraction: before a fresh job saves its
//! glossary, mine term candidates from the lines it still has to translate
//! and let the term model settle them, 50 at a time.
//!
//! Each chunk is one call of v1's `CurateGlossaryTerms` prompt. An answer
//! that breaks the schema is asked again with the errors as `feedback`, at
//! most twice; a chunk that still fails is skipped, as v1 skipped it. What
//! is accepted becomes the job's ledger, version 1: journaled first, then
//! added to the glossary the job saves, which its memory fingerprint is
//! taken from, and kept in the person's glossary as `extracted` rows.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use futures_util::stream::{FuturesUnordered, StreamExt};
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::miner::{DEFAULT_MIN_COUNT, TermCandidate, mine_candidates_controlled};
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{GlossaryStore, LangPair, TermRule};
use moru_core::placeholder;

use super::{
    CHUNK_RETRIES, CHUNK_SIZE, LedgerEntry, LedgerOrigin, MAX_CANDIDATES, MessageKind, Recipient,
    Sender, TermLog, TermMessage, post,
};
use crate::budget::{Role, RunModel};
use crate::job::{
    JobControl, JobDir, JobError, JobState, LedgerCall, Pause, UsageTotals, write_record,
};
use crate::lane::{EventSink, LaneEvent, LaneFile, TransportPolicy, glossary_section};
use crate::limiter::AdaptiveLimiter;
use crate::model::{self, TranslationModel};
use crate::prompt::{self, CurateInputs, CuratedRule, Tier};
use crate::run::checkpoint_header;
use crate::throttle::{self, Dropped};
use crate::translator::{CallError, classify};
use crate::warmup::{self, Warmup};

/// A rendering no longer than a label rule's.
const MAX_RENDERING_CHARS: usize = 64;
/// v1 sent back at most this much of an error as `feedback`.
const MAX_FEEDBACK_CHARS: usize = 2000;

/// What a curation uses besides the job and its unsaved glossary.
pub struct CurateRun<'a> {
    pub files: &'a [LaneFile],
    /// The term model.
    pub model: &'a dyn TranslationModel,
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    /// Where the accepted terms are kept for the person's next jobs.
    pub store: Option<&'a GlossaryStore>,
    pub transport: TransportPolicy,
}

/// Ranked candidates in `entries` (`key, source`), every one, without the
/// terms `known` already has. `None` when stopped.
pub fn mine<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    known: &[TermRule],
    stop: impl FnMut() -> bool,
) -> Option<Vec<TermCandidate>> {
    let surfaces = known.iter().flat_map(|rule| {
        std::iter::once(rule.source.as_str()).chain(rule.aliases.iter().map(String::as_str))
    });
    mine_candidates_controlled(entries, surfaces, None, DEFAULT_MIN_COUNT, stop)
}

/// A rendering one line can carry: one trimmed line of at most 64
/// characters without a placeholder.
pub fn rendering(answer: &str) -> Option<String> {
    let answer = answer.trim();
    let fits = !answer.is_empty()
        && answer.chars().count() <= MAX_RENDERING_CHARS
        && !answer.contains(char::is_control)
        && !placeholder::has_placeholder(answer);
    fits.then(|| answer.to_owned())
}

/// What one answer settles: a decision for each candidate of the chunk an
/// accepted rule names. A rule naming nothing the chunk sent, or with a
/// rendering no line could carry, is dropped; the first rule for a term
/// wins. A rendering equal to the term keeps the term as it is.
pub fn accept(chunk: &[&TermCandidate], rules: &[CuratedRule]) -> Vec<LedgerEntry> {
    let sent: HashMap<String, &TermCandidate> = chunk
        .iter()
        .map(|candidate| (candidate.term.to_lowercase(), *candidate))
        .collect();
    let mut decided = HashSet::new();
    let mut accepted = Vec::new();
    for rule in rules {
        let Some(target) = rendering(&rule.term_ko) else {
            continue;
        };
        for alias in &rule.aliases {
            let Some(candidate) = sent.get(&alias.trim().to_lowercase()) else {
                continue;
            };
            if !decided.insert(candidate.term.to_lowercase()) {
                continue;
            }
            let keep = target.to_lowercase() == candidate.term.to_lowercase();
            accepted.push(LedgerEntry {
                source: candidate.term.clone(),
                rendering: (!keep).then(|| target.clone()),
                key_scope: rule.key_scope.clone(),
                origin: LedgerOrigin::Curated,
                version: 1,
            });
        }
    }
    accepted
}

/// A finished curation: the ledger's version 1 and what this run paid.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Curation {
    pub entries: Vec<LedgerEntry>,
    pub usage: UsageTotals,
}

/// Curate a fresh job's candidates before its glossary is saved, and return
/// the ledger's version 1. The journal is started here and gets each
/// finished chunk, every call's usage and then the result, so a pause loses
/// only the calls in flight and a resumed curation pays for no chunk twice;
/// one that already finished is returned as it was. What the calls cost is
/// added to the record in memory either way. `Ok(None)` when the job
/// stopped first — for an exhausted provider, the job is paused here.
pub async fn curate_job(
    job: &mut JobDir,
    base: &RunGlossary,
    run: CurateRun<'_>,
) -> Result<Option<Curation>, JobError> {
    let pair = LangPair::new(&job.record.source, &job.record.target);
    let journal = job.checkpoint.path().to_owned();
    let io = |error| JobError::Io(journal.clone(), error);
    if !job.checkpoint.exists() {
        job.checkpoint
            .start(checkpoint_header(&job.record))
            .map_err(io)?;
        TermLog::start(&job.dir).map_err(io)?;
    }
    let saved = job.checkpoint.terms(&pair).map_err(io)?;
    if saved.curated {
        return Ok(Some(Curation {
            entries: saved
                .ledger
                .entries()
                .filter(|entry| entry.origin == LedgerOrigin::Curated)
                .cloned()
                .collect(),
            usage: UsageTotals::default(),
        }));
    }
    let events = run.events;
    let control = run.control;
    events(&LaneEvent::Preparing {
        phase: "terms",
        done: None,
        total: None,
    });
    let target = &pair.target;
    let pending = run.files.iter().flat_map(|file| {
        file.source.iter().filter_map(|(key, text)| {
            let existing = file.existing.get(key).map(String::as_str);
            (classify_entry(target, key, text, existing) == EntryAction::Translate)
                .then_some((key.as_str(), text.as_str()))
        })
    });
    let Some(mined) = mine(pending, base.rules(), || control.is_stopping()) else {
        return Ok(None);
    };
    let unsent: Vec<&TermCandidate> = mined
        .iter()
        .take(MAX_CANDIDATES)
        .filter(|candidate| !saved.sent.contains(&candidate.term.to_lowercase()))
        .collect();
    let mut kept = saved.kept;
    let (outcome, usage) = curate_chunks(job, base, &run, &pair, &unsent).await;
    job.record.usage.add(&usage);
    // A ceiling moved during curation is the job's from now on.
    if let Some(limit) = run.control.concurrency() {
        job.record.options.max_concurrent = limit;
    }
    match outcome {
        Ok(more) => kept.extend(more),
        Err(None) => return Ok(None),
        Err(Some(pause)) => {
            pause_job(job, pause, control, events)?;
            return Ok(None);
        }
    }
    let mut seen = HashSet::new();
    kept.retain(|entry| seen.insert(entry.key()));
    job.checkpoint
        .record_ledger(&pair, LedgerCall::Curation, &kept)
        .map_err(io)?;
    if let Some(store) = run.store
        && let Err(error) = store.merge_extracted(
            &pair,
            kept.iter()
                .map(|entry| (entry.source.as_str(), entry.target())),
        )
    {
        eprintln!("keeping curated terms in the glossary: {error}");
    }
    if !mined.is_empty() {
        let log = TermLog::open(&job.dir);
        post(
            Some(&log),
            &Mutex::new(log.next_id()),
            events,
            TermMessage {
                id: 0,
                at_ms: 0,
                from: Sender::Terms,
                to: Recipient::Channel,
                kind: MessageKind::Curated,
                reason: None,
                term: String::new(),
                renderings: None,
                decided: None,
                rows: kept.len(),
                ledger: 1,
            },
        );
    }
    Ok(Some(Curation {
        entries: kept,
        usage,
    }))
}

/// A provider out of capacity pauses the job resumably, as a lane would.
fn pause_job(
    job: &mut JobDir,
    pause: Pause,
    control: &JobControl,
    events: EventSink<'_>,
) -> Result<(), JobError> {
    let journal = job.checkpoint.path().to_owned();
    job.checkpoint
        .record_end(JobState::Paused.as_str(), Some(pause.reason.as_str()), None)
        .map_err(|error| JobError::Io(journal, error))?;
    job.record
        .ended(JobState::Paused, Some(pause.clone()), control.is_trying());
    job.save()?;
    events(&LaneEvent::Paused { pause });
    Ok(())
}

/// Curate `unsent` in chunks, concurrently under the job's admission, each
/// finished chunk journaled as it comes, with what the calls cost. `Err`
/// when the job stopped before every chunk finished, with the pause of a
/// provider out of capacity if that is why.
async fn curate_chunks(
    job: &JobDir,
    base: &RunGlossary,
    run: &CurateRun<'_>,
    pair: &LangPair,
    unsent: &[&TermCandidate],
) -> (Result<Vec<LedgerEntry>, Option<Pause>>, UsageTotals) {
    let control = run.control;
    let model_id = run.model.id();
    let options = &job.record.options;
    // Subscribed before it is read, so a change in between still arrives.
    let mut asked = control.watch_concurrency();
    let ceiling = asked.borrow_and_update().unwrap_or(options.max_concurrent);
    let start = match Tier::of_model(&model_id) {
        Tier::Local => run.transport.local_start,
        Tier::Default => ceiling,
    };
    let meter = control.meter();
    meter.attach(&job.checkpoint);
    let curator = Curator {
        model: RunModel::new(run.model, Role::Terms, control),
        warmup: Warmup::new(warmup::needed(&model_id)),
        model_id,
        session: &job.record.id,
        pair,
        base,
        control,
        limiter: AdaptiveLimiter::new(
            start,
            ceiling,
            run.transport.backoff_base,
            run.transport.backoff_max,
        ),
        policy: &run.transport,
        job,
        events: run.events,
        meter_start: meter.totals(),
        quota: Mutex::new(None),
    };
    let chunks: Vec<&[&TermCandidate]> = unsent.chunks(CHUNK_SIZE).collect();
    let total = chunks.len();
    let mut kept = Vec::new();
    let mut done = 0;
    (run.events)(&LaneEvent::Preparing {
        phase: "terms",
        done: Some(0),
        total: Some(total),
    });
    let mut queue = chunks.into_iter();
    let mut running = FuturesUnordered::new();
    loop {
        while !control.is_stopping() && running.len() < curator.limiter.maximum() {
            let Some(chunk) = queue.next() else {
                break;
            };
            running.push(curator.chunk(chunk));
        }
        let next = tokio::select! {
            next = running.next() => next,
            changed = asked.changed() => {
                // The person moved the ceiling: the next calls follow it,
                // and the record keeps it, as a lane's run does.
                if changed.is_ok()
                    && let Some(limit) = *asked.borrow_and_update()
                {
                    curator.limiter.set_maximum(limit);
                    let mut record = job.record.clone();
                    record.options.max_concurrent = limit;
                    let _ = write_record(&job.dir, &record);
                }
                continue;
            }
        };
        let Some(finished) = next else {
            break;
        };
        let Some((sent, entries)) = finished else {
            continue;
        };
        // A full disk costs a resumed curation this chunk, never this one.
        let _ = job.checkpoint.record_curated(pair, &sent, &entries);
        kept.extend(entries);
        done += 1;
        (run.events)(&LaneEvent::Preparing {
            phase: "terms",
            done: Some(done),
            total: Some(total),
        });
    }
    drop(running);
    let usage = curator.usage();
    let quota = curator
        .quota
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());
    if quota.is_some() || done < total {
        return (Err(quota), usage);
    }
    (Ok(kept), usage)
}

struct Curator<'a> {
    /// Metered: each call holds to the job's budget and is counted once.
    model: RunModel<'a>,
    model_id: String,
    session: &'a str,
    pair: &'a LangPair,
    base: &'a RunGlossary,
    control: &'a JobControl,
    limiter: AdaptiveLimiter,
    policy: &'a TransportPolicy,
    job: &'a JobDir,
    events: EventSink<'a>,
    /// The run's meter when curation started.
    meter_start: UsageTotals,
    /// The curation prompt's first call goes alone where the provider
    /// shares its cache only once it answered.
    warmup: Warmup,
    /// The provider said the account, or the budget, is out of capacity.
    quota: Mutex<Option<Pause>>,
}

impl Curator<'_> {
    /// What curation's calls used so far.
    fn usage(&self) -> UsageTotals {
        self.control.meter().totals().since(&self.meter_start)
    }

    /// One chunk: the candidates it sent (lowercased) and what it kept, or
    /// `None` when the job stopped before an answer came.
    async fn chunk(&self, chunk: &[&TermCandidate]) -> Option<(Vec<String>, Vec<LedgerEntry>)> {
        let sent: Vec<String> = chunk.iter().map(|c| c.term.to_lowercase()).collect();
        let candidates = chunk
            .iter()
            .map(|candidate| candidate.as_line())
            .collect::<Vec<_>>()
            .join("\n");
        // v1 filtered the glossary by the candidates themselves, keyed by
        // their position.
        let texts = chunk
            .iter()
            .enumerate()
            .map(|(i, candidate)| (i.to_string(), candidate.term.as_str()));
        let existing = glossary_section(self.base.index().select(texts), Vec::new());
        let mut feedback = String::new();
        let (mut tries, mut passed) = (0, self.limiter.passed());
        while tries <= CHUNK_RETRIES {
            tries += 1;
            if self.control.is_stopping() {
                return None;
            }
            let mut permit = tokio::select! {
                permit = self.limiter.acquire() => permit,
                () = self.control.stopped() => return None,
            };
            if self.control.is_stopping() {
                return None;
            }
            // Warming the provider's cache, the first chunk goes alone.
            let _lead = tokio::select! {
                lead = self.warmup.enter() => lead,
                () = self.control.stopped() => return None,
            };
            if self.control.is_stopping() {
                return None;
            }
            let messages = prompt::curate(&CurateInputs {
                candidates: &candidates,
                existing_glossary: &existing,
                target_lang: &self.pair.target,
                feedback: &feedback,
            });
            let answer = loop {
                let answer = tokio::select! {
                    biased;
                    () = self.control.cancelled() => Err(CallError::Aborted),
                    answer = self.call(&messages) => answer,
                };
                let Err(CallError::Transport {
                    rate_limited: true,
                    retry_after_ms,
                    ..
                }) = answer
                else {
                    break answer;
                };
                let next = throttle::readmit(
                    &self.limiter,
                    permit,
                    retry_after_ms,
                    self.policy,
                    self.control,
                    self.events,
                );
                match next.await {
                    Ok(next) => permit = next,
                    Err(pause) => {
                        if let Some(pause) = pause {
                            self.stop_for(pause);
                        }
                        return None;
                    }
                }
            };
            drop(permit);
            match answer {
                Ok(text) => match prompt::parse_term_rules(&text) {
                    Ok(rules) => return Some((sent, accept(chunk, &rules))),
                    Err(error) => feedback = cut(&error.message),
                },
                Err(CallError::Quota(pause)) => {
                    self.stop_for(pause.without_body());
                    return None;
                }
                Err(CallError::Aborted) => return None,
                Err(CallError::Transport { reached, .. }) => {
                    let dropped =
                        throttle::dropped(&self.limiter, &mut passed, reached, self.policy);
                    let delay = match dropped {
                        Dropped::Alone(delay) => delay,
                        Dropped::WithTheRest(delay) => {
                            tries -= 1;
                            delay
                        }
                        Dropped::Pause(pause) => {
                            self.stop_for(pause);
                            return None;
                        }
                    };
                    tokio::select! {
                        () = tokio::time::sleep(delay) => {}
                        () = self.control.stopped() => return None,
                    }
                }
                // v1 sent any failure back as feedback.
                Err(CallError::Output(message)) => feedback = cut(&message),
            }
        }
        Some((sent, Vec::new()))
    }

    /// The first pause stands: it is why the rest never went out.
    fn stop_for(&self, pause: Pause) {
        let mut quota = self.quota.lock().unwrap_or_else(|e| e.into_inner());
        quota.get_or_insert(pause);
        self.control.stop_for_provider();
    }

    async fn call(&self, messages: &prompt::Messages) -> Result<String, CallError> {
        let request = model::request(&self.model_id, messages, self.session);
        let message = self.model.get().complete(&request).await;
        self.warmup.open();
        // The meter journaled the call's attempts; show curation's total.
        (self.events)(&LaneEvent::Usage {
            usage: self.usage(),
        });
        for switch in self.model.get().take_switches() {
            let _ = self.job.checkpoint.record_switch(&switch);
            (self.events)(&LaneEvent::ModelSwitched { switch });
        }
        if matches!(
            message.stop_reason,
            moru_llm::StopReason::Error | moru_llm::StopReason::Aborted
        ) {
            return Err(classify(&message));
        }
        if self.limiter.record_success() {
            (self.events)(&throttle::shown(&self.limiter));
        }
        Ok(message.text())
    }
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_FEEDBACK_CHARS).collect()
}
