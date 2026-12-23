mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use moru_web_client::{
    AppReport, CancellationToken, CandidateGroup, CandidateLookup, CandidateState, CandidateText,
    CompatibleQuery, DesktopToken, FingerprintMatch, GlossaryProposalBatch, GlossaryTerm,
    ModBatchMetadata, ModBatchUpload, ModFiles, ModUpload, Operation, PackFiles, PackMetadata,
    PackStats, PackUpload, ProposalRejection, PublicModel, ReportKind, ReportMod, ReportStatus,
    RoleStats, StatsRole, StatsV2, TermOrigin, Untranslatable, WebClient, WebError,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use support::{
    FIRST, SECOND, Server, TOKEN, check_anonymous, check_token, make_zip, profile, slot,
};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use uuid::Uuid;

const VERSION: &str = "0.2.3";

fn metadata() -> PackMetadata {
    PackMetadata {
        modpack_name: "Test pack".to_owned(),
        modpack_version: Some("2.0.0".to_owned()),
        source_lang: "be_latn".to_owned(),
        target_lang: "bar".to_owned(),
        ..PackMetadata::default()
    }
}

fn authenticated(server: &Server) -> WebClient {
    WebClient::new(
        &server.origin(),
        VERSION,
        Some(DesktopToken::new(TOKEN).unwrap()),
    )
    .unwrap()
}

fn sha(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    hex
}

#[tokio::test]
async fn complete_pack_uses_v8_kinds_sizes_and_public_stats() {
    let api = Server::bind().await;
    let object = Server::bind().await;
    let client = authenticated(&api);
    let temp = tempdir().unwrap();
    let mut expected = BTreeMap::new();
    let mut archive = |kind: &'static str, sample: &[u8]| {
        let path = temp.path().join(format!("{kind}.zip"));
        expected.insert(kind, make_zip(&path, sample));
        Some(path)
    };
    let mut files = PackFiles {
        resource_pack: archive("resource_pack", &vec![b'x'; 140_000]),
        overrides: archive("overrides", b"overrides"),
        resource_pack_bilingual: archive("resource_pack_bilingual", b"plain and source"),
        overrides_bilingual: archive("overrides_bilingual", b"override and source"),
        moru_lock: None,
    };
    let lock_path = temp.path().join("moru.lock");
    let lock = br#"{"lockfileVersion":1,"files":{}}"#.to_vec();
    std::fs::write(&lock_path, &lock).unwrap();
    files.moru_lock = Some(lock_path);
    expected.insert("moru_lock", lock);
    let public_model = PublicModel::new("openai-codex/gpt-test").unwrap();
    let pack = PackUpload {
        metadata: PackMetadata {
            stats: PackStats {
                total_entries: Some(42),
                model: Some(public_model.clone()),
                ..PackStats::default()
            },
            stats_v2: Some(StatsV2 {
                roles: vec![RoleStats {
                    role: Some(StatsRole::Translate),
                    model: Some(public_model),
                    input_tokens: Some(9),
                    ..RoleStats::default()
                }],
                ..StatsV2::default()
            }),
            description: Some("Local debug /home/fixture-person/logs/example".to_owned()),
            ..metadata()
        },
        files,
    };
    let cancel = CancellationToken::new();
    let server = async {
        let request = api.request().await;
        assert_eq!(
            (request.method.as_str(), request.target.as_str()),
            ("POST", "/api/upload-url")
        );
        check_token(&request, TOKEN);
        let request_body = request.content();
        let files = request_body["files"].as_array().unwrap();
        assert_eq!(files.len(), 5);
        let mut grants = Vec::new();
        let mut to_put = BTreeMap::new();
        for file in files.iter().rev() {
            let kind = file["kind"].as_str().unwrap();
            let bytes = &expected[kind];
            assert_eq!(file["size"], bytes.len());
            assert_eq!(file["sha256"], sha(bytes));
            assert!(file.get("group").is_none());
            let grant = slot(&object.origin(), FIRST, kind, None);
            let key = grant["object_key"].as_str().unwrap().to_owned();
            assert!(
                to_put
                    .insert(format!("/fake-r2/{key}"), (kind, key))
                    .is_none()
            );
            grants.push(grant);
        }
        request.reply("200 OK", json!({"uploads": grants})).await;
        let mut uploaded = BTreeMap::new();
        for _ in 0..5 {
            let put = object.request().await;
            assert_eq!(put.method, "PUT");
            assert!(put.header("authorization").is_none());
            assert!(put.header("x-moru-client").is_none());
            let (pathname, query) = put.target.split_once('?').unwrap();
            assert_eq!(query, "X-Amz-Signature=not-a-real-signature");
            let (kind, key) = to_put.remove(pathname).unwrap();
            assert_eq!(put.body, expected[kind]);
            assert_eq!(
                put.header("content-length")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap(),
                expected[kind].len()
            );
            let mime = if kind == "moru_lock" {
                "application/json"
            } else {
                "application/zip"
            };
            assert_eq!(put.header("content-type"), Some(mime));
            uploaded.insert(kind, key);
            put.reply_raw("200 OK", &[], b"").await;
        }
        let registration = api.request().await;
        check_token(&registration, TOKEN);
        assert_eq!(registration.target, "/api/translations");
        let body = registration.content();
        assert_eq!(body["engine_version"], VERSION);
        assert_eq!(body["source_lang"], "be_latn");
        assert_eq!(body["target_lang"], "bar");
        assert_eq!(body["stats"]["model"], "openai/gpt-test");
        assert_eq!(body["stats_v2"]["engine_version"], VERSION);
        assert_eq!(body["stats_v2"]["source_lang"], "be_latn");
        assert_eq!(body["stats_v2"]["target_lang"], "bar");
        assert_eq!(
            body["stats_v2"]["roles"][0],
            json!({"role":"translate","maker":"openai","model":"openai/gpt-test","input_tokens":9,"cost_usd":null})
        );
        let text = str::from_utf8(&registration.body).unwrap();
        assert!(
            !text.contains("openai-codex")
                && !text.contains("fixture-person")
                && !text.contains(TOKEN)
        );
        assert_eq!(body["files"].as_array().unwrap().len(), 5);
        for record in body["files"].as_array().unwrap() {
            let kind = record["kind"].as_str().unwrap();
            assert_eq!(record["size"], expected[kind].len());
            assert_eq!(record["object_key"], uploaded[kind]);
            assert!(record.get("sha256").is_none());
        }
        registration.reply("201 Created", json!({"pack_id":"pack-all","url":"https://moru.gg/ko/pack/pack-all","project_kind":"modpack"})).await;
    };
    let (result, ()) = tokio::join!(client.upload_pack(&pack, &cancel), server);
    assert_eq!(result.unwrap().pack_id, "pack-all");
}

#[tokio::test]
async fn v7_lock_rejection_preserves_all_archives_and_registers_once() {
    let api = Server::bind().await;
    let object = Server::bind().await;
    let web = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let temp = tempdir().unwrap();
    let mut expected = BTreeMap::new();
    let mut archive = |kind: &'static str| {
        let path = temp.path().join(format!("{kind}.zip"));
        expected.insert(kind, make_zip(&path, kind.as_bytes()));
        Some(path)
    };
    let lock = temp.path().join("moru.lock");
    std::fs::write(&lock, b"{}").unwrap();
    let pack = PackUpload {
        metadata: PackMetadata {
            source_lang: "ja_jp".into(),
            target_lang: "ko_kr".into(),
            stats_v2: Some(StatsV2::default()),
            ..metadata()
        },
        files: PackFiles {
            resource_pack: archive("resource_pack"),
            overrides: archive("overrides"),
            resource_pack_bilingual: archive("resource_pack_bilingual"),
            overrides_bilingual: archive("overrides_bilingual"),
            moru_lock: Some(lock),
        },
    };
    let server =
        async {
            let first = api.request().await;
            check_anonymous(&first);
            assert_eq!(first.target, "/api/upload-url");
            let first_body = first.content();
            assert_eq!(first_body["files"].as_array().unwrap().len(), 5);
            assert_eq!(first_body["files"][4]["kind"], "moru_lock");
            first
                .reply(
                    "400 Bad Request",
                    json!({"error": "unknown file kind: moru_lock"}),
                )
                .await;

            let legacy = api.request().await;
            check_anonymous(&legacy);
            assert_eq!(legacy.target, "/api/upload-url");
            let legacy_body = legacy.content();
            let files = legacy_body["files"].as_array().unwrap();
            assert_eq!(files.len(), 4);
            let mut grants = Vec::with_capacity(4);
            let mut uploads = BTreeMap::new();
            let mut registered = BTreeMap::new();
            for file in files {
                let kind = file["kind"].as_str().unwrap();
                assert_eq!(file["sha256"], sha(&expected[kind]));
                let grant = slot(&object.origin(), SECOND, kind, None);
                let key = grant["object_key"].as_str().unwrap();
                assert!(uploads.insert(format!("/fake-r2/{key}"), kind).is_none());
                registered.insert(kind, key.to_owned());
                grants.push(grant);
            }
            legacy.reply("200 OK", json!({"uploads": grants})).await;
            for _ in 0..4 {
                let put = object.request().await;
                assert_eq!(put.method, "PUT");
                assert!(put.header("authorization").is_none());
                assert!(put.header("x-moru-client").is_none());
                let (path, _) = put.target.split_once('?').unwrap();
                let kind = uploads.remove(path).unwrap();
                assert_eq!(put.body, expected[kind]);
                put.reply_raw("200 OK", &[], b"").await;
            }
            let registration = api.request().await;
            check_anonymous(&registration);
            assert_eq!(registration.target, "/api/translations");
            let body = registration.content();
            assert_eq!(body["source_lang"], "ja_jp");
            assert_eq!(body["target_lang"], "ko_kr");
            assert!(body.get("stats_v2").is_none());
            assert_eq!(body["files"].as_array().unwrap().len(), 4);
            for file in body["files"].as_array().unwrap() {
                let kind = file["kind"].as_str().unwrap();
                assert_eq!(file["object_key"], registered.remove(kind).unwrap());
                assert!(file.get("size").is_none());
            }
            registration.reply("201 Created", json!({
            "pack_id": "legacy-pack", "url": format!("{}/ko/pack/legacy-pack", api.origin())
        })).await;
            tokio::join!(api.assert_idle(), object.assert_idle());
        };
    let cancel = CancellationToken::new();
    let (result, _) = tokio::join!(web.upload_pack(&pack, &cancel), server);
    assert_eq!(result.unwrap().pack_id, "legacy-pack");
}

#[tokio::test]
async fn v7_retry_does_not_ignore_other_failures_or_mislabel_languages() {
    let api = Server::bind().await;
    let web = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let temp = tempdir().unwrap();
    let path = temp.path().join("resource.zip");
    make_zip(&path, b"resource");
    let lock = temp.path().join("moru.lock");
    std::fs::write(&lock, b"{}").unwrap();
    let mut pack = PackUpload {
        metadata: PackMetadata {
            source_lang: "en_us".into(),
            target_lang: "ko_kr".into(),
            ..metadata()
        },
        files: PackFiles {
            resource_pack: Some(path),
            moru_lock: Some(lock),
            ..PackFiles::default()
        },
    };
    let cancel = CancellationToken::new();
    let reject = |status, reason| {
        let api = &api;
        async move {
            let request = api.request().await;
            assert_eq!(request.target, "/api/upload-url");
            request.reply(status, json!({"error": reason})).await;
            api.assert_idle().await;
        }
    };
    let (result, ()) = tokio::join!(
        web.upload_pack(&pack, &cancel),
        reject("400 Bad Request", "invalid size for moru_lock"),
    );
    assert!(matches!(
        result,
        Err(WebError::Http {
            operation: Operation::UploadSlots,
            status: 400,
            ..
        })
    ));
    let (result, ()) = tokio::join!(
        web.upload_pack(&pack, &cancel),
        reject("500 Internal Server Error", "unknown file kind: moru_lock"),
    );
    assert!(matches!(
        result,
        Err(WebError::Http {
            operation: Operation::UploadSlots,
            status: 500,
            ..
        })
    ));
    for (source, target) in [("be_latn", "ko_kr"), ("en_us", "bar")] {
        pack.metadata.source_lang = source.into();
        pack.metadata.target_lang = target.into();
        let (result, ()) = tokio::join!(
            web.upload_pack(&pack, &cancel),
            reject("400 Bad Request", "unknown file kind: moru_lock"),
        );
        assert_eq!(
            result.unwrap_err(),
            WebError::InvalidInput("the site does not yet support publishing this language pair"),
        );
    }
}

#[tokio::test]
async fn filters_missing_slots_and_empty_zip_without_dropping_a_real_archive() {
    let api = Server::bind().await;
    let object = Server::bind().await;
    let web = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let temp = tempdir().unwrap();
    let resource = temp.path().join("resource.ZIP");
    let empty_file = temp.path().join("empty.zip");
    let empty_zip = temp.path().join("zero-members.zip");
    let missing = temp.path().join("missing.zip");
    make_zip(&resource, b"resource");
    std::fs::write(&empty_file, b"").unwrap();
    std::fs::write(&empty_zip, moru_core::archive::write_zip(&[]).unwrap()).unwrap();
    let mut pack = PackUpload {
        metadata: metadata(),
        files: PackFiles {
            resource_pack: Some(resource),
            overrides: Some(empty_file),
            resource_pack_bilingual: Some(empty_zip),
            overrides_bilingual: Some(missing),
            moru_lock: Some(temp.path().join("missing.lock")),
        },
    };
    let cancel = CancellationToken::new();
    let server = async {
        let request = api.request().await;
        check_anonymous(&request);
        let files = request.content()["files"].as_array().unwrap().clone();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["kind"], "resource_pack");
        request
            .reply(
                "200 OK",
                json!({"uploads":[slot(&object.origin(), FIRST, "resource_pack", None)]}),
            )
            .await;
        object.request().await.reply_raw("200 OK", &[], b"").await;
        let register = api.request().await;
        check_anonymous(&register);
        assert_eq!(register.content()["files"].as_array().unwrap().len(), 1);
        register
            .reply(
                "201 Created",
                json!({"pack_id":"only-resource", "url":"https://moru.gg/p"}),
            )
            .await;
    };
    let (result, ()) = tokio::join!(web.upload_pack(&pack, &cancel), server);
    assert_eq!(result.unwrap().pack_id, "only-resource");
    pack.files.resource_pack = None;
    let lock = temp.path().join("real.lock");
    std::fs::write(&lock, b"{}").unwrap();
    pack.files.moru_lock = Some(lock);
    assert_eq!(
        web.upload_pack(&pack, &cancel).await.unwrap_err(),
        WebError::NoArtifacts
    );
    api.assert_idle().await;
}

#[tokio::test]
async fn invalid_or_missing_grants_do_not_put_or_register() {
    let api = Server::bind().await;
    let object = Server::bind().await;
    let web = authenticated(&api);
    let temp = tempdir().unwrap();
    let path = temp.path().join("resource.zip");
    make_zip(&path, b"resource");
    let pack = PackUpload {
        metadata: metadata(),
        files: PackFiles {
            resource_pack: Some(path),
            ..PackFiles::default()
        },
    };
    let cancel = CancellationToken::new();
    let mut unsafe_url = slot("http://not-loopback.invalid", FIRST, "resource_pack", None);
    let query_secret = "fixture-secret-query";
    unsafe_url["url"] = json!(format!(
        "http://not-loopback.invalid/path?signature={query_secret}"
    ));
    for uploads in [
        json!([]),
        json!([unsafe_url]),
        json!([slot(&object.origin(), FIRST, "overrides", None)]),
    ] {
        let server = async {
            let request = api.request().await;
            assert_eq!(request.target, "/api/upload-url");
            request.reply("200 OK", json!({ "uploads": uploads })).await;
            tokio::join!(api.assert_idle(), object.assert_idle());
        };
        let (result, ()) = tokio::join!(web.upload_pack(&pack, &cancel), server);
        let error = result.unwrap_err();
        assert!(matches!(
            error,
            WebError::Protocol {
                operation: Operation::UploadSlots,
                ..
            }
        ));
        assert!(!format!("{error:?}").contains(query_secret));
    }
}

#[tokio::test]
async fn a_same_size_edit_after_hashing_aborts_publication() {
    let api = Server::bind().await;
    let object = Server::bind().await;
    let web = authenticated(&api);
    let temp = tempdir().unwrap();
    let path = temp.path().join("resource.zip");
    let before = make_zip(&path, b"first");
    let pack = PackUpload {
        metadata: metadata(),
        files: PackFiles {
            resource_pack: Some(path.clone()),
            ..PackFiles::default()
        },
    };
    let cancel = CancellationToken::new();
    let server = async {
        let request = api.request().await;
        let body = request.content();
        assert_eq!(body["files"][0]["sha256"], sha(&before));
        let after = make_zip(&path, b"other");
        assert_eq!(before.len(), after.len());
        request
            .reply(
                "200 OK",
                json!({
                    "uploads": [slot(&object.origin(), FIRST, "resource_pack", None)]
                }),
            )
            .await;
        api.assert_idle().await;
    };
    let (result, ()) = tokio::join!(web.upload_pack(&pack, &cancel), server);
    assert_eq!(result.unwrap_err(), WebError::ArtifactChanged);
}

fn module(id: u32, plain: Option<PathBuf>, bilingual: Option<PathBuf>) -> ModUpload {
    ModUpload {
        curseforge_id: id,
        curseforge_file_id: Some(733),
        name: Some(format!("Mod {id}")),
        version: Some("6.1.2".to_owned()),
        game_versions: vec!["1.21.4".to_owned()],
        loader: Some("neoforge".to_owned()),
        stats: PackStats::default(),
        files: ModFiles {
            resource_pack: plain,
            resource_pack_bilingual: bilingual,
        },
    }
}

fn mod_batch(mods: Vec<ModUpload>) -> ModBatchUpload {
    ModBatchUpload {
        metadata: ModBatchMetadata {
            modpack_curseforge_id: Some(642),
            modpack_name: "Test modpack".to_owned(),
            modpack_version: Some("2.0.0".to_owned()),
            source_lang: "lzh".to_owned(),
            target_lang: "en_us".to_owned(),
            ..ModBatchMetadata::default()
        },
        mods,
    }
}

#[tokio::test]
async fn grouped_slots_correlate_by_group_and_kind_before_batch_registration() {
    let api = Server::bind().await;
    let object = Server::bind().await;
    let web = authenticated(&api);
    let temp = tempdir().unwrap();
    let a = temp.path().join("a.zip");
    let a_bilingual = temp.path().join("a-bilingual.zip");
    let b = temp.path().join("b.zip");
    let a_zip = make_zip(&a, b"first");
    let a_bilingual_zip = make_zip(&a_bilingual, b"first and original");
    let b_zip = make_zip(&b, b"second");
    let batch = mod_batch(vec![
        module(11, Some(a), Some(a_bilingual)),
        module(0, Some(temp.path().join("no-output.zip")), None),
        module(12, Some(b), None),
    ]);
    let cancel = CancellationToken::new();
    let server = async {
        let request = api.request().await;
        check_token(&request, TOKEN);
        assert_eq!(request.target, "/api/upload-url");
        let body = request.content();
        assert_eq!(
            body["files"],
            json!([
                {"kind":"resource_pack", "group":"1", "size":a_zip.len(), "sha256":sha(&a_zip)},
                {"kind":"resource_pack_bilingual", "group":"1", "size":a_bilingual_zip.len(), "sha256":sha(&a_bilingual_zip)},
                {"kind":"resource_pack", "group":"2", "size":b_zip.len(), "sha256":sha(&b_zip)},
            ])
        );
        let grants = [
            slot(&object.origin(), SECOND, "resource_pack", Some("2")),
            slot(
                &object.origin(),
                FIRST,
                "resource_pack_bilingual",
                Some("1"),
            ),
            slot(&object.origin(), FIRST, "resource_pack", Some("1")),
        ];
        request.reply("200 OK", json!({"uploads": grants})).await;
        let mut uploads = BTreeMap::from([
            (format!("translations/{FIRST}/resource_pack.zip"), a_zip),
            (
                format!("translations/{FIRST}/resource_pack_bilingual.zip"),
                a_bilingual_zip,
            ),
            (format!("translations/{SECOND}/resource_pack.zip"), b_zip),
        ]);
        for _ in 0..3 {
            let put = object.request().await;
            assert!(put.header("authorization").is_none());
            let key = put
                .target
                .strip_prefix("/fake-r2/")
                .unwrap()
                .split_once('?')
                .unwrap()
                .0;
            assert_eq!(put.body, uploads.remove(key).unwrap());
            put.reply_raw("200 OK", &[], b"").await;
        }
        let register = api.request().await;
        check_token(&register, TOKEN);
        assert_eq!(register.target, "/api/translations/batch");
        let body = register.content();
        let mods = body["mods"].as_array().unwrap();
        assert_eq!(body["source_lang"], "lzh");
        assert_eq!(body["target_lang"], "en_us");
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0]["curseforge_id"], 11);
        assert_eq!(mods[1]["curseforge_id"], 12);
        assert_eq!(
            mods[0]["files"][0],
            json!({"kind":"resource_pack", "object_key":grants[2]["object_key"]})
        );
        assert_eq!(mods[0]["files"][1]["object_key"], grants[1]["object_key"]);
        assert_eq!(mods[1]["files"][0]["object_key"], grants[0]["object_key"]);
        register.reply("201 Created", json!({
            "packs": [{"curseforge_id":11, "pack_id":"mod-11", "url":"https://moru.gg/mod-11"}],
            "failed": [{"curseforge_id":12, "error":"server declined this release"}],
        })).await;
    };
    let (result, ()) = tokio::join!(web.upload_mod_batch(&batch, &cancel), server);
    let result = result.unwrap();
    assert_eq!(result.packs[0].pack_id, "mod-11");
    assert_eq!(result.failed[0].curseforge_id, 12);
}

#[tokio::test]
async fn a_failed_or_redirected_put_never_registers_the_batch() {
    let api = Server::bind().await;
    let object = Server::bind().await;
    let redirect = Server::bind().await;
    let web = authenticated(&api);
    let temp = tempdir().unwrap();
    let a = temp.path().join("a.zip");
    let b = temp.path().join("b.zip");
    make_zip(&a, b"some bytes");
    make_zip(&b, b"some more bytes");
    let batch = mod_batch(vec![module(11, Some(a), None), module(12, Some(b), None)]);
    let cancel = CancellationToken::new();
    for (status, code) in [
        ("503 Service Unavailable", 503),
        ("307 Temporary Redirect", 307),
    ] {
        let server = async {
            api.request()
                .await
                .reply(
                    "200 OK",
                    json!({ "uploads": [
                        slot(&object.origin(), FIRST, "resource_pack", Some("1")),
                        slot(&object.origin(), SECOND, "resource_pack", Some("2")),
                    ]}),
                )
                .await;
            let ok = object.request().await;
            ok.reply_raw("200 OK", &[], b"").await;
            let fail = object.request().await;
            fail.reply_raw(
                status,
                &[("Location", &redirect.origin())],
                b"sensitive object diagnostic",
            )
            .await;
            tokio::join!(api.assert_idle(), redirect.assert_idle());
        };
        let (result, ()) = tokio::join!(web.upload_mod_batch(&batch, &cancel), server);
        assert_eq!(
            result.err().unwrap(),
            WebError::Http {
                operation: Operation::PutArtifact,
                status: code,
                retry_after: None,
            }
        );
    }
    let anonymous = web.with_token(None);
    assert_eq!(
        anonymous
            .upload_mod_batch(&batch, &cancel)
            .await
            .err()
            .unwrap(),
        WebError::AuthenticationRequired
    );
    api.assert_idle().await;
}

#[tokio::test]
async fn lookup_reports_terms_and_me_use_the_contract_shapes() {
    let api = Server::bind().await;
    let anonymous = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let web = authenticated(&api);
    let query = CompatibleQuery {
        target_lang: "tok".to_owned(),
        modpack_name: Some("모루 & test".to_owned()),
        ..CompatibleQuery::default()
    };
    let mut report = AppReport::new(
        ReportKind::Bug,
        format!("bug:{}", sha(b"fixed fingerprint")),
        Uuid::new_v4(),
        VERSION.to_owned(),
        "Failed at /home/fixture-person/modpacks/foo.txt; caller fixture@example.invalid"
            .to_owned(),
    );
    report.stack = Some("at C:\\Users\\FixturePerson\\pack; token=fixture-hidden-text".to_owned());
    report.model = Some(PublicModel::new("claude-code/claude-test").unwrap());
    let proposal = GlossaryProposalBatch {
        installation_id: report.installation_id,
        source_lang: Some("de_de".to_owned()),
        target_lang: "ja_jp".to_owned(),
        model: Some(PublicModel::new("gemini-cli/gemini-test").unwrap()),
        terms: vec![
            GlossaryTerm {
                source: "Ofen".to_owned(),
                target: "かまど".to_owned(),
                key_scope: vec![],
                origin: TermOrigin::Model,
                evidence: None,
            },
            GlossaryTerm {
                source: "Glas".to_owned(),
                target: "Glass".to_owned(),
                key_scope: vec![],
                origin: TermOrigin::Review,
                evidence: None,
            },
        ],
    };
    let cancel = CancellationToken::new();
    let caller = async {
        let found = web.compatible(&query, &cancel).await.unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].categories.is_none());
        assert!(found[0].total_entries.is_none());
        // A v8 server sends none of the v9 facts.
        assert_eq!(
            (found[0].download_count, found[0].files, found[0].has_lock),
            (None, None, None)
        );
        let sent = anonymous.send_report(&report, &cancel).await.unwrap();
        assert_eq!(sent.status, ReportStatus::New);
        let duplicate = anonymous.send_report(&report, &cancel).await.unwrap();
        assert_eq!(duplicate.count, 2);
        let terms = web.submit_terms(&proposal, &cancel).await.unwrap();
        assert_eq!(terms.accepted, 1);
        assert_eq!(terms.results[1].error, Some(ProposalRejection::WrongScript));
        assert_eq!(web.me(&cancel).await.unwrap().name, "Verified name");
        let limit = web.compatible(&query, &cancel).await.unwrap_err();
        assert_eq!(
            limit,
            WebError::Http {
                operation: Operation::Compatible,
                status: 429,
                retry_after: Some(Duration::from_secs(15))
            }
        );
        assert!(!format!("{limit:?} {limit}").contains("fixture-message-secret"));
    };
    let server = async {
        let lookup = api.request().await;
        let (path, q) = lookup.target.split_once('?').unwrap();
        assert_eq!(
            (lookup.method.as_str(), path),
            ("GET", "/api/translations/compatible")
        );
        assert!(lookup.header("authorization").is_none());
        let pairs: BTreeMap<_, _> = form_urlencoded::parse(q.as_bytes()).collect();
        assert_eq!(pairs.get("modpack_name").unwrap(), "모루 & test");
        assert_eq!(pairs.get("target_lang").unwrap(), "tok");
        lookup.reply("200 OK", json!({"candidates":[{
            "pack_id":"published", "modpack_version":"2.0.0", "total_entries":null, "categories":null,
            "url":"https://moru.gg/published", "download_url":"https://moru.gg/download",
        }]})).await;
        for (status, count) in [("201 Created", 1), ("200 OK", 2)] {
            let submit = api.request().await;
            check_anonymous(&submit);
            assert_eq!(submit.target, "/api/reports");
            assert_eq!(submit.header("content-type"), Some("application/json"));
            let raw = str::from_utf8(&submit.body).unwrap();
            for private in [
                "fixture-person",
                "fixture@example.invalid",
                "FixturePerson",
                "fixture-hidden-text",
                "claude-code",
            ] {
                assert!(!raw.contains(private));
            }
            assert_eq!(submit.content()["fingerprint"], report.fingerprint);
            assert_eq!(submit.content()["model"], "anthropic/claude-test");
            submit
                .reply(
                    status,
                    json!({"report_id":"report-1", "status":"new", "count":count}),
                )
                .await;
        }
        let terms = api.request().await;
        check_token(&terms, TOKEN);
        assert_eq!(terms.target, "/api/glossary/proposals");
        assert_eq!(terms.content()["model"], "google/gemini-test");
        terms.reply("200 OK", json!({"accepted":1,"results":[{"status":"created","term_id":"term-1","settled":false},{"status":"rejected","error":"wrong_script"}]})).await;
        let me = api.request().await;
        check_token(&me, TOKEN);
        assert_eq!((me.method.as_str(), me.target.as_str()), ("GET", "/api/me"));
        me.reply("200 OK", profile()).await;
        api.request()
            .await
            .reply_raw(
                "429 Too Many Requests",
                &[("Retry-After", "15")],
                b"fixture-message-secret",
            )
            .await;
    };
    tokio::join!(caller, server);
}

#[tokio::test]
async fn a_v9_lookup_reads_downloads_files_and_the_lock() {
    let api = Server::bind().await;
    let web = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let query = CompatibleQuery {
        target_lang: "ko_kr".to_owned(),
        curseforge_id: Some(1_107_203),
        modpack_version: Some("1.11.0".to_owned()),
        ..CompatibleQuery::default()
    };
    let cancel = CancellationToken::new();
    let server = async {
        let lookup = api.request().await;
        lookup.reply("200 OK", json!({"candidates":[{
            "pack_id":"published", "modpack_version":"1.11.0", "total_entries":12, "categories":null,
            "url":"https://moru.gg/ko/pack/published", "download_url":"https://moru.gg/api/packs/published/download",
            "download_count":1234, "files":2, "has_lock":true,
        }]})).await;
    };
    let (found, ()) = tokio::join!(web.compatible(&query, &cancel), server);
    let found = found.unwrap();
    assert_eq!(
        (found[0].download_count, found[0].files, found[0].has_lock),
        (Some(1234), Some(2), Some(true))
    );
}

#[tokio::test]
async fn v10_candidates_fingerprints_and_the_mod_id_use_the_contract_shapes() {
    let api = Server::bind().await;
    let anonymous = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let web = authenticated(&api);
    let lookup = CandidateLookup {
        source_lang: None,
        target_lang: "ko_kr".to_owned(),
        sources: vec!["Wither".to_owned(), "Cogwheel".to_owned()],
    };
    let mut report = AppReport::new(
        ReportKind::Untranslatable,
        "hardcoded:create:6.0.4".to_owned(),
        Uuid::new_v4(),
        VERSION.to_owned(),
        "12 strings are baked into the mod's code".to_owned(),
    );
    report.r#mod = Some(ReportMod {
        id: Some("create".to_owned()),
        version: Some("6.0.4".to_owned()),
        curseforge_id: Some(328_085),
    });
    report.untranslatable = Some(Untranslatable {
        hardcoded: Some(12),
        ..Untranslatable::default()
    });
    let cancel = CancellationToken::new();
    let caller = async {
        let groups = anonymous
            .glossary_candidates(&lookup, &cancel)
            .await
            .unwrap();
        assert_eq!(
            groups,
            [
                CandidateGroup {
                    source: "Wither".to_owned(),
                    key_scope: vec!["effect.*".to_owned()],
                    state: CandidateState::Vanilla,
                    candidates: vec![CandidateText {
                        target: "시듦".to_owned(),
                        contributors: 0,
                        leading: true,
                    }],
                },
                CandidateGroup {
                    source: "Cogwheel".to_owned(),
                    key_scope: vec![],
                    state: CandidateState::Contested,
                    candidates: vec![
                        CandidateText {
                            target: "톱니바퀴".to_owned(),
                            contributors: 2,
                            leading: true,
                        },
                        CandidateText {
                            target: "코그휠".to_owned(),
                            contributors: 1,
                            leading: false,
                        },
                    ],
                },
                CandidateGroup {
                    source: "Cogwheel".to_owned(),
                    key_scope: vec!["block.*".to_owned()],
                    state: CandidateState::Unknown,
                    candidates: vec![],
                },
            ]
        );
        let found = web
            .curseforge_fingerprints(&[3_294_967_295, 17], &cancel)
            .await
            .unwrap();
        assert_eq!(
            found,
            [FingerprintMatch {
                fingerprint: 3_294_967_295,
                project_id: 328_085,
                file_id: 5_838_779,
                file_name: "create-1.20.1-6.0.4.jar".to_owned(),
                game_versions: vec!["1.20.1".to_owned(), "Forge".to_owned()],
            }]
        );
        let down = web.curseforge_fingerprints(&[17], &cancel).await;
        assert_eq!(
            down.unwrap_err(),
            WebError::Http {
                operation: Operation::Fingerprints,
                status: 503,
                retry_after: None
            }
        );
        let stray = web.curseforge_fingerprints(&[17], &cancel).await;
        assert_eq!(
            stray.unwrap_err(),
            WebError::Protocol {
                operation: Operation::Fingerprints,
                reason: "a match for a fingerprint that was not requested"
            }
        );
        let sent = anonymous.send_report(&report, &cancel).await.unwrap();
        assert_eq!(sent.status, ReportStatus::New);
    };
    let server = async {
        let candidates = api.request().await;
        check_anonymous(&candidates);
        assert_eq!(
            (candidates.method.as_str(), candidates.target.as_str()),
            ("POST", "/api/glossary/candidates")
        );
        // An absent source_lang is en_us on the server, as for proposals.
        assert_eq!(
            candidates.content(),
            json!({"target_lang":"ko_kr","sources":["Wither","Cogwheel"]})
        );
        candidates.reply("200 OK", json!({"groups":[
            {"source":"Wither","key_scope":["effect.*"],"state":"vanilla",
             "candidates":[{"target":"시듦","contributors":0,"leading":true}]},
            {"source":"Cogwheel","key_scope":[],"state":"contested","candidates":[
                {"target":"톱니바퀴","contributors":2,"leading":true},
                {"target":"코그휠","contributors":1,"leading":false}]},
            {"source":"Cogwheel","key_scope":["block.*"],"state":"a_later_state","candidates":[]},
        ]})).await;
        let fingerprints = api.request().await;
        check_token(&fingerprints, TOKEN);
        assert_eq!(fingerprints.target, "/api/curseforge/fingerprints");
        assert_eq!(
            fingerprints.content(),
            json!({"fingerprints":[3_294_967_295_u32, 17]})
        );
        fingerprints
            .reply(
                "200 OK",
                json!({"matches":[{
                    "fingerprint":3_294_967_295_u32, "project_id":328_085, "file_id":5_838_779,
                    "file_name":"create-1.20.1-6.0.4.jar", "game_versions":["1.20.1","Forge"],
                }]}),
            )
            .await;
        api.request()
            .await
            .reply(
                "503 Service Unavailable",
                json!({"error":"CurseForge unavailable"}),
            )
            .await;
        api.request().await.reply("200 OK", json!({"matches":[{
            "fingerprint":18, "project_id":1, "file_id":2, "file_name":"other.jar", "game_versions":[],
        }]})).await;
        let submit = api.request().await;
        check_anonymous(&submit);
        assert_eq!(
            submit.content()["mod"],
            json!({"id":"create","version":"6.0.4","curseforge_id":328_085})
        );
        assert_eq!(submit.content()["untranslatable"], json!({"hardcoded":12}));
        submit
            .reply(
                "201 Created",
                json!({"report_id":"report-1", "status":"new", "count":1}),
            )
            .await;
    };
    tokio::join!(caller, server);
}

#[tokio::test]
async fn v10_lookups_refuse_input_the_server_would_reject_without_a_request() {
    let api = Server::bind().await;
    let web = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let cancel = CancellationToken::new();
    let lookup = |source_lang: Option<&str>, sources: Vec<String>| CandidateLookup {
        source_lang: source_lang.map(str::to_owned),
        target_lang: "ko_kr".to_owned(),
        sources,
    };
    for bad in [
        lookup(None, vec![]),
        lookup(None, vec!["Cog".to_owned(); 201]),
        lookup(None, vec!["   ".to_owned()]),
        lookup(None, vec!["가".repeat(65)]),
        lookup(Some("ko_kr"), vec!["Cog".to_owned()]),
        lookup(Some("English"), vec!["Cog".to_owned()]),
    ] {
        assert!(matches!(
            web.glossary_candidates(&bad, &cancel).await,
            Err(WebError::InvalidInput(_))
        ));
    }
    for bad in [vec![], vec![7; 1001]] {
        assert!(matches!(
            web.curseforge_fingerprints(&bad, &cancel).await,
            Err(WebError::InvalidInput(_))
        ));
    }
    let mut report = AppReport::new(
        ReportKind::Untranslatable,
        "hardcoded:create:6.0.4".to_owned(),
        Uuid::new_v4(),
        VERSION.to_owned(),
        "fixture".to_owned(),
    );
    report.r#mod = Some(ReportMod {
        curseforge_id: Some(0),
        ..ReportMod::default()
    });
    assert!(matches!(
        web.send_report(&report, &cancel).await,
        Err(WebError::InvalidInput(_))
    ));
    api.assert_idle().await;
}

#[tokio::test]
async fn cancelling_an_inflight_api_request_drops_the_connection() {
    let api = Server::bind().await;
    let web = authenticated(&api);
    let query = CompatibleQuery {
        target_lang: "ko_kr".to_owned(),
        curseforge_id: Some(456),
        ..CompatibleQuery::default()
    };
    let cancel = CancellationToken::new();
    let server = async {
        let request = api.request().await;
        cancel.cancel();
        request.await_disconnect().await;
    };
    let (result, ()) = tokio::join!(web.compatible(&query, &cancel), server);
    assert_eq!(result.unwrap_err(), WebError::Cancelled);
}

fn callback_port(url: &reqwest::Url) -> u16 {
    assert_eq!(url.path(), "/auth/desktop-login");
    url.query_pairs()
        .find(|(key, _)| key == "port")
        .unwrap()
        .1
        .parse()
        .unwrap()
}

async fn callback(port: u16, host: &str, target: &str) -> String {
    timeout(Duration::from_secs(3), async {
        let mut stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        stream
            .write_all(
                format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).await.unwrap();
        text
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn desktop_login_ignores_invalid_callbacks_and_verifies_the_account() {
    let api = Server::bind().await;
    let web = authenticated(&api);
    let login = web.start_login().await.unwrap();
    let port = callback_port(login.url());
    assert_eq!(port, login.callback_port());
    let host = format!("127.0.0.1:{port}");
    let cancel = CancellationToken::new();
    let browser = async {
        let favicon = callback(port, &host, "/favicon.ico").await;
        assert!(favicon.starts_with("HTTP/1.1 404"));
        assert!(!favicon.contains("<script>"));
        assert!(
            callback(port, "evil.invalid", "/callback?token=bogus")
                .await
                .starts_with("HTTP/1.1 400")
        );
        assert!(
            callback(port, &host, "/callback?token=bad&token=duplicate")
                .await
                .starts_with("HTTP/1.1 400")
        );
        let invalid = callback(port, &host, "/callback?token=bogus").await;
        assert!(invalid.starts_with("HTTP/1.1 403"));
        assert!(invalid.contains("history.replaceState"));
        assert!(!invalid.contains("id=verified"));
        let reply = callback(
            port,
            &host,
            "/callback?token=callback-fixture-token&name=Do+not+trust+me",
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 200"));
        assert!(
            reply.contains("Referrer-Policy: no-referrer")
                && reply.contains("Cache-Control: no-store")
        );
        assert!(reply.contains("id=verified"));
        assert!(reply.contains("모루 앱으로 돌아가 로그인을 마쳐 주세요"));
        assert!(reply.contains("history.replaceState"));
        assert!(reply.contains("window.close()"));
        assert!(!reply.contains("callback-fixture-token") && !reply.contains("Do not trust me"));
    };
    let server = async {
        let bad = api.request().await;
        check_token(&bad, "bogus");
        assert_eq!(bad.target, "/api/me");
        bad.reply("401 Unauthorized", json!({"error":"Unauthorized"}))
            .await;
        let good = api.request().await;
        check_token(&good, "callback-fixture-token");
        assert_eq!(good.target, "/api/me");
        good.reply("200 OK", profile()).await;
    };
    let (result, (), ()) = tokio::join!(login.wait(&cancel), browser, server);
    let account = result.unwrap();
    assert_eq!(account.profile.name, "Verified name");
    assert!(account.token.expose_secret() == "callback-fixture-token");
    assert!(!format!("{:?}", account.token).contains("callback-fixture-token"));
    assert!(
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn desktop_login_timeout_and_cancellation_close_the_listener() {
    let api = Server::bind().await;
    let web = WebClient::new(&api.origin(), VERSION, None).unwrap();
    let login = web.start_login().await.unwrap();
    let port = callback_port(login.url());
    let cancel = CancellationToken::new();
    let result = login.wait_for(Duration::from_millis(20), &cancel).await;
    assert_eq!(
        result.err().unwrap(),
        WebError::Timeout(Operation::DesktopLogin)
    );
    assert!(
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .is_err()
    );
    let login = web.start_login().await.unwrap();
    let port = callback_port(login.url());
    cancel.cancel();
    assert_eq!(
        login.wait(&cancel).await.err().unwrap(),
        WebError::Cancelled
    );
    assert!(
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cancelling_a_callback_during_verification_returns_a_sanitized_cancel_page() {
    let api = Server::bind().await;
    let web = authenticated(&api);
    let login = web.start_login().await.unwrap();
    let port = login.callback_port();
    let host = format!("127.0.0.1:{port}");
    let cancel = CancellationToken::new();
    let browser = callback(
        port,
        &host,
        "/callback?token=cancelled-fixture&name=Ignored",
    );
    let server = async {
        let request = api.request().await;
        check_token(&request, "cancelled-fixture");
        assert_eq!(
            (request.method.as_str(), request.target.as_str()),
            ("GET", "/api/me")
        );
        cancel.cancel();
        request.await_disconnect().await;
    };
    let (result, response, ()) = tokio::join!(login.wait(&cancel), browser, server);
    assert_eq!(result.err().unwrap(), WebError::Cancelled);
    assert!(response.starts_with("HTTP/1.1 410"));
    assert!(response.contains("이 창은 닫아도 돼요"));
    assert!(response.contains("history.replaceState"));
    assert!(!response.contains("id=verified"));
    assert!(!response.contains("cancelled-fixture") && !response.contains("Ignored"));
    assert!(
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .is_err()
    );
}

#[test]
fn url_and_token_inputs_do_not_accept_ambiguous_destinations() {
    for value in [
        "http://example.invalid",
        "http://localhost.example.invalid",
        "http://0.0.0.0:4180",
        "https://u:p@moru.gg",
        "https://moru.gg/#private",
        "https://moru.gg/?secret=1",
        "https://moru.gg/subpath",
    ] {
        assert!(matches!(
            WebClient::new(value, VERSION, None),
            Err(WebError::InvalidInput(_))
        ));
    }
    for value in [
        "https://moru.gg",
        "http://localhost:4180",
        "http://127.0.0.1:5180",
        "http://[::1]:4180",
    ] {
        assert!(WebClient::new(value, VERSION, None).is_ok());
    }
    for value in ["", "Bearer fixture", "bad\r\ntoken", "bad?token"] {
        assert!(DesktopToken::new(value).is_err());
    }
    assert_eq!(
        PublicModel::new("codex@gpt-6").unwrap().as_str(),
        "openai/gpt-6"
    );
    assert_eq!(
        PublicModel::new("openrouter/deepseek/ds:free")
            .unwrap()
            .as_str(),
        "deepseek/ds"
    );
    assert_eq!(
        PublicModel::new("ollama/local-private-runtime-tag")
            .unwrap()
            .as_str(),
        "open/local"
    );
    // A server of the person's own, and a file on their computer.
    assert!(PublicModel::new("custom/llama-of-kim").is_err());
    assert!(PublicModel::new("custom//home/kim/llama.gguf").is_err());
    assert!(PublicModel::new("https://name:secret@example.invalid/model").is_err());
    assert!(PublicModel::new("openai/sk-fixture00000000000000").is_err());
}
