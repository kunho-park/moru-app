//! `moru translate --mock`: a job that runs out of quota pauses with its
//! progress kept, `--resume` finishes it without asking twice, and the
//! export carries a lock whose entries name the model.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use moru_core::lock::{Lock, Origin};
use serde_json::Value;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../moru-core/tests/fixtures/modpack")
        .canonicalize()
        .unwrap()
}

fn moru(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "moru {args:?} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn a_quota_pause_resumes_into_a_locked_export() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let out = dir.path().join("out");
    let broke = dir.path().join("broke.json");
    // The jar's batch hits a spent account; everything else echoes.
    fs::write(
        &broke,
        r#"{"turns": [{"match": "item.testmod.copper_wand", "error": {"status": 402, "message": "Payment Required: insufficient credits"}}], "then": "echo"}"#,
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
    let args: Vec<&str> = first.iter().map(String::as_str).collect();
    let paused = moru(&args);
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["pause"]["reason"], "quota");
    assert!(paused["pause"]["resume_at_ms"].as_u64().is_some());
    assert!(paused["stats"]["pending_entries"].as_u64().unwrap() > 0);
    assert_eq!(paused["unsupported_files"].as_array().unwrap().len(), 2);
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
