//! moru's headless command line and isolated desktop procedures.

mod agent;
mod auth;
mod bench;
pub mod desktop;
pub mod desktop_inputs;
mod export;
mod glossary;
mod llm;
mod lock;
mod look;
mod map;
mod pictures;
mod publish;
mod review;
mod scan;
mod tm;
mod translate;
mod whole;

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use indexmap::IndexMap;
use moru_core::batching::{self, Entries};
use moru_core::golden;
use moru_translate::review::Withheld;
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "moru", version, about = "moru — translate Minecraft modpacks")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Recompute the frozen cases in `golden/`.
    Golden {
        #[command(subcommand)]
        command: GoldenCommand,
    },
    /// Placeholder protection over JSON stdin -> stdout.
    Placeholder {
        #[command(subcommand)]
        command: PlaceholderCommand,
    },
    /// Dedup and pack entries (a JSON object on stdin) into prompt batches.
    Batch {
        #[arg(long, default_value_t = batching::DEFAULT_BATCH_SIZE)]
        batch_size: usize,
        #[arg(long, default_value_t = batching::DEFAULT_MAX_BATCH_CHARS)]
        max_batch_chars: usize,
        /// Pack every entry, without collapsing repeated texts.
        #[arg(long)]
        no_dedup: bool,
    },
    /// Scan a modpack or a map for text to translate. Reads only; nothing is
    /// written into either.
    Scan {
        /// The modpack folder, or a map's world folder or zip.
        modpack_path: PathBuf,
        /// Source locale (xx_yy).
        #[arg(long, default_value = "en_us")]
        source: String,
        /// Target locale (xx_yy).
        #[arg(long, default_value = "ko_kr")]
        target: String,
        /// The resource pack a map is played with, a zip or a folder, instead
        /// of the one it has itself.
        #[arg(long)]
        resource_pack: Option<PathBuf>,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
        /// Remember what each archive holds here, and skip archives that
        /// did not change on the next scan.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
        /// Print where the time went, on stderr.
        #[arg(long)]
        timings: bool,
        /// Also read mod jars' classes for display text no language file
        /// reaches.
        #[arg(long)]
        hardcoded: bool,
        /// Also list the pictures of menus, screens and guide books that may
        /// have words in them.
        #[arg(long)]
        pictures: bool,
    },
    /// Write the resource pack (and lang overrides) for translated entries,
    /// or a map's translated copy.
    Export {
        /// JSON file: `{"modpack_root", "files": [{"source_path", "fresh",
        /// "full", "namespace"}]}`, optionally with `source_locale`,
        /// `target_locale`, `pack_format` (or `mc_version`) and `description`.
        /// With per-file `source` (key -> source text) the export also
        /// writes `moru.lock` beside the trees, never into either;
        /// per-file `origin` (key -> `"review"` or
        /// `["model", "<maker>/<model>"]`) and top-level `model`, `modpack`
        /// (`curseforge`, `version`, `name`) and `glossary` go into it.
        #[arg(long)]
        entries: PathBuf,
        /// New or empty output directory; `resourcepack/`, `overrides/` and
        /// `moru.lock` go below it. For a map, the copy itself: a new world
        /// folder, or a zip when the name ends in `.zip`.
        #[arg(long)]
        out: PathBuf,
        /// Also zip the trees: this path for the resource pack,
        /// `<stem>_overrides.zip` next to it for the overrides. Neither file may exist.
        #[arg(long)]
        zip: Option<PathBuf>,
    },
    /// What a map shows, and where.
    Map {
        #[command(subcommand)]
        command: map::MapCommand,
    },
    /// The words in a modpack's pictures.
    Pictures {
        #[command(subcommand)]
        command: pictures::PicturesCommand,
    },
    /// Inspect, plan against and merge `moru.lock` files.
    Lock {
        #[command(subcommand)]
        command: lock::LockCommand,
    },
    /// Benchmark helpers.
    Bench {
        #[command(subcommand)]
        command: bench::BenchCommand,
    },
    /// Model catalog and a one-shot chat.
    Llm {
        #[command(subcommand)]
        command: llm::LlmCommand,
    },
    /// The agent loop, driven by scripted model turns.
    Agent {
        #[command(subcommand)]
        command: agent::AgentCommand,
    },
    /// Sign in to providers and see which credential each one uses.
    Auth {
        #[command(subcommand)]
        command: auth::AuthCommand,
    },
    /// The per-pair glossary, vanilla rules, term harvesting and the
    /// moru.gg snapshot sync.
    Glossary {
        #[command(subcommand)]
        command: glossary::GlossaryCommand,
    },
    /// The local translation memory.
    Tm {
        #[command(subcommand)]
        command: tm::TmCommand,
    },
    /// Translate a modpack or a map as a resumable job: settle its names,
    /// translate it, read it over and correct it. Then export the resource
    /// pack and overrides with moru.lock beside them, or the map's translated
    /// copy.
    Translate(Box<translate::TranslateArgs>),
    /// Have a saved translation read over by a model (`--all`), or preview,
    /// validate, apply and undo edits to it.
    Review(review::ReviewArgs),
    /// Publish a completed job's validated, reviewed translation to moru.gg.
    Publish(publish::PublishArgs),
}

#[derive(Subcommand)]
enum GoldenCommand {
    /// Recompute every golden case and print pass/fail counts per module.
    Check {
        #[arg(long, default_value = "golden")]
        dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum PlaceholderCommand {
    /// stdin: a string or a list of strings. stdout: the golden `protect`
    /// shape for each.
    Protect,
    /// stdin: `{"text", "translated"}` or a list of them. stdout: the golden
    /// `restore` shape for each.
    Restore,
}

pub fn run() -> ExitCode {
    finish(dispatch(Cli::parse().command, read_stdin))
}

fn dispatch(
    command: Command,
    read_input: impl FnOnce() -> Result<Value, String>,
) -> Result<ExitCode, String> {
    match command {
        Command::Golden {
            command: GoldenCommand::Check { dir },
        } => golden_check(&dir),
        Command::Placeholder { command } => read_input().and_then(|input| {
            let output = match command {
                PlaceholderCommand::Protect => map_one_or_many(&input, protect)?,
                PlaceholderCommand::Restore => map_one_or_many(&input, restore)?,
            };
            print_json(&output);
            Ok(ExitCode::SUCCESS)
        }),
        Command::Batch {
            batch_size,
            max_batch_chars,
            no_dedup,
        } => read_input().and_then(|input| {
            print_json(&batch(&input, batch_size, max_batch_chars, no_dedup)?);
            Ok(ExitCode::SUCCESS)
        }),
        Command::Scan {
            modpack_path,
            source,
            target,
            resource_pack,
            json,
            cache_dir,
            timings,
            hardcoded,
            pictures,
        } => scan::run(&scan::Args {
            modpack: modpack_path,
            source,
            target,
            resource_pack,
            json,
            cache_dir,
            timings,
            hardcoded,
            pictures,
        }),
        Command::Export { entries, out, zip } => export::run(&entries, &out, zip.as_deref()),
        Command::Map { command } => map::run(command),
        Command::Pictures { command } => pictures::run(command),
        Command::Lock { command } => lock::run(command),
        Command::Bench { command } => bench::run(command),
        Command::Llm { command } => llm::run(command),
        Command::Agent { command } => agent::run(command),
        Command::Auth { command } => auth::run(command),
        Command::Glossary { command } => glossary::run(command),
        Command::Tm { command } => tm::run(command),
        Command::Translate(args) => translate::run(*args),
        Command::Review(args) => review::run(args),
        Command::Publish(args) => publish::run(args),
    }
}

fn finish(outcome: Result<ExitCode, String>) -> ExitCode {
    outcome.unwrap_or_else(|message| {
        eprintln!("moru: {message}");
        ExitCode::from(2)
    })
}

fn golden_check(dir: &std::path::Path) -> Result<ExitCode, String> {
    let mut reports = golden::check_dir(dir).map_err(|error| error.to_string())?;
    reports.extend(moru_translate::golden::check_dir(dir).map_err(|error| error.to_string())?);
    let mut modules: IndexMap<&str, (usize, usize)> = IndexMap::new();
    for report in &reports {
        let failed = report.failures.len();
        println!(
            "{:<12} {:<26} {:>5}/{:<5} {}",
            report.module,
            report.section,
            report.passed,
            report.total(),
            if failed == 0 { "pass" } else { "FAIL" }
        );
        let module = modules.entry(report.module).or_default();
        module.0 += report.passed;
        module.1 += failed;
    }
    println!();
    for (module, (passed, failed)) in &modules {
        println!("{module}: {passed} passed, {failed} failed");
    }
    let failures: Vec<&String> = reports.iter().flat_map(|r| &r.failures).collect();
    if failures.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    println!();
    for failure in failures.iter().take(20) {
        println!("{failure}");
    }
    if failures.len() > 20 {
        println!("… and {} more", failures.len() - 20);
    }
    Ok(ExitCode::FAILURE)
}

fn read_stdin() -> Result<Value, String> {
    let mut text = String::new();
    io::stdin()
        .read_to_string(&mut text)
        .map_err(|error| format!("reading stdin: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("stdin is not JSON: {error}"))
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("a Value always serializes")
    );
}

/// What a delivery leaves in the source language, a line each, beside the
/// JSON on stdout.
fn print_withheld(withheld: &Withheld) {
    for file in &withheld.files {
        eprintln!("left out: {}: {}", file.file, file.reason);
    }
    for row in &withheld.rows {
        let reason = match row.reasons.as_slice() {
            [] => "not translated".to_owned(),
            reasons => reasons.join("; "),
        };
        eprintln!("left out: {} / {}: {reason}", row.id.file, row.id.key);
    }
}

fn map_one_or_many(
    input: &Value,
    each: fn(&Value) -> Result<Value, String>,
) -> Result<Value, String> {
    match input {
        Value::Array(items) => items
            .iter()
            .map(each)
            .collect::<Result<_, _>>()
            .map(Value::Array),
        single => each(single),
    }
}

fn protect(input: &Value) -> Result<Value, String> {
    let text = input.as_str().ok_or("protect expects a string")?;
    Ok(golden::protect_case(text))
}

fn restore(input: &Value) -> Result<Value, String> {
    let field = |name: &str| {
        input[name].as_str().ok_or_else(|| {
            format!("restore expects {{\"text\", \"translated\"}}; `{name}` missing")
        })
    };
    Ok(golden::restore_case(field("text")?, field("translated")?))
}

fn batch(
    input: &Value,
    batch_size: usize,
    max_batch_chars: usize,
    no_dedup: bool,
) -> Result<Value, String> {
    let entries: Entries = serde_json::from_value(input.clone())
        .map_err(|_| "batch expects a JSON object of string entries".to_owned())?;
    let (unique, aliases) = if no_dedup {
        (entries.clone(), IndexMap::new())
    } else {
        batching::dedup_entries(&entries)
    };
    Ok(json!({
        "groups": batching::continuation_groups(unique.keys().map(String::as_str)),
        "aliases": aliases,
        "batches": batching::pack_batches(&unique, batch_size, max_batch_chars),
    }))
}
