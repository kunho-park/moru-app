//! A map through the app: chosen, checked, translated by an ordinary job,
//! saved as a copy and shared without a word of the map.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use moru_core::archive::{Archive, NewMember, write_zip};
use moru_runtime::pictures::FontShelf;
use serde_json::{Value, json};
use url::Url;

use super::fixtures::{
    Answer, ModelServer, Refusal, Site, Told, go_on, now, open, open_told, run, unpriced,
};
use super::privacy_tests::{listener, serve};
use super::*;
use crate::{Environment, Shell, ToolPickKind};

/// A `level.dat` that says 1.20.1 and nothing else.
pub(crate) const LEVEL: &[u8] =
    b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\xe3\x62\x60\xe0\x62\x60\x71\x49\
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

/// The same, of a world its maker called `§6The Old Castle§r v1.2`.
const CASTLE: &[u8] =
    b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\xe3\x62\x60\xe0\x62\x60\x71\x49\x2c\x49\
    \x64\x66\xe0\x06\x51\x61\xa9\x45\xc5\x99\xf9\x79\x0c\x0c\xbc\x9d\xcc\x0c\xec\x65\
    \x30\x9e\xd7\x5e\x0e\x06\x4e\x9f\xd4\xb2\xd4\x1c\xbf\xc4\xdc\x54\x06\xc9\x43\xcb\
    \xcd\x42\x32\x52\x15\xfc\x73\x52\x14\x9c\x13\x8b\x4b\x72\x52\x0f\x2d\x2f\x52\x28\
    \x33\xd4\x33\xe2\x62\x60\x87\x1a\xc1\xc1\xc0\x02\x56\xcb\x06\x14\x35\xd0\x33\x64\
    \x60\x60\x00\x00\x13\xd0\xf3\xa7\x6d\x00\x00\x00";

/// A world whose one function says `text`.
fn write_map(map: &Path, text: &str) {
    write_world(map, LEVEL, text);
}

fn write_world(map: &Path, level: &[u8], text: &str) {
    fs::create_dir_all(map.join(FUNCTION).parent().unwrap()).unwrap();
    fs::write(map.join("level.dat"), level).unwrap();
    fs::write(map.join(FUNCTION), text).unwrap();
}

struct MapShell {
    map: PathBuf,
    pack: PathBuf,
    exports: PathBuf,
    opened: Mutex<Vec<PathBuf>>,
}

impl Shell for MapShell {
    fn pick_folder(&self, purpose: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(Some(match purpose {
            FolderPurpose::Map | FolderPurpose::Modpack => self.map.clone(),
            FolderPurpose::ResourcePack => self.pack.clone(),
            FolderPurpose::MapCopy | FolderPurpose::MapPack => self.exports.clone(),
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
    let content = super::fixtures::reply_to(&request, |row| match row.text.as_str() {
        "Open the map" => "지도 열기".into(),
        "Trail Compass" => "탐험 나침반".into(),
        other => panic!("{other} is no text of the map"),
    });
    format!(
        "{}\n",
        json!({"model": "fixture", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"})
    )
}

#[tokio::test(flavor = "multi_thread")]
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
        pack: map.join("story-pack"),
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
        assert!(refused.starts_with("pack-unknown:"), "{refused}");
        assert!(wb.selected_instance().await.unwrap().is_none());
        assert_eq!(wb.choose_map(false).await.unwrap(), Some(path_text(&map)));
        let chosen = wb.selected_instance().await.unwrap().unwrap();
        assert!(chosen.map);
        assert_eq!(chosen.name.as_deref(), Some("Old Castle"));
        assert_eq!(chosen.minecraft_version.as_deref(), Some("1.20.1"));

        let scan = wb
            .scan_selected("en_us".into(), "ko_kr".into(), |_| {})
            .await
            .unwrap();
        assert_eq!((scan.entries, scan.pending), (2, 2));
        assert_eq!(scan.map.unwrap().sources["functions"], 2);
        wb.save_settings(Settings {
            translate_model: "ollama/fixture".into(),
            review: Some(moru_translate::ReviewDepth::Off),
            ..Settings::default()
        })
        .await
        .unwrap();
        let done = run(
            &wb,
            Order {
                share: Some(false),
                ..Order::default()
            },
        )
        .await;
        assert_eq!(done.state, JobState::Completed);
        assert!(done.is_map && !done.auto_publish);
        let id = done.id;

        let translated = INTRO
            .replace("Open the map", "지도 열기")
            .replace("Trail Compass", "탐험 나침반");
        // The copy is beside the map by itself, and nothing else is made.
        wb.finish_due(now_ms()).await;
        let after = json!(now(&wb, &id).after);
        let beside = dunce::simplified(&root).join("Old Castle 한글패치");
        assert_eq!(after["place"]["state"], "done");
        assert_eq!(
            after["copy"],
            json!({"way": "copy", "directory": path_text(&beside), "path": path_text(&beside), "zip": false,
                "behind": false})
        );
        assert_eq!(after["pictures"], 0);
        assert_eq!(
            (&after["files"]["state"], &after["share"]["state"]),
            (&json!("off"), &json!("off"))
        );
        assert_eq!(
            fs::read_to_string(beside.join(FUNCTION)).unwrap(),
            translated
        );
        assert!(lock(&shell.opened).is_empty(), "nothing opens by itself");
        wb.open_export_folder(id.clone()).await.unwrap();
        // Windows spells one folder in two ways.
        let opened = |folder: &Path| {
            let path = lock(&shell.opened).pop().unwrap();
            assert_eq!(dunce::simplified(&path), dunce::simplified(folder));
        };
        opened(&beside);
        for (zip, name) in [
            (false, "Old Castle 한글패치"),
            (true, "Old Castle 한글패치.zip"),
            (false, "Old Castle 한글패치 (2)"),
        ] {
            let copy = wb.export_map(id.clone(), zip).await.unwrap().unwrap();
            let copy = json!(copy);
            let path = exports.join(name);
            assert_eq!(copy["path"], path_text(dunce::simplified(&path)));
            assert_eq!(copy["translated"], 2);
            assert_eq!(
                (&copy["left"], &copy["open_error"]),
                (&json!([]), &Value::Null)
            );
            assert_eq!(copy["withheld"], json!({"rows": [], "files": []}));
            opened(if zip { &exports } else { &path });
            if !zip {
                assert_eq!(fs::read_to_string(path.join(FUNCTION)).unwrap(), translated);
            }
        }
        wb.open_export_folder(id.clone()).await.unwrap();
        opened(&exports.join("Old Castle 한글패치 (2)"));
        assert_eq!(fs::read_to_string(map.join(FUNCTION)).unwrap(), INTRO);

        // Nobody gave this world a name, and its folder's is the person's.
        let error = wb.publish_job(id.clone()).await.err().unwrap();
        assert!(error.starts_with("share-unnamed: "), "{error}");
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
async fn a_map_is_parted_waits_out_a_limit_and_takes_a_fix_made_by_hand() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // The game takes 32 characters for a book's title, and 31 are used.
    let story = "\
tellraw @a {\"text\":\"Open the map\"}
give @p written_book{title:\"The Long Road to the Old Castle\",author:\"Mira\",pages:['{\"text\":\"Turn back\"}']}
";
    write_map(&root.join("pack"), story);
    let server = ModelServer::start().await;
    let wb = open(&root, &server, "custom/fixture").await;
    let scenario = async {
        let scan = wb
            .scan_selected("en_us".into(), "ko_kr".into(), |_| {})
            .await
            .unwrap();
        let lists: Vec<&str> = scan.units.iter().map(|unit| unit.root.as_str()).collect();
        let [title, pages] = ["level.dat!/names", "level.dat!/books"];
        assert_eq!(lists, [title, pages, "level.dat!/functions/"]);

        // The book stays out. The limit stops the rest, which goes on by
        // itself under the one approval.
        server.answers(Answer::Refuse(Refusal {
            status: 429,
            body: r#"{"error":{"message":"The usage limit has been reached","type":"usage_limit_reached"}}"#,
        }));
        let scope = Scope {
            files: BTreeSet::from([title, pages].map(str::to_owned)),
            ..Scope::default()
        };
        let paused = run(
            &wb,
            Order {
                scope: Some(scope),
                ..unpriced()
            },
        )
        .await;
        let Now::Waiting { at_ms, .. } = paused.now else {
            panic!("{:?}", paused.now)
        };
        let id = paused.id;
        server.answers(Answer::Echo);
        assert!(wb.run_due(at_ms).await);
        let job = now(&wb, &id);
        // Its title, who wrote it and its page.
        assert_eq!((job.state, job.left_out.lines), (JobState::Completed, 3));
        assert_eq!(
            server.take_lines(),
            BTreeSet::from(["Open the map".to_owned()])
        );

        let whole = Order {
            scope: Some(Scope::default()),
            ..unpriced()
        };
        let done = go_on(&wb, &id, whole).await;
        assert_eq!(done.state, JobState::Completed);
        assert!(!server.take_lines().contains("Open the map"));
        let job = wb.open_job(&id).unwrap();
        let copy =
            moru_runtime::export_map(&job, FontShelf::of(&root), &root.join("before"), &|_| ())
                .unwrap();
        assert_eq!(copy.withheld.rows.len(), 1);
        assert_eq!(
            copy.withheld.rows[0].reasons[0],
            "text is too long here (34, at most 32); shorten it"
        );

        // Shortened by hand, it goes in.
        let edit = ManualEdit {
            id: copy.withheld.rows[0].id.clone(),
            text: "짧게".into(),
        };
        let rows = vec![edit.id.clone()];
        wb.finish_due(now_ms()).await;
        let behind = |id: &str| json!(now(&wb, id).after)["copy"]["behind"].clone();
        assert_eq!(behind(&id), false);
        let preview = wb.review_edit(id.clone(), vec![edit]).await.unwrap();
        wb.review_commit(id.clone(), preview, rows).await.unwrap();
        assert_eq!(behind(&id), true);
        let placed = wb.take_step(id.clone(), FinishStep::Place, false).await;
        assert_eq!(json!(placed.unwrap().after)["copy"]["behind"], false);
        let copy =
            moru_runtime::export_map(&job, FontShelf::of(&root), &root.join("after"), &|_| ())
                .unwrap();
        assert!(copy.withheld.is_empty(), "{:?}", copy.withheld);
        assert_eq!(
            fs::read_to_string(copy.path.join(FUNCTION)).unwrap(),
            story
                .replace("Open the map", "번역 Open the map")
                .replace("The Long Road to the Old Castle", "짧게")
                .replace("Mira", "번역 Mira")
                .replace("Turn back", "번역 Turn back")
        );
        assert_eq!(
            fs::read_to_string(root.join("pack").join(FUNCTION)).unwrap(),
            story
        );
    };
    tokio::time::timeout(Duration::from_secs(60), scenario)
        .await
        .unwrap();
}

/// Of a map's texts one stands in it and the other in its own language file.
#[tokio::test(flavor = "multi_thread")]
async fn a_maps_own_lines_are_saved_as_a_resource_pack() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let map = root.join("Old Castle");
    write_map(&map, "tellraw @a {\"text\":\"Open the map\"}\n");
    let pack = write_zip(&[NewMember {
        name: "assets/story/lang/en_us.json",
        data: br#"{"story.compass":"Trail Compass"}"#,
        deflate: true,
    }]);
    fs::write(map.join("resources.zip"), pack.unwrap()).unwrap();
    let exports = root.join("data/exports");
    fs::create_dir_all(&exports).unwrap();
    let shell = Arc::new(MapShell {
        map: map.clone(),
        pack: map.join("story-pack"),
        exports: exports.clone(),
        opened: Mutex::default(),
    });
    let (model, model_origin) = listener().await;
    let environment = Environment::Portable {
        fixture: map.clone(),
        model_origin: Some(model_origin),
        web_origin: None,
    };
    let wb = Workbench::new(root.join("data"), environment, shell.clone()).unwrap();
    let scenario = async {
        wb.choose_map(false).await.unwrap();
        let scan = wb
            .scan_selected("en_us".into(), "ko_kr".into(), |_| {})
            .await
            .unwrap();
        assert_eq!((scan.entries, scan.map.unwrap().pack_rows), (2, 1));
        wb.save_settings(Settings {
            translate_model: "ollama/fixture".into(),
            review: Some(moru_translate::ReviewDepth::Off),
            ..Settings::default()
        })
        .await
        .unwrap();
        let order = Order {
            share: Some(false),
            ..Order::default()
        };
        let id = run(&wb, order).await.id;
        for name in [
            "Old Castle 한글패치 리소스팩.zip",
            "Old Castle 한글패치 리소스팩 (2).zip",
        ] {
            let pack = json!(wb.export_map_pack(id.clone()).await.unwrap().unwrap());
            let path = exports.join(name);
            assert_eq!(
                pack,
                json!({"directory": path_text(dunce::simplified(&exports)),
                    "path": path_text(dunce::simplified(&path)), "translated": 1, "of": 1,
                    "withheld": {"rows": [], "files": []}, "open_error": null})
            );
            let opened = lock(&shell.opened).pop().unwrap();
            assert_eq!(dunce::simplified(&opened), dunce::simplified(&exports));
            let files = Archive::open(&path).unwrap().files().unwrap();
            let names: Vec<&str> = files.iter().map(|(name, ..)| name.as_str()).collect();
            let lines = "assets/story/lang/ko_kr.json";
            assert_eq!(names, [lines, "pack.mcmeta", "pack.png"]);
            assert!(String::from_utf8_lossy(&files[0].2).contains("탐험 나침반"));
        }
    };
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", reply) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(60), scenario) => result.unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_map_goes_the_way_a_person_chose_and_the_other_one_later() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let map = root.join("Old Castle");
    write_map(
        &map,
        "tellraw @a {\"text\":\"Open the map\"}\ntellraw @a {\"translate\":\"story.compass\"}\n",
    );
    // What a person downloads apart from the map.
    let pack = root.join("story-pack");
    let lines = pack.join("assets/story/lang/en_us.json");
    fs::create_dir_all(lines.parent().unwrap()).unwrap();
    fs::write(&lines, r#"{"story.compass":"Trail Compass"}"#).unwrap();
    let about = r#"{"pack":{"pack_format":15,"description":""}}"#;
    fs::write(pack.join("pack.mcmeta"), about).unwrap();
    let shell = Arc::new(MapShell {
        map: map.clone(),
        pack: pack.clone(),
        exports: root.join("data/exports"),
        opened: Mutex::default(),
    });
    let (model, model_origin) = listener().await;
    let environment = Environment::Portable {
        fixture: root.clone(),
        model_origin: Some(model_origin),
        web_origin: None,
    };
    let wb = Workbench::new(root.join("data"), environment, shell).unwrap();
    let asked = Mutex::new(String::new());
    let answer = |path: &str, body: &[u8]| {
        lock(&asked).push_str(&String::from_utf8_lossy(body));
        reply(path, body)
    };
    let scan = async || {
        let scan = wb.scan_selected("en_us".into(), "ko_kr".into(), |_| {});
        json!(scan.await.unwrap())
    };
    let way = |way| Scope {
        way,
        ..Scope::default()
    };
    let scenario = async {
        wb.choose_map(false).await.unwrap();
        let alone = scan().await;
        let nothing =
            json!({"way": "pack", "lines": 0, "stays": {"functions": 1}, "blocked": "pack-empty"});
        assert_eq!(
            (&alone["map"]["pack"], &alone["ways"][0]),
            (&Value::Null, &nothing)
        );
        let locales = || ("en_us".to_owned(), "ko_kr".to_owned());
        let preview = async |scope| {
            let (source, target) = locales();
            wb.scope_preview(source, target, scope, None).await
        };
        let refused = preview(way(MapWay::Pack)).await.err().unwrap();
        assert!(refused.starts_with("pack-empty: "), "{refused}");
        let order = |scope| Order {
            share: Some(false),
            apply: Some(true),
            scope: Some(scope),
            ..Order::default()
        };
        let (source, target) = locales();
        let refused = wb.start_job(source, target, order(way(MapWay::Pack))).await;
        assert!(refused.err().unwrap().starts_with("pack-empty: "));

        let chosen = json!(wb.choose_map_pack(false).await.unwrap());
        let told = json!({"name": "story-pack", "chosen": true, "fits": true});
        assert_eq!(chosen, told);
        let found = scan().await;
        assert_eq!(found["map"]["pack"], chosen);
        assert_eq!(found["scope"], json!({}));
        assert_eq!(
            found["ways"],
            json!([
                {"way": "pack", "lines": 1, "stays": {"functions": 1}, "blocked": null},
                {"way": "copy", "lines": 2, "stays": {}, "blocked": null}
            ])
        );
        let less = json!(preview(way(MapWay::Pack)).await.unwrap());
        assert_eq!(less["pending"], 1);
        assert_eq!(less["left_out"], json!({"files": 1, "lines": 1}));
        assert_eq!(
            json!(preview(way(MapWay::Copy)).await.unwrap())["pending"],
            2
        );

        wb.save_settings(Settings {
            translate_model: "ollama/fixture".into(),
            review: Some(moru_translate::ReviewDepth::Off),
            ..Settings::default()
        })
        .await
        .unwrap();
        let id = run(&wb, order(way(MapWay::Pack))).await.id;
        assert!(
            !lock(&asked).contains("Open the map"),
            "a line that stays was sent"
        );
        wb.finish_due(now_ms()).await;
        let after = json!(now(&wb, &id).after);
        let small = root.join("Old Castle 한글패치 리소스팩.zip");
        assert_eq!(after["place"]["state"], "done", "{after}");
        assert_eq!(after["copy"]["way"], "pack");
        assert_eq!(after["copy"]["path"], path_text(dunce::simplified(&small)));
        let files = Archive::open(&small).unwrap().files().unwrap();
        assert!(String::from_utf8_lossy(&files[0].2).contains("탐험 나침반"));
        assert!(!root.join("Old Castle 한글패치").exists());

        // Only what is left is sent when the map may change after all.
        lock(&asked).clear();
        let more = Order {
            apply: Some(true),
            ..order(way(MapWay::Copy))
        };
        go_on(&wb, &id, more).await;
        assert!(lock(&asked).contains("Open the map"));
        wb.finish_due(now_ms()).await;
        let after = json!(now(&wb, &id).after);
        assert_eq!(after["copy"]["way"], "copy", "{after}");
        let copy = root.join("Old Castle 한글패치");
        let function = fs::read_to_string(copy.join(FUNCTION)).unwrap();
        assert!(function.contains("지도 열기"), "{function}");
        let own = Archive::open(&copy.join("resources.zip")).unwrap().files();
        let line = |(name, _, text): &(String, _, Vec<u8>)| {
            name.ends_with("ko_kr.json") && String::from_utf8_lossy(text).contains("탐험 나침반")
        };
        assert!(own.unwrap().iter().any(line));

        // The job goes on with the pack it was made with, or says it is gone.
        wb.clear_map_pack().await.unwrap();
        assert_eq!(scan().await["map"]["pack"], Value::Null);
        fs::create_dir_all(root.join("data/exports")).unwrap();
        wb.export_map_pack(id.clone()).await.unwrap().unwrap();
        fs::rename(&pack, root.join("elsewhere")).unwrap();
        let gone = wb.export_map_pack(id.clone()).await.err().unwrap();
        assert!(gone.starts_with("map-pack-gone: "), "{gone}");
        assert!(wb.choose_map_pack(false).await.is_err());
        fs::rename(root.join("elsewhere"), &pack).unwrap();

        // Let go over the window: the pack is for the open map, a map is not.
        let last = Arc::new(Mutex::new(None));
        let heard = last.clone();
        wb.watch_drops(move |event| {
            if let crate::DropEvent::Dropped { token } = event {
                *lock(&heard) = Some(token);
            }
        });
        for (dropped, taken) in [(&pack, true), (&map, false)] {
            wb.dropped(vec![dropped.clone()]);
            let token = lock(&last).take().unwrap();
            let pack = wb.choose_dropped_map_pack(token).await.unwrap();
            assert_eq!(pack.is_some(), taken);
            assert_eq!(wb.last_dropped(token).is_none(), taken);
        }
        // A job whose pack moved asks for that, not for the map.
        let mut job = wb.open_job(&id).unwrap();
        job.record.options.map_pack = Some(path_text(&root.join("elsewhere")));
        job.save().unwrap();
        let found = wb.relocate_job(id.clone()).await.unwrap();
        assert!(found.is_some());
        let job = wb.open_job(&id).unwrap().record;
        assert_eq!(job.options.map_pack.as_deref(), pack.to_str());
        assert_eq!(job.modpack, path_text(&map));
    };
    tokio::select! {
        () = serve(model, "200 OK", "application/x-ndjson", answer) => unreachable!(),
        result = tokio::time::timeout(Duration::from_secs(120), scenario) => result.unwrap(),
    }
}

/// A computer with a world of the old castle that says `text`, and moru.gg.
async fn castle(text: &str, site: &Site) -> (tempfile::TempDir, ModelServer, Workbench) {
    let temp = tempfile::tempdir().unwrap();
    write_world(&temp.path().join("pack"), CASTLE, text);
    let server = ModelServer::start().await;
    let told = Told::default();
    let wb = open_told(temp.path(), &server, "ollama/fixture", told, Some(site)).await;
    (temp, server, wb)
}

async fn shared(wb: &Workbench) -> Option<crate::SharedMap> {
    let offered = wb.shared_map("en_us".into(), "ko_kr".into()).await;
    offered.unwrap()
}

fn copied(root: &Path) -> String {
    let copy = root.join("pack 한글패치").join(FUNCTION);
    fs::read_to_string(copy).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_map_goes_to_the_site_and_the_next_person_takes_it() {
    let site = Site::start().await;
    let (_mine, _server, wb) = castle(INTRO, &site).await;
    assert_eq!(shared(&wb).await, None);
    let job = run(&wb, Order::default()).await;
    assert!(job.is_map && job.auto_publish);
    wb.finish_due(now_ms()).await;
    let after = json!(now(&wb, &job.id).after);
    assert_eq!(after["share"]["state"], "done", "{after}");
    let [(listed, patch)] = &*site.maps() else {
        panic!("one map went up");
    };
    assert_eq!(listed["map_name"], "The Old Castle");
    assert_eq!(listed["version"], "1.2");
    assert_eq!(listed["minecraft_version"], "1.20.1");
    assert_eq!(listed["rows"], 3);
    let patch = moru_core::world::patch::Patch::read(patch).unwrap();
    assert_eq!(patch.map, "The Old Castle", "not the folder's name");
    // Which server of this computer translated it is nobody else's business.
    assert_eq!(patch.model.as_deref(), Some("open/local"));
    assert_eq!(listed["model"], "open/local");
    let texts: Vec<_> = patch.rows.iter().map(|row| row.text.as_deref()).collect();
    assert_eq!(
        texts,
        [
            Some("번역 Open the map"),
            Some("번역 Trail Compass"),
            Some("번역 §6The Old Castle§r v1.2")
        ]
    );
    // Where its rows show is the job's own to say.
    let files: Vec<String> = vec!["level.dat!/functions/story/story".into()];
    let places = json!(wb.review_places(job.id.clone(), files).await.unwrap());
    assert_eq!(places["files"], json!([{"name": null, "kind": "world"}]));
    let shown = &places["scenes"][0]["shown"][0];
    assert_eq!(shown["holder"], "functions", "{places}");
    assert_eq!(places["scenes"][0]["about"], "");
    // It is up as it is: another press sends nothing.
    let receipt = wb.publish_job(job.id.clone()).await.unwrap();
    assert!(!receipt.changed);
    assert_eq!(site.maps().len(), 1);
    // 2.0 would not know what to make of a map's receipt.
    let dir = wb.open_job(&job.id).unwrap().dir;
    assert!(!dir.join("publication.json").exists());

    // The very same map: all of it, without a model.
    let (theirs, server, wb) = castle(INTRO, &site).await;
    let offer = shared(&wb).await.expect("the site has it");
    assert_eq!((offer.exact, offer.lines, offer.of), (true, 3, 3));
    assert_eq!(
        (offer.name.as_str(), offer.downloads),
        ("The Old Castle", 7)
    );
    let page = offer.url.clone();
    let taken = wb
        .take_map(offer.id, offer.url, "en_us".into(), "ko_kr".into())
        .await
        .unwrap();
    assert_eq!((taken.state, taken.is_map), (JobState::Completed, true));
    assert_eq!(taken.taken.unwrap().url, page);
    let own = copied(theirs.path());
    assert!(own.contains("번역 Open the map") && own.contains("번역 Trail Compass"));
    assert_eq!(server.requests(), 0);
    let error = wb.publish_job(taken.id).await.err().unwrap();
    assert!(error.starts_with("taken: "), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn another_release_of_a_shared_map_costs_only_its_new_lines() {
    let site = Site::start().await;
    let (_mine, _server, wb) = castle(INTRO, &site).await;
    run(&wb, Order::default()).await;
    wb.finish_due(now_ms()).await;

    let more = format!("{INTRO}tellraw @a {{\"text\":\"Turn back\"}}\n");
    let (theirs, server, wb) = castle(&more, &site).await;
    let offer = shared(&wb).await.expect("an earlier release is there");
    assert_eq!((offer.exact, offer.lines, offer.of), (false, 3, 4));
    let numbers = |shared: Option<String>| {
        wb.scope_preview("en_us".into(), "ko_kr".into(), Scope::default(), shared)
    };
    let kept = json!(numbers(Some(offer.id.clone())).await.unwrap());
    assert_eq!(kept["previous"]["reused"], 3);
    assert_eq!(kept["offers"][0]["quote"]["lines"], 1);
    // Translating it anew counts everything again.
    let anew = json!(numbers(None).await.unwrap());
    assert_eq!(anew["previous"], Value::Null);
    assert_eq!(anew["offers"][0]["quote"]["lines"], 4);

    let order = Order {
        keep: Some(offer.id),
        ..Order::default()
    };
    let job = run(&wb, order).await;
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(
        server.take_lines(),
        BTreeSet::from(["Turn back".to_owned()])
    );
    wb.finish_due(now_ms()).await;
    let own = copied(theirs.path());
    assert!(own.contains("번역 Open the map") && own.contains("번역 Turn back"));
    // The whole of it is the next one's.
    assert_eq!(site.maps().last().unwrap().0["rows"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_map_nobody_named_is_shared_once_the_person_names_it() {
    let site = Site::start().await;
    let temp = tempfile::tempdir().unwrap();
    write_map(&temp.path().join("pack"), INTRO);
    let server = ModelServer::start().await;
    let told = Told::default();
    let wb = open_told(temp.path(), &server, "ollama/fixture", told, Some(&site)).await;
    let id = run(&wb, Order::default()).await.id;
    wb.finish_due(now_ms()).await;
    let share = |id: &str| json!(now(&wb, id).after)["share"].clone();
    assert_eq!(share(&id)["hold"], "name");
    assert!(site.maps().is_empty());
    wb.rename_job(id.clone(), "Castle of Mira".into())
        .await
        .unwrap();
    wb.finish_due(now_ms()).await;
    assert_eq!(share(&id)["state"], "done");
    assert_eq!(site.maps()[0].0["map_name"], "Castle of Mira");
}
