//! What launcher files say about a pack: its name, version, Minecraft version
//! and loader, read in the order v1 used for thousands of uploads. The
//! launcher list, the start prompt and publication all read packs here.

use std::path::{Path, PathBuf};

use moru_core::scanner::minecraft_version::read_launcher_file;
use serde::Deserialize;
use serde_json::Value;

use super::{NAME_UNITS, bounded, label, open_file};

/// Where Prism Launcher and MultiMC keep the game inside an instance folder.
pub(crate) const GAME_DIRS: [&str; 2] = [".minecraft", "minecraft"];
const CURSEFORGE_INSTANCE: &str = "minecraftinstance.json";
const CURSEFORGE_MANIFEST: &str = "manifest.json";
const MODRINTH_INDEX: &str = "modrinth.index.json";
const PRISM_CONFIG: &str = "instance.cfg";
const PRISM_COMPONENTS: &str = "mmc-pack.json";
/// Every file the reader may open, in each of [`folders`].
pub(super) const FILES: [&str; 5] = [
    CURSEFORGE_INSTANCE,
    CURSEFORGE_MANIFEST,
    MODRINTH_INDEX,
    PRISM_CONFIG,
    PRISM_COMPONENTS,
];
pub(super) const FOLDERS: usize = 4;
const SUMMARY_UNITS: usize = 500;
/// Folders a vanilla game folder sits in: they say nothing about a pack, and
/// the home folder names its owner.
const OS_DIRS: [&str; 6] = [
    "Roaming",
    "AppData",
    "Local",
    "Application Support",
    ".local",
    "share",
];

#[derive(Debug, Default)]
pub(crate) struct PackIdentity {
    /// What its launcher or its own files call it.
    pub(crate) name: Option<String>,
    /// What its folder is called. It may say who uses this computer, so it
    /// stays here.
    pub(crate) folder: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) minecraft_version: Option<String>,
    /// As the launcher writes it: `neoforge-21.1.172`, `Forge 47.2.0`.
    pub(crate) loader: Option<String>,
    pub(crate) curseforge_id: Option<u32>,
    pub(crate) curseforge_file_id: Option<u32>,
    /// What it is about, in its author's words.
    pub(crate) summary: Option<String>,
}

impl PackIdentity {
    /// What the pack goes by on this computer.
    pub(crate) fn called(&self) -> Option<&str> {
        self.name.as_deref().or(self.folder.as_deref())
    }
}

/// The folders launchers keep these files in, seen from a pack folder: the
/// folder, its game subfolders and the instance folder around it. `home` is
/// asked only when the pack folder is a game folder.
pub(super) fn folders(
    root: &Path,
    home: impl FnOnce() -> Option<PathBuf>,
) -> [Option<PathBuf>; FOLDERS] {
    [
        Some(root.to_owned()),
        Some(root.join(GAME_DIRS[0])),
        Some(root.join(GAME_DIRS[1])),
        instance_folder(root, home).map(Path::to_owned),
    ]
}

/// The home folder, as canonical as the pack folders compared with it.
pub(super) fn home() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    Some(home.canonicalize().unwrap_or(home))
}

/// What launcher files say about the pack in `root`.
pub(crate) fn pack_identity(root: &Path) -> PackIdentity {
    read(root, home)
}

/// The first source found wins: a CurseForge app instance, a CurseForge
/// export, a Modrinth index, then a Prism or MultiMC instance. A game folder
/// goes by its instance folder; a vanilla one has no name at all.
fn read(root: &Path, home: impl FnOnce() -> Option<PathBuf>) -> PackIdentity {
    let [own, dot, plain, parent] = folders(root, home);
    let inside = [own.as_deref(), dot.as_deref(), plain.as_deref()];
    let around = [
        own.as_deref(),
        dot.as_deref(),
        plain.as_deref(),
        parent.as_deref(),
    ];
    let first = |folders: &[Option<&Path>], source: fn(&Path) -> Option<PackIdentity>| {
        folders.iter().flatten().find_map(|folder| source(folder))
    };
    let mut pack = first(&around, curseforge_instance)
        .or_else(|| first(&around, curseforge_manifest))
        .or_else(|| first(&inside, modrinth_index))
        .or_else(|| first(&[own.as_deref(), parent.as_deref()], prism_instance))
        .unwrap_or_default();
    let named = if is_game_dir(root) {
        parent.as_deref()
    } else {
        Some(root)
    };
    pack.folder = named.and_then(|named| label(named.file_name()?.to_str()?, NAME_UNITS));
    pack
}

/// The launcher instance folder a game folder sits in; none when it sits in
/// the home folder or an OS data folder, as a vanilla install does.
fn instance_folder(root: &Path, home: impl FnOnce() -> Option<PathBuf>) -> Option<&Path> {
    let parent = root.parent().filter(|_| is_game_dir(root))?;
    let name = parent.file_name()?;
    if OS_DIRS.iter().any(|dir| name.eq_ignore_ascii_case(dir)) {
        return None;
    }
    (home().as_deref() != Some(parent)).then_some(parent)
}

fn is_game_dir(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| GAME_DIRS.iter().any(|dir| name == *dir))
}

// Only the fields read below: installedAddons and files lists are skipped unread.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Facts {
    name: Value,
    summary: Value,
    version: Value,
    version_id: Value,
    manifest_type: Value,
    game_version: Value,
    base_mod_loader: Value,
    installed_modpack: Value,
    manifest: Value,
    minecraft: Value,
    dependencies: Value,
    components: Value,
    #[serde(rename = "projectID", alias = "projectId")]
    project_id: Value,
    #[serde(rename = "fileID", alias = "fileId")]
    file_id: Value,
}

fn facts(path: &Path) -> Option<Facts> {
    read_launcher_file(open_file(path).ok()?)
}

/// A CurseForge app instance: the version comes from the installed file,
/// which carries the pack name before it.
fn curseforge_instance(folder: &Path) -> Option<PackIdentity> {
    let facts = facts(&folder.join(CURSEFORGE_INSTANCE))?;
    let modpack = &facts.installed_modpack;
    let file = &modpack["installedFile"];
    let on_disk = file["fileNameOnDisk"].as_str().map(|name| {
        Path::new(name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(name)
    });
    Some(PackIdentity {
        name: text(&facts.name),
        version: version(file["displayName"].as_str())
            .or_else(|| version(on_disk))
            .or_else(|| version(facts.manifest["version"].as_str()))
            .or_else(|| version(modpack["version"].as_str())),
        minecraft_version: text(&facts.game_version)
            .or_else(|| text(&facts.base_mod_loader["minecraftVersion"])),
        loader: text(&facts.base_mod_loader["name"]),
        curseforge_id: id(&modpack["addonID"])
            .or_else(|| id(&file["projectId"]))
            .or_else(|| id(&facts.project_id)),
        curseforge_file_id: id(&file["id"]).or_else(|| id(&facts.file_id)),
        ..PackIdentity::default()
    })
}

/// A CurseForge export; other tools' `manifest.json` files are not packs.
fn curseforge_manifest(folder: &Path) -> Option<PackIdentity> {
    let facts = facts(&folder.join(CURSEFORGE_MANIFEST))
        .filter(|facts| facts.manifest_type == "minecraftModpack")?;
    let loaders = facts.minecraft["modLoaders"].as_array();
    let loader = loaders.and_then(|loaders| {
        loaders
            .iter()
            .find(|loader| loader["primary"] == true)
            .or_else(|| loaders.first())
    });
    Some(PackIdentity {
        name: text(&facts.name),
        version: version(facts.version.as_str()),
        minecraft_version: text(&facts.minecraft["version"]),
        loader: loader.and_then(|loader| text(&loader["id"])),
        curseforge_id: id(&facts.project_id),
        curseforge_file_id: id(&facts.file_id),
        ..PackIdentity::default()
    })
}

fn modrinth_index(folder: &Path) -> Option<PackIdentity> {
    let facts = facts(&folder.join(MODRINTH_INDEX))?;
    let dependencies = &facts.dependencies;
    let loader = [
        ("forge", "Forge"),
        ("neoforge", "NeoForge"),
        ("fabric-loader", "Fabric"),
        ("quilt-loader", "Quilt"),
    ]
    .into_iter()
    .find_map(|(key, name)| {
        let version = dependencies.get(key)?;
        Some(text(version).map_or_else(|| name.to_owned(), |version| format!("{name} {version}")))
    });
    Some(PackIdentity {
        name: text(&facts.name),
        version: version(facts.version_id.as_str()),
        minecraft_version: text(&dependencies["minecraft"]),
        loader,
        summary: facts
            .summary
            .as_str()
            .and_then(|text| label(text, SUMMARY_UNITS)),
        ..PackIdentity::default()
    })
}

/// A Prism or MultiMC instance: `instance.cfg` names it, a pack installed
/// from CurseForge or Modrinth also records its version, and `mmc-pack.json`
/// beside it lists the game and the loader.
fn prism_instance(folder: &Path) -> Option<PackIdentity> {
    let bytes = bounded(&folder.join(PRISM_CONFIG), 64 * 1024).ok()?;
    let config = std::str::from_utf8(&bytes).ok()?;
    // Key=value lines; newer Prism adds a `[General]` header.
    let values: Vec<(&str, &str)> = config
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with(['[', '#', ';']) {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            Some((key.trim(), value.trim()))
        })
        .collect();
    if values.is_empty() {
        return None;
    }
    let value = |key: &str| {
        values
            .iter()
            .rev()
            .find_map(|&(name, value)| (name == key).then_some(value))
            .unwrap_or_default()
    };
    let mut pack = PackIdentity {
        name: label(value("name"), NAME_UNITS),
        ..PackIdentity::default()
    };
    if value("ManagedPack").eq_ignore_ascii_case("true") {
        let source = value("ManagedPackType");
        let flame = source.eq_ignore_ascii_case("flame");
        if flame || source.eq_ignore_ascii_case("modrinth") {
            pack.version = version(Some(value("ManagedPackVersionName")));
        }
        if flame {
            pack.curseforge_id = positive(value("ManagedPackID"));
            pack.curseforge_file_id = positive(value("ManagedPackVersionID"));
        }
    }
    let components = facts(&folder.join(PRISM_COMPONENTS)).map(|facts| facts.components);
    for component in components.iter().filter_map(Value::as_array).flatten() {
        let version = text(&component["version"]);
        let loader = match component["uid"].as_str() {
            Some("net.minecraft") => {
                pack.minecraft_version = version;
                continue;
            }
            Some("net.minecraftforge") => "Forge",
            Some("net.neoforged") => "NeoForge",
            Some("net.fabricmc.fabric-loader") => "Fabric",
            Some("org.quiltmc.quilt-loader") => "Quilt",
            _ => continue,
        };
        pack.loader = Some(version.map_or_else(
            || loader.to_owned(),
            |version| format!("{loader} {version}"),
        ));
    }
    Some(pack)
}

fn text(value: &Value) -> Option<String> {
    value.as_str().and_then(|text| label(text, NAME_UNITS))
}

/// A version as people read it beside the pack's name: without an archive
/// suffix, without the pack name before the first token that starts with a
/// digit ("FTB Evolution-1.11.0" → "1.11.0") and without a lone `v`.
pub(crate) fn version(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    let lower = text.to_ascii_lowercase();
    let text = [".zip", ".mrpack"]
        .into_iter()
        .find(|suffix| lower.ends_with(suffix))
        .map_or(text, |suffix| &text[..text.len() - suffix.len()])
        .trim();
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let start = (0..bytes.len()).find_map(|at| {
        if at > 0 && !matches!(bytes[at - 1], b'-' | b'_' | b' ') {
            None
        } else if digit(at) {
            Some(at)
        } else if matches!(bytes[at], b'v' | b'V') && digit(at + 1) {
            Some(at + 1)
        } else {
            None
        }
    });
    label(start.map_or(text, |at| &text[at..]), NAME_UNITS)
}

/// A positive id, written as a number or, as Prism does, as text.
fn id(value: &Value) -> Option<u32> {
    match value {
        Value::Number(number) => number.as_u64().and_then(|id| u32::try_from(id).ok()),
        Value::String(text) => positive(text),
        _ => None,
    }
    .filter(|&id| id > 0)
}

fn positive(text: &str) -> Option<u32> {
    text.trim().parse().ok().filter(|&id| id > 0)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;

    fn pack(root: &Path) -> PackIdentity {
        pack_identity(&root.canonicalize().unwrap())
    }

    fn write(path: &Path, value: impl ToString) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }

    fn shown(pack: &PackIdentity) -> [Option<&str>; 4] {
        [
            pack.name.as_deref(),
            pack.version.as_deref(),
            pack.minecraft_version.as_deref(),
            pack.loader.as_deref(),
        ]
    }

    #[test]
    fn versions_drop_the_pack_name_the_archive_suffix_and_a_lone_v() {
        for (raw, cleaned) in [
            ("FTB Evolution-1.11.0", "1.11.0"),
            ("Boosted FPS Fabric-26.2-1.7.4", "26.2-1.7.4"),
            ("ATM10-2.32", "2.32"),
            ("ATM9-0.3.2.zip", "0.3.2"),
            ("Fabulously Optimized 6.4.0.MRPACK", "6.4.0"),
            ("v4.2", "4.2"),
            ("Pack V2", "2"),
            ("1.20.1-3.2b", "1.20.1-3.2b"),
            ("vanilla", "vanilla"),
            ("  ", ""),
        ] {
            assert_eq!(version(Some(raw)).unwrap_or_default(), cleaned, "{raw}");
        }
    }

    #[test]
    fn a_curseforge_instance_names_the_installed_file_version() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("FTB Evolution");
        write(
            &root.join(CURSEFORGE_INSTANCE),
            json!({
                "baseModLoader": {"name": "neoforge-21.1.172", "minecraftVersion": "1.21.1",
                    "forgeVersion": "21.1.172", "type": 6},
                "name": "FTB Evolution",
                "gameVersion": "1.21.1",
                "installedModpack": {"addonID": 1107203, "name": "FTB Evolution",
                    "installedFile": {"id": 6372421, "displayName": "FTB Evolution-1.11.0",
                        "fileName": "FTBEvolution-1.11.0.zip",
                        "fileNameOnDisk": "FTBEvolution-1.11.0.zip"}},
                "manifest": {"minecraft": {"version": "1.21.1",
                        "modLoaders": [{"id": "neoforge-21.1.172", "primary": true}]},
                    "manifestType": "minecraftModpack", "name": "FTB Evolution",
                    "version": "1.11.0", "files": [{"projectID": 238222, "fileID": 5846880}]},
                "installedAddons": [{"addonID": 238222, "installedFile": {"id": 5846880}}],
            }),
        );
        let identity = pack(&root);
        assert_eq!(
            shown(&identity),
            [
                Some("FTB Evolution"),
                Some("1.11.0"),
                Some("1.21.1"),
                Some("neoforge-21.1.172")
            ]
        );
        assert_eq!(
            (identity.curseforge_id, identity.curseforge_file_id),
            (Some(1107203), Some(6372421))
        );

        // Without a display name the file on disk says it.
        write(
            &root.join(CURSEFORGE_INSTANCE),
            json!({"name": "FTB Evolution", "installedModpack": {"installedFile":
                {"fileNameOnDisk": "FTB Evolution-1.10.2.zip"}}}),
        );
        assert_eq!(pack(&root).version.as_deref(), Some("1.10.2"));
    }

    #[test]
    fn exports_and_modrinth_indexes_name_their_own_version_game_and_loader() {
        let temp = tempfile::tempdir().unwrap();
        let export = temp.path().join("export");
        write(
            &export.join(CURSEFORGE_MANIFEST),
            json!({"minecraft": {"version": "1.20.1", "modLoaders": [
                    {"id": "forge-46.0.0", "primary": false}, {"id": "forge-47.2.0", "primary": true}]},
                "manifestType": "minecraftModpack", "manifestVersion": 1,
                "name": "All the Mods 9", "version": "0.3.2", "author": "ATMTeam",
                "files": [], "overrides": "overrides"}),
        );
        assert_eq!(
            shown(&pack(&export)),
            [
                Some("All the Mods 9"),
                Some("0.3.2"),
                Some("1.20.1"),
                Some("forge-47.2.0")
            ]
        );
        // Another tool's manifest, or one with an empty name, names nothing.
        for manifest in [
            json!({"name": "Not a pack"}),
            json!({"manifestType": "minecraftModpack", "name": " \u{200f}\n"}),
        ] {
            write(&export.join(CURSEFORGE_MANIFEST), manifest);
            let pack = pack(&export);
            assert_eq!(
                (pack.name.as_deref(), pack.called()),
                (None, Some("export"))
            );
        }

        let modrinth = temp.path().join("modrinth");
        write(
            &modrinth.join(MODRINTH_INDEX),
            json!({"formatVersion": 1, "game": "minecraft", "versionId": "v6.4.0",
                "name": "Fabulously Optimized", "files": [],
                "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.5"}}),
        );
        assert_eq!(
            shown(&pack(&modrinth)),
            [
                Some("Fabulously Optimized"),
                Some("6.4.0"),
                Some("1.21.1"),
                Some("Fabric 0.16.5")
            ]
        );
    }

    /// A name is cleaned up and, past what moru.gg keeps, cut; never refused.
    #[test]
    fn any_name_an_author_typed_names_the_pack() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("The Last War  (Survival) 'Remain'");
        let war = "The Last War - TaCZ Guns And Adventure (Survival Horror Zombie Apocalypse Modpack) [1.20.1]";
        for (typed, name) in [
            (war.to_owned(), war.to_owned()),
            ("L".repeat(81), "L".repeat(81)),
            ("L".repeat(200), "L".repeat(200)),
            ("L".repeat(201), "L".repeat(200)),
            // The limit counts UTF-16 units and never halves a character.
            ("👩\u{200d}🚀".repeat(41), "👩\u{200d}🚀".repeat(40)),
            (
                " \"Remain\"  [Zombie + SCP]\t'v2'\u{202e}\r\n".to_owned(),
                "\"Remain\" [Zombie + SCP] 'v2'".to_owned(),
            ),
        ] {
            write(&root.join(CURSEFORGE_INSTANCE), json!({"name": typed}));
            assert_eq!(pack(&root).name.as_deref(), Some(name.as_str()));
        }
        // The folder's own name, with its brackets, quotes and double space.
        fs::remove_file(root.join(CURSEFORGE_INSTANCE)).unwrap();
        assert_eq!(
            pack(&root).called(),
            Some("The Last War (Survival) 'Remain'")
        );
    }

    /// Several hundred mods make the CurseForge app's file this large, and it
    /// can hold the name after the add-ons.
    #[test]
    fn a_large_instance_file_is_read_without_its_add_ons() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("pack");
        let addon = json!({"addonID": 1, "installedFile": {"changelog": "x".repeat(32 * 1024)}});
        let file = format!(
            "\u{feff}{{\"installedAddons\":[{}{addon}],\"name\":\"The Last War\",\"gameVersion\":\"1.20.1\"}}",
            format!("{addon},").repeat(384)
        );
        assert!(file.len() > 12 * 1024 * 1024);
        write(&root.join(CURSEFORGE_INSTANCE), file);
        let identity = pack(&root);
        assert_eq!(identity.name.as_deref(), Some("The Last War"));
        assert_eq!(identity.minecraft_version.as_deref(), Some("1.20.1"));
    }

    #[test]
    fn a_prism_game_folder_takes_its_instance_and_never_the_name_minecraft() {
        let temp = tempfile::tempdir().unwrap();
        let instance = temp.path().join("Prism Folder");
        let game = instance.join(".minecraft");
        fs::create_dir_all(game.join("mods")).unwrap();
        // Without launcher files the pack goes by its instance folder.
        assert_eq!(pack(&game).called(), Some("Prism Folder"));
        assert_eq!(
            read(&instance.join("minecraft"), || None).called(),
            Some("Prism Folder")
        );
        assert_eq!(read(Path::new("/.minecraft"), || None).called(), None);

        write(
            &instance.join(PRISM_CONFIG),
            "[General]\nInstanceType=OneSix\nManagedPack=true\nManagedPackID=1107203\n\
             ManagedPackType=flame\nManagedPackVersionID=6372421\n\
             ManagedPackVersionName=FTB Evolution-1.11.0\nname=FTB Evolution\n",
        );
        write(
            &instance.join(PRISM_COMPONENTS),
            json!({"components": [{"uid": "org.lwjgl3", "version": "3.3.3"},
                {"uid": "net.minecraft", "version": "1.21.1"},
                {"uid": "net.neoforged", "version": "21.1.172"}], "formatVersion": 1}),
        );
        let expected = [
            Some("FTB Evolution"),
            Some("1.11.0"),
            Some("1.21.1"),
            Some("NeoForge 21.1.172"),
        ];
        let picked = pack(&game);
        assert_eq!(shown(&picked), expected);
        assert_eq!(
            (picked.curseforge_id, picked.curseforge_file_id),
            (Some(1107203), Some(6372421))
        );
        // The launcher list reads the instance folder itself.
        assert_eq!(shown(&pack(&instance)), expected);
    }

    #[test]
    fn a_vanilla_game_folder_has_no_name_and_its_parent_is_never_read() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("alice");
        // Where the vanilla launcher keeps the game on Windows, macOS and Linux.
        for game in [
            root.join("AppData/Roaming/.minecraft"),
            root.join("Library/Application Support/minecraft"),
            root.join("Library/APPLICATION SUPPORT/minecraft"),
            home.join(".minecraft"),
        ] {
            fs::create_dir_all(game.join("mods")).unwrap();
            write(&game.parent().unwrap().join(PRISM_CONFIG), "name=alice\n");
            let identity = read(&game, || Some(home.clone()));
            assert_eq!(identity.called(), None, "{}", game.display());
        }
        // Anywhere but the home folder the same layout is a launcher instance.
        assert_eq!(
            read(&home.join(".minecraft"), || None).name.as_deref(),
            Some("alice")
        );
    }
}
