//! Opt-in against the existing disposable dev instance, never production:
//! - Start the dedicated moru-web instance on `http://127.0.0.1:4194` with
//!   `MORU_DB_NAME=moru_smoke` and fake R2 on `http://127.0.0.1:59000`.
//! - From moru-app run:
//!   `MORU_DB_NAME=moru_smoke MORU_WEB_SMOKE_URL=http://127.0.0.1:4194 cargo test -p moru-web-client --test local_round_trip -- --ignored`
//!
//! This writes fixtures to the serving process's database. Setting
//! `MORU_DB_NAME` on the test alone does not configure a running server.

use std::path::Path;
use std::time::Duration;

use moru_core::archive::{NewMember, write_zip};
use moru_web_client::{
    AppReport, CancellationToken, CandidateLookup, CandidateState, CompatibleQuery,
    GlossaryProposalBatch, GlossaryTerm, Operation, PackFiles, PackMetadata, PackStats, PackUpload,
    PublicModel, RoleStats, StatsRole, StatsV2, StringStats, TermOrigin, WebClient, WebError,
};
use reqwest::{Client, Url, header::LOCATION};
use tempfile::tempdir;
use uuid::Uuid;

fn archive(path: &Path, member: &str, bytes: &[u8]) -> Vec<u8> {
    let zip = write_zip(&[NewMember {
        name: member,
        data: bytes,
        deflate: true,
    }])
    .unwrap();
    std::fs::write(path, &zip).unwrap();
    zip
}

async fn stored_bytes(http: &Client, base: &str, path: &str) -> Vec<u8> {
    let response = http
        .get(format!("{base}{path}"))
        .send()
        .await
        .unwrap_or_else(|_| panic!("failed to request the local artifact"));
    assert_eq!(response.status().as_u16(), 307);
    let location = response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Url::parse(value).ok())
        .expect("missing local storage redirect");
    assert!(
        location.scheme() == "http"
            && location.host_str() == Some("127.0.0.1")
            && location.port() == Some(59000)
            && location.username().is_empty()
            && location.password().is_none()
            && location.fragment().is_none(),
        "refusing a non-fake-R2 redirect"
    );
    let response = http
        .get(location)
        .send()
        .await
        .unwrap_or_else(|_| panic!("fake R2 could not serve the local artifact"));
    assert!(response.status().is_success());
    response
        .bytes()
        .await
        .unwrap_or_else(|_| panic!("failed to read fake R2 body"))
        .to_vec()
}

#[tokio::test]
#[ignore = "writes to an explicitly configured disposable moru_smoke database and fake R2"]
async fn publish_and_download_v8_artifacts() {
    assert!(
        std::env::var("MORU_DB_NAME").as_deref() == Ok("moru_smoke"),
        "run against the disposable moru_smoke instance"
    );
    let base = "http://127.0.0.1:4194";
    assert!(
        std::env::var("MORU_WEB_SMOKE_URL").as_deref() == Ok(base),
        "set MORU_WEB_SMOKE_URL=http://127.0.0.1:4194 for the dedicated smoke server",
    );
    let fake_r2 = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let client = WebClient::new(base, env!("CARGO_PKG_VERSION"), None).unwrap();
    let cancel = CancellationToken::new();
    let temp = tempdir().unwrap();
    let resource = temp.path().join("resource.zip");
    let overrides = temp.path().join("overrides.zip");
    let resource_bilingual = temp.path().join("resource-bilingual.zip");
    let overrides_bilingual = temp.path().join("overrides-bilingual.zip");
    let lock = temp.path().join("moru.lock");
    let plain = archive(
        &resource,
        "assets/fixture/lang/ja_jp.json",
        r#"{"block.fixture.cog":"歯車"}"#.as_bytes(),
    );
    let over = archive(
        &overrides,
        "config/fixture.json",
        r#"{"title":"歯車"}"#.as_bytes(),
    );
    let bilingual = archive(
        &resource_bilingual,
        "assets/fixture/lang/ja_jp.json",
        r#"{"block.fixture.cog":"歯車 (Zahnrad)"}"#.as_bytes(),
    );
    let over_bilingual = archive(
        &overrides_bilingual,
        "config/fixture.json",
        r#"{"title":"歯車 (Zahnrad)"}"#.as_bytes(),
    );
    let lock_bytes =
        br#"{"lockfileVersion":1,"moru":"smoke","source":"de_de","target":"ja_jp","files":{}}"#;
    std::fs::write(&lock, lock_bytes).unwrap();
    let installation = Uuid::new_v4();
    let name = format!("Rust Desktop Smoke {installation}");
    let model = PublicModel::new("claude-code/claude-fixture").unwrap();
    let pack = PackUpload {
        metadata: PackMetadata {
            modpack_name: name.clone(),
            source_lang: "de_de".to_owned(),
            target_lang: "ja_jp".to_owned(),
            modpack_version: Some("1.0.0".to_owned()),
            stats: PackStats {
                model: Some(model.clone()),
                ..PackStats::default()
            },
            stats_v2: Some(StatsV2 {
                roles: vec![RoleStats {
                    role: Some(StatsRole::Translate),
                    model: Some(model),
                    input_tokens: Some(25),
                    output_tokens: Some(10),
                    ..RoleStats::default()
                }],
                strings: Some(StringStats {
                    total: Some(2),
                    translated: Some(2),
                    coverage_percent: Some(100.0),
                    ..StringStats::default()
                }),
                ..StatsV2::default()
            }),
            ..PackMetadata::default()
        },
        files: PackFiles {
            resource_pack: Some(resource),
            overrides: Some(overrides),
            resource_pack_bilingual: Some(resource_bilingual),
            overrides_bilingual: Some(overrides_bilingual),
            moru_lock: Some(lock),
        },
    };
    let receipt = client.upload_pack(&pack, &cancel).await.unwrap();
    let mut candidates = client
        .compatible(
            &CompatibleQuery {
                target_lang: "ja_jp".to_owned(),
                modpack_name: Some(name),
                modpack_version: Some("1.0.0".to_owned()),
                ..CompatibleQuery::default()
            },
            &cancel,
        )
        .await
        .unwrap();
    let candidate = candidates
        .pop()
        .expect("published pack missing from compatible lookup");
    assert_eq!(candidate.pack_id, receipt.pack_id);
    assert_eq!(candidate.total_entries, Some(2));
    // Read before any download, which the lookup itself never counts.
    assert_eq!(
        (
            candidate.download_count,
            candidate.files,
            candidate.has_lock
        ),
        (Some(0), Some(2), Some(true))
    );
    let path = format!("/api/packs/{}", receipt.pack_id);
    for (suffix, bytes) in [
        ("download", plain.as_slice()),
        ("download?kind=overrides", over.as_slice()),
        ("download?variant=bilingual", bilingual.as_slice()),
        (
            "download?kind=overrides&variant=bilingual",
            over_bilingual.as_slice(),
        ),
        ("lock", lock_bytes.as_slice()),
    ] {
        assert_eq!(
            stored_bytes(&fake_r2, base, &format!("{path}/{suffix}")).await,
            bytes
        );
    }
    let report = AppReport::new(
        moru_web_client::ReportKind::Bug,
        format!("fixture:{installation}"),
        installation,
        env!("CARGO_PKG_VERSION").to_owned(),
        "Local transport smoke fixture".to_owned(),
    );
    let first = client.send_report(&report, &cancel).await.unwrap();
    let duplicate = client.send_report(&report, &cancel).await.unwrap();
    assert_eq!(first.report_id, duplicate.report_id);
    assert_eq!(duplicate.count, 2);
    let terms = client
        .submit_terms(
            &GlossaryProposalBatch {
                installation_id: installation,
                source_lang: Some("de_de".to_owned()),
                target_lang: "ja_jp".to_owned(),
                model: None,
                terms: vec![GlossaryTerm {
                    source: "Modular Raumschmiede".to_owned(),
                    target: "モジュラー宇宙鍛冶場".to_owned(),
                    key_scope: vec![],
                    origin: TermOrigin::Review,
                    evidence: None,
                }],
            },
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(terms.accepted, 1);
    // Contract v10: the term just proposed is a candidate, looked up in another spelling.
    let groups = client
        .glossary_candidates(
            &CandidateLookup {
                source_lang: Some("de_de".to_owned()),
                target_lang: "ja_jp".to_owned(),
                sources: vec!["modular raumschmiede".to_owned()],
            },
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].source, "modular raumschmiede");
    // Every run votes again; enough runs from separate installations settle it.
    assert!(matches!(
        groups[0].state,
        CandidateState::Contested | CandidateState::Settled
    ));
    assert_eq!(groups[0].candidates[0].target, "モジュラー宇宙鍛冶場");
    assert!(groups[0].candidates[0].leading);
    // Without a CurseForge key the server answers 503; with the local fake, its fixture.
    match client
        .curseforge_fingerprints(&[3_294_967_295], &cancel)
        .await
    {
        Ok(found) => assert!(
            found
                .iter()
                .all(|file| file.fingerprint == 3_294_967_295 && file.project_id > 0)
        ),
        Err(error) => assert_eq!(
            error,
            WebError::Http {
                operation: Operation::Fingerprints,
                status: 503,
                retry_after: None,
            }
        ),
    }
}
