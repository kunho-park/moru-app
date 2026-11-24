//! `scanner/resource_overrides.py`: strings from the resource packs
//! `options.txt` enables are the effective source text, substituted into
//! the mod lang files the scan extracted.

use std::path::Path;

use indexmap::IndexMap;

use super::ScanError;
use super::glob;
use crate::parsers::{Entries, Format};
use crate::pyjson::{self, Json};
use crate::pypath;
use crate::pyre;
use crate::pytext;
use crate::zipfile::{ZipError, ZipFile};

const OPTIONS_FILE: &str = "options.txt";

/// `(options.txt directory, resourcepacks root)`, in probe order.
const OPTIONS_CANDIDATES: [(&str, &str); 5] = [
    (".", "."),
    (".minecraft", ".minecraft"),
    ("minecraft", "minecraft"),
    ("configureddefaults", "."),
    ("config/defaultoptions", "."),
];

const RESOURCE_PACKS_PREFIX: &str = "resourcePacks:";
const PACK_FILE_PREFIX: &str = "file/";

/// One source string an enabled pack replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideEntry {
    pub value: String,
    /// The pack's file or directory name.
    pub pack: String,
}

/// `{namespace: {key: entry}}`.
pub type Overrides = IndexMap<String, IndexMap<String, OverrideEntry>>;

/// `find_instance_options`: `(options.txt, resourcepacks root)`.
fn find_instance_options(modpack: &str) -> Option<(String, String)> {
    OPTIONS_CANDIDATES
        .iter()
        .find_map(|&(options_dir, pack_dir)| {
            let options = pypath::join(&pypath::join(modpack, options_dir), OPTIONS_FILE);
            Path::new(&options).is_file().then(|| {
                (
                    options,
                    pypath::join(&pypath::join(modpack, pack_dir), "resourcepacks"),
                )
            })
        })
}

/// `parse_enabled_packs`: names on the `resourcePacks:` line, lowest
/// priority first. Iterating the decoded value as Python does: a list
/// yields its items, an object its keys, a string its characters; a number
/// or `null` raises `TypeError`, which v1 does not catch.
pub fn parse_enabled_packs(text: &str) -> Result<Vec<String>, ScanError> {
    for line in pytext::splitlines(text) {
        let Some(payload) = line.strip_prefix(RESOURCE_PACKS_PREFIX) else {
            continue;
        };
        let entries = match pyjson::loads(pyre::strip(payload)) {
            Ok(entries) => entries,
            Err(error) if error.is_decode() => return Ok(Vec::new()),
            Err(error) => return Err(ScanError(error.to_string())),
        };
        let names: Vec<String> = match entries {
            Json::Array(items) => items
                .into_iter()
                .filter_map(|item| match item {
                    Json::Str(name) if !name.is_empty() => Some(name),
                    _ => None,
                })
                .collect(),
            Json::Object(map) => map.into_keys().filter(|name| !name.is_empty()).collect(),
            Json::Str(text) => text.chars().map(String::from).collect(),
            other => {
                return Err(ScanError(format!(
                    "TypeError: resourcePacks line holds a non-iterable value: {other:?}"
                )));
            }
        };
        return Ok(names);
    }
    Ok(Vec::new())
}

/// `resolve_pack`: the pack's path under the root, or None for built-ins,
/// escapes and packs missing from disk.
fn resolve_pack(root: &str, name: &str) -> Option<String> {
    let relative = name.strip_prefix(PACK_FILE_PREFIX).unwrap_or(name);
    if relative.is_empty()
        || relative.contains('/')
        || relative.contains('\\')
        || relative.starts_with('.')
    {
        return None;
    }
    let candidate = pypath::join(root, relative);
    let path = Path::new(&candidate);
    (path.is_file() || path.is_dir()).then_some(candidate)
}

/// `_lang_members`: `(namespace, member)` for `assets/<ns>/lang/<locale>.<json|lang>`.
fn lang_member(member: &str, source_locale: &str) -> Option<(String, Format)> {
    let unified = member.replace('\\', "/");
    let parts: Vec<&str> = unified.split('/').collect();
    if parts.len() != 4 || parts[0] != "assets" || parts[2] != "lang" {
        return None;
    }
    let (stem, suffix) = parts[3].rsplit_once('.').unwrap_or(("", parts[3]));
    if pytext::lower(stem) != source_locale {
        return None;
    }
    let format = Format::for_suffix(&format!(".{suffix}"))?;
    // The reader is chosen again from `Path(member).suffix`, which agrees.
    Some((parts[1].to_owned(), format))
}

fn read_with(format: Format, text: &str) -> Option<Entries> {
    format.parse_text(text).ok()
}

/// `read_pack_entries`: `{namespace: {key: value}}` from one pack.
fn read_pack_entries(
    pack: &str,
    source_locale: &str,
) -> Result<IndexMap<String, Entries>, ScanError> {
    let mut entries: IndexMap<String, Entries> = IndexMap::new();
    let mut absorb = |namespace: String, format: Format, text: &str| {
        if let Some(parsed) = read_with(format, text)
            && !parsed.is_empty()
        {
            entries.entry(namespace).or_default().extend(parsed);
        }
    };
    if Path::new(pack).is_dir() {
        let members: Vec<String> = glob::rglob_all(pack)
            .into_iter()
            .filter(|path| Path::new(path).is_file())
            .filter_map(|path| pypath::relative_to(&path, pack))
            .collect();
        for member in members {
            let Some((namespace, format)) = lang_member(&member, source_locale) else {
                continue;
            };
            match pytext::read_text(Path::new(&pypath::join(pack, &member))) {
                Ok(text) => absorb(namespace, format, &text),
                Err(_) => break,
            }
        }
        return Ok(entries);
    }
    let zip = match ZipFile::open(Path::new(pack)) {
        Ok(zip) => zip,
        Err(ZipError::BadZip(_) | ZipError::Io(_)) => return Ok(entries),
        Err(error) => return Err(ScanError(error.to_string())),
    };
    let members: Vec<String> = zip.namelist().map(str::to_owned).collect();
    for member in members {
        let Some((namespace, format)) = lang_member(&member, source_locale) else {
            continue;
        };
        match zip.read(&member) {
            Ok(bytes) => absorb(namespace, format, &pytext::decode_replace(&bytes)),
            Err(ZipError::BadZip(_) | ZipError::Io(_)) => break,
            Err(error) => return Err(ScanError(error.to_string())),
        }
    }
    Ok(entries)
}

/// `collect_overrides`: the merged overrides and the names of the packs
/// that contributed, in `options.txt` order.
pub fn collect_overrides(
    modpack: &str,
    source_locale: &str,
) -> Result<(Overrides, Vec<String>), ScanError> {
    let Some((options, root)) = find_instance_options(modpack) else {
        return Ok((Overrides::new(), Vec::new()));
    };
    let Ok(text) = pytext::read_text(Path::new(&options)) else {
        return Ok((Overrides::new(), Vec::new()));
    };
    let mut overrides = Overrides::new();
    let mut packs_read = Vec::new();
    for name in parse_enabled_packs(&text)? {
        let Some(pack) = resolve_pack(&root, &name) else {
            continue;
        };
        let entries = read_pack_entries(&pack, source_locale)?;
        if entries.is_empty() {
            continue;
        }
        let pack_name = pypath::name(&pack);
        packs_read.push(pack_name.clone());
        for (namespace, mapping) in entries {
            let bucket = overrides.entry(namespace).or_default();
            for (key, value) in mapping {
                bucket.insert(
                    key,
                    OverrideEntry {
                        value,
                        pack: pack_name.clone(),
                    },
                );
            }
        }
    }
    Ok((overrides, packs_read))
}

/// `apply_overrides`: rewrite the file's overridden values in place
/// through its own parser; count replacements per pack.
pub fn apply_overrides(
    path: &str,
    entries: &IndexMap<String, OverrideEntry>,
) -> IndexMap<String, usize> {
    let mut applied: IndexMap<String, usize> = IndexMap::new();
    let path = Path::new(path);
    let Some(format) = Format::for_path(path) else {
        return applied;
    };
    let Ok(parsed) = format.parse(path) else {
        return applied;
    };
    let mut patched = parsed.clone();
    for (key, current) in &parsed {
        let Some(entry) = entries.get(key) else {
            continue;
        };
        if &entry.value == current {
            continue;
        }
        patched.insert(key.clone(), entry.value.clone());
        *applied.entry(entry.pack.clone()).or_default() += 1;
    }
    if applied.is_empty() || format.dump(path, None, &patched).is_err() {
        return IndexMap::new();
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    // tests/test_scanner_resource_overrides.py
    #[test]
    fn incompatible_pack_line_is_not_the_enabled_list() {
        let text = "incompatibleResourcePacks:[\"file/Old.zip\"]\nresourcePacks:[\"vanilla\",\"file/New.zip\"]\n";
        assert_eq!(
            parse_enabled_packs(text).unwrap(),
            ["vanilla", "file/New.zip"]
        );
    }

    #[test]
    fn unparseable_options_line_yields_no_packs() {
        assert!(
            parse_enabled_packs("resourcePacks:[\"vanilla\",\n")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn non_iterable_line_fails_like_v1() {
        assert!(parse_enabled_packs("resourcePacks:5").is_err());
        assert_eq!(
            parse_enabled_packs("resourcePacks:\"ab\"").unwrap(),
            ["a", "b"]
        );
    }
}
