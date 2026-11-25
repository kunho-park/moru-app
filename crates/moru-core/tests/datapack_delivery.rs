use std::fs;

use moru_core::{
    archive::{NewMember, write_zip},
    output::{self, FileOutput, OutputConfig},
    parsers::Entries,
    scanner::Scanner,
};
use serde_json::Value;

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
