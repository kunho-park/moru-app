//! Strings from the resource packs `options.txt` enables are the text the
//! player actually reads, so they replace the mod's own source strings —
//! in memory, on the entries the scan extracted.

use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::archive::Archive;
use crate::parsers::{Entries, Format};
use crate::text;

const OPTIONS_FILE: &str = "options.txt";

/// `(options.txt folder, resourcepacks parent)`, in probe order: the
/// instance itself, the launcher folders, then the defaults a pack ships.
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
    /// The pack's file or folder name.
    pub pack: String,
}

/// `{namespace: {key: entry}}`.
pub type Overrides = IndexMap<String, IndexMap<String, OverrideEntry>>;

/// `(options.txt, resourcepacks folder)` of the first candidate present.
fn find_instance_options(modpack: &Path) -> Option<(PathBuf, PathBuf)> {
    OPTIONS_CANDIDATES
        .iter()
        .find_map(|&(options_dir, pack_dir)| {
            let options = modpack.join(options_dir).join(OPTIONS_FILE);
            options
                .is_file()
                .then(|| (options, modpack.join(pack_dir).join("resourcepacks")))
        })
}

/// Pack names on the `resourcePacks:` line, lowest priority first. A line
/// that is not a JSON list of names enables nothing.
pub fn parse_enabled_packs(text: &str) -> Vec<String> {
    let Some(payload) = text
        .split(['\n', '\r'])
        .find_map(|line| line.strip_prefix(RESOURCE_PACKS_PREFIX))
    else {
        return Vec::new();
    };
    match serde_json::from_str::<serde_json::Value>(payload.trim()) {
        Ok(serde_json::Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| match item {
                serde_json::Value::String(name) if !name.is_empty() => Some(name),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The pack's path under the root, or None for built-in packs, names that
/// would leave the folder, and packs missing from disk.
fn resolve_pack(root: &Path, name: &str) -> Option<PathBuf> {
    let relative = name.strip_prefix(PACK_FILE_PREFIX).unwrap_or(name);
    if relative.is_empty()
        || relative.contains('/')
        || relative.contains('\\')
        || relative.starts_with('.')
    {
        return None;
    }
    let candidate = root.join(relative);
    candidate.exists().then_some(candidate)
}

/// `(namespace, format)` for `assets/<ns>/lang/<source locale>.<json|lang>`.
fn lang_member(member: &str, source_locale: &str) -> Option<(String, Format)> {
    let unified = member.replace('\\', "/");
    let parts: Vec<&str> = unified.split('/').collect();
    let [assets, namespace, lang, file] = parts.as_slice() else {
        return None;
    };
    if *assets != "assets" || *lang != "lang" {
        return None;
    }
    let (stem, _) = file.rsplit_once('.')?;
    if stem.to_lowercase() != source_locale {
        return None;
    }
    Some(((*namespace).to_owned(), Format::for_path(file)?))
}

fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// `{namespace: {key: value}}` from one pack, a folder or a zip.
fn read_pack_entries(pack: &Path, source_locale: &str) -> IndexMap<String, Entries> {
    let mut entries: IndexMap<String, Entries> = IndexMap::new();
    let mut absorb = |namespace: String, format: Format, bytes: &[u8]| {
        if let Ok(parsed) = format.parse_text(&text::decode(bytes))
            && !parsed.is_empty()
        {
            entries.entry(namespace).or_default().extend(parsed);
        }
    };
    if pack.is_dir() {
        let assets = pack.join("assets");
        for namespace in sorted_names(&assets) {
            let lang = assets.join(&namespace).join("lang");
            for file in sorted_names(&lang) {
                let member = format!("assets/{namespace}/lang/{file}");
                let Some((namespace, format)) = lang_member(&member, source_locale) else {
                    continue;
                };
                if let Ok(bytes) =
                    crate::archive::confined_path(pack, &lang.join(&file)).and_then(fs::read)
                {
                    absorb(namespace, format, &bytes);
                }
            }
        }
        return entries;
    }
    let Ok(mut zip) = Archive::open(pack) else {
        return entries;
    };
    for member in zip.members() {
        let Some((namespace, format)) = lang_member(&member.name, source_locale) else {
            continue;
        };
        if let Ok(bytes) = zip.read_index(member.index) {
            absorb(namespace, format, &bytes);
        }
    }
    entries
}

/// The merged overrides (later packs win) and the names of the packs that
/// contributed, in `options.txt` order.
pub fn collect_overrides(modpack: &Path, source_locale: &str) -> (Overrides, Vec<String>) {
    let mut overrides = Overrides::new();
    let mut packs_read = Vec::new();
    let Some((options, root)) = find_instance_options(modpack) else {
        return (overrides, packs_read);
    };
    let Ok(bytes) = crate::archive::confined_path(modpack, &options).and_then(fs::read) else {
        return (overrides, packs_read);
    };
    for name in parse_enabled_packs(&text::decode(&bytes)) {
        let Some(pack) = resolve_pack(&root, &name) else {
            continue;
        };
        let Ok(resolved) = crate::archive::confined_path(modpack, &pack) else {
            continue;
        };
        let entries = read_pack_entries(&resolved, source_locale);
        if entries.is_empty() {
            continue;
        }
        let pack_name = pack
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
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
    (overrides, packs_read)
}

/// Replace the overridden values in `entries`; count replacements per
/// pack. A value the pack repeats unchanged is not a replacement.
pub fn apply_overrides(
    entries: &mut Entries,
    overrides: &IndexMap<String, OverrideEntry>,
) -> IndexMap<String, usize> {
    let mut applied: IndexMap<String, usize> = IndexMap::new();
    for (key, current) in entries.iter_mut() {
        let Some(entry) = overrides.get(key) else {
            continue;
        };
        if &entry.value == current {
            continue;
        }
        current.clone_from(&entry.value);
        *applied.entry(entry.pack.clone()).or_default() += 1;
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incompatible_pack_line_is_not_the_enabled_list() {
        let text = "incompatibleResourcePacks:[\"file/Old.zip\"]\nresourcePacks:[\"vanilla\",\"file/New.zip\"]\n";
        assert_eq!(parse_enabled_packs(text), ["vanilla", "file/New.zip"]);
    }

    #[test]
    fn a_line_that_is_not_a_list_enables_nothing() {
        assert!(parse_enabled_packs("resourcePacks:[\"vanilla\",\n").is_empty());
        assert!(parse_enabled_packs("resourcePacks:5").is_empty());
        assert!(parse_enabled_packs("resourcePacks:\"ab\"").is_empty());
    }
}
