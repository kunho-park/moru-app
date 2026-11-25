//! Review an existing job. No command changes a translation until `apply`.

use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use moru_translate::job::JobDir;
use moru_translate::review::{ManualEdit, Review, ReviewFilter, ReviewPreview, RowId};
use serde::{Serialize, de::DeserializeOwned};

use crate::glossary::data_dir;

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
    /// Write the reviewed result to a fresh directory.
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

pub fn run(args: ReviewArgs) -> Result<ExitCode, String> {
    let root = data_dir(args.data_dir.as_deref())?.join("jobs");
    let job = JobDir::open(&root, &args.job).map_err(|e| e.to_string())?;
    let review = Review::new(&job);
    let err = |e: moru_translate::review::ReviewError| e.to_string();
    match args.command {
        ReviewCommand::List { filter } => print(&review.list(filter).map_err(err)?),
        ReviewCommand::Replace {
            find,
            replacement,
            filter,
        } => print(
            &review
                .propose_replace(filter, &find, &replacement)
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
        ReviewCommand::Export { out } => print(&moru_runtime::export_job(&job, &out)?),
    }
}
