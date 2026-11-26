//! A server function cannot be overridden by a client resource pack. Archive-owned
//! files ship in a separate vanilla datapack; never modify or redistribute the source jar.
use std::collections::HashMap;
use std::{io, path::Path};

use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::archive;

pub(super) const ROOT: &str = "moru-world-datapacks";
pub(super) const INSTALL: &str = "moru-translation 폴더(pack.mcmeta 포함)를 사용할 월드의 datapacks 폴더 안에 복사하세요. /reload 후 /datapack list enabled 에서 확인하고 원본보다 높은 우선순위로 활성화하세요.\n\nCopy the moru-translation folder, including pack.mcmeta, into the world's datapacks folder. Reload and check /datapack list enabled. Enable the translation after its original datapack.\n";

/// For a directly opened data pack, or a server file in a mod/zip, install a stand-alone overlay.
/// Loose files in kubejs/data or a loader's existing pack are drop-in overrides at their old path.
pub(super) fn location(path: &str) -> Option<(&str, &str)> {
    if let Some((archive, member)) = archive::split_member(path) {
        let data = member.strip_prefix("data/")?;
        crate::structured::datapack::accepts(member).then_some((archive, data))
    } else {
        path.strip_prefix("data/")
            .filter(|_| crate::structured::datapack::accepts(path))
            .map(|data| ("", data))
    }
}

pub(super) const DIR: &str = "moru-world-datapacks/moru-translation";

type PackFormat = serde_json::Map<String, Value>;

enum Blocked<'a> {
    Duplicate(&'a str),
    UnknownFormat,
    IncompatibleFormats,
}

#[derive(Default)]
pub struct ServerPackPreflight<'a> {
    blocked: IndexMap<&'a str, Blocked<'a>>,
    format: Option<PackFormat>,
}

impl<'a> ServerPackPreflight<'a> {
    pub fn blocked_paths(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.blocked.keys().copied()
    }

    pub fn blocks(&self, path: &str) -> bool {
        self.blocked.contains_key(path)
    }

    pub(super) fn error(&self, path: &str) -> Option<io::Error> {
        Some(match self.blocked.get(path)? {
            Blocked::Duplicate(member) => io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Multiple sources define data/{member}; select the active datapack before exporting."
                ),
            ),
            Blocked::UnknownFormat => io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{path}: The server datapack format is unknown. Select the Minecraft release instead of reusing a resource pack format."
                ),
            ),
            Blocked::IncompatibleFormats => io::Error::new(
                io::ErrorKind::InvalidData,
                "The source datapacks declare different formats. Specify their installed Minecraft release.",
            ),
        })
    }

    pub(super) fn metadata(self, target_locale: &str) -> Option<String> {
        let mut pack = self.format?;
        pack.insert(
            "description".into(),
            json!(format!("moru · {target_locale} · server text")),
        );
        Some(json!({"pack":pack}).to_string())
    }
}

/// Check the members that would be installed in the one world datapack. Each
/// input is `(source_path, has_text_to_deliver)`. A member without text can
/// still own a conflicting ID, but does not need output metadata of its own.
pub fn preflight_server_pack<'a>(
    root: &Path,
    minecraft_version: Option<&str>,
    sources: impl IntoIterator<Item = (&'a str, bool)>,
) -> ServerPackPreflight<'a> {
    preflight_server_pack_controlled(root, minecraft_version, sources, &|| false)
        .expect("uncontrolled datapack preflight cannot be interrupted")
}

/// As above, but stop before inspecting another member or opening another
/// origin for inherited metadata. Never return a partially checked pack.
pub fn preflight_server_pack_controlled<'a>(
    root: &Path,
    minecraft_version: Option<&str>,
    sources: impl IntoIterator<Item = (&'a str, bool)>,
    interrupted: &impl Fn() -> bool,
) -> Option<ServerPackPreflight<'a>> {
    let mut result = ServerPackPreflight::default();
    // Every member of an ID, and whether one of them has text to deliver.
    let mut ids: IndexMap<_, (Vec<(&'a str, &'a str)>, bool)> = IndexMap::new();
    let mut active = Vec::new();
    for (path, has_text) in sources {
        if interrupted() {
            return None;
        }
        let Some((origin, member)) = location(path) else {
            continue;
        };
        let (namespace, tail) = member.split_once('/').expect("datapack namespace");
        let (registry, name) = tail.split_once('/').expect("datapack registry");
        // The pre-1.21 plural directory names refer to the same registries.
        let (members, text) = ids
            .entry((namespace, registry.trim_end_matches('s'), name))
            .or_default();
        members.push((path, member));
        *text |= has_text;
        if has_text {
            active.push((path, origin));
        }
    }
    // Only an ID the pack would write can be ambiguous. Mods that replace the
    // same textless loot table or building are not a reason to stop.
    for (members, text) in ids.into_values() {
        if text && members.len() > 1 {
            for (path, member) in members {
                result.blocked.insert(path, Blocked::Duplicate(member));
            }
        }
    }
    if interrupted() {
        return None;
    }
    if active.is_empty() {
        return Some(result);
    }

    // Read each origin at most once. Unknown origins and duplicates do
    // not vote on metadata. A known release needs only one active member.
    let release = minecraft_version.and_then(format_for_release);
    let mut known = HashMap::new();
    let mut incompatible = false;
    for &(path, origin) in &active {
        if interrupted() {
            return None;
        }
        if result.blocked.contains_key(path) {
            continue;
        }
        if let Some((major, minor)) = release {
            let mut pack = PackFormat::new();
            if major >= 88 {
                pack.insert("min_format".into(), json!([major, minor]));
                pack.insert("max_format".into(), json!([major, minor]));
            } else {
                pack.insert("pack_format".into(), json!(major));
            }
            result.format = Some(pack);
            return Some(result);
        }
        let known = *known.entry(origin).or_insert_with(|| {
            let Some(pack) = inherited_format(root, origin) else {
                return false;
            };
            if let Some(format) = &result.format {
                incompatible |= format != &pack;
            } else {
                result.format = Some(pack);
            }
            true
        });
        if !known {
            result.blocked.insert(path, Blocked::UnknownFormat);
        }
    }

    if incompatible {
        result.format = None;
        for (path, _) in active {
            if interrupted() {
                return None;
            }
            result
                .blocked
                .entry(path)
                .or_insert(Blocked::IncompatibleFormats);
        }
    }
    (!interrupted()).then_some(result)
}

fn inherited_format(root: &Path, origin: &str) -> Option<PackFormat> {
    // A jar's own pack.mcmeta may describe *client* resources. Only inherit
    // from a datapack opened directly or found as a datapack ZIP.
    let name = if origin.is_empty() {
        "pack.mcmeta".into()
    } else if origin.ends_with(".zip") {
        archive::member_path(origin, "pack.mcmeta")
    } else {
        return None;
    };
    let mut data: Value = serde_json::from_slice(&archive::read_path(root, &name).ok()?).ok()?;
    let Value::Object(mut pack) = data.as_object_mut()?.remove("pack")? else {
        return None;
    };
    pack.retain(|field, _| {
        matches!(
            field.as_str(),
            "pack_format" | "min_format" | "max_format" | "supported_formats"
        )
    });
    let legacy = pack.get("pack_format").and_then(format_number);
    let valid = match (pack.get("min_format"), pack.get("max_format")) {
        (Some(min), Some(max)) => format_bound(min, 0)
            .zip(format_bound(max, i32::MAX))
            .is_some_and(|(min, max)| min <= max),
        (None, None) => legacy.is_some_and(|format| format > 0),
        _ => false,
    };
    valid.then_some(pack)
}

fn format_number(value: &Value) -> Option<i32> {
    i32::try_from(value.as_u64()?).ok()
}

// In modern metadata an omitted minor version spans all minors of the major.
// https://www.minecraft.net/en-us/article/minecraft-java-edition-1-21-9
fn format_bound(value: &Value, default_minor: i32) -> Option<(i32, i32)> {
    let (major, minor) = match value.as_array().map(Vec::as_slice) {
        Some([major, minor]) => (format_number(major)?, format_number(minor)?),
        Some([major]) => (format_number(major)?, default_minor),
        None => (format_number(value)?, default_minor),
        _ => return None,
    };
    (major > 0).then_some((major, minor))
}

// Minecraft version.json, pack_version.data (public release history: misode/mcmeta summary/versions/data.json).
// Exact matches: a new release or snapshot must not inherit a stale format.
fn format_for_release(release: &str) -> Option<(u32, u32)> {
    Some(match release {
        "1.13" | "1.13.1" | "1.13.2" | "1.14" | "1.14.1" | "1.14.2" | "1.14.3" | "1.14.4" => (4, 0),
        "1.15" | "1.15.1" | "1.15.2" | "1.16" | "1.16.1" => (5, 0),
        "1.16.2" | "1.16.3" | "1.16.4" | "1.16.5" => (6, 0),
        "1.17" | "1.17.1" => (7, 0),
        "1.18" | "1.18.1" => (8, 0),
        "1.18.2" => (9, 0),
        "1.19" | "1.19.1" | "1.19.2" | "1.19.3" => (10, 0),
        "1.19.4" => (12, 0),
        "1.20" | "1.20.1" => (15, 0),
        "1.20.2" => (18, 0),
        "1.20.3" | "1.20.4" => (26, 0),
        "1.20.5" | "1.20.6" => (41, 0),
        "1.21" | "1.21.1" => (48, 0),
        "1.21.2" | "1.21.3" => (57, 0),
        "1.21.4" => (61, 0),
        "1.21.5" => (71, 0),
        "1.21.6" => (80, 0),
        "1.21.7" | "1.21.8" => (81, 0),
        "1.21.9" | "1.21.10" => (88, 0),
        "1.21.11" => (94, 1),
        "26.1" | "26.1.1" | "26.1.2" => (101, 1),
        "26.2" => (107, 1),
        "26.3" => (121, 0),
        _ => return None,
    })
}

#[cfg(test)]
mod control_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn unknown_release_can_stop_during_origin_preflight_after_inventory_is_consumed() {
        let root = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..16)
            .map(|i| format!("datapacks/pack{i}.zip!/data/demo/function/f{i}.mcfunction"))
            .collect();
        let mut paths = paths.iter();
        let listed = Cell::new(false);
        let sources = std::iter::from_fn(|| {
            let next = paths.next().map(|path| (path.as_str(), true));
            if next.is_none() {
                listed.set(true);
            }
            next
        });
        let checks = Cell::new(0);
        let stopped = preflight_server_pack_controlled(root.path(), None, sources, &|| {
            if !listed.get() {
                return false;
            }
            checks.set(checks.get() + 1);
            checks.get() == 6
        });
        assert!(stopped.is_none());
        assert_eq!(checks.get(), 6);
    }
}
