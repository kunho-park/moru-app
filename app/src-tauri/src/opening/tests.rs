use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use moru_core::archive::{NewMember, write_zip};
use moru_translate::job::now_ms;
use serde_json::{Value, json};

use super::*;
use crate::InstanceMetadata;
use crate::jobs::Order;
use crate::jobs::fixtures::{ModelServer, Site, Told, open, open_told, run, write_pack};
use crate::jobs::map_tests::LEVEL;

const LOCAL: &str = "ollama/fixture";

/// The app with its pack open. It may open only what is below that.
async fn app() -> (tempfile::TempDir, PathBuf, Workbench, ModelServer) {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path().canonicalize().unwrap().join("pack");
    write_pack(&pack);
    let server = ModelServer::start().await;
    let wb = open(temp.path(), &server, LOCAL).await;
    (temp, pack, wb, server)
}

/// The mods and settings of the pack in `from` as `to`, each below `around`,
/// with `more` beside them.
fn zip(from: &Path, to: &Path, around: &str, more: &[(&str, Value)]) {
    fn below(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => below(&path, found),
                false => found.push(path),
            }
        }
    }
    let mut paths = Vec::new();
    for folder in ["mods", "config"] {
        below(&from.join(folder), &mut paths);
    }
    let mut files: Vec<(String, Vec<u8>)> = paths
        .iter()
        .map(|path| {
            let name = path.strip_prefix(from).unwrap().to_str().unwrap();
            (
                format!("{around}{}", name.replace('\\', "/")),
                fs::read(path).unwrap(),
            )
        })
        .collect();
    let more = more
        .iter()
        .map(|(name, body)| ((*name).to_owned(), body.to_string().into_bytes()));
    files.extend(more);
    let members: Vec<_> = files
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data,
            deflate: true,
        })
        .collect();
    fs::write(to, write_zip(&members).unwrap()).unwrap();
}

fn manifest(version: &str) -> Value {
    json!({
        "manifestType": "minecraftModpack", "name": "Trail", "version": version, "overrides": "overrides",
        "files": [{"projectID": 1, "fileID": 2}, {"projectID": 3, "fileID": 4}],
    })
}

async fn selected(wb: &Workbench) -> InstanceMetadata {
    wb.selected_instance().await.unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_in_a_folder_says_what_it_is() {
    let (_temp, pack, wb, _server) = app().await;
    let instance = pack.join("Trail");
    write_pack(&instance.join(".minecraft"));
    // Its worlds do not make a pack a map.
    let world = instance.join(".minecraft/saves/Home");
    for folder in [world, pack.join("maps/Castle")] {
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("level.dat"), LEVEL).unwrap();
    }
    fs::create_dir_all(pack.join("papers")).unwrap();
    fs::write(pack.join("papers/notes.txt"), "Buy milk.").unwrap();

    let opened = wb.open_path(&instance).unwrap();
    assert_eq!(Path::new(&opened), instance.join(".minecraft"));
    assert!(!selected(&wb).await.map);
    for map in ["maps/Castle", "maps"] {
        wb.open_path(&pack.join(map)).unwrap();
        assert!(selected(&wb).await.map, "{map}");
    }
    for other in ["papers", "papers/notes.txt"] {
        let error = wb.open_path(&pack.join(other)).unwrap_err();
        assert!(error.starts_with("pack-unknown: "), "{other}: {error}");
    }
    // What was open before still is.
    assert!(selected(&wb).await.map);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_that_is_one_file_is_translated_without_a_game_to_put_it_into() {
    let (temp, pack, wb, _server) = app().await;
    let file = pack.join("Trail 1.2.zip");
    zip(&pack, &file, "Trail/", &[]);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let events = heard.clone();
    wb.watch_drops(move |event| lock(&events).push(event));
    wb.drag(DropEvent::Over);
    wb.dropped(vec![file.clone()]);
    let token = match lock(&heard)[..] {
        [DropEvent::Over, DropEvent::Dropped { token }] => token,
        ref events => panic!("{events:?}"),
    };
    let folder = wb.open_dropped(token).await.unwrap();
    assert!(folder.ends_with("Trail 1.2"), "{folder}");
    assert_eq!(selected(&wb).await.zip, Some(FromZip { missing_mods: 0 }));
    // Handed over again it is the same pack, and one drop opens once.
    assert_eq!(wb.open_path(&file).unwrap(), folder);
    assert!(wb.open_dropped(token).await.is_err());

    let job = run(
        &wb,
        Order {
            apply: Some(true),
            ..Order::default()
        },
    )
    .await;
    let job = json!(job);
    assert_eq!(
        (&job["state"], &job["apply"]),
        (&json!("completed"), &json!(false))
    );
    assert_eq!(job["instance"]["zip"], json!({"missing_mods": 0}));
    let id = job["id"].as_str().unwrap().to_owned();
    let state = json!(wb.apply_state(id.clone()).await.unwrap());
    assert_eq!(state["blocked"], "zip");
    let refused = wb
        .apply_to_instance(id.clone(), true, true)
        .await
        .unwrap_err();
    assert!(refused.starts_with("apply-no-game: "), "{refused}");

    // Its files go with the last job on it.
    wb.choose_folder().await.unwrap();
    assert!(wb.spare_unpacked().is_empty() && Path::new(&folder).is_dir());
    wb.delete_jobs(vec![id]).await.unwrap();
    assert!(!Path::new(&folder).exists());
    assert_eq!(
        fs::read_dir(temp.path().join("data/unpacked"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_without_its_mods_opens_the_pack_that_is_installed() {
    let (_temp, pack, wb, _server) = app().await;
    let installed = pack.join("launchers/curseforge/Trail");
    write_pack(&installed);
    let facts = json!({
        "name": "Trail", "installedModpack": {"installedFile": {"displayName": "Trail 1.2"}},
    });
    fs::write(installed.join("minecraftinstance.json"), facts.to_string()).unwrap();
    let file = pack.join("export.zip");
    zip(
        &pack,
        &file,
        "overrides/",
        &[("manifest.json", manifest("1.2"))],
    );
    assert_eq!(Path::new(&wb.open_path(&file).unwrap()), installed);

    // Another version is another pack. What it lacks is told and not shared
    // as the whole of it.
    let newer = pack.join("newer.zip");
    zip(
        &pack,
        &newer,
        "overrides/",
        &[("manifest.json", manifest("1.3"))],
    );
    wb.open_path(&newer).unwrap();
    let found = selected(&wb).await;
    assert_eq!(found.zip, Some(FromZip { missing_mods: 2 }));
    assert_eq!(found.version.as_deref(), Some("1.3"));
    let job = json!(
        run(
            &wb,
            Order {
                share: Some(true),
                ..Order::default()
            }
        )
        .await
    );
    assert_eq!(job["auto_publish"], json!(false));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_thing_is_opened_at_a_time() {
    let (_temp, pack, wb, _server) = app().await;
    let heard = Arc::new(Mutex::new(None));
    let last = heard.clone();
    wb.watch_drops(move |event| {
        if let DropEvent::Dropped { token } = event {
            *lock(&last) = Some(token);
        }
    });
    wb.dropped(vec![pack.join("mods"), pack.join("config")]);
    let token = lock(&heard).unwrap();
    let error = wb.open_dropped(token).await.unwrap_err();
    assert!(error.starts_with("drop-several: "), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_translation_of_a_pack_that_is_one_file_comes_without_a_game() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path().canonicalize().unwrap().join("pack");
    write_pack(&pack);
    let trail = json!({"manifestType": "minecraftModpack", "name": "Trail", "version": "1.2"});
    fs::write(pack.join("manifest.json"), trail.to_string()).unwrap();
    let (server, site) = (ModelServer::start().await, Site::start().await);
    let told = Told::default();
    let wb = open_told(temp.path(), &server, "ollama/fixture", told, Some(&site)).await;
    let made = run(&wb, Order::default()).await;
    wb.finish_due(now_ms()).await;
    let made = wb.open_job(&made.id).unwrap();
    let record = wb.auto_folder(&made).unwrap().join("moru.lock");
    site.offers(fs::read(record).unwrap());
    assert!(wb.settings().auto_apply);

    let file = pack.join("Trail 1.2.zip");
    zip(&pack, &file, "", &[("manifest.json", trail)]);
    wb.open_path(&file).unwrap();
    let [source, target] = ["en_us", "ko_kr"].map(str::to_owned);
    let taken = wb.take_existing("fixture-pack".into(), source, target, |_| {});
    let after = json!(taken.await.unwrap().after);
    assert_eq!(after["files"]["state"], "done", "{after}");
    assert_eq!(after["place"]["state"], "off", "{after}");
}
