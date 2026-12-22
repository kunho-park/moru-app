//! A map through the app: chosen, checked, translated by an ordinary job and
//! saved as a copy, with nothing of it applied or published anywhere.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use url::Url;

use super::privacy_tests::{listener, serve};
use super::*;
use crate::{Environment, Shell, ToolPickKind};

/// A `level.dat` that says 1.20.1 and nothing else.
const LEVEL: &[u8] = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\xe3\x62\x60\xe0\x62\x60\x71\x49\
    \x2c\x49\x64\x66\xe0\x06\x51\x61\xa9\x45\xc5\x99\xf9\x79\x0c\x0c\xbc\x9d\
    \xcc\x0c\xec\x65\x30\x9e\xd7\x5e\x2e\x06\x76\xa8\x1c\x07\x03\x8b\x5f\x62\
    \x6e\x2a\x03\x9b\xa1\x9e\x91\x81\x9e\x21\x03\x03\x03\x00\x2e\xd9\x74\x85\
    \x46\x00\x00\x00";
const INTRO: &str = "\
# plays once
execute as @a run tellraw @s {\"text\":\"Open the map\"}
title @a title {\"text\":\"Trail Compass\"}
";

struct MapShell {
    map: PathBuf,
    exports: PathBuf,
    opened: Mutex<Vec<PathBuf>>,
}

impl Shell for MapShell {
    fn pick_folder(&self, purpose: FolderPurpose) -> Result<Option<PathBuf>, String> {
        Ok(Some(match purpose {
            FolderPurpose::Map(_) | FolderPurpose::Modpack => self.map.clone(),
            FolderPurpose::MapCopy(_) => self.exports.clone(),
            _ => panic!("no other folder is asked for"),
        }))
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(Some(self.map.join("datapacks/readme.zip")))
    }

    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        panic!("a local model that publishes nothing asks nothing")
    }

    fn open_browser(&self, _: &Url) -> Result<(), String> {
        unreachable!()
    }

    fn open_directory(&self, path: &Path) -> Result<(), String> {
        lock(&self.opened).push(path.to_owned());
        Ok(())
    }
}

fn reply(_: &str, body: &[u8]) -> String {
    let request: Value = serde_json::from_slice(body).unwrap();
    let user = request["messages"][1]["content"].as_str().unwrap();
    let content = if user.contains("[[ ## candidates ## ]]") {
        json!({"term_rules": []})
    } else if user.contains("[[ ## questions ## ]]") {
        json!({"answers": {}})
    } else {
        let entries = user.split_once("[[ ## entries ## ]]\n").unwrap().1;
        let entries: BTreeMap<String, String> =
            serde_json::from_str(entries.lines().next().unwrap()).unwrap();
        let translations: BTreeMap<String, &str> = entries
            .into_iter()
            .map(|(key, text)| {
                let translation = match text.as_str() {
                    "Open the map" => "지도 열기",
                    "Trail Compass" => "탐험 나침반",
                    other => panic!("{other} is no text of the map"),
                };
                (key, translation)
            })
            .collect();
        json!({"translations": translations})
    };
    format!(
        "{}\n",
        json!({"model": "fixture", "message": {"role": "assistant", "content": content.to_string()}, "done": true, "done_reason": "stop"})
    )
}

#[tokio::test]
async fn a_map_is_translated_like_a_pack_and_saved_as_a_copy() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let map = root.join("Old Castle");
    let function = "datapacks/story/data/story/functions/intro.mcfunction";
    fs::create_dir_all(map.join(function).parent().unwrap()).unwrap();
    fs::write(map.join("level.dat"), LEVEL).unwrap();
    fs::write(map.join(function), INTRO).unwrap();
    fs::write(map.join("datapacks/readme.zip"), "no zip at all").unwrap();
    let exports = root.join("data/exports");
    fs::create_dir_all(&exports).unwrap();
    let shell = Arc::new(MapShell {
        map: map.clone(),
        exports: exports.clone(),
        opened: Mutex::default(),
    });
    let (model, model_origin) = listener().await;
    let (web, web_origin) = listener().await;
    let wb = Workbench::new(
        root.join("data"),
        Environment::Portable {
            fixture: map.clone(),
            model_origin: Some(model_origin),
            web_origin: Some(web_origin),
        },
        shell.clone(),
    )
    .unwrap();
    let calls = Mutex::new(Vec::new());
    let web = serve(web, "403 Forbidden", "application/json", |first, _| {
        lock(&calls).push(first.to_owned());
        "{}".into()
    });
    let scenario = async {
        let refused = wb.choose_map(true).await.unwrap_err();
        assert!(refused.starts_with("world-invalid:"), "{refused}");
        assert!(wb.selected_instance().await.unwrap().is_none());
        assert_eq!(wb.choose_map(false).await.unwrap(), Some(path_text(&map)));
        let chosen = wb.selected_instance().await.unwrap().unwrap();
        assert!(chosen.map);
        assert_eq!(chosen.name.as_deref(), Some("Old Castle"));
        assert_eq!(chosen.minecraft_version.as_deref(), Some("1.20.1"));

        let scan = wb
            .scan_selected("en_us".into(), "ko_kr".into())
            .await
            .unwrap();
        assert_eq!((scan.entries, scan.pending), (2, 2));
        assert_eq!(scan.map.unwrap().sources["functions"], 2);
        wb.save_settings(Settings {
            translate_model: "ollama/fixture".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
        // The setting to upload is on, and still a map stays here.
        let done = wb
            .start_job("en_us".into(), "ko_kr".into(), true, None, |_| {})
            .await
            .unwrap();
        assert_eq!(done.job.state, JobState::Completed);
        assert!(done.job.is_map && !done.job.auto_publish);
        assert_eq!(done.stats.translated_entries, 2);
        assert!(done.export.is_none() && done.export_error.is_none());
        assert!(done.publication.is_none() && done.publication_error.is_none());
        let id = done.job.id;

        let translated = INTRO
            .replace("Open the map", "지도 열기")
            .replace("Trail Compass", "탐험 나침반");
        for (zip, name) in [
            (false, "Old Castle 한글패치"),
            (true, "Old Castle 한글패치.zip"),
            (false, "Old Castle 한글패치 (2)"),
        ] {
            let copy = wb.export_map(id.clone(), zip).await.unwrap().unwrap();
            let copy = json!(copy);
            assert_eq!(copy["path"], path_text(&exports.join(name)));
            assert_eq!(copy["translated"], 2);
            assert_eq!(
                (&copy["left"], &copy["open_error"]),
                (&json!([]), &Value::Null)
            );
            let folder = if zip {
                exports.clone()
            } else {
                exports.join(name)
            };
            assert_eq!(lock(&shell.opened).pop(), Some(folder));
            if !zip {
                assert_eq!(
                    fs::read_to_string(exports.join(name).join(function)).unwrap(),
                    translated
                );
            }
        }
        wb.open_export_folder(id.clone()).await.unwrap();
        assert_eq!(
            lock(&shell.opened).pop(),
            Some(exports.join("Old Castle 한글패치 (2)"))
        );
        assert_eq!(fs::read_to_string(map.join(function)).unwrap(), INTRO);

        let error = wb.publish_job(id.clone()).await.err().unwrap();
        assert!(error.contains("not of maps"), "{error}");
        let state = json!(wb.apply_state(id.clone()).await.unwrap());
        assert_eq!(state["blocked"], "map");
        assert!(wb.apply_to_instance(id.clone(), true, false).await.is_err());
        // Reading moru.gg's public terms names the languages and nothing else.
        assert_eq!(
            *lock(&calls),
            ["GET /api/glossary/manifest?lang=ko_kr&source=en_us HTTP/1.1"]
        );
    };
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", reply) => unreachable!(),
        () = web => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(60), scenario) => result.unwrap(),
    }
}
