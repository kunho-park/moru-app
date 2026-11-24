//! `moru lock`: look into, plan against and merge `moru.lock` files.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use moru_core::lock::{self, Lock, Origin, SourceFile};
use moru_core::parsers::Entries;
use serde_json::Value;

#[derive(Subcommand)]
pub enum LockCommand {
    /// Summarise a lock: a `moru.lock`, a resource pack zip or a pack folder.
    Show { path: PathBuf },
    /// Count what a scan would reuse from a lock.
    Plan {
        /// A `moru.lock`, a resource pack zip or a pack folder.
        #[arg(long)]
        lock: PathBuf,
        /// JSON file: `{file id: {key: source text}}`.
        #[arg(long)]
        entries: PathBuf,
        /// Source locale (xx_yy).
        #[arg(long, default_value = "en_us")]
        source: String,
        /// Target locale (xx_yy).
        #[arg(long, default_value = "ko_kr")]
        target: String,
    },
    /// Merge two locks into one; the first wins where they disagree.
    Merge {
        base: PathBuf,
        other: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
    },
}

pub fn run(command: LockCommand) -> Result<ExitCode, String> {
    match command {
        LockCommand::Show { path } => show(&path),
        LockCommand::Plan {
            lock,
            entries,
            source,
            target,
        } => plan(&lock, &entries, &source, &target),
        LockCommand::Merge { base, other, out } => merge(&base, &other, &out),
    }
}

fn read(path: &Path) -> Result<Lock, String> {
    Lock::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn show(path: &Path) -> Result<ExitCode, String> {
    let lock = read(path)?;
    println!(
        "{} -> {} (written by moru {})",
        lock.source,
        lock.target,
        lock.written_by()
    );
    if let Some(modpack) = &lock.modpack {
        let mut line = modpack.name.clone().unwrap_or_else(|| "modpack".to_owned());
        if let Some(version) = &modpack.version {
            line.push_str(&format!(" {version}"));
        }
        if let Some(id) = modpack.curseforge {
            line.push_str(&format!(" (CurseForge {id})"));
        }
        println!("modpack  {line}");
    }
    if let Some(glossary) = &lock.glossary {
        println!("glossary {glossary}");
    }
    println!("files    {}", lock.files().len());
    println!("entries  {}", lock.entry_count());
    let mut origins: BTreeMap<Origin, usize> = BTreeMap::new();
    let mut models: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in lock
        .files()
        .values()
        .flat_map(|file| file.entries().values())
    {
        *origins.entry(entry.origin()).or_default() += 1;
        if let Some(model) = entry.model() {
            *models.entry(model).or_default() += 1;
        }
    }
    for origin in Origin::ALL.into_iter().rev() {
        if let Some(count) = origins.get(&origin) {
            println!("  {:<7}{count}", origin.as_str());
        }
    }
    for (model, count) in models {
        println!("    {model} {count}");
    }
    Ok(ExitCode::SUCCESS)
}

fn current_of(path: &Path) -> Result<BTreeMap<String, SourceFile>, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let files = value
        .as_object()
        .ok_or("entries must be an object of file id -> {key: source text}")?;
    files
        .iter()
        .map(|(id, keys)| {
            let keys = keys
                .as_object()
                .ok_or_else(|| format!("entries[{id:?}] must be an object"))?;
            let entries = keys
                .iter()
                .map(|(key, text)| {
                    text.as_str()
                        .map(|text| (key.clone(), text.to_owned()))
                        .ok_or_else(|| format!("entries[{id:?}][{key:?}] must be a string"))
                })
                .collect::<Result<Entries, String>>()?;
            Ok((id.clone(), SourceFile::without_bytes(entries)))
        })
        .collect()
}

fn plan(lock_path: &Path, entries: &Path, source: &str, target: &str) -> Result<ExitCode, String> {
    let lock = read(lock_path)?;
    let current = current_of(entries)?;
    let plans = lock::plan(&current, &lock, source, target).map_err(|error| error.to_string())?;
    let total = |count: fn(&lock::FilePlan) -> usize| plans.values().map(count).sum::<usize>();
    println!("reuse    {}", total(|plan| plan.reuse.len()));
    println!("changed  {}", total(|plan| plan.changed.len()));
    println!("new      {}", total(|plan| plan.new.len()));
    println!("gone     {}", total(|plan| plan.gone.len()));
    Ok(ExitCode::SUCCESS)
}

/// Exits 1 when there were conflicts, like `git merge`, after still writing
/// the merged lock with the base side kept.
fn merge(base: &Path, other: &Path, out: &Path) -> Result<ExitCode, String> {
    let (merged, conflicts) =
        lock::merge(&read(base)?, &read(other)?).map_err(|error| error.to_string())?;
    fs::write(out, merged.to_string()).map_err(|error| format!("{}: {error}", out.display()))?;
    println!(
        "merged   {} files, {} entries -> {}",
        merged.files().len(),
        merged.entry_count(),
        out.display()
    );
    for conflict in &conflicts {
        match &conflict.key {
            Some(key) => println!("conflict {} {key}: source text differs", conflict.file),
            None => println!(
                "conflict {}: made from different source files",
                conflict.file
            ),
        }
    }
    Ok(if conflicts.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
