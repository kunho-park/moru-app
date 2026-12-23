//! `moru map`: what a map shows and where.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use moru_core::scanner::Scanner;
use serde_json::json;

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
}

pub fn run(command: MapCommand) -> Result<ExitCode, String> {
    match command {
        MapCommand::Scenes { map, source, json } => scenes(&map, &source, json),
    }
}

fn scenes(map: &std::path::Path, source: &str, as_json: bool) -> Result<ExitCode, String> {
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
