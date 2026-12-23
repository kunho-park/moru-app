//! A map through the app: chosen, checked, translated by an ordinary job and
//! saved as a copy, with nothing of it applied or published anywhere.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use url::Url;

use super::fixtures::{Answer, ModelServer, Refusal, open};
use super::privacy_tests::{listener, serve};
use super::*;
use crate::{Environment, Shell, ToolPickKind};

/// A `level.dat` that says 1.20.1 and nothing else.
const LEVEL: &[u8] = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\xe3\x62\x60\xe0\x62\x60\x71\x49\
    \x2c\x49\x64\x66\xe0\x06\x51\x61\xa9\x45\xc5\x99\xf9\x79\x0c\x0c\xbc\x9d\
    \xcc\x0c\xec\x65\x30\x9e\xd7\x5e\x2e\x06\x76\xa8\x1c\x07\x03\x8b\x5f\x62\
    \x6e\x2a\x03\x9b\xa1\x9e\x91\x81\x9e\x21\x03\x03\x03\x00\x2e\xd9\x74\x85\
    \x46\x00\x00\x00";
const FUNCTION: &str = "datapacks/story/data/story/functions/intro.mcfunction";
const INTRO: &str = "\
# plays once
execute as @a run tellraw @s {\"text\":\"Open the map\"}
title @a title {\"text\":\"Trail Compass\"}
";

/// A world whose one function says `text`.
fn write_map(map: &Path, text: &str) {
    fs::create_dir_all(map.join(FUNCTION).parent().unwrap()).unwrap();
    fs::write(map.join("level.dat"), LEVEL).unwrap();
    fs::write(map.join(FUNCTION), text).unwrap();
}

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
    write_map(&map, INTRO);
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
            .start_job("en_us".into(), "ko_kr".into(), true, None, None, |_| {})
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
            assert_eq!(copy["withheld"], json!({"rows": [], "files": []}));
            let folder = if zip {
                exports.clone()
            } else {
                exports.join(name)
            };
            assert_eq!(lock(&shell.opened).pop(), Some(folder));
            if !zip {
                assert_eq!(
                    fs::read_to_string(exports.join(name).join(FUNCTION)).unwrap(),
                    translated
                );
            }
        }
        wb.open_export_folder(id.clone()).await.unwrap();
        assert_eq!(
            lock(&shell.opened).pop(),
            Some(exports.join("Old Castle 한글패치 (2)"))
        );
        assert_eq!(fs::read_to_string(map.join(FUNCTION)).unwrap(), INTRO);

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

#[tokio::test(flavor = "multi_thread")]
async fn a_map_is_parted_waits_out_a_limit_and_is_reviewed_at_one_go() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // The game takes 32 characters for a book's title, and 31 are used.
    let story = "\
tellraw @a {\"text\":\"Open the map\"}
give @p written_book{title:\"The Long Road to the Old Castle\",author:\"Mira\",pages:['{\"text\":\"Turn back\"}']}
";
    write_map(&root.join("pack"), story);
    let server = ModelServer::start().await;
    let asked = Arc::new(AtomicUsize::new(0));
    let questions = asked.clone();
    let wb = open(&root, &server, "custom/fixture", move || {
        questions.fetch_add(1, Ordering::SeqCst);
        true
    })
    .await;
    let scenario = async {
        let scan = wb
            .scan_selected("en_us".into(), "ko_kr".into())
            .await
            .unwrap();
        let lists: Vec<&str> = scan.units.iter().map(|unit| unit.root.as_str()).collect();
        assert_eq!(lists, ["level.dat!/books", "level.dat!/functions/"]);

        // The books stay out. The limit stops the rest, which goes on by
        // itself under the one approval.
        server.answers(Answer::Refuse(Refusal {
            status: 429,
            body: r#"{"error":{"message":"The usage limit has been reached","type":"usage_limit_reached"}}"#,
        }));
        let scope = Scope {
            files: BTreeSet::from(["level.dat!/books".to_owned()]),
            ..Scope::default()
        };
        let paused = wb
            .start_job(
                "en_us".into(),
                "ko_kr".into(),
                true,
                None,
                Some(scope),
                |_| {},
            )
            .await
            .unwrap()
            .job;
        assert_eq!(paused.state, JobState::Paused);
        let due = json!(paused)["auto_resume"]["at_ms"].as_u64().unwrap();
        let id = paused.id;
        server.answers(Answer::Echo);
        assert!(wb.resume_due(due).await);
        let job = wb.view(&wb.open_job(&id).unwrap(), true).unwrap();
        assert_eq!((job.state, job.left_out.lines), (JobState::Completed, 2));
        assert_eq!(
            server.take_lines(),
            BTreeSet::from(["Open the map".to_owned()])
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        wb.set_job_scope(id.clone(), Scope::default())
            .await
            .unwrap();
        let done = wb.resume_job(id.clone(), false, |_| {}).await.unwrap();
        assert_eq!(done.job.state, JobState::Completed);
        assert_eq!(done.stats.failed_entries, 1);
        assert!(!server.take_lines().contains("Open the map"));
        let job = wb.open_job(&id).unwrap();
        let copy = moru_runtime::export_map(&job, &root.join("before")).unwrap();
        assert_eq!(copy.withheld.rows.len(), 1);
        assert_eq!(
            copy.withheld.rows[0].reasons[0],
            "text is too long here (34, at most 32); shorten it"
        );

        // The reviewer hears why, and one question covers it.
        let before = asked.load(Ordering::SeqCst);
        let end = wb.review_ai(id.clone(), None, |_| {}).await.unwrap();
        assert_eq!((end.reviewed, end.failed), (1, 0));
        assert_eq!(asked.load(Ordering::SeqCst), before + 1);
        let saved = wb.review_ai_saved(id.clone()).await.unwrap().unwrap();
        let rows = vec![saved.preview.changes[0].id.clone()];
        wb.review_commit(id, saved.preview, rows).await.unwrap();
        let copy = moru_runtime::export_map(&job, &root.join("after")).unwrap();
        assert!(copy.withheld.is_empty(), "{:?}", copy.withheld);
        assert_eq!(
            fs::read_to_string(copy.path.join(FUNCTION)).unwrap(),
            story
                .replace("Open the map", "번역 Open the map")
                .replace("The Long Road to the Old Castle", "짧게")
                .replace("Turn back", "번역 Turn back")
        );
        assert_eq!(
            fs::read_to_string(root.join("pack").join(FUNCTION)).unwrap(),
            story
        );
    };
    tokio::select! {
        _ = wb.watch_auto_resume(|_| {}) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(60), scenario) => result.unwrap(),
    }
}
