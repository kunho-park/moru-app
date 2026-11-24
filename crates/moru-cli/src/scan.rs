//! `moru scan`: the report `python -m moru_engine.cli scan` prints, in the
//! same text and `--json` forms.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use indexmap::IndexMap;
use moru_core::pyjson::{self, Json};
use moru_core::pypath;
use moru_core::scanner::{self, ScanResult};

/// `_relative`: the path below the modpack root when it is one, both
/// resolved first.
fn relative(path: &str, root: &str) -> String {
    let resolve = |p: &str| {
        fs::canonicalize(p)
            .map(|resolved| resolved.to_string_lossy().into_owned())
            .unwrap_or_else(|_| pypath::normalize(p))
    };
    pypath::relative_to(&resolve(path), &resolve(root)).unwrap_or_else(|| pypath::normalize(path))
}

fn object(fields: Vec<(&str, Json)>) -> Json {
    Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect::<IndexMap<_, _>>(),
    )
}

fn string(text: &str) -> Json {
    Json::Str(text.to_owned())
}

fn count(n: usize) -> Json {
    Json::Int(n.to_string())
}

/// `_scan_report`.
fn report(result: &ScanResult) -> Json {
    let root = &result.modpack_path;
    let paired: BTreeSet<(String, Option<String>)> = result
        .paired_files
        .iter()
        .map(|p| {
            (
                relative(&p.source_path, root),
                p.target_path.as_deref().map(|t| relative(t, root)),
            )
        })
        .collect();
    let source_only: BTreeSet<String> = result
        .source_only_files
        .iter()
        .map(|p| relative(&p.source_path, root))
        .collect();
    let target_only: BTreeSet<String> = result
        .target_only_files
        .iter()
        .map(|p| relative(p, root))
        .collect();
    let files: BTreeSet<(String, &str, &str, &str)> = result
        .translation_files
        .iter()
        .map(|f| {
            (
                relative(&f.input_path, root),
                f.file_type,
                f.lang_type.as_str(),
                f.category.as_str(),
            )
        })
        .collect();
    object(vec![
        ("modpack_path", string(root)),
        ("source_locale", string(&result.source_locale)),
        ("target_locale", string(&result.target_locale)),
        (
            "totals",
            object(vec![
                ("source_files", count(result.total_source_files)),
                ("target_files", count(result.total_target_files)),
                ("paired", count(result.total_paired)),
            ]),
        ),
        (
            "paired",
            Json::Array(
                paired
                    .iter()
                    .map(|(source, target)| {
                        object(vec![
                            ("source", string(source)),
                            ("target", target.as_deref().map_or(Json::Null, string)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "source_only",
            Json::Array(source_only.iter().map(|p| string(p)).collect()),
        ),
        (
            "target_only",
            Json::Array(target_only.iter().map(|p| string(p)).collect()),
        ),
        (
            "files",
            Json::Array(
                files
                    .iter()
                    .map(|(path, file_type, lang_type, category)| {
                        object(vec![
                            ("path", string(path)),
                            ("file_type", string(file_type)),
                            ("lang_type", string(lang_type)),
                            ("category", string(category)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

fn field<'a>(report: &'a Json, key: &str) -> &'a Json {
    match report {
        Json::Object(map) => &map[key],
        _ => &Json::Null,
    }
}

fn text(value: &Json) -> String {
    match value {
        Json::Str(text) => text.clone(),
        Json::Int(digits) => digits.clone(),
        Json::Null => "-".to_owned(),
        _ => String::new(),
    }
}

fn items(value: &Json) -> &[Json] {
    match value {
        Json::Array(items) => items,
        _ => &[],
    }
}

/// `_print_report`.
fn print_report(report: &Json) {
    let totals = field(report, "totals");
    println!("Modpack: {}", text(field(report, "modpack_path")));
    println!(
        "Locales: {} -> {}",
        text(field(report, "source_locale")),
        text(field(report, "target_locale"))
    );
    println!(
        "Totals: source={} target={} paired={}",
        text(field(totals, "source_files")),
        text(field(totals, "target_files")),
        text(field(totals, "paired"))
    );
    let paired = items(field(report, "paired"));
    println!("[paired] ({})", paired.len());
    for pair in paired {
        println!(
            "  {} -> {}",
            text(field(pair, "source")),
            text(field(pair, "target"))
        );
    }
    for (label, key) in [
        ("source-only", "source_only"),
        ("target-only", "target_only"),
    ] {
        let paths = items(field(report, key));
        println!("[{label}] ({})", paths.len());
        for path in paths {
            println!("  {}", text(path));
        }
    }
    let files = items(field(report, "files"));
    println!("[files] ({})", files.len());
    for file in files {
        println!(
            "  {} type={} lang={} category={}",
            text(field(file, "path")),
            text(field(file, "file_type")),
            text(field(file, "lang_type")),
            text(field(file, "category"))
        );
    }
}

pub fn run(modpack_path: &str, source: &str, target: &str, json: bool) -> Result<ExitCode, String> {
    if !Path::new(modpack_path).exists() {
        eprintln!("moru: modpack path does not exist: {modpack_path}");
        return Ok(ExitCode::from(1));
    }
    let result = scanner::scan_modpack(modpack_path, source, target, &[])
        .map_err(|error| format!("scan failed: {error}"))?;
    let report = report(&result);
    if json {
        println!("{}", pyjson::dumps_indent(&report, 2));
    } else {
        print_report(&report);
    }
    Ok(ExitCode::SUCCESS)
}
