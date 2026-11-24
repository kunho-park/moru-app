//! Golden parity with the Python engine.
//!
//! `engine/tools/golden_dump.py` writes v1's results to `golden/*.json`;
//! this module recomputes every case with the Rust port and compares. The
//! `*_case` builders produce the dump's exact JSON shapes, so the CLI's
//! ad-hoc output diffs directly against Python's.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};

use crate::batching::{self, Entries};
use crate::placeholder;
use crate::pyre;

mod m2;
mod tree;

/// Pass/fail counts for one section of one golden file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionReport {
    pub module: &'static str,
    pub section: &'static str,
    pub passed: usize,
    pub failures: Vec<String>,
}

impl SectionReport {
    fn new(module: &'static str, section: &'static str) -> Self {
        SectionReport {
            module,
            section,
            passed: 0,
            failures: Vec::new(),
        }
    }

    fn record(&mut self, index: usize, expected: &Value, actual: &Value) {
        if expected == actual {
            self.passed += 1;
        } else {
            self.failures.push(format!(
                "{}.{}[{index}]: expected {} got {}",
                self.module,
                self.section,
                truncate(&expected.to_string()),
                truncate(&actual.to_string()),
            ));
        }
    }

    pub fn total(&self) -> usize {
        self.passed + self.failures.len()
    }
}

fn truncate(text: &str) -> String {
    const LIMIT: usize = 400;
    match text.char_indices().nth(LIMIT) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

/// A golden file is missing or malformed.
#[derive(Debug)]
pub struct GoldenError {
    pub path: PathBuf,
    pub message: String,
}

impl fmt::Display for GoldenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

impl std::error::Error for GoldenError {}

struct GoldenFile {
    path: PathBuf,
    root: Value,
}

impl GoldenFile {
    fn load(dir: &Path, name: &str) -> Result<Self, GoldenError> {
        let path = dir.join(name);
        let text = fs::read_to_string(&path).map_err(|error| GoldenError {
            path: path.clone(),
            message: error.to_string(),
        })?;
        let root = serde_json::from_str(&text).map_err(|error| GoldenError {
            path: path.clone(),
            message: error.to_string(),
        })?;
        Ok(GoldenFile { path, root })
    }

    fn error(&self, message: impl Into<String>) -> GoldenError {
        GoldenError {
            path: self.path.clone(),
            message: message.into(),
        }
    }

    fn cases(&self, section: &str) -> Result<&Vec<Value>, GoldenError> {
        self.root[section]
            .as_array()
            .ok_or_else(|| self.error(format!("missing array `{section}`")))
    }

    fn str<'a>(&self, case: &'a Value, field: &str) -> Result<&'a str, GoldenError> {
        case[field]
            .as_str()
            .ok_or_else(|| self.error(format!("case field `{field}` is not a string")))
    }

    fn usize(&self, case: &Value, field: &str) -> Result<usize, GoldenError> {
        case[field]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| self.error(format!("case field `{field}` is not a count")))
    }

    fn pairs(&self, value: &Value) -> Result<IndexMap<String, Value>, GoldenError> {
        let malformed = || self.error("expected a list of [key, value] pairs");
        let mut map = IndexMap::new();
        for pair in value.as_array().ok_or_else(malformed)? {
            match pair.as_array().map(Vec::as_slice) {
                Some([Value::String(key), value]) => {
                    map.insert(key.clone(), value.clone());
                }
                _ => return Err(malformed()),
            }
        }
        Ok(map)
    }

    fn string_pairs(&self, value: &Value) -> Result<Entries, GoldenError> {
        self.pairs(value)?
            .into_iter()
            .map(|(key, value)| match value {
                Value::String(text) => Ok((key, text)),
                _ => Err(self.error("expected string values")),
            })
            .collect()
    }

    fn strings(&self, value: &Value) -> Result<Vec<String>, GoldenError> {
        value
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .ok_or_else(|| self.error("expected a list of strings"))
    }
}

fn pairs_value<T: Into<Value> + Clone>(map: &IndexMap<String, T>) -> Value {
    Value::Array(
        map.iter()
            .map(|(key, value)| json!([key, value.clone().into()]))
            .collect(),
    )
}

// --- case builders (the dump's JSON shapes) -----------------------------------

/// `protect()` result as `golden/placeholder.json` `protect[]` writes it.
pub fn protect_case(text: &str) -> Value {
    let protected = placeholder::protect(text);
    let counts: serde_json::Map<String, Value> = placeholder::count_placeholders(text)
        .into_iter()
        .map(|(pattern, count)| (pattern.name().to_owned(), json!(count)))
        .collect();
    json!({
        "text": text,
        "protected": protected.protected,
        "placeholders": protected.placeholders.iter().map(|p| json!({
            "original": p.original,
            "token": p.token,
            "kind": p.kind.as_str(),
            "position": p.position,
        })).collect::<Vec<_>>(),
        "collapsed_positional_arg": protected
            .collapsed_positional_arg()
            .map(|c| json!([c.token, c.literal, c.occurrences])),
        "is_only_placeholders": protected.is_only_placeholders(),
        "count_placeholders": counts,
    })
}

/// `restore()` outcome as `golden/placeholder.json` `restore[]` writes it.
pub fn restore_case(text: &str, translated: &str) -> Value {
    let (result, error) = match placeholder::protect(text).restore(translated) {
        Ok(result) => (Some(result), None),
        Err(error) => (None, Some(error.to_string())),
    };
    json!({"text": text, "translated": translated, "result": result, "error": error})
}

/// `continuation_groups()` as `golden/batching.json` writes it.
pub fn groups_case(keys: &[String]) -> Value {
    json!({
        "keys": keys,
        "groups": batching::continuation_groups(keys.iter().map(String::as_str)),
    })
}

/// `dedup_entries()` as `golden/batching.json` writes it.
pub fn dedup_case(entries: &Entries) -> Value {
    let (unique, aliases) = batching::dedup_entries(entries);
    json!({
        "entries": pairs_value(entries),
        "unique": pairs_value(&unique),
        "aliases": pairs_value(&aliases),
    })
}

/// `expand_aliases()` as `golden/batching.json` writes it.
pub fn expand_case(results: &IndexMap<String, Value>, aliases: &Entries) -> Value {
    json!({
        "results": pairs_value(results),
        "aliases": pairs_value(aliases),
        "expanded": pairs_value(&batching::expand_aliases(results, aliases)),
    })
}

/// One `pack_batches()` run as `golden/batching.json` writes it: batches as
/// key lists.
pub fn pack_run(entries: &Entries, batch_size: usize, max_batch_chars: usize) -> Value {
    let batches = batching::pack_batches(entries, batch_size, max_batch_chars);
    json!({
        "batch_size": batch_size,
        "max_batch_chars": max_batch_chars,
        "batches": batches
            .iter()
            .map(|batch| batch.keys().cloned().collect::<Vec<_>>())
            .collect::<Vec<_>>(),
    })
}

// --- checks -------------------------------------------------------------------

/// Run every golden comparison in `dir`.
pub fn check_dir(dir: &Path) -> Result<Vec<SectionReport>, GoldenError> {
    let mut reports = check_placeholder(&GoldenFile::load(dir, "placeholder.json")?)?;
    reports.extend(check_batching(&GoldenFile::load(dir, "batching.json")?)?);
    reports.push(check_unicode(&GoldenFile::load(
        dir,
        "unicode_classes.json",
    )?)?);
    reports.extend(m2::check_lang(&GoldenFile::load(dir, "lang.json")?)?);
    reports.extend(m2::check_scan(&GoldenFile::load(dir, "scan.json")?)?);
    reports.extend(m2::check_validate(&GoldenFile::load(
        dir,
        "validate.json",
    )?)?);
    reports.extend(m2::check_export(&GoldenFile::load(dir, "export.json")?)?);
    Ok(reports)
}

fn check_placeholder(file: &GoldenFile) -> Result<Vec<SectionReport>, GoldenError> {
    let mut protect = SectionReport::new("placeholder", "protect");
    for (index, case) in file.cases("protect")?.iter().enumerate() {
        protect.record(index, case, &protect_case(file.str(case, "text")?));
    }
    let mut restore = SectionReport::new("placeholder", "restore");
    for (index, case) in file.cases("restore")?.iter().enumerate() {
        let actual = restore_case(file.str(case, "text")?, file.str(case, "translated")?);
        restore.record(index, case, &actual);
    }
    Ok(vec![protect, restore])
}

fn check_batching(file: &GoldenFile) -> Result<Vec<SectionReport>, GoldenError> {
    let mut groups = SectionReport::new("batching", "continuation_groups");
    for (index, case) in file.cases("continuation_groups")?.iter().enumerate() {
        groups.record(index, case, &groups_case(&file.strings(&case["keys"])?));
    }

    let mut dedup = SectionReport::new("batching", "dedup");
    for (index, case) in file.cases("dedup")?.iter().enumerate() {
        dedup.record(
            index,
            case,
            &dedup_case(&file.string_pairs(&case["entries"])?),
        );
    }

    let mut expand = SectionReport::new("batching", "expand_aliases");
    for (index, case) in file.cases("expand_aliases")?.iter().enumerate() {
        let results = file.pairs(&case["results"])?;
        let aliases = file.string_pairs(&case["aliases"])?;
        expand.record(index, case, &expand_case(&results, &aliases));
    }

    let mut pack = SectionReport::new("batching", "pack");
    let mut run_index = 0;
    for case in file.cases("pack")? {
        let entries = file.string_pairs(&case["entries"])?;
        let runs = case["runs"]
            .as_array()
            .ok_or_else(|| file.error("pack case without `runs`"))?;
        for run in runs {
            let actual = pack_run(
                &entries,
                file.usize(run, "batch_size")?,
                file.usize(run, "max_batch_chars")?,
            );
            pack.record(run_index, run, &actual);
            run_index += 1;
        }
    }
    Ok(vec![groups, dedup, expand, pack])
}

/// Every Unicode scalar value, in order.
fn all_scalars() -> String {
    (0..=0x10FFFF).filter_map(char::from_u32).collect()
}

fn ranges_of(chars: impl Iterator<Item = char>) -> Value {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for c in chars {
        let code = u32::from(c);
        match ranges.last_mut() {
            Some((_, end)) if *end + 1 == code => *end = code,
            _ => ranges.push((code, code)),
        }
    }
    json!(
        ranges
            .iter()
            .map(|&(a, b)| json!([a, b]))
            .collect::<Vec<_>>()
    )
}

fn check_unicode(file: &GoldenFile) -> Result<SectionReport, GoldenError> {
    let mut report = SectionReport::new("unicode", "classes");
    let header = file.root["header"]["unicode_version"]
        .as_str()
        .unwrap_or("");
    let expected_version = json!(pyre::PYTHON_UNICODE_VERSION);
    let actual_version = json!(header.strip_suffix(".0").unwrap_or(header));
    report.record(0, &expected_version, &actual_version);

    let classes = &file.root["classes"];
    let scalars = all_scalars();
    let fragments = [
        ("digit", pyre::digit_class()),
        ("space", format!("[{}]", pyre::SPACE)),
        ("word", pyre::WORD.to_owned()),
        ("mc_color_ignorecase", pyre::MC_COLOR_CODE.to_owned()),
    ];
    for (index, (name, fragment)) in fragments.into_iter().enumerate() {
        let class = Regex::new(&format!("(?:{fragment})+"))
            .map_err(|error| file.error(format!("class `{name}`: {error}")))?;
        let actual = ranges_of(class.find_iter(&scalars).flat_map(|m| m.as_str().chars()));
        report.record(index + 1, &classes[name], &actual);
    }
    let strip_set = ranges_of(scalars.chars().filter(|&c| pyre::is_space(c)));
    report.record(5, &classes["space"], &strip_set);
    Ok(report)
}
