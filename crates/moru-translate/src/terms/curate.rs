//! Settling a job's names: before a fresh job saves its glossary, mine what
//! its lines give names to and let the term model settle them, a chunk at a
//! time, each with the lines that mention it and what else tells which thing
//! it is ([`super::evidence`]). Then the model reads all of them over as one
//! table, and once more those that don't go together ([`super::table`]).
//!
//! A chunk whose answer cannot be read is asked again, at most twice, and
//! then skipped: its names are settled by the rows that define them. What is
//! accepted becomes the job's ledger, version 1: journaled first, then added
//! to the glossary the job saves, which its memory fingerprint is taken
//! from, and kept in the person's glossary as `extracted` rows.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use futures_util::stream::{FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use moru_core::archive;
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::miner::{
    DEFAULT_MIN_COUNT, PART_OF_NAMES, TermCandidate, clean_text, mine_candidates_controlled,
};
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{GlossaryStore, LangPair, TermOrigin, TermRule, vanilla};
use moru_core::placeholder;
use moru_core::quality;
use moru_core::scene::{SAID_BY, Scene};

use super::evidence::{Evidence, Mods};
use super::table::{self, Mark};
use super::{
    CHUNK_RETRIES, CHUNK_SIZE, LedgerEntry, LedgerOrigin, MAX_CANDIDATES, MessageKind, Recipient,
    Sender, TermLog, TermMessage, post,
};
use crate::brief::Brief;
use crate::budget::Role;
use crate::caller::Caller;
use crate::finish::ReviewDepth;
use crate::job::{
    JobControl, JobDir, JobError, JobState, LedgerCall, Pause, ReadNames, UsageTotals,
    source_digest, write_record,
};
use crate::lane::{EventSink, LaneEvent, LaneFile, Stage, TransportPolicy};
use crate::model::TranslationModel;
use crate::prompt::{self, Messages, Name, ParseError, Rendering, TermsAsk};
use crate::run::checkpoint_header;

/// A rendering no longer than a label rule's.
const MAX_RENDERING_CHARS: usize = 64;
const MAX_MEANING_CHARS: usize = 60;
/// Meanings one word is told apart by at most.
const MAX_MEANINGS: usize = 3;
/// Names one call reads over.
pub(crate) const ROWS_PER_TABLE: usize = 150;
/// Names at most that are asked about once more for what stands against them.
pub(crate) const MAX_MARKED: usize = 60;

/// What a curation uses besides the job and its unsaved glossary.
pub struct CurateRun<'a> {
    pub files: &'a [LaneFile],
    /// The job's scenes, for who says the lines that mention a name.
    pub scenes: &'a [Scene],
    pub brief: Option<&'a Brief>,
    /// The term model.
    pub model: &'a dyn TranslationModel,
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    /// Where the accepted terms are kept for the person's next jobs.
    pub store: Option<&'a GlossaryStore>,
    pub transport: TransportPolicy,
}

/// Ranked candidates in `entries` (`key, source`) that somebody mentions,
/// without the terms `known` already has. `None` when stopped.
pub fn mine<'a>(
    source_locale: &str,
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    known: &[TermRule],
    stop: impl FnMut() -> bool,
) -> Option<Vec<TermCandidate>> {
    candidates(source_locale, entries, known, false, stop)
}

/// [`mine`], and then the names that only stand `alone`: what a thing is
/// called is settled here and not in passing.
pub(crate) fn candidates<'a>(
    source_locale: &str,
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    known: &[TermRule],
    alone: bool,
    stop: impl FnMut() -> bool,
) -> Option<Vec<TermCandidate>> {
    let surfaces = known.iter().flat_map(|rule| {
        std::iter::once(rule.source.as_str()).chain(rule.aliases.iter().map(String::as_str))
    });
    let least = DEFAULT_MIN_COUNT;
    let mut mined = mine_candidates_controlled(entries, surfaces, None, least, alone, stop)?;
    let game = vanilla::game(source_locale);
    // German writes every noun with a capital.
    let capitals = !source_locale.starts_with("de");
    mined.retain(|candidate| {
        let one_word = !candidate.term.contains(' ');
        candidate.from_name_key
            || !one_word
            || capitals
                && !game
                    .as_ref()
                    .is_some_and(|game| game.uses(&candidate.term.to_lowercase()))
    });
    Some(mined)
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

/// The name in an answer, put in order; `None` for what no line could carry
/// and for one with a letter of a third language in it.
pub(super) fn name_in(pair: &LangPair, term: &str, answer: &str) -> Option<String> {
    let name = quality::tidied(pair, term, answer.trim().to_owned());
    rendering(&name).filter(|name| !quality::is_mixed(pair, term, name))
}

/// What one answer settles, by the number each candidate of the chunk had. An
/// answer that is no name is dropped, and with it its candidate; one equal to
/// the term keeps the term as it is.
pub fn accept(
    pair: &LangPair,
    chunk: &[&TermCandidate],
    decisions: &IndexMap<String, Vec<Rendering>>,
) -> Vec<LedgerEntry> {
    let mut accepted = Vec::new();
    for (index, candidate) in chunk.iter().enumerate() {
        let Some(answers) = decisions.get(&(index + 1).to_string()) else {
            continue;
        };
        let mut readings: Vec<(String, Option<String>)> = Vec::new();
        for answer in answers.iter().take(MAX_MEANINGS) {
            let Some(target) = name_in(pair, &candidate.term, &answer.to) else {
                continue;
            };
            if !readings.iter().any(|(known, _)| *known == target) {
                let meaning = answer.when.as_deref().map(|when| {
                    let when = when.split_whitespace().collect::<Vec<_>>().join(" ");
                    when.chars().take(MAX_MEANING_CHARS).collect()
                });
                readings.push((target, meaning));
            }
        }
        // One meaning needs no telling apart.
        let single = readings.len() == 1;
        for (target, meaning) in readings {
            let keep = target.to_lowercase() == candidate.term.to_lowercase();
            accepted.push(LedgerEntry {
                source: candidate.term.clone(),
                rendering: (!keep).then_some(target),
                key_scope: Vec::new(),
                note: meaning.filter(|_| !single),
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
    let target = &pair.target;
    let pending = run.files.iter().flat_map(|file| {
        file.source.iter().filter_map(|(key, text)| {
            let existing = file.existing.get(key).map(String::as_str);
            (classify_entry(target, key, text, existing) == EntryAction::Translate)
                .then_some((key.as_str(), text.as_str()))
        })
    });
    let mined = candidates(&pair.source, pending, base.rules(), true, || {
        control.is_stopping()
    });
    let Some(mut mined) = mined else {
        return Ok(None);
    };
    mined.truncate(MAX_CANDIDATES);
    let mods = mods(job, &run, &pair, &mined).await;
    let mut names: Vec<LedgerEntry> = Vec::new();
    mined.retain(|candidate| {
        let Some(called) = mods.called(candidate) else {
            return true;
        };
        names.push(LedgerEntry {
            source: candidate.term.clone(),
            rendering: (called != candidate.term).then_some(called),
            key_scope: Vec::new(),
            note: None,
            origin: LedgerOrigin::Curated,
            version: 1,
        });
        false
    });
    let families = by_family(&pair.source, mined.iter().collect());
    let places = families.iter().enumerate();
    let places = places.map(|(at, candidate)| (candidate.term.to_lowercase(), at));
    let places = places.collect();
    let settling = Settling {
        job,
        base,
        run: &run,
        pair: &pair,
        evidence: Evidence::new(
            run.files,
            &mined,
            mods,
            base.rules(),
            vanilla::game(&pair.source).as_deref(),
        ),
        families,
        places,
        names: &names,
        sent: &saved.sent,
        read: &saved.read,
    };
    let (outcome, usage) = settling.run(saved.kept).await;
    job.record.usage.add(&usage);
    // A ceiling moved during curation is the job's from now on.
    if let Some(limit) = run.control.concurrency() {
        job.record.options.max_concurrent = limit;
    }
    let kept = match outcome {
        Ok(mut kept) => {
            kept.extend(names);
            kept
        }
        Err(None) => return Ok(None),
        Err(Some(pause)) => {
            pause_job(job, pause, control, events)?;
            return Ok(None);
        }
    };
    job.checkpoint
        .record_ledger(&pair, LedgerCall::Curation, &kept)
        .map_err(io)?;
    if let Some(store) = run.store
        && let Err(error) = store.merge_extracted(
            &pair,
            // A word with two meanings has no one rendering to keep.
            kept.iter()
                .filter(|entry| entry.note.is_none())
                .map(|entry| (entry.source.as_str(), entry.target())),
        )
    {
        moru_core::warn!("keeping curated terms in the glossary: {error}");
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

/// What the mods the job translates say of the things in `mined`, and what
/// those of the pack that are among them are called.
async fn mods(job: &JobDir, run: &CurateRun<'_>, pair: &LangPair, mined: &[TermCandidate]) -> Mods {
    let root = Path::new(&job.record.modpack);
    let archives = run.files.iter();
    let archives = archives.filter_map(|file| Some(archive::split_member(&file.path)?.0));
    let archives: BTreeSet<PathBuf> = archives.map(|archive| root.join(archive)).collect();
    let jars = std::fs::read_dir(root.join("mods")).into_iter().flatten();
    let jars = jars.filter_map(|jar| Some(jar.ok()?.path()));
    let mut jars: Vec<PathBuf> = jars.filter(|jar| jar.is_file()).collect();
    jars.sort();
    if archives.is_empty() && jars.is_empty() {
        return Mods::default();
    }
    let wanted = mined.iter().map(|candidate| candidate.term.to_lowercase());
    let wanted: HashSet<String> = wanted.collect();
    let (control, pair) = (run.control.clone(), pair.clone());
    let archives = archives.into_iter().collect::<Vec<_>>();
    let read = move || Mods::read(&archives, &jars, &wanted, &pair, || control.is_stopping());
    tokio::task::spawn_blocking(read).await.unwrap_or_default()
}

/// The settling of one job's names.
struct Settling<'a> {
    job: &'a JobDir,
    base: &'a RunGlossary,
    run: &'a CurateRun<'a>,
    pair: &'a LangPair,
    evidence: Evidence<'a>,
    /// All candidates, those that share a word next to each other.
    families: Vec<&'a TermCandidate>,
    /// Where each of them is there, by its term in lower case.
    places: HashMap<String, usize>,
    /// The mods among the names, which nobody has to be asked about.
    names: &'a [LedgerEntry],
    /// Those an earlier run had an answer for, in lower case.
    sent: &'a HashSet<String>,
    /// What its readings of the settled names renamed, by what they asked.
    read: &'a HashMap<String, IndexMap<String, Rendering>>,
}

impl Settling<'_> {
    /// Settle the candidates in chunks, concurrently under the job's
    /// admission, each finished chunk journaled as it comes, and read all of
    /// them over, `kept` from an earlier run among them; with what the calls
    /// cost. `Err` when the job stopped first, with the pause of a provider
    /// out of capacity if that is why.
    async fn run(
        &self,
        mut kept: Vec<LedgerEntry>,
    ) -> (Result<Vec<LedgerEntry>, Option<Pause>>, UsageTotals) {
        let (job, run) = (self.job, self.run);
        let control = run.control;
        let options = &job.record.options;
        // Subscribed before it is read, so a change in between still arrives.
        let mut asked = control.watch_concurrency();
        let ceiling = asked.borrow_and_update().unwrap_or(options.max_concurrent);
        let caller = Caller::new(
            job,
            run.model,
            Role::Terms,
            control,
            run.events,
            &run.transport,
            ceiling,
        );
        let locale = &self.pair.target;
        let curator = Curator {
            settling: self,
            style: prompt::style_directives(locale, options.speech_level, options.term_style),
            brief: run.brief.map(Brief::text).unwrap_or_default(),
            speakers: speakers(run.files, run.scenes),
            settled: Mutex::new(
                kept.iter()
                    .chain(self.names)
                    .map(LedgerEntry::rule)
                    .collect(),
            ),
        };
        let open = self.families.iter().copied();
        let unsent: Vec<&TermCandidate> = open
            .filter(|candidate| !self.sent.contains(&candidate.term.to_lowercase()))
            .collect();
        let total = unsent.len();
        let mut done = 0;
        let stage = |done| {
            if total > 0 {
                (run.events)(&LaneEvent::Stage {
                    stage: Stage::Terms,
                    done,
                    total,
                });
            }
        };
        stage(0);
        let mut queue = unsent.chunks(CHUNK_SIZE);
        let mut running = FuturesUnordered::new();
        loop {
            while !control.is_stopping() && running.len() < caller.limiter.maximum() {
                let Some(chunk) = queue.next() else {
                    break;
                };
                running.push(curator.chunk(&caller, chunk));
            }
            let next = tokio::select! {
                next = running.next() => next,
                changed = asked.changed() => {
                    // The person moved the ceiling: the next calls follow it,
                    // and the record keeps it, as a lane's run does.
                    if changed.is_ok()
                        && let Some(limit) = *asked.borrow_and_update()
                    {
                        caller.limiter.set_maximum(limit);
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
            kept.extend(entries);
            done += sent;
            // The last step is reading them over.
            stage(done.min(total - 1));
        }
        drop(running);
        let mut seen = HashSet::new();
        kept.retain(|entry| seen.insert(entry.key()));
        // The quick preset takes the names as they were given.
        let quick = options.review == ReviewDepth::Flagged;
        let read =
            done == total && (quick || curator.read_over(&caller, &mut kept).await.is_some());
        if read {
            stage(total);
        }
        let usage = caller.usage();
        let pause = caller.pause();
        if pause.is_some() || !read {
            return (Err(pause), usage);
        }
        (Ok(kept), usage)
    }
}

/// `candidates` with those that share a word next to each other, so that one
/// call settles a family. The order is that of each family's first.
fn by_family<'c>(
    source_locale: &str,
    candidates: Vec<&'c TermCandidate>,
) -> Vec<&'c TermCandidate> {
    let game = vanilla::game(source_locale);
    let mut families: Vec<usize> = (0..candidates.len()).collect();
    let family = |families: &[usize], mut at: usize| {
        while families[at] != at {
            at = families[at];
        }
        at
    };
    let mut first: HashMap<String, usize> = HashMap::new();
    for (index, candidate) in candidates.iter().enumerate() {
        for word in candidate.term.split(' ') {
            let word = word.to_lowercase();
            // `Sword` or `of the` makes no family.
            if word.chars().count() < 4 || game.as_ref().is_some_and(|game| game.uses(&word)) {
                continue;
            }
            let other = *first.entry(word).or_insert(index);
            let (one, other) = (family(&families, index), family(&families, other));
            families[one.max(other)] = one.min(other);
        }
    }
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by_key(|&index| (family(&families, index), index));
    order.into_iter().map(|index| candidates[index]).collect()
}

/// The names settled before that no other thing may have, `(source, target)`.
/// Two things of one name are a riddle in an inventory. A mob shows which one
/// it is.
fn known<'b>(
    pair: &LangPair,
    base: &'b RunGlossary,
) -> impl Iterator<Item = (&'b str, &'b str)> + use<'b> {
    let game = vanilla::game(&pair.source);
    let rules = base.rules().iter().filter(move |rule| {
        let kind = game.as_ref().and_then(|game| game.kind(&rule.source));
        rule.origin != TermOrigin::Vanilla || matches!(kind, Some("item" | "block"))
    });
    rules.map(|rule| (rule.source.as_str(), rule.target.as_str()))
}

/// Who says a line, by what the line says, where a scene tells.
fn speakers(files: &[LaneFile], scenes: &[Scene]) -> HashMap<String, String> {
    let files: HashMap<&str, &LaneFile> = files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let mut speakers = HashMap::new();
    for scene in scenes {
        for (row, note) in scene.rows.iter().zip(&scene.notes) {
            if note.starts_with(SAID_BY)
                && let Some(text) = files
                    .get(row.file.as_str())
                    .and_then(|file| file.source.get(&row.key))
            {
                speakers.insert(clean_text(text), note.clone());
            }
        }
    }
    speakers
}

struct Curator<'a> {
    settling: &'a Settling<'a>,
    style: String,
    brief: String,
    speakers: HashMap<String, String>,
    /// What the chunks before settled, for the ones after them.
    settled: Mutex<Vec<TermRule>>,
}

impl Curator<'_> {
    /// One chunk: how many candidates it asked about and what they are called,
    /// or `None` when the job stopped before an answer came.
    async fn chunk(
        &self,
        caller: &Caller<'_>,
        chunk: &[&TermCandidate],
    ) -> Option<(usize, Vec<LedgerEntry>)> {
        let Settling { job, pair, .. } = self.settling;
        let listed = chunk.iter().enumerate();
        let listed = listed.map(|(at, candidate)| format!("{}. {}", at + 1, self.line(candidate)));
        let listed = listed.collect::<Vec<_>>().join("\n");
        let messages = self.asking(prompt::terms, chunk, &listed);
        let decisions = self.answer(caller, &messages, prompt::parse_decisions);
        let decisions = decisions.await?.unwrap_or_default();
        let entries = accept(pair, chunk, &decisions);
        let sent: Vec<String> = chunk.iter().map(|c| c.term.to_lowercase()).collect();
        // A full disk costs a resumed curation this chunk, never this one.
        let _ = job.checkpoint.record_curated(pair, &sent, &entries);
        for entry in &entries {
            let at = chunk.iter().position(|name| name.term == entry.source);
            let said = at.and_then(|at| decisions.get(&(at + 1).to_string()));
            let mut said = said.into_iter().flatten();
            let why = said.find(|said| said.to.trim() == entry.target() || entry.note.is_none());
            self.named(entry, None, why.and_then(|said| said.why.clone()));
        }
        self.settled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(entries.iter().map(LedgerEntry::rule));
        Some((chunk.len(), entries))
    }

    /// Tell the person what a thing is called.
    fn named(&self, entry: &LedgerEntry, before: Option<String>, why: Option<String>) {
        let term = entry.source.to_lowercase();
        let place = self.settling.places.get(&term);
        let rows = place.map_or(0, |&at| self.settling.families[at].count);
        (self.settling.run.events)(&LaneEvent::Named {
            source: entry.source.clone(),
            target: entry.target().to_owned(),
            before,
            why,
            rows,
        });
    }

    /// Give settled names the new ones that `names` has for their rows.
    fn rename(
        &self,
        entries: &mut [LedgerEntry],
        marks: &[Vec<Mark>],
        names: &IndexMap<String, Rendering>,
    ) {
        let (pair, base) = (self.settling.pair, self.settling.base);
        for renamed in table::renamed(pair, entries, marks, known(pair, base), names) {
            self.named(&entries[renamed.row], Some(renamed.before), renamed.why);
        }
        let mut settled = self.settled.lock().unwrap_or_else(|e| e.into_inner());
        let names = entries.iter().chain(self.settling.names);
        *settled = names.map(LedgerEntry::rule).collect();
    }

    /// A call about `names`, which `listed` has a row for each of.
    fn asking(
        &self,
        ask: fn(&TermsAsk<'_>) -> Messages,
        names: &[&TermCandidate],
        listed: &str,
    ) -> Messages {
        let Settling { pair, evidence, .. } = self.settling;
        ask(&TermsAsk {
            source: &pair.source,
            target: &pair.target,
            style: &self.style,
            brief: &self.brief,
            official: &evidence.official(names.iter().map(|name| name.term.as_str())),
            decided: &self.decided(names),
            candidates: listed,
        })
    }

    /// What `messages` are answered with, `None` within when no answer can be
    /// read; `None` when the job stopped first.
    async fn answer<T>(
        &self,
        caller: &Caller<'_>,
        messages: &Messages,
        read: fn(&str) -> Result<T, ParseError>,
    ) -> Option<Option<T>> {
        for _ in 0..=CHUNK_RETRIES {
            let Ok(answer) = caller.ask(messages).await? else {
                continue;
            };
            if let Ok(answer) = read(&answer) {
                return Some(Some(answer));
            }
        }
        Some(None)
    }

    /// The new names a call about the settled ones gives, by row number, or
    /// gave when the job was stopped behind it. What nobody can read an
    /// answer to stays as it is. `None` when the job stopped first.
    async fn new_names(
        &self,
        caller: &Caller<'_>,
        messages: &Messages,
    ) -> Option<IndexMap<String, Rendering>> {
        let Settling { job, pair, .. } = self.settling;
        let asked = source_digest(&messages.user);
        if let Some(names) = self.settling.read.get(&asked) {
            return Some(names.clone());
        }
        let names = self.answer(caller, messages, prompt::parse_changes).await?;
        let read = ReadNames {
            asked,
            names: names.unwrap_or_default(),
        };
        // As with a chunk: a full disk costs only a resumed curation.
        let _ = job.checkpoint.record_names_read(pair, &read);
        Some(read.names)
    }

    /// `Ember Core — item of ember, in 14 rows: "…" / "…" (said by Guide)`.
    fn line(&self, candidate: &TermCandidate) -> String {
        let line = self.settling.evidence.line(candidate);
        format!("{line}{}", self.said(candidate))
    }

    /// ` (said by Guide)` where somebody says a line that mentions it.
    fn said(&self, candidate: &TermCandidate) -> String {
        let mut lines = candidate.contexts.iter();
        let said = lines.find_map(|line| self.speakers.get(line));
        said.map_or_else(String::new, |said| format!(" ({said})"))
    }

    /// The candidate that `entry` settles.
    fn settles(&self, entry: &LedgerEntry) -> Option<&TermCandidate> {
        let at = self.settling.places.get(&entry.source.to_lowercase())?;
        Some(self.settling.families[*at])
    }

    /// The table with `rows` of `entries`, each with what is known of it.
    fn table(&self, entries: &[LedgerEntry], rows: &[usize], marks: &[Vec<Mark>]) -> String {
        let evidence = &self.settling.evidence;
        let lines = rows.iter().map(|&row| {
            let Some(name) = self.settles(&entries[row]) else {
                return table::line(row, entries, "", &marks[row], "");
            };
            // What is only a part of names has their list for its lines.
            let lines = match name.kind.as_deref() {
                Some(PART_OF_NAMES) => String::new(),
                _ => evidence.lines(name) + &self.said(name),
            };
            table::line(row, entries, &evidence.about(name), &marks[row], &lines)
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Have the settled names read over as one table and give those a new
    /// name that need one; then ask, side by side, about those that others
    /// still speak against. `None` when the job stopped first.
    async fn read_over(&self, caller: &Caller<'_>, entries: &mut [LedgerEntry]) -> Option<()> {
        let places = &self.settling.places;
        let place = |entry: &LedgerEntry| places.get(&entry.source.to_lowercase()).copied();
        entries.sort_by_key(|entry| place(entry).unwrap_or(usize::MAX));

        let marks = self.marks(entries);
        let calls = (0..entries.len()).collect::<Vec<_>>();
        let calls = calls.chunks(ROWS_PER_TABLE).map(|rows| {
            let names = rows.iter().filter_map(|&row| self.settles(&entries[row]));
            let names: Vec<&TermCandidate> = names.collect();
            let listed = self.table(entries, rows, &marks);
            self.asking(prompt::names_again, &names, &listed)
        });
        let calls: Vec<Messages> = calls.collect();
        let answers = calls.iter().map(|call| self.new_names(caller, call));
        for names in futures_util::future::join_all(answers).await {
            self.rename(entries, &marks, &names?);
        }

        let marks = self.marks(entries);
        let marked: Vec<usize> = (0..entries.len())
            .filter(|&row| !marks[row].is_empty())
            .take(MAX_MARKED)
            .collect();
        if marked.is_empty() {
            return Some(());
        }
        let names = marked.iter().filter_map(|&row| self.settles(&entries[row]));
        let names: Vec<&TermCandidate> = names.collect();
        let listed = format!(
            "What is marked here is still so. Put it right, unless it has to be so.\n{}",
            self.table(entries, &marked, &marks)
        );
        let messages = self.asking(prompt::names_again, &names, &listed);
        let names = self.new_names(caller, &messages).await?;
        self.rename(entries, &marks, &names);
        Some(())
    }

    /// What the names around them say against `entries`.
    fn marks(&self, entries: &[LedgerEntry]) -> Vec<Vec<Mark>> {
        let Settling {
            base,
            pair,
            families,
            ..
        } = self.settling;
        let parts: HashSet<&str> = families
            .iter()
            .filter(|candidate| candidate.kind.as_deref() == Some(PART_OF_NAMES))
            .map(|candidate| candidate.term.as_str())
            .collect();
        table::marks(
            &pair.target,
            entries,
            |source| parts.contains(source),
            known(pair, base),
        )
    }

    /// The names decided already that are part of a candidate or share a word
    /// with one.
    fn decided(&self, chunk: &[&TermCandidate]) -> String {
        let Settling { base, pair, .. } = self.settling;
        let game = vanilla::game(&pair.source);
        let game = game.as_ref();
        let terms = chunk.iter().enumerate();
        let terms = terms.map(|(at, candidate)| (at.to_string(), candidate.term.as_str()));
        let mut rules = base.index().select(terms);
        rules.retain(|rule| {
            rule.origin != TermOrigin::Vanilla
                || !game.is_some_and(|game| game.is_everyday(&rule.source))
        });
        let words: HashSet<String> = chunk
            .iter()
            .flat_map(|candidate| candidate.term.split(' '))
            .map(str::to_lowercase)
            .filter(|word| word.chars().count() > 3 && !game.is_some_and(|game| game.uses(word)))
            .collect();
        let asked: HashSet<String> = chunk.iter().map(|c| c.term.to_lowercase()).collect();
        let related = |rule: &&TermRule| {
            let mut own = rule.source.split(' ');
            !asked.contains(&rule.source.to_lowercase())
                && own.any(|word| words.contains(&word.to_lowercase()))
        };
        let settled = self.settled.lock().unwrap_or_else(|e| e.into_inner());
        let own = base.rules().iter();
        let own = own.filter(|rule| rule.origin != TermOrigin::Vanilla);
        let family = own.chain(settled.iter()).filter(related);
        rules.extend(family.take(CHUNK_SIZE).cloned());
        let names: Vec<Name<'_>> = rules
            .iter()
            .map(|rule| Name {
                rule,
                kind: (rule.origin == TermOrigin::Vanilla)
                    .then(|| game?.kind(&rule.source))
                    .flatten(),
                sure: !rule.hint,
            })
            .collect();
        prompt::names(&names)
    }
}
