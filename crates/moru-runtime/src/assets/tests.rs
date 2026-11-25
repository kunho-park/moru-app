use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use moru_core::glossary::TermOrigin;
use serde_json::{Map, Value, json};
use sha1_smol::Sha1;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::*;
use moru_core::glossary::GlossaryStore;

const OLD: &str = "1.20.1";
const LATEST: &str = "1.21.6";
const MANIFEST: &str = "/manifest.json";
const CLIENT: &str = "/client.jar";
const DE: &[u8] = br#"{"block.minecraft.stone":"Stein","block.minecraft.coal_block":"Kohleblock"}"#;
const FR: &[u8] =
    br#"{"block.minecraft.stone":"Roche","block.minecraft.coal_block":"Bloc de charbon"}"#;
const EN: &[u8] = br#"{"block.minecraft.stone":"Stone"}"#;
const TOK: &[u8] = br#"{"block.minecraft.stone":"kiwen"}"#;

struct Response {
    status: u16,
    body: Vec<u8>,
}

type Routes = HashMap<String, Response>;

struct Server {
    addr: SocketAddr,
    manifest: String,
    resources: String,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    fn fixture(change: impl FnOnce(&mut Routes)) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let mut routes = Routes::new();
        let old = release(
            &base,
            &mut routes,
            OLD,
            &[("de_de", DE), ("fr_fr", FR), ("en_us", EN)],
            false,
        );
        let latest = release(&base, &mut routes, LATEST, &[("tok", TOK)], true);
        ok(
            &mut routes,
            MANIFEST,
            bytes(json!({
                "latest": {"release": LATEST, "snapshot": "1.22-pre1"},
                "versions": [
                    {"id": "1.22-pre1", "type": "snapshot", "url": format!("{base}/unexpected.json"), "sha1": hash(b"")},
                    old,
                    latest,
                ],
            })),
        );
        change(&mut routes);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let log = Arc::clone(&seen);
        let stopped = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap().to_owned();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                let (status, body) = routes
                    .get(&path)
                    .map_or((404, &[][..]), |res| (res.status, res.body.as_slice()));
                log.lock().unwrap().push(path);
                // The client may close before reading a rejected body.
                if write!(
                    stream,
                    "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                )
                .is_ok()
                {
                    let _ = stream.write_all(body);
                }
            }
        });
        Self {
            addr,
            manifest: format!("{base}{MANIFEST}"),
            resources: format!("{base}/resources/"),
            seen,
            stop,
            worker: Some(worker),
        }
    }

    fn lookup(
        &self,
        data: &Path,
        pair: &LangPair,
        version: Option<&str>,
        offline: bool,
    ) -> Result<ResolvedVanilla, LookupError> {
        let remote = Mojang::fixture(&self.manifest, &self.resources);
        resolve_with(data, pair, version, offline, remote)
    }

    fn requests(&self) -> Vec<String> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        let _ = self.worker.take().unwrap().join();
    }
}

fn bytes(value: Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}

fn hash(bytes: &[u8]) -> String {
    Sha1::from(bytes).digest().to_string()
}

fn asset_path(hash: &str) -> String {
    format!("/resources/{}/{hash}", &hash[..2])
}

fn index_path(version: &str) -> String {
    format!("/index/{version}.json")
}

fn version_path(version: &str) -> String {
    format!("/versions/{version}.json")
}

fn ok(routes: &mut Routes, path: impl Into<String>, body: Vec<u8>) {
    routes.insert(path.into(), Response { status: 200, body });
}

fn release(
    base: &str,
    routes: &mut Routes,
    version: &str,
    locales: &[(&str, &[u8])],
    client: bool,
) -> Value {
    let mut objects = Map::new();
    for (locale, lang) in locales {
        let hash = hash(lang);
        ok(routes, asset_path(&hash), lang.to_vec());
        objects.insert(
            format!("minecraft/lang/{locale}.json"),
            json!({"hash": hash, "size": lang.len()}),
        );
    }
    let index_body = bytes(json!({"objects": objects}));
    let path = index_path(version);
    let index = json!({
        "url": format!("{base}{path}"), "sha1": hash(&index_body), "size": index_body.len(),
    });
    ok(routes, path, index_body);
    let mut details = json!({"id": version, "assetIndex": index});
    if client {
        let jar = english_jar();
        details["downloads"]["client"] = json!({
            "url": format!("{base}{CLIENT}"), "sha1": hash(&jar), "size": jar.len(),
        });
        ok(routes, CLIENT, jar);
    }
    let details = bytes(details);
    let path = version_path(version);
    let release = json!({
        "id": version, "type": "release", "url": format!("{base}{path}"), "sha1": hash(&details),
    });
    ok(routes, path, details);
    release
}

fn english_jar() -> Vec<u8> {
    let mut jar = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let deflate = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    jar.start_file("assets/minecraft/lang/en_us.json", deflate)
        .unwrap();
    jar.write_all(EN).unwrap();
    jar.start_file("README.txt", deflate).unwrap();
    jar.write_all(b"Not a language file").unwrap();
    jar.finish().unwrap().into_inner()
}

fn has_term(resolved: &ResolvedVanilla, source: &str, target: &str) -> bool {
    resolved.rules.iter().any(|rule| {
        rule.source == source && rule.target == target && rule.origin == TermOrigin::Vanilla
    })
}

#[test]
fn explicit_pair_fetches_and_reuses_only_exact_lang_files() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::fixture(|_| {});
    let de_fr = LangPair::new("de_de", "fr_fr");
    let resolved = server
        .lookup(data.path(), &de_fr, Some(OLD), false)
        .unwrap();
    assert_eq!(resolved.version, OLD);
    assert!(resolved.notice.is_none());
    assert!(has_term(&resolved, "Stein", "Roche"));
    assert_eq!(
        server.requests(),
        [
            MANIFEST.to_owned(),
            version_path(OLD),
            index_path(OLD),
            asset_path(&hash(DE)),
            asset_path(&hash(FR))
        ],
    );
    assert_eq!(
        fs::read(data.path().join("vanilla/1.20.1/de_de.json")).unwrap(),
        DE
    );
    assert_eq!(
        fs::read(data.path().join("vanilla/1.20.1/fr_fr.json")).unwrap(),
        FR
    );
    assert_eq!(
        server
            .lookup(data.path(), &de_fr, Some(OLD), false)
            .unwrap()
            .rules,
        resolved.rules
    );
    let reverse = server
        .lookup(
            data.path(),
            &LangPair::new("fr_fr", "de_de"),
            Some(OLD),
            true,
        )
        .unwrap();
    assert!(has_term(&reverse, "Roche", "Stein"));
    assert!(server.requests().is_empty());

    let indexed_english = server
        .lookup(
            data.path(),
            &LangPair::new("en_us", "fr_fr"),
            Some(OLD),
            false,
        )
        .unwrap();
    assert!(has_term(&indexed_english, "Stone", "Roche"));
    assert_eq!(
        server.requests(),
        [
            MANIFEST.to_owned(),
            version_path(OLD),
            index_path(OLD),
            asset_path(&hash(EN))
        ],
    );
}

#[test]
fn latest_stable_uses_client_english_and_caches_regionless_lang() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::fixture(|_| {});
    let pair = LangPair::new("en_us", "tok");
    let resolved = server.lookup(data.path(), &pair, None, false).unwrap();
    assert_eq!(resolved.version, LATEST);
    assert!(has_term(&resolved, "Stone", "kiwen"));
    assert_eq!(
        server.requests(),
        [
            MANIFEST.to_owned(),
            version_path(LATEST),
            index_path(LATEST),
            CLIENT.to_owned(),
            asset_path(&hash(TOK))
        ],
    );
    let version_dir = data.path().join("vanilla/1.21.6");
    assert_eq!(fs::read(version_dir.join("en_us.json")).unwrap(), EN);
    assert_eq!(fs::read(version_dir.join("tok.json")).unwrap(), TOK);
    assert_eq!(fs::read_dir(version_dir).unwrap().count(), 2);
    let cached = server.lookup(data.path(), &pair, None, false).unwrap();
    assert_eq!(cached.version, LATEST);
    assert_eq!(cached.rules, resolved.rules);
    assert_eq!(server.requests(), [MANIFEST]);
    let offline = server.lookup(data.path(), &pair, None, true).unwrap();
    assert_eq!(offline.rules, resolved.rules);
    assert!(
        offline
            .notice
            .unwrap()
            .contains("last known stable Minecraft release 1.21.6")
    );
    assert!(server.requests().is_empty());

    let unavailable = Server::fixture(|routes| routes.get_mut(MANIFEST).unwrap().status = 503);
    let previous = unavailable.lookup(data.path(), &pair, None, false).unwrap();
    assert_eq!(previous.rules, resolved.rules);
    let notice = previous.notice.unwrap();
    assert!(notice.contains("HTTP 503") && notice.contains(LATEST));
    assert_eq!(unavailable.requests(), [MANIFEST]);
}

#[test]
fn local_fallback_is_labeled_and_offline_does_not_make_requests() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::fixture(|_| {});
    let bundle_pair = LangPair::new("en_us", "ko_kr");
    let exact = server
        .lookup(
            data.path(),
            &bundle_pair,
            Some(vanilla::VANILLA_VERSION),
            false,
        )
        .unwrap();
    assert!(exact.notice.is_none());
    let fallback = server
        .lookup(data.path(), &bundle_pair, Some(OLD), true)
        .unwrap();
    assert_eq!(fallback.version, vanilla::VANILLA_VERSION);
    assert_eq!(fallback.rules, exact.rules);
    let notice = fallback.notice.unwrap();
    assert!(notice.contains("--offline"));
    assert!(notice.contains(OLD));
    assert!(notice.contains("bundled Minecraft 1.21.5"));
    let failed = server
        .lookup(
            data.path(),
            &LangPair::new("de_de", "fr_fr"),
            Some(OLD),
            true,
        )
        .unwrap_err();
    assert!(matches!(failed, LookupError::Unavailable(_)));
    assert!(failed.to_string().contains("de_de.json"));
    assert!(failed.to_string().contains("fr_fr.json"));
    assert!(server.requests().is_empty());
}

#[test]
fn missing_versions_and_exact_locales_do_not_download_other_assets() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::fixture(|_| {});
    let pair = LangPair::new("en_us", "de");
    let unknown = server
        .lookup(data.path(), &pair, Some("1.99"), false)
        .unwrap_err();
    assert!(unknown.to_string().contains("not in Mojang's manifest"));
    assert_eq!(server.requests(), [MANIFEST]);
    let missing = server.lookup(data.path(), &pair, None, false).unwrap_err();
    assert!(
        missing
            .to_string()
            .contains("no vanilla JSON for locale de ")
    );
    assert_eq!(
        server.requests(),
        [
            MANIFEST.to_owned(),
            version_path(LATEST),
            index_path(LATEST)
        ]
    );
    for version in ["../1.20.1", "a\\b", "a.", "CON"] {
        assert!(matches!(
            server.lookup(data.path(), &pair, Some(version), false),
            Err(LookupError::InvalidInput(_))
        ));
    }
    assert!(matches!(
        server.lookup(data.path(), &LangPair::new("../en_us", "tok"), None, false),
        Err(LookupError::InvalidInput(_)),
    ));
    assert!(server.requests().is_empty());
}

#[test]
fn verifies_the_metadata_asset_and_jar_hash_chain_before_caching() {
    for path in [
        version_path(LATEST),
        index_path(LATEST),
        CLIENT.to_owned(),
        asset_path(&hash(TOK)),
    ] {
        let data = tempfile::tempdir().unwrap();
        let server = Server::fixture(|routes| routes.get_mut(&path).unwrap().body[0] ^= 1);
        let pair = LangPair::new("en_us", "tok");
        let error = server.lookup(data.path(), &pair, None, false).unwrap_err();
        assert!(
            error.to_string().contains("SHA-1 does not match"),
            "{path}: {error}"
        );
        let cache = data.path().join("vanilla/1.21.6");
        assert!(!cache.join("tok.json").exists());
        assert_eq!(
            cache.join("en_us.json").exists(),
            path == asset_path(&hash(TOK))
        );
    }
}

#[test]
fn rejects_network_data_over_size_limits() {
    let data = tempfile::tempdir().unwrap();
    let oversized = Server::fixture(|routes| {
        routes.get_mut(MANIFEST).unwrap().body = vec![b' '; 2 * 1024 * 1024 + 1];
    });
    let pair = LangPair::new("de_de", "fr_fr");
    let error = oversized
        .lookup(data.path(), &pair, None, false)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("response exceeds the download limit")
    );
    assert_eq!(oversized.requests(), [MANIFEST]);

    let wrong_length = Server::fixture(|routes| {
        routes
            .get_mut(&asset_path(&hash(FR)))
            .unwrap()
            .body
            .push(b'\n');
    });
    let error = wrong_length
        .lookup(data.path(), &pair, Some(OLD), false)
        .unwrap_err();
    assert!(error.to_string().contains("response length does not match"));
    assert!(!data.path().join("vanilla/1.20.1/fr_fr.json").exists());
}

#[test]
fn resolved_vanilla_and_stored_origins_keep_precedence() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::fixture(|_| {});
    let pair = LangPair::new("de_de", "fr_fr");
    let rows = [
        TermRule::new("Stein", "Pierre", TermOrigin::Manual),
        TermRule::new("Kohleblock", "Stale coal", TermOrigin::Vanilla),
        TermRule::new("Kohleblock", "Community coal", TermOrigin::Community),
        TermRule::new("Zink", "Zinc", TermOrigin::Community),
        TermRule::new("Zink", "Mined zinc", TermOrigin::Extracted),
        TermRule::new("Kupfer", "Cuivre", TermOrigin::Extracted),
    ];
    GlossaryStore::new(data.path().join("glossaries"))
        .save(&pair, &rows)
        .unwrap();
    let (without, version) = crate::run_glossary(data.path(), &pair, Some(OLD), true).unwrap();
    assert!(version.is_none());
    assert_eq!(without.rules().len(), rows.len() - 1);
    server.lookup(data.path(), &pair, Some(OLD), false).unwrap();
    let (run, version) = crate::run_glossary(data.path(), &pair, Some(OLD), true).unwrap();
    assert_eq!(version.as_deref(), Some(OLD));
    assert!(run.rules().iter().all(|rule| rule.target != "Stale coal"));
    let terms = run.terms_for(
        &pair,
        [("block.test.all", "Stein, Kohleblock, Zink, Kupfer")],
    );
    let targets: Vec<_> = terms.iter().map(|term| term.target.as_str()).collect();
    assert_eq!(targets, ["Pierre", "Zinc", "Cuivre", "Bloc de charbon"]);
}

#[test]
fn cancellation_does_not_fall_back_or_commit_a_version_cache() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::fixture(|_| {});
    let stop = || !server.seen.lock().unwrap().is_empty();
    let mut remote = Mojang::fixture(&server.manifest, &server.resources);
    remote.stop = &stop;
    let result = resolve_with(
        data.path(),
        &LangPair::new("en_us", "ko_kr"),
        None,
        false,
        remote,
    );
    assert!(matches!(result, Err(LookupError::Stopped)));
    assert_eq!(server.requests(), [MANIFEST]);
    assert!(!data.path().join("vanilla").exists());
}
