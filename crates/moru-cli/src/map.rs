//! `moru map`: what a map shows and where, and translations of maps to share
//! without them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use moru_core::cause::at;
use moru_core::scanner::Scanner;
use moru_core::world::look::Looks;
use moru_core::world::{MapSource, patch, pictures};
use moru_runtime::pictures::FontShelf;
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
        /// The resource pack the map is played with, a zip or a folder,
        /// instead of the one it has itself.
        #[arg(long)]
        resource_pack: Option<PathBuf>,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Write the pictures on the map's map items into a folder: each as
    /// `<id>.png`, and where they hang as `pictures.json`.
    Pictures {
        /// A world folder, or the zip a map is shared as.
        map: PathBuf,
        /// The folder for them, made when it is not there.
        #[arg(short, long)]
        out: PathBuf,
    },
    /// How a row looks where it stands in the game: a sign with its lines, a
    /// page of a book, a message.
    Look {
        /// A world folder, or the zip a map is shared as.
        map: PathBuf,
        /// The row's list, as `scenes` names it: `signs/overworld`. Without
        /// one every row of the map.
        file: Option<String>,
        /// The row's key there. Without one every row of the list.
        key: Option<String>,
        /// Its translation.
        #[arg(long, requires = "key")]
        text: Option<String>,
        /// Source locale (xx_yy).
        #[arg(long, default_value = "en_us")]
        source: String,
        /// Target locale, in which the game says its own words around the
        /// translation.
        #[arg(long, default_value = "ko_kr")]
        target: String,
        /// The resource pack the map is played with, a zip or a folder,
        /// instead of the one it has itself.
        #[arg(long)]
        resource_pack: Option<PathBuf>,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Write the translated lines that need no copy of the map as a resource
    /// pack: those of its resource pack's language files.
    Pack {
        /// ID reported by `translate`.
        job: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// The new zip, or a folder for it.
        #[arg(short, long)]
        out: PathBuf,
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
        /// The resource pack the map is played with, a zip or a folder,
        /// instead of the one it has itself.
        #[arg(long)]
        resource_pack: Option<PathBuf>,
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
        MapCommand::Scenes {
            map,
            source,
            resource_pack,
            json,
        } => {
            let map = MapSource {
                save: &map,
                pack: resource_pack.as_deref(),
            };
            scenes(map, &source, json)
        }
        MapCommand::Pictures { map, out } => write_pictures(&map, &out),
        MapCommand::Look {
            map,
            file,
            key,
            text,
            source,
            target,
            resource_pack,
            json,
        } => {
            let map = MapSource {
                save: &map,
                pack: resource_pack.as_deref(),
            };
            let mut looks = Looks::open(map, &source, &target)?;
            let row = (file.as_deref(), key.as_deref());
            crate::look::run(&mut looks, row, text.as_deref(), json)
        }
        MapCommand::Pack {
            job,
            data_dir: data,
            out,
        } => {
            let jobs = data_dir(data.as_deref())?.join("jobs");
            let job = JobDir::open(&jobs, &job).map_err(|error| error.to_string())?;
            let written = moru_runtime::export_map_pack(&job, &out)?;
            crate::print_withheld(&written.withheld);
            crate::print_json(&json!(written));
            Ok(ExitCode::SUCCESS)
        }
        MapCommand::Patch {
            job,
            data_dir: data,
            out,
        } => {
            let data = data_dir(data.as_deref())?;
            let job = JobDir::open(&data.join("jobs"), &job).map_err(|error| error.to_string())?;
            let written = moru_runtime::map_patch(&job, FontShelf::of(&data), &out)?;
            crate::print_withheld(&written.withheld);
            crate::print_json(&json!(written));
            Ok(ExitCode::SUCCESS)
        }
        MapCommand::Apply {
            map,
            patch,
            resource_pack,
            out,
        } => {
            let map = MapSource {
                save: &map,
                pack: resource_pack.as_deref(),
            };
            let applied = moru_runtime::apply_map_patch(map, &patch, &out)?;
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

fn write_pictures(map: &Path, out: &Path) -> Result<ExitCode, String> {
    let found = pictures::pictures(map)?;
    fs::create_dir_all(out).map_err(|error| at(out.display(), error).to_string())?;
    let write = |name: String, bytes: &[u8]| {
        let path = out.join(name);
        fs::write(&path, bytes).map_err(|error| at(path.display(), error).to_string())
    };
    let mut listed = Vec::with_capacity(found.len());
    for (picture, pixels) in &found {
        write(format!("{}.png", picture.id), &pixels.png()?)?;
        listed.push(json!(picture));
    }
    let listed = json!(listed);
    write(
        "pictures.json".to_owned(),
        format!("{listed:#}\n").as_bytes(),
    )?;
    crate::print_json(&listed);
    Ok(ExitCode::SUCCESS)
}

fn scenes(map: MapSource<'_>, source: &str, as_json: bool) -> Result<ExitCode, String> {
    // The target only decides which of the pack's languages count as done.
    let target = if source == "ko_kr" { "en_us" } else { "ko_kr" };
    let scan = Scanner::new(source, target, &[])
        .with_map_pack(map.pack)
        .scan(map.save)
        .map_err(|error| error.to_string())?;
    if scan.map.is_none() {
        return Err(format!("{} is not a map", map.save.display()));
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
