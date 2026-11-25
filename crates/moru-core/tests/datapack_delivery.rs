use std::fs;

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

    // The low-level writer still rejects an unfiltered export, before
    // replacing an existing output tree.
    let out = tmp.path().join("out");
    let marker = out.join("resourcepack/keep.txt");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(&marker, b"original").unwrap();
    let cfg = OutputConfig::new(source.to_str().unwrap(), out.to_str().unwrap());
    let existing = [lang, first, second].map(|path| FileOutput {
        source_path: path.into(),
        fresh: [("slot".into(), "translated text".into())]
            .into_iter()
            .collect(),
        ..Default::default()
    });
    let error = output::generate(&cfg, &existing).unwrap_err();
    assert!(error.to_string().contains("different formats"), "{error}");
    assert_eq!(fs::read(marker).unwrap(), b"original");
}
