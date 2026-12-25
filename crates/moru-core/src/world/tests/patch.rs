//! A translation that goes to others without the map.

use std::sync::Arc;

use super::*;
use crate::world::MapInfo;
use crate::world::patch::{Patch, apply, apply_zip, fingerprint, fingerprint_zip};

const PAIR: (&str, &str) = ("en_us", "ko_kr");

fn info(path: &Path) -> MapInfo {
    scan(path).map.unwrap()
}

/// A patch as it comes back from a file, and the copy its files give.
fn shared_as(world: &World, translation: impl Fn(&str, &str) -> Option<String>) -> (Patch, Copied) {
    let found = scan(&world.root);
    let info = found.map.as_ref().unwrap();
    let files = outputs(&found, translation);
    let patch = Patch::new(
        &info.name,
        info.release.as_deref(),
        &info.fingerprint,
        PAIR,
        Some("codex/gpt-5"),
        &files,
    )
    .unwrap();
    let read = Patch::read(&patch.write().unwrap()).unwrap();
    assert_eq!(read, patch);
    let copy = translate(
        &world.root,
        &files,
        &[],
        &world.out.join("direct"),
        PAIR.0,
        PAIR.1,
        &|_| (),
    )
    .unwrap();
    (read, copy)
}

#[test]
fn a_patch_makes_the_copy_the_translation_made() {
    for world in [castle(), vault(), scores::board()] {
        let before = files_below(&world.root);
        let rows = rows(&scan(&world.root));
        // One row without a translation, and one that reads the same.
        let kept = |text: &str| matches!(text, "Reds" | "Agree");
        let (patch, direct) = shared_as(&world, |_, text| {
            (text != "Leave" && text != "Chest").then(|| match kept(text) {
                true => text.to_owned(),
                false => loud(text),
            })
        });
        assert_eq!(patch.model.as_deref(), Some("openai/gpt-5"));
        assert_eq!((patch.source.as_str(), patch.target.as_str()), PAIR);

        let applied = apply(&world.root, &patch, &world.out.join("applied")).unwrap();
        assert!(applied.same);
        assert_eq!(
            (applied.written, applied.unmatched),
            (patch.translated(), 0)
        );
        let missing = rows
            .iter()
            .filter(|(_, text)| matches!(text.as_str(), "Leave" | "Chest"));
        assert_eq!(applied.missing, missing.count());
        assert_eq!(applied.copied.translated, direct.translated);
        assert_eq!(applied.copied.refused, direct.refused);
        assert!(files_below(&applied.copied.path) == files_below(&direct.path));
        assert!(files_below(&world.root) == before);

        // It has no text of the map in it, nor names made of them.
        let json = String::from_utf8(gunzipped(&patch.write().unwrap())).unwrap();
        for (_, text) in &rows {
            // A single word may be what the map calls a file of its own.
            for line in text.lines().filter(|line| line.contains(' ')) {
                assert!(!json.contains(line), "{line}");
            }
        }
        for slug in ["golden_key", "old_diary", "vault_key", "field_notes"] {
            assert!(!json.contains(slug), "{slug}");
        }
    }
}

fn gunzipped(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(bytes), &mut out).unwrap();
    out
}

#[test]
fn a_patch_is_applied_to_a_zip_in_memory_as_on_the_disk() {
    let world = castle();
    let (patch, _) = shared_as(&world, |_, text| Some(loud(text)));
    let zip = shared(&world, "Old Castle/", "map.zip");
    let bytes: Arc<[u8]> = std::fs::read(&zip).unwrap().into();
    let on_disk = apply(&zip, &patch, &world.out.join("copy.zip")).unwrap();
    let (in_memory, applied) = apply_zip(bytes.clone(), &patch, "copy").unwrap();
    assert!(std::fs::read(&on_disk.copied.path).unwrap() == in_memory);
    assert_eq!(
        (applied.unmatched, applied.missing, applied.copied.changed),
        (0, 0, on_disk.copied.changed)
    );
    assert_eq!(fingerprint_zip(bytes).unwrap(), patch.fingerprint);
    assert_eq!(fingerprint(&zip).unwrap(), patch.fingerprint);
}

#[test]
fn another_version_gets_what_it_still_says() {
    let old = small(
        3465,
        "1.20.1",
        &[
            sign(["Welcome", "", "", ""]),
            r#"{id:"minecraft:command_block",x:2,y:1,z:1,Command:"say The gate is open"}"#.into(),
            r#"{id:"minecraft:command_block",x:3,y:1,z:1,Command:"say Mind the gap"}"#.into(),
            r#"{id:"minecraft:command_block",x:4,y:1,z:1,Command:"say Gone soon"}"#.into(),
        ]
        .join(","),
        "",
    );
    let (patch, _) = shared_as(&old, |_, text| Some(loud(text)));
    // One moved, one changed, one gone, one is new and one said twice.
    let new = small(
        3465,
        "1.20.1",
        &[
            sign(["Welcome", "", "", ""]),
            r#"{id:"minecraft:command_block",x:9,y:9,z:9,Command:"say The gate is open"}"#.into(),
            r#"{id:"minecraft:command_block",x:3,y:1,z:1,Command:"say Mind the wide gap"}"#.into(),
            r#"{id:"minecraft:command_block",x:5,y:1,z:1,Command:"say Brand new words"}"#.into(),
        ]
        .join(","),
        "tellraw @a \"Welcome\"",
    );
    assert_ne!(info(&new.root).fingerprint, patch.fingerprint);
    let applied = apply(&new.root, &patch, &new.out.join("copy")).unwrap();
    let mut said = texts(&applied.copied.path);
    said.sort_unstable();
    assert_eq!(
        said,
        [
            "Brand new words",
            "Mind the wide gap",
            "THE GATE IS OPEN",
            "WELCOME",
            // A sign's words say nothing about a message's.
            "Welcome",
        ]
    );
    assert!(!applied.same);
    assert_eq!((applied.written, applied.unmatched), (2, 2));
    assert_eq!(applied.missing, 3);

    // A map that says nothing of it is another map.
    let other = small(3465, "1.20.1", &sign(["Elsewhere", "", "", ""]), "");
    let error = apply(&other.root, &patch, &other.out.join("copy")).unwrap_err();
    assert!(error.starts_with("patch-mismatch:"), "{error}");
    assert_eq!(std::fs::read_dir(&other.out).unwrap().count(), 0);
}

#[test]
fn a_patch_from_another_reader_goes_by_its_words() {
    let world = castle();
    let (patch, direct) = shared_as(&world, |_, text| Some(loud(text)));
    let json: serde_json::Value =
        serde_json::from_slice(&gunzipped(&patch.write().unwrap())).unwrap();
    // It called every place something else.
    let other = |reader: Option<u32>| {
        let mut json = json.clone();
        for (index, row) in json["rows"].as_array_mut().unwrap().iter_mut().enumerate() {
            row["key"] = format!("place{index}").into();
        }
        match reader {
            Some(reader) => json["reader"] = reader.into(),
            None => drop(json.as_object_mut().unwrap().remove("reader")),
        }
        Patch::read(&sample::gzip(json.to_string().as_bytes())).unwrap()
    };
    for (name, reader) in [("older", None), ("newer", Some(99))] {
        let mut patch = other(reader);
        patch.fingerprint = format!("1-{:032}", 0);
        let applied = apply(&world.root, &patch, &world.out.join(name)).unwrap();
        assert_eq!((applied.unmatched, applied.missing), (0, 0), "{name}");
        assert!(applied.same, "nothing tells it from the map it was made of");
        assert!(files_below(&applied.copied.path) == files_below(&direct.path));
    }
    // To this one, a row whose place isn't there has none.
    let own = other(json["reader"].as_u64().map(|own| own as u32));
    let error = apply(&world.root, &own, &world.out.join("own")).unwrap_err();
    assert!(error.starts_with("patch-mismatch:"), "{error}");

    // Words with two translations have none for a place nobody knows.
    let mut json = json.clone();
    json["reader"] = 99.into();
    let rows = json["rows"].as_array_mut().unwrap();
    let mut twice = rows[0].clone();
    rows[0]["key"] = "somewhere".into();
    twice["key"] = "elsewhere".into();
    twice["text"] = "Something else".into();
    rows.push(twice);
    let patch = Patch::read(&sample::gzip(json.to_string().as_bytes())).unwrap();
    let applied = apply(&world.root, &patch, &world.out.join("twice")).unwrap();
    assert_eq!((applied.unmatched, applied.missing), (2, 1));
}

/// Patches go by the keys of rows, so whoever changes what a map's rows are
/// has to raise the number of its reader, and then write the digest here.
#[test]
fn other_rows_are_another_readers() {
    let worlds = [castle(), vault(), scores::board()];
    let rows = worlds.iter().flat_map(|world| rows(&scan(&world.root)));
    let rows: Vec<String> = rows.map(|(row, text)| format!("{row}={text}")).collect();
    let world = small(3465, "1.20.1", "", "say Hello");
    let (patch, _) = shared_as(&world, |_, text| Some(loud(text)));
    let json: serde_json::Value =
        serde_json::from_slice(&gunzipped(&patch.write().unwrap())).unwrap();
    let digest = crate::world::patch::digest(&rows.join("\n"));
    assert_eq!(
        (json["reader"].as_u64(), digest.as_str()),
        (Some(1), "c79425c254ebfc05")
    );
}

#[test]
fn a_fingerprint_stays_while_someone_plays_and_changes_with_the_map() {
    let world = castle();
    let before = info(&world.root).fingerprint;
    assert!(
        before.len() == 34 && before.starts_with("1-"),
        "what moru.gg takes: {before}"
    );
    // Played: another day, another place, things found, given and dropped.
    world.data(
        "level.dat",
        r#"{Data:{version:19133,DataVersion:3465,Version:{Id:3465,Name:"1.20.1"},LevelName:"My castle",
            Time:987654L,DayTime:1234L,SpawnX:9,Player:{Pos:[9.5d,70.0d,-3.5d],Inventory:[
              {Slot:3b,id:"minecraft:paper",Count:1b,tag:{display:{Name:'{"text":"My own note"}'}}}]}}}"#,
    );
    world.data(
        "playerdata/a.dat",
        r#"{DataVersion:3465,Pos:[1.0d,2.0d,3.0d]}"#,
    );
    world.region(
        ENTITIES,
        &[(
            1,
            2,
            r#"{DataVersion:3465,Position:[I;1,0],Entities:[{id:"minecraft:item",Pos:[17.0d,64.0d,2.0d],
                Item:{id:"minecraft:paper",Count:1b,tag:{display:{Name:'{"text":"Dropped"}'}}}}]}"#,
        )],
    );
    world.data(
        "data/scoreboard.dat",
        r#"{DataVersion:3465,data:{Objectives:[{Name:"gold",CriteriaName:"dummy",DisplayName:'{"text":"Gold: 5"}'}],Teams:[],PlayerScores:[]}}"#,
    );
    assert_eq!(info(&world.root).fingerprint, before);

    // Another version of the map: a line of a function, a sign, a command.
    let changed = |path: &str, contents: &[u8]| {
        let own = world.read(path);
        world.file(path, contents);
        let after = info(&world.root).fingerprint;
        assert_ne!(after, before, "{path}");
        world.file(path, own);
        assert_eq!(info(&world.root).fingerprint, before);
    };
    let intro = "datapacks/quest/data/quest/functions/intro.mcfunction";
    changed(intro, INTRO.replace("are open", "are shut").as_bytes());
    let terrain = |blocks: &str| {
        let chunk = format!("{{DataVersion:3465,block_entities:[{blocks}]}}");
        sample::anvil(&[(0, 2, sample::nbt(&chunk))])
    };
    changed(TERRAIN, &terrain(&sign(["Welcome back", "", "", ""])));
    // Line ends say nothing.
    world.file(intro, INTRO.replace('\n', "\r\n"));
    assert_eq!(info(&world.root).fingerprint, before);

    // A map that is all in chests is known by them; one without a word isn't.
    let chest = |name: &str| {
        format!(
            r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{{Slot:0b,id:"minecraft:paper",Count:1b,tag:{{display:{{Name:'{{"text":"{name}"}}'}}}}}}]}}"#
        )
    };
    let of = |blocks: &str| info(&small(3465, "1.20.1", blocks, "").root).fingerprint;
    // The empty function `small` writes is one of the map's all the same.
    let world = small(3465, "1.20.1", &chest("Pass"), "");
    std::fs::remove_dir_all(world.root.join("datapacks")).unwrap();
    let known = info(&world.root).fingerprint;
    assert_eq!(known.len(), 34);
    assert_ne!(known, of(&chest("Pass")));
    world.region(TERRAIN, &[(0, 2, "{DataVersion:3465,block_entities:[]}")]);
    assert_eq!(info(&world.root).fingerprint, "");
}

#[test]
fn a_file_that_is_no_patch_is_refused() {
    let world = castle();
    let (patch, _) = shared_as(&world, |_, text| Some(loud(text)));
    let json: serde_json::Value =
        serde_json::from_slice(&gunzipped(&patch.write().unwrap())).unwrap();
    let refused = |bytes: &[u8]| {
        let error = Patch::read(bytes).unwrap_err();
        error.split(':').next().unwrap().to_owned()
    };
    let with = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut json = json.clone();
        change(&mut json);
        sample::gzip(json.to_string().as_bytes())
    };
    assert!(Patch::read(&with(&|_| {})).is_ok());
    // What a later moru adds is no harm.
    assert!(Patch::read(&with(&|json| json["note"] = "hi".into())).is_ok());

    let whole = with(&|_| {});
    for damaged in [&b"PK\x03\x04"[..], b"", &whole[..whole.len() / 2]] {
        assert_eq!(refused(damaged), "patch-invalid");
    }
    assert_eq!(refused(&sample::gzip(b"[]")), "patch-invalid");
    assert_eq!(
        refused(&with(&|json| json["version"] = 2.into())),
        "patch-newer"
    );
    assert_eq!(refused(&vec![0; 5 * 1024 * 1024 + 1]), "patch-large");
    assert_eq!(refused(&sample::gzip(&vec![b' '; 65 << 20])), "patch-large");
    let long = "가".repeat(30_000);
    let wrong: [(&str, serde_json::Value); 9] = [
        ("file", "../../options.txt".into()),
        ("file", "config/quests.json".into()),
        ("file", "/etc/x.zip!/assets/a/lang/en_us.json".into()),
        ("key", "".into()),
        ("key", "a\u{0}b".into()),
        ("digest", "0123456789ABCDEF".into()),
        ("digest", "12".into()),
        ("text", "bell\u{7}".into()),
        ("text", long.into()),
    ];
    for (field, value) in wrong {
        let bytes = with(&|json| json["rows"][0][field] = value.clone());
        assert_eq!(refused(&bytes), "patch-invalid", "{field} {value:.40}");
    }
    for (field, value) in [
        ("format", "moru-pack-patch"),
        ("map", " "),
        ("fingerprint", "short"),
        ("source", "../en"),
        ("target", "en_us"),
    ] {
        let bytes = with(&|json| json[field] = value.into());
        assert_eq!(refused(&bytes), "patch-invalid", "{field}");
    }

    // Nothing translated is nothing to share.
    let found = scan(&world.root);
    let files = outputs(&found, |_, text| Some(text.to_owned()));
    let nothing = Patch::new("Castle", None, &patch.fingerprint, PAIR, None, &files);
    assert!(nothing.unwrap_err().starts_with("patch-empty:"));
}
