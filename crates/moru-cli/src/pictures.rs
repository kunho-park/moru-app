//! `moru pictures`: the words in a modpack's pictures.

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use moru_core::cause::at;
use moru_runtime::pictures::FontShelf;
use moru_translate::job::JobDir;
use serde_json::json;

use crate::glossary::data_dir;

#[derive(Subcommand)]
pub enum PicturesCommand {
    /// Write how to draw a job's translation into the pictures, for players who
    /// have the originals.
    Recipe {
        /// ID reported by `translate`.
        job: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// The new file, usually `moru.pictures.json`.
        #[arg(short, long)]
        out: PathBuf,
    },
}

pub fn run(command: PicturesCommand) -> Result<ExitCode, String> {
    let PicturesCommand::Recipe {
        job,
        data_dir: data,
        out,
    } = command;
    let data = data_dir(data.as_deref())?;
    let job = JobDir::open(&data.join("jobs"), &job).map_err(|error| error.to_string())?;
    let recipes = moru_runtime::recipes_of(&job, FontShelf::of(&data))?;
    fs::write(&out, recipes.json()).map_err(|error| at(out.display(), error).to_string())?;
    crate::print_json(&json!({ "pictures": recipes.len(), "file": out }));
    Ok(ExitCode::SUCCESS)
}
