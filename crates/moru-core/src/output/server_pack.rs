//! A server function cannot be overridden by a client resource pack. Archive-owned
//! files ship in a separate vanilla datapack; never modify or redistribute the source jar.
use std::{io, path::Path};

use serde_json::{Value, json};

use super::OutputConfig;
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

pub(super) fn metadata(config: &OutputConfig, origin: &str) -> io::Result<String> {
    let mut pack = serde_json::Map::new();
    if let Some((major, minor)) = config
        .minecraft_version
        .as_deref()
        .and_then(format_for_release)
    {
        if major >= 88 {
            pack.insert("min_format".into(), json!([major, minor]));
            pack.insert("max_format".into(), json!([major, minor]));
        } else {
            pack.insert("pack_format".into(), json!(major));
        }
    } else {
        // A jar's own pack.mcmeta may describe *client* resources. Only inherit from an actual datapack.
        let name = if origin.is_empty() {
            Some("pack.mcmeta".into())
        } else if origin.ends_with(".zip") {
            Some(archive::member_path(origin, "pack.mcmeta"))
        } else {
            None
        };
        let data = name
            .and_then(|name| archive::read_path(Path::new(&config.modpack_root), &name).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        if let Some(source) = data.as_ref().and_then(|d| d.get("pack")) {
            for key in [
                "pack_format",
                "min_format",
                "max_format",
                "supported_formats",
            ] {
                if let Some(value) = source.get(key) {
                    pack.insert(key.to_owned(), value.clone());
                }
            }
        }
        if !pack.get("pack_format").is_some_and(Value::is_u64)
            && !(pack.contains_key("min_format") && pack.contains_key("max_format"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The server datapack format is unknown. Select the Minecraft release instead of reusing a resource pack format.",
            ));
        }
    }
    pack.insert(
        "description".into(),
        json!(format!("moru · {} · server text", config.target_locale)),
    );
    Ok(json!({"pack":pack}).to_string())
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
