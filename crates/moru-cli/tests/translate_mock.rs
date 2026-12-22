//! `moru translate --mock`: a job that runs out of quota pauses with its
//! progress kept, `--resume` finishes it without asking twice, and the
//! export writes a lock beside its pack whose entries name the model.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use moru_core::archive::{NewMember, write_zip};
use moru_core::lock::{Lock, Origin};
use serde_json::{Value, json};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../moru-core/tests/fixtures/modpack")
        .canonicalize()
        .unwrap()
}

fn moru_output(args: &[&str]) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "moru {args:?} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn moru(args: &[&str]) -> Value {
    serde_json::from_slice(&moru_output(args)).unwrap()
}

#[test]
fn a_quota_pause_resumes_into_a_locked_export() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let out = dir.path().join("out");
    let broke = dir.path().join("broke.json");
    // The jar's batch hits the plan's limit; everything else echoes.
    fs::write(
        &broke,
        r#"{"turns": [{"match": "item.testmod.copper_wand", "error": {"status": 429, "message": "You have hit your usage limit. Try again in 180 min."}}], "then": "echo"}"#,
    )
    .unwrap();
    let echo = dir.path().join("echo.json");
    fs::write(&echo, r#"{"then": "echo"}"#).unwrap();
    let modpack = fixture();
    let common = |script: &Path| {
        vec![
            "--mock".to_owned(),
            script.to_string_lossy().into_owned(),
            "--data-dir".to_owned(),
            data.to_string_lossy().into_owned(),
            "--out".to_owned(),
            out.to_string_lossy().into_owned(),
            "--max-concurrent".to_owned(),
            "1".to_owned(),
        ]
    };

    let mut first = vec![
        "translate".to_owned(),
        modpack.to_string_lossy().into_owned(),
        "--target".to_owned(),
        "ko_kr".to_owned(),
        "--model".to_owned(),
        "anthropic/claude-sonnet-4-5".to_owned(),
    ];
    first.extend(common(&broke));
    let mut args: Vec<&str> = first.iter().map(String::as_str).collect();
    args.push("--json");
    let output = moru_output(&args);
    let mut stream: Vec<Value> = serde_json::Deserializer::from_slice(&output)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    let paused = stream.pop().unwrap();
    let refusal = stream
        .iter()
        .find(|e| e["event"] == "batch_finished" && e["reason"] == "quota")
        .expect("the refused worker returned an error, not an empty success");
    assert_eq!(refusal["status"], "error");
    let request = stream
        .iter()
        .find(|e| e["event"] == "batch_started" && e["request_id"] == refusal["request_id"])
        .unwrap();
    assert!(request["file"].as_str().unwrap().contains(".jar!"));
    assert!(request["samples"][0]["source"].is_string());
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["pause"]["reason"], "quota");
    assert!(paused["pause"]["resume_at_ms"].as_u64().is_some());
    assert!(paused["stats"]["pending_entries"].as_u64().unwrap() > 0);
    assert_eq!(paused["unsupported_files"], serde_json::json!([]));
    let job = paused["job"].as_str().unwrap().to_owned();

    let mut second = vec!["translate".to_owned(), "--resume".to_owned(), job.clone()];
    second.extend(common(&echo));
    let args: Vec<&str> = second.iter().map(String::as_str).collect();
    let done = moru(&args);
    assert_eq!(done["job"], job.as_str());
    assert_eq!(done["state"], "completed");
    assert_eq!(done["stats"]["pending_entries"], 0);
    assert_eq!(done["stats"]["failed_entries"], 0);

    let lock_path = done["export"]["lock"].as_str().unwrap();
    assert_eq!(Path::new(lock_path), out.join("moru.lock"));
    assert!(!out.join("resourcepack/moru.lock").exists());
    let lock = Lock::read(Path::new(lock_path)).unwrap();
    let entries: Vec<_> = lock
        .files()
        .values()
        .flat_map(|f| f.entries().values())
        .collect();
    assert!(!entries.is_empty());
    assert!(entries.iter().all(|entry| entry.origin() == Origin::Model));
    assert!(entries.iter().all(|entry| entry.model().is_some()));
    let wand = lock
        .files()
        .values()
        .find_map(|f| f.entries().get("item.testmod.copper_wand"))
        .unwrap();
    assert_eq!(wand.translation(), "ko_kr: Copper Wand");

    let scoped_pair = moru(&[
        "tm",
        "stats",
        "--data-dir",
        data.to_str().unwrap(),
        "--json",
    ]);
    assert!(scoped_pair["by_pair"]["en_us→ko_kr"].as_u64().unwrap() > 0);

    // A new job over the same pack: the memory answers every entry the last
    // one finished, so a model that fails every call is never reached.
    let never = dir.path().join("never.json");
    fs::write(&never, r#"{"then": "fail"}"#).unwrap();
    let mut third = first[..6].to_vec();
    third.extend(common(&never));
    let args: Vec<&str> = third.iter().map(String::as_str).collect();
    let remembered = moru(&args);
    assert_ne!(remembered["job"], job.as_str());
    assert_eq!(remembered["state"], "completed");
    assert_eq!(remembered["stats"]["failed_entries"], 0);
    assert_eq!(remembered["usage"]["calls"], 0);
    assert_eq!(
        remembered["stats"]["tm_hits"],
        done["stats"]["translated_entries"]
    );
    let lock = Lock::read(Path::new(remembered["export"]["lock"].as_str().unwrap())).unwrap();
    assert!(
        lock.files()
            .values()
            .flat_map(|f| f.entries().values())
            .all(|entry| entry.origin() == Origin::Tm)
    );
    let mut other = third.clone();
    other[3] = "ja_jp".to_owned();
    let pos = other.iter().position(|s| s == "--mock").unwrap() + 1;
    other[pos] = echo.to_string_lossy().into_owned();
    let other = moru(&other.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(other["stats"]["tm_hits"], 0);
    assert!(other["usage"]["calls"].as_u64().unwrap() > 0);
}

#[test]
fn unusable_server_members_are_never_requested_and_lang_still_exports() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let pack = dir.path().join("pack");
    let mods = pack.join("mods");
    fs::create_dir_all(&mods).unwrap();
    let jar = |name: &str, files: &[(&str, &str)]| {
        let members: Vec<_> = files
            .iter()
            .map(|&(name, text)| NewMember {
                name,
                data: text.as_bytes(),
                deflate: false,
            })
            .collect();
        fs::write(mods.join(name), write_zip(&members).unwrap()).unwrap();
    };
    let lang = "assets/trail/lang/en_us.json";
    let unknown = "data/trail/advancement/unique.json";
    let duplicate = "data/trail/advancement/duplicate.json";
    let legacy_duplicate = "data/trail/advancements/duplicate.json";
    jar(
        "alpha.jar",
        &[
            (lang, r#"{"item.trail.token":"Trail Token"}"#),
            (
                unknown,
                r#"{"display":{"title":"Unique unversioned advancement"}}"#,
            ),
            (
                duplicate,
                r#"{"display":{"title":"First conflicting advancement"}}"#,
            ),
            (
                "pack.mcmeta",
                r#"{"pack":{"pack_format":34,"description":"Client resources"}}"#,
            ),
        ],
    );
    jar(
        "beta.jar",
        &[(
            duplicate,
            r#"{"display":{"title":"Second conflicting advancement"}}"#,
        )],
    );
    // Even a member with no text owns the same ID as the other two.
    jar("gamma.jar", &[(legacy_duplicate, r#"{"criteria":{}}"#)]);

    let script = dir.path().join("script.json");
    for version in [None, Some("1.21.1")] {
        let mut forbidden = vec![
            "First conflicting advancement",
            "Second conflicting advancement",
        ];
        if version.is_none() {
            forbidden.push("Unique unversioned advancement");
        }
        let turns: Vec<_> = forbidden
            .into_iter()
            .map(|text| {
                json!({
                    "match": text,
                    "error": {"status": 402, "message": "Payment Required: unexpected server request"}
                })
            })
            .collect();
        fs::write(&script, json!({"turns": turns, "then": "echo"}).to_string()).unwrap();
        let mut args = vec![
            "translate",
            pack.to_str().unwrap(),
            "--target",
            "ko_kr",
            "--model",
            "anthropic/claude-sonnet-4-5",
            "--no-tm",
            "--mock",
            script.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
        ];
        if let Some(version) = version {
            args.extend(["--minecraft-version", version]);
        }
        let done = moru(&args);
        assert_eq!(done["state"], "completed", "{done}");
        assert_eq!(
            done["stats"]["total_entries"],
            if version.is_some() { 2 } else { 1 }
        );
        assert_eq!(done["stats"]["failed_entries"], 0);
        let mut unsupported: Vec<_> = done["unsupported_files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap())
            .collect();
        unsupported.sort_unstable();
        let mut expected = vec![
            "mods/alpha.jar!/data/trail/advancement/duplicate.json",
            "mods/beta.jar!/data/trail/advancement/duplicate.json",
            "mods/gamma.jar!/data/trail/advancements/duplicate.json",
        ];
        if version.is_none() {
            expected.insert(1, "mods/alpha.jar!/data/trail/advancement/unique.json");
        }
        assert_eq!(unsupported, expected);
        let files = done["export"]["resourcepack_files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        let lang: Value =
            serde_json::from_slice(&fs::read(files[0].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!(lang["item.trail.token"], "ko_kr: Trail Token");
        let overrides = done["export"]["override_files"].as_array().unwrap();
        if version.is_some() {
            assert_eq!(overrides.len(), 1);
            let translated = Path::new(overrides[0].as_str().unwrap());
            assert!(translated.ends_with(unknown));
            let display: Value = serde_json::from_slice(&fs::read(translated).unwrap()).unwrap();
            assert_eq!(
                display["display"]["title"],
                "ko_kr: Unique unversioned advancement"
            );
        } else {
            assert!(overrides.is_empty());
        }
        let job = done["job"].as_str().unwrap();
        let local = moru(&[
            "review",
            job,
            "--data-dir",
            data.to_str().unwrap(),
            "export",
            dir.path().join("reviewed").to_str().unwrap(),
        ]);
        assert!(local.as_array().unwrap().iter().any(|file| {
            let file = Path::new(file.as_str().unwrap());
            file.ends_with("pack 한글패치.zip") && file.is_file()
        }));

        let publication = Command::new(env!("CARGO_BIN_EXE_moru"))
            .args([
                "publish",
                job,
                "--name",
                "Trail",
                "--data-dir",
                data.to_str().unwrap(),
                "--web",
                "http://127.0.0.1:0",
            ])
            .output()
            .unwrap();
        assert!(!publication.status.success());
        let error = String::from_utf8_lossy(&publication.stderr);
        // Unsupported members no longer block publication: it gets as far as
        // the upload, which the unroutable test origin refuses.
        assert!(error.contains("upload slots"), "{error}");
    }
}
