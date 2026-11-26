//! The CurseForge project and file a launcher recorded for each mod jar:
//! the CurseForge app's `minecraftinstance.json` and the `.index` TOML files
//! Prism Launcher (packwiz) keeps beside the mods. A launcher's word comes
//! before a fingerprint lookup; neither is ever written.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use serde_json::Value;

/// The CurseForge app rewrites this file with every addon's full file
/// record; large packs reach a few megabytes.
const INSTANCE_LIMIT: u64 = 64 * 1024 * 1024;
const INDEX_LIMIT: u64 = 1024 * 1024;
const GAME_DIRS: [&str; 2] = [".minecraft", "minecraft"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherSource {
    /// The CurseForge app's instance file.
    Instance,
    /// A Prism Launcher / packwiz `.index` entry.
    Prism,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LauncherIdentity {
    pub project_id: u32,
    pub file_id: u32,
    pub source: LauncherSource,
}

/// A regular file's bytes, or nothing: a link, a folder or an oversized
/// file says nothing about the pack.
fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).ok()?);
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

/// A positive id that fits the site's 32-bit columns; JSON `true`, text and
/// fractions are not ids.
fn positive_id(value: Option<&Value>) -> Option<u32> {
    value?
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .filter(|&id| id > 0 && i32::try_from(id).is_ok())
}

/// Unmodified installed addons by lowercased file name. An addon the person
/// changed after installing is no longer the file its id names.
fn curseforge_instance(folder: &Path) -> HashMap<String, (u32, u32)> {
    let mut found = HashMap::new();
    let Some(bytes) = read_bounded(&folder.join("minecraftinstance.json"), INSTANCE_LIMIT) else {
        return found;
    };
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(bytes) else {
        return found;
    };
    let Some(Value::Array(addons)) = payload.get("installedAddons") else {
        return found;
    };
    for addon in addons {
        let Value::Object(addon) = addon else {
            continue;
        };
        if addon.get("isModified") == Some(&Value::Bool(true)) {
            continue;
        }
        let Some(Value::Object(installed)) = addon.get("installedFile") else {
            continue;
        };
        // The addon's own id wins even when it is unusable, as the app wrote it.
        let project = match addon.get("addonID") {
            Some(value) => positive_id(Some(value)),
            None => positive_id(installed.get("projectId")),
        };
        let file = positive_id(installed.get("id"));
        let name = [
            addon.get("fileNameOnDisk"),
            installed.get("fileNameOnDisk"),
            installed.get("fileName"),
        ]
        .into_iter()
        .flatten()
        .find(|value| truthy(value));
        if let (Some(project), Some(file), Some(Value::String(name))) = (project, file, name) {
            found.insert(name.to_lowercase(), (project, file));
        }
    }
    found
}

/// What JavaScript-minded launchers treat as present.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Prism Launcher's packwiz metadata for the jars in `mods`.
fn prism_index(mods: &Path) -> HashMap<String, (u32, u32)> {
    let mut found = HashMap::new();
    let Ok(entries) = fs::read_dir(mods.join(".index")) else {
        return found;
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".pw.toml"))
        })
        .collect();
    paths.sort();
    for path in paths {
        let Some(bytes) = read_bounded(&path, INDEX_LIMIT) else {
            continue;
        };
        let Ok(payload) = crate::text::decode(&bytes).parse::<toml::Table>() else {
            continue;
        };
        let Some(toml::Value::String(name)) = payload.get("filename") else {
            continue;
        };
        let Some(toml::Value::Table(curseforge)) = payload
            .get("update")
            .and_then(|update| update.as_table())
            .and_then(|update| update.get("curseforge"))
        else {
            continue;
        };
        let id = |key| match curseforge.get(key) {
            Some(toml::Value::Integer(id)) => u32::try_from(*id)
                .ok()
                .filter(|&id| id > 0 && i32::try_from(id).is_ok()),
            _ => None,
        };
        if let (Some(project), Some(file)) = (id("project-id"), id("file-id")) {
            found.insert(name.to_lowercase(), (project, file));
        }
    }
    found
}

/// Launcher records for the jars in the pack at `root`, by lowercased jar
/// file name. The folders are the pack folder and its game subfolders; a
/// game folder's instance folder around it also holds the CurseForge file.
/// Jars without a record are absent.
pub fn launcher_identities(root: &Path) -> HashMap<String, LauncherIdentity> {
    let roots: Vec<_> = std::iter::once(root.to_owned())
        .chain(GAME_DIRS.iter().map(|dir| root.join(dir)))
        .collect();
    let in_game_dir = root
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| GAME_DIRS.contains(&name));
    let mut instance = HashMap::new();
    for folder in root
        .parent()
        .filter(|_| in_game_dir)
        .into_iter()
        .chain(roots.iter().map(|path| path.as_path()))
    {
        instance.extend(curseforge_instance(folder));
    }
    let mut found = HashMap::new();
    for folder in &roots {
        let mods = folder.join("mods");
        let Ok(entries) = fs::read_dir(&mods) else {
            continue;
        };
        let prism = prism_index(&mods);
        let mut jars: Vec<_> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.ends_with(".jar"))
            .collect();
        jars.sort();
        for jar in jars {
            let key = jar.to_lowercase();
            let identity = match (instance.get(&key), prism.get(&key)) {
                (Some(&(project_id, file_id)), _) => LauncherIdentity {
                    project_id,
                    file_id,
                    source: LauncherSource::Instance,
                },
                (None, Some(&(project_id, file_id))) => LauncherIdentity {
                    project_id,
                    file_id,
                    source: LauncherSource::Prism,
                },
                (None, None) => {
                    found.remove(&key);
                    continue;
                }
            };
            found.insert(key, identity);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Prism-style instance whose game folder also carries a CurseForge
    /// instance file one level up, as the v1 fixtures did.
    fn instance(root: &Path) -> std::path::PathBuf {
        let game = root.join(".minecraft");
        let index = game.join("mods").join(".index");
        fs::create_dir_all(&index).unwrap();
        for name in ["instance.jar", "prism.jar", "modified.jar", "unknown.jar"] {
            fs::write(game.join("mods").join(name), name).unwrap();
        }
        fs::write(
            root.join("minecraftinstance.json"),
            serde_json::json!({"installedAddons": [
                {"addonID": 1, "fileNameOnDisk": "INSTANCE.jar", "installedFile": {"id": 11}},
                {"addonID": 3, "isModified": true, "installedFile": {"id": 33, "fileName": "modified.jar"}},
                {"addonID": true, "installedFile": {"id": 22, "fileName": "unknown.jar"}},
            ]})
            .to_string(),
        )
        .unwrap();
        fs::write(
            index.join("instance.pw.toml"),
            "filename = \"instance.jar\"\n[update.curseforge]\nproject-id = 9\nfile-id = 99\n",
        )
        .unwrap();
        fs::write(
            index.join("prism.pw.toml"),
            "filename = \"prism.jar\"\n[update.curseforge]\nproject-id = 2\nfile-id = 22\n",
        )
        .unwrap();
        fs::write(
            index.join("broken.pw.toml"),
            "filename = \"broken.jar\"\n[update",
        )
        .unwrap();
        game
    }

    #[test]
    fn launchers_name_unmodified_files_and_the_instance_file_wins() {
        let dir = tempfile::tempdir().unwrap();
        let game = instance(dir.path());
        assert_eq!(
            curseforge_instance(dir.path()),
            HashMap::from([("instance.jar".to_owned(), (1, 11))])
        );
        let found = launcher_identities(&game);
        assert_eq!(found.len(), 2);
        assert_eq!(
            found["instance.jar"],
            LauncherIdentity {
                project_id: 1,
                file_id: 11,
                source: LauncherSource::Instance
            }
        );
        assert_eq!(
            found["prism.jar"],
            LauncherIdentity {
                project_id: 2,
                file_id: 22,
                source: LauncherSource::Prism
            }
        );
        // The modified addon and the boolean id are left to a fingerprint.
        assert!(!found.contains_key("modified.jar") && !found.contains_key("unknown.jar"));
        // The same instance read from the outer folder sees its game folder.
        assert_eq!(launcher_identities(dir.path()).len(), 2);
    }

    #[test]
    fn unreadable_metadata_names_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("a.jar"), b"a").unwrap();
        fs::write(dir.path().join("minecraftinstance.json"), b"{not json").unwrap();
        assert!(launcher_identities(dir.path()).is_empty());
        fs::write(
            dir.path().join("minecraftinstance.json"),
            br#"{"installedAddons": [{"addonID": 5, "installedFile": {"id": 0, "fileName": "a.jar"}},
                {"addonID": 6, "installedFile": {"id": 7.5, "fileName": "a.jar"}},
                {"installedFile": {"projectId": 8, "id": 80, "fileNameOnDisk": "", "fileName": "a.jar"}}]}"#,
        )
        .unwrap();
        // Zero and fractional file ids are not ids; an empty on-disk name
        // falls through to the file name.
        assert_eq!(
            launcher_identities(dir.path())["a.jar"],
            LauncherIdentity {
                project_id: 8,
                file_id: 80,
                source: LauncherSource::Instance
            }
        );
    }
}
