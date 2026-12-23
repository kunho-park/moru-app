//! `moru map`: what a map shows and where, and translations of maps to share
//! without them.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use moru_core::scanner::Scanner;
use moru_core::world::patch;
use moru_translate::job::JobDir;
use serde_json::json;

use crate::glossary::data_dir;

#[derive(Subcommand)]
pub enum MapCommand {
    /// The map's texts as a player meets them: what is read together, who
    /// sees it, when and where.
    Scenes {
        /// A world folder, or the zip a map is shared as.
        map: PathBuf,
        /// Source locale (xx_yy).
        #[arg(long, default_value = "en_us")]
        source: String,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Write a job's translation without the map, for others who have it.
    Patch {
        /// ID reported by `translate`.
        job: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// The new file, usually `<name>.moru-map`.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Write a copy of a map with the translation of a `.moru-map` file.
    Apply {
        /// A world folder, or the zip a map is shared as. It is only read.
        map: PathBuf,
        patch: PathBuf,
        /// The copy, a zip when it ends in `.zip`, or a folder for it.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// What tells the map's text from any other's, however long it was
    /// played.
    Fingerprint { map: PathBuf },
}

pub fn run(command: MapCommand) -> Result<ExitCode, String> {
    match command {
        MapCommand::Scenes { map, source, json } => scenes(&map, &source, json),
        MapCommand::Patch {
            job,
            data_dir: data,
            out,
        } => {
            let job = JobDir::open(&data_dir(data.as_deref())?.join("jobs"), &job)
                .map_err(|error| error.to_string())?;
            let written = moru_runtime::map_patch(&job, &out)?;
            crate::print_withheld(&written.withheld);
            crate::print_json(&json!(written));
            Ok(ExitCode::SUCCESS)
        }
        MapCommand::Apply { map, patch, out } => {
            let applied = moru_runtime::apply_map_patch(&map, &patch, &out)?;
            for row in &applied.refused {
                let reasons = row.reasons.join("; ");
                eprintln!("left out: {} / {}: {reasons}", row.source_path, row.key);
            }
            crate::print_json(&json!(applied));
            Ok(ExitCode::SUCCESS)
        }
        MapCommand::Fingerprint { map } => {
            println!("{}", patch::fingerprint(&map)?);
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn scenes(map: &Path, source: &str, as_json: bool) -> Result<ExitCode, String> {
    // The target only decides which of the pack's languages count as done.
    let target = if source == "ko_kr" { "en_us" } else { "ko_kr" };
    let scan = Scanner::new(source, target, &[])
        .scan(map)
        .map_err(|error| error.to_string())?;
    if scan.map.is_none() {
        return Err(format!("{} is not a map", map.display()));
    }
    let text = |file: &str, key: &str| {
        scan.file(file)
            .and_then(|file| file.entries.as_ref()?.get(key))
            .cloned()
            .unwrap_or_default()
    };
    if as_json {
        let scenes: Vec<_> = scan
            .scenes
            .iter()
            .map(|scene| {
                let mut value = json!(scene);
                let texts = scene.rows.iter().map(|row| text(&row.file, &row.key));
                value["texts"] = texts.collect::<Vec<_>>().into();
                value
            })
            .collect();
        crate::print_json(&scenes.into());
        return Ok(ExitCode::SUCCESS);
    }
    for scene in &scan.scenes {
        println!(
            "[{}] {}",
            json!(scene.kind).as_str().unwrap_or(""),
            scene.id
        );
        println!("  {}", scene.about);
        for (index, row) in scene.rows.iter().enumerate() {
            let note = scene.notes.get(index).filter(|note| !note.is_empty());
            let note = note.map_or_else(String::new, |note| format!("({note}) "));
            println!(
                "  {}. {note}{}",
                index + 1,
                json!(text(&row.file, &row.key))
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}
