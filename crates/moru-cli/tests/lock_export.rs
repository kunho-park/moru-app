//! A scanned modpack, exported with its source text, writes a `moru.lock`
//! beside its archives, never inside one, that a later scan can plan
//! against: the path a pack update takes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use moru_core::archive::Archive;
use moru_core::handlers::{self, Handler};
use moru_core::lock::Lock;
use moru_core::output::{self, OutputConfig};
use moru_core::scanner::Scanner;
use serde_json::{Map, Value, json};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../moru-core/tests/fixtures/modpack")
        .canonicalize()
        .unwrap()
}

fn moru(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "moru {args:?} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn exported_lock_sits_beside_the_pack_and_a_later_scan_plans_against_it() {
    let modpack = fixture();
    let scan = Scanner::new("en_us", "ko_kr", &[]).scan(&modpack).unwrap();
    let config = OutputConfig::new(&modpack.to_string_lossy(), "");

    let mut files = Vec::new();
    // file id -> key -> source text, the shape `moru lock plan` reads.
    let mut current = Map::new();
    let mut hashes = Vec::new();
    for pair in scan.all_translation_pairs() {
        if handlers::handler_for(&pair.source_path) != Some(Handler::Language) {
            continue;
        }
        let scanned = scan.file(&pair.source_path).unwrap();
        let entries = scanned.entries.as_ref().unwrap();
        let translated: Map<String, Value> = entries
            .iter()
            .map(|(key, text)| (key.clone(), json!(format!("[ko] {text}"))))
            .collect();
        files.push(json!({
            "source_path": pair.source_path,
            "namespace": pair.namespace,
            "fresh": translated,
            "full": translated,
            "source": entries,
        }));
        let id = output::file_id(&config, &pair.source_path, &pair.namespace).unwrap();
        current.insert(id.clone(), json!(entries));
        hashes.push((id, scanned.hash));
    }
    let total: usize = current
        .values()
        .map(|keys| keys.as_object().unwrap().len())
        .sum();
    assert!(
        files.len() >= 2 && total > 2,
        "the fixture lost its lang files"
    );

    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("input.json");
    let input_json = json!({
        "modpack_root": modpack,
        "model": "claude-code/claude-sonnet-4-6",
        "modpack": {"name": "Fixture", "version": "1.0.0"},
        "files": files,
    });
    fs::write(&input, input_json.to_string()).unwrap();
    let out = tmp.path().join("out");
    let zip = out.join("pack.zip");
    let summary: Value = serde_json::from_str(&moru(&[
        "export",
        "--entries",
        input.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--zip",
        zip.to_str().unwrap(),
    ]))
    .unwrap();
    assert_eq!(summary["left_out"], json!([]));
    assert_eq!(summary["refused"], json!([]));
    assert_eq!(summary["lock"]["files"], json!(current.len()));
    assert_eq!(summary["lock"]["entries"], json!(total));
    assert_eq!(summary["lock"]["skipped"], json!(0));

    // The archives install into the game; the lock stays with the export.
    let lock_path = out.join("moru.lock");
    assert!(lock_path.is_file());
    assert!(!out.join("resourcepack/moru.lock").exists());
    let sidecar = out.join("pack_overrides.zip");
    for archive in [&zip, &sidecar].into_iter().filter(|path| path.exists()) {
        let names = Archive::open(archive).unwrap().names();
        assert!(!names.is_empty());
        assert!(
            !names.iter().any(|name| name.ends_with("moru.lock")),
            "{names:?}"
        );
    }

    let lock = Lock::read(&out).unwrap();
    for (id, hash) in &hashes {
        assert_eq!(lock.files()[id].source_hash(), *hash, "{id}");
    }

    let shown = moru(&["lock", "show", lock_path.to_str().unwrap()]);
    assert!(shown.contains(&format!("entries  {total}\n")), "{shown}");
    assert!(shown.contains("anthropic/claude-sonnet-4-6"), "{shown}");
    let refused = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(["lock", "show", zip.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let error = String::from_utf8_lossy(&refused.stderr);
    assert!(error.contains("beside"), "{error}");

    // One source text changes, as in the modpack's next release.
    let keys = current.values_mut().next().unwrap();
    let text = keys.as_object_mut().unwrap().values_mut().next().unwrap();
    *text = json!(format!("{} (changed)", text.as_str().unwrap()));
    let changed = tmp.path().join("changed.json");
    fs::write(&changed, Value::Object(current).to_string()).unwrap();
    let plan = moru(&[
        "lock",
        "plan",
        "--lock",
        lock_path.to_str().unwrap(),
        "--entries",
        changed.to_str().unwrap(),
    ]);
    assert_eq!(
        plan,
        format!(
            "reuse    {}\nchanged  1\nnew      0\ngone     0\n",
            total - 1
        )
    );
}
