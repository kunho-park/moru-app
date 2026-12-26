//! The part of a run after its translators: reviewers read the whole result
//! scene by scene, what they find is settled without asking anyone, and what
//! still breaks a rule is translated again. A row nothing could settle keeps
//! its source text.
//!
//! 1. Reviewers read, many calls at once, whole scenes in each ([`plan`]),
//!    and answer only for the lines they change ([`prompts`]).
//! 2. What a thing is called is decided once for every line: the merge model
//!    chooses where reviewers, or the rows, call it by several names
//!    ([`names`]). The decision is one of the job's ledger.
//! 3. Rules decide what of the corrections is taken ([`settle`]); the
//!    reviewers' model translates the rest again, with the reason, at most
//!    [`settle::ROUNDS`] times.
//! 4. All of it becomes one batch of the job's review history
//!    ([`crate::review`]), the reviewers' own: the rows a run left stay as
//!    they are, and the batch can be undone.
//!
//! Every answer is journaled as it comes ([`pass`]). A run that stops for any
//! reason, or is killed, goes on from there; what was answered is never
//! asked again. Once the job's cap is reached nothing more is asked, but the
//! job still comes to its end with what it has.

mod agreed;
mod calls;
mod names;
pub(crate) mod pass;
pub(crate) mod plan;
mod prompts;
mod settle;
mod sheet;
mod tone;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, MutexGuard};

use futures_util::stream::{FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use moru_core::glossary::miner::clean_text;
use moru_core::glossary::{GlossaryStore, LangPair, TermOrigin, TermRule};
use moru_core::quality::{Flaw, FlawKind, says};
use moru_core::scene::Scene;
use serde::{Deserialize, Serialize};

use crate::budget::Role;
use crate::job::{
    CheckpointState, JobControl, JobDir, JobError, Pause, PauseReason, UsageTotals, now_ms,
};
use crate::lane::{
    EntryResult, EntryStatus, EventSink, LaneEvent, LaneOutcome, ReplySample, RequestSample, Stage,
    Stats, Stop, TransportPolicy, WorkerStage, cut, note_of,
};
use crate::model::{BoxFuture, TranslationModel};
use crate::prompt::{self, Ask, Passage, Rendering, style_directives};
use crate::review::storage::{BaseFiles, Edit, Journal, Reviewers, Snapshot};
use crate::review::together::Names;
use crate::review::{FindingCategory, ReviewError};
use crate::sources::{StaticTerms, TermSource, TmMemory};
use crate::terms::{
    LedgerEntry, MessageKind, Reason, Recipient, Sender, TermLog, TermMessage, post,
};
use crate::texts::Texts;
use agreed::Agreed;
use calls::{Asked, Call, Calls, NoAnswer, Over, glimpse};
use names::{Book, Question, Renamed, Renames, Wanted};
pub use pass::Declined;
use pass::{Found, Pass, PassRecord, ReadRows, Redone, Renaming, seen};
use plan::{Line, Part, Reading};
use prompts::Frame;
use settle::{Change, Desk, ROUNDS, Refused, Settled};
use sheet::{Sheet, Thing};
use tone::Voices;

const QUALITY_FILE: &str = "quality.json";
/// Names one call of the merge model settles.
const NAMES_PER_CALL: usize = 40;
const SAMPLES: usize = 3;

/// How much of a finished translation reviewers read again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDepth {
    /// Nothing; jobs from before there was a choice.
    #[default]
    Off,
    /// Rows a check flagged.
    Flagged,
    /// Every sentence, and names a check flagged.
    Full,
}

impl ReviewDepth {
    pub fn is_off(&self) -> bool {
        *self == ReviewDepth::Off
    }

    pub fn parse(value: &str) -> Option<ReviewDepth> {
        serde_json::from_value(value.into()).ok()
    }
}

/// What became of a job's rows, for the person and for moru.gg.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quality {
    /// Rows of the result, and how many of them a reviewer read.
    pub rows: usize,
    pub read: usize,
    /// Rows the review was to read and did not: the job's cap was reached,
    /// or no usable answer came for them.
    #[serde(default)]
    pub unread: usize,
    /// Rows changed after the first translation, by why.
    pub corrected: BTreeMap<FindingCategory, usize>,
    /// Rows translated again because a check or a reviewer refused them.
    pub redone: usize,
    /// Things that got another name in some line, so that every line calls
    /// them the same.
    #[serde(default)]
    pub names: usize,
    /// Rows that keep their source text.
    pub kept_source: usize,
    /// What checks still find in the result.
    pub open: BTreeMap<FlawKind, usize>,
    /// What reviewers asked for and did not get.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declined: Vec<Declined>,
}

impl Quality {
    pub fn load(job: &JobDir) -> Result<Option<Quality>, JobError> {
        let path = job.dir.join(QUALITY_FILE);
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
        let path = job.dir.join(QUALITY_FILE);
        let text = serde_json::to_vec_pretty(self).expect("quality serializes");
        crate::job::write_atomic(&path, &text).map_err(|error| JobError::Io(path, error))
    }
}

/// What the end of a run works with.
pub(crate) struct Finishing<'a> {
    pub job: &'a JobDir,
    pub texts: &'a Texts<'a>,
    /// Every row of `texts`, in scenes.
    pub scenes: &'a [Scene],
    /// The pack's brief, as every translator got it.
    pub brief: Option<String>,
    pub terms: &'a dyn TermSource,
    pub memory: Option<&'a TmMemory>,
    pub store: Option<&'a GlossaryStore>,
    pub reviewer: &'a dyn TranslationModel,
    pub merger: &'a dyn TranslationModel,
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    pub transport: &'a TransportPolicy,
    /// The run's last request number.
    pub requests: &'a AtomicU64,
    /// The run's meter when it started.
    pub before: UsageTotals,
}

/// Which reviewing a run goes on with.
pub(crate) enum Review {
    /// None: the job asks for none, or its last one is over and only what
    /// comes after it is left.
    None(Option<Pass>),
    Continue(Pass),
    New(Pass),
}

impl Review {
    /// `translated`: this run had something to translate, so there may be
    /// rows no review has seen. `again`: the person wants everything read
    /// once more.
    pub fn of(depth: ReviewDepth, state: CheckpointState, translated: bool, again: bool) -> Review {
        let CheckpointState {
            pass, completed, ..
        } = state;
        let new = |whole, earlier| {
            let id = format!("{:x}", now_ms());
            Review::New(Pass::begun(&id, whole, again, earlier))
        };
        match pass {
            pass if depth.is_off() => Review::None(pass),
            Some(pass) if !pass.over => Review::Continue(pass),
            Some(pass) if !again && !translated => match pass.unread {
                0 => Review::None(Some(pass)),
                // It could not read everything, and now reads the rest.
                _ => new(pass.whole, Some(pass)),
            },
            earlier => new(again || (completed && !translated), earlier),
        }
    }
}

fn job_error(job: &JobDir, error: ReviewError) -> JobError {
    match error {
        ReviewError::Job(error) => error,
        error => JobError::Corrupt(job.dir.clone(), error.to_string()),
    }
}

/// A scene's rows that the job has: their places in the sheet and in the
/// scene.
struct Placed {
    scene: usize,
    rows: Vec<(usize, usize)>,
}

impl Finishing<'_> {
    /// Review `outcome`, the run's finished translation, and bring the job to
    /// its end. The rows returned are what it delivers.
    pub async fn run(self, outcome: LaneOutcome, review: Review) -> Result<LaneOutcome, JobError> {
        let record = &self.job.record;
        let failed = |error| job_error(self.job, error);
        let Snapshot { files, journal, .. } = Snapshot::load(self.job).map_err(failed)?;
        let pair = LangPair::new(&record.source, &record.target);
        let (mut pass, fresh) = match review {
            Review::None(pass) => return self.conclude(outcome, &files, &pair, pass.as_ref()),
            Review::Continue(pass) => (pass, false),
            Review::New(pass) => (pass, true),
        };
        if journal.has_pass(&pass.id) {
            // It was settled before the run stopped.
            let outcome = self.conclude(outcome, &files, &pair, Some(&pass))?;
            self.over(&mut pass)?;
            return Ok(outcome);
        }
        if fresh {
            let begun = PassRecord::Begun {
                id: &pass.id,
                whole: pass.whole,
                again: pass.again,
            };
            self.journal(&begun)?;
        }
        (self.events)(&LaneEvent::Preparing {
            phase: "review",
            done: None,
            total: None,
        });
        tokio::task::yield_now().await;

        let calls = Calls::new(
            self.control,
            self.events,
            &self.job.checkpoint,
            self.transport,
            &record.id,
            self.requests,
            self.before,
            self.control
                .concurrency()
                .unwrap_or(record.options.max_concurrent),
            &self.reviewer.id(),
        );
        let state = journal.replay().map_err(failed)?;
        let kept = |source: &str, text: &str| {
            self.memory
                .is_some_and(|memory| memory.is_reviewed(&pair, source, text))
        };
        let map = record.options.map;
        let sheet = Sheet::new(&pair, self.texts, &files, &state, map, pass.whole, kept);
        let together = Names::of(&files, &state);
        let ledger = self.job.ledger()?;
        let labels = self.job.label_rules()?;
        let glossary = self.terms.index(&pair);
        let mut agreed = Agreed::new(&record.source, glossary, ledger, labels);
        let book = Book::read(&sheet, |row| sheet.rows[row].delivered());
        agreed.name(book.rules(&sheet, &agreed.covered()));
        let options = &record.options;
        let style = style_directives(&record.target, options.speech_level, options.term_style);
        let frame = Frame::new(
            &self.reviewer.id(),
            &record.source,
            &record.target,
            &style,
            self.brief.as_deref(),
        );
        let placed = placed(self.scenes, &sheet);
        let voices = Voices::of(&sheet, self.scenes, &placed);
        let work = Work {
            run: &self,
            sheet: &sheet,
            placed: &placed,
            frame: &frame,
            calls: &calls,
            reviewer: Asked::new(self.reviewer, Role::Review, self.control),
            pass: Mutex::new(pass),
            uneven: sheet
                .uneven(|row| sheet.rows[row].delivered())
                .into_iter()
                .collect(),
            strays: voices.strays(&pair.target, |row| sheet.rows[row].delivered()),
            voices,
            shown: Mutex::default(),
        };

        // The person may move the ceiling at any time.
        let mut moved = self.control.watch_concurrency();
        let ceiling = async {
            while moved.changed().await.is_ok() {
                if let Some(limit) = *moved.borrow_and_update() {
                    calls.limiter.set_maximum(limit);
                }
            }
            std::future::pending::<()>().await;
        };
        let settled = {
            let steps = work.steps(&mut agreed, &book, &together);
            tokio::select! {
                settled = steps => settled?,
                () = ceiling => unreachable!("a pending future never resolves"),
            }
        };
        let mut pass = work.pass.into_inner().unwrap_or_else(|e| e.into_inner());
        let Some(mut settled) = settled else {
            let stop = self.stopped(&calls);
            drop(sheet);
            return self.interrupted(outcome, &files, stop);
        };

        self.journal(&PassRecord::Settled {
            unread: pass.unread,
            named: pass.named,
            declined: &settled.declined,
        })?;
        pass.declined.append(&mut settled.declined);
        // The settled rows go into the history at once or not at all.
        let edits: Vec<Edit> = settled
            .changes
            .iter()
            .flat_map(|(&row, change)| sheet.rows[row].edits(change))
            .collect();
        drop(sheet);
        drop(state);
        if !edits.is_empty() {
            let by = Reviewers {
                model: self.reviewer.id(),
                pass: pass.id.clone(),
            };
            let mut journal = journal;
            journal.commit(edits, Some(by)).map_err(failed)?;
        }
        let outcome = self.conclude(outcome, &files, &pair, Some(&pass))?;
        self.over(&mut pass)?;
        Ok(outcome)
    }

    fn journal(&self, step: &PassRecord<'_>) -> Result<(), JobError> {
        self.job
            .checkpoint
            .record_pass(step)
            .map_err(|error| JobError::Io(self.job.checkpoint.path().to_owned(), error))
    }

    fn over(&self, pass: &mut Pass) -> Result<(), JobError> {
        if !pass.over {
            self.journal(&PassRecord::Over { id: &pass.id })?;
            pass.over = true;
        }
        Ok(())
    }

    /// Why the review ended early.
    fn stopped(&self, calls: &Calls<'_>) -> Stop {
        if self.control.is_cancelled() {
            return Stop::Cancelled;
        }
        let pause = match calls.ended() {
            Some(Over::Paused(pause)) => pause,
            _ => Pause {
                reason: PauseReason::User,
                resume_at_ms: None,
                detail: String::new(),
            },
        };
        (self.events)(&LaneEvent::Paused {
            pause: pause.clone(),
        });
        Stop::Paused(pause)
    }

    /// The rows as they are delivered now, their corrections included.
    fn delivered(&self, files: &BaseFiles) -> Result<Vec<EntryResult>, JobError> {
        let failed = |error| job_error(self.job, error);
        let journal = Journal::load(self.job, &self.job.record).map_err(failed)?;
        let state = journal.replay().map_err(failed)?;
        let mut entries = Vec::new();
        for file in self.texts.rows {
            let Some(rows) = files.get(&file.path) else {
                continue;
            };
            for key in file.source.keys() {
                let Some(base) = rows.get(key) else {
                    continue;
                };
                let current = state.current(&file.path, key, base);
                entries.push(EntryResult {
                    file: file.path.clone(),
                    key: key.clone(),
                    source_text: base.source.clone(),
                    translated_text: current.translated.map(|text| text.into_owned()),
                    status: current.status,
                    errors: current.errors.into_owned(),
                });
            }
        }
        Ok(entries)
    }

    fn outcome(&self, outcome: LaneOutcome, entries: Vec<EntryResult>, stop: Stop) -> LaneOutcome {
        let stats = Stats {
            usage: outcome.stats.usage,
            duration_seconds: outcome.stats.duration_seconds,
            ..Stats::of(
                &entries,
                outcome.stats.total_files,
                self.job.record.options.left_out.lines,
                UsageTotals::default(),
                std::time::Instant::now(),
            )
        };
        LaneOutcome {
            entries,
            stats,
            stop,
        }
    }

    /// The review stopped before its end: the translation stands as it is.
    fn interrupted(
        &self,
        outcome: LaneOutcome,
        files: &BaseFiles,
        stop: Stop,
    ) -> Result<LaneOutcome, JobError> {
        let entries = self.delivered(files)?;
        Ok(self.outcome(outcome, entries, stop))
    }

    /// Say what became of the rows and remember them for the next job.
    fn conclude(
        &self,
        outcome: LaneOutcome,
        files: &BaseFiles,
        pair: &LangPair,
        pass: Option<&Pass>,
    ) -> Result<LaneOutcome, JobError> {
        let entries = self.delivered(files)?;
        let failed = |error| job_error(self.job, error);
        let journal = Journal::load(self.job, &self.job.record).map_err(failed)?;
        let state = journal.replay().map_err(failed)?;
        let mut quality = Quality {
            unread: pass.map_or(0, |pass| pass.unread),
            names: pass.map_or(0, |pass| pass.named_before + pass.named),
            declined: pass.map_or_else(Vec::new, |pass| pass.declined.clone()),
            ..Quality::default()
        };
        // What a reviewer objected to is not remembered as read over.
        let declined = pass.map_or(&[][..], |pass| &pass.declined);
        let objected: HashSet<(&str, &str)> = declined
            .iter()
            .map(|declined| (declined.file.as_str(), declined.key.as_str()))
            .collect();
        let unnamed = declined.iter().filter_map(|declined| {
            let name = declined.name.as_deref()?;
            Some(TermRule::new(name, &declined.wanted, TermOrigin::Extracted))
        });
        let unnamed = StaticTerms::new(unnamed.collect());
        let mut agreed = Agreed::new(
            &self.job.record.source,
            self.terms.index(pair),
            self.job.ledger()?,
            self.job.label_rules()?,
        );
        let sheet = Sheet::new(
            pair,
            self.texts,
            files,
            &state,
            self.job.record.options.map,
            true,
            |_, _| false,
        );
        let redone: HashSet<usize> = pass
            .into_iter()
            .flat_map(|pass| &pass.redone)
            .filter(|(_, row)| row.text.is_some())
            .filter_map(|(_, row)| sheet.find(&row.file, &row.key))
            .collect();
        let redone = redone.into_iter().map(|row| sheet.rows[row].at.count());
        quality.redone = redone.sum();
        let book = Book::read(&sheet, |row| sheet.rows[row].delivered());
        agreed.name(book.rules(&sheet, &agreed.covered()));
        let delivered = |row: usize| sheet.rows[row].delivered();
        let voices = Voices::of(&sheet, self.scenes, &placed(self.scenes, &sheet));
        let apart = [
            (FlawKind::Uneven, sheet.uneven(delivered).len()),
            (
                FlawKind::Register,
                voices.strays(&pair.target, delivered).len(),
            ),
        ];
        quality
            .open
            .extend(apart.into_iter().filter(|(_, rows)| *rows > 0));
        let mut read_over: Vec<(&str, &str, &str)> = Vec::new();
        let mut corrected: Vec<(&str, &str, &str)> = Vec::new();
        for (at, row) in sheet.rows.iter().enumerate() {
            if !row.is_work() {
                continue;
            }
            let (source, count) = (row.at.source, row.at.count());
            quality.rows += count;
            let read = pass.is_some_and(|pass| pass.knows(row.at.file, row.at.key));
            quality.read += if read { count } else { 0 };
            for &category in &row.corrected {
                *quality.corrected.entry(category).or_default() += 1;
            }
            let Some(text) = row.delivered() else {
                quality.kept_source += count;
                continue;
            };
            let flaws = sheet.flaws(at, &agreed, text);
            let kinds: BTreeSet<FlawKind> = flaws.into_iter().map(|flaw| flaw.kind).collect();
            for kind in kinds {
                *quality.open.entry(kind).or_default() += 1;
            }
            // What a person wrote is theirs, and what came from elsewhere is
            // remembered there.
            let objected = objected.contains(&(row.at.file, row.at.key))
                || !unnamed.select([(row.at.key, source)]).is_empty();
            if read && !row.settled && !objected {
                read_over.push((row.at.key, source, text));
            } else if !row.corrected.is_empty() {
                corrected.push((row.at.key, source, text));
            }
        }
        if let Some(memory) = self.memory
            && let Err(error) = memory
                .remember(pair, corrected.into_iter())
                .and_then(|_| memory.remember_reviewed(pair, read_over.into_iter()))
        {
            moru_core::warn!("saving translation memory: {error}");
        }
        quality.save(self.job)?;
        Ok(self.outcome(outcome, entries, Stop::Completed))
    }
}

fn placed(scenes: &[Scene], sheet: &Sheet<'_>) -> Vec<Placed> {
    scenes
        .iter()
        .enumerate()
        .filter_map(|(scene, of)| {
            let rows: Vec<(usize, usize)> = of
                .rows
                .iter()
                .enumerate()
                .filter_map(|(at, row)| Some((sheet.find(&row.file, &row.key)?, at)))
                .collect();
            (!rows.is_empty()).then_some(Placed { scene, rows })
        })
        .collect()
}

/// A review under way.
struct Work<'w, 'a> {
    run: &'w Finishing<'a>,
    sheet: &'w Sheet<'w>,
    placed: &'w [Placed],
    frame: &'w Frame<'w>,
    calls: &'w Calls<'w>,
    reviewer: Asked<'w>,
    pass: Mutex<Pass>,
    /// Rows that say what others do in another way.
    uneven: HashMap<usize, Flaw>,
    voices: Voices,
    /// Rows that talk another way than the rest of their voice, and how.
    strays: HashMap<usize, String>,
    /// The new texts a person was told of, by row.
    shown: Mutex<HashMap<usize, String>>,
}

/// A call ready to go out, with the rows it asks about and their numbers.
struct Prepared<'c> {
    call: Call<'c>,
    asked: Vec<usize>,
    ids: Vec<String>,
}

/// How a row stands that a call asks about, as a model sees it.
struct Standing {
    now: Option<String>,
    wrong: Vec<String>,
}

/// How far the scenes are read.
struct Scenes {
    /// Rows still to read, by scene.
    left: HashMap<usize, usize>,
    total: usize,
}

impl Work<'_, '_> {
    fn pass(&self) -> MutexGuard<'_, Pass> {
        self.pass.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, event: LaneEvent) {
        (self.run.events)(&event);
    }

    /// Whether the run stops here, and not only the asking: with the budget
    /// spent, the review still comes to its end.
    fn stops(&self) -> bool {
        self.run.control.is_stopping() || matches!(self.calls.ended(), Some(Over::Paused(_)))
    }

    /// Everything up to the settled rows. `None` when the run stopped first.
    async fn steps(
        &self,
        agreed: &mut Agreed<'_>,
        book: &Book,
        together: &Names,
    ) -> Result<Option<Settled>, JobError> {
        let known = self.pass().all_read;
        let unread = match known {
            Some(unread) => unread,
            None => self.read(agreed, book, together).await,
        };
        if self.stops() {
            return Ok(None);
        }
        if known.is_none() && !self.calls.is_closed() {
            self.run.journal(&PassRecord::AllRead { unread })?;
            self.pass().all_read = Some(unread);
        }
        self.settle_names(agreed, book, together).await?;
        if self.stops() {
            return Ok(None);
        }
        let locale = &self.sheet.pair.source;
        let renames = Renames::new(locale, self.renamed(agreed, book));
        let desk = Desk {
            sheet: self.sheet,
            agreed,
            book,
            renames: &renames,
            together,
            voices: &self.voices,
        };
        for round in 1..=ROUNDS {
            self.redo(&desk, round).await;
            if self.stops() {
                return Ok(None);
            }
        }
        let mut settled = desk.close(&self.pass());
        settled.declined = desk.declined(&self.pass(), &settled);
        let text = |row: usize| settled.text(self.sheet, row);
        let unmet = names::unmet(self.sheet, book, desk.agreed, &self.pass().names, text);
        settled.declined.extend(unmet);
        let mut named = HashSet::new();
        for (&row, change) in &settled.changes {
            let row = &self.sheet.rows[row];
            let things = renames.in_line(row.at.key, row.at.source).into_iter();
            named.extend(
                things
                    .filter(|thing| {
                        let has = |text: &str| says(&self.sheet.pair.target, text, &thing.to);
                        has(&change.text) && !row.delivered().is_some_and(has)
                    })
                    .map(|thing| (thing.name.as_str(), thing.scope.as_slice())),
            );
        }
        let named = named.len();
        for (&row, change) in &settled.changes {
            self.show(row, change.clone());
        }
        let mut pass = self.pass();
        (pass.unread, pass.named) = (unread, named);
        Ok(Some(settled))
    }

    /// Tell the person about a changed row, once for each text it gets.
    fn show(&self, index: usize, change: Change) {
        let row = &self.sheet.rows[index];
        {
            let mut shown = self.shown.lock().unwrap_or_else(|e| e.into_inner());
            if shown.get(&index) == Some(&change.text) {
                return;
            }
            shown.insert(index, change.text.clone());
        }
        self.emit(LaneEvent::Corrected {
            file: row.at.file.to_owned(),
            key: row.at.key.to_owned(),
            source: row.at.source.to_owned(),
            before: row.delivered().map(str::to_owned),
            after: change.text,
            category: change.category,
            reason: change.reason,
        });
    }

    // --- reading ----------------------------------------------------------------------

    /// What the checks say of a row as it is, for the reviewer who reads it.
    fn doubts(&self, agreed: &Agreed<'_>, at: usize) -> Vec<String> {
        let row = &self.sheet.rows[at];
        let Some(text) = row.text.as_deref().filter(|text| !text.is_empty()) else {
            return Vec::new();
        };
        if row.delivered().is_some() {
            let mut said = self.sheet.judge(at, agreed, text).messages();
            said.extend(self.uneven.get(&at).map(Flaw::to_string));
            said.extend(self.strays.get(&at).cloned());
            said.extend(self.sheet.left_out(at, agreed, text));
            return said;
        }
        match self.sheet.finished(at, agreed, text) {
            Ok(text) => match self.sheet.judge(at, agreed, &text).messages() {
                said if said.is_empty() => row.errors.to_vec(),
                said => said,
            },
            Err(why) => why,
        }
    }

    /// The rows reviewers are to read, scene by scene.
    fn lines(&self, agreed: &Agreed<'_>) -> Vec<Vec<Line>> {
        let depth = self.run.job.record.options.review;
        let again = self.pass().again;
        self.placed
            .iter()
            .map(|placed| {
                let rows = || placed.rows.iter().map(|&(row, _)| row);
                let fresh = |row: usize| {
                    let row = &self.sheet.rows[row];
                    row.open && (again || row.corrected.is_empty())
                };
                let sentences = depth == ReviewDepth::Full
                    && rows().any(|row| fresh(row) && self.sheet.rows[row].name.is_none());
                rows()
                    .map(|index| {
                        let row = &self.sheet.rows[index];
                        let read = if !fresh(index) {
                            Reading::Shown
                        } else if sentences {
                            Reading::Scene
                        } else if row.delivered().is_none()
                            || row.status == EntryStatus::Warning
                            || !self.doubts(agreed, index).is_empty()
                        {
                            Reading::Alone
                        } else {
                            Reading::Shown
                        };
                        Line {
                            bytes: row.at.source.len() + row.text.as_deref().map_or(0, str::len),
                            read,
                        }
                    })
                    .collect()
            })
            .collect()
    }

    fn seen(&self, row: usize) -> String {
        let row = &self.sheet.rows[row];
        seen(row.at.source, row.text.as_deref().unwrap_or_default())
    }

    fn is_read(&self, pass: &Pass, row: usize) -> bool {
        let found = &self.sheet.rows[row];
        pass.has_read(found.at.file, found.at.key, &self.seen(row))
    }

    /// How many rows of its file a row of a scene is.
    fn count(&self, scene: usize, at: usize) -> usize {
        self.sheet.rows[self.placed[scene].rows[at].0].at.count()
    }

    /// Have every scene read that is not yet; how many rows were not in the
    /// end.
    async fn read(&self, agreed: &Agreed<'_>, book: &Book, together: &Names) -> usize {
        let mut calls = plan::calls(self.lines(agreed));
        let mut scenes = Scenes {
            left: HashMap::new(),
            total: 0,
        };
        {
            let pass = self.pass();
            for call in &mut calls {
                for part in call.iter_mut() {
                    let left = scenes.left.entry(part.scene).or_insert(0);
                    for (at, asked) in &mut part.rows {
                        if *asked && self.is_read(&pass, self.placed[part.scene].rows[*at].0) {
                            *asked = false;
                        }
                        if *asked {
                            *left += self.count(part.scene, *at);
                        }
                    }
                }
                call.retain(|part| part.rows.iter().any(|(_, asked)| *asked));
            }
        }
        calls.retain(|call| !call.is_empty());
        scenes.total = scenes.left.len();
        scenes.left.retain(|_, left| *left > 0);
        let progress = |scenes: &Scenes| {
            self.emit(LaneEvent::Stage {
                stage: Stage::Review,
                done: scenes.total - scenes.left.len(),
                total: scenes.total,
            });
        };
        if scenes.total == 0 {
            return 0;
        }
        progress(&scenes);

        let none = Renames::default();
        let desk = Desk {
            sheet: self.sheet,
            agreed,
            book,
            renames: &none,
            together,
            voices: &self.voices,
        };
        let desk = &desk;
        let mut queue = calls.into_iter();
        let mut running = FuturesUnordered::new();
        loop {
            while !self.calls.is_closed() && running.len() < self.calls.limiter.maximum() {
                let Some(call) = queue.next() else {
                    break;
                };
                running.push(self.read_call(desk, call));
            }
            let Some(read) = running.next().await else {
                break;
            };
            for (scene, rows) in read {
                if let Some(left) = scenes.left.get_mut(&scene) {
                    *left = left.saturating_sub(rows);
                    if *left == 0 {
                        scenes.left.remove(&scene);
                    }
                }
            }
            progress(&scenes);
        }
        scenes.left.values().sum()
    }

    /// A call over the lines of `parts` as it is sent and shown. `state` says
    /// how a row stands that is asked for, `text` what another one is
    /// translated as.
    fn call<'t>(
        &'t self,
        stage: WorkerStage,
        agreed: &Agreed<'_>,
        parts: &[Part],
        state: impl Fn(usize) -> Standing,
        text: impl Fn(usize) -> Option<&'t str>,
    ) -> Prepared<'t> {
        let mut asked: Vec<usize> = Vec::new();
        let mut ids: Vec<String> = Vec::new();
        let mut number = 0;
        let (mut now, mut wrong) = (IndexMap::new(), IndexMap::new());
        let mut ask = Ask::default();
        for part in parts {
            let placed = &self.placed[part.scene];
            let scene = &self.run.scenes[placed.scene];
            let lines = part.rows.iter().map(|&(at, wanted)| {
                let (index, in_scene) = placed.rows[at];
                let row = &self.sheet.rows[index];
                if !wanted {
                    return match text(index) {
                        Some(text) => prompt::Line::Settled {
                            source: cut(row.at.source),
                            translated: cut(text),
                        },
                        None => prompt::Line::Elsewhere {
                            source: cut(row.at.source),
                        },
                    };
                }
                number += 1;
                let id = number.to_string();
                let standing = state(index);
                now.extend(standing.now.map(|now| (id.clone(), now)));
                if !standing.wrong.is_empty() {
                    wrong.insert(id.clone(), standing.wrong);
                }
                asked.push(index);
                ids.push(id.clone());
                let shielded = row.at.shield();
                let note = scene.notes.get(in_scene).map_or("", String::as_str);
                prompt::Line::Row(prompt::Row {
                    id,
                    key: row.at.key.to_owned(),
                    note: note_of(self.sheet.pair, note, &shielded),
                    text: shielded.protected.trim().to_owned(),
                })
            });
            ask.passages.push(Passage {
                heading: scene.about.clone(),
                lines: lines.collect(),
            });
        }
        let rows = || asked.iter().map(|&row| &self.sheet.rows[row]);
        let texts: Vec<(&str, &str)> = rows().map(|row| (row.at.key, row.at.source)).collect();
        ask.names = prompt::names_in(&self.sheet.pair.source, &agreed.rules(&texts), &texts);
        let mut files: IndexMap<&str, usize> = IndexMap::new();
        for row in rows() {
            *files.entry(row.at.file).or_default() += 1;
        }
        let call = Call {
            stage,
            file: files
                .into_iter()
                .max_by_key(|(_, rows)| *rows)
                .map_or("", |(file, _)| file),
            rows: asked.len(),
            samples: rows()
                .take(SAMPLES)
                .map(|row| RequestSample {
                    key: glimpse(row.at.key),
                    source: glimpse(row.at.source),
                })
                .collect(),
            messages: match stage {
                WorkerStage::Redo => self.frame.redo(&ask, &now, &wrong),
                _ => self.frame.review(&ask, &now, &wrong),
            },
        };
        Prepared { call, asked, ids }
    }

    /// One call of the reading, journaled as soon as its answer is there:
    /// how many rows of which scenes were read. An answer nobody can use is
    /// asked for in halves.
    fn read_call<'f>(
        &'f self,
        desk: &'f Desk<'f, 'f>,
        parts: Vec<Part>,
    ) -> BoxFuture<'f, Vec<(usize, usize)>> {
        Box::pin(async move {
            let Prepared { call, asked, ids } = self.call(
                WorkerStage::Review,
                desk.agreed,
                &parts,
                |row| {
                    let text = self.sheet.rows[row].text.as_deref();
                    Standing {
                        now: text
                            .filter(|text| !text.is_empty())
                            .map(|text| self.sheet.shown(row, text)),
                        wrong: self.doubts(desk.agreed, row),
                    }
                },
                |row| self.sheet.rows[row].delivered(),
            );
            let answer = self.calls.ask(&self.reviewer, call, |text| {
                let (lines, names) = prompts::read_review(text, &ids)?;
                let shown = lines
                    .iter()
                    .map(|line| (asked[line.at], line.text.as_str()));
                let samples = self.replies(desk.agreed, shown);
                Ok(((lines, names), samples))
            });
            let (lines, names) = match answer.await {
                Ok(answer) => answer,
                Err(NoAnswer::Unsent) => return Vec::new(),
                Err(NoAnswer::Unusable(_)) => {
                    let calls = plan::smaller(parts).into_iter();
                    let calls = calls.map(|call| self.read_call(desk, call));
                    return futures_util::future::join_all(calls).await.concat();
                }
            };
            let mut rows = ReadRows::new();
            for &index in &asked {
                let row = &self.sheet.rows[index];
                rows.entry(row.at.file.to_owned())
                    .or_default()
                    .insert(row.at.key.to_owned(), self.seen(index));
            }
            let found: Vec<Found> = lines
                .into_iter()
                .map(|line| {
                    let row = &self.sheet.rows[asked[line.at]];
                    Found {
                        file: row.at.file.to_owned(),
                        key: row.at.key.to_owned(),
                        category: line.category,
                        text: line.text,
                        reason: line.reason,
                    }
                })
                .collect();
            let names: Vec<Renaming> = names
                .into_iter()
                .map(|name| Renaming {
                    name: name.name,
                    rendering: name.rendering,
                    reason: name.reason,
                })
                .collect();
            let step = PassRecord::Read {
                rows: &rows,
                found: &found,
                names: &names,
            };
            if let Err(error) = self.run.job.checkpoint.record_pass(&step) {
                self.calls.unsaved(&error);
                return Vec::new();
            }
            for found in &found {
                if let Some((row, change)) = desk.at_once(found) {
                    self.show(row, change);
                }
            }
            self.pass().take_read(rows, found, names);
            let read = parts.iter().map(|part| {
                let asked = part.rows.iter().filter(|(_, asked)| *asked);
                let rows = asked.map(|(at, _)| self.count(part.scene, *at)).sum();
                (part.scene, rows)
            });
            read.collect()
        })
    }

    fn replies<'t>(
        &self,
        agreed: &Agreed<'_>,
        lines: impl Iterator<Item = (usize, &'t str)>,
    ) -> Vec<ReplySample> {
        lines
            .take(SAMPLES)
            .map(|(row, answer)| {
                let (text, errors) = match self.sheet.finished(row, agreed, answer) {
                    Ok(text) => (text, Vec::new()),
                    Err(errors) => (answer.to_owned(), errors),
                };
                ReplySample {
                    key: glimpse(self.sheet.rows[row].at.key),
                    translated: Some(glimpse(&text)),
                    errors,
                }
            })
            .collect()
    }

    // --- names ------------------------------------------------------------------------

    /// What reviewers want called something else: what they said so of, and
    /// the name rows they corrected.
    fn wanted(&self, agreed: &Agreed<'_>, book: &Book) -> Vec<Wanted> {
        let pass = self.pass();
        let said = pass.names.iter().filter_map(|name| {
            Some(Wanted {
                // Which of several things of that name they mean, they
                // don't say.
                thing: book.thing(&clean_text(&name.name))?,
                rendering: name.rendering.clone(),
                reason: name.reason.clone(),
            })
        });
        let corrected = pass.found.iter().filter_map(|found| {
            let at = self.sheet.find(&found.file, &found.key)?;
            let row = &self.sheet.rows[at];
            let thing = row.name.as_ref().filter(|_| row.open)?;
            let text = self.sheet.finished(at, agreed, &found.text).ok()?;
            let called = clean_text(&text);
            (row.delivered().map(clean_text).as_ref() != Some(&called)).then(|| Wanted {
                thing: thing.clone(),
                rendering: called,
                reason: found.reason.clone(),
            })
        });
        said.chain(corrected).collect()
    }

    /// Have the names decided that lines are called differently by, once for
    /// the whole job.
    async fn settle_names(
        &self,
        agreed: &mut Agreed<'_>,
        book: &Book,
        together: &Names,
    ) -> Result<(), JobError> {
        let wanted = self.wanted(agreed, book);
        let asked = self.pass().asked.clone();
        let mut questions = names::questions(self.sheet, book, agreed, together, wanted, &asked);
        if questions.is_empty() || self.calls.is_closed() {
            return Ok(());
        }
        questions.sort_by_key(|question| question.options.len() < 2);
        let merger = Asked::new(self.run.merger, Role::Merge, self.run.control);
        let log = TermLog::open(&self.run.job.dir);
        let next_id = Mutex::new(log.next_id());
        // Where there is only one name to choose, nobody has to.
        let is_open = |question: &Question| question.options.len() > 1;
        let calls: Vec<(&[Question], String)> = questions
            .chunk_by(|one, other| is_open(one) == is_open(other))
            .flat_map(|questions| questions.chunks(NAMES_PER_CALL))
            .map(|questions| match is_open(&questions[0]) {
                true => (questions, self.beside(agreed, questions)),
                false => (questions, String::new()),
            })
            .collect();
        let mut running: FuturesUnordered<_> = calls
            .iter()
            .map(|(questions, decided)| self.settle_call(&merger, questions, decided))
            .collect();
        while let Some(answer) = running.next().await {
            let Some((questions, chosen)) = answer else {
                continue;
            };
            let mut names = Vec::new();
            let mut entries: Vec<LedgerEntry> = Vec::new();
            let mut whys = Vec::new();
            for (question, chosen) in questions.iter().zip(chosen) {
                let why = chosen.as_ref().and_then(|chosen| chosen.why.clone());
                let chosen = chosen.map(|chosen| chosen.to);
                let standing = question.standing().map(str::to_owned);
                let Some(rendering) = chosen.or(standing) else {
                    continue;
                };
                names.push(names::key(&question.thing));
                entries.push(agreed.decide(&question.thing.name, &question.scope, &rendering));
                whys.push(why);
            }
            let journal = &self.run.job.checkpoint;
            if let Err(error) = journal.record_names(self.sheet.pair, &names, &entries) {
                self.calls.unsaved(&error);
                return Ok(());
            }
            self.pass().asked.extend(names);
            for ((question, entry), why) in questions.iter().zip(&entries).zip(whys) {
                self.post(&log, &next_id, question, entry);
                let target = entry.target();
                let standing = question.standing().filter(|standing| *standing != target);
                if let Some(before) = standing {
                    self.emit(LaneEvent::Named {
                        source: question.thing.name.clone(),
                        target: target.to_owned(),
                        before: Some(before.to_owned()),
                        why,
                        rows: question.options.iter().map(|option| option.lines).sum(),
                    });
                }
            }
            if let Some(store) = self.run.store {
                let settled = entries
                    .iter()
                    .filter(|entry| entry.key_scope.is_empty())
                    .map(|entry| (&entry.source, entry.target()));
                if let Err(error) = store.settle_extracted(self.sheet.pair, settled) {
                    moru_core::warn!("keeping settled names in the glossary: {error}");
                }
            }
        }
        agreed.refresh();
        agreed.name(book.rules(self.sheet, &agreed.covered()));
        Ok(())
    }

    /// The names decided already in the lines `questions` quote.
    fn beside(&self, agreed: &Agreed<'_>, questions: &[Question]) -> String {
        let texts: Vec<(&str, &str)> = questions
            .iter()
            .flat_map(|question| &question.examples)
            .map(|(source, _)| ("", source.as_str()))
            .collect();
        let mut rules = agreed.rules(&texts);
        rules.retain(|rule| {
            !questions
                .iter()
                .any(|question| question.thing.name.eq_ignore_ascii_case(&rule.source))
        });
        prompt::names_in(&self.sheet.pair.source, &rules, &texts)
    }

    /// Say in the job's conversation what was decided.
    fn post(&self, log: &TermLog, next_id: &Mutex<u64>, question: &Question, entry: &LedgerEntry) {
        post(
            Some(log),
            next_id,
            self.run.events,
            TermMessage {
                id: 0,
                at_ms: 0,
                from: Sender::Terms,
                to: Recipient::Channel,
                kind: MessageKind::Answer,
                reason: Some(Reason::Duplicate),
                term: question.thing.name.clone(),
                renderings: Some(
                    question
                        .options
                        .iter()
                        .map(|option| option.rendering.clone())
                        .collect(),
                ),
                decided: Some(entry.rendering.clone()),
                rows: question.options.iter().map(|option| option.lines).sum(),
                ledger: entry.version,
            },
        );
    }

    /// One call of the merge model: the name it chose for each question, if
    /// it did. `None` when it never went out.
    async fn settle_call<'q>(
        &self,
        merger: &Asked<'_>,
        questions: &'q [Question],
        decided: &str,
    ) -> Option<(&'q [Question], Vec<Option<Rendering>>)> {
        if questions.iter().all(|question| question.options.len() < 2) {
            return Some((questions, vec![None; questions.len()]));
        }
        let call = Call {
            stage: WorkerStage::Merge,
            file: "",
            rows: questions.len(),
            samples: questions
                .iter()
                .take(SAMPLES)
                .map(|question| RequestSample {
                    key: glimpse(&question.thing.name),
                    source: question
                        .options
                        .iter()
                        .map(|option| option.rendering.as_str())
                        .collect::<Vec<_>>()
                        .join(" / "),
                })
                .collect(),
            messages: self.frame.settle(questions, decided),
        };
        let answer = self.calls.ask(merger, call, |text| {
            let chosen = prompts::read_settled(text, questions)?;
            let samples = questions
                .iter()
                .zip(&chosen)
                .take(SAMPLES)
                .map(|(question, chosen)| ReplySample {
                    key: glimpse(&question.thing.name),
                    translated: chosen.as_ref().map(|chosen| chosen.to.clone()),
                    errors: Vec::new(),
                })
                .collect();
            Ok((chosen, samples))
        });
        match answer.await {
            Ok(chosen) => Some((questions, chosen)),
            // Whatever most lines say stands, and nobody asks again.
            Err(NoAnswer::Unusable(_)) => Some((questions, vec![None; questions.len()])),
            Err(NoAnswer::Unsent) => None,
        }
    }

    /// The things whose name is another one in some line than it is now.
    fn renamed(&self, agreed: &Agreed<'_>, book: &Book) -> Vec<Renamed> {
        let pass = self.pass();
        let mut renamed: IndexMap<names::Key, Renamed> = IndexMap::new();
        for key in &pass.asked {
            let (name, kind) = key.clone();
            let scope = book.scope(&Thing { name, kind });
            if let Some(entry) = agreed.decided(&key.0, &scope) {
                let thing = Renamed {
                    name: entry.source.clone(),
                    from: agreed.before(&entry.source).into_iter().collect(),
                    to: entry.target().to_owned(),
                    scope,
                };
                renamed.insert(key.clone(), thing);
            }
        }
        // Nobody has to be asked about these. A map gives equal names to
        // different things on purpose.
        if !self.sheet.map {
            let settled = |at: usize, thing: &Thing| {
                let key = self.sheet.rows[at].at.key;
                match agreed.fixed(key, &thing.name) {
                    Some(name) => vec![name],
                    None => agreed.settled(key, &thing.name),
                }
            };
            for (thing, to) in book.uneven_names(settled) {
                renamed.entry(names::key(&thing)).or_insert(Renamed {
                    scope: book.scope(&thing),
                    name: thing.name,
                    from: Vec::new(),
                    to,
                });
            }
        }
        for wanted in &pass.names {
            if let Some(thing) = book.thing(&clean_text(&wanted.name))
                && let Some(renamed) = renamed.get_mut(&names::key(&thing))
            {
                renamed.from.push(wanted.rendering.clone());
            }
        }
        for ((name, kind), thing) in &mut renamed {
            let (name, kind) = (name.clone(), kind.clone());
            if let Some(naming) = book.get(&Thing { name, kind }) {
                thing.from.extend(naming.renderings.keys().cloned());
            }
            let to = &thing.to;
            thing.from.retain(|from| from != to);
            thing.from.sort_by_key(|from| std::cmp::Reverse(from.len()));
            thing.from.dedup();
        }
        renamed.into_values().collect()
    }

    // --- redoing ----------------------------------------------------------------------

    /// One round of translating again what is refused.
    async fn redo(&self, desk: &Desk<'_, '_>, round: u8) {
        let settled = desk.settle(&self.pass(), round - 1);
        let mut open = settled.refused.clone();
        for (_, answer) in self.pass().redone.iter().filter(|(at, _)| *at == round) {
            if let Some(row) = self.sheet.find(&answer.file, &answer.key)
                && open.get(&row).is_some_and(|refused| {
                    refused.asked(self.sheet.rows[row].at.source) == answer.asked
                })
            {
                open.remove(&row);
            }
        }
        if open.is_empty() || self.calls.is_closed() {
            return;
        }
        let total = settled.refused.len();
        let mut done = total - open.len();
        let progress = |done: usize| {
            self.emit(LaneEvent::Stage {
                stage: Stage::Redo,
                done,
                total,
            });
        };
        progress(done);
        let lines = self.placed.iter().map(|placed| {
            placed
                .rows
                .iter()
                .map(|(index, _)| {
                    let row = &self.sheet.rows[*index];
                    let refused = open.get(index);
                    let text = match refused {
                        Some(refused) => refused.tried.as_deref(),
                        None => row.text.as_deref(),
                    };
                    Line {
                        bytes: row.at.source.len() + text.map_or(0, str::len),
                        read: match refused {
                            Some(_) => Reading::Alone,
                            None => Reading::Shown,
                        },
                    }
                })
                .collect()
        });
        let mut queue = plan::calls(lines).into_iter();
        let (open, changes) = (&open, &settled.changes);
        let mut running = FuturesUnordered::new();
        loop {
            while !self.calls.is_closed() && running.len() < self.calls.limiter.maximum() {
                let Some(call) = queue.next() else {
                    break;
                };
                running.push(self.redo_call(desk.agreed, round, call, open, changes));
            }
            let Some(rows) = running.next().await else {
                break;
            };
            done += rows;
            progress(done.min(total));
        }
    }

    /// One call of a round, journaled as soon as its answer is there: how
    /// many rows it answered for.
    fn redo_call<'f>(
        &'f self,
        agreed: &'f Agreed<'f>,
        round: u8,
        parts: Vec<Part>,
        open: &'f BTreeMap<usize, Refused>,
        changes: &'f BTreeMap<usize, Change>,
    ) -> BoxFuture<'f, usize> {
        Box::pin(async move {
            let Prepared { call, asked, ids } = self.call(
                WorkerStage::Redo,
                agreed,
                &parts,
                |row| Standing {
                    now: open[&row].tried.clone(),
                    wrong: open[&row].why.clone(),
                },
                |row| match changes.get(&row) {
                    Some(change) => Some(change.text.as_str()),
                    None => self.sheet.rows[row].delivered(),
                },
            );
            let answer = self.calls.ask(&self.reviewer, call, |text| {
                let lines = prompts::read_redo(text, &ids)?;
                let shown = lines.iter().map(|(at, text)| (asked[*at], text.as_str()));
                let samples = self.replies(agreed, shown);
                Ok((lines, samples))
            });
            let mut texts: HashMap<usize, String> = match answer.await {
                Ok(lines) => lines
                    .into_iter()
                    .map(|(at, text)| (asked[at], text))
                    .collect(),
                Err(NoAnswer::Unsent) => return 0,
                Err(NoAnswer::Unusable(_)) => {
                    let calls = plan::smaller(parts);
                    if !calls.is_empty() {
                        let calls = calls.into_iter();
                        let calls =
                            calls.map(|call| self.redo_call(agreed, round, call, open, changes));
                        let redone = futures_util::future::join_all(calls).await;
                        return redone.into_iter().sum();
                    }
                    HashMap::new()
                }
            };
            let rows: Vec<Redone> = asked
                .iter()
                .map(|index| {
                    let row = &self.sheet.rows[*index];
                    Redone {
                        file: row.at.file.to_owned(),
                        key: row.at.key.to_owned(),
                        asked: open[index].asked(row.at.source),
                        text: texts.remove(index),
                    }
                })
                .collect();
            let step = PassRecord::Redone { round, rows: &rows };
            if let Err(error) = self.run.job.checkpoint.record_pass(&step) {
                self.calls.unsaved(&error);
                return 0;
            }
            self.pass().take_redone(round, rows);
            asked.len()
        })
    }
}
