//! Resolve client language tables in the enabled resource-pack stack. A
//! resource pack can supply just a target locale, and a higher pack wins
//! per key, including when its value is empty.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;

use super::{
    ControlledScanError, LanguageFilePair, Observer, ScanPhase, SourceOverride, TranslationFile,
};
use crate::archive;
use crate::handlers::Handler;
use crate::text;
use crate::textures::Texture;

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

pub(super) fn enabled_packs(
    modpack: &Path,
    overlay: Option<&archive::Overlay>,
    observer: &impl Observer,
) -> Result<EnabledPacks, ControlledScanError> {
    let Some((relative, game_dir)) = OPTIONS_CANDIDATES.iter().find_map(|&(dir, game)| {
        let relative = if dir.is_empty() {
            OPTIONS_FILE.to_owned()
        } else {
            format!("{dir}/{OPTIONS_FILE}")
        };
        let present = match overlay.and_then(|overlay| overlay.read(&relative)) {
            Some(read) => read.is_ok(),
            None => modpack.join(&relative).is_file(),
        };
        present.then_some((relative, game))
    }) else {
        return Ok(EnabledPacks::new());
    };
    let Ok(bytes) = archive::read_path_over(modpack, &relative, overlay) else {
        return Ok(EnabledPacks::new());
    };
    let mut packs = EnabledPacks::new();
    for id in parse_enabled_packs(&text::decode(&bytes)) {
        observer.check()?;
        if let Some((path, folder)) = resolve_pack(modpack, game_dir, &id) {
            packs.insert(path, folder);
        }
    }
    Ok(packs)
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

/// The layer an active asset file belongs to and its path below `assets/`,
/// which names the same resource in every layer. `None` for a pack that is
/// installed but not selected.
pub(super) fn mounted<'a>(path: &'a str, enabled: &EnabledPacks) -> Option<(usize, &'a str)> {
    if let Some(asset) = path.strip_prefix("resources/") {
        return Some((OVERLAY, asset));
    }
    let (layer, member) = if let Some((archive, member)) = archive::split_member(path) {
        let layer = if archive.starts_with("mods/") {
            MOD
        } else {
            enabled.get_index_of(archive)? + FIRST_PACK
        };
        (layer, member)
    } else if let Some(member) = path.strip_prefix("kubejs/") {
        (OVERLAY, member)
    } else {
        enabled
            .iter()
            .enumerate()
            .filter(|(_, (_, folder))| **folder)
            .find_map(|(index, (pack, _))| {
                let member = path.strip_prefix(pack.as_str())?.strip_prefix('/')?;
                Some((index + FIRST_PACK, member))
            })?
    };
    Some((layer, member.strip_prefix("assets/")?))
}

/// Whether `pack` is in a folder whose packs a loader puts on without asking.
pub(super) fn always_mounted(pack: &str) -> bool {
    let parent = pack.rsplit_once('/').map(|(parent, _)| parent);
    parent.is_some_and(|parent| LOADER_PACK_ROOTS.contains(&parent))
}

/// The path below `assets/` by which the game knows a picture that a scan
/// found; `None` for one that only a menu knows by its file.
pub fn asset(path: &str) -> Option<&str> {
    if let Some((_, member)) = archive::split_member(path) {
        return member.strip_prefix("assets/");
    }
    let folder = path.strip_prefix("resources/");
    if let Some(asset) = folder.or_else(|| path.strip_prefix("kubejs/assets/")) {
        return Some(asset);
    }
    let (pack, asset) = path.split_once("/assets/")?;
    let (parent, _) = pack.rsplit_once('/')?;
    (is_pack_root(parent) || parent.ends_with("/resourcepacks")).then_some(asset)
}

/// [`mounted`], also for the packs a loader puts on without asking.
pub(super) fn shown<'a>(path: &'a str, enabled: &EnabledPacks) -> Option<(usize, &'a str)> {
    mounted(path, enabled).or_else(|| {
        let (pack, asset) = path.split_once("/assets/")?;
        let pack = pack.strip_suffix('!').unwrap_or(pack);
        always_mounted(pack).then_some((OVERLAY, asset))
    })
}

/// The pictures the game shows: of those for one asset the one in the highest
/// layer, and none that is the letters of a font. `textures` come in the
/// order of a scan.
pub(super) fn on_top(
    textures: Vec<Texture>,
    glyphs: &HashSet<String>,
    enabled: &EnabledPacks,
) -> Vec<Texture> {
    let mut top: HashMap<String, (usize, usize)> = HashMap::new();
    for (at, texture) in textures.iter().enumerate() {
        if let Some((layer, asset)) = shown(&texture.path, enabled) {
            let best = top.entry(asset.to_owned()).or_insert((layer, at));
            if layer > best.0 {
                *best = (layer, at);
            }
        }
    }
    let mut at = 0..;
    let mut textures = textures;
    textures.retain(|texture| {
        let at = at.next().expect("numbers don't end");
        shown(&texture.path, enabled).is_none_or(|(_, asset)| {
            top[asset].1 == at && !glyphs.contains(&format!("assets/{asset}"))
        })
    });
    textures
}

/// Exact language resource location and its mount. Other handlers and
/// config language tables cannot draw from this stack.
pub(crate) fn asset_language(path: &str) -> Option<(&str, &str, &str, &'static str)> {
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

/// Whether the jar of a mod is mounted there, or one inside it, and not a
/// pack the mod brings.
fn is_mod_jar(mount: &str) -> bool {
    let jar = mount.rsplit(archive::MEMBER_SEPARATOR).next();
    jar.is_some_and(|jar| jar.to_ascii_lowercase().ends_with(".jar"))
}

/// KubeJS mounts `kubejs/assets` and Resource Loader `resources` over every
/// mod, below the selected packs, whether or not options.txt names them.
const ALWAYS_ON: [&str; 2] = ["kubejs", "resources"];

/// The language table an always-on folder holds, as [`asset_language`] names it.
fn always_on_language(path: &str) -> Option<(&str, &str, &'static str)> {
    if let Some((mount, namespace, locale, format)) = asset_language(path) {
        return ALWAYS_ON
            .contains(&mount)
            .then_some((namespace, locale, format));
    }
    // Resource Loader's folder is an assets folder itself.
    let (namespace, file) = path.strip_prefix("resources/")?.split_once("/lang/")?;
    let (locale, extension) = file.rsplit_once('.')?;
    let format = match extension.to_ascii_lowercase().as_str() {
        "json" => "json",
        "lang" => "lang",
        _ => return None,
    };
    (!namespace.contains('/') && !locale.contains('/')).then_some((namespace, locale, format))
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

/// Layer priorities: mod assets, the always-on folders, then the selected
/// packs in their order. Only the packs also change the words in the table of
/// the mod.
const MOD: usize = 0;
const OVERLAY: usize = 1;
const FIRST_PACK: usize = 2;

#[derive(Clone, Copy)]
struct Layer {
    file: usize,
    /// `None` for an unselected pack.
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
    observer: &impl Observer,
) -> Result<(HashMap<usize, Resolution>, Vec<SourceOverride>), ControlledScanError> {
    let mut pair_indices = HashMap::new();
    for pair in pairs {
        observer.check()?;
        pair_indices.insert(pair.source_index, pair.target_index);
    }
    let mut slots: HashMap<(&str, &str), Slot> = HashMap::new();
    for (index, file) in files.iter().enumerate() {
        observer.check()?;
        if file.handler != Handler::Language || file.entries.as_ref().is_none_or(|e| e.is_empty()) {
            continue;
        }
        let in_pack = || {
            let (mount, namespace, locale, format) = asset_language(&file.input_path)?;
            let parent = mount.rsplit_once('/').map(|(parent, _)| parent);
            let priority = if file.file_type == "mod" && is_mod_jar(mount) {
                Some(MOD)
            } else if let Some(index) = enabled.get_index_of(mount) {
                Some(index + FIRST_PACK)
            } else if parent.is_some_and(is_pack_root) {
                None
            } else {
                return None;
            };
            Some((namespace, locale, format, priority))
        };
        let always_on = always_on_language(&file.input_path)
            .map(|(namespace, locale, format)| (namespace, locale, format, Some(OVERLAY)));
        let Some((namespace, locale, format, priority)) = always_on.or_else(in_pack) else {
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
    observer.begin(ScanPhase::Overlay, Some(slots.len()));
    for slot in slots.values_mut() {
        observer.check()?;
        if slot.sources.is_empty() {
            observer.advance();
            continue;
        }
        if let [source] = slot.sources.as_slice()
            && (slot.targets.is_empty()
                || slot.targets.len() == 1
                    && pair_indices.get(&source.file) == Some(&Some(slot.targets[0].file)))
        {
            observer.advance();
            continue;
        }
        let order = |layer: &Layer| (layer.priority, layer.file);
        slot.sources.sort_unstable_by_key(order);
        slot.targets.sort_unstable_by_key(order);
        resolve_slot(
            slot,
            &pair_indices,
            files,
            &mut resolutions,
            &mut replacements,
            observer,
        )?;
        observer.advance();
    }
    drop(slots);

    let mut applied = vec![0; enabled.len()];
    for (source, target, priority) in replacements {
        observer.check()?;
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
        applied[priority - FIRST_PACK] += 1;
    }
    let summary = enabled
        .keys()
        .zip(applied)
        .filter(|(_, keys)| *keys > 0)
        .map(|(path, keys)| SourceOverride {
            pack: crate::handlers::file_name(path).to_owned(),
            keys,
        })
        .collect();
    Ok((resolutions, summary))
}

fn resolve_slot(
    slot: &Slot,
    pairs: &HashMap<usize, Option<usize>>,
    files: &[TranslationFile],
    resolutions: &mut HashMap<usize, Resolution>,
    replacements: &mut Vec<(Row, Row, usize)>,
    observer: &impl Observer,
) -> Result<(), ControlledScanError> {
    let entries = |file: usize| files[file].entries.as_ref().unwrap();
    let mut targets = HashMap::new();
    for layer in &slot.targets {
        observer.check()?;
        for (entry, key) in entries(layer.file).keys().enumerate() {
            if entry.is_multiple_of(128) {
                observer.check()?;
            }
            targets.insert(
                key.as_str(),
                (
                    Row {
                        file: layer.file,
                        entry,
                    },
                    layer.priority,
                ),
            );
        }
    }
    // A resource pack that says a line otherwise mostly means the same, but a
    // modpack that does it in its own folder made another thing of it. What
    // the mod has for the line is the name of the old one.
    let is_renamed = |key: &str, text: &str| {
        let mut before = slot
            .sources
            .iter()
            .filter(|layer| layer.priority == Some(MOD))
            .filter_map(|layer| entries(layer.file).get(key))
            .peekable();
        before.peek().is_some() && before.all(|old| old != text)
    };
    let mut owners = HashMap::new();
    for layer in &slot.sources {
        observer.check()?;
        if !pairs.contains_key(&layer.file) {
            continue;
        }
        for (entry, key) in entries(layer.file).keys().enumerate() {
            if entry.is_multiple_of(128) {
                observer.check()?;
            }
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
        observer.check()?;
        let pair = pairs.get(&layer.file);
        for (entry, (key, value)) in entries(layer.file).iter().enumerate() {
            if entry.is_multiple_of(128) {
                observer.check()?;
            }
            let owner = owners.get(key.as_str());
            if layer.priority == Some(MOD)
                && let Some(&Owner::Active(row, priority)) = owner
                && priority >= FIRST_PACK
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
            let mut target = targets.get(key.as_str()).copied();
            if (layer.priority, target.map(|(_, at)| at)) == (Some(OVERLAY), Some(Some(MOD)))
                && is_renamed(key, value)
            {
                target = None;
            }
            let target = target.map(|(row, _)| row);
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
    Ok(())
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
