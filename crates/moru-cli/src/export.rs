//! `moru export`: generate the resource pack (and lang overrides) for
//! translated entries, optionally zipped the way the desktop export names
//! its archives.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use moru_core::output::{self, FileOutput, OutputConfig};
use moru_core::parsers::Entries;
use serde_json::{Value, json};

fn entries_of(value: &Value, what: &str) -> Result<Entries, String> {
    match value {
        Value::Null => Ok(Entries::new()),
        Value::Object(map) => map
            .iter()
            .map(|(key, text)| {
                text.as_str()
                    .map(|text| (key.clone(), text.to_owned()))
                    .ok_or_else(|| format!("{what}.{key} is not a string"))
            })
            .collect(),
        _ => Err(format!("{what} must be an object of strings")),
    }
}

fn string_field<'a>(input: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match &input[key] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text)),
        _ => Err(format!("`{key}` must be a string")),
    }
}

fn config_of(input: &Value, out: &Path) -> Result<OutputConfig, String> {
    let root = string_field(input, "modpack_root")?.ok_or("`modpack_root` is required")?;
    let mut config = OutputConfig::new(root, &out.to_string_lossy());
    if let Some(locale) = string_field(input, "source_locale")? {
        config.source_locale = locale.to_owned();
    }
    if let Some(locale) = string_field(input, "target_locale")? {
        config.target_locale = locale.to_owned();
    }
    if let Some(description) = string_field(input, "description")? {
        config.description = description.to_owned();
    }
    config.pack_format = match (&input["pack_format"], string_field(input, "mc_version")?) {
        (Value::Number(n), _) => n
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("`pack_format` must be a non-negative integer")?,
        (Value::Null, version) => {
            output::pack_format_for_minecraft_version(version, output::DEFAULT_PACK_FORMAT)
        }
        _ => return Err("`pack_format` must be a number".to_owned()),
    };
    Ok(config)
}

fn files_of(input: &Value) -> Result<Vec<FileOutput>, String> {
    let files = input["files"].as_array().ok_or("`files` must be a list")?;
    files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let source_path = string_field(file, "source_path")?
                .ok_or_else(|| format!("files[{index}].source_path is required"))?;
            Ok(FileOutput {
                source_path: source_path.to_owned(),
                fresh: entries_of(&file["fresh"], &format!("files[{index}].fresh"))?,
                full: entries_of(&file["full"], &format!("files[{index}].full"))?,
                namespace: string_field(file, "namespace")?
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect()
}

fn has_files(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.path().is_file() || (entry.path().is_dir() && has_files(&entry.path()))
        })
    })
}

pub fn run(entries: &Path, out: &Path, zip: Option<&Path>) -> Result<ExitCode, String> {
    let text = fs::read_to_string(entries)
        .map_err(|error| format!("reading {}: {error}", entries.display()))?;
    let input: Value = serde_json::from_str(&text)
        .map_err(|error| format!("{} is not JSON: {error}", entries.display()))?;
    let config = config_of(&input, out)?;
    let files = files_of(&input)?;
    let result = output::generate(&config, &files).map_err(|error| error.to_string())?;

    let mut archives = serde_json::Map::new();
    if let Some(zip) = zip {
        let stem = zip
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let overrides_zip = zip.with_file_name(format!("{stem}_overrides.zip"));
        for (key, tree, archive) in [
            ("zip_path", config.resourcepack_dir(), zip.to_path_buf()),
            ("overrides_zip_path", config.overrides_dir(), overrides_zip),
        ] {
            let tree = Path::new(&tree);
            let written = if has_files(tree) {
                output::create_zip_from_directory(tree, &archive)
                    .map_err(|error| error.to_string())?;
                json!(archive.to_string_lossy())
            } else {
                Value::Null
            };
            archives.insert(key.to_owned(), written);
        }
    }

    let summary = json!({
        "resourcepack_files": result.resourcepack_files,
        "override_files": result.override_files,
        "pack_mcmeta": result.pack_mcmeta,
        "pack_icon": result.pack_icon,
        "skipped_existing": result.skipped_existing,
        "jar_data_losses": result.jar_data_losses.iter().map(|loss| json!({
            "source_path": loss.source_path,
            "mod": loss.r#mod,
            "entry_count": loss.entry_count,
        })).collect::<Vec<_>>(),
        "errors": result.errors,
        "archives": archives,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).expect("a Value always serializes")
    );
    Ok(if result.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
