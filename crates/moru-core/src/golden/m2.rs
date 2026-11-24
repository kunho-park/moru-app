//! Golden checks for the lang-file slice: parsers (`lang.json`), the
//! modpack scan (`scan.json`), validation (`validate.json`) and the
//! resource-pack export (`export.json`). Tree-based cases are replayed on
//! a fresh copy under a temporary root, as the dump replays them.

use std::fs;
use std::path::Path;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};

use super::tree::{self, blob, case_root, materialize, snapshot, zip_members};
use super::{GoldenError, GoldenFile, SectionReport, all_scalars, pairs_value, ranges_of};
use crate::handlers::{self, Handler};
use crate::output::{self, FileOutput, OutputConfig, OutputError, mcmeta};
use crate::parsers;
use crate::pypath;
use crate::pytext;
use crate::scanner::{self, ScanResult};
use crate::validator::{self, Glossary, ProperNounRule, TermRule, Validator};

fn io_error(file: &GoldenFile, error: std::io::Error) -> GoldenError {
    file.error(format!("replaying a case: {error}"))
}

fn opt_str(value: &Value) -> Option<&str> {
    value.as_str()
}

// --- lang.json ------------------------------------------------------------------

pub(super) fn check_lang(file: &GoldenFile) -> Result<Vec<SectionReport>, GoldenError> {
    let mut reports = Vec::new();
    for (section, suffix) in [("json_parse", ".json"), ("lang_parse", ".lang")] {
        let mut report = SectionReport::new("lang", section);
        for (index, case) in file.cases(section)?.iter().enumerate() {
            let root = case_root().map_err(|e| io_error(file, e))?;
            let path = root.path().join(format!("en_us{suffix}"));
            fs::write(&path, tree::blob_bytes(&case["input"])).map_err(|e| io_error(file, e))?;
            let parsed = if suffix == ".json" {
                parsers::json::parse_file(&path)
            } else {
                parsers::lang::parse_file(&path)
            };
            let (result, error) = match parsed {
                Ok(entries) => (pairs_value(&entries), Value::Null),
                Err(error) => (Value::Null, json!(error.to_string())),
            };
            let actual = json!({"input": case["input"], "result": result, "error": error});
            report.record(index, case, &actual);
        }
        reports.push(report);
    }
    for (section, suffix) in [("json_dump", ".json"), ("lang_dump", ".lang")] {
        let mut report = SectionReport::new("lang", section);
        for (index, case) in file.cases(section)?.iter().enumerate() {
            let root = case_root().map_err(|e| io_error(file, e))?;
            let source = root.path().join(format!("en_us{suffix}"));
            if !case["original"].is_null() {
                fs::write(&source, tree::blob_bytes(&case["original"]))
                    .map_err(|e| io_error(file, e))?;
            }
            let out = root.path().join(format!("ko_kr{suffix}"));
            let data = file.string_pairs(&case["data"])?;
            let written = if suffix == ".json" {
                parsers::json::dump_file(&out, Some(&source), &data)
            } else {
                parsers::lang::dump_file(&out, Some(&source), &data)
            };
            let output = match written {
                Ok(()) => blob(&fs::read(&out).map_err(|e| io_error(file, e))?),
                Err(error) => json!({"error": error.to_string()}),
            };
            let actual =
                json!({"original": case["original"], "data": case["data"], "output": output});
            report.record(index, case, &actual);
        }
        reports.push(report);
    }
    Ok(reports)
}

// --- scan.json ------------------------------------------------------------------

fn rel(path: &str, root: &str) -> String {
    pypath::relative_to(path, root).unwrap_or_else(|| pypath::normalize(path))
}

/// The dump's scan report: sorted, root-relative, plus the extracted
/// entries of every language file and the tree the scan leaves behind.
fn scan_report(result: &ScanResult, root: &str) -> std::io::Result<Value> {
    let mut paired: Vec<(String, String, String, String)> = result
        .paired_files
        .iter()
        .map(|p| {
            (
                rel(&p.source_path, root),
                rel(p.target_path.as_deref().unwrap_or_default(), root),
                p.namespace.clone(),
                p.mod_id.clone(),
            )
        })
        .collect();
    paired.sort();
    paired.dedup();
    let mut source_only: Vec<(String, String, String)> = result
        .source_only_files
        .iter()
        .map(|p| {
            (
                rel(&p.source_path, root),
                p.namespace.clone(),
                p.mod_id.clone(),
            )
        })
        .collect();
    source_only.sort();
    source_only.dedup();
    let mut target_only: Vec<String> = result
        .target_only_files
        .iter()
        .map(|p| rel(p, root))
        .collect();
    target_only.sort();
    target_only.dedup();
    let mut files: Vec<(String, &str, &str, String, &str, String)> = result
        .translation_files
        .iter()
        .map(|f| {
            (
                rel(&f.input_path, root),
                f.file_type,
                f.lang_type.as_str(),
                f.category.clone(),
                f.handler.name(),
                f.jar_name.clone().unwrap_or_default(),
            )
        })
        .collect();
    files.sort();
    files.dedup();
    let mut language: Vec<&str> = result
        .translation_files
        .iter()
        .filter(|f| f.handler == Handler::Language)
        .map(|f| f.input_path.as_str())
        .collect();
    language.sort();
    language.dedup();
    let entries: Vec<Value> = language
        .into_iter()
        .map(|path| {
            let extracted = handlers::extract_language(Path::new(path)).unwrap_or_default();
            json!({"path": rel(path, root), "entries": pairs_value(&extracted)})
        })
        .collect();
    let mut excluded: Vec<[String; 2]> = result
        .excluded_mods
        .iter()
        .map(|m| [m.mod_id.clone(), m.jar_name.clone()])
        .collect();
    excluded.sort();
    Ok(json!({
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
        "tree_after": snapshot(Path::new(root), &[".mct_cache/hardcoded"])?,
    }))
}

fn replay_scan(file: &GoldenFile, case: &Value) -> Result<Value, GoldenError> {
    let root_dir = case_root().map_err(|e| io_error(file, e))?;
    let root = root_dir.path().join("modpack");
    let entries = case["tree"]
        .as_array()
        .ok_or_else(|| file.error("scan case without tree"))?;
    materialize(entries, &root).map_err(|e| io_error(file, e))?;
    let root = root.to_string_lossy().into_owned();
    let blacklist = file.strings(&case["mod_blacklist"])?;
    let result = match scanner::scan_modpack(
        &root,
        file.str(case, "source_locale")?,
        file.str(case, "target_locale")?,
        &blacklist,
    ) {
        Ok(result) => scan_report(&result, &root).map_err(|e| io_error(file, e))?,
        Err(_) => Value::Null,
    };
    let mut actual = case.clone();
    actual["result"] = result;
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

    Ok(vec![
        scans,
        classify,
        base,
        locale,
        names,
        ids,
        check_case_maps(file)?,
        check_classes(file)?,
    ])
}

fn single(f: fn(&str) -> String, c: char) -> String {
    f(c.encode_utf8(&mut [0u8; 4]))
}

fn check_case_maps(file: &GoldenFile) -> Result<SectionReport, GoldenError> {
    let mut report = SectionReport::new("scan", "case_maps");
    let rows = file.cases("case_maps")?;
    let mut listed = std::collections::HashSet::new();
    for (index, row) in rows.iter().enumerate() {
        let c = row[0]
            .as_u64()
            .and_then(|code| char::from_u32(code as u32))
            .ok_or_else(|| file.error("case_maps row without a code point"))?;
        listed.insert(c);
        let actual = json!([
            u32::from(c),
            single(pytext::lower, c),
            single(pytext::upper, c),
            single(pytext::title, c)
        ]);
        report.record(index, row, &actual);
    }
    // Every other code point maps to itself in all three.
    let unexpected: Vec<u32> = (0..=0x10FFFF)
        .filter_map(char::from_u32)
        .filter(|c| !listed.contains(c))
        .filter(|&c| {
            let quick = c.to_lowercase().eq([c]) && c.to_uppercase().eq([c]);
            let me = c.to_string();
            !(quick && single(pytext::title, c) == me)
                && (single(pytext::lower, c) != me
                    || single(pytext::upper, c) != me
                    || single(pytext::title, c) != me)
        })
        .map(u32::from)
        .collect();
    report.record(rows.len(), &json!([]), &json!(unexpected));
    Ok(report)
}

fn predicate(name: &str) -> Option<fn(char) -> bool> {
    Some(match name {
        "alpha" => pytext::is_alpha,
        "cased" => pytext::is_cased,
        "case_ignorable" => pytext::is_case_ignorable,
        "lowercase" => pytext::is_lowercase,
        "uppercase" => pytext::is_uppercase,
        "titlecase" => pytext::is_titlecase,
        _ => return None,
    })
}

/// Python's code points for each property class, against the class body
/// (all scalars) and the predicate's ASCII fast path.
fn check_class_ranges(
    file: &GoldenFile,
    report: &mut SectionReport,
    index: &mut usize,
    name: &str,
    expected: &Value,
) -> Result<(), GoldenError> {
    let body = pytext::CLASSES
        .iter()
        .find(|(class, _)| *class == name)
        .map(|(_, body)| *body)
        .ok_or_else(|| file.error(format!("unknown class `{name}`")))?;
    let regex = Regex::new(&format!("{}+", pytext::unicode_class(body)))
        .map_err(|error| file.error(format!("class `{name}`: {error}")))?;
    let scalars = all_scalars();
    let actual = ranges_of(regex.find_iter(&scalars).flat_map(|m| m.as_str().chars()));
    report.record(*index, expected, &actual);
    *index += 1;
    let test = predicate(name).ok_or_else(|| file.error(format!("no predicate for `{name}`")))?;
    let ascii: Vec<u32> = (0u8..128)
        .map(char::from)
        .filter(|&c| test(c))
        .map(u32::from)
        .collect();
    let expected_ascii: Vec<u32> = (0u8..128)
        .map(char::from)
        .filter(|&c| regex.is_match(c.encode_utf8(&mut [0u8; 4])))
        .map(u32::from)
        .collect();
    report.record(*index, &json!(expected_ascii), &json!(ascii));
    *index += 1;
    Ok(())
}

fn check_classes(file: &GoldenFile) -> Result<SectionReport, GoldenError> {
    let mut report = SectionReport::new("scan", "classes");
    let classes = file.root["classes"]
        .as_object()
        .ok_or_else(|| file.error("missing object `classes`"))?;
    let mut index = 0;
    for (name, expected) in classes {
        check_class_ranges(file, &mut report, &mut index, name, expected)?;
    }
    Ok(report)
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
            term_ko: file.str(&rule, "term_ko")?.to_owned(),
            aliases: file.strings(&rule["aliases"])?,
        });
    }
    for rule in rules("proper_noun_rules") {
        glossary.proper_noun_rules.push(ProperNounRule {
            source_like: file.str(&rule, "source_like")?.to_owned(),
            preferred_ko: file.str(&rule, "preferred_ko")?.to_owned(),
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
        let translated = opt_str(&case["translated"]);
        let actual = json!({"source": source, "translated": translated, "errors": validator::check_protected(source, translated)});
        checks.record(index, case, &actual);
    }

    let mut strips = SectionReport::new("validate", "strip_invented_formatting");
    for (index, case) in file.cases("strip_invented_formatting")?.iter().enumerate() {
        let (source, translated) = (file.str(case, "source")?, file.str(case, "translated")?);
        let actual = json!({"source": source, "translated": translated, "result": validator::strip_invented_formatting(source, translated)});
        strips.record(index, case, &actual);
    }

    let mut alpha = SectionReport::new("validate", "alpha");
    let mut index = 0;
    check_class_ranges(file, &mut alpha, &mut index, "alpha", &file.root["alpha"])?;
    Ok(vec![validate, checks, strips, alpha])
}

// --- export.json -------------------------------------------------------------------

fn replay_export(file: &GoldenFile, case: &Value) -> Result<Value, GoldenError> {
    let root_dir = case_root().map_err(|e| io_error(file, e))?;
    let root = root_dir.path();
    let entries = case["tree"]
        .as_array()
        .ok_or_else(|| file.error("export case without tree"))?;
    materialize(entries, root).map_err(|e| io_error(file, e))?;
    let root_str = root.to_string_lossy().into_owned();
    let under = |rel: &str| pypath::join(&root_str, rel);
    let cfg = &case["config"];
    let mut config = OutputConfig::new(
        &under(file.str(cfg, "modpack_root")?),
        &under(file.str(cfg, "output_dir")?),
    );
    config.source_locale = file.str(cfg, "source_locale")?.to_owned();
    config.target_locale = file.str(cfg, "target_locale")?.to_owned();
    config.pack_format = file.usize(cfg, "pack_format")? as u32;
    config.description = file.str(cfg, "description")?.to_owned();
    let mut files = Vec::new();
    for item in case["files"]
        .as_array()
        .ok_or_else(|| file.error("export case without files"))?
    {
        files.push(FileOutput {
            source_path: under(file.str(item, "source_path")?),
            fresh: file.string_pairs(&item["fresh"])?,
            full: file.string_pairs(&item["full"])?,
            namespace: file.str(item, "namespace")?.to_owned(),
        });
    }
    let mut actual = case.clone();
    let result = match output::generate(&config, &files) {
        Err(OutputError::Unsupported { .. }) => Value::Null,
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
                    let archive = root.join(format!("{name}.zip.out"));
                    output::create_zip_from_directory(tree_dir, &archive)
                        .map_err(|e| io_error(file, e))?;
                    let bytes = fs::read(&archive).map_err(|e| io_error(file, e))?;
                    zips.insert(name.to_owned(), json!(zip_members(&bytes)));
                    fs::remove_file(&archive).map_err(|e| io_error(file, e))?;
                }
            }
            let rel_root = |path: &str| rel(path, &root_str);
            let output_dir = Path::new(&config.output_dir);
            json!({
                "resourcepack_files": result.resourcepack_files.iter().map(|p| rel_root(p)).collect::<Vec<_>>(),
                "override_files": result.override_files.iter().map(|p| rel_root(p)).collect::<Vec<_>>(),
                "pack_mcmeta": result.pack_mcmeta.as_deref().map(rel_root),
                "pack_icon": result.pack_icon.as_deref().map(rel_root),
                "skipped_existing": result.skipped_existing,
                "jar_data_losses": result.jar_data_losses.iter().map(|loss| json!([rel_root(&loss.source_path), loss.r#mod, loss.entry_count])).collect::<Vec<_>>(),
                "errors": result.errors.iter().map(|message| message.replace(&root_str, "<root>")).collect::<Vec<_>>(),
                "output": if output_dir.is_dir() { json!(snapshot(output_dir, &[]).map_err(|e| io_error(file, e))?) } else { json!([]) },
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
        let version = opt_str(&case["mc_version"]);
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
