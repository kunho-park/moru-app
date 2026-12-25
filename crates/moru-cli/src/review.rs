//! Review an existing job: have a model read it over, or change it by hand.
//! Whatever changes a translation can be undone.

use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use moru_core::scanner::Scanner;
use moru_runtime::pictures::FontShelf;
use moru_translate::job::JobDir;
use moru_translate::review::{ManualEdit, Review, ReviewFilter, ReviewPreview, RowId};
use moru_translate::{Pictures, Quality, ReviewDepth, Stop, finished_files};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;

use crate::glossary::data_dir;
use crate::whole::{self, Inputs, RunArgs, model_id};

#[derive(Args)]
pub struct ReviewArgs {
    /// ID reported by `translate`.
    job: String,
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: ReviewCommand,
}

#[derive(Subcommand)]
enum ReviewCommand {
    /// Have a model read the finished translation over and correct it, in
    /// one go. What it changed is one batch that `undo` takes back; what a
    /// person wrote stays.
    #[command(long_flag = "all")]
    All {
        /// Read every sentence (`full`), or the lines a check doubts
        /// (`flagged`).
        #[arg(long, value_parser = whole::depth, default_value = "full")]
        review: ReviewDepth,
        #[command(flatten)]
        run: RunArgs,
    },
    /// List rows with their stable ID, current text, issues and revision.
    List {
        #[arg(long, default_value = "all", value_parser = filter)]
        filter: ReviewFilter,
    },
    /// Preview a literal replacement in the current translations.
    Replace {
        find: String,
        replacement: String,
        #[arg(long, default_value = "all", value_parser = filter)]
        filter: ReviewFilter,
    },
    /// Preview hand edits from a JSON array of {id, text}.
    Edit { edits: PathBuf },
    /// Ask the job's model for new translations of selected row IDs. Does not apply them.
    Retranslate { rows: PathBuf },
    /// Apply a saved preview. With --rows, apply only the listed row IDs.
    Apply {
        preview: PathBuf,
        #[arg(long)]
        rows: Option<PathBuf>,
    },
    /// List applied and undone batches.
    Batches,
    /// Revert a batch if no later edits to those rows conflict.
    Undo { batch: u64 },
    /// Write the reviewed result to a fresh directory. A map's copy goes into
    /// an existing one; a new path is the copy itself, a zip when it ends in
    /// `.zip`.
    Export { out: PathBuf },
}

fn filter(name: &str) -> Result<ReviewFilter, String> {
    match name {
        "all" => Ok(ReviewFilter::All),
        "failed" => Ok(ReviewFilter::Failed),
        "warning" => Ok(ReviewFilter::Warning),
        "pending" => Ok(ReviewFilter::Pending),
        _ => Err("use all, failed, warning or pending".into()),
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_reader(BufReader::new(f)).map_err(|e| format!("{}: {e}", path.display()))
}

fn print<T: Serialize>(value: &T) -> Result<ExitCode, String> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value).map_err(|e| e.to_string())?;
    writeln!(stdout).map_err(|e| e.to_string())?;
    Ok(ExitCode::SUCCESS)
}

/// Review a finished job over the rows it has: the pack may be another
/// version by now, or gone.
fn read_over(
    data: &Path,
    job: &mut JobDir,
    depth: ReviewDepth,
    args: &RunArgs,
) -> Result<ExitCode, String> {
    let files = finished_files(job)
        .map_err(|e| e.to_string())?
        .ok_or("this job is not finished: `moru translate --resume` takes it to its end")?;
    if depth.is_off() {
        return Err("--review off reads nothing".to_owned());
    }
    let record = &mut job.record;
    record.options.review = depth;
    if let Some(model) = &args.review_model {
        let model = model_id(model, "--review-model")?;
        record.options.review_model = Some(model).filter(|id| *id != record.model);
    }
    // What a map's lines belong to is only in the map.
    let scan = record.options.map.then(|| {
        Scanner::new(&record.source, &record.target, &[]).scan(Path::new(&record.modpack))
    });
    let scenes = match scan {
        Some(Ok(scan)) => scan.scenes,
        _ => Vec::new(),
    };
    let inputs = Inputs {
        data,
        files: &files,
        scenes: &scenes,
        pictures: Pictures::default(),
        pack: None,
        again: true,
    };
    let expected = whole::expect(job, &inputs)?;
    if !args.json {
        eprintln!("job {}: about {}", job.record.id, whole::summed(&expected));
    }
    let outcome = whole::run(job, &inputs, args)?;
    print(&json!({
        "job": job.record.id,
        "state": job.record.state,
        "pause": match &outcome.stop { Stop::Paused(pause) => json!(pause), _ => json!(null) },
        "stats": outcome.stats,
        "quality": Quality::load(job).map_err(|e| e.to_string())?,
        "expected": expected,
        "batches": Review::new(job).batches().map_err(|e| e.to_string())?,
    }))
}

pub fn run(args: ReviewArgs) -> Result<ExitCode, String> {
    run_inner(args, None)
}

pub(crate) fn run_selected(args: ReviewArgs, modpack_root: &Path) -> Result<ExitCode, String> {
    if matches!(
        &args.command,
        ReviewCommand::Retranslate { .. } | ReviewCommand::All { .. }
    ) {
        return Err("Model requests require the desktop connection.".into());
    }
    run_inner(args, Some(modpack_root))
}

fn run_inner(args: ReviewArgs, modpack_root: Option<&Path>) -> Result<ExitCode, String> {
    let data = data_dir(args.data_dir.as_deref())?;
    let root = data.join("jobs");
    if modpack_root.is_some() {
        if args.job.is_empty()
            || args.job.len() > 120
            || !args
                .job
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("Choose a valid job ID.".into());
        }
        let root_path = root.canonicalize().map_err(|e| e.to_string())?;
        let dir = root_path.join(&args.job);
        if dir.canonicalize().ok().as_ref() != Some(&dir) {
            return Err("The job is not inside the selected job store.".into());
        }
        for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if path.canonicalize().ok().as_ref() != Some(&path) {
                return Err("A job file points outside its reviewed location.".into());
            }
        }
    }
    let job = JobDir::open(&root, &args.job).map_err(|e| e.to_string())?;
    if let Some(approved) = modpack_root
        && (job.record.id != args.job
            || Path::new(&job.record.modpack)
                != approved.canonicalize().map_err(|e| e.to_string())?)
    {
        return Err("This job does not belong to the selected modpack.".into());
    }
    let review = Review::new(&job);
    let err = |e: moru_translate::review::ReviewError| e.to_string();
    match args.command {
        ReviewCommand::All { review: depth, run } => {
            let mut job = JobDir::open(&root, &args.job).map_err(|e| e.to_string())?;
            read_over(&data, &mut job, depth, &run)
        }
        ReviewCommand::List { filter } => print(&review.list(filter).map_err(err)?),
        ReviewCommand::Replace {
            find,
            replacement,
            filter,
        } => print(
            &review
                .propose_replace(filter, &find, &replacement, None)
                .map_err(err)?,
        ),
        ReviewCommand::Edit { edits } => print(
            &review
                .propose_manual(&read::<Vec<ManualEdit>>(&edits)?)
                .map_err(err)?,
        ),
        ReviewCommand::Retranslate { rows } => {
            let selected: Vec<RowId> = read(&rows)?;
            let (provider, name) = job
                .record
                .model
                .split_once('/')
                .ok_or("invalid job model")?;
            let model = moru_llm::client(provider, name)
                .build()
                .map_err(|e| e.to_string())?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            print(
                &runtime
                    .block_on(review.retranslate(&selected, &model))
                    .map_err(err)?,
            )
        }
        ReviewCommand::Apply { preview, rows } => {
            let preview: ReviewPreview = read(&preview)?;
            let selected = match rows {
                Some(path) => read(&path)?,
                None => preview
                    .changes
                    .iter()
                    .map(|change| change.id.clone())
                    .collect::<Vec<RowId>>(),
            };
            print(&review.commit(&preview, &selected).map_err(err)?)
        }
        ReviewCommand::Batches => print(&review.batches().map_err(err)?),
        ReviewCommand::Undo { batch } => print(&review.undo(batch).map_err(err)?),
        ReviewCommand::Export { out } if job.record.options.map => {
            let exported = moru_runtime::export_map(&job, FontShelf::of(&data), &out, &|_| ())?;
            crate::print_withheld(&exported.withheld);
            print(&exported)
        }
        ReviewCommand::Export { out } => {
            let exported = moru_runtime::export_job(&job, FontShelf::of(&data), &out)?;
            crate::print_withheld(&exported.withheld);
            print(
                &exported
                    .files
                    .iter()
                    .map(|(_, path)| path)
                    .collect::<Vec<_>>(),
            )
        }
    }
}
