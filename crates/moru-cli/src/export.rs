//! `moru export`: generate the resource pack (and lang overrides) for
//! translated entries, optionally zipped the way the desktop export names
//! its archives, or the translated copy of a map.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use indexmap::IndexMap;
use moru_core::archive;
use moru_core::golden;
use moru_core::handlers::Handler;
use moru_core::lock::{self, Modpack, Origin};
use moru_core::output::{self, FileOutput, OutputConfig};
use moru_core::parsers::Entries;
use moru_core::world;
use serde_json::{Value, json};

use crate::desktop_inputs;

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

fn config_of(input: &Value, root: &Path) -> Result<OutputConfig, String> {
    let root = root.to_str().ok_or("the modpack root is not UTF-8")?;
    let mut config = OutputConfig::new(root, "");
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

struct Manifest {
    config: OutputConfig,
    files: Vec<FileOutput>,
    map: bool,
}

fn manifest(entries: &Path, selected_root: Option<&Path>) -> Result<Manifest, String> {
    let entries = desktop_inputs::regular_file(entries)?;
    let text = fs::read_to_string(&entries)
        .map_err(|error| format!("reading {}: {error}", entries.display()))?;
    let input: Value = serde_json::from_str(&text)
        .map_err(|error| format!("{} is not JSON: {error}", entries.display()))?;
    let root = match selected_root {
        Some(root) => root,
        // Legacy CLI roots are explicitly supplied by the CLI caller's
        // manifest. Desktop dispatch always provides its own picker grant.
        None => {
            Path::new(string_field(&input, "modpack_root")?.ok_or("`modpack_root` is required")?)
        }
    };
    let root = desktop_inputs::source(root)?;
    let config = config_of(&input, &root)?;
    let files = files_of(&input)?;
    golden::validate_export_paths(&config, &files).map_err(|error| error.to_string())?;
    // A map is read from its own list of files, never by a path from here.
    if root.is_file() || world::holds_save(&root)? {
        return Ok(Manifest {
            config,
            files,
            map: true,
        });
    }

    let verify_file = |name| match golden::confined_file(&root, name) {
        Ok(_) => Ok(()),
        // An absent original may still allow output; retain the generator's
        // format-specific handling of missing templates.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{name:?}: {error}")),
    };
    let mut checked = HashSet::new();
    for file in &files {
        let path = &file.source_path;
        let disk_path = archive::split_member(path).map_or(path.as_str(), |(archive, _)| archive);
        if checked.insert(disk_path) {
            verify_file(disk_path)?;
        }
        // Loose world data can inherit format metadata from the selected
        // datapack root, independently of the sources listed in the manifest.
        if !file.fresh.is_empty()
            && path.starts_with("data/")
            && !path.contains(archive::MEMBER_SEPARATOR)
            && Handler::Datapack.can_handle(path)
            && checked.insert("pack.mcmeta")
        {
            verify_file("pack.mcmeta")?;
        }
    }
    Ok(Manifest {
        config,
        files,
        map: false,
    })
}

pub(crate) fn preflight_selected(entries: &Path, source_root: &Path) -> Result<(), String> {
    manifest(entries, Some(source_root)).map(|_| ())
}

fn has_files(dir: &Path) -> io::Result<bool> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() || (kind.is_dir() && has_files(&entry.path())?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn output_destination(path: &Path, allow_empty: bool) -> Result<(PathBuf, bool), String> {
    if allow_empty && path.symlink_metadata().is_ok() {
        let out = desktop_inputs::directory(path)?;
        let first = fs::read_dir(&out)
            .and_then(|mut entries| entries.next().transpose())
            .map_err(|error| format!("{}: {error}", out.display()))?;
        if first.is_some() {
            return Err(format!(
                "{} is not empty; choose a new output directory",
                out.display()
            ));
        }
        return Ok((out, false));
    }
    Ok((desktop_inputs::save_path(path)?, true))
}

fn archive_destinations(
    zip: &Path,
    requested_out: &Path,
    out: &Path,
) -> Result<[PathBuf; 2], String> {
    // The CLI also permits --zip at the top level of the new --out.
    // Its parent cannot be canonicalized until we create --out.
    let zip = if zip.parent() == Some(requested_out) {
        desktop_inputs::fresh_child(out, desktop_inputs::basename(zip)?)?
    } else {
        desktop_inputs::save_path(zip)?
    };
    let stem = zip
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or("invalid ZIP name")?;
    let parent = zip.parent().expect("a ZIP destination has a parent");
    let sidecar = desktop_inputs::fresh_child(parent, &format!("{stem}_overrides.zip"))?;
    if zip == out || sidecar == out {
        return Err("the ZIP names must be distinct from the output directory".to_owned());
    }
    let basename = desktop_inputs::basename(&zip)?;
    if parent == out
        && [
            output::RESOURCEPACK_DIRNAME,
            output::OVERRIDES_DIRNAME,
            lock::FILE_NAME,
        ]
        .iter()
        .any(|name| basename.eq_ignore_ascii_case(name))
    {
        return Err("the ZIP name is reserved for export contents".to_owned());
    }
    Ok([zip, sidecar])
}

fn stage_in(parent: &Path) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".moru-export-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent)
}

fn persist(file: tempfile::TempPath, destination: &Path) -> io::Result<()> {
    file.persist_noclobber(destination)
        .map_err(|error| error.error)
}

fn publish_tree(source: &Path, destination: &Path) -> io::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            fs::create_dir(&target)?;
            publish_tree(&path, &target)?;
        } else if kind.is_file() {
            persist(tempfile::TempPath::try_from_path(path)?, &target)?;
        }
    }
    Ok(())
}

fn write_zip(tree: &Path, destination: &Path) -> Result<(), String> {
    let write = || -> io::Result<()> {
        let parent = destination
            .parent()
            .expect("a ZIP destination has a parent");
        let stage = stage_in(parent)?;
        let archive = tempfile::TempPath::try_from_path(stage.path().join("export.zip"))?;
        output::create_zip_from_directory(tree, &archive)?;
        persist(archive, destination)
    };
    write().map_err(|error| format!("{}: {error}", destination.display()))
}

fn cli_child(path: &Path) -> Result<PathBuf, String> {
    // Explicit CLI arguments may use OS aliases (e.g. /var on macOS).
    // Do not resolve the leaf: occupied outputs and file links still fail.
    let parent = desktop_inputs::parent(path);
    let canonical = parent
        .canonicalize()
        .map_err(|error| format!("{}: {error}", parent.display()))?;
    Ok(canonical.join(desktop_inputs::basename(path)?))
}

pub fn run(entries: &Path, out: &Path, zip: Option<&Path>) -> Result<ExitCode, String> {
    let cli_entries = cli_child(entries)?;
    let cli_out = cli_child(out)?;
    let zip = zip
        .map(|zip| {
            if zip.parent() == Some(out) {
                Ok(cli_out.join(desktop_inputs::basename(zip)?))
            } else {
                cli_child(zip)
            }
        })
        .transpose()?;
    run_manifest(
        manifest(&cli_entries, None)?,
        &cli_out,
        zip.as_deref(),
        true,
    )
}

pub(crate) fn run_selected(
    entries: &Path,
    source_root: &Path,
    out: &Path,
    zip: Option<&Path>,
) -> Result<ExitCode, String> {
    run_manifest(manifest(entries, Some(source_root))?, out, zip, false)
}

fn run_manifest(
    Manifest {
        mut config,
        files,
        map,
    }: Manifest,
    requested_out: &Path,
    zip: Option<&Path>,
    allow_empty: bool,
) -> Result<ExitCode, String> {
    if map {
        if zip.is_some() {
            return Err("a map's copy is a zip when the name of --out ends in .zip".to_owned());
        }
        let copied = world::translate(
            Path::new(&config.modpack_root),
            &files,
            &[],
            &desktop_inputs::save_path(requested_out)?,
            &config.source_locale,
            &config.target_locale,
            &|_| (),
        )?;
        crate::print_json(&json!(copied));
        return Ok(if copied.refused.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let (out, create) = output_destination(requested_out, allow_empty)?;
    let zips = zip
        .map(|path| archive_destinations(path, requested_out, &out))
        .transpose()?;
    let out_text = out.to_str().ok_or("the output directory is not UTF-8")?;
    if create {
        fs::create_dir(&out).map_err(|error| format!("{}: {error}", out.display()))?;
    }
    // The desktop caller supplies an absent child of a private directory.
    // A CLI's public destination, even when empty, could acquire other
    // files before generation. Never let the generator prune that tree.
    let stage = allow_empty
        .then(|| stage_in(&out))
        .transpose()
        .map_err(|error| format!("{}: {error}", out.display()))?;
    let work = stage.as_ref().map_or(out.as_path(), |dir| dir.path());
    config.output_dir = work
        .to_str()
        .ok_or("the staging path is not UTF-8")?
        .to_owned();
    let mut result = output::generate(&config, &files).map_err(|error| error.to_string())?;

    let mut archives = serde_json::Map::new();
    if let Some([zip, sidecar]) = zips {
        for (key, tree, archive) in [
            ("zip_path", config.resourcepack_dir(), zip),
            ("overrides_zip_path", config.overrides_dir(), sidecar),
        ] {
            let tree = Path::new(&tree);
            let written =
                if has_files(tree).map_err(|error| format!("{}: {error}", tree.display()))? {
                    write_zip(tree, &archive)?;
                    json!(archive.to_string_lossy())
                } else {
                    Value::Null
                };
            archives.insert(key.to_owned(), written);
        }
    }

    if stage.is_some() {
        publish_tree(work, &out).map_err(|error| format!("{}: {error}", out.display()))?;
        for path in result
            .resourcepack_files
            .iter_mut()
            .chain(&mut result.override_files)
            .chain(&mut result.pack_mcmeta)
            .chain(&mut result.pack_icon)
            .chain(&mut result.lock_path)
        {
            *path = path.replace(&config.output_dir, out_text);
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
        "left_out": result.left_out,
        "refused": result.refused,
        "archives": archives,
        "lock": result.lock.as_ref().map(|lock| json!({
            "path": result.lock_path,
            "files": lock.files().len(),
            "entries": lock.entry_count(),
            "skipped": result.lock_skipped,
        })),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).expect("a Value always serializes")
    );
    Ok(if result.left_out.is_empty() && result.refused.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> tempfile::TempDir {
        // A manually chosen path may not cross an alias such as macOS /var.
        tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
    }

    fn sample_manifest(path: &Path, root: &Path, source_path: &str) -> Value {
        let input = json!({
            "modpack_root": root,
            "files": [{
                "source_path": source_path,
                "fresh": {"hello": "translated"},
                "full": {"hello": "translated"}
            }]
        });
        fs::write(path, input.to_string()).unwrap();
        input
    }

    #[test]
    fn desktop_export_uses_the_picked_root_and_creates_the_overrides_zip() {
        let temp = scratch();
        let root = temp.path().join("picked");
        fs::create_dir_all(root.join("config")).unwrap();
        fs::write(root.join("config/en_us.json"), r#"{"hello":"original"}"#).unwrap();
        let entries = temp.path().join("entries.json");
        let out = temp.path().join("out");
        let zip = temp.path().join("export.zip");
        sample_manifest(
            &entries,
            &temp.path().join("not-the-picked-root"),
            "config/en_us.json",
        );

        assert_eq!(
            run_selected(&entries, &root, &out, Some(&zip)).unwrap(),
            ExitCode::SUCCESS
        );
        let translated = fs::read(out.join("overrides/config/ko_kr.json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&translated).unwrap(),
            json!({"hello": "translated"})
        );
        assert!(!zip.exists());
        assert!(temp.path().join("export_overrides.zip").is_file());
    }

    #[test]
    fn desktop_export_rejects_unsafe_source_paths_and_output_components() {
        let temp = scratch();
        let root = temp.path().join("picked");
        fs::create_dir(&root).unwrap();
        let sentinel = temp.path().join("unrelated.json");
        fs::write(&sentinel, "original").unwrap();
        let entries = temp.path().join("entries.json");
        let out = temp.path().join("out");

        for source in [
            sentinel.to_str().unwrap(),
            "../unrelated.json",
            r"..\unrelated.json",
            "C:unrelated.json",
            "config/en_us.json:stream",
            "config/CON.json",
            "mods/example.jar!/assets/example/../en_us.json",
        ] {
            sample_manifest(&entries, &root, source);
            assert!(
                run_selected(&entries, &root, &out, None).is_err(),
                "{source}"
            );
        }
        let mut input = sample_manifest(&entries, &root, "untranslated/en_us.json");
        input["files"][0]["namespace"] = json!("../elsewhere");
        fs::write(&entries, input.to_string()).unwrap();
        assert!(run_selected(&entries, &root, &out, None).is_err());
        input["files"][0]["namespace"] = json!("sample");
        input["source_locale"] = json!(r"en\us");
        fs::write(&entries, input.to_string()).unwrap();
        assert!(run_selected(&entries, &root, &out, None).is_err());
        input["source_locale"] = json!("en_us");
        input["target_locale"] = json!("x/../elsewhere");
        fs::write(&entries, input.to_string()).unwrap();
        assert!(run_selected(&entries, &root, &out, None).is_err());
        assert!(!out.exists());
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "original");
    }

    #[test]
    fn export_does_not_remove_existing_output_or_overwrite_archives() {
        let temp = scratch();
        let root = temp.path().join("picked");
        fs::create_dir(&root).unwrap();
        let entries = temp.path().join("entries.json");
        sample_manifest(&entries, &root, "elsewhere/en_us.json");
        let existing = temp.path().join("old");
        fs::create_dir_all(existing.join("resourcepack")).unwrap();
        let sentinel = existing.join("resourcepack/keep.txt");
        fs::write(&sentinel, "original").unwrap();
        assert!(run_selected(&entries, &root, &existing, None).is_err());
        assert!(run(&entries, &existing, None).is_err());
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "original");

        let zip = temp.path().join("export.zip");
        let sidecar = temp.path().join("export_overrides.zip");
        fs::write(&sidecar, "unrelated sidecar").unwrap();
        let out = temp.path().join("out");
        assert!(run_selected(&entries, &root, &out, Some(&zip)).is_err());
        // The writer itself must also refuse another file created after preflight.
        assert!(write_zip(&existing.join("resourcepack"), &sidecar).is_err());
        assert!(!out.exists());
        assert!(!zip.exists());
        assert_eq!(fs::read_to_string(&sidecar).unwrap(), "unrelated sidecar");
    }

    #[test]
    fn publication_retains_a_tree_that_appeared_after_preflight() {
        let temp = scratch();
        let generated = stage_in(temp.path()).unwrap();
        fs::create_dir(generated.path().join("resourcepack")).unwrap();
        fs::write(
            generated.path().join("resourcepack/pack.mcmeta"),
            "generated",
        )
        .unwrap();
        let out = temp.path().join("out");
        fs::create_dir_all(out.join("resourcepack")).unwrap();
        let occupied = out.join("resourcepack/pack.mcmeta");
        fs::write(&occupied, "untouched").unwrap();

        assert!(publish_tree(generated.path(), &out).is_err());
        assert_eq!(fs::read_to_string(occupied).unwrap(), "untouched");
    }

    #[test]
    fn cli_still_accepts_an_empty_output_directory_with_zip_inside() {
        let temp = scratch();
        let entries = temp.path().join("entries.json");
        sample_manifest(&entries, temp.path(), "elsewhere/en_us.json");
        let out = temp.path().join("out");
        fs::create_dir(&out).unwrap();
        let zip = out.join("pack.zip");
        assert_eq!(run(&entries, &out, Some(&zip)).unwrap(), ExitCode::SUCCESS);
        assert!(zip.is_file());
        assert!(out.join("resourcepack/pack.mcmeta").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn desktop_export_rejects_symlinks_inside_the_source_root() {
        use std::os::unix::fs::symlink;

        let temp = scratch();
        let root = temp.path().join("picked");
        let other = temp.path().join("other");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(other.join("en_us.json"), r#"{"hello":"original"}"#).unwrap();
        symlink(&other, root.join("config")).unwrap();
        let entries = temp.path().join("entries.json");
        sample_manifest(&entries, &root, "config/en_us.json");
        let out = temp.path().join("out");
        assert!(run_selected(&entries, &root, &out, None).is_err());
        assert!(!out.exists());
    }
}
