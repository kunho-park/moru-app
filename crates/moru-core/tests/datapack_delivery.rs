use std::{
    fs,
    io::{Read, Write},
};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use moru_core::{
    archive::{NewMember, write_zip},
    output::{self, FileOutput, OutputConfig},
    parsers::Entries,
    scanner::Scanner,
};
use serde_json::{Value, json};

#[test]
fn a_mods_command_stays_in_a_server_pack_with_the_game_data_format() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("pack");
    let out = tmp.path().join("out");
    fs::create_dir_all(source.join("mods")).unwrap();
    let member = "data/forgeworks/function/welcome.mcfunction";
    let command = "execute as @a[tag=visitor] run tellraw @s {\"text\":\"Welcome traveler\",\"clickEvent\":{\"action\":\"run_command\",\"value\":\"/trigger proceed\"}}\n";
    let jar = write_zip(&[
        NewMember {
            name: member,
            data: command.as_bytes(),
            deflate: true,
        },
        NewMember {
            name: "assets/forgeworks/private.txt",
            data: b"not a deliverable",
            deflate: false,
        },
    ])
    .unwrap();
    let jar_path = source.join("mods/forgeworks.jar");
    fs::write(&jar_path, &jar).unwrap();
    let scan = Scanner::new("en_us", "ko_kr", &[]).scan(&source).unwrap();
    let input = format!("mods/forgeworks.jar!/{member}");
    let entries = scan.file(&input).unwrap().entries.as_ref().unwrap();
    let key = entries
        .iter()
        .find_map(|(k, v)| (v == "Welcome traveler").then_some(k))
        .unwrap();
    let changes: Entries = [(key.clone(), "여행자님, 어서 오세요".to_owned())]
        .into_iter()
        .collect();
    let mut cfg = OutputConfig::new(source.to_str().unwrap(), out.to_str().unwrap());
    cfg.minecraft_version = Some("1.21.1".into());
    cfg.pack_format = 34;
    let result = output::generate(
        &cfg,
        &[FileOutput {
            source_path: input.clone(),
            source: entries.clone(),
            full: changes.clone(),
            fresh: changes,
            ..Default::default()
        }],
    )
    .unwrap();
    assert!(result.resourcepack_files.is_empty());
    let id = output::file_id(&cfg, &input, "forgeworks").unwrap();
    let file = out.join(id);
    assert!(file.ends_with(member));
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        command.replace("Welcome traveler", "여행자님, 어서 오세요")
    );
    let overlays = out.join("overrides/moru-world-datapacks");
    let pack = fs::read_dir(&overlays)
        .unwrap()
        .flatten()
        .find(|f| f.file_type().unwrap().is_dir())
        .unwrap()
        .path();
    let meta: Value = serde_json::from_slice(&fs::read(pack.join("pack.mcmeta")).unwrap()).unwrap();
    assert_eq!(meta["pack"]["pack_format"], 48);
    assert!(overlays.join("INSTALL.txt").is_file());
    assert!(!pack.join("assets").exists());
    assert_eq!(fs::read(&jar_path).unwrap(), jar);
}

#[test]
fn unknown_formats_are_local_and_incompatible_formats_have_no_winner() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("pack");
    fs::create_dir_all(source.join("datapacks")).unwrap();
    for (name, format) in [
        ("first.zip", json!({"pack_format": 15})),
        ("second.zip", json!({"pack_format": 26})),
        (
            "malformed.zip",
            json!({"min_format": "bad", "max_format": [88]}),
        ),
    ] {
        let meta = json!({"pack": format}).to_string();
        let zip = write_zip(&[NewMember {
            name: "pack.mcmeta",
            data: meta.as_bytes(),
            deflate: false,
        }])
        .unwrap();
        fs::write(source.join("datapacks").join(name), zip).unwrap();
    }
    let first = "datapacks/first.zip!/data/trail/advancements/first.json";
    let second = "datapacks/second.zip!/data/trail/advancements/second.json";
    let malformed = "datapacks/malformed.zip!/data/trail/advancement/invalid.json";
    let no_version = "mods/trail.jar!/data/trail/advancements/trail.json";
    let lang = "mods/trail.jar!/assets/trail/lang/en_us.json";
    let plan = output::preflight_server_pack(
        &source,
        None,
        [
            (first, true),
            (no_version, true),
            (malformed, true),
            (lang, true),
        ],
    );
    assert_eq!(
        plan.blocked_paths().collect::<Vec<_>>(),
        [no_version, malformed]
    );

    // Both known formats compete for the same overlay metadata. Reversing
    // the origin order must not keep one of them.
    for [a, b] in [[first, second], [second, first]] {
        let paths = [(a, true), (b, true), (lang, true)];
        let plan = output::preflight_server_pack(&source, None, paths);
        assert_eq!(plan.blocked_paths().collect::<Vec<_>>(), [a, b]);
        let explicit = output::preflight_server_pack(&source, Some("1.20.1"), paths);
        assert_eq!(explicit.blocked_paths().count(), 0);
    }

    // An unfiltered export leaves both out and still writes the rest.
    let out = tmp.path().join("out");
    let cfg = OutputConfig::new(source.to_str().unwrap(), out.to_str().unwrap());
    let files = [lang, first, second].map(|path| FileOutput {
        source_path: path.into(),
        fresh: [("slot".into(), "translated text".into())]
            .into_iter()
            .collect(),
        ..Default::default()
    });
    let result = output::generate(&cfg, &files).unwrap();
    let reason = "the source datapacks are for different Minecraft versions";
    assert_eq!(
        result
            .left_out
            .iter()
            .map(|file| (file.source_path.as_str(), file.reason.as_str()))
            .collect::<Vec<_>>(),
        [(first, reason), (second, reason)]
    );
    assert_eq!(result.resourcepack_files.len(), 1);
    // A world datapack without a file in it would only be an empty folder.
    assert!(result.override_files.is_empty() && !out.join("overrides").exists());
}

/// A one-sign structure template, as `StructureTemplate` saves it in 1.20.1.
fn sign_template(line: &str) -> Vec<u8> {
    fn string(text: &str) -> Vec<u8> {
        let mut bytes = u16::try_from(text.len()).unwrap().to_be_bytes().to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes
    }
    fn tag(ty: u8, name: &str, payload: Vec<u8>) -> Vec<u8> {
        [vec![ty], string(name), payload].concat()
    }
    fn list(ty: u8, items: Vec<Vec<u8>>) -> Vec<u8> {
        let len = i32::try_from(items.len()).unwrap().to_be_bytes().to_vec();
        [vec![ty], len, items.concat()].concat()
    }
    let int = |value: i32| value.to_be_bytes().to_vec();
    let message = |text: &str| string(&json!({"text": text}).to_string());
    let empty = || string("\"\"");
    let front = [
        tag(
            9,
            "messages",
            list(8, vec![message(line), empty(), empty(), empty()]),
        ),
        tag(8, "color", string("black")),
        vec![0],
    ]
    .concat();
    let nbt = [
        tag(8, "id", string("minecraft:sign")),
        tag(10, "front_text", front),
        vec![0],
    ]
    .concat();
    let block = [
        tag(3, "state", int(0)),
        tag(9, "pos", list(3, vec![int(0); 3])),
        tag(10, "nbt", nbt),
        vec![0],
    ]
    .concat();
    let palette = [tag(8, "Name", string("minecraft:oak_sign")), vec![0]].concat();
    let root = [
        tag(3, "DataVersion", int(3465)),
        tag(9, "size", list(3, vec![int(1); 3])),
        tag(9, "palette", list(10, vec![palette])),
        tag(9, "blocks", list(10, vec![block])),
        tag(9, "entities", list(0, Vec::new())),
        vec![0],
    ]
    .concat();
    tag(10, "", root)
}

fn gzip(nbt: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(nbt).unwrap();
    encoder.finish().unwrap()
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut nbt = Vec::new();
    GzDecoder::new(bytes).read_to_end(&mut nbt).unwrap();
    nbt
}

#[test]
fn loot_tables_and_structures_reach_the_server_pack_or_their_folder_under_either_directory_name() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("pack");
    let out = tmp.path().join("out");
    fs::create_dir_all(source.join("mods")).unwrap();
    let loot = |name: &str| {
        json!({"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "minecraft:paper",
            "functions": [{"function": "minecraft:set_name", "name": {"text": name}}]}]}]})
        .to_string()
    };
    // The jar uses the directory names from before Java 1.21.
    let dock_loot = "data/harbor/loot_tables/chests/dock.json";
    let crate_drop = "data/harbor/loot_tables/blocks/crate.json";
    let dock_structure = "data/harbor/structures/dock.nbt";
    let drop = r#"{"type":"minecraft:block","pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"harbor:crate"}]}]}"#;
    let (dock_json, dock_nbt) = (loot("Tide Table"), gzip(&sign_template("Mind the gap")));
    let jar = write_zip(&[
        NewMember {
            name: dock_loot,
            data: dock_json.as_bytes(),
            deflate: true,
        },
        NewMember {
            name: crate_drop,
            data: drop.as_bytes(),
            deflate: true,
        },
        NewMember {
            name: dock_structure,
            data: &dock_nbt,
            deflate: false,
        },
    ])
    .unwrap();
    let jar_path = source.join("mods/harbor.jar");
    fs::write(&jar_path, &jar).unwrap();
    // A world datapack folder uses the 1.21 names.
    let folder = source.join("datapacks/harbor/data/harbor");
    fs::create_dir_all(folder.join("loot_table/chests")).unwrap();
    fs::create_dir_all(folder.join("structure")).unwrap();
    fs::write(
        folder.join("loot_table/chests/pier.json"),
        loot("Pier Pass"),
    )
    .unwrap();
    fs::write(
        folder.join("structure/pier.nbt"),
        gzip(&sign_template("Pier 9")),
    )
    .unwrap();

    let scan = Scanner::new("en_us", "ko_kr", &[]).scan(&source).unwrap();
    let in_jar = |member: &str| format!("mods/harbor.jar!/{member}");
    let paths = [
        in_jar(dock_loot),
        in_jar(dock_structure),
        "datapacks/harbor/data/harbor/loot_table/chests/pier.json".to_owned(),
        "datapacks/harbor/data/harbor/structure/pier.nbt".to_owned(),
    ];
    // A block drop without text still owns its ID, but isn't work.
    let drop_path = in_jar(crate_drop);
    assert!(
        scan.file(&drop_path)
            .unwrap()
            .entries
            .as_ref()
            .unwrap()
            .is_empty()
    );
    let mut work: Vec<_> = scan
        .all_translation_pairs()
        .map(|pair| pair.source_path.clone())
        .collect();
    work.sort();
    let mut expected = paths.to_vec();
    expected.sort();
    assert_eq!(work, expected);

    let translations = [
        ("Tide Table", "물때표"),
        ("Mind the gap", "틈을 조심해요"),
        ("Pier Pass", "부두 통행증"),
        ("Pier 9", "9번 부두"),
    ];
    let files: Vec<FileOutput> = paths
        .iter()
        .map(|path| {
            let entries = scan.file(path).unwrap().entries.clone().unwrap();
            assert_eq!(entries.len(), 1, "{path}");
            let full: Entries = entries
                .iter()
                .map(|(key, text)| {
                    let (_, translation) =
                        translations.iter().find(|(from, _)| from == text).unwrap();
                    (key.clone(), (*translation).to_owned())
                })
                .collect();
            FileOutput {
                source_path: path.clone(),
                source: entries,
                full: full.clone(),
                fresh: full,
                ..Default::default()
            }
        })
        .collect();
    let mut cfg = OutputConfig::new(source.to_str().unwrap(), out.to_str().unwrap());
    cfg.minecraft_version = Some("1.20.1".into());
    let result = output::generate(&cfg, &files).unwrap();
    assert!(result.left_out.is_empty(), "{:?}", result.left_out);

    let pack = "overrides/moru-world-datapacks/moru-translation";
    let folder = "overrides/datapacks/harbor/data/harbor";
    let ids: Vec<_> = paths
        .iter()
        .map(|path| output::file_id(&cfg, path, "harbor").unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            format!("{pack}/{dock_loot}"),
            format!("{pack}/{dock_structure}"),
            format!("{folder}/loot_table/chests/pier.json"),
            format!("{folder}/structure/pier.nbt"),
        ]
    );
    let read = |id: &String| fs::read(out.join(id)).unwrap();
    assert_eq!(read(&ids[0]), loot("물때표").into_bytes());
    assert_eq!(gunzip(&read(&ids[1])), sign_template("틈을 조심해요"));
    assert_eq!(read(&ids[2]), loot("부두 통행증").into_bytes());
    assert_eq!(gunzip(&read(&ids[3])), sign_template("9번 부두"));
    assert!(!out.join(pack).join(crate_drop).exists());
    let meta: Value =
        serde_json::from_slice(&fs::read(out.join(pack).join("pack.mcmeta")).unwrap()).unwrap();
    assert_eq!(meta["pack"]["pack_format"], 15);
    assert_eq!(fs::read(&jar_path).unwrap(), jar);
}

#[test]
fn a_shared_id_blocks_only_when_a_copy_has_text_to_deliver() {
    let root = tempfile::tempdir().unwrap();
    let house = "data/minecraft/structures/village/plains/houses/plains_small_house_1.nbt";
    let renamed = "data/minecraft/structure/village/plains/houses/plains_small_house_1.nbt";
    let chest = "data/minecraft/loot_tables/chests/village/village_weaponsmith.json";
    let (a, b) = (
        format!("mods/a.jar!/{house}"),
        format!("mods/b.jar!/{renamed}"),
    );
    let (c, d) = (
        format!("mods/a.jar!/{chest}"),
        format!("mods/b.jar!/{chest}"),
    );
    // Two village mods replace the same building, one adds a sign; both
    // replace a chest's loot without text.
    let plan = output::preflight_server_pack(
        root.path(),
        Some("1.20.1"),
        [
            (a.as_str(), false),
            (b.as_str(), true),
            (c.as_str(), false),
            (d.as_str(), false),
        ],
    );
    assert_eq!(
        plan.blocked_paths().collect::<Vec<_>>(),
        [a.as_str(), b.as_str()]
    );
}
