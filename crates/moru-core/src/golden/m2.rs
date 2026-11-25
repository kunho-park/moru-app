//! Golden checks for lang files (`lang.json`), the modpack scan
//! (`scan.json`), validation (`validate.json`) and the resource-pack
//! export (`export.json`). Tree-based cases are replayed on a fresh copy
//! under a temporary root.

use std::fs;
use std::path::Path;

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::tree::{self, blob, case_root, materialize, snapshot, tree_bytes, zip_members};
use super::{GoldenError, GoldenFile, SectionReport, pairs_value, validate_export_paths};
use crate::handlers::{self, Handler};
use crate::output::{self, FileOutput, OutputConfig, OutputError, PACK_ICON, mcmeta};
use crate::parsers::Format;
use crate::scanner::{self, ScanResult};
use crate::text;
use crate::validator::{self, Glossary, ProperNounRule, TermRule, Validator};

fn io_error(file: &GoldenFile, error: std::io::Error) -> GoldenError {
    file.error(format!("replaying a case: {error}"))
}

// --- lang.json ------------------------------------------------------------------

pub(super) fn check_lang(file: &GoldenFile) -> Result<Vec<SectionReport>, GoldenError> {
    let mut reports = Vec::new();
    for (section, format) in [("json_parse", Format::Json), ("lang_parse", Format::Lang)] {
        let mut report = SectionReport::new("lang", section);
        for (index, case) in file.cases(section)?.iter().enumerate() {
            let input = text::decode(&tree::blob_bytes(&case["input"]));
            let (result, error) = match format.parse_text(&input) {
                Ok(entries) => (pairs_value(&entries), false),
                Err(_) => (Value::Null, true),
            };
            let actual = json!({"input": case["input"], "result": result, "error": error});
            report.record(index, case, &actual);
        }
        reports.push(report);
    }
    for (section, format) in [("json_dump", Format::Json), ("lang_dump", Format::Lang)] {
        let mut report = SectionReport::new("lang", section);
        for (index, case) in file.cases(section)?.iter().enumerate() {
            let original = if case["original"].is_null() {
                String::new()
            } else {
                text::decode(&tree::blob_bytes(&case["original"]))
            };
            let data = file.string_pairs(&case["data"])?;
            let output = blob(format.dump_text(&original, &data).as_bytes());
            let actual =
                json!({"original": case["original"], "data": case["data"], "output": output});
            report.record(index, case, &actual);
        }
        reports.push(report);
    }
    Ok(reports)
}

// --- scan.json ------------------------------------------------------------------

/// The scan report the golden file stores: sorted, plus the extracted
/// entries of every language file.
fn scan_report(result: &ScanResult) -> Value {
    let mut paired: Vec<(&str, &str, &str, &str)> = result
        .paired_files
        .iter()
        .map(|p| {
            (
                p.source_path.as_str(),
                p.target_path.as_deref().unwrap_or_default(),
                p.namespace.as_str(),
                p.mod_id.as_str(),
            )
        })
        .collect();
    paired.sort();
    paired.dedup();
    let mut source_only: Vec<(&str, &str, &str)> = result
        .source_only_files
        .iter()
        .map(|p| {
            (
                p.source_path.as_str(),
                p.namespace.as_str(),
                p.mod_id.as_str(),
            )
        })
        .collect();
    source_only.sort();
    source_only.dedup();
    let mut target_only: Vec<&str> = result
        .target_only_files
        .iter()
        .map(String::as_str)
        .collect();
    target_only.sort();
    target_only.dedup();
    let mut files: Vec<(&str, &str, &str, &str, &str, &str)> = result
        .translation_files
        .iter()
        .map(|f| {
            (
                f.input_path.as_str(),
                f.file_type,
                f.lang_type.as_str(),
                f.category.as_str(),
                f.handler.name(),
                f.jar_name.as_deref().unwrap_or_default(),
            )
        })
        .collect();
    files.sort();
    files.dedup();
    let mut language: Vec<_> = result
        .translation_files
        .iter()
        .filter(|f| f.handler == Handler::Language)
        .collect();
    language.sort_by(|a, b| a.input_path.cmp(&b.input_path));
    language.dedup_by(|a, b| a.input_path == b.input_path);
    let entries: Vec<Value> = language
        .into_iter()
        .map(|f| {
            let extracted = f.entries.clone().unwrap_or_default();
            json!({"path": f.input_path, "entries": pairs_value(&extracted)})
        })
        .collect();
    let mut excluded: Vec<[&str; 2]> = result
        .excluded_mods
        .iter()
        .map(|m| [m.mod_id.as_str(), m.jar_name.as_str()])
        .collect();
    excluded.sort();
    json!({
        "totals": {
            "source_files": result.total_source_files,
            "target_files": result.total_target_files,
            "paired": result.total_paired,
        },
        "paired": paired.iter().map(|(s, t, n, m)| json!({"source": s, "target": t, "namespace": n, "mod_id": m})).collect::<Vec<_>>(),
        "source_only": source_only.iter().map(|(s, n, m)| json!({"source": s, "namespace": n, "mod_id": m})).collect::<Vec<_>>(),
        "target_only": target_only,
        "files": files.iter().map(|(p, ft, lt, c, h, j)| json!({
            "path": p, "file_type": ft, "lang_type": lt, "category": c, "handler": h, "jar_name": j,
        })).collect::<Vec<_>>(),
        "excluded_mods": excluded,
        "source_overrides": result.source_overrides.iter().map(|o| json!([o.pack, o.keys])).collect::<Vec<_>>(),
        "entries": entries,
    })
}

/// Replay one scan case. A scan that writes anything into the modpack
/// fails the case.
fn replay_scan(file: &GoldenFile, case: &Value) -> Result<Value, GoldenError> {
    let root_dir = case_root().map_err(|e| io_error(file, e))?;
    let root = root_dir.path().join("modpack");
    let entries = case["tree"]
        .as_array()
        .ok_or_else(|| file.error("scan case without tree"))?;
    materialize(entries, &root).map_err(|e| io_error(file, e))?;
    let before = tree_bytes(&root).map_err(|e| io_error(file, e))?;
    let blacklist = file.strings(&case["mod_blacklist"])?;
    let result = match scanner::scan_modpack(
        &root,
        file.str(case, "source_locale")?,
        file.str(case, "target_locale")?,
        &blacklist,
    ) {
        Ok(result) => scan_report(&result),
        Err(_) => Value::Null,
    };
    let after = tree_bytes(&root).map_err(|e| io_error(file, e))?;
    let mut actual = case.clone();
    actual["result"] = if before == after {
        result
    } else {
        json!("the scan changed the modpack folder")
    };
    Ok(actual)
}

pub(super) fn check_scan(file: &GoldenFile) -> Result<Vec<SectionReport>, GoldenError> {
    let mut scans = SectionReport::new("scan", "scans");
    for (index, case) in file.cases("scans")?.iter().enumerate() {
        scans.record(index, case, &replay_scan(file, case)?);
    }

    let mut classify = SectionReport::new("scan", "classify");
    for (index, case) in file.cases("classify")?.iter().enumerate() {
        let path = file.str(case, "path")?;
        let actual =
            json!({"path": path, "handler": handlers::handler_for(path).map(Handler::name)});
        classify.record(index, case, &actual);
    }

    let mut base = SectionReport::new("scan", "base_path");
    for (index, case) in file.cases("base_path")?.iter().enumerate() {
        let path = file.str(case, "path")?;
        base.record(
            index,
            case,
            &json!({"path": path, "base": scanner::base_path(path)}),
        );
    }

    let mut locale = SectionReport::new("scan", "path_has_locale");
    for (index, case) in file.cases("path_has_locale")?.iter().enumerate() {
        let (path, code) = (file.str(case, "path")?, file.str(case, "locale")?);
        let actual =
            json!({"path": path, "locale": code, "result": scanner::path_has_locale(path, code)});
        locale.record(index, case, &actual);
    }

    let mut names = SectionReport::new("scan", "mod_names");
    for (index, case) in file.cases("mod_names")?.iter().enumerate() {
        let jar = file.str(case, "jar")?;
        let actual = json!({"jar": jar, "clean": scanner::clean_mod_name(jar), "category": scanner::mod_category(jar)});
        names.record(index, case, &actual);
    }

    let mut ids = SectionReport::new("scan", "normalize_mod_id");
    for (index, case) in file.cases("normalize_mod_id")?.iter().enumerate() {
        let text = file.str(case, "text")?;
        ids.record(
            index,
            case,
            &json!({"text": text, "id": scanner::normalize_mod_id(text)}),
        );
    }

    Ok(vec![scans, classify, base, locale, names, ids])
}

// --- validate.json -----------------------------------------------------------------

fn glossary_of(file: &GoldenFile, value: &Value) -> Result<Option<Glossary>, GoldenError> {
    if value.is_null() {
        return Ok(None);
    }
    let rules = |key: &str| value[key].as_array().cloned().unwrap_or_default();
    let mut glossary = Glossary::default();
    for rule in rules("term_rules") {
        glossary.term_rules.push(TermRule {
            target: file.str(&rule, "term_ko")?.to_owned(),
            aliases: file.strings(&rule["aliases"])?,
        });
    }
    for rule in rules("proper_noun_rules") {
        glossary.proper_noun_rules.push(ProperNounRule {
            source_like: file.str(&rule, "source_like")?.to_owned(),
            preferred: file.str(&rule, "preferred_ko")?.to_owned(),
            aliases: file.strings(&rule["aliases"])?,
        });
    }
    Ok(Some(glossary))
}

pub(super) fn check_validate(file: &GoldenFile) -> Result<Vec<SectionReport>, GoldenError> {
    let mut validate = SectionReport::new("validate", "validate");
    for (index, case) in file.cases("validate")?.iter().enumerate() {
        let source: IndexMap<String, String> = file.string_pairs(&case["source"])?;
        let translated: IndexMap<String, String> = file.string_pairs(&case["translated"])?;
        let result =
            Validator::new(glossary_of(file, &case["glossary"])?).validate(&source, &translated);
        let actual = json!({
            "source": case["source"],
            "translated": case["translated"],
            "glossary": case["glossary"],
            "result": {
                "is_valid": result.is_valid,
                "errors_count": result.errors_count,
                "warnings_count": result.warnings_count,
                "issues": result.issues.iter().map(|issue| json!({
                    "issue_type": issue.issue_type.as_str(),
                    "severity": issue.severity.as_str(),
                    "key": issue.key,
                    "message": issue.message,
                    "source_value": issue.source_value,
                    "translated_value": issue.translated_value,
                    "suggestion": issue.suggestion,
                })).collect::<Vec<_>>(),
            },
        });
        validate.record(index, case, &actual);
    }

    let mut checks = SectionReport::new("validate", "check_protected");
    for (index, case) in file.cases("check_protected")?.iter().enumerate() {
        let source = file.str(case, "source")?;
        let translated = case["translated"].as_str();
        let actual = json!({"source": source, "translated": translated, "errors": validator::check_protected(source, translated)});
        checks.record(index, case, &actual);
    }

    let mut strips = SectionReport::new("validate", "strip_invented_formatting");
    for (index, case) in file.cases("strip_invented_formatting")?.iter().enumerate() {
        let (source, translated) = (file.str(case, "source")?, file.str(case, "translated")?);
        let actual = json!({"source": source, "translated": translated, "result": validator::strip_invented_formatting(source, translated)});
        strips.record(index, case, &actual);
    }
    Ok(vec![validate, checks, strips])
}

// --- export.json -------------------------------------------------------------------

/// The bundled icon stands in as `{"icon": true}`: the export must ship
/// it, but which picture it is belongs to the asset, not the export.
fn mark_icon(entry: &mut Value, name_key: &str) {
    let is_icon = entry[name_key]
        .as_str()
        .is_some_and(|name| handlers::file_name(name) == "pack.png")
        && tree::blob_bytes(entry) == PACK_ICON;
    if is_icon && let Value::Object(fields) = entry {
        fields.remove("text");
        fields.remove("base64");
        fields.insert("icon".to_owned(), json!(true));
    }
}

fn replay_export(file: &GoldenFile, case: &Value) -> Result<Value, GoldenError> {
    let root_dir = case_root().map_err(|e| io_error(file, e))?;
    let root = root_dir.path().join("fixture");
    let entries = case["tree"]
        .as_array()
        .ok_or_else(|| file.error("export case without tree"))?;
    let root_str = root
        .to_str()
        .ok_or_else(|| file.error("the scratch root is not UTF-8"))?;
    let cfg = &case["config"];
    let under = |field| -> Result<String, GoldenError> {
        let rel = file.str(cfg, field)?;
        tree::validate_relative_path(rel).map_err(|e| io_error(file, e))?;
        root.join(rel)
            .into_os_string()
            .into_string()
            .map_err(|_| file.error("the scratch path is not UTF-8"))
    };
    let mut config = OutputConfig::new(&under("modpack_root")?, &under("output_dir")?);
    config.source_locale = file.str(cfg, "source_locale")?.to_owned();
    config.target_locale = file.str(cfg, "target_locale")?.to_owned();
    config.pack_format = file.usize(cfg, "pack_format")? as u32;
    config.description = Some(file.str(cfg, "description")?.to_owned());
    let mut files = Vec::new();
    for item in case["files"]
        .as_array()
        .ok_or_else(|| file.error("export case without files"))?
    {
        files.push(FileOutput {
            source_path: file.str(item, "source_path")?.to_owned(),
            fresh: file.string_pairs(&item["fresh"])?,
            full: file.string_pairs(&item["full"])?,
            namespace: file.str(item, "namespace")?.to_owned(),
            ..FileOutput::default()
        });
    }
    validate_export_paths(&config, &files).map_err(|e| io_error(file, e))?;
    materialize(entries, &root).map_err(|e| io_error(file, e))?;
    let mut actual = case.clone();
    let result = match output::generate(&config, &files) {
        Err(OutputError::Unsupported { .. }) => Value::Null,
        // The v1 capture omitted source templates for unported formats.
        // Refusing an absent template must still leave the output untouched.
        Err(OutputError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(OutputError::Io(error)) => return Err(io_error(file, error)),
        Ok(result) => {
            let mut zips = serde_json::Map::new();
            for (name, tree_dir) in [
                ("resourcepack", config.resourcepack_dir()),
                ("overrides", config.overrides_dir()),
            ] {
                let tree_dir = Path::new(&tree_dir);
                let has_files = tree_dir.is_dir()
                    && snapshot(tree_dir, &[])
                        .map_err(|e| io_error(file, e))?
                        .iter()
                        .any(|e| e["dir"].is_null());
                if has_files {
                    let archive = root_dir.path().join(format!("{name}.zip"));
                    output::create_zip_from_directory(tree_dir, &archive)
                        .map_err(|e| io_error(file, e))?;
                    let bytes = fs::read(&archive).map_err(|e| io_error(file, e))?;
                    let mut members = zip_members(&bytes).unwrap_or_default();
                    members.iter_mut().for_each(|m| mark_icon(m, "name"));
                    zips.insert(name.to_owned(), json!(members));
                }
            }
            let rel_root = |path: &str| {
                Path::new(path)
                    .strip_prefix(&root)
                    .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| path.to_owned())
            };
            let output_dir = Path::new(&config.output_dir);
            let mut output = if output_dir.is_dir() {
                snapshot(output_dir, &[]).map_err(|e| io_error(file, e))?
            } else {
                Vec::new()
            };
            output.iter_mut().for_each(|e| mark_icon(e, "path"));
            json!({
                "resourcepack_files": result.resourcepack_files.iter().map(|p| rel_root(p)).collect::<Vec<_>>(),
                "override_files": result.override_files.iter().map(|p| rel_root(p)).collect::<Vec<_>>(),
                "pack_mcmeta": result.pack_mcmeta.as_deref().map(rel_root),
                "pack_icon": result.pack_icon.as_deref().map(rel_root),
                "skipped_existing": result.skipped_existing,
                "jar_data_losses": result.jar_data_losses.iter().map(|loss| json!([loss.source_path, loss.r#mod, loss.entry_count])).collect::<Vec<_>>(),
                "errors": result.errors.iter().map(|message| message.replace(root_str, "<root>")).collect::<Vec<_>>(),
                "output": output,
                "zips": zips,
            })
        }
    };
    actual["result"] = result;
    if actual["result"].is_null() {
        actual["tree"] = json!([]);
    }
    Ok(actual)
}

pub(super) fn check_export(file: &GoldenFile) -> Result<Vec<SectionReport>, GoldenError> {
    let mut generate = SectionReport::new("export", "generate");
    for (index, case) in file.cases("generate")?.iter().enumerate() {
        generate.record(index, case, &replay_export(file, case)?);
    }

    let mut formats = SectionReport::new("export", "pack_format");
    for (index, case) in file.cases("pack_format")?.iter().enumerate() {
        let version = case["mc_version"].as_str();
        let format =
            output::pack_format_for_minecraft_version(version, output::DEFAULT_PACK_FORMAT);
        formats.record(
            index,
            case,
            &json!({"mc_version": version, "pack_format": format}),
        );
    }

    let mut routes = SectionReport::new("export", "route");
    for (index, case) in file.cases("route")?.iter().enumerate() {
        let path = file.str(case, "path")?;
        let actual = json!({"path": path, "route": output::route_for(path).as_str(), "jar": output::jar_name_for(path)});
        routes.record(index, case, &actual);
    }

    let mut locales = SectionReport::new("export", "replace_locale");
    for (index, case) in file.cases("replace_locale")?.iter().enumerate() {
        let (path, source, target) = (
            file.str(case, "path")?,
            file.str(case, "source")?,
            file.str(case, "target")?,
        );
        let preserve = case["preserve_case"].as_bool().unwrap_or(true);
        let actual = json!({
            "path": path, "source": source, "target": target, "preserve_case": preserve,
            "result": output::replace_locale_in_path(path, source, target, preserve),
        });
        locales.record(index, case, &actual);
    }

    let mut widths = SectionReport::new("export", "text_width");
    for (index, case) in file.cases("text_width")?.iter().enumerate() {
        let text = file.str(case, "text")?;
        widths.record(
            index,
            case,
            &json!({"text": text, "width": mcmeta::text_width(text)}),
        );
    }

    let mut fits = SectionReport::new("export", "fit_description");
    for (index, case) in file.cases("fit_description")?.iter().enumerate() {
        let text = file.str(case, "text")?;
        let actual = json!({
            "text": text,
            "lines": mcmeta::visual_lines(text, mcmeta::SAFE_LINE_WIDTH),
            "result": mcmeta::fit_description(text),
        });
        fits.record(index, case, &actual);
    }
    Ok(vec![generate, formats, routes, locales, widths, fits])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (GoldenFile, Value) {
        let file = GoldenFile {
            path: "export.json".into(),
            root: Value::Null,
        };
        let case = json!({
            "config": {
                "modpack_root": "fixture-modpack",
                "output_dir": "out",
                "source_locale": "en_us",
                "target_locale": "ko_kr",
                "pack_format": 15,
                "description": "sample",
            },
            "tree": [],
            "files": [{
                "source_path": "config/ftbquests/quests/chapter.snbt",
                "namespace": "ftbquests",
                "fresh": [["sample", "translated"]],
                "full": [["sample", "translated"]]
            }],
            "result": null
        });
        (file, case)
    }

    #[test]
    fn replay_keeps_the_relative_missing_template_case() {
        let (file, case) = fixture();
        assert_eq!(replay_export(&file, &case).unwrap(), case);
    }

    #[test]
    fn replay_cannot_use_absolute_or_parent_paths_from_its_config() {
        let (file, case) = fixture();
        let outside = tempfile::tempdir().unwrap();
        let tree = outside.path().join("resourcepack");
        fs::create_dir(&tree).unwrap();
        let sentinel = tree.join("keep.txt");
        fs::write(&sentinel, "untouched").unwrap();
        for field in ["modpack_root", "output_dir"] {
            for path in ["../unrelated", outside.path().to_str().unwrap()] {
                let mut input = case.clone();
                input["config"][field] = json!(path);
                assert!(replay_export(&file, &input).is_err(), "{field}: {path}");
            }
        }
        assert_eq!(fs::read_to_string(sentinel).unwrap(), "untouched");
    }
}
