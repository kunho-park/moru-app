//! Shapes from FTBTeam/FTB-Quests: 1.12/85b7652 QuestFile.writeDataFull,
//! 1.20.1/a74ee04 BaseQuestFile, and 1.21.1/c4e3bac TranslationTable.
//! The split 1.21.1 case follows ATM-10/52b04ee; all prose here is original.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use moru_core::scanner::Scanner;
use serde_json::Value;

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn fixture(root: &Path, release: &str, source: &str, target: &str) -> PathBuf {
    let pack = root.join("pack");
    write(
        &pack.join("manifest.json"),
        format!(r#"{{"manifestType":"minecraftModpack","minecraft":{{"version":"{release}"}}}}"#),
    );
    let model = root.join("model.json");
    write(&model, br#"{"then":"echo"}"#);
    let out = root.join("output");
    let response = Command::new(env!("CARGO_BIN_EXE_moru"))
        .arg("translate")
        .arg(&pack)
        .args([
            "--source",
            source,
            "--target",
            target,
            "--model",
            "fixture/test",
            "--mock",
        ])
        .arg(model)
        .arg("--out")
        .arg(&out)
        .arg("--data-dir")
        .arg(root.join("data"))
        .arg("--offline")
        .output()
        .unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    let result: Value = serde_json::from_slice(&response.stdout).unwrap();
    assert_eq!(result["state"], "completed");
    assert_eq!(result["stats"]["failed_entries"], 0);
    assert_eq!(result["unsupported_files"], serde_json::json!([]));
    out.join("overrides")
}
fn verify_row(out: &Path, src: &str, tgt: &str, path: &str, key: &str, value: &str) {
    let scanned = Scanner::new(src, tgt, &[]).scan(out).unwrap();
    let row = scanned.file(path).unwrap();
    assert_eq!(
        row.entries.as_ref().unwrap().get(key).map(String::as_str),
        Some(value),
        "{path}: {key}"
    );
}

#[test]
fn legacy_hex_files_and_named_object_text_keep_their_different_destinations() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("pack");
    let quest = "config/ftbquests/expert/chapters/00000abc/00f1abcd.snbt";
    let original = "{title:\"Copper desk\",description:\"Workbench\",text:[\"Place %s here\",\"{moru.quest.note}\"],x:2.5d,tasks:[{uid:\"08ac0def\",type:\"checkmark\"}]}";
    write(&data.join(quest), original);
    let old = "config/ftbquests/expert/chapters/00000abc/00f1abcd.nbt";
    // Same legacy object id, older raw NBT still present. SNBT wins without deleting either source.
    write(&data.join(old), b"\x0a\0\0\x08\0\x05title\0\x05Older\0");
    let external = "config/ftbquests/expert/text/en_us/00f1abcd.txt";
    write(
        &data.join(external),
        b"[title]\r\nCopper table\r\n[text]\r\nOpen the menu\r\n[machine]\r\ninternal=1\r\n",
    );
    write(
        &data.join("config/ftbquests/expert/text/en_us/readme.txt"),
        b"[title]\nNot a quest object",
    );
    let out = fixture(tmp.path(), "1.12.2", "en_us", "tok");
    assert_eq!(fs::read_to_string(data.join(quest)).unwrap(), original);
    assert!(data.join(old).is_file());
    assert!(!out.join(old).exists());
    let contents = fs::read_to_string(out.join(quest)).unwrap();
    assert!(
        contents.contains("x:2.5d")
            && contents.contains("uid:\"08ac0def\"")
            && contents.contains("\"{moru.quest.note}\"")
    );
    verify_row(&out, "tok", "fr_fr", quest, "description", "tok: Workbench");
    verify_row(&out, "tok", "fr_fr", quest, "text[0]", "tok: Place %s here");
    let localized = "config/ftbquests/expert/text/tok/00f1abcd.txt";
    assert!(
        fs::read_to_string(out.join(localized))
            .unwrap()
            .ends_with("[machine]\r\ninternal=1\r\n")
    );
    verify_row(
        &out,
        "tok",
        "fr_fr",
        localized,
        "title",
        "tok: Copper table",
    );
    assert!(!out.join(external).exists());
    assert!(
        !out.join("config/ftbquests/expert/text/tok/readme.txt")
            .exists()
    );
}

#[test]
fn named_chapter_preserves_gameplay_and_routes_braced_keys_to_minecraft_lang() {
    let tmp = tempfile::tempdir().unwrap();
    let pack = tmp.path().join("pack");
    let quest = "config/ftbquests/quests/chapters/workbench.snbt";
    write(&pack.join(quest),br#"{
 filename: "workbench"
 id: "1000000000000001"
 order_index: 2
 quests: [{id:"1000000000000002", subtitle:"Check the bench", description:["{moru.quest.note}"], tasks:[{id:"1000000000000003",type:"checkmark"}]}]
 images:[{image:"moru:bench",hover:["Click here"],click:"https://example.invalid/bench"}]
}"#);
    write(
        &pack.join("kubejs/assets/moru/lang/en_us.json"),
        br#"{"moru.quest.note":"Find the hammer"}"#,
    );
    let out = fixture(tmp.path(), "1.20.1", "en_us", "bar");
    let contents = fs::read_to_string(out.join(quest)).unwrap();
    assert!(
        contents.contains("\"{moru.quest.note}\"")
            && contents.contains("id:\"1000000000000003\"")
            && contents.contains("click:\"https://example.invalid/bench\"")
    );
    verify_row(
        &out,
        "bar",
        "en_us",
        quest,
        "quests[0].subtitle",
        "bar: Check the bench",
    );
    verify_row(
        &out,
        "bar",
        "en_us",
        quest,
        "images[0].hover[0]",
        "bar: Click here",
    );
    verify_row(
        &out,
        "bar",
        "en_us",
        "kubejs/assets/moru/lang/bar.json",
        "moru.quest.note",
        "bar: Find the hammer",
    );
}

#[test]
fn locale_tables_keep_ids_scalar_vs_list_and_existing_target_translations() {
    for (src, dest) in [
        ("lang/en_us.snbt", "lang/bar.snbt"),
        (
            "lang/en_us/chapters/bench.snbt",
            "lang/bar/chapters/bench.snbt",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = "config/ftbquests/quests";
        let defined = "{id:\"0C93D7A607AB8B83\",quests:[{id:\"0000000000000001\",x:4.0d,tasks:[{type:\"checkmark\",id:\"0000000000000002\"}]}]}";
        let chapter = tmp
            .path()
            .join("pack")
            .join(root)
            .join("chapters/bench.snbt");
        write(&chapter, defined);
        let source = format!("{root}/{src}");
        let target = format!("{root}/{dest}");
        let original = "{\nquest.0000000000000001.title: \"Workbench\"\nquest.0000000000000001.quest_desc: [\"Press %s\",\"\"]\n}\n";
        write(&tmp.path().join("pack").join(&source), original);
        write(
            &tmp.path().join("pack").join(&target),
            br#"{quest.0000000000000001.title:"Werkbank"}"#,
        );
        let out = fixture(tmp.path(), "1.21.1", "en_us", "bar");
        assert_eq!(fs::read_to_string(chapter).unwrap(), defined);
        assert_eq!(
            fs::read_to_string(tmp.path().join("pack").join(&source)).unwrap(),
            original
        );
        assert!(!out.join(&source).exists());
        assert!(!out.join(root).join("chapters/bench.snbt").exists());
        verify_row(
            &out,
            "bar",
            "en_us",
            &target,
            "quest.0000000000000001.title",
            "Werkbank",
        );
        verify_row(
            &out,
            "bar",
            "en_us",
            &target,
            "quest.0000000000000001.quest_desc[0]",
            "bar: Press %s",
        );
    }
}
