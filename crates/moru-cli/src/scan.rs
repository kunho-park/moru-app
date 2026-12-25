//! `moru scan`: what a modpack or a map holds to translate, as text or
//! `--json`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use moru_core::scanner::{ScanOptions, ScanResult, ScanTimings, Scanner};
use serde_json::{Value, json};

pub struct Args {
    pub modpack: PathBuf,
    pub source: String,
    pub target: String,
    pub resource_pack: Option<PathBuf>,
    pub json: bool,
    pub cache_dir: Option<PathBuf>,
    pub timings: bool,
    pub hardcoded: bool,
    pub pictures: bool,
}

/// The report, sorted so the same modpack always prints the same.
fn report(result: &ScanResult) -> Value {
    let paired: BTreeSet<(&str, Option<&str>)> = result
        .paired_files
        .iter()
        .map(|p| (p.source_path.as_str(), p.target_path.as_deref()))
        .collect();
    let source_only: BTreeSet<&str> = result
        .source_only_files
        .iter()
        .map(|p| p.source_path.as_str())
        .collect();
    let target_only: BTreeSet<&str> = result
        .target_only_files
        .iter()
        .map(String::as_str)
        .collect();
    let files: BTreeSet<(&str, &str, &str, &str)> = result
        .translation_files
        .iter()
        .map(|f| {
            (
                f.input_path.as_str(),
                f.file_type,
                f.lang_type.as_str(),
                f.category.as_str(),
            )
        })
        .collect();
    json!({
        "modpack_path": result.modpack_path,
        "source_locale": result.source_locale,
        "target_locale": result.target_locale,
        "totals": {
            "source_files": result.total_source_files,
            "target_files": result.total_target_files,
            "paired": result.total_paired,
        },
        "paired": paired.iter().map(|(s, t)| json!({"source": s, "target": t})).collect::<Vec<_>>(),
        "source_only": source_only,
        "target_only": target_only,
        "parse_errors": result.translation_files.iter().filter_map(|f| f.parse_error.as_ref().map(|error| json!({"path":f.input_path,"error":error}))).collect::<Vec<_>>(),
        "manual_review": result.manual_review().map(|(path,note)| json!({"path":path,"note":note})).collect::<Vec<_>>(),
        "files": files.iter().map(|(path, file_type, lang_type, category)| json!({
            "path": path,
            "file_type": file_type,
            "lang_type": lang_type,
            "category": category,
        })).collect::<Vec<_>>(),
    })
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "-".to_owned(),
        other => other.to_string(),
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn print_report(report: &Value) {
    let totals = &report["totals"];
    let map = &report["map"];
    let kind = if map.is_null() { "Modpack" } else { "Map" };
    println!("{kind}: {}", text(&report["modpack_path"]));
    println!(
        "Locales: {} -> {}",
        text(&report["source_locale"]),
        text(&report["target_locale"])
    );
    println!(
        "Totals: source={} target={} paired={}",
        text(&totals["source_files"]),
        text(&totals["target_files"]),
        text(&totals["paired"])
    );
    let paired = items(&report["paired"]);
    println!("[paired] ({})", paired.len());
    for pair in paired {
        println!("  {} -> {}", text(&pair["source"]), text(&pair["target"]));
    }
    for (label, key) in [
        ("source-only", "source_only"),
        ("target-only", "target_only"),
    ] {
        let paths = items(&report[key]);
        println!("[{label}] ({})", paths.len());
        for path in paths {
            println!("  {}", text(path));
        }
    }
    for item in items(&report["manual_review"]) {
        println!(
            "[manual review] {}: {}",
            text(&item["path"]),
            text(&item["note"])
        );
    }
    let files = items(&report["files"]);
    println!("[files] ({})", files.len());
    for file in files {
        println!(
            "  {} type={} lang={} category={}",
            text(&file["path"]),
            text(&file["file_type"]),
            text(&file["lang_type"]),
            text(&file["category"])
        );
    }
    if !map.is_null() {
        print_map(map);
    }
    if let Some(pictures) = report["pictures"].as_array() {
        println!("[pictures] ({})", pictures.len());
        for picture in pictures {
            println!(
                "  {}x{} {}",
                text(&picture["width"]),
                text(&picture["height"]),
                text(&picture["path"])
            );
        }
    }
    if let Some(mods) = report["hardcoded"].as_array() {
        println!("[hardcoded] ({})", mods.len());
        for found in mods {
            println!(
                "  {} {} version={} count={}",
                text(&found["mod_id"]),
                text(&found["jar"]),
                text(&found["version"]),
                text(&found["count"])
            );
            for string in items(&found["strings"]) {
                println!("    [{}] {}", text(&string["kind"]), text(&string["text"]));
            }
        }
    }
}

fn print_map(map: &Value) {
    println!(
        "[map] {} minecraft={} regions={} chunks={}",
        text(&map["name"]),
        text(&map["release"]),
        text(&map["regions"]),
        text(&map["chunks"])
    );
    for (source, count) in map["sources"].as_object().into_iter().flatten() {
        println!("  {source} {count}");
    }
    if let Some(pack) = map["pack"].as_object() {
        println!(
            "[resource pack] {} chosen={} fits={}",
            text(&pack["name"]),
            pack["chosen"],
            pack["fits"]
        );
    }
    let needs_copy = map["map_rows"].as_object().into_iter().flatten();
    let needs_copy: Vec<(&String, u64)> = needs_copy
        .map(|(list, count)| (list, count.as_u64().unwrap_or_default()))
        .collect();
    let in_pack = map["pack_rows"].as_u64().unwrap_or_default();
    let all = in_pack + needs_copy.iter().map(|(_, count)| count).sum::<u64>();
    println!("[rows] pack={in_pack} copy={all}");
    for (list, count) in needs_copy {
        println!("  only in a copy: {list} {count}");
    }
    let unreadable = &map["unreadable"];
    let damaged = &unreadable["damaged_chunks"];
    if damaged != 0 {
        println!("[unreadable] {damaged} damaged chunks");
    }
    for (compression, count) in unreadable["compressions"].as_object().into_iter().flatten() {
        println!("[unreadable] {count} chunks of compression {compression}");
    }
    for file in items(&unreadable["files"]) {
        println!("[unreadable] {}", text(file));
    }
    print_left(items(&map["left"]));
}

/// Text a map keeps in its source language, and why.
fn print_left(left: &[Value]) {
    println!("[left] ({})", left.len());
    for one in left {
        println!(
            "  {} x{} {} {}",
            text(&one["reason"]),
            text(&one["count"]),
            text(&one["place"]),
            one["text"]
        );
    }
}

fn ms(duration: Duration) -> String {
    format!("{:>9.1} ms", duration.as_secs_f64() * 1000.0)
}

fn print_timings(timings: &ScanTimings) {
    eprintln!("cache load {}", ms(timings.cache_load));
    eprintln!("walk       {}", ms(timings.walk));
    eprintln!(
        "read       {}  ({} archives, {} from cache, {} members, {} loose files)",
        ms(timings.read),
        timings.archives,
        timings.archives_cached,
        timings.members_read,
        timings.loose_files
    );
    eprintln!("overrides  {}", ms(timings.overrides));
    eprintln!("pairing    {}", ms(timings.pairing));
    eprintln!("cache save {}", ms(timings.cache_save));
    eprintln!("total      {}", ms(timings.total));
}

pub fn run(args: &Args) -> Result<ExitCode, String> {
    if !args.modpack.exists() {
        eprintln!("moru: nothing at {}", args.modpack.display());
        return Ok(ExitCode::from(1));
    }
    let options = ScanOptions {
        cache_dir: args.cache_dir.clone(),
    };
    let (result, timings) = Scanner::new(&args.source, &args.target, &[])
        .with_hardcoded_text(args.hardcoded)
        .with_map_pack(args.resource_pack.as_deref())
        .with_pictures(args.pictures)
        .scan_with(&args.modpack, &options)
        .map_err(|error| format!("scan failed: {error}"))?;
    let mut report = report(&result);
    if let Some(map) = &result.map {
        report["map"] = json!(map);
    } else if args.resource_pack.is_some() {
        return Err("--resource-pack is for a map".to_owned());
    }
    if args.hardcoded {
        report["hardcoded"] = result
            .hardcoded
            .iter()
            .map(|found| {
                json!({
                    "mod_id": found.mod_id,
                    "jar": found.jar,
                    "version": found.version,
                    "count": found.count,
                    "strings": found.strings.iter().map(|string| json!({
                        "text": string.text,
                        "class": string.class_name,
                        "kind": string.kind,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
    }
    if args.pictures {
        report["pictures"] = result
            .textures
            .iter()
            .map(|picture| {
                json!({
                    "path": picture.path,
                    "width": picture.width,
                    "height": picture.height,
                })
            })
            .collect();
    }
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("a Value always serializes")
        );
    } else {
        print_report(&report);
    }
    if args.timings {
        print_timings(&timings);
    }
    Ok(ExitCode::SUCCESS)
}
