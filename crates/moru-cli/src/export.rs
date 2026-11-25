//! `moru export`: generate the resource pack (and lang overrides) for
//! translated entries, optionally zipped the way the desktop export names
//! its archives.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use indexmap::IndexMap;
use moru_core::lock::{self, Modpack, Origin};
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
    config.description = string_field(input, "description")?.map(str::to_owned);
    config.model = string_field(input, "model")?.map(str::to_owned);
    config.glossary = string_field(input, "glossary")?.map(str::to_owned);
    config.modpack = modpack_of(&input["modpack"])?;
    config.minecraft_version = string_field(input, "mc_version")?.map(str::to_owned);
    config.pack_format = match (&input["pack_format"], config.minecraft_version.as_deref()) {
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

fn modpack_of(value: &Value) -> Result<Option<Modpack>, String> {
    if value.is_null() {
        return Ok(None);
    }
    if !value.is_object() {
        return Err("`modpack` must be an object".to_owned());
    }
    let curseforge = match &value["curseforge"] {
        Value::Null => None,
        id => Some(
            id.as_u64()
                .ok_or("`modpack.curseforge` must be a project id")?,
        ),
    };
    let text = |key: &str| {
        string_field(value, key)
            .map(|text| text.map(str::to_owned))
            .map_err(|_| format!("`modpack.{key}` must be a string"))
    };
    Ok(Some(Modpack {
        curseforge,
        version: text("version")?,
        name: text("name")?,
    }))
}

/// `{key: "review"}` or `{key: ["model", "<maker>/<model>"]}`.
fn origins_of(
    value: &Value,
    what: &str,
) -> Result<IndexMap<String, (Origin, Option<String>)>, String> {
    let Some(map) = value.as_object() else {
        return match value {
            Value::Null => Ok(IndexMap::new()),
            _ => Err(format!("{what} must be an object")),
        };
    };
    map.iter()
        .map(|(key, origin)| {
            let bad = || {
                format!(
                    "{what}.{key} must be \"model\", \"tm\", \"hand\", \"review\" or [\"model\", \"<model>\"]"
                )
            };
            let (name, model) = match origin {
                Value::String(name) => (name.as_str(), None),
                Value::Array(items) => match items.as_slice() {
                    [Value::String(name)] => (name.as_str(), None),
                    [Value::String(name), Value::String(model)] => {
                        (name.as_str(), Some(model.clone()))
                    }
                    _ => return Err(bad()),
                },
                _ => return Err(bad()),
            };
            let origin = Origin::parse(name).ok_or_else(bad)?;
            if model.is_some() && origin != Origin::Model {
                return Err(format!("{what}.{key}: only a \"model\" origin names a model"));
            }
            Ok((key.clone(), (origin, model)))
        })
        .collect()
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
                source: entries_of(&file["source"], &format!("files[{index}].source"))?,
                origins: origins_of(&file["origin"], &format!("files[{index}].origin"))?,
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

    // Without a resource pack the lock stays beside the export, never in
    // the modpack.
    let lock_path = match (&result.lock, &result.lock_path) {
        (Some(lock), None) => {
            let path = out.join(lock::FILE_NAME);
            fs::create_dir_all(out)
                .and_then(|()| fs::write(&path, lock.to_string()))
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Some(path.to_string_lossy().into_owned())
        }
        (_, path) => path.clone(),
    };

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
        "lock": result.lock.as_ref().map(|lock| json!({
            "path": lock_path,
            "files": lock.files().len(),
            "entries": lock.entry_count(),
            "skipped": result.lock_skipped,
        })),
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
