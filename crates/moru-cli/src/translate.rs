//! `moru translate`: translate a modpack's language files as a durable job,
//! then export the resource pack with `moru.lock`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{GlossaryStore, LangPair, vanilla};
use moru_core::scanner::Scanner;
use moru_translate::job::now_ms;
use moru_translate::prompt::{SpeechLevel, TermStyle};
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneEvent, MockScript,
    ScriptedModel, Stop, TranslationModel, TransportPolicy,
};
use serde_json::json;

#[derive(Args)]
pub struct TranslateArgs {
    /// The modpack folder. Optional with `--resume` (the job knows it).
    modpack: Option<PathBuf>,
    /// Target locale (xx_yy).
    #[arg(long)]
    target: Option<String>,
    /// Source locale (xx_yy).
    #[arg(long, default_value = "en_us")]
    source: String,
    /// `provider/model`, e.g. `anthropic/claude-sonnet-4-5`.
    #[arg(long)]
    model: Option<String>,
    /// Continue a paused or interrupted job; what it already translated is
    /// never sent again.
    #[arg(long)]
    resume: Option<String>,
    /// Answer with a scripted model instead of a provider (JSON script:
    /// `{"turns": [...], "then": "echo"}`).
    #[arg(long)]
    mock: Option<PathBuf>,
    /// Where jobs live (default: `<moru data dir>/jobs`).
    #[arg(long)]
    jobs_dir: Option<PathBuf>,
    /// Export directory (default: the job's `export/`).
    #[arg(long)]
    out: Option<PathBuf>,
    /// The user glossary store; without it, the game's own terms only.
    #[arg(long)]
    glossary_dir: Option<PathBuf>,
    /// Speech level for Korean: auto, polite, banmal, hage.
    #[arg(long, default_value = "auto")]
    speech_level: String,
    /// Terms without an established name: auto, translate, transliterate.
    #[arg(long, default_value = "auto")]
    term_style: String,
    /// Provider calls at once.
    #[arg(long, default_value_t = 15)]
    max_concurrent: usize,
    /// Progress as JSON lines on stdout instead of text on stderr.
    #[arg(long)]
    json: bool,
}

fn jobs_dir(args: &TranslateArgs) -> Result<PathBuf, String> {
    if let Some(dir) = &args.jobs_dir {
        return Ok(dir.clone());
    }
    let store =
        moru_llm::AuthStore::open().map_err(|e| format!("finding the moru data directory: {e}"))?;
    Ok(store.data_dir().join("jobs"))
}

fn new_job(args: &TranslateArgs, root: &Path) -> Result<JobDir, String> {
    let modpack = args
        .modpack
        .as_ref()
        .ok_or("a modpack folder is required")?;
    let target = args.target.clone().ok_or("--target is required")?;
    let model = args.model.clone().ok_or("--model is required")?;
    if !model.contains('/') {
        return Err(format!("--model must be provider/model, not `{model}`"));
    }
    let modpack =
        std::fs::canonicalize(modpack).map_err(|e| format!("{}: {e}", modpack.display()))?;
    let options = JobOptions {
        speech_level: SpeechLevel::parse(&args.speech_level)
            .ok_or_else(|| format!("unknown speech level `{}`", args.speech_level))?,
        term_style: TermStyle::parse(&args.term_style)
            .ok_or_else(|| format!("unknown term style `{}`", args.term_style))?,
        max_concurrent: args.max_concurrent.max(1),
        ..JobOptions::default()
    };
    let now = now_ms();
    let record = JobRecord {
        id: String::new(),
        modpack: modpack.to_string_lossy().into_owned(),
        source: args.source.to_lowercase(),
        target: target.to_lowercase(),
        model,
        options,
        state: JobState::Running,
        pause: None,
        usage: Default::default(),
        created_ms: now,
        updated_ms: now,
    };
    JobDir::create(root, record).map_err(|e| e.to_string())
}

fn resumed_job(args: &TranslateArgs, root: &Path, id: &str) -> Result<JobDir, String> {
    let job = JobDir::open(root, id).map_err(|e| e.to_string())?;
    let record = &job.record;
    if let Some(model) = &args.model
        && *model != record.model
    {
        return Err(format!(
            "job {id} translates with {}, not {model}",
            record.model
        ));
    }
    if let Some(target) = &args.target
        && target.to_lowercase() != record.target
    {
        return Err(format!(
            "job {id} translates into {}, not {target}",
            record.target
        ));
    }
    Ok(job)
}

fn model_for(args: &TranslateArgs, id: &str) -> Result<Box<dyn TranslationModel>, String> {
    if let Some(path) = &args.mock {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let script: MockScript = serde_json::from_str(&text)
            .map_err(|e| format!("{} is not a mock script: {e}", path.display()))?;
        return Ok(Box::new(ScriptedModel::from_script(id, script)));
    }
    let (provider, model) = id
        .split_once('/')
        .ok_or("the model must be provider/model")?;
    let mut builder = moru_llm::client(provider, model);
    if let Ok(store) = moru_llm::AuthStore::open() {
        builder = builder.auth(&store);
    }
    Ok(Box::new(builder.build().map_err(|e| e.to_string())?))
}

fn glossary_for(args: &TranslateArgs, pair: &LangPair) -> RunGlossary {
    match &args.glossary_dir {
        Some(dir) => GlossaryStore::new(dir).run_glossary(pair, true),
        None => RunGlossary::new(
            pair.clone(),
            vanilla::rules(pair)
                .map(|rules| rules.to_vec())
                .unwrap_or_default(),
        ),
    }
}

fn print_event(event: &LaneEvent, json_lines: bool) {
    if json_lines {
        let line = serde_json::to_string(event).expect("an event serializes");
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{line}");
        return;
    }
    let mut stderr = std::io::stderr().lock();
    let _ = match event {
        LaneEvent::Plan { total, settled } => {
            writeln!(stderr, "{settled}/{total} entries already settled")
        }
        LaneEvent::Progress { file, done, total } => writeln!(stderr, "{done}/{total} {file}"),
        LaneEvent::EntryFailed { file, key, errors } => {
            writeln!(stderr, "failed {file} {key}: {}", errors.join("; "))
        }
        LaneEvent::Paused { pause } => writeln!(stderr, "paused: {:?}", pause.reason),
        _ => Ok(()),
    };
}

pub fn run(args: TranslateArgs) -> Result<ExitCode, String> {
    let root = jobs_dir(&args)?;
    let mut job = match &args.resume {
        Some(id) => resumed_job(&args, &root, id)?,
        None => new_job(&args, &root)?,
    };
    let record = job.record.clone();
    let pair = LangPair::new(&record.source, &record.target);
    let scan = Scanner::new(&record.source, &record.target, &[])
        .scan(Path::new(&record.modpack))
        .map_err(|e| e.to_string())?;
    let (files, unsupported) = moru_translate::lane_files(&scan);
    let model = model_for(&args, &record.model)?;
    let terms = glossary_for(&args, &pair);
    let control = JobControl::new();
    let json_lines = args.json;
    let events = move |event: &LaneEvent| print_event(event, json_lines);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("starting the async runtime: {e}"))?;
    let outcome = runtime
        .block_on(moru_translate::run_job(
            &mut job,
            JobRun {
                files: &files,
                model: model.as_ref(),
                terms: &terms,
                memory: None,
                control: &control,
                events: &events,
                transport: TransportPolicy::default(),
            },
        ))
        .map_err(|e| e.to_string())?;

    let out = args.out.clone().unwrap_or_else(|| job.dir.join("export"));
    let generated = moru_translate::export(
        &record.modpack,
        &out.to_string_lossy(),
        &pair,
        &record.model,
        &outcome.entries,
        &files,
    )
    .map_err(|e| e.to_string())?;

    let summary = json!({
        "job": job.record.id,
        "state": job.record.state,
        "pause": match &outcome.stop { Stop::Paused(pause) => json!(pause), _ => json!(null) },
        "stats": outcome.stats,
        "usage": job.record.usage,
        "unsupported_files": unsupported,
        "export": {
            "resourcepack_files": generated.resourcepack_files,
            "override_files": generated.override_files,
            "lock": generated.lock_path,
            "errors": generated.errors,
        },
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).expect("a summary serializes")
    );
    Ok(if generated.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
