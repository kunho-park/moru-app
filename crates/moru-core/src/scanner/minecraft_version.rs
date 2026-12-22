//! The game release a launcher installed, not the modpack's own version.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Metadata {
    game_version: Option<String>,
    base_mod_loader: BaseLoader,
    manifest_type: String,
    minecraft: Game,
    dependencies: Dependencies,
    components: Vec<Component>,
}

#[derive(Default, Deserialize)]
struct BaseLoader {
    #[serde(rename = "minecraftVersion")]
    minecraft_version: Option<String>,
}

#[derive(Default, Deserialize)]
struct Game {
    version: Option<String>,
}

#[derive(Default, Deserialize)]
struct Dependencies {
    minecraft: Option<String>,
}

#[derive(Deserialize)]
struct Component {
    uid: String,
    version: Option<String>,
}

pub fn detect(root: &Path) -> Option<String> {
    if let Some(version) = crate::world::release(root) {
        return Some(version);
    }
    let dot = root.join(".minecraft");
    let game = root.join("minecraft");
    let parent = matches!(root.file_name()?.to_str(), Some("minecraft" | ".minecraft"))
        .then(|| root.parent())
        .flatten();
    for name in [
        "minecraftinstance.json",
        "manifest.json",
        "modrinth.index.json",
        "mmc-pack.json",
    ] {
        for dir in [
            Some(root),
            Some(dot.as_path()),
            Some(game.as_path()),
            parent,
        ]
        .into_iter()
        .flatten()
        {
            let allowed = if Some(dir) == parent { dir } else { root };
            let Ok(file) =
                crate::archive::confined_path(allowed, &dir.join(name)).and_then(File::open)
            else {
                continue;
            };
            let Ok(meta) =
                serde_json::from_reader::<_, Metadata>(BufReader::new(file.take(16 * 1024 * 1024)))
            else {
                continue;
            };
            let version = match name {
                "minecraftinstance.json" => {
                    meta.game_version.or(meta.base_mod_loader.minecraft_version)
                }
                "manifest.json" if meta.manifest_type == "minecraftModpack" => {
                    meta.minecraft.version
                }
                "modrinth.index.json" => meta.dependencies.minecraft,
                "mmc-pack.json" => meta
                    .components
                    .into_iter()
                    .find(|c| c.uid == "net.minecraft")
                    .and_then(|c| c.version),
                _ => None,
            };
            if let Some(version) = version.filter(|v| !v.trim().is_empty()) {
                return Some(version);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn nested_launcher_game_version_wins_over_pack_and_loader_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join(".minecraft");
        fs::create_dir(&game).unwrap();
        fs::write(tmp.path().join("mmc-pack.json"), r#"{"components":[{"uid":"net.fabricmc.fabric-loader","version":"0.16"},{"uid":"net.minecraft","version":"1.20.1"}]}"#).unwrap();
        assert_eq!(detect(&game).as_deref(), Some("1.20.1"));
        fs::write(
            game.join("modrinth.index.json"),
            r#"{"versionId":"2.0","dependencies":{"minecraft":"1.21.1"}}"#,
        )
        .unwrap();
        assert_eq!(detect(tmp.path()).as_deref(), Some("1.21.1"));
        fs::write(game.join("manifest.json"), r#"{"version":"3.0","manifestType":"minecraftModpack","minecraft":{"version":"1.21.5"}}"#).unwrap();
        fs::write(tmp.path().join("minecraftinstance.json"), "incomplete").unwrap();
        assert_eq!(detect(&game).as_deref(), Some("1.21.5"));
        fs::write(
            tmp.path().join("minecraftinstance.json"),
            r#"{"baseModLoader":{"minecraftVersion":"1.19.2"}}"#,
        )
        .unwrap();
        assert_eq!(detect(&game).as_deref(), Some("1.19.2"));
    }
}
