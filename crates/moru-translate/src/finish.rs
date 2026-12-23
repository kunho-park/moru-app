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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, MutexGuard};

use futures_util::stream::{FuturesUnordered, StreamExt};
use indexmap::{IndexMap, IndexSet};
use moru_core::glossary::miner::clean_text;
use moru_core::glossary::{GlossaryStore, LangPair};
use moru_core::quality::{self, FlawKind};
use moru_core::scene::Scene;
use serde::{Deserialize, Serialize};

use crate::budget::Role;
use crate::job::{
    CheckpointState, JobControl, JobDir, JobError, Pause, PauseReason, UsageTotals, now_ms,
};
use crate::lane::{
    EntryResult, EntryStatus, EventSink, LaneEvent, LaneFile, LaneOutcome, ReplySample,
    RequestSample, Stage, Stats, Stop, TransportPolicy, WorkerStage,
};
use crate::model::{BoxFuture, TranslationModel};
use crate::prompt::style_directives;
use crate::review::storage::{BaseFiles, Baseline, Edit, Journal, Reviewers, Snapshot};
use crate::review::together::Names;
use crate::review::{FindingCategory, ReviewError};
use crate::sources::{TermSource, TmMemory};
use crate::terms::{
    LedgerEntry, MessageKind, Reason, Recipient, Sender, TermLog, TermMessage, post,
};
use agreed::Agreed;
use calls::{Asked, Call, Calls, NoAnswer, Over, glimpse};
use names::{Book, Renamed, Renames};
use pass::{Found, Pass, PassRecord, ReadRows, Redone, Renaming, seen};
use plan::{Line, Part, Reading};
use prompts::{Block, Frame, Question, Shown};
use settle::{Change, Desk, ROUNDS, Refused, Settled};
use sheet::Sheet;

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
    pub files: &'a [LaneFile],
    /// Every row of `files`, in scenes.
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
        let sheet = Sheet::new(&pair, self.files, &files, &state, map, pass.whole, kept);
        let together = Names::of(&files, &state);
        let ledger = self.job.ledger()?;
        let labels = self.job.label_rules()?;
        let glossary = self.terms.index(&pair);
        let mut agreed = Agreed::new(&record.source, glossary, ledger, labels);
        let book = Book::read(&sheet, |row| sheet.rows[row].delivered());
        agreed.name(book.rules(&agreed.covered()));
        let frame = Frame::new(
            &record.source,
            &record.target,
            self.brief.clone(),
            &style_directives(
                &record.target,
                record.options.speech_level,
                record.options.term_style,
            ),
        );
        let placed = placed(self.scenes, &sheet);
        let work = Work {
            run: &self,
            sheet: &sheet,
            placed: &placed,
            frame: &frame,
            calls: &calls,
            reviewer: Asked::new(self.reviewer, Role::Review, self.control),
            pass: Mutex::new(pass),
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
        let Some(settled) = settled else {
            let stop = self.stopped(&calls);
            drop(sheet);
            return self.interrupted(outcome, &files, stop);
        };

        self.journal(&PassRecord::Settled {
            unread: pass.unread,
            named: pass.named,
        })?;
        // The settled rows go into the history at once or not at all.
        let edits: Vec<Edit> = settled
            .changes
            .into_iter()
            .map(|(row, change)| {
                let row = &sheet.rows[row];
                Edit {
                    id: row.id(),
                    baseline: Baseline::of(row.base),
                    text: change.text,
                    warnings: change.warnings,
                    category: Some(change.category),
                    reason: change.reason,
                }
            })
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
        for file in self.files {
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
            redone: pass.map_or(0, |pass| {
                pass.redone
                    .iter()
                    .filter(|(_, row)| row.text.is_some())
                    .map(|(_, row)| (&row.file, &row.key))
                    .collect::<HashSet<_>>()
                    .len()
            }),
            names: pass.map_or(0, |pass| pass.named_before + pass.named),
            ..Quality::default()
        };
        let mut agreed = Agreed::new(
            &self.job.record.source,
            self.terms.index(pair),
            self.job.ledger()?,
            self.job.label_rules()?,
        );
        let sheet = Sheet::new(
            pair,
            self.files,
            files,
            &state,
            self.job.record.options.map,
            true,
            |_, _| false,
        );
        let book = Book::read(&sheet, |row| sheet.rows[row].delivered());
        agreed.name(book.rules(&agreed.covered()));
        let mut remembered: (Vec<(&str, &str)>, Vec<(&str, &str)>) = (Vec::new(), Vec::new());
        for row in &sheet.rows {
            if row.base.status == EntryStatus::Skipped {
                continue;
            }
            quality.rows += 1;
            let read = pass.is_some_and(|pass| pass.knows(row.file, row.key));
            quality.read += usize::from(read);
            let current = state.current(row.file, row.key, row.base);
            if let Some((edit, _)) = current.corrected() {
                let category = edit.category.unwrap_or(FindingCategory::Translation);
                *quality.corrected.entry(category).or_default() += 1;
            }
            let Some(text) = row.delivered() else {
                quality.kept_source += 1;
                continue;
            };
            let rules = agreed.rules(row.key, row.source());
            let kinds: BTreeSet<FlawKind> = quality::flaws(pair, row.source(), text, &rules)
                .into_iter()
                .map(|flaw| flaw.kind)
                .collect();
            for kind in kinds {
                *quality.open.entry(kind).or_default() += 1;
            }
            // What a person wrote is theirs, and what came from elsewhere is
            // remembered there.
            if read && !current.reviewed() {
                remembered.0.push((row.source(), text));
            } else if row.corrected {
                remembered.1.push((row.source(), text));
            }
        }
        if let Some(memory) = self.memory {
            let (read, corrected) = remembered;
            if let Err(error) = memory
                .remember(pair, corrected.into_iter())
                .and_then(|_| memory.remember_reviewed(pair, read.into_iter()))
            {
                eprintln!("saving translation memory: {error}");
            }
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
    frame: &'w Frame,
    calls: &'w Calls<'w>,
    reviewer: Asked<'w>,
    pass: Mutex<Pass>,
    /// The new texts a person was told of, by row.
    shown: Mutex<HashMap<usize, String>>,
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
        let unread = self.read(agreed, book, together).await;
        if self.stops() {
            return Ok(None);
        }
        self.settle_names(agreed, book, together).await?;
        if self.stops() {
            return Ok(None);
        }
        let renames = Renames::new(self.renamed(agreed, book));
        let desk = Desk {
            sheet: self.sheet,
            agreed,
            book,
            renames: &renames,
            together,
        };
        for round in 1..=ROUNDS {
            self.redo(&desk, round).await;
            if self.stops() {
                return Ok(None);
            }
        }
        let settled = desk.close(&self.pass());
        let mut named = HashSet::new();
        for (&row, change) in &settled.changes {
            let row = &self.sheet.rows[row];
            let things = renames.in_line(row.key, row.source()).into_iter();
            named.extend(
                things
                    .filter(|thing| {
                        change.text.contains(&thing.to)
                            && !row.delivered().is_some_and(|text| text.contains(&thing.to))
                    })
                    .map(|thing| thing.name.as_str()),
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
            file: row.file.to_owned(),
            key: row.key.to_owned(),
            source: row.source().to_owned(),
            before: row.text.as_deref().map(str::to_owned),
            after: change.text,
            category: change.category,
            reason: change.reason,
        });
    }

    // --- reading ----------------------------------------------------------------------

    /// What the checks say of a row as it is, for the reviewer who reads it.
    fn doubts(&self, agreed: &Agreed<'_>, row: usize) -> Vec<String> {
        let found = &self.sheet.rows[row];
        match found.text.as_deref().filter(|text| !text.is_empty()) {
            Some(text) => {
                let verdict = self.sheet.judge(row, agreed, text);
                let mut messages = verdict.messages();
                if messages.is_empty() && found.delivered().is_none() {
                    messages.extend(found.errors.iter().cloned());
                }
                messages
            }
            None => vec!["It has no translation yet".to_owned()],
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
                    row.open && (again || !row.corrected)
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
                            bytes: row.source().len() + row.text.as_deref().map_or(0, str::len),
                            read,
                        }
                    })
                    .collect()
            })
            .collect()
    }

    fn seen(&self, row: usize) -> String {
        let row = &self.sheet.rows[row];
        seen(row.source(), row.text.as_deref().unwrap_or_default())
    }

    fn is_read(&self, pass: &Pass, row: usize) -> bool {
        let found = &self.sheet.rows[row];
        pass.has_read(found.file, found.key, &self.seen(row))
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
                        *left += usize::from(*asked);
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

        let none = Renames::new(Vec::new());
        let desk = Desk {
            sheet: self.sheet,
            agreed,
            book,
            renames: &none,
            together,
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

    /// The rows `call` asks about, as it numbers them.
    fn asked(&self, call: &[Part]) -> Vec<usize> {
        call.iter()
            .flat_map(|part| {
                part.rows
                    .iter()
                    .filter(|(_, asked)| *asked)
                    .map(|&(at, _)| self.placed[part.scene].rows[at].0)
            })
            .collect()
    }

    /// A call over the lines of `parts` as it is sent and shown. `text` is
    /// what a line says now, `why` what is said about one that is asked for.
    fn call<'t>(
        &'t self,
        stage: WorkerStage,
        agreed: &Agreed<'_>,
        parts: &[Part],
        text: impl Fn(usize) -> Option<&'t str>,
        why: impl Fn(usize) -> Vec<String>,
    ) -> Call<'t> {
        let mut terms = IndexSet::new();
        let mut files: IndexMap<&str, usize> = IndexMap::new();
        let (mut samples, mut rows) = (Vec::new(), 0);
        let blocks: Vec<Block<'_>> = parts
            .iter()
            .map(|part| {
                let placed = &self.placed[part.scene];
                let scene = &self.run.scenes[placed.scene];
                let lines = part.rows.iter().map(|&(at, asked)| {
                    let (index, in_scene) = placed.rows[at];
                    let row = &self.sheet.rows[index];
                    for rule in agreed.rules(row.key, row.source()) {
                        terms.insert(format!("{} = {}", rule.source, rule.target));
                    }
                    let mut notes: Vec<String> = match scene.notes.get(in_scene) {
                        Some(note) => Some(note.clone()).filter(|note| !note.is_empty()),
                        // Without a word on its rows, their keys say most.
                        None => Some(row.key.to_owned()),
                    }
                    .into_iter()
                    .collect();
                    if asked {
                        rows += 1;
                        *files.entry(row.file).or_default() += 1;
                        if samples.len() < SAMPLES {
                            samples.push(RequestSample {
                                key: glimpse(row.key),
                                source: glimpse(row.source()),
                            });
                        }
                        notes.extend(why(index));
                    }
                    Shown {
                        asked,
                        source: row.source(),
                        text: text(index),
                        note: notes.join("; "),
                    }
                });
                Block {
                    about: &scene.about,
                    lines: lines.collect(),
                }
            })
            .collect();
        let user = prompts::message(terms, blocks);
        let messages = match stage {
            WorkerStage::Redo => self.frame.redo(user),
            _ => self.frame.review(user),
        };
        Call {
            stage,
            file: files
                .into_iter()
                .max_by_key(|(_, rows)| *rows)
                .map_or("", |(file, _)| file),
            rows,
            samples,
            messages,
        }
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
            let asked = self.asked(&parts);
            let call = self.call(
                WorkerStage::Review,
                desk.agreed,
                &parts,
                |row| self.sheet.rows[row].text.as_deref(),
                |row| self.doubts(desk.agreed, row),
            );
            let answer = self.calls.ask(&self.reviewer, call, |text| {
                let (lines, names) = prompts::read_review(text, asked.len())?;
                let shown = lines
                    .iter()
                    .map(|line| (asked[line.id - 1], line.text.as_str()));
                let samples = self.replies(shown);
                Ok(((lines, names), samples))
            });
            let (lines, names) = match answer.await {
                Ok(answer) => answer,
                Err(NoAnswer::Unsent) => return Vec::new(),
                Err(NoAnswer::Unusable(_)) => {
                    let Some((first, second)) = plan::halves(parts) else {
                        return Vec::new();
                    };
                    let (mut read, more) = futures_util::future::join(
                        self.read_call(desk, first),
                        self.read_call(desk, second),
                    )
                    .await;
                    read.extend(more);
                    return read;
                }
            };
            let mut rows = ReadRows::new();
            for &index in &asked {
                let row = &self.sheet.rows[index];
                rows.entry(row.file.to_owned())
                    .or_default()
                    .insert(row.key.to_owned(), self.seen(index));
            }
            let found: Vec<Found> = lines
                .into_iter()
                .map(|line| {
                    let row = &self.sheet.rows[asked[line.id - 1]];
                    Found {
                        file: row.file.to_owned(),
                        key: row.key.to_owned(),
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
                let asked = part.rows.iter().filter(|(_, asked)| *asked).count();
                (part.scene, asked)
            });
            read.collect()
        })
    }

    fn replies<'t>(&self, lines: impl Iterator<Item = (usize, &'t str)>) -> Vec<ReplySample> {
        lines
            .take(SAMPLES)
            .map(|(row, text)| ReplySample {
                key: glimpse(self.sheet.rows[row].key),
                translated: Some(glimpse(text)),
                errors: Vec::new(),
            })
            .collect()
    }

    // --- names ------------------------------------------------------------------------

    /// What reviewers want called something else: what they said so of, and
    /// the name rows they corrected.
    fn wanted(&self) -> Vec<Renaming> {
        let pass = self.pass();
        let mut wanted = pass.names.clone();
        for found in &pass.found {
            let Some(row) = self.sheet.find(&found.file, &found.key) else {
                continue;
            };
            let row = &self.sheet.rows[row];
            let (Some(name), true) = (&row.name, row.open) else {
                continue;
            };
            let called = clean_text(&found.text);
            if row.text.as_deref().map(clean_text).as_ref() != Some(&called) {
                wanted.push(Renaming {
                    name: name.clone(),
                    rendering: called,
                    reason: found.reason.clone(),
                });
            }
        }
        wanted
    }

    /// Have the names decided that lines are called differently by, once for
    /// the whole job.
    async fn settle_names(
        &self,
        agreed: &mut Agreed<'_>,
        book: &Book,
        together: &Names,
    ) -> Result<(), JobError> {
        let wanted = self.wanted();
        let asked = self.pass().asked.clone();
        let questions = names::questions(self.sheet, book, agreed, together, &wanted, &asked);
        if questions.is_empty() || self.calls.is_closed() {
            return Ok(());
        }
        let merger = Asked::new(self.run.merger, Role::Merge, self.run.control);
        let log = TermLog::open(&self.run.job.dir);
        let next_id = Mutex::new(log.next_id());
        let mut running: FuturesUnordered<_> = questions
            .chunks(NAMES_PER_CALL)
            .map(|questions| self.settle_call(&merger, questions))
            .collect();
        while let Some(answer) = running.next().await {
            let Some((questions, chosen)) = answer else {
                continue;
            };
            let mut names = Vec::new();
            let mut entries: Vec<LedgerEntry> = Vec::new();
            for (question, chosen) in questions.iter().zip(chosen) {
                let standing = question.standing().map(str::to_owned);
                let Some(rendering) = chosen.or(standing) else {
                    continue;
                };
                names.push(question.name.to_lowercase());
                entries.push(agreed.decide(&question.name, &rendering));
            }
            let journal = &self.run.job.checkpoint;
            if let Err(error) = journal.record_names(self.sheet.pair, &names, &entries) {
                self.calls.unsaved(&error);
                return Ok(());
            }
            self.pass().asked.extend(names);
            for (question, entry) in questions.iter().zip(&entries) {
                self.post(&log, &next_id, question, entry);
            }
            if let Some(store) = self.run.store {
                let settled = entries.iter().map(|entry| (&entry.source, entry.target()));
                if let Err(error) = store.settle_extracted(self.sheet.pair, settled) {
                    eprintln!("keeping settled names in the glossary: {error}");
                }
            }
        }
        agreed.refresh();
        agreed.name(book.rules(&agreed.covered()));
        Ok(())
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
                term: question.name.clone(),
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
    ) -> Option<(&'q [Question], Vec<Option<String>>)> {
        let call = Call {
            stage: WorkerStage::Merge,
            file: "",
            rows: questions.len(),
            samples: questions
                .iter()
                .take(SAMPLES)
                .map(|question| RequestSample {
                    key: glimpse(&question.name),
                    source: question
                        .options
                        .iter()
                        .map(|option| option.rendering.as_str())
                        .collect::<Vec<_>>()
                        .join(" / "),
                })
                .collect(),
            messages: self.frame.settle(questions),
        };
        let answer = self.calls.ask(merger, call, |text| {
            let chosen = prompts::read_settled(text, questions)?;
            let samples = questions
                .iter()
                .zip(&chosen)
                .take(SAMPLES)
                .map(|(question, chosen)| ReplySample {
                    key: glimpse(&question.name),
                    translated: chosen.clone(),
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
        let mut renamed: IndexMap<String, Renamed> = IndexMap::new();
        for name in &pass.asked {
            if let Some((name, to)) = agreed.decided(name) {
                let thing = Renamed {
                    from: agreed.before(&name).into_iter().collect(),
                    name,
                    to,
                };
                renamed.insert(thing.name.to_lowercase(), thing);
            }
        }
        // Nobody was asked about these: most lines decide.
        if !self.sheet.map {
            for (name, to) in book.uneven_names(&agreed.covered()) {
                renamed.entry(name.to_lowercase()).or_insert(Renamed {
                    name,
                    from: Vec::new(),
                    to,
                });
            }
        }
        for wanted in &pass.names {
            if let Some(thing) = renamed.get_mut(&clean_text(&wanted.name).to_lowercase()) {
                thing.from.push(wanted.rendering.clone());
            }
        }
        for thing in renamed.values_mut() {
            if let Some(naming) = book.get(&thing.name) {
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
                    refused.asked(self.sheet.rows[row].source()) == answer.asked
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
                        bytes: row.source().len() + text.map_or(0, str::len),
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
            let asked = self.asked(&parts);
            let call = self.call(
                WorkerStage::Redo,
                agreed,
                &parts,
                |row| match (open.get(&row), changes.get(&row)) {
                    (Some(refused), _) => refused.tried.as_deref(),
                    (None, Some(change)) => Some(change.text.as_str()),
                    (None, None) => self.sheet.rows[row].text.as_deref(),
                },
                |row| {
                    let why = open.get(&row).map(|refused| refused.why.clone());
                    why.unwrap_or_default()
                },
            );
            let answer = self.calls.ask(&self.reviewer, call, |text| {
                let lines = prompts::read_redo(text, asked.len())?;
                let shown = lines
                    .iter()
                    .map(|line| (asked[line.id - 1], line.text.as_str()));
                let samples = self.replies(shown);
                Ok((lines, samples))
            });
            let mut texts: HashMap<usize, String> = match answer.await {
                Ok(lines) => lines
                    .into_iter()
                    .map(|line| (asked[line.id - 1], line.text))
                    .collect(),
                Err(NoAnswer::Unsent) => return 0,
                Err(NoAnswer::Unusable(_)) => match plan::halves(parts) {
                    Some((first, second)) => {
                        let (first, second) = futures_util::future::join(
                            self.redo_call(agreed, round, first, open, changes),
                            self.redo_call(agreed, round, second, open, changes),
                        )
                        .await;
                        return first + second;
                    }
                    None => HashMap::new(),
                },
            };
            let rows: Vec<Redone> = asked
                .iter()
                .map(|index| {
                    let row = &self.sheet.rows[*index];
                    Redone {
                        file: row.file.to_owned(),
                        key: row.key.to_owned(),
                        asked: open[index].asked(row.source()),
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
