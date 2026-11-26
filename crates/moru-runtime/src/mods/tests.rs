use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// Answers one request with `reply` and returns its JSON body.
async fn serve_once(listener: &TcpListener, status: &str, reply: Value) -> Value {
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .expect("a lookup request")
        .unwrap();
    let mut bytes = Vec::new();
    let head = loop {
        assert_ne!(socket.read_buf(&mut bytes).await.unwrap(), 0);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..head]).to_lowercase();
    assert!(headers.starts_with("post /api/curseforge/fingerprints "));
    let length: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map_or(0, |value| value.trim().parse().unwrap());
    while bytes.len() < head + length {
        assert_ne!(socket.read_buf(&mut bytes).await.unwrap(), 0);
    }
    let body = serde_json::to_vec(&reply).unwrap();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.unwrap();
    socket.write_all(&body).await.unwrap();
    socket.shutdown().await.unwrap();
    serde_json::from_slice(&bytes[head..]).unwrap()
}

fn file(fingerprint: u32, project_id: u32, versions: &[&str]) -> Value {
    json!({
        "fingerprint": fingerprint,
        "project_id": project_id,
        "file_id": project_id * 10,
        "file_name": format!("mod-{project_id}.jar"),
        "game_versions": versions,
    })
}

fn pack(root: &Path) {
    let mods = root.join("mods");
    fs::create_dir_all(&mods).unwrap();
    for name in ["named.jar", "found.jar", "unknown.jar", "twice.jar"] {
        fs::write(mods.join(name), format!("bytes of {name}")).unwrap();
    }
    fs::write(
        root.join("minecraftinstance.json"),
        json!({"installedAddons": [
            {"addonID": 7, "installedFile": {"id": 70, "fileNameOnDisk": "named.jar"}}
        ]})
        .to_string(),
    )
    .unwrap();
}

fn jars() -> Vec<String> {
    ["named.jar", "found.jar", "unknown.jar", "twice.jar"]
        .iter()
        .map(|name| format!("mods/{name}"))
        .collect()
}

fn fingerprint(root: &Path, name: &str) -> u32 {
    jar::curseforge_fingerprint(&root.join("mods").join(name)).unwrap()
}

#[tokio::test]
async fn launchers_come_first_and_answers_are_kept_by_fingerprint() {
    let pack_dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let root = pack_dir.path();
    pack(root);
    let (found, twice) = (
        fingerprint(root, "found.jar"),
        fingerprint(root, "twice.jar"),
    );
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let web = WebClient::new(&origin, "0.1.0", None).unwrap();
    let cancel = CancellationToken::new();
    let names = jars();
    let (identities, asked) = tokio::join!(
        identify(data.path(), root, &names, Some(&web), &cancel),
        serve_once(
            &listener,
            "200 OK",
            json!({"matches": [
                file(found, 20, &["1.20.1", "Forge", "1.20", "1.20.1", "Client"]),
                // The same bytes twice in one project still name it.
                json!({"fingerprint": found, "project_id": 20, "file_id": 150,
                       "file_name": "mod-20-first.jar", "game_versions": ["1.20.1", "Forge"]}),
                file(twice, 30, &["1.20.1"]),
                file(twice, 31, &["1.20.1"]),
            ]}),
        ),
    );
    // The launcher's jar is never hashed or asked about.
    let mut asked: Vec<u64> = asked["fingerprints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_u64().unwrap())
        .collect();
    asked.sort_unstable();
    let mut expected = vec![
        u64::from(found),
        u64::from(twice),
        u64::from(fingerprint(root, "unknown.jar")),
    ];
    expected.sort_unstable();
    assert_eq!(asked, expected);
    assert!(!identities.incomplete);
    assert_eq!(
        identities.found["mods/named.jar"],
        ModIdentity {
            project_id: 7,
            file_id: 70,
            game_versions: Vec::new(),
            file_name: None,
            source: IdentitySource::Instance,
        }
    );
    assert_eq!(
        identities.found["mods/found.jar"],
        ModIdentity {
            project_id: 20,
            file_id: 150,
            game_versions: vec!["1.20.1".to_owned()],
            file_name: Some("mod-20-first.jar".to_owned()),
            source: IdentitySource::Fingerprint,
        }
    );
    // Unknown bytes and bytes on two projects name nothing.
    assert_eq!(identities.found.len(), 2);

    // Without a client the kept answers still hold, and no jar is asked
    // about again, including the ones nobody knew.
    let again = identify(data.path(), root, &jars(), None, &cancel).await;
    assert_eq!(again.found, identities.found);
    assert!(!again.incomplete);

    // A changed jar is hashed again; its new bytes are not known yet.
    fs::write(root.join("mods/found.jar"), b"rebuilt").unwrap();
    let changed = identify(data.path(), root, &jars(), None, &cancel).await;
    assert!(changed.incomplete);
    assert!(!changed.found.contains_key("mods/found.jar"));
}

#[tokio::test]
async fn a_failed_lookup_keeps_launcher_records_and_remembers_nothing() {
    let pack_dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let root = pack_dir.path();
    pack(root);
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let web = WebClient::new(&origin, "0.1.0", None).unwrap();
    let cancel = CancellationToken::new();
    let names = jars();
    let (identities, _) = tokio::join!(
        identify(data.path(), root, &names, Some(&web), &cancel),
        serve_once(
            &listener,
            "503 Service Unavailable",
            json!({"error": "down"})
        ),
    );
    assert!(identities.incomplete);
    assert_eq!(
        identities.found.keys().collect::<Vec<_>>(),
        ["mods/named.jar"]
    );
    let cache = load(data.path());
    assert!(cache.files.is_empty());
    // Fingerprints are kept: the next lookup does not hash again.
    assert_eq!(cache.jars.len(), 3);
}

#[test]
fn only_release_versions_are_kept() {
    let listed: Vec<String> = [
        "1.20.1",
        "Forge",
        "1.20",
        "1.20.1",
        "Client",
        "1.20-Snapshot",
        "1",
    ]
    .iter()
    .map(|version| (*version).to_owned())
    .collect();
    assert_eq!(minecraft_versions(&listed), ["1.20.1", "1.20"]);
}
