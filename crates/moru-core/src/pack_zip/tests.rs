use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::archive::{NewMember, write_zip};
use crate::scanner::scan_modpack;

type Files = Vec<(String, Vec<u8>)>;

fn text(path: &str, body: impl ToString) -> (String, Vec<u8>) {
    (path.to_owned(), body.to_string().into_bytes())
}

fn zipped(files: &Files) -> Vec<u8> {
    let member = |(name, data): &'static (String, Vec<u8>)| NewMember {
        name,
        data,
        deflate: true,
    };
    // Lives as long as the test.
    let files: &'static Files = Box::leak(Box::new(files.clone()));
    write_zip(&files.iter().map(member).collect::<Vec<_>>()).unwrap()
}

/// Something for every place a scan looks, and what it never reads.
fn pack() -> Files {
    let lang = json!({"item.blades.ember": "Ember Blade"});
    let jar = zipped(&vec![
        text("fabric.mod.json", json!({"id": "blades", "name": "Blades"})),
        text("assets/blades/lang/en_us.json", &lang),
    ]);
    let resources = zipped(&vec![
        text(
            "pack.mcmeta",
            json!({"pack": {"pack_format": 15, "description": ""}}),
        ),
        text("assets/more/lang/en_us.json", &lang),
    ]);
    vec![
        ("mods/blades.jar".into(), jar),
        ("resourcepacks/more.zip".into(), resources),
        text("options.txt", "resourcePacks:[\"file/more.zip\"]"),
        text(
            "config/ftbquests/quests/chapters/one.snbt",
            "{ title: \"The First Night\" }",
        ),
        text("kubejs/assets/kubejs/lang/en_us.json", &lang),
        text("datapacks/story/data/story/lang/en_us.json", &lang),
        text("saves/My World/level.dat", "a world"),
        text("logs/latest.log", "a log"),
        text("mods/off/later.jar", "not read"),
    ]
}

fn below(folder: &str, files: Files) -> Files {
    let moved = files.into_iter();
    moved
        .map(|(name, data)| (format!("{folder}{name}"), data))
        .collect()
}

fn lay_out(root: &Path, files: &Files) {
    for (name, data) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
}

fn names(root: &Path) -> Vec<String> {
    fn walk(root: &Path, at: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => walk(root, &path, found),
                false => found.push(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .replace('\\', "/"),
                ),
            }
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found.sort();
    found
}

/// Every line a scan finds, by file and key.
fn lines(root: &Path) -> BTreeMap<(String, String), String> {
    let scan = scan_modpack(root, "en_us", "ko_kr", &[]).unwrap();
    let rows = scan.translation_files.into_iter().flat_map(|file| {
        let path = file.input_path;
        let entries = file.entries.into_iter().flatten();
        entries.map(move |(key, line)| ((path.clone(), key.to_string()), format!("{line:?}")))
    });
    rows.collect()
}

fn unpacked(files: &Files) -> (tempfile::TempDir, usize) {
    let temp = tempfile::tempdir().unwrap();
    let zip = temp.path().join("pack.zip");
    fs::write(&zip, zipped(files)).unwrap();
    let mut pack = PackZip::open(&zip).unwrap().expect("a modpack");
    let folder = temp.path().join("out");
    fs::create_dir(&folder).unwrap();
    pack.unpack(&folder).unwrap();
    (temp, pack.missing_mods)
}

#[test]
fn a_zipped_pack_reads_like_the_folder_it_was_made_of() {
    let folder = tempfile::tempdir().unwrap();
    lay_out(folder.path(), &pack());
    let expected = lines(folder.path());
    assert_eq!(expected.len(), 5, "{expected:?}");
    for around in ["", "Pack 1.2/", "Pack/.minecraft/", "minecraft/"] {
        let (temp, missing) = unpacked(&below(around, pack()));
        let out = temp.path().join("out");
        assert_eq!((lines(&out), missing), (expected.clone(), 0), "{around:?}");
        assert!(!out.join("saves").exists() && !out.join("logs").exists());
    }
}

#[test]
fn an_export_says_what_it_leaves_to_the_launcher() {
    let manifest = json!({
        "manifestType": "minecraftModpack", "name": "Blades", "version": "1.2", "overrides": "overrides",
        "files": [{"projectID": 1, "fileID": 2}, {"projectID": 3, "fileID": 4}],
    });
    let mut files = below("overrides/", pack());
    files.push(text("manifest.json", &manifest));
    let (temp, missing) = unpacked(&files);
    let out = temp.path().join("out");
    assert_eq!((lines(&out).len(), missing), (5, 2));
    assert!(out.join("manifest.json").is_file());

    // The same file from the client's own folder wins.
    let quests = "config/ftbquests/quests/chapters/one.snbt";
    let files = vec![
        text(
            "modrinth.index.json",
            json!({"files": [{"path": "mods/a.jar"}, {"path": "resourcepacks/b.zip"}]}),
        ),
        text(
            &format!("client-overrides/{quests}"),
            "{ title: \"Client\" }",
        ),
        text(&format!("overrides/{quests}"), "{ title: \"Both\" }"),
    ];
    let (temp, missing) = unpacked(&files);
    let out = temp.path().join("out");
    assert_eq!(missing, 1);
    assert_eq!(names(&out), [quests, "modrinth.index.json"]);
    assert!(
        fs::read_to_string(out.join(quests))
            .unwrap()
            .contains("Client")
    );

    // An instance folder keeps the manifest beside the mods themselves.
    let mut files = pack();
    files.push(text("manifest.json", manifest));
    assert_eq!(unpacked(&files).1, 0);
}

#[test]
fn nothing_gets_out_of_the_folder_and_other_zips_are_no_pack() {
    let mut files = pack();
    files.push(text("../../outside/mods/evil.jar", "x"));
    files.push(text("config/../../evil.json", "{}"));
    files.push(text("config/aux.json", "{}"));
    let (temp, _) = unpacked(&files);
    assert_eq!(
        names(temp.path())
            .iter()
            .filter(|name| name.contains("evil") || name.contains("aux"))
            .count(),
        0
    );

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.zip");
    for other in [
        vec![
            text("assets/a/lang/en_us.json", "{}"),
            text("pack.mcmeta", "{}"),
        ],
        vec![
            text("World/level.dat", "x"),
            text("World/datapacks/a/data/b.json", "{}"),
        ],
        vec![text("manifest.json", json!({"manifestType": "something"}))],
    ] {
        fs::write(&path, zipped(&other)).unwrap();
        assert!(PackZip::open(&path).unwrap().is_none(), "{other:?}");
    }
    fs::write(&path, "no zip").unwrap();
    assert!(PackZip::open(&path).unwrap().is_none());
}
