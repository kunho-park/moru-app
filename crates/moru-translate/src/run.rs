//! A job end to end, as one resumable run: reading what is drawn into its
//! pictures, getting to know the pack, settling its vocabulary, translating,
//! and the review its options ask for ([`crate::finish`]). Every part holds
//! to the same budget, is counted by
//! the same meter and stops and resumes by the same control. What a part
//! already settled or paid for is in the job's folder, so a run goes on
//! where the last one ended, whatever ended it.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use moru_core::entry::in_target_language;
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{GlossaryStore, LangPair, TermRule};
use moru_core::handlers::Handler;
use moru_core::lock::Origin;
use moru_core::output::{self, FileOutput, GenerationResult, OutputConfig};
use moru_core::parsers::Entries;
use moru_core::scanner::ScanResult;
use moru_core::scene::Scene;
use moru_core::tm::Tm;
use serde_json::json;

use crate::brief::{self, Brief, BriefRun};
use crate::context::{self, QuestOrder};
use crate::finish::{self, Finishing};
use crate::job::{
    CheckpointState, JobControl, JobDir, JobError, JobRecord, JobState, Pause, PauseReason,
    UsageTotals, identity, write_record,
};
use crate::lane::{
    EntryResult, EntryStatus, EventSink, Lane, LaneConfig, LaneEvent, LaneFile, LaneOutcome, Stage,
    Stats, Stop, TransportPolicy,
};
use crate::model::TranslationModel;
use crate::model::probe::Probe;
use crate::pictures::{self, Drawn, OpenRedraw, PicturesRun, ProofRun, Readings};
use crate::previous::Previous;
use crate::result;
use crate::review::{Held, Review, ReviewError};
use crate::sources::{TermSource, TmMemory, glossary_version};
use crate::terms::curate::{CurateRun, curate_job};
use crate::terms::{LedgerEntry, TermLog};
use crate::texts::Texts;

/// Extracted game text and paths that cannot be parsed or installed.
pub fn lane_files(
    scan: &ScanResult,
    minecraft_version: Option<&str>,
) -> (Vec<LaneFile>, Vec<String>) {
    lane_files_controlled(scan, minecraft_version, &|| false)
        .expect("uncontrolled lane conversion cannot be interrupted")
}

/// Prepare lane input on the scan worker. Never hand a partial inventory
/// to approval or to a job after the caller requests interruption.
pub fn lane_files_controlled(
    scan: &ScanResult,
    minecraft_version: Option<&str>,
    interrupted: &impl Fn() -> bool,
) -> Option<(Vec<LaneFile>, Vec<String>)> {
    // Use the raw inventory: an otherwise empty member or one hidden by
    // pairing still owns its server ID and can make an overlay ambiguous.
    let mut interrupted_inventory = false;
    let server = output::preflight_server_pack_controlled(
        Path::new(&scan.modpack_path),
        minecraft_version,
        scan.translation_files
            .iter()
            .take_while(|_| {
                interrupted_inventory = interrupted();
                !interrupted_inventory
            })
            .filter(|file| file.handler == Handler::Datapack)
            .map(|file| {
                let has_text = file
                    .entries
                    .as_ref()
                    .is_some_and(|entries| !entries.is_empty());
                (file.input_path.as_str(), has_text)
            }),
        interrupted,
    )?;
    if interrupted_inventory || interrupted() {
        return None;
    }
    let mut files = Vec::with_capacity(scan.total_source_files);
    let mut unsupported = Vec::new();
    for path in server.blocked_paths() {
        if interrupted() {
            return None;
        }
        unsupported.push(path.to_owned());
    }
    for pair in scan.all_translation_pairs() {
        if interrupted() {
            return None;
        }
        let file = scan.source_file(pair);
        if server.blocks(&file.input_path) {
            continue;
        }
        if matches!(
            output::route_for(&file.input_path),
            output::Route::SkipJarData | output::Route::SkipExtracted
        ) {
            if file
                .entries
                .as_ref()
                .is_none_or(|entries| !entries.is_empty())
            {
                unsupported.push(file.input_path.clone());
            }
            continue;
        }
        let Some((source, mut existing)) = scan.lane_entries(pair, interrupted).ok()? else {
            unsupported.push(pair.source_path.clone());
            continue;
        };
        // A patch that translated the file in place left no target file: the
        // text itself is the translation.
        for (key, text) in &source {
            if existing.get(key).is_none_or(|text| text.trim().is_empty())
                && in_target_language(&scan.source_locale, &scan.target_locale, text)
            {
                existing.insert(key.clone(), text.clone());
            }
        }
        files.push(LaneFile {
            path: pair.source_path.clone(),
            handler: file.handler.name().to_owned(),
            namespace: pair.namespace.clone(),
            source,
            existing,
        });
    }
    (!interrupted()).then_some((files, unsupported))
}

/// A run whose glossary and memory the caller has ready: no brief, no
/// curation, one model for every part.
pub struct JobRun<'a> {
    pub files: &'a [LaneFile],
    pub model: &'a dyn TranslationModel,
    pub terms: &'a dyn TermSource,
    pub memory: Option<&'a TmMemory>,
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    pub transport: TransportPolicy,
}

/// The term desk's part of a run.
#[derive(Clone, Copy, Default)]
pub struct TermsRun<'a> {
    /// Answers term questions; `None` asks the translation model.
    pub model: Option<&'a dyn TranslationModel>,
}

/// Run (or resume) `job`. A job with a checkpoint resumes: what it already
/// paid for is settled from the journal and never sent again.
pub async fn run_job(job: &mut JobDir, run: JobRun<'_>) -> Result<LaneOutcome, JobError> {
    run_job_with_terms(job, run, TermsRun::default()).await
}

/// [`run_job`] with the term desk's model.
pub async fn run_job_with_terms(
    job: &mut JobDir,
    run: JobRun<'_>,
    terms: TermsRun<'_>,
) -> Result<LaneOutcome, JobError> {
    let source = Source {
        files: run.files,
        scenes: &[],
        pictures: Pictures::default(),
        pack: None,
        again: false,
        words: Words::Ready {
            terms: run.terms,
            memory: run.memory,
        },
    };
    let crew = Crew {
        translator: run.model,
        terms: terms.model,
        reviewer: None,
        merger: None,
        pictures: None,
    };
    pipeline(job, source, crew, run.control, run.events, run.transport).await
}

/// A job's glossary as a run starts with it.
pub enum JobGlossary {
    /// What an earlier run of the job saved, verbatim.
    Saved(RunGlossary),
    /// A fresh job's: the person's, the game's and the pack's own terms,
    /// not saved until its curation adds what it decided.
    Fresh {
        terms: RunGlossary,
        version: Option<String>,
    },
}

impl JobGlossary {
    pub fn terms(&self) -> &RunGlossary {
        match self {
            JobGlossary::Saved(terms) | JobGlossary::Fresh { terms, .. } => terms,
        }
    }

    /// The glossary the job's lines are held to, saved with it: a fresh one
    /// takes in what curation decided. `None` when stopped.
    pub fn keep(
        self,
        job: &JobDir,
        curated: Vec<TermRule>,
        stop: impl Fn() -> bool,
    ) -> Result<Option<RunGlossary>, JobError> {
        let (mut terms, version) = match self {
            JobGlossary::Saved(terms) => return Ok(Some(terms)),
            JobGlossary::Fresh { terms, version } => (terms, version),
        };
        terms.append_harvested(curated);
        if !terms.index().prepare(&stop) {
            return Ok(None);
        }
        let saved = job.save_glossary_controlled(terms.rules(), version.as_deref(), &stop)?;
        Ok(saved.then_some(terms))
    }
}

/// What a pack or map says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackFacts {
    pub name: String,
    pub summary: Option<String>,
    pub loader: Option<String>,
    /// The names its mods declare for people.
    pub mods: Vec<String>,
}

impl PackFacts {
    /// What the scan shows. A launcher may know a better `name`, and what
    /// the pack is about.
    pub fn of(scan: &ScanResult) -> PackFacts {
        let folder = || Path::new(&scan.modpack_path).file_name()?.to_str();
        let name = scan
            .map
            .as_ref()
            .map(|map| map.name.as_str())
            .or_else(folder);
        PackFacts {
            name: name.unwrap_or_default().to_owned(),
            mods: scan
                .mods
                .iter()
                .filter_map(|jar| jar.name.clone())
                .collect(),
            ..PackFacts::default()
        }
    }
}

/// The pictures of a pack or map that may have words in them.
#[derive(Clone, Copy, Default)]
pub struct Pictures<'a> {
    pub drawn: &'a [Drawn],
    /// Where what was read in them is kept for the person's next jobs.
    pub store: Option<&'a Path>,
    /// Draws them with their translation, to be looked at once more before
    /// the job is done; `None` takes them as they come.
    pub redraw: Option<OpenRedraw<'a>>,
}

/// What a whole run works on.
pub struct WholeRun<'a> {
    /// What the job translates, its scope applied.
    pub files: &'a [LaneFile],
    /// What the scan knows of where a map's rows show; none for a pack.
    pub scenes: &'a [Scene],
    /// Their words join the rows once a model read them.
    pub pictures: Pictures<'a>,
    /// What the pack says about itself, for its brief.
    pub pack: Option<&'a PackFacts>,
    /// Have a job that was reviewed before read over once more. One that never
    /// was, or whose review could not read everything, needs no asking.
    pub again: bool,
    pub glossary: JobGlossary,
    /// Where curated terms are kept for the person's next jobs.
    pub store: Option<&'a GlossaryStore>,
    /// Opened; `None` neither reads nor fills it.
    pub memory: Option<Tm>,
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    pub transport: TransportPolicy,
}

/// Who does what in a run. A role without a model of its own is the one
/// before it.
#[derive(Clone, Copy)]
pub struct Crew<'a> {
    /// The job record's own model.
    pub translator: &'a dyn TranslationModel,
    /// Writes the brief, curates the vocabulary and answers term questions.
    pub terms: Option<&'a dyn TranslationModel>,
    /// Reads the translation over and redoes what was refused; `None` asks
    /// the translator.
    pub reviewer: Option<&'a dyn TranslationModel>,
    /// Settles what reviewers disagree on; `None` asks the reviewer.
    pub merger: Option<&'a dyn TranslationModel>,
    /// Reads what is drawn into pictures, and looks at the new ones; `None`
    /// asks whoever of the others sees.
    pub pictures: Option<&'a dyn TranslationModel>,
}

/// The crew of a run nobody asked for just now: each one's first call finds
/// out whether its provider takes calls again.
struct Probes<'a> {
    translator: Probe<&'a dyn TranslationModel>,
    terms: Option<Probe<&'a dyn TranslationModel>>,
    reviewer: Option<Probe<&'a dyn TranslationModel>>,
    merger: Option<Probe<&'a dyn TranslationModel>>,
    pictures: Option<Probe<&'a dyn TranslationModel>>,
}

impl<'a> Probes<'a> {
    fn of(crew: Crew<'a>, control: &JobControl) -> Self {
        let probe = |model| Probe::new(model, control.clone());
        Probes {
            translator: probe(crew.translator),
            terms: crew.terms.map(probe),
            reviewer: crew.reviewer.map(probe),
            merger: crew.merger.map(probe),
            pictures: crew.pictures.map(probe),
        }
    }

    fn crew(&self) -> Crew<'_> {
        fn member<'p>(
            probe: &'p Option<Probe<&dyn TranslationModel>>,
        ) -> Option<&'p dyn TranslationModel> {
            probe.as_ref().map(|probe| probe as _)
        }
        Crew {
            translator: &self.translator,
            terms: member(&self.terms),
            reviewer: member(&self.reviewer),
            merger: member(&self.merger),
            pictures: member(&self.pictures),
        }
    }
}

/// Run `job` to its end, from wherever it stands: a new one, one that
/// stopped or was killed in any part, or a finished one whose options ask
/// for a review. A finished one with nothing left to do stays as it is. A
/// run that ends early says why in its outcome and leaves everything it paid
/// for in the job's folder.
pub async fn run_whole_job(
    job: &mut JobDir,
    run: WholeRun<'_>,
    crew: Crew<'_>,
) -> Result<LaneOutcome, JobError> {
    let style = job.record.style();
    let source = Source {
        files: run.files,
        scenes: run.scenes,
        pictures: run.pictures,
        pack: run.pack,
        again: run.again,
        words: Words::Job {
            memory: run
                .memory
                .map(|tm| TmMemory::new(tm, run.glossary.terms().index().clone(), &style)),
            glossary: run.glossary,
            store: run.store,
        },
    };
    pipeline(job, source, crew, run.control, run.events, run.transport).await
}

/// Immutable identity and translation settings on every fresh/resumed begin.
pub fn checkpoint_header(record: &JobRecord) -> serde_json::Value {
    json!({
        "identity": identity(Path::new(&record.modpack), &record.source, &record.target),
        "job": record.id,
        "modpack_path": record.modpack,
        "source_locale": record.source,
        "target_locale": record.target,
        "model": record.model,
        "params": record.options,
    })
}

struct Source<'a> {
    files: &'a [LaneFile],
    scenes: &'a [Scene],
    pictures: Pictures<'a>,
    pack: Option<&'a PackFacts>,
    again: bool,
    words: Words<'a>,
}

/// What a run's lines are held to and what it remembers.
#[allow(clippy::large_enum_variant)] // One a run, handed on once.
enum Words<'a> {
    Ready {
        terms: &'a dyn TermSource,
        memory: Option<&'a TmMemory>,
    },
    /// Settled on the way: curation adds to the glossary.
    Job {
        glossary: JobGlossary,
        store: Option<&'a GlossaryStore>,
        memory: Option<TmMemory>,
    },
}

/// The job's journal, read back.
struct Replayed {
    state: CheckpointState,
    /// The run stopped before all of it was read.
    cut: bool,
    /// The run's meter then: what it counts since is not in `state`.
    counted: UsageTotals,
}

/// How a run came to its end.
struct Ended {
    outcome: LaneOutcome,
    before: Before,
    /// What the job's journal counts up to `counted`, the run's meter then;
    /// `None` when the run stopped before all of it was read.
    journaled: Option<UsageTotals>,
    counted: UsageTotals,
}

/// What a run found of the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    /// None came to its end.
    Unfinished,
    /// One did, and this one had more to translate since.
    Finished,
    /// One did, and what it left is whole: this one only reviews it.
    Whole,
}

async fn pipeline(
    job: &mut JobDir,
    source: Source<'_>,
    crew: Crew<'_>,
    control: &JobControl,
    events: EventSink<'_>,
    transport: TransportPolicy,
) -> Result<LaneOutcome, JobError> {
    let _guard = crate::review::lock_job(job)?;
    // Subscribed before it is read, so a change in between still arrives.
    let mut asked = control.watch_concurrency();
    if let Some(limit) = *asked.borrow_and_update() {
        job.record.options.max_concurrent = limit;
    }
    if crew.translator.id() != job.record.model {
        return Err(JobError::Mismatch(format!(
            "job {} translates with {}, not {}",
            job.record.id,
            job.record.model,
            crew.translator.id()
        )));
    }
    let fresh = open_journal(job)?;
    if !control.is_trying() {
        job.record.begun();
        job.save()?;
    }
    let meter = control.meter();
    meter.attach(&job.checkpoint);
    let started = Instant::now();
    let before = meter.totals();
    let spent = match fresh {
        true => UsageTotals::default(),
        false => job.checkpoint.load().map_or_default(|state| state.usage),
    };
    let told = Told::new(events, || {
        let mut total = spent;
        total.add(&meter.totals().since(&before));
        total
    });
    let probes = control.is_trying().then(|| Probes::of(crew, control));
    let stages = Stages {
        job: job.handle(),
        fresh,
        again: source.again,
        crew: probes.as_ref().map_or(crew, Probes::crew),
        control,
        told: &told,
        events: &|event| told.hear(event),
        transport,
        before,
    };
    let ended = {
        let (dir, record) = (&job.dir, &mut job.record);
        tokio::select! {
            ended = stages.run(source) => ended?,
            () = follow(dir, record, control, asked) => {
                unreachable!("it follows until the run ends")
            }
            () = told.pace() => unreachable!("it goes on until the run ends"),
        }
    };
    let Ended {
        mut outcome,
        before: found,
        journaled,
        counted,
    } = ended;
    let spent = meter.totals();
    outcome.stats.usage = spent.since(&before);
    outcome.stats.duration_seconds = (started.elapsed().as_secs_f64() * 100.0).round() / 100.0;

    let (state, pause) = match (&outcome.stop, found) {
        (Stop::Completed, _) => (JobState::Completed, None),
        (Stop::Paused(pause), _) => (JobState::Paused, Some(pause.clone())),
        (Stop::Cancelled, Before::Unfinished) => (JobState::Cancelled, None),
        // Nothing takes a finished translation from the person: called off,
        // the rest of a wider one waits, and one that was only read again is
        // what it was.
        (Stop::Cancelled, Before::Finished) => (JobState::Paused, Some(by_hand())),
        (Stop::Cancelled, Before::Whole) => (JobState::Completed, None),
    };
    let (status, reason) = match &outcome.stop {
        Stop::Cancelled => (JobState::Cancelled, None),
        _ => (state, pause.as_ref().map(|pause| pause.reason.as_str())),
    };
    job.checkpoint
        .record_end(status.as_str(), reason, None)
        .map_err(|error| journal_error(job, error))?;
    if outcome.stop == Stop::Completed {
        // Nothing was left to ask a provider for.
        control.let_through();
    }
    job.record.ended(state, pause, control.is_trying());
    // The journal holds every call this job made; without a full replay the
    // record does.
    job.record.usage = match journaled {
        Some(mut usage) => {
            usage.add(&spent.since(&counted));
            usage
        }
        None => {
            let mut usage = job.record.usage;
            usage.add(&outcome.stats.usage);
            usage
        }
    };
    job.save()?;
    Ok(outcome)
}

fn journal_error(job: &JobDir, error: std::io::Error) -> JobError {
    JobError::Io(job.checkpoint.path().to_owned(), error)
}

fn by_hand() -> Pause {
    Pause {
        reason: PauseReason::User,
        resume_at_ms: None,
        detail: String::new(),
    }
}

/// Begin the job's journal, or go on with it. Whether this is the job's
/// first run.
fn open_journal(job: &JobDir) -> Result<bool, JobError> {
    let io = |error| journal_error(job, error);
    let header = checkpoint_header(&job.record);
    let begun = job.checkpoint.header().map_err(io)?;
    if let Some(begun) = &begun
        && begun.get("identity") != header.get("identity")
    {
        return Err(JobError::Mismatch(format!(
            "job {}'s checkpoint belongs to another modpack or language pair",
            job.record.id
        )));
    }
    if begun.is_some() {
        job.checkpoint.resume(header).map_err(io)?;
        return Ok(false);
    }
    job.checkpoint.start(header).map_err(io)?;
    // A fresh journal starts the conversation over too.
    TermLog::start(&job.dir).map_err(io)?;
    Ok(true)
}

/// Keep the record true to what happens while the run goes on: how many
/// calls it may make at once, and that a try got through. A failed write
/// here loses a preference or a label, never a paid row; the record is
/// written again when the run stops.
async fn follow(
    dir: &Path,
    record: &mut JobRecord,
    control: &JobControl,
    mut asked: tokio::sync::watch::Receiver<Option<usize>>,
) {
    let mut trying = control.is_trying();
    loop {
        tokio::select! {
            () = control.through(), if trying => {
                trying = false;
                record.begun();
                let _ = write_record(dir, record);
            }
            changed = asked.changed() => {
                // The control outlives its run, so the watch never closes
                // first.
                if changed.is_err() {
                    std::future::pending::<()>().await;
                }
                if let Some(limit) = *asked.borrow_and_update()
                    && record.options.max_concurrent != limit
                {
                    record.options.max_concurrent = limit;
                    let _ = write_record(dir, record);
                }
            }
        }
    }
}

/// The parts of one run, and what they share.
struct Stages<'a> {
    /// The job as the run found it. The parts write its journal and its
    /// files; the record is the run's to save.
    job: JobDir,
    fresh: bool,
    /// Its rows are to be read once more.
    again: bool,
    crew: Crew<'a>,
    control: &'a JobControl,
    told: &'a Told<'a>,
    events: EventSink<'a>,
    transport: TransportPolicy,
    /// The run's meter when it started.
    before: UsageTotals,
}

/// What a run translates, and what it goes by.
struct LaneRun<'r> {
    texts: &'r Texts<'r>,
    scenes: &'r [Scene],
    brief: Option<&'r Brief>,
    terms: &'r dyn TermSource,
    memory: Option<&'r TmMemory>,
    previous: Option<&'r Previous>,
    held: &'r Held,
    state: &'r CheckpointState,
}

impl Stages<'_> {
    async fn run(self, source: Source<'_>) -> Result<Ended, JobError> {
        let Source {
            files,
            scenes,
            pictures,
            pack,
            words,
            ..
        } = source;
        let stop = || self.control.is_stopping();
        let previous = Previous::load(&self.job.dir)?;
        if !self.fresh {
            (self.events)(&preparing("memory"));
            tokio::task::yield_now().await;
        }
        let mut replayed = self.replay()?;
        let read = match self.pictures(pictures).await {
            Ok(read) => read,
            Err(pause) => {
                let before = match replayed.state.completed {
                    true => Before::Finished,
                    false => Before::Unfinished,
                };
                return Ok(self.stopped(self.paused(pause), before));
            }
        };
        let (source, target) = (&self.job.record.source, &self.job.record.target);
        let drawn = read.files(source, target);
        let (with_pictures, their_scenes);
        let (files, scenes) = match drawn.is_empty() {
            true => (files, scenes),
            false => {
                with_pictures = [files, &drawn].concat();
                their_scenes = [scenes, &read.scenes(target)].concat();
                (&*with_pictures, &*their_scenes)
            }
        };
        // A killed run may have left the whole translation behind, and a
        // finished one always does: nothing of it goes to a translator again.
        let settled = match self.fresh {
            true => None,
            false => result::settled(&self.job, files)?,
        };
        let before = match (replayed.state.completed, &settled) {
            (false, _) => Before::Unfinished,
            (true, None) => Before::Finished,
            (true, Some(_)) => Before::Whole,
        };
        let stopped = |stop| self.stopped(stop, before);
        // Unreadable, its history stays for the review desk to report.
        let held = Review::new(&self.job).held().unwrap_or_default();
        let target = &self.job.record.target;
        let keeps = |file: &str, key: &str, source: &str| held.contains(file, key, source);
        let texts = Texts::of(files, target, keeps);
        // A row an earlier version keeps counts as installed: its names bind
        // the new rows, and nothing about it is asked again.
        let installed = previous
            .as_ref()
            .filter(|previous| previous.reused() > 0)
            .map(|previous| previous.as_installed(files));
        let installed = installed
            .as_deref()
            .map(|files| Texts::of(files, target, keeps));
        let open = installed
            .as_ref()
            .map_or(&texts.files, |texts| &texts.files);
        let wanted = settled.is_none() && matches!(words, Words::Job { .. });
        // Nor about one the memory answers.
        let remembered = match &words {
            Words::Job {
                glossary: JobGlossary::Fresh { .. },
                memory: Some(memory),
                ..
            } if wanted => self.remembered(open, memory),
            _ => None,
        };
        let open = remembered.as_deref().unwrap_or(open);
        let order = QuestOrder::read(Path::new(&self.job.record.modpack), files);
        let scenes = context::scenes(&texts.files, scenes, &order);
        let brief = match self.brief(open, &scenes, pack, wanted).await {
            Ok(brief) => brief,
            Err(pause) => return Ok(stopped(self.paused(pause))),
        };
        let (glossary, keyed);
        let mut keeps = None;
        let (terms, memory): (&dyn TermSource, Option<&TmMemory>) = match words {
            Words::Ready { terms, memory } => (terms, memory),
            Words::Job {
                glossary: given,
                store,
                memory,
            } => {
                keeps = store;
                let curated = match &given {
                    JobGlossary::Fresh { terms, .. }
                        if self.job.record.options.curate_terms && settled.is_none() =>
                    {
                        let brief = brief.as_ref();
                        let curated = match self.curate(terms, open, &scenes, brief, store).await? {
                            Ok(curated) => curated,
                            Err(stop) => return Ok(stopped(stop)),
                        };
                        // The journal has its decisions now.
                        replayed = self.replay()?;
                        curated
                    }
                    _ => Vec::new(),
                };
                let Some(kept) = given.keep(&self.job, curated, stop)? else {
                    return Ok(stopped(self.asked_to_stop()));
                };
                glossary = kept;
                keyed = memory.map(|memory| {
                    (self.events)(&preparing("memory"));
                    memory.with_terms(glossary.index().clone())
                });
                (&glossary, keyed.as_ref())
            }
        };
        let Replayed {
            state,
            cut,
            counted,
        } = replayed;
        let journaled = (!cut).then_some(state.usage);
        let ended = |outcome| Ended {
            outcome,
            before,
            journaled,
            counted,
        };
        let translated = settled.is_none();
        let outcome = match settled {
            Some(outcome) => outcome,
            None => {
                let lane = LaneRun {
                    texts: &texts,
                    scenes: &scenes,
                    brief: brief.as_ref(),
                    terms,
                    memory,
                    previous: previous.as_ref(),
                    held: &held,
                    state: &state,
                };
                self.translate(lane).await?
            }
        };
        if outcome.stop != Stop::Completed {
            return Ok(ended(outcome));
        }
        if stop() {
            let stop = self.asked_to_stop();
            return Ok(ended(LaneOutcome { stop, ..outcome }));
        }
        let depth = self.job.record.options.review;
        let review = finish::Review::of(depth, state, translated, self.again);
        let reviewer = self.crew.reviewer.unwrap_or(self.crew.translator);
        let finishing = Finishing {
            job: &self.job,
            texts: &texts,
            scenes: &scenes,
            brief: brief.map(|brief| brief.text()),
            terms,
            memory,
            store: keeps,
            reviewer,
            merger: self.crew.merger.unwrap_or(reviewer),
            control: self.control,
            events: self.events,
            transport: &self.transport,
            requests: &self.told.requests,
            before: self.before,
        };
        let outcome = finishing.run(outcome, review).await?;
        if outcome.stop == Stop::Completed && !drawn.is_empty() {
            self.look_over(pictures, read, &drawn, &outcome).await;
        }
        Ok(ended(outcome))
    }

    /// Those who may read a picture, the one for it first.
    fn seers(&self) -> Vec<&dyn TranslationModel> {
        let crew = &self.crew;
        [crew.pictures, crew.terms, crew.reviewer, crew.merger]
            .into_iter()
            .flatten()
            .chain([crew.translator])
            .collect()
    }

    /// Have the pictures looked at once more with what the job delivers for
    /// them.
    async fn look_over(
        &self,
        pictures: Pictures<'_>,
        read: Readings,
        files: &[LaneFile],
        outcome: &LaneOutcome,
    ) {
        let Some(open) = pictures.redraw else { return };
        let rows = file_outputs(&outcome.entries, files, &self.job.record.model);
        let texts = rows.iter().flat_map(|file| &file.fresh);
        let texts = texts.map(|(key, text)| (key.as_str(), text.as_str()));
        let run = ProofRun {
            drawn: pictures.drawn,
            store: pictures.store,
            open,
            models: &self.seers(),
            control: self.control,
            events: self.events,
            transport: &self.transport,
        };
        pictures::prove(&self.job, run, read, &texts.collect()).await;
    }

    /// What is drawn into the job's pictures, read by an earlier run or now.
    async fn pictures(&self, pictures: Pictures<'_>) -> Result<Readings, Pause> {
        let options = &self.job.record.options;
        let wanted = |drawn: &&Drawn| !options.leaves_out(&drawn.file);
        let drawn: Vec<&Drawn> = pictures.drawn.iter().filter(wanted).collect();
        let run = PicturesRun {
            drawn: &drawn,
            store: pictures.store,
            models: &self.seers(),
            control: self.control,
            events: self.events,
            transport: &self.transport,
        };
        pictures::read(&self.job, run).await
    }

    /// `files` with the lines the memory answers as installed; `None` when it
    /// answers none.
    fn remembered(&self, files: &[LaneFile], memory: &TmMemory) -> Option<Vec<LaneFile>> {
        let pair = LangPair::new(&self.job.record.source, &self.job.record.target);
        let answers: Vec<Entries> = files
            .iter()
            .map(|file| {
                let open = file.source.iter();
                let open = open.filter(|(key, _)| !file.existing.contains_key(*key));
                let open = open.map(|(key, text)| (key.as_str(), text.as_str()));
                memory.hits(&pair, open)
            })
            .collect::<Result<_, _>>()
            .ok()?;
        if answers.iter().all(|answers| answers.is_empty()) {
            return None;
        }
        let known = files.iter().zip(answers).map(|(file, answers)| {
            let mut file = file.clone();
            file.existing.extend(answers);
            file
        });
        Some(known.collect())
    }

    fn replay(&self) -> Result<Replayed, JobError> {
        let journal = &self.job.checkpoint;
        let io = |error| journal_error(&self.job, error);
        let (state, complete) = journal
            .replay(|| self.control.is_paused() || self.control.is_cancelled())
            .map_err(io)?;
        let mut state = state.unwrap_or_default();
        // An interrupted replay may stop between a submission and its end:
        // slow mode would ask about, and count, a batch it already collected.
        // Its open submissions come from the whole journal instead.
        if !complete {
            state.remote = journal.open_remote().map_err(io)?;
        }
        Ok(Replayed {
            state,
            cut: !complete,
            counted: self.control.meter().totals(),
        })
    }

    /// The brief of an earlier run, or, when `wanted`, a new one. One that
    /// can't be read is none.
    async fn brief(
        &self,
        files: &[LaneFile],
        scenes: &[Scene],
        pack: Option<&PackFacts>,
        wanted: bool,
    ) -> Result<Option<Brief>, Pause> {
        let tell = |brief: &Brief| {
            (self.events)(&LaneEvent::Brief {
                brief: brief.clone(),
            });
        };
        let saved = Brief::load(&self.job).ok().flatten();
        saved.iter().for_each(tell);
        if saved.is_some() || !wanted {
            return Ok(saved);
        }
        let run = BriefRun {
            files,
            scenes,
            pack,
            model: self.crew.terms.unwrap_or(self.crew.translator),
            control: self.control,
            events: self.events,
            transport: &self.transport,
        };
        let brief = brief::write(&self.job, run).await?;
        brief.iter().for_each(tell);
        Ok(brief)
    }

    /// Curate a fresh job's vocabulary: the rules it adds to the glossary,
    /// or why the run stops.
    async fn curate(
        &self,
        base: &RunGlossary,
        files: &[LaneFile],
        scenes: &[Scene],
        brief: Option<&Brief>,
        store: Option<&GlossaryStore>,
    ) -> Result<Result<Vec<TermRule>, Stop>, JobError> {
        let mut job = self.job.handle();
        let curation = curate_job(
            &mut job,
            base,
            CurateRun {
                files,
                scenes,
                brief,
                model: self.crew.terms.unwrap_or(self.crew.translator),
                control: self.control,
                events: self.events,
                store,
                transport: self.transport.clone(),
            },
        )
        .await?;
        Ok(match curation {
            Some(curation) => Ok(curation.entries.iter().map(LedgerEntry::rule).collect()),
            None => Err(match job.record.pause {
                Some(pause) if job.record.state == JobState::Paused => Stop::Paused(pause),
                _ => self.asked_to_stop(),
            }),
        })
    }

    /// Translate what is left.
    async fn translate(&self, run: LaneRun<'_>) -> Result<LaneOutcome, JobError> {
        let control = self.control;
        let job = &self.job;
        let log = TermLog::open(&job.dir);
        let mut options = job.record.options.clone();
        if let Some(limit) = control.concurrency() {
            options.max_concurrent = limit;
        }
        let config = LaneConfig {
            pair: LangPair::new(&job.record.source, &job.record.target),
            options,
            transport: self.transport.clone(),
            session: job.record.id.clone(),
        };
        let lane = Lane::new(
            &config,
            self.crew.translator,
            run.terms,
            run.memory,
            control,
            self.events,
            Some(&job.checkpoint),
            Some(run.state),
        )
        .with_scenes(run.scenes)
        .with_brief(run.brief)
        .with_terms(self.crew.terms, Some(&log))
        .with_spent(control.meter().totals().since(&self.before))
        .with_previous(run.previous)
        .with_held(Some(run.held));
        let outcome = {
            let mut asked = control.watch_concurrency();
            let ceiling = async {
                while asked.changed().await.is_ok() {
                    if let Some(limit) = *asked.borrow_and_update() {
                        lane.set_ceiling(limit);
                    }
                }
                std::future::pending::<()>().await;
            };
            tokio::select! {
                outcome = lane.run_texts(run.texts) => outcome,
                () = ceiling => unreachable!("a pending future never resolves"),
            }
        };
        // A try that got nothing leaves the last result standing.
        let settled = outcome.stop == Stop::Completed;
        if settled || (outcome.has_result() && !control.is_trying()) {
            result::write(job, &outcome)?;
        }
        Ok(outcome)
    }

    /// Why the run stops when no part of it says so itself.
    fn asked_to_stop(&self) -> Stop {
        if self.control.is_cancelled() {
            return Stop::Cancelled;
        }
        self.paused(by_hand())
    }

    fn paused(&self, pause: Pause) -> Stop {
        (self.events)(&LaneEvent::Paused {
            pause: pause.clone(),
        });
        Stop::Paused(pause)
    }

    /// The end of a run that stopped before its first line.
    fn stopped(&self, stop: Stop, before: Before) -> Ended {
        Ended {
            outcome: LaneOutcome {
                entries: Vec::new(),
                stats: Stats::default(),
                stop,
            },
            before,
            journaled: None,
            counted: UsageTotals::default(),
        }
    }
}

fn preparing(phase: &'static str) -> LaneEvent {
    LaneEvent::Preparing {
        phase,
        done: None,
        total: None,
    }
}

/// How long one finished line stays before the next is told.
const LINE_PACE: Duration = Duration::from_millis(200);
/// Finished lines that wait to be told; when more come, the older ones go.
const LINES_WAITING: usize = 40;

/// Passes a run's events on. It says from them how far the translation is,
/// spreads the finished lines of a call over the time until the next, and
/// remembers the last request's number: every part counts on from it.
struct Told<'a> {
    sink: EventSink<'a>,
    /// What the job used so far. Each part only knows its own calls.
    used: Box<dyn Fn() -> UsageTotals + Send + Sync + 'a>,
    requests: AtomicU64,
    lines: Mutex<Lines>,
    finished: Mutex<Finished>,
}

/// Finished lines, one after another.
#[derive(Default)]
struct Finished {
    waiting: VecDeque<LaneEvent>,
    told: Option<tokio::time::Instant>,
}

impl Finished {
    fn next(&mut self) -> Option<LaneEvent> {
        if self.told.is_some_and(|told| told.elapsed() < LINE_PACE) {
            return None;
        }
        let event = self.waiting.pop_front()?;
        self.told = Some(tokio::time::Instant::now());
        Some(event)
    }
}

#[derive(Default)]
struct Lines {
    done: HashMap<String, usize>,
    total: Option<usize>,
}

impl<'a> Told<'a> {
    fn new(sink: EventSink<'a>, used: impl Fn() -> UsageTotals + Send + Sync + 'a) -> Self {
        Told {
            sink,
            used: Box::new(used),
            requests: AtomicU64::new(0),
            lines: Mutex::default(),
            finished: Mutex::default(),
        }
    }

    fn finished(&self) -> MutexGuard<'_, Finished> {
        self.finished.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Tells the lines that wait, for as long as it is polled.
    async fn pace(&self) {
        loop {
            tokio::time::sleep(LINE_PACE).await;
            let next = self.finished().next();
            if let Some(event) = next {
                (self.sink)(&event);
            }
        }
    }

    fn hear(&self, event: &LaneEvent) {
        if matches!(event, LaneEvent::Usage { .. }) {
            let usage = (self.used)();
            return (self.sink)(&LaneEvent::Usage { usage });
        }
        match event {
            LaneEvent::EntryDone { .. } => {
                let next = {
                    let mut finished = self.finished();
                    finished.waiting.push_back(event.clone());
                    if finished.waiting.len() > LINES_WAITING {
                        finished.waiting.pop_front();
                    }
                    finished.next()
                };
                return next.iter().for_each(self.sink);
            }
            // The line as it was is no news any more.
            LaneEvent::Corrected { file, key, .. } => {
                let same = |line: &LaneEvent| {
                    matches!(line, LaneEvent::EntryDone { file: of, key: at, .. }
                        if of == file && at == key)
                };
                self.finished().waiting.retain(|line| !same(line));
            }
            _ => {}
        }
        let stage = match event {
            LaneEvent::BatchStarted { request_id, .. } => {
                self.requests.fetch_max(*request_id, Ordering::Relaxed);
                None
            }
            LaneEvent::Progress { file, done, .. } => {
                let mut lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
                lines.done.insert(file.clone(), *done);
                let done = lines.done.values().sum();
                lines.total.map(|total| (Stage::Translate, done, total))
            }
            LaneEvent::Plan { total, settled } => {
                let mut lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
                lines.total = Some(*total);
                Some((Stage::Translate, *settled, *total))
            }
            _ => None,
        };
        (self.sink)(event);
        if let Some((stage, done, total)) = stage {
            (self.sink)(&LaneEvent::Stage { stage, done, total });
        }
    }
}

/// The export's view of a run: per file, what this run produced (`fresh`,
/// with its origin) and everything the pack ends up with (`full`).
pub fn file_outputs(entries: &[EntryResult], files: &[LaneFile], model: &str) -> Vec<FileOutput> {
    let mut outputs: IndexMap<&str, FileOutput> = IndexMap::new();
    let by_path: IndexMap<&str, &LaneFile> = files.iter().map(|f| (f.path.as_str(), f)).collect();
    for entry in entries {
        let Some(text) = entry.translated_text.as_deref().filter(|t| !t.is_empty()) else {
            continue;
        };
        if matches!(entry.status, EntryStatus::Failed | EntryStatus::Pending) {
            continue;
        }
        let Some(file) = by_path.get(entry.file.as_str()) else {
            continue;
        };
        let output = outputs
            .entry(entry.file.as_str())
            .or_insert_with(|| FileOutput {
                source_path: file.path.clone(),
                fresh: Entries::new(),
                full: Entries::new(),
                namespace: file.namespace.clone(),
                source: Entries::new(),
                origins: IndexMap::new(),
            });
        output.full.insert(entry.key.clone(), text.to_owned());
        let origin = match entry.status {
            EntryStatus::Passed | EntryStatus::Warning => {
                Some((Origin::Model, Some(model.to_owned())))
            }
            // A previous row's maker comes from the job's decision; see
            // `review::materialize`.
            EntryStatus::TmHit | EntryStatus::Previous => Some((Origin::Tm, None)),
            _ => None,
        };
        if let Some(origin) = origin {
            output.fresh.insert(entry.key.clone(), text.to_owned());
            output
                .source
                .insert(entry.key.clone(), entry.source_text.clone());
            output.origins.insert(entry.key.clone(), origin);
        }
    }
    outputs.into_values().collect()
}

/// Write the resource pack and the overrides `job` delivers, `moru.lock`
/// beside them.
pub fn export(
    job: &JobDir,
    out: &str,
    files: &[LaneFile],
) -> Result<GenerationResult, ReviewError> {
    Review::new(job).materialize(&output_config(job, out)?, files)
}

/// How an export of `job` into the folder `out` is written.
pub fn output_config(job: &JobDir, out: &str) -> Result<OutputConfig, ReviewError> {
    let record = &job.record;
    let options = &record.options;
    let pair = LangPair::new(&record.source, &record.target);
    let mut config = OutputConfig::new(&record.modpack, out);
    config.source_locale.clone_from(&record.source);
    config.target_locale.clone_from(&record.target);
    config.model = Some(record.model.clone());
    config.glossary = job
        .load_glossary(&pair)?
        .map(|terms| glossary_version(terms.rules()));
    config
        .minecraft_version
        .clone_from(&options.minecraft_version);
    config.pack_format = output::pack_format_for_minecraft_version(
        options.minecraft_version.as_deref(),
        config.pack_format,
    );
    Ok(config)
}
