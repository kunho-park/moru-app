//! `moru tm`: the local translation memory.

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use moru_core::tm::{SHARED_VERSION, v1};
use serde_json::{Value, json};

use crate::glossary::PairArgs;
use crate::print_json;

#[derive(Subcommand)]
pub enum TmCommand {
    /// Entry counts by origin and pair, and the merged snapshot versions.
    Stats {
        #[command(flatten)]
        pair: PairArgs,
        #[arg(long)]
        json: bool,
    },
    /// Look one source text up.
    Lookup {
        text: String,
        /// Lang key the hit would be applied to (scoped rows need it).
        #[arg(long, default_value = "")]
        key: String,
        /// Glossary fingerprint of the run; shared rows answer any.
        #[arg(long, default_value = SHARED_VERSION)]
        glossary_version: String,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Write the pair's rows as JSON.
    Export {
        #[arg(long)]
        out: Option<PathBuf>,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Merge an export, or a shared-TM snapshot body (rows without an
    /// origin become shared community rows).
    Import {
        file: PathBuf,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Import v1's English-source memory. Existing translations stay unchanged.
    ImportV1 {
        /// Legacy tm.sqlite3; defaults to v1's location for this OS.
        file: Option<PathBuf>,
        /// Destination data directory, as for `moru translate`.
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Delete rows that carry no translation; they are never served anyway.
    Purge {
        #[command(flatten)]
        pair: PairArgs,
    },
}

pub fn run(command: TmCommand) -> Result<ExitCode, String> {
    let failed = |error: moru_core::tm::TmError| error.to_string();
    match command {
        TmCommand::Stats { pair, json } => {
            let stats = pair.tm()?.stats().map_err(failed)?;
            if json {
                print_json(&json!(stats));
            } else {
                println!("{} entries", stats.total_entries);
                for (origin, count) in &stats.by_origin {
                    println!("  {origin:<10} {count}");
                }
                for (name, count) in &stats.by_pair {
                    let version = stats
                        .last_shared_versions
                        .get(name)
                        .map_or("-", String::as_str);
                    println!("  {name:<16} {count}  (shared snapshot {version})");
                }
            }
        }
        TmCommand::Lookup {
            text,
            key,
            glossary_version,
            pair,
        } => {
            let hit = pair
                .tm()?
                .lookup(&pair.pair(), &text, &glossary_version, &key)
                .map_err(failed)?;
            match hit {
                Some(translated) => println!("{translated}"),
                None => {
                    eprintln!("no match");
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        TmCommand::Export { out, pair } => {
            let doc = pair.tm()?.export_json(&pair.pair()).map_err(failed)?;
            let text = serde_json::to_string_pretty(&doc).expect("a Value always serializes");
            match out {
                Some(path) => fs::write(&path, text)
                    .map_err(|error| format!("{}: {error}", path.display()))?,
                None => println!("{text}"),
            }
        }
        TmCommand::Import { file, pair } => {
            let text = fs::read_to_string(&file)
                .map_err(|error| format!("{}: {error}", file.display()))?;
            let body: Value = serde_json::from_str(&text)
                .map_err(|error| format!("{}: {error}", file.display()))?;
            let written = pair
                .tm()?
                .import_json(&pair.pair(), &body)
                .map_err(failed)?;
            println!("imported {written} rows");
        }
        TmCommand::ImportV1 { file, data_dir } => {
            let path = file
                .or_else(v1::default_path)
                .ok_or("pass the path to v1's tm.sqlite3")?;
            let dest = crate::glossary::data_dir(data_dir.as_deref())?;
            let report = v1::import(&moru_runtime::open_memory(&dest)?, &path).map_err(failed)?;
            print_json(&json!(report));
        }
        TmCommand::Purge { pair } => {
            let removed = pair.tm()?.purge_degenerate().map_err(failed)?;
            println!("removed {removed} rows");
        }
    }
    Ok(ExitCode::SUCCESS)
}
