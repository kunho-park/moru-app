use std::fs;

use indexmap::IndexMap;

use super::*;

const OLD_JAR: &str = "mods/demo-1.0.jar!/assets/demo/lang/en_us.json";
const JAR: &str = "mods/demo-1.1.jar!/assets/demo/lang/en_us.json";
const LOCK_ID: &str = "resourcepack/assets/demo/lang/ko_kr.json";

fn entries(rows: &[(&str, &str)]) -> Entries {
    rows.iter()
        .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
        .collect()
}

fn lane(path: &str, source: &[(&str, &str)], existing: &[(&str, &str)]) -> LaneFile {
    LaneFile {
        path: path.to_owned(),
        handler: "language".to_owned(),
        namespace: "demo".to_owned(),
        source: entries(source),
        existing: entries(existing),
    }
}

fn korean() -> OutputConfig {
    naming("/pack", &LangPair::new("en_us", "ko_kr"), Some("1.20.1"))
}

/// `(key, source text, translation, origin)` rows under one file id.
fn lock(target: &str, rows: &[(&str, &str, &str, Origin)]) -> Lock {
    let mut lock = Lock::new("en_us", target);
    lock.insert_file(
        LOCK_ID,
        b"{}",
        rows.iter().map(|(key, source, text, origin)| {
            let model = (*origin == Origin::Model).then_some("openai/gpt-5-mini");
            (
                (*key).to_owned(),
                LockEntry::new(source, *text, *origin, model),
            )
        }),
    );
    lock
}

fn source(kind: Kind, lock: Lock) -> Source {
    Source {
        kind,
        version: Some("1.0".to_owned()),
        lock,
    }
}

fn decide(sources: &[Source], files: &[LaneFile]) -> Previous {
    Previous::decide(sources, files, &korean(), || false).unwrap()
}

fn kept(previous: &Previous, file: &LaneFile) -> IndexMap<String, String> {
    file.source
        .iter()
        .filter_map(|(key, text)| {
            let row = previous.get(&file.path, key, text)?;
            Some((key.clone(), row.text.clone()))
        })
        .collect()
}

#[test]
fn a_jar_update_keeps_its_lock_name() {
    let naming = korean();
    for path in [OLD_JAR, JAR] {
        assert_eq!(
            output::file_id(&naming, path, "demo").as_deref(),
            Some(LOCK_ID)
        );
    }
}

#[test]
fn unchanged_rows_keep_their_translation_and_changed_or_new_rows_do_not() {
    let earlier = lock(
        "ko_kr",
        &[
            ("block.stone", "Stone", "돌", Origin::Model),
            ("block.dirt", "Dirt", "흙", Origin::Model),
            ("block.gone", "Removed", "지워짐", Origin::Model),
            ("block.sign", "Sign", "표지판", Origin::Review),
        ],
    );
    let file = lane(
        JAR,
        &[
            ("block.stone", "Stone"),
            ("block.dirt", "Dirt block"),
            ("block.new", "Copper"),
            ("block.sign", "Sign"),
        ],
        &[],
    );
    let previous = decide(&[source(Kind::Job, earlier)], std::slice::from_ref(&file));

    assert_eq!(
        kept(&previous, &file),
        entries(&[("block.stone", "돌"), ("block.sign", "표지판")])
    );
    assert_eq!(previous.reused(), 2);
    assert_eq!(
        previous.sources,
        [Taken {
            kind: Kind::Job,
            version: Some("1.0".to_owned()),
            rows: 2,
        }]
    );
    // Who made a row travels with it.
    let stone = previous.row(JAR, "block.stone").unwrap();
    assert_eq!(
        (stone.origin, stone.model.as_deref()),
        (Origin::Model, Some("openai/gpt-5-mini"))
    );
    assert_eq!(
        previous.row(JAR, "block.sign").unwrap().origin,
        Origin::Review
    );
    // A row is kept only while its source text is the one decided on.
    assert!(previous.covers(JAR, "block.stone"));
    assert!(previous.get(JAR, "block.stone", "Smooth Stone").is_none());
    assert!(!previous.covers(JAR, "block.dirt"));
}

#[test]
fn rows_the_pack_already_translates_are_not_taken() {
    let earlier = lock(
        "ko_kr",
        &[
            ("block.stone", "Stone", "돌", Origin::Model),
            ("block.dirt", "Dirt", "흙", Origin::Model),
        ],
    );
    // The pack ships its own translation of one row; a code-like row needs none.
    let file = lane(
        JAR,
        &[
            ("block.stone", "Stone"),
            ("block.dirt", "Dirt"),
            ("ui.id", "RF"),
        ],
        &[("block.dirt", "흙덩이")],
    );
    let previous = decide(&[source(Kind::Job, earlier)], std::slice::from_ref(&file));
    assert_eq!(kept(&previous, &file), entries(&[("block.stone", "돌")]));
}

#[test]
fn a_previous_translation_that_fails_the_checks_is_not_reused() {
    let earlier = lock(
        "ko_kr",
        &[
            ("dropped", "Deals %s damage", "피해를 줘요", Origin::Model),
            ("colour", "§aGreen", "초록", Origin::Model),
            ("copied", "Open the gate", "Open the gate", Origin::Model),
            (
                "english",
                "Read the book",
                "Read the whole book",
                Origin::Hand,
            ),
            ("blank", "Close the door", " ", Origin::Model),
            (
                "fine",
                "Deals %s damage to %s",
                "%s에게 %s 피해",
                Origin::Model,
            ),
        ],
    );
    let file = lane(
        JAR,
        &[
            ("dropped", "Deals %s damage"),
            ("colour", "§aGreen"),
            ("copied", "Open the gate"),
            ("english", "Read the book"),
            ("blank", "Close the door"),
            ("fine", "Deals %s damage to %s"),
        ],
        &[],
    );
    let previous = decide(&[source(Kind::Site, earlier)], std::slice::from_ref(&file));
    assert_eq!(
        kept(&previous, &file),
        entries(&[("fine", "%s에게 %s 피해")])
    );
}

#[test]
fn sources_are_tried_in_order_and_a_later_one_fills_what_an_earlier_one_cannot() {
    let job = lock(
        "ko_kr",
        &[
            ("stone", "Stone", "돌", Origin::Hand),
            ("dirt", "Dirt (old)", "옛 흙", Origin::Model),
            ("hit", "Hit %s", "때림", Origin::Model),
        ],
    );
    let site = lock(
        "ko_kr",
        &[
            ("stone", "Stone", "바위", Origin::Model),
            ("dirt", "Dirt", "흙", Origin::Model),
            ("hit", "Hit %s", "%s 때림", Origin::Review),
            ("sand", "Sand", "모래", Origin::Tm),
        ],
    );
    let file = lane(
        JAR,
        &[
            ("stone", "Stone"),
            ("dirt", "Dirt"),
            ("hit", "Hit %s"),
            ("sand", "Sand"),
        ],
        &[],
    );
    let previous = decide(
        &[source(Kind::Job, job), source(Kind::Site, site)],
        std::slice::from_ref(&file),
    );
    assert_eq!(
        kept(&previous, &file),
        entries(&[
            ("stone", "돌"),
            ("dirt", "흙"),
            ("hit", "%s 때림"),
            ("sand", "모래")
        ])
    );
    let rows: Vec<_> = previous.sources.iter().map(|s| (s.kind, s.rows)).collect();
    assert_eq!(rows, [(Kind::Job, 1), (Kind::Site, 3)]);
    assert_eq!(previous.row(JAR, "hit").unwrap().origin, Origin::Review);
}

#[test]
fn a_lock_for_another_language_gives_nothing() {
    let japanese = lock("ja_jp", &[("stone", "Stone", "石", Origin::Model)]);
    let file = lane(JAR, &[("stone", "Stone")], &[]);
    let previous = decide(&[source(Kind::Site, japanese)], &[file]);
    assert_eq!(previous.reused(), 0);
    assert!(previous.sources.is_empty());
}

#[test]
fn two_files_under_one_name_compare_the_first_files_text() {
    let earlier = lock("ko_kr", &[("shared", "Shared", "공유", Origin::Model)]);
    let first = lane(OLD_JAR, &[("shared", "Shared")], &[]);
    let second = lane(JAR, &[("shared", "Shared differently")], &[]);
    let previous = decide(
        &[source(Kind::Job, earlier)],
        &[first.clone(), second.clone()],
    );
    assert_eq!(kept(&previous, &first), entries(&[("shared", "공유")]));
    assert!(kept(&previous, &second).is_empty());
}

#[test]
fn an_old_folder_gives_what_it_had_installed_for_unchanged_source_text() {
    let old = tempfile::tempdir().unwrap();
    let path = "kubejs/assets/demo/lang/en_us.json";
    let file = old.path().join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, r#"{"a":"Stone","b":"Dirt","c":"Copper"}"#).unwrap();
    // What v1 left installed: a real line, an untranslated copy, a line whose
    // source has changed since.
    let installed = lane(
        path,
        &[("a", "Stone"), ("b", "Dirt"), ("c", "Copper")],
        &[("a", "돌"), ("b", "Dirt"), ("c", "구리")],
    );
    let naming = naming(
        &old.path().to_string_lossy(),
        &LangPair::new("en_us", "ko_kr"),
        None,
    );
    let folder = Source::folder(
        old.path(),
        std::slice::from_ref(&installed),
        &naming,
        Some("1.0".to_owned()),
        || false,
    )
    .unwrap();
    assert_eq!(folder.kind, Kind::Folder);
    assert_eq!(folder.lock.entry_count(), 2);

    let current = lane(
        path,
        &[("a", "Stone"), ("b", "Dirt"), ("c", "Copper ingot")],
        &[],
    );
    let previous = decide(&[folder], std::slice::from_ref(&current));
    assert_eq!(kept(&previous, &current), entries(&[("a", "돌")]));
    assert_eq!(previous.row(path, "a").unwrap().origin, Origin::Tm);
}

#[test]
fn the_decision_is_kept_with_the_job_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Previous::load(dir.path()).unwrap(), None);
    let earlier = lock("ko_kr", &[("stone", "Stone", "돌", Origin::Model)]);
    let file = lane(JAR, &[("stone", "Stone")], &[]);
    let previous = decide(&[source(Kind::Site, earlier)], &[file]);
    previous.save(dir.path()).unwrap();
    assert_eq!(Previous::load(dir.path()).unwrap(), Some(previous));

    // An empty decision is a decision too: nothing is looked up again.
    let none = Previous::default();
    none.save(dir.path()).unwrap();
    assert_eq!(
        Previous::load(dir.path()).unwrap(),
        Some(Previous::default())
    );

    fs::write(
        dir.path().join(FILE_NAME),
        br#"{"version":9,"sources":[],"rows":{}}"#,
    )
    .unwrap();
    assert!(matches!(
        Previous::load(dir.path()),
        Err(JobError::Corrupt(..))
    ));
}

#[test]
fn a_stop_leaves_no_decision() {
    let earlier = lock("ko_kr", &[("stone", "Stone", "돌", Origin::Model)]);
    let file = lane(JAR, &[("stone", "Stone")], &[]);
    assert!(Previous::decide(&[source(Kind::Job, earlier)], &[file], &korean(), || true).is_none());
}

/// The rows the term work would mine: those it still sees as untranslated.
fn pending(files: &[LaneFile]) -> Vec<(&str, &str)> {
    files
        .iter()
        .flat_map(|file| {
            file.source.iter().filter(|(key, text)| {
                let existing = file.existing.get(*key).map(String::as_str);
                classify_entry("ko_kr", key, text, existing) == EntryAction::Translate
            })
        })
        .map(|(key, text)| (key.as_str(), text.as_str()))
        .collect()
}

#[test]
fn a_kept_name_binds_new_rows_and_is_not_settled_again() {
    let earlier = lock(
        "ko_kr",
        &[(
            "block.create.brass_casing",
            "Brass Casing",
            "황동 케이스",
            Origin::Review,
        )],
    );
    let file = lane(
        JAR,
        &[
            ("block.create.brass_casing", "Brass Casing"),
            (
                "tooltip.create.casing",
                "Place a Brass Casing under the Brass Casing",
            ),
        ],
        &[],
    );
    let previous = decide(&[source(Kind::Job, earlier)], std::slice::from_ref(&file));
    let installed = previous.as_installed(std::slice::from_ref(&file));
    // The job's base glossary binds the kept rendering, before any curation.
    let rules =
        crate::sources::harvested_rules(&[], Vec::new(), &installed, "ko_kr", || false).unwrap();
    let bound: Vec<_> = rules
        .iter()
        .map(|rule| (rule.source.as_str(), rule.target.as_str()))
        .collect();
    assert_eq!(bound, [("Brass Casing", "황동 케이스")]);
    // Curation never sees the name again, so it cannot pick another one.
    let mined = crate::terms::curate::mine("en_us", pending(&installed), &rules, || false).unwrap();
    assert!(
        mined
            .iter()
            .all(|c| !c.term.eq_ignore_ascii_case("Brass Casing")),
        "{mined:?}"
    );
    assert_eq!(
        pending(&installed),
        [(
            "tooltip.create.casing",
            "Place a Brass Casing under the Brass Casing"
        )]
    );
}

#[test]
fn kept_names_that_disagree_bind_nothing() {
    let mut earlier = lock(
        "ko_kr",
        &[(
            "block.create.brass_casing",
            "Brass Casing",
            "황동 케이스",
            Origin::Model,
        )],
    );
    earlier.insert_file(
        "resourcepack/assets/other/lang/ko_kr.json",
        b"{}",
        [(
            "block.other.brass_casing".to_owned(),
            LockEntry::new("Brass Casing", "황동 외장", Origin::Model, None),
        )],
    );
    let mut other = lane(
        "mods/other-2.0.jar!/assets/other/lang/en_us.json",
        &[("block.other.brass_casing", "Brass Casing")],
        &[],
    );
    other.namespace = "other".to_owned();
    let files = [
        lane(JAR, &[("block.create.brass_casing", "Brass Casing")], &[]),
        other,
    ];
    let previous = decide(&[source(Kind::Job, earlier)], &files);
    assert_eq!(previous.reused(), 2);
    let installed = previous.as_installed(&files);
    let rules =
        crate::sources::harvested_rules(&[], Vec::new(), &installed, "ko_kr", || false).unwrap();
    assert!(rules.is_empty(), "{rules:?}");
}

#[test]
fn a_shared_map_translation_keeps_the_rows_that_still_say_the_same() {
    const LIST: &str = "level.dat!/functions/story/story";
    let theirs = moru_core::output::FileOutput {
        source_path: LIST.into(),
        source: entries(&[
            ("intro#2.text", "Open the map"),
            ("intro#3.text", "%s coins"),
            ("intro#4.text", "Mira"),
            ("intro#5.text", "Turn back"),
        ]),
        fresh: entries(&[
            ("intro#2.text", "지도 열기"),
            ("intro#3.text", "동전"),
            ("intro#4.text", "Mira"),
            ("intro#5.text", "돌아가세요"),
        ]),
        ..Default::default()
    };
    let print = "1-0123456789abcdef";
    let pair = LangPair::new("en_us", "ko_kr");
    let model = Some("claude-code/haiku");
    let patch = Patch::new("Ruins", None, print, ("en_us", "ko_kr"), model, &[theirs]).unwrap();
    // The next release says one line otherwise.
    let own = LaneFile {
        path: LIST.into(),
        ..lane(
            LIST,
            &[
                ("intro#2.text", "Open the map"),
                ("intro#3.text", "%s coins"),
                ("intro#4.text", "Mira"),
                ("intro#5.text", "Do not turn back"),
            ],
            &[],
        )
    };
    let previous = Previous::of_map(&patch, std::slice::from_ref(&own), "2-other", &pair);
    // A broken placeholder is translated again, and a name stays a name.
    assert_eq!(
        kept(&previous, &own),
        entries(&[("intro#2.text", "지도 열기"), ("intro#4.text", "Mira")])
    );
    let row = previous.row(LIST, "intro#2.text").unwrap();
    assert_eq!(
        (row.origin, row.model.as_deref()),
        (Origin::Model, Some("anthropic/haiku"))
    );
    assert_eq!(previous.sources[0].rows, 2);
    let french = LangPair::new("en_us", "fr_fr");
    let other = Previous::of_map(&patch, std::slice::from_ref(&own), print, &french);
    assert_eq!(other.reused(), 0);
}
