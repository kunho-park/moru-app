//! Resolve client language tables in the enabled resource-pack stack. A
//! resource pack can supply just a target locale, and a higher pack wins
//! per key, including when its value is empty.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use indexmap::IndexMap;

use super::{LanguageFilePair, SourceOverride, TranslationFile};
use crate::archive;
use crate::handlers::Handler;
use crate::text;

const OPTIONS_FILE: &str = "options.txt";

/// `(options.txt folder, game directory)`: the installed options outrank
/// configured defaults shipped by the pack.
const OPTIONS_CANDIDATES: [(&str, &str); 5] = [
    ("", ""),
    (".minecraft", ".minecraft"),
    ("minecraft", "minecraft"),
    ("configureddefaults", ""),
    ("config/defaultoptions", ""),
];

const RESOURCE_PACKS_PREFIX: &str = "resourcePacks:";
const PACK_FILE_PREFIX: &str = "file/";

const LOADER_PACK_ROOTS: [&str; 4] = [
    "openloader/resources",
    "config/openloader/resources",
    "paxi/resourcepacks",
    "config/paxi/resourcepacks",
];

/// Pack path → whether it is a folder, in lowest to highest priority order.
pub(super) type EnabledPacks = IndexMap<String, bool>;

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

pub(super) fn enabled_packs(modpack: &Path) -> EnabledPacks {
    let Some((options, game_dir)) = OPTIONS_CANDIDATES.iter().find_map(|&(dir, game)| {
        let path = modpack.join(dir).join(OPTIONS_FILE);
        path.is_file().then_some((path, game))
    }) else {
        return EnabledPacks::new();
    };
    let Ok(bytes) = archive::confined_path(modpack, &options).and_then(fs::read) else {
        return EnabledPacks::new();
    };
    parse_enabled_packs(&text::decode(&bytes))
        .iter()
        .filter_map(|id| resolve_pack(modpack, game_dir, id))
        .collect()
}

fn resolve_pack(modpack: &Path, game_dir: &str, id: &str) -> Option<(String, bool)> {
    let resolve = |parent: &str, name: &str| {
        if name.starts_with('.') || !archive::portable_component(name) {
            return None;
        }
        let relative = if game_dir.is_empty() {
            format!("{parent}/{name}")
        } else {
            format!("{game_dir}/{parent}/{name}")
        };
        let path = archive::confined_path(modpack, &modpack.join(&relative)).ok()?;
        let folder = path.is_dir();
        let archive = name.ends_with(".zip")
            || (parent.ends_with("openloader/resources") && name.ends_with(".jar"));
        (folder || archive && path.is_file()).then_some((relative, folder))
    };
    if let Some(name) = id.strip_prefix(PACK_FILE_PREFIX) {
        return resolve("resourcepacks", name);
    }
    if matches!(
        id,
        "vanilla"
            | "fabric"
            | "mod_resources"
            | "programer_art"
            | "programmer_art"
            | "high_contrast"
    ) {
        return None;
    }
    // Open Loader publishes `resources/<name>` IDs; Paxi uses the bare
    // name. Do not infer activation/order from the presence of folders.
    let (roots, name) = if let Some(name) = id
        .strip_prefix("resources/")
        .or_else(|| id.strip_prefix("openloader/resources/"))
    {
        (&LOADER_PACK_ROOTS[..2], name)
    } else {
        (&LOADER_PACK_ROOTS[2..], id)
    };
    let mut mounted = roots.iter().filter_map(|root| resolve(root, name));
    if let Some(first) = mounted.next() {
        return mounted.next().is_none().then_some(first);
    }
    // Older versions store vanilla file-pack names without `file/`.
    resolve("resourcepacks", id)
}

pub(super) fn is_pack_root(root: &str) -> bool {
    root == "resourcepacks" || LOADER_PACK_ROOTS.contains(&root)
}

/// Exact language resource location and its mount. Other handlers and
/// config language tables cannot draw from this stack.
pub(super) fn asset_language(path: &str) -> Option<(&str, &str, &str, &'static str)> {
    let (dir, file) = path.rsplit_once('/')?;
    let (assets, namespace) = dir.strip_suffix("/lang")?.rsplit_once('/')?;
    let (mount, part) = assets.rsplit_once('/').unwrap_or(("", assets));
    if part != "assets" || namespace.starts_with('.') {
        return None;
    }
    let (locale, extension) = file.rsplit_once('.')?;
    let format = if extension.eq_ignore_ascii_case("json") {
        "json"
    } else if extension.eq_ignore_ascii_case("lang") {
        "lang"
    } else {
        return None;
    };
    Some((
        mount.strip_suffix('!').unwrap_or(mount),
        namespace,
        locale,
        format,
    ))
}

pub(crate) fn is_config_pack_lang_member(path: &str) -> bool {
    let Some((archive, _)) = archive::split_member(path) else {
        return false;
    };
    let Some((parent, _)) = archive.rsplit_once('/') else {
        return false;
    };
    let parent = parent
        .strip_prefix(".minecraft/")
        .or_else(|| parent.strip_prefix("minecraft/"))
        .unwrap_or(parent);
    LOADER_PACK_ROOTS.contains(&parent)
        && parent.starts_with("config/")
        && asset_language(path).is_some_and(|(mount, _, _, _)| mount == archive)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Row {
    pub file: usize,
    pub entry: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Resolution {
    /// Source rows owned by another active layer or ambiguous optional packs.
    pub shadowed: Vec<usize>,
    /// `(source row, effective target row)` when the pair alone is not enough.
    pub overlay_targets: Vec<(usize, Row)>,
}

#[derive(Clone, Copy)]
struct Layer {
    file: usize,
    /// Zero for built-in mod assets; `None` for an unselected pack.
    priority: Option<usize>,
}

#[derive(Default)]
struct Slot {
    sources: Vec<Layer>,
    targets: Vec<Layer>,
}

#[derive(Clone, Copy)]
enum Owner {
    Active(Row, usize),
    Optional(usize),
    Ambiguous,
}

/// Build narrow references into the parsed inventory rather than re-opening
/// packs or copying every language table. The inventory and v1 pairing stay
/// intact; only the translation lane consumes the effective layer choices.
pub(super) fn resolve<'a>(
    enabled: &EnabledPacks,
    source_locale: &str,
    target_locale: &str,
    pairs: impl Iterator<Item = &'a LanguageFilePair>,
    files: &mut [TranslationFile],
) -> (HashMap<usize, Resolution>, Vec<SourceOverride>) {
    let pairs: HashMap<usize, Option<usize>> = pairs
        .map(|pair| (pair.source_index, pair.target_index))
        .collect();
    let mut slots: HashMap<(&str, &str), Slot> = HashMap::new();
    for (index, file) in files.iter().enumerate() {
        if file.handler != Handler::Language || file.entries.as_ref().is_none_or(|e| e.is_empty()) {
            continue;
        }
        let Some((mount, namespace, locale, format)) = asset_language(&file.input_path) else {
            continue;
        };
        let priority = if file.file_type == "mod"
            && archive::split_member(&file.input_path).is_some_and(|(jar, _)| jar == mount)
        {
            Some(0)
        } else if let Some(index) = enabled.get_index_of(mount) {
            Some(index + 1)
        } else if mount
            .rsplit_once('/')
            .is_some_and(|(parent, _)| is_pack_root(parent))
        {
            None
        } else {
            continue;
        };
        let layer = Layer {
            file: index,
            priority,
        };
        if locale.eq_ignore_ascii_case(source_locale) {
            slots
                .entry((namespace, format))
                .or_default()
                .sources
                .push(layer);
        } else if priority.is_some() && locale.eq_ignore_ascii_case(target_locale) {
            slots
                .entry((namespace, format))
                .or_default()
                .targets
                .push(layer);
        }
    }

    let mut resolutions = HashMap::<usize, Resolution>::new();
    let mut replacements = Vec::new();
    for slot in slots.values_mut() {
        if slot.sources.is_empty() {
            continue;
        }
        if let [source] = slot.sources.as_slice()
            && (slot.targets.is_empty()
                || slot.targets.len() == 1
                    && pairs.get(&source.file) == Some(&Some(slot.targets[0].file)))
        {
            continue;
        }
        let order = |layer: &Layer| (layer.priority, layer.file);
        slot.sources.sort_unstable_by_key(order);
        slot.targets.sort_unstable_by_key(order);
        resolve_slot(slot, &pairs, files, &mut resolutions, &mut replacements);
    }
    drop(slots);

    let mut applied = vec![0; enabled.len()];
    for (source, target, priority) in replacements {
        let [source_file, target_file] = files
            .get_disjoint_mut([source.file, target.file])
            .expect("a pack overlay and mod file are distinct");
        let (_, current) = source_file
            .entries
            .as_mut()
            .unwrap()
            .get_index_mut(source.entry)
            .unwrap();
        let (_, replacement) = target_file
            .entries
            .as_ref()
            .unwrap()
            .get_index(target.entry)
            .unwrap();
        current.clone_from(replacement);
        applied[priority - 1] += 1;
    }
    let summary = enabled
        .keys()
        .zip(applied)
        .filter_map(|(path, keys)| {
            (keys > 0).then(|| SourceOverride {
                pack: crate::handlers::file_name(path).to_owned(),
                keys,
            })
        })
        .collect();
    (resolutions, summary)
}

fn resolve_slot(
    slot: &Slot,
    pairs: &HashMap<usize, Option<usize>>,
    files: &[TranslationFile],
    resolutions: &mut HashMap<usize, Resolution>,
    replacements: &mut Vec<(Row, Row, usize)>,
) {
    let entries = |file: usize| files[file].entries.as_ref().unwrap();
    let mut targets = HashMap::new();
    for layer in &slot.targets {
        for (entry, key) in entries(layer.file).keys().enumerate() {
            targets.insert(
                key.as_str(),
                Row {
                    file: layer.file,
                    entry,
                },
            );
        }
    }
    let mut owners = HashMap::new();
    for layer in &slot.sources {
        if !pairs.contains_key(&layer.file) {
            continue;
        }
        for (entry, key) in entries(layer.file).keys().enumerate() {
            let row = Row {
                file: layer.file,
                entry,
            };
            if let Some(priority) = layer.priority {
                owners.insert(key.as_str(), Owner::Active(row, priority));
            } else {
                owners
                    .entry(key.as_str())
                    .and_modify(|owner| *owner = Owner::Ambiguous)
                    .or_insert(Owner::Optional(layer.file));
            }
        }
    }
    for layer in &slot.sources {
        let pair = pairs.get(&layer.file);
        for (entry, (key, value)) in entries(layer.file).iter().enumerate() {
            let owner = owners.get(key.as_str());
            if layer.priority == Some(0)
                && let Some(&Owner::Active(row, priority)) = owner
                && priority > 0
                && entries(row.file)
                    .get_index(row.entry)
                    .is_some_and(|(_, ov)| ov != value)
            {
                replacements.push((
                    Row {
                        file: layer.file,
                        entry,
                    },
                    row,
                    priority,
                ));
            }
            let Some(&paired_target) = pair else {
                continue;
            };
            let target = targets.get(key.as_str()).copied();
            let owns_output = match owner {
                Some(Owner::Active(row, _)) => row.file == layer.file,
                Some(Owner::Optional(file)) => *file == layer.file && target.is_none(),
                _ => false,
            };
            if !owns_output {
                resolutions
                    .entry(layer.file)
                    .or_default()
                    .shadowed
                    .push(entry);
            } else if layer.priority.is_some()
                && let Some(target) = target
                && Some(target.file) != paired_target
            {
                resolutions
                    .entry(layer.file)
                    .or_default()
                    .overlay_targets
                    .push((entry, target));
            }
        }
    }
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
