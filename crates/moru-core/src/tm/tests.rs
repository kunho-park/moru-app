use rusqlite::params;
use serde_json::json;

use super::*;

const NONE: &[&str] = &[];

fn en_ko() -> LangPair {
    LangPair::new("en_us", "ko_kr")
}

fn de_ko() -> LangPair {
    LangPair::new("de_de", "ko_kr")
}

fn tm() -> Tm {
    Tm::open_in_memory().expect("in-memory tm")
}

/// A row written behind the write gate, as a build without it would have.
fn insert_raw(memory: &Tm, pair: &LangPair, source: &str, translated: &str, version: &str) {
    memory
        .conn()
        .execute(
            "INSERT OR REPLACE INTO tm_entries (source_lang, target_lang, glossary_version, source_text,
                 translated_text, origin, key_scope, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'local', '', 0, 0)",
            params![pair.source, pair.target, version, source, translated],
        )
        .expect("raw insert");
}

#[test]
fn miss_store_hit_roundtrip() {
    let memory = tm();
    assert_eq!(memory.exact(&en_ko(), "Iron Ingot", "g1"), None);
    assert!(memory.remember(&en_ko(), "Iron Ingot", "철 주괴", "g1"));
    assert_eq!(
        memory.exact(&en_ko(), "Iron Ingot", "g1").as_deref(),
        Some("철 주괴")
    );
}

#[test]
fn glossary_version_change_invalidates_a_machine_row() {
    let memory = tm();
    memory.remember(&en_ko(), "Iron Ingot", "철 주괴", "g1");
    assert_eq!(memory.exact(&en_ko(), "Iron Ingot", "g2"), None);
}

#[test]
fn pairs_are_isolated() {
    let memory = tm();
    memory.remember(&en_ko(), "Gift", "선물", "g1");
    // German "Gift" is poison: an English memory must never answer it.
    assert_eq!(memory.exact(&de_ko(), "Gift", "g1"), None);
    memory.remember(&de_ko(), "Gift", "독", "g1");
    assert_eq!(
        memory.exact(&en_ko(), "Gift", "g1").as_deref(),
        Some("선물")
    );
    assert_eq!(memory.exact(&de_ko(), "Gift", "g1").as_deref(), Some("독"));
    // Nor does a different target language.
    assert_eq!(
        memory.exact(&LangPair::new("en_us", "ja_jp"), "Gift", "g1"),
        None
    );
    // Shared community rows are per pair too.
    memory
        .store(
            &en_ko(),
            "Stone",
            "돌",
            SHARED_VERSION,
            COMMUNITY_ORIGIN,
            NONE,
        )
        .unwrap();
    assert_eq!(memory.exact(&de_ko(), "Stone", "g1"), None);
}

#[test]
fn store_many_lookup_many_batch() {
    let memory = tm();
    let written = memory
        .store_many(
            &en_ko(),
            [("A thing", "가"), ("B thing", "나"), ("A thing", "가2")],
            "g",
            LOCAL_ORIGIN,
            NONE,
        )
        .unwrap();
    assert_eq!(written, 2, "a repeated source collapses to its last value");
    let hits = memory
        .lookup_many(
            &en_ko(),
            [
                ("k1", "A thing"),
                ("k2", "B thing"),
                ("k3", "C thing"),
                ("k4", "A thing"),
            ],
            "g",
        )
        .unwrap();
    assert_eq!(hits.get("k1").map(String::as_str), Some("가2"));
    assert_eq!(hits.get("k2").map(String::as_str), Some("나"));
    assert_eq!(hits.get("k4").map(String::as_str), Some("가2"));
    assert!(!hits.contains_key("k3"));
}

#[test]
fn upsert_updates_the_translation() {
    let memory = tm();
    memory.remember(&en_ko(), "Iron Ingot", "철괴", "g");
    memory.remember(&en_ko(), "Iron Ingot", "철 주괴", "g");
    assert_eq!(
        memory.exact(&en_ko(), "Iron Ingot", "g").as_deref(),
        Some("철 주괴")
    );
    assert_eq!(memory.stats().unwrap().total_entries, 1);
}

#[test]
fn persistence_across_reopen_and_parent_dirs_are_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/deeper/tm.sqlite3");
    {
        let memory = Tm::open(&path).unwrap();
        memory.remember(&en_ko(), "Iron Ingot", "철 주괴", "g");
        memory
            .store(
                &en_ko(),
                "Wither",
                "시듦",
                SHARED_VERSION,
                COMMUNITY_ORIGIN,
                &["effect.*"],
            )
            .unwrap();
        memory.set_meta("k", "v").unwrap();
    }
    let memory = Tm::open(&path).unwrap();
    assert_eq!(
        memory.exact(&en_ko(), "Iron Ingot", "g").as_deref(),
        Some("철 주괴")
    );
    assert_eq!(
        memory
            .lookup(&en_ko(), "Wither", "g", "effect.minecraft.wither")
            .unwrap()
            .as_deref(),
        Some("시듦"),
        "the scope survives a reopen"
    );
    assert_eq!(
        memory
            .lookup(&en_ko(), "Wither", "g", "entity.minecraft.wither")
            .unwrap(),
        None
    );
    assert_eq!(memory.get_meta("k").unwrap().as_deref(), Some("v"));
}

#[test]
fn local_row_beats_shared_and_shared_serves_without_one() {
    let memory = tm();
    memory
        .store(
            &en_ko(),
            "Stone",
            "돌멩이",
            SHARED_VERSION,
            COMMUNITY_ORIGIN,
            NONE,
        )
        .unwrap();
    assert_eq!(
        memory.exact(&en_ko(), "Stone", "g").as_deref(),
        Some("돌멩이")
    );
    memory.remember(&en_ko(), "Stone", "돌", "g");
    assert_eq!(memory.exact(&en_ko(), "Stone", "g").as_deref(), Some("돌"));
    // Another fingerprint has no local row and falls back to the shared one.
    assert_eq!(
        memory.exact(&en_ko(), "Stone", "g2").as_deref(),
        Some("돌멩이")
    );
}

#[test]
fn manual_outranks_machine_and_community_whatever_the_write_order() {
    let memory = tm();
    memory.remember(&en_ko(), "Stone", "돌(기계)", "g");
    memory
        .store(
            &en_ko(),
            "Stone",
            "돌(사람)",
            SHARED_VERSION,
            MANUAL_ORIGIN,
            NONE,
        )
        .unwrap();
    memory.remember(&en_ko(), "Stone", "돌(기계2)", "g");
    assert_eq!(
        memory.exact(&en_ko(), "Stone", "g").as_deref(),
        Some("돌(사람)")
    );
    // A human row holds across glossary fingerprints.
    assert_eq!(
        memory.exact(&en_ko(), "Stone", "other").as_deref(),
        Some("돌(사람)")
    );
}

#[test]
fn an_unknown_future_origin_does_not_outrank_a_human() {
    let memory = tm();
    memory
        .store(
            &en_ko(),
            "Stone",
            "돌(사람)",
            SHARED_VERSION,
            MANUAL_ORIGIN,
            NONE,
        )
        .unwrap();
    memory
        .store(&en_ko(), "Stone", "돌(미래)", "g", "future", NONE)
        .unwrap();
    assert_eq!(
        memory.exact(&en_ko(), "Stone", "g").as_deref(),
        Some("돌(사람)")
    );
}

#[test]
fn a_scoped_shared_row_serves_only_its_key_space() {
    let memory = tm();
    memory
        .store(
            &en_ko(),
            "Wither",
            "시듦",
            SHARED_VERSION,
            COMMUNITY_ORIGIN,
            &["effect.*"],
        )
        .unwrap();
    let hits = memory
        .lookup_many(
            &en_ko(),
            [
                ("effect.minecraft.wither", "Wither"),
                ("entity.minecraft.wither", "Wither"),
            ],
            "g",
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits["effect.minecraft.wither"], "시듦");
    // Without a key only unscoped rows can match.
    assert_eq!(memory.exact(&en_ko(), "Wither", "g"), None);
}

#[test]
fn resyncing_a_row_replaces_its_scope() {
    let memory = tm();
    memory
        .store(
            &en_ko(),
            "Wither",
            "시듦",
            SHARED_VERSION,
            COMMUNITY_ORIGIN,
            &["effect.*"],
        )
        .unwrap();
    memory
        .store(
            &en_ko(),
            "Wither",
            "시듦",
            SHARED_VERSION,
            COMMUNITY_ORIGIN,
            NONE,
        )
        .unwrap();
    assert_eq!(
        memory.exact(&en_ko(), "Wither", "g").as_deref(),
        Some("시듦")
    );
}

#[test]
fn degenerate_pairs_are_rejected() {
    for (source, translated) in [
        ("Right-click to open", "Right-click to open"),
        ("Open the window", "Click here to open the window"),
        ("Minecraft", "Minecraft"),
        ("100", "100"),
        ("+", "+"),
        ("§6Iron Ingot", "Iron Ingot"),
        ("Iron Ingot", "iron ingot"),
        ("Iron Ingot", ""),
        ("Iron Ingot", "   \n"),
        ("", "철 주괴"),
        ("   ", "철 주괴"),
        ("Level %s", "레벨 {{ARG}}"),
        ("§6Gold§r", "{{COLOR}}금{{RESET}}"),
    ] {
        assert!(
            !is_cacheable_pair("ko_kr", source, translated),
            "{source:?} -> {translated:?}"
        );
    }
    for (source, translated) in [
        ("Iron Ingot", "철 주괴"),
        ("Right-click to open", "우클릭하여 열기"),
        ("Level %s", "레벨 %s"),
        ("§6Gold§r", "§6금§r"),
        ("Iron Ingot", "Eisenbarren"),
    ] {
        assert!(
            is_cacheable_pair("ko_kr", source, translated),
            "{source:?} -> {translated:?}"
        );
    }
}

#[test]
fn the_write_gate_refuses_only_degenerate_rows_and_never_overwrites_a_good_one() {
    let memory = tm();
    memory.remember(&en_ko(), "Iron Ingot", "철 주괴", "g");
    let written = memory
        .store_many(
            &en_ko(),
            [
                ("Iron Ingot", "Iron Ingot"),
                ("Minecraft", "Minecraft"),
                ("Gold", "금"),
            ],
            "g",
            LOCAL_ORIGIN,
            NONE,
        )
        .unwrap();
    assert_eq!(written, 1);
    assert_eq!(
        memory.exact(&en_ko(), "Iron Ingot", "g").as_deref(),
        Some("철 주괴")
    );
    assert_eq!(memory.exact(&en_ko(), "Minecraft", "g"), None);
    assert!(!memory.remember(&en_ko(), "Level %s", "레벨 {{ARG}}", "g"));
}

#[test]
fn a_pre_gate_poisoned_row_is_never_served_and_purge_reclaims_it() {
    let memory = tm();
    insert_raw(
        &memory,
        &en_ko(),
        "Right-click to open",
        "Click here to open the menu",
        "g",
    );
    // A bare source copy is still rejected separately.
    insert_raw(&memory, &en_ko(), "Open this guide", "Open this guide", "g");
    memory.remember(&en_ko(), "Iron Ingot", "철 주괴", "g");
    assert_eq!(memory.exact(&en_ko(), "Right-click to open", "g"), None);
    assert_eq!(memory.exact(&en_ko(), "Open this guide", "g"), None);
    assert_eq!(
        memory.stats().unwrap().total_entries,
        3,
        "opening never scans or deletes"
    );
    assert_eq!(memory.degenerate_count().unwrap(), 2);
    assert_eq!(
        memory.stats().unwrap().total_entries,
        3,
        "counting deletes nothing"
    );
    assert_eq!(memory.purge_degenerate().unwrap(), 2);
    assert_eq!(memory.degenerate_count().unwrap(), 0);
    assert_eq!(memory.purge_degenerate().unwrap(), 0);
    assert_eq!(
        memory.exact(&en_ko(), "Iron Ingot", "g").as_deref(),
        Some("철 주괴")
    );
}

#[test]
fn stats_count_origins_pairs_and_shared_versions() {
    let memory = tm();
    memory.remember(&en_ko(), "A thing", "가", "g");
    memory.remember(&de_ko(), "Ding", "물건", "g");
    memory
        .store(
            &en_ko(),
            "B thing",
            "나",
            SHARED_VERSION,
            COMMUNITY_ORIGIN,
            NONE,
        )
        .unwrap();
    memory
        .store(
            &en_ko(),
            "C thing",
            "다",
            SHARED_VERSION,
            MANUAL_ORIGIN,
            NONE,
        )
        .unwrap();
    memory
        .set_meta(&shared_version_meta(&en_ko()), "20261124")
        .unwrap();
    let stats = memory.stats().unwrap();
    assert_eq!(stats.total_entries, 4);
    assert_eq!(stats.by_origin["local"], 2);
    assert_eq!(stats.by_origin["community"], 1);
    assert_eq!(stats.by_origin["manual"], 1);
    assert_eq!(stats.by_pair["en_us→ko_kr"], 3);
    assert_eq!(stats.by_pair["de_de→ko_kr"], 1);
    assert_eq!(stats.last_shared_versions["en_us→ko_kr"], "20261124");
}

#[test]
fn export_import_round_trip_keeps_origin_version_and_scope() {
    let memory = tm();
    memory.remember(&en_ko(), "Iron Ingot", "철 주괴", "g1");
    memory
        .store(
            &en_ko(),
            "Wither",
            "시듦",
            SHARED_VERSION,
            COMMUNITY_ORIGIN,
            &["effect.*"],
        )
        .unwrap();
    memory.remember(&de_ko(), "Ding", "물건", "g1");
    let exported = memory.export_json(&en_ko()).unwrap();
    assert_eq!(
        exported["entries"].as_array().unwrap().len(),
        2,
        "only the pair's rows"
    );

    let copy = tm();
    assert_eq!(copy.import_json(&en_ko(), &exported).unwrap(), 2);
    assert_eq!(
        copy.export(&en_ko()).unwrap(),
        memory.export(&en_ko()).unwrap()
    );
    assert_eq!(
        copy.exact(&en_ko(), "Iron Ingot", "g1").as_deref(),
        Some("철 주괴")
    );
    assert_eq!(copy.exact(&de_ko(), "Ding", "g1"), None);
}

#[test]
fn importing_a_snapshot_body_merges_community_rows() {
    let memory = tm();
    let body = json!([
        {"entry_key": "block.minecraft.stone", "source": "Stone", "target": "돌", "pack_id": "p"},
        {"entry_key": "x", "source": "Same", "target": "Same", "pack_id": "p"},
        {"source": "broken"}
    ]);
    assert_eq!(memory.import_json(&en_ko(), &body).unwrap(), 1);
    let rows = memory.export(&en_ko()).unwrap();
    assert_eq!(rows[0].origin, COMMUNITY_ORIGIN);
    assert_eq!(rows[0].glossary_version, SHARED_VERSION);
    assert!(memory.import_json(&en_ko(), &json!("nope")).is_err());
}

// --- v1 import ----------------------------------------------------------------

/// A memory as v1 wrote it: keyed by target only, English sources.
fn v1_database(path: &std::path::Path, with_scope: bool) {
    let conn = rusqlite::Connection::open(path).unwrap();
    let scope_column = if with_scope {
        ", key_scope TEXT NOT NULL DEFAULT ''"
    } else {
        ""
    };
    conn.execute_batch(&format!(
        "CREATE TABLE tm_entries (key_hash TEXT PRIMARY KEY, source_text TEXT NOT NULL,
             target_lang TEXT NOT NULL, glossary_version TEXT NOT NULL, translated_text TEXT NOT NULL,
             origin TEXT NOT NULL DEFAULT 'local', created_at TEXT NOT NULL, updated_at TEXT NOT NULL{scope_column});
         CREATE TABLE tm_meta (key TEXT PRIMARY KEY, value TEXT);"
    ))
    .unwrap();
    let rows: &[(&str, &str, &str, &str, &str, &str)] = &[
        ("Iron Ingot", "ko_kr", "fp1", "철 주괴", "local", ""),
        (
            "Wither",
            "ko_kr",
            "shared",
            "시듦",
            "community",
            "effect.*\u{1f}status.*",
        ),
        ("Stone", "ko_kr", "shared", "돌(사람)", "manual", ""),
        ("Stone", "ja_jp", "shared", "石", "community", ""),
        ("Right-click", "ko_kr", "fp1", "Right-click", "local", ""),
        ("Odd", "EN", "fp1", "이상", "local", ""),
    ];
    for (index, (source, target, version, translated, origin, scope)) in rows.iter().enumerate() {
        if with_scope {
            conn.execute(
                "INSERT INTO tm_entries VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'x', 'x', ?7)",
                params![
                    index.to_string(),
                    source,
                    target,
                    version,
                    translated,
                    origin,
                    scope
                ],
            )
            .unwrap();
        } else {
            conn.execute(
                "INSERT INTO tm_entries VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'x', 'x')",
                params![
                    index.to_string(),
                    source,
                    target,
                    version,
                    translated,
                    origin
                ],
            )
            .unwrap();
        }
    }
}

#[test]
fn v1_memory_imports_under_english_pairs_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("tm.sqlite3");
    v1_database(&old, true);
    let memory = Tm::open(dir.path().join("memory.sqlite3")).unwrap();
    let report = v1::import(&memory, &old).unwrap();
    assert_eq!((report.read, report.imported, report.skipped), (6, 4, 2));
    assert_eq!(report.by_pair["en_us→ko_kr"], 3);
    assert_eq!(report.by_pair["en_us→ja_jp"], 1);

    assert_eq!(
        memory.exact(&en_ko(), "Iron Ingot", "fp1").as_deref(),
        Some("철 주괴")
    );
    assert_eq!(
        memory.exact(&en_ko(), "Iron Ingot", "other"),
        None,
        "the fingerprint is kept"
    );
    assert_eq!(
        memory.exact(&en_ko(), "Stone", "any").as_deref(),
        Some("돌(사람)")
    );
    assert_eq!(
        memory
            .lookup(&en_ko(), "Wither", "g", "status.minecraft.x")
            .unwrap()
            .as_deref(),
        Some("시듦"),
        "the key scope survives"
    );
    assert_eq!(
        memory
            .lookup(&en_ko(), "Wither", "g", "entity.minecraft.wither")
            .unwrap(),
        None
    );
    assert_eq!(memory.exact(&de_ko(), "Stone", "any"), None);
    assert_eq!(
        memory
            .exact(&LangPair::new("en_us", "ja_jp"), "Stone", "any")
            .as_deref(),
        Some("石")
    );

    memory
        .store(
            &en_ko(),
            "Iron Ingot",
            "내 번역",
            "fp1",
            MANUAL_ORIGIN,
            &[] as &[&str],
        )
        .unwrap();
    let before = memory.export(&en_ko()).unwrap();
    let repeat = v1::import(&memory, &old).unwrap();
    assert_eq!((repeat.imported, repeat.skipped), (0, 6));
    assert_eq!(memory.export(&en_ko()).unwrap(), before);
    assert_eq!(memory.stats().unwrap().total_entries, 4);
}

#[test]
fn v1_memory_before_row_scoping_still_imports() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("tm.sqlite3");
    v1_database(&old, false);
    let memory = tm();
    assert_eq!(v1::import(&memory, &old).unwrap().imported, 4);
    assert_eq!(
        memory.exact(&en_ko(), "Wither", "g").as_deref(),
        Some("시듦")
    );
}

#[test]
fn v1_file_is_refused_in_place_and_wrong_files_are_refused_by_import() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("tm.sqlite3");
    v1_database(&old, true);
    let original = std::fs::read(&old).unwrap();
    assert!(matches!(Tm::open(&old), Err(TmError::V1Database(_))));
    assert_eq!(std::fs::read(&old).unwrap(), original);
    let current = dir.path().join("memory.sqlite3");
    drop(Tm::open(&current).unwrap());
    assert!(matches!(
        v1::import(&tm(), &current),
        Err(TmError::Format(_))
    ));
    assert!(matches!(
        v1::import(&tm(), &dir.path().join("absent.sqlite3")),
        Err(TmError::Io { .. })
    ));
}

#[test]
fn v1_default_locations() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    };
    assert_eq!(
        v1::default_path_for(
            "windows",
            env(&[("LOCALAPPDATA", r"C:\Users\a\AppData\Local")])
        ),
        Some(
            PathBuf::from(r"C:\Users\a\AppData\Local")
                .join("moru")
                .join("moru")
                .join("tm.sqlite3")
        )
    );
    assert_eq!(
        v1::default_path_for("macos", env(&[("HOME", "/Users/a")])),
        Some(PathBuf::from(
            "/Users/a/Library/Application Support/moru/tm.sqlite3"
        ))
    );
    assert_eq!(
        v1::default_path_for("linux", env(&[("HOME", "/home/a")])),
        Some(PathBuf::from("/home/a/.local/share/moru/tm.sqlite3"))
    );
    assert_eq!(
        v1::default_path_for(
            "linux",
            env(&[("HOME", "/home/a"), ("XDG_DATA_HOME", "/data")])
        ),
        Some(PathBuf::from("/data/moru/tm.sqlite3"))
    );
    assert_eq!(v1::default_path_for("windows", env(&[])), None);
}
