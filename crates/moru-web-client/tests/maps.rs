//! Map patches and pack archives, against a local stand-in for moru.gg and
//! its object storage.

mod support;

use moru_web_client::{
    CancellationToken, DesktopToken, MapMatch, MapMetadata, MapQuery, MapUpload, Operation,
    PackArchive, PublicModel, Refusal, RefusalReason, WebClient, WebError,
};
use serde_json::json;
use support::{FIRST, Server, TOKEN, check_anonymous, slot};
use tempfile::tempdir;

const VERSION: &str = "0.2.3";
const PRINT: &str = "map1:0123456789abcdef";
const PATCH: &[u8] = b"\x1f\x8bthe rows of a map";

fn metadata() -> MapMetadata {
    MapMetadata {
        map_name: "Ruins of Ember".into(),
        minecraft_version: Some("1.20.1".into()),
        source_lang: "en_us".into(),
        target_lang: "ko_kr".into(),
        fingerprint: PRINT.into(),
        rows: 412,
        pictures: std::num::NonZeroUsize::new(3),
        model: Some(PublicModel::new("claude-code/haiku").unwrap()),
        cost_usd: Some(0.42),
        ..MapMetadata::default()
    }
}

fn upload(dir: &std::path::Path, bytes: &[u8]) -> MapUpload {
    let patch = dir.join("ruins.moru-map");
    std::fs::write(&patch, bytes).unwrap();
    MapUpload {
        metadata: metadata(),
        patch,
    }
}

#[tokio::test]
async fn a_patch_goes_up_on_its_own_and_says_what_map_text_it_is_for() {
    let (api, object) = (Server::bind().await, Server::bind().await);
    let client = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let temp = tempdir().unwrap();
    let map = upload(temp.path(), PATCH);
    let cancel = CancellationToken::new();
    let server = async {
        let slots = api.request().await;
        check_anonymous(&slots);
        assert_eq!(slots.target, "/api/upload-url");
        let files = slots.content()["files"].clone();
        assert_eq!(files.as_array().unwrap().len(), 1);
        assert_eq!(files[0]["kind"], "map_patch");
        assert_eq!(files[0]["size"], PATCH.len());
        let grant = slot(&object.origin(), FIRST, "map_patch", None);
        let key = grant["object_key"].clone();
        slots.reply("200 OK", json!({"uploads": [grant]})).await;
        let put = object.request().await;
        assert_eq!(put.header("content-type"), Some("application/gzip"));
        assert_eq!(put.body, PATCH);
        put.reply_raw("200 OK", &[], b"").await;
        let registration = api.request().await;
        check_anonymous(&registration);
        assert_eq!(registration.target, "/api/maps");
        assert_eq!(
            registration.content(),
            json!({
                "map_name": "Ruins of Ember", "minecraft_version": "1.20.1",
                "source_lang": "en_us", "target_lang": "ko_kr", "fingerprint": PRINT,
                "rows": 412, "pictures": 3, "model": "anthropic/haiku", "cost_usd": 0.42,
                "files": [{"kind": "map_patch", "object_key": key}],
            })
        );
        registration
            .reply(
                "201 Created",
                json!({"translation_id": "t1", "map_slug": "ruins", "url": "https://moru.gg/ko/map/ruins"}),
            )
            .await;
    };
    let (receipt, ()) = tokio::join!(client.upload_map(&map, &cancel), server);
    assert_eq!(receipt.unwrap().translation_id, "t1");
}

#[tokio::test]
async fn a_site_from_before_maps_is_told_apart_from_a_refusal() {
    let api = Server::bind().await;
    let client = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let temp = tempdir().unwrap();
    let map = upload(temp.path(), PATCH);
    let cancel = CancellationToken::new();
    for (error, expected) in [
        (
            "unknown file kind: map_patch",
            WebError::NotOffered(Operation::RegisterMap),
        ),
        (
            "files must be an array",
            WebError::Http {
                operation: Operation::UploadSlots,
                status: 400,
                retry_after: None,
            },
        ),
    ] {
        let server = async {
            let slots = api.request().await;
            slots
                .reply("400 Bad Request", json!({ "error": error }))
                .await;
        };
        let (result, ()) = tokio::join!(client.upload_map(&map, &cancel), server);
        assert_eq!(result, Err(expected));
    }
    // Only what moru wrote goes up.
    let other = upload(temp.path(), b"PK\x03\x04 a world");
    assert!(matches!(
        client.upload_map(&other, &cancel).await,
        Err(WebError::InvalidInput(_))
    ));
    api.assert_idle().await;
}

#[tokio::test]
async fn a_file_the_site_does_not_take_is_named() {
    let (api, object) = (Server::bind().await, Server::bind().await);
    let client = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let temp = tempdir().unwrap();
    let map = upload(temp.path(), PATCH);
    let cancel = CancellationToken::new();
    let named = |reason, file: &str| {
        let file = file.to_owned();
        WebError::Refused(Refusal { reason, file })
    };
    for (body, expected) in [
        (
            json!({"error": "map_patch contains a program or a mod: mods/create.jar",
                "refused": {"kind": "map_patch", "reason": "program", "path": "mods/create.jar\n"}}),
            named(RefusalReason::Program, "mods/create.jar"),
        ),
        (
            json!({"error": "map_patch is not a gzip file",
                "refused": {"kind": "map_patch", "reason": "format", "path": null}}),
            named(RefusalReason::Format, "map_patch"),
        ),
        (
            json!({"error": "?", "refused": {"kind": "map_patch", "reason": "haunted", "path": "a"}}),
            named(RefusalReason::Other, "a"),
        ),
        (
            json!({"error": "map_name is required"}),
            WebError::Http {
                operation: Operation::RegisterMap,
                status: 400,
                retry_after: None,
            },
        ),
    ] {
        let server = async {
            let slots = api.request().await;
            let grant = slot(&object.origin(), FIRST, "map_patch", None);
            slots.reply("200 OK", json!({"uploads": [grant]})).await;
            object.request().await.reply_raw("200 OK", &[], b"").await;
            api.request().await.reply("400 Bad Request", body).await;
        };
        let (result, ()) = tokio::join!(client.upload_map(&map, &cancel), server);
        assert_eq!(result, Err(expected));
    }
    let shown = named(RefusalReason::Program, "mods/create.jar").to_string();
    assert_eq!(shown, "refused-program: mods/create.jar");
}

#[tokio::test]
async fn a_map_is_looked_up_by_its_text_and_its_patch_comes_from_storage() {
    let (site, storage) = (Server::bind().await, Server::bind().await);
    let client = WebClient::new(
        &site.origin(),
        VERSION,
        Some(DesktopToken::new(TOKEN).unwrap()),
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let query = MapQuery {
        target_lang: "ko_kr".into(),
        fingerprint: Some(PRINT.into()),
        name: Some("Ruins of Ember".into()),
        ..MapQuery::default()
    };
    let server = async {
        let lookup = site.request().await;
        assert_eq!(
            lookup.target,
            "/api/maps/lookup?target_lang=ko_kr&fingerprint=map1%3A0123456789abcdef&name=Ruins+of+Ember"
        );
        assert!(lookup.header("authorization").is_none());
        lookup
            .reply(
                "200 OK",
                json!({"candidates": [{
                    "translation_id": "t1", "map_name": "Ruins of Ember", "map_slug": "ruins",
                    "url": "https://moru.gg/ko/map/ruins", "match": "fingerprint", "version": null,
                    "minecraft_version": "1.20.1", "fingerprint": PRINT, "source_lang": "en_us",
                    "target_lang": "ko_kr", "model": null, "rows": null, "author": null,
                    "download_count": 3, "updated_at": "2026-12-01T00:00:00Z",
                    "download_url": "https://moru.gg/api/maps/t1/download?type=patch"
                }]}),
            )
            .await;
        let download = site.request().await;
        assert_eq!(download.target, "/api/maps/t1/download?type=patch");
        let object = format!("{}/fake-r2/p?X-Amz-Signature=x", storage.origin());
        download
            .reply_raw("307 Temporary Redirect", &[("Location", &object)], b"")
            .await;
        let stored = storage.request().await;
        assert!(stored.header("authorization").is_none());
        assert!(stored.header("x-moru-client").is_none());
        stored.reply_raw("200 OK", &[], PATCH).await;
    };
    let client = async {
        let found = client.map_patches(&query, &cancel).await.unwrap();
        assert_eq!(found[0].matched, MapMatch::Fingerprint);
        client.map_patch(&found[0].translation_id, &cancel).await
    };
    let (patch, ()) = tokio::join!(client, server);
    assert_eq!(patch.unwrap().as_deref(), Some(PATCH));
}

#[tokio::test]
async fn a_packs_archive_is_written_out_and_a_missing_one_is_none() {
    let (site, storage) = (Server::bind().await, Server::bind().await);
    let client = WebClient::new(&site.origin(), VERSION, None).unwrap();
    let cancel = CancellationToken::new();
    let body = vec![7u8; 200_000];
    let server = async {
        let download = site.request().await;
        assert_eq!(
            download.target,
            "/api/packs/pack-1/download?kind=resource_pack"
        );
        let object = format!("{}/fake-r2/rp.zip?X-Amz-Signature=x", storage.origin());
        download
            .reply_raw("307 Temporary Redirect", &[("Location", &object)], b"")
            .await;
        storage
            .request()
            .await
            .reply_raw("200 OK", &[], &body)
            .await;
        let missing = site.request().await;
        assert_eq!(missing.target, "/api/packs/pack-1/download?kind=overrides");
        missing
            .reply("404 Not Found", json!({"error": "no such file"}))
            .await;
    };
    let client = async {
        let mut out = Vec::new();
        let size = client
            .pack_archive("pack-1", PackArchive::ResourcePack, &mut out, &cancel)
            .await
            .unwrap();
        assert_eq!((size, &out), (Some(body.len() as u64), &body));
        let mut none = Vec::new();
        assert_eq!(
            client
                .pack_archive("pack-1", PackArchive::Overrides, &mut none, &cancel)
                .await,
            Ok(None)
        );
    };
    tokio::join!(client, server);
}
