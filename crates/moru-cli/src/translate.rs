//! `moru translate`: translate a modpack or a map as a durable job, then
//! export the resource pack and overrides with `moru.lock` beside them, or a
//! translated copy of the map.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use moru_core::glossary::store::is_locale;
use moru_core::scanner::{Scanner, minecraft_version};
use moru_core::world;
use moru_translate::job::now_ms;
use moru_translate::prompt::{SpeechLevel, TermStyle};
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneEvent, MockScript,
    ScriptedModel, Stop, TmMemory, TranslationModel, TransportPolicy,
};
use serde_json::json;

#[derive(Args)]
pub struct TranslateArgs {
    /// The modpack folder, or a map's world folder or zip. Optional with
    /// `--resume` (the job knows it).
    modpack: Option<PathBuf>,
    /// Target Minecraft locale.
    #[arg(long)]
    target: Option<String>,
    /// Source Minecraft locale (default: en_us).
    #[arg(long)]
    source: Option<String>,
    /// `provider/model`, e.g. `anthropic/claude-sonnet-4-5`, or
    /// `claude-code/haiku` for the Claude Code installed here.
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
    /// moru's data directory: jobs, the glossary store and the translation
    /// memory live under it (default `$MORU_DATA_DIR`, else the per-user
    /// data directory).
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Export directory (default: the job's `export/`). A map's copy goes
    /// into it; a new path is the copy itself, a zip when it ends in `.zip`.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Neither read nor fill the translation memory.
    #[arg(long)]
    no_tm: bool,
    /// Game release for pack output and vanilla terms; otherwise use the launcher's version.
    #[arg(long)]
    minecraft_version: Option<String>,
    /// Do not fetch vanilla terms. Model calls are unaffected.
    #[arg(long)]
    offline: bool,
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

fn new_job(args: &TranslateArgs, root: &Path) -> Result<JobDir, String> {
    let modpack = args
        .modpack
        .as_ref()
        .ok_or("a modpack folder or a map is required")?;
    let source = args
        .source
        .as_deref()
        .unwrap_or("en_us")
        .to_ascii_lowercase();
    let target = args
        .target
        .as_deref()
        .ok_or("--target is required")?
        .to_ascii_lowercase();
    if !is_locale(&source) || !is_locale(&target) || source == target {
        return Err(format!(
            "choose two different Minecraft locales: {source} → {target}"
        ));
    }
    let model = args.model.as_deref().ok_or("--model is required")?;
    let model = moru_llm::registry::full_name(model);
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
        minecraft_version: args
            .minecraft_version
            .clone()
            .or_else(|| minecraft_version::detect(&modpack)),
        no_tm: args.no_tm,
        map: world::holds_save(&modpack)?,
        ..JobOptions::default()
    };
    let now = now_ms();
    let record = JobRecord {
        id: String::new(),
        modpack: modpack.to_string_lossy().into_owned(),
        source,
        target,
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
    if args
        .source
        .as_ref()
        .is_some_and(|source| !source.eq_ignore_ascii_case(&record.source))
    {
        return Err(format!("job {id} translates from {}", record.source));
    }
    if let Some(version) = &args.minecraft_version
        && record.options.minecraft_version.as_ref() != Some(version)
    {
        return Err(format!(
            "--minecraft-version cannot change on resume of job {id}"
        ));
    }
    if let Some(model) = args.model.as_deref().map(moru_llm::registry::full_name)
        && model != record.model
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

/// The model, and the sign-ins it uses.
type Connected = (Box<dyn TranslationModel>, Option<moru_llm::AuthStore>);

fn model_for(args: &TranslateArgs, id: &str) -> Result<Connected, String> {
    if let Some(path) = &args.mock {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let script: MockScript = serde_json::from_str(&text)
            .map_err(|e| format!("{} is not a mock script: {e}", path.display()))?;
        return Ok((Box::new(ScriptedModel::from_script(id, script)), None));
    }
    let (provider, model) = id
        .split_once('/')
        .ok_or("the model must be provider/model")?;
    let mut builder = moru_llm::client(provider, model);
    let store = moru_llm::AuthStore::open().ok();
    if let Some(store) = &store {
        builder = builder.auth(store);
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    if let Some(account) = client.claude_code() {
        eprintln!("{}", crate::auth::who_pays(account));
    }
    Ok((Box::new(client), store))
}

/// Claude Code runs in process groups of its own, which the terminal's Ctrl-C
/// does not reach.
#[cfg(unix)]
async fn stop_with_the_terminal() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut interrupt), Ok(mut terminate), Ok(mut hangup)) = (
        signal(SignalKind::interrupt()),
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        return;
    };
    let code = tokio::select! {
        _ = interrupt.recv() => 130,
        _ = terminate.recv() => 143,
        _ = hangup.recv() => 129,
    };
    moru_llm::claude_code::stop_all();
    std::process::exit(code);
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
        LaneEvent::Preparing {
            phase,
            done: Some(done),
            total: Some(total),
        } => {
            writeln!(stderr, "{phase}: {done}/{total}")
        }
        LaneEvent::Preparing { phase, .. } => writeln!(stderr, "{phase}"),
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
    let data = crate::glossary::data_dir(args.data_dir.as_deref())?;
    let root = data.join("jobs");
    let mut job = match &args.resume {
        Some(id) => resumed_job(&args, &root, id)?,
        None => new_job(&args, &root)?,
    };
    if args.no_tm {
        job.record.options.no_tm = true;
    }
    let mut record = job.record.clone();
    let scan = Scanner::new(&record.source, &record.target, &[])
        .scan(Path::new(&record.modpack))
        .map_err(|e| e.to_string())?;
    let (files, unsupported) =
        moru_translate::lane_files(&scan, record.options.minecraft_version.as_deref());
    // A resumed job may leave parts of the pack out.
    let parted = moru_translate::scope::part(
        &scan.mods,
        &record.target,
        &mut record.options,
        files,
        unsupported,
    );
    let (files, unsupported) = (parted.files, parted.unsupported);
    job.record
        .options
        .left_out
        .clone_from(&record.options.left_out);
    let (model, store) = model_for(&args, &record.model)?;
    let terms =
        moru_runtime::job_glossary(&data, &job, args.offline || args.mock.is_some(), &files)?;
    let memory = if record.options.no_tm {
        None
    } else {
        Some(TmMemory::new(
            moru_runtime::open_memory(&data)?,
            terms.rules(),
        ))
    };
    let control = JobControl::new();
    let json_lines = args.json;
    let events = move |event: &LaneEvent| print_event(event, json_lines);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("starting the async runtime: {e}"))?;
    let provider = record.model.split('/').next().unwrap_or_default();
    #[cfg(unix)]
    if provider == moru_llm::claude_code::PROVIDER {
        runtime.spawn(stop_with_the_terminal());
    }
    let outcome = runtime
        .block_on(moru_translate::run_job(
            &mut job,
            JobRun {
                files: &files,
                model: model.as_ref(),
                terms: &terms,
                memory: memory.as_ref(),
                control: &control,
                events: &events,
                transport: TransportPolicy::default(),
            },
        ))
        .map_err(|e| e.to_string())?;
    if let Some(why) = store.and_then(|store| store.unsaved(provider)) {
        eprintln!(
            "the renewed {provider} sign-in could not be saved ({why}): run `moru auth login {provider}` before the next run"
        );
    }

    let map = record.options.map;
    // Half a map is no copy to play, and it would take the finished one's place.
    let copied = (map && outcome.stop == Stop::Completed)
        .then(|| {
            let own = job.dir.join("export");
            if args.out.is_none() {
                std::fs::create_dir_all(&own).map_err(|e| format!("{}: {e}", own.display()))?;
            }
            moru_runtime::export_map(&job, args.out.as_ref().unwrap_or(&own))
        })
        .transpose()?;
    let out = args.out.clone().unwrap_or_else(|| job.dir.join("export"));
    let generated = (!map && outcome.has_result())
        .then(|| {
            moru_translate::export(
                &record,
                &out.to_string_lossy(),
                Some(memory.as_ref().map_or_else(
                    || moru_translate::glossary_version(terms.rules()),
                    |m| m.glossary_version().to_owned(),
                )),
                &outcome.entries,
                &files,
            )
        })
        .transpose()
        .map_err(|e| e.to_string())?;

    let summary = json!({
        "job": job.record.id,
        "state": job.record.state,
        "pause": match &outcome.stop { Stop::Paused(pause) => json!(pause), _ => json!(null) },
        "stats": outcome.stats,
        "usage": job.record.usage,
        "unsupported_files": unsupported,
        "export": generated.as_ref().map(|generated| json!({
            "resourcepack_files": generated.resourcepack_files,
            "override_files": generated.override_files,
            "lock": generated.lock_path,
            "left_out": generated.left_out,
            "refused": generated.refused,
        })),
        "map": copied,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).expect("a summary serializes")
    );
    let whole = copied.is_some_and(|map| map.withheld.is_empty())
        || generated.is_some_and(|g| g.left_out.is_empty() && g.refused.is_empty());
    Ok(if whole && outcome.stats.failed_entries == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
