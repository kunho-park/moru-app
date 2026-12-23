//! A job end to end: scan output in, lane run against the durable record,
//! results and the resource pack out.

use std::path::Path;

use indexmap::IndexMap;
use moru_core::entry::in_target_language;
use moru_core::glossary::LangPair;
use moru_core::handlers::Handler;
use moru_core::lock::Origin;
use moru_core::output::{self, FileOutput, GenerationResult, OutputConfig};
use moru_core::parsers::Entries;
use moru_core::scanner::ScanResult;
use moru_core::scene::Scene;
use serde_json::json;

use crate::finish::Reviewers;
use crate::job::{
    JobControl, JobDir, JobError, JobRecord, JobState, UsageTotals, identity, write_record,
};
use crate::lane::{
    EntryResult, EntryStatus, EventSink, Lane, LaneConfig, LaneFile, LaneOutcome, Stop,
    TransportPolicy,
};
use crate::model::TranslationModel;
use crate::sources::{TermSource, TmMemory};
use crate::terms::TermLog;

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
    /// What this run spent before the lane, such as its curation: already
    /// journaled and in the record, shown with the lane's own calls.
    pub spent: UsageTotals,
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

/// Run (or resume) `job`. A job with a checkpoint resumes: what it already
/// paid for is settled from the journal and never sent again.
pub async fn run_job(job: &mut JobDir, run: JobRun<'_>) -> Result<LaneOutcome, JobError> {
    run_job_with_terms(job, run, TermsRun::default()).await
}

/// [`run_job`] with the term desk's model and what the run already spent.
pub async fn run_job_with_terms(
    job: &mut JobDir,
    run: JobRun<'_>,
    terms: TermsRun<'_>,
) -> Result<LaneOutcome, JobError> {
    let crew = Crew {
        terms,
        ..Crew::default()
    };
    run_whole_job(job, run, crew).await
}

/// What a run has besides its translators.
#[derive(Clone, Copy, Default)]
pub struct Crew<'a> {
    pub terms: TermsRun<'a>,
    pub reviewers: Reviewers<'a>,
    /// What the scan knows of where a map's rows show.
    pub scenes: &'a [Scene],
    /// What the pack says about itself, for its brief.
    pub pack: Option<&'a PackFacts>,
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

/// Run (or resume) `job` to its end: brief, terms, translation, and the
/// review its options ask for ([`crate::finish`]).
pub async fn run_whole_job(
    job: &mut JobDir,
    run: JobRun<'_>,
    crew: Crew<'_>,
) -> Result<LaneOutcome, JobError> {
    let terms = crew.terms;
    let _guard = crate::review::lock_job(job)?;
    // Subscribed before it is read, so a change in between still arrives.
    let mut asked = run.control.watch_concurrency();
    if let Some(limit) = *asked.borrow_and_update() {
        job.record.options.max_concurrent = limit;
    }
    let record = job.record.clone();
    if run.model.id() != record.model {
        return Err(JobError::Mismatch(format!(
            "job {} translates with {}, not {}",
            record.id,
            record.model,
            run.model.id()
        )));
    }
    let header = checkpoint_header(&record);
    if job.checkpoint.exists() {
        (run.events)(&crate::LaneEvent::Preparing {
            phase: "memory",
            done: None,
            total: None,
        });
        tokio::task::yield_now().await;
    }
    let (mut resume, replay_complete) = job
        .checkpoint
        .replay(|| run.control.is_paused() || run.control.is_cancelled())
        .map_err(|e| JobError::Io(job.checkpoint.path().to_owned(), e))?;
    // An interrupted replay may stop between a submission and its end: slow
    // mode would ask about, and count, a batch it already collected. Its
    // open submissions come from the whole journal instead.
    if !replay_complete && let Some(state) = &mut resume {
        state.remote = job
            .checkpoint
            .open_remote()
            .map_err(|e| JobError::Io(job.checkpoint.path().to_owned(), e))?;
    }
    if let Some(state) = &resume
        && state.identity() != header["identity"].as_str()
    {
        return Err(JobError::Mismatch(format!(
            "job {}'s checkpoint belongs to another modpack or language pair",
            record.id
        )));
    }
    // Rows decided before the run to keep an earlier version's translation;
    // a resume keeps exactly the same ones.
    let previous = crate::previous::Previous::load(&job.dir)?;
    // Unreadable, its history stays for the review desk to report.
    let held = crate::review::Review::new(job).held().unwrap_or_default();
    let path = job.checkpoint.path().to_path_buf();
    let log = match &resume {
        Some(_) => job.checkpoint.resume(header),
        None => job.checkpoint.start(header),
    }
    .map_err(|e| JobError::Io(path.clone(), e))
    .and_then(|()| {
        // A fresh journal starts the conversation over too.
        if resume.is_none() {
            TermLog::start(&job.dir).map_err(|e| JobError::Io(path.clone(), e))
        } else {
            Ok(TermLog::open(&job.dir))
        }
    })?;

    if !run.control.is_trying() {
        job.record.begun();
        job.save()?;
    }

    let scenes = crate::context::scenes(run.files, crew.scenes);
    let brief = crate::brief::Brief::load(job)?;

    let config = LaneConfig {
        pair: LangPair::new(&record.source, &record.target),
        options: record.options.clone(),
        transport: run.transport,
        session: record.id.clone(),
    };
    let lane = Lane::new(
        &config,
        run.model,
        run.terms,
        run.memory,
        run.control,
        run.events,
        Some(&job.checkpoint),
        resume.as_ref(),
    )
    .with_terms(terms.model, Some(&log))
    .with_spent(terms.spent)
    .with_previous(previous.as_ref())
    .with_held(Some(&held))
    .with_brief(brief.as_ref())
    .with_scenes(&scenes);
    let outcome = {
        let (dir, saved, lane) = (&job.dir, &mut job.record, &lane);
        let mut trying = run.control.is_trying();
        let follow = async move {
            // A failed write here loses a preference or a label, never a paid
            // row; the record is written again when the run stops.
            loop {
                tokio::select! {
                    () = run.control.through(), if trying => {
                        trying = false;
                        saved.begun();
                        let _ = write_record(dir, saved);
                    }
                    changed = asked.changed() => {
                        // The control outlives its run, so the watch never
                        // closes first.
                        if changed.is_err() {
                            std::future::pending::<()>().await;
                        }
                        let Some(limit) = *asked.borrow_and_update() else {
                            continue;
                        };
                        lane.set_ceiling(limit);
                        if saved.options.max_concurrent != limit {
                            saved.options.max_concurrent = limit;
                            let _ = write_record(dir, saved);
                        }
                    }
                }
            }
        };
        tokio::select! {
            outcome = lane.run(run.files) => outcome,
            () = follow => unreachable!("it follows until the lane ends"),
        }
    };

    let (state, reason) = match &outcome.stop {
        Stop::Completed => (JobState::Completed, None),
        Stop::Paused(pause) => (JobState::Paused, Some(pause.reason.as_str())),
        Stop::Cancelled => (JobState::Cancelled, None),
    };
    job.checkpoint
        .record_end(state.as_str(), reason, None)
        .map_err(|e| JobError::Io(path.clone(), e))?;
    if state == JobState::Completed {
        // Nothing was left to ask the provider for.
        run.control.let_through();
    }
    let tried = run.control.is_trying();
    let pause = match &outcome.stop {
        Stop::Paused(pause) => Some(pause.clone()),
        _ => None,
    };
    job.record.ended(state, pause, tried);
    // The journal holds every call this job made, this run's curation
    // included; without a full replay the record does.
    job.record.usage = if replay_complete {
        resume.as_ref().map(|s| s.usage).unwrap_or_default()
    } else {
        record.usage
    };
    job.record.usage.add(&lane.own_usage());
    // A try that got nothing leaves the last result standing.
    if outcome.has_result() && !tried {
        job.write_result(&json!({
            "job": job.record.id,
            // Kept for readers of older results, which named the prompt.
            "artifact": null,
            "stop": outcome.stop,
            "stats": outcome.stats,
            "entries": outcome.entries,
        }))?;
    }
    job.save()?;
    Ok(outcome)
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

/// Write the resource pack and overrides for a run, `moru.lock` beside them.
pub fn export(
    job: &JobRecord,
    out: &str,
    glossary: Option<String>,
    entries: &[EntryResult],
    files: &[LaneFile],
) -> std::io::Result<GenerationResult> {
    let mut config = OutputConfig::new(&job.modpack, out);
    config.source_locale.clone_from(&job.source);
    config.target_locale.clone_from(&job.target);
    config.model = Some(job.model.clone());
    config.glossary = glossary;
    config
        .minecraft_version
        .clone_from(&job.options.minecraft_version);
    config.pack_format = output::pack_format_for_minecraft_version(
        job.options.minecraft_version.as_deref(),
        config.pack_format,
    );
    output::generate(&config, &file_outputs(entries, files, &job.model))
}
