use std::fs;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use moru_web_client::DesktopToken;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use super::*;
use crate::{Environment, FolderPurpose, Shell, ToolPickKind, lock};

/// Records the pages it is asked to open; a lookup never picks or asks.
#[derive(Default)]
struct Browser(Mutex<Vec<Url>>);

impl Shell for Browser {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!("a lookup never picks a folder")
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!("a lookup never picks a tool path")
    }

    fn confirm(&self, title: &str, _: &str) -> Result<bool, String> {
        panic!("a lookup never asks: {title}")
    }

    fn open_browser(&self, url: &Url) -> Result<(), String> {
        lock(&self.0).push(url.clone());
        Ok(())
    }
}

struct Fixture {
    _temp: TempDir,
    wb: Workbench,
    /// FTB Evolution 1.11.0 from the CurseForge app, in a folder named after its owner.
    pack: PathBuf,
    browser: Arc<Browser>,
}

fn fixture(origin: Option<&Url>) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let pack = root.join("alice-private-instance");
    fs::create_dir(&pack).unwrap();
    let instance = json!({
        "name": "FTB Evolution", "gameVersion": "1.21.1",
        "baseModLoader": {"name": "neoforge-21.1.172", "minecraftVersion": "1.21.1"},
        "installedModpack": {"addonID": 1_107_203, "installedFile": {"id": 6_372_421,
            "displayName": "FTB Evolution-1.11.0", "fileNameOnDisk": "FTBEvolution-1.11.0.zip"}},
    });
    fs::write(pack.join("minecraftinstance.json"), instance.to_string()).unwrap();
    let browser = Arc::new(Browser::default());
    let environment = Environment::Portable {
        fixture: pack.clone(),
        model_origin: None,
        web_origin: origin.cloned(),
    };
    let wb = Workbench::new(root.join("data"), environment, browser.clone()).unwrap();
    Fixture {
        _temp: temp,
        wb,
        pack,
        browser,
    }
}

/// One request as the fake moru.gg saw it.
struct Seen {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl Seen {
    fn query(&self) -> Vec<(String, String)> {
        let (path, query) = self.target.split_once('?').unwrap();
        assert_eq!(
            (self.method.as_str(), path),
            ("GET", "/api/translations/compatible")
        );
        url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect()
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find_map(|(key, value)| (key == name).then_some(value.as_str()))
    }
}

/// A local moru.gg that answers every lookup with `reply`, or never answers.
async fn site(reply: Option<Value>) -> (Url, mpsc::UnboundedReceiver<Seen>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    let (sender, seen) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = {
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let mut headers = Vec::new();
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).await.unwrap();
                    let Some((name, value)) = header.split_once(':') else {
                        break;
                    };
                    headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
                }
                let mut parts = line.split(' ');
                Seen {
                    method: parts.next().unwrap().to_owned(),
                    target: parts.next().unwrap().to_owned(),
                    headers,
                }
            };
            let _ = sender.send(request);
            let Some(reply) = &reply else {
                // Holds the connection open and never answers.
                std::future::pending::<()>().await;
                unreachable!();
            };
            let body = reply.to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (origin, seen)
}

/// A published pack as a v8 site lists it; `url` is its page.
fn published(id: &str, version: &str, url: &str) -> Value {
    json!({"pack_id": id, "modpack_version": version, "total_entries": 120, "categories": null,
        "url": url, "download_url": format!("https://moru.gg/api/packs/{id}/download")})
}

/// The same, from a v9 site that also says what a download brings.
fn counted(id: &str, version: &str, url: &str, files: u32, downloads: u64, lock: bool) -> Value {
    let mut pack = published(id, version, url);
    pack["download_count"] = json!(downloads);
    pack["files"] = json!(files);
    pack["has_lock"] = json!(lock);
    pack
}

#[tokio::test]
async fn the_translation_made_for_the_installed_version_comes_first() {
    let canonical = "https://moru.gg/ko/pack/";
    let (origin, mut seen) = site(Some(json!({"candidates": [
        counted("newer", "1.12.0", &format!("{canonical}newer"), 2, 9_000, true),
        published("older", "1.10.1", &format!("{canonical}older")),
        // An old upload spelled the version with the pack's name.
        counted("exact", "FTB Evolution-1.11.0", &format!("{canonical}exact"), 2, 1_234, true),
    ]})))
    .await;
    let fixture = fixture(Some(&origin));
    let found = fixture
        .wb
        .existing_translation_at(fixture.pack.clone(), "ko_kr".into())
        .await
        .unwrap();
    assert_eq!(
        found,
        Some(ExistingTranslation {
            pack_id: "exact".into(),
            version: "1.11.0".into(),
            modpack_version: "1.11.0".into(),
            target: "ko_kr".into(),
            // Production's canonical page, shown on the configured local site.
            url: format!("{origin}ko/pack/exact"),
            exact: true,
            lock: Some(format!("{origin}api/packs/exact/lock")),
            files: Some(2),
            downloads: Some(1_234),
        })
    );
    assert!(seen.recv().await.is_some());
}

#[tokio::test]
async fn otherwise_the_newest_older_version_is_offered_and_never_a_newer_one() {
    // Nothing is asked here: only the choice among what a site listed.
    let origin = Url::parse("http://127.0.0.1:9/").unwrap();
    let page = |id: &str| format!("{origin}ko/pack/{id}");
    let fixture = fixture(Some(&origin));
    let found = fixture.wb.offer(
        origin.as_str(),
        "1.11.0".into(),
        "ko_kr".into(),
        serde_json::from_value(json!([
            published("newer", "1.12.0", &page("newer")),
            published("ancient", "1.9.0", &page("ancient")),
            counted("popular", "1.10.1", &page("popular"), 1, 500, false),
            published("quiet", "1.10.1", &page("quiet")),
            published("unordered", "1.10.1-beta", &page("unordered")),
            // Newest of the older ones, but its page is not on this site.
            published(
                "elsewhere",
                "1.10.2",
                "https://elsewhere.example/ko/pack/elsewhere"
            ),
        ]))
        .unwrap(),
    );
    assert_eq!(
        found,
        Some(ExistingTranslation {
            pack_id: "popular".into(),
            version: "1.11.0".into(),
            modpack_version: "1.10.1".into(),
            target: "ko_kr".into(),
            url: page("popular"),
            exact: false,
            // The site said this pack has no lock.
            lock: None,
            files: Some(1),
            downloads: Some(500),
        })
    );

    // Nothing older than an unorderable version can be known.
    let unordered = fixture.wb.offer(
        origin.as_str(),
        "1.11.0-hotfix".into(),
        "ko_kr".into(),
        serde_json::from_value(json!([published("ancient", "1.9.0", &page("ancient"))])).unwrap(),
    );
    assert_eq!(unordered, None);
}

#[test]
fn versions_match_as_moru_gg_spells_them_and_order_only_as_numbers() {
    for (a, b) in [
        ("1.20.1-ETA-3-HOTFIX-2", "1.20.1 ETA 3 HOTFIX 2"),
        ("4.01.2", "4.1.2"),
        ("2.32", "2.32"),
    ] {
        assert!(same_release(a, b), "{a} = {b}");
    }
    for (a, b) in [("1.2.10", "1.21.0"), ("3.2b", "3.2"), ("1.10", "1.10.0")] {
        assert!(!same_release(a, b), "{a} ≠ {b}");
    }
    assert_eq!(release("1.10.1"), Some(vec![1, 10, 1]));
    for unordered in ["3.2b", "1.20.1-3.2b", "v4", "1..2", "1234567.0", ""] {
        assert_eq!(release(unordered), None, "{unordered}");
    }
    assert_eq!(
        choose("1.11.0", &["1.9.0", "1.10.1", "1.10.1", "1.12"]),
        Some((1, false))
    );
    assert_eq!(choose("1.11.0", &["1.12", "1.11.0"]), Some((1, true)));
    assert_eq!(choose("1.11.0", &["1.12", "2.0"]), None);
}

#[tokio::test]
async fn an_empty_answer_or_only_newer_translations_mean_nothing_fits() {
    let (origin, mut seen) = site(Some(json!({"candidates": []}))).await;
    let fixture = fixture(Some(&origin));
    let lookup = fixture
        .wb
        .existing_translation_at(fixture.pack.clone(), "ko_kr".into());
    assert_eq!(lookup.await, Ok(None));
    assert!(seen.recv().await.is_some());

    let (origin, _) = site(Some(json!({"candidates": [
        published("newer", "1.12.0", "https://moru.gg/ko/pack/newer"),
    ]})))
    .await;
    let fixture = self::fixture(Some(&origin));
    let lookup = fixture
        .wb
        .existing_translation_at(fixture.pack.clone(), "ko_kr".into());
    assert_eq!(lookup.await, Ok(None));
}

#[tokio::test]
async fn a_silent_or_unreachable_site_is_an_error_never_nothing_found() {
    let (origin, mut seen) = site(None).await;
    let fixture = fixture(Some(&origin));
    let silent = fixture
        .wb
        .look_up(
            fixture.pack.clone(),
            "ko_kr".into(),
            Duration::from_millis(300),
        )
        .await;
    assert_eq!(silent, Err("moru.gg did not answer in time.".into()));
    assert!(seen.recv().await.is_some(), "the site was asked");

    // Nothing listens on a port that was just released.
    let closed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin = Url::parse(&format!(
        "http://127.0.0.1:{}/",
        closed.local_addr().unwrap().port()
    ))
    .unwrap();
    drop(closed);
    let fixture = self::fixture(Some(&origin));
    let offline = fixture
        .wb
        .existing_translation_at(fixture.pack.clone(), "ko_kr".into())
        .await;
    assert!(
        offline
            .as_ref()
            .is_err_and(|error| error.contains("network")),
        "{offline:?}"
    );
}

#[tokio::test]
async fn a_private_job_sends_only_the_pack_identity_and_the_language() {
    let (origin, mut seen) = site(Some(json!({"candidates": []}))).await;
    let fixture = fixture(Some(&origin));
    // Nothing is shared and an account is signed in: the lookup still signs nothing.
    fixture
        .wb
        .change_settings(|settings| {
            settings.auto_upload = false;
            settings.report_errors = false;
            settings.report_untranslatable = false;
        })
        .unwrap();
    *lock(&fixture.wb.0.local_account) = Some((
        serde_json::from_value(json!({"name": "alice"})).unwrap(),
        DesktopToken::new("loopback-fixture-token").unwrap(),
    ));
    let lookup = fixture
        .wb
        .existing_translation_at(fixture.pack.clone(), "ko_kr".into());
    assert_eq!(lookup.await, Ok(None));
    let request = seen.recv().await.unwrap();
    // A CurseForge id names the pack; its name, folder and loader stay home.
    assert_eq!(
        request.query(),
        [
            ("target_lang".into(), "ko_kr".into()),
            ("curseforge_id".into(), "1107203".into()),
            ("modpack_version".into(), "1.11.0".into()),
        ]
    );
    for private in ["authorization", "cookie", "x-moru-client"] {
        assert_eq!(request.header(private), None, "{private}");
    }
    let sent = format!("{} {:?}", request.target, request.headers);
    for private in ["alice", "fixture-token", "neoforge", "1.21.1"] {
        assert!(!sent.contains(private), "{private} in {sent}");
    }

    // Without a CurseForge id the launcher's name for the pack is asked instead.
    let modrinth = fixture.pack.with_file_name("bob-modrinth");
    fs::create_dir(&modrinth).unwrap();
    let index = json!({"formatVersion": 1, "game": "minecraft", "versionId": "v6.4.0",
        "name": "Fabulously Optimized", "files": [], "dependencies": {"minecraft": "1.21.1"}});
    fs::write(modrinth.join("modrinth.index.json"), index.to_string()).unwrap();
    let lookup = fixture.wb.existing_translation_at(modrinth, "ja_jp".into());
    assert_eq!(lookup.await, Ok(None));
    assert_eq!(
        seen.recv().await.unwrap().query(),
        [
            ("target_lang".into(), "ja_jp".into()),
            ("modpack_name".into(), "Fabulously Optimized".into()),
            ("modpack_version".into(), "6.4.0".into()),
        ]
    );
}

#[tokio::test]
async fn nothing_is_asked_when_the_lookup_is_off_or_nothing_identifies_the_pack() {
    let (origin, mut seen) = site(Some(json!({"candidates": []}))).await;
    let fixture = fixture(Some(&origin));
    fixture
        .wb
        .change_settings(|settings| settings.check_existing = false)
        .unwrap();
    let off = fixture
        .wb
        .existing_translation_at(fixture.pack.clone(), "ko_kr".into());
    assert_eq!(
        off.await,
        Err("Looking up moru.gg is turned off in settings.".into())
    );
    fixture
        .wb
        .change_settings(|settings| settings.check_existing = true)
        .unwrap();

    // A folder no launcher describes has no version to match.
    let bare = fixture.pack.with_file_name("bare");
    fs::create_dir(&bare).unwrap();
    let unknown = fixture.wb.existing_translation_at(bare, "ko_kr".into());
    assert_eq!(
        unknown.await,
        Err("The modpack's version is unknown, so nothing can be matched.".into())
    );
    assert!(seen.try_recv().is_err(), "the site was never asked");

    let offline = self::fixture(None);
    let lookup = offline
        .wb
        .existing_translation_at(offline.pack.clone(), "ko_kr".into());
    assert_eq!(lookup.await, Err("No web origin is configured.".into()));
}

#[tokio::test]
async fn the_renderer_asks_for_the_selected_pack_and_opens_only_its_page() {
    let (origin, _seen) = site(Some(json!({"candidates": [
        published("exact", "1.11.0", "https://moru.gg/ko/pack/exact"),
    ]})))
    .await;
    let fixture = fixture(Some(&origin));
    let folder = fixture.wb.select(fixture.pack.clone(), false).unwrap();
    let stale = fixture
        .wb
        .existing_translation("/somewhere/else".into(), "ko_kr".into());
    assert_eq!(stale.await, Err("The selected modpack changed.".into()));
    let found = fixture
        .wb
        .existing_translation(folder.clone(), "ko_kr".into())
        .await
        .unwrap()
        .unwrap();
    assert!(found.exact);

    for (pack, url) in [
        (
            "exact",
            "https://elsewhere.example/ko/pack/exact".to_owned(),
        ),
        ("other", found.url.clone()),
    ] {
        let refused = fixture.wb.open_existing(pack.into(), url);
        assert!(refused.await.is_err());
    }
    assert!(lock(&fixture.browser.0).is_empty());
    let opened = fixture.wb.open_existing(found.pack_id, found.url.clone());
    opened.await.unwrap();
    assert_eq!(
        lock(&fixture.browser.0).as_slice(),
        [Url::parse(&found.url).unwrap()]
    );

    fixture.wb.select(fixture.pack.clone(), true).unwrap();
    let tutorial = fixture.wb.existing_translation(folder, "ko_kr".into());
    assert_eq!(
        tutorial.await,
        Err("The tutorial pack is never looked up.".into())
    );
}
