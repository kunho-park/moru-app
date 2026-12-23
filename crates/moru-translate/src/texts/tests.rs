use moru_core::batching::Entries;

use super::*;

const QUESTS: &str = "config/ftbquests/quests/chapters/mill.snbt";

fn file(source: &[(&str, &str)], existing: &[(&str, &str)]) -> LaneFile {
    let entries = |rows: &[(&str, &str)]| -> Entries {
        let rows = rows.iter();
        rows.map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect()
    };
    LaneFile {
        path: QUESTS.into(),
        handler: "ftbquests".into(),
        namespace: String::new(),
        source: entries(source),
        existing: entries(existing),
    }
}

const LINES: [(&str, &str); 4] = [
    ("title", "The Mill"),
    ("description[0]", "Bring the &6Lamp&f to the"),
    ("description[1]", "old mill before dusk."),
    ("description[2]", "It is dark there."),
];

#[test]
fn the_lines_of_a_text_are_one_row_unless_somebody_settled_some_of_them() {
    let shown = |own: &[(&str, &str)], held: &[&str]| -> Vec<(String, String)> {
        let files = [file(&LINES, own)];
        let texts = Texts::of(&files, "ko_kr", |_, key, _| held.contains(&key));
        let rows = texts.files[0].source.iter();
        rows.map(|(key, text)| (key.clone(), text.clone()))
            .collect()
    };
    let whole = [
        ("title", "The Mill"),
        (
            "description[0]",
            "Bring the &6Lamp&f to the\nold mill before dusk.",
        ),
        ("description[2]", "It is dark there."),
    ]
    .map(|(key, text)| (key.to_owned(), text.to_owned()));
    assert_eq!(shown(&[], &[]), whole);
    assert_eq!(shown(&[], &["description[0]", "description[1]"]), whole);
    assert_eq!(shown(&[], &["description[1]"]).len(), 4);
    assert_eq!(shown(&[("description[0]", "&6등불&f을")], &[]).len(), 4);
    // The pack's own of every line is the text's.
    let own = [
        ("description[0]", "해 지기 전에 &6등불&f을"),
        ("description[1]", "낡은 방앗간으로."),
    ];
    let files = [file(&LINES, &own)];
    let texts = Texts::of(&files, "ko_kr", |_, _, _| false);
    let joined = &texts.files[0];
    assert_eq!(
        joined.existing["description[0]"],
        "해 지기 전에 &6등불&f을\n낡은 방앗간으로."
    );
    assert_eq!(texts.lines(QUESTS).unwrap()["description[0]"].len(), 2);
    assert_eq!(texts.rows[0].source.len(), 4);
}

#[test]
fn a_text_goes_back_into_its_rows_or_not_at_all() {
    let keys = ["description[0]", "description[1]"].map(str::to_owned);
    let source = "Bring the &6Lamp&f to the\nold mill before dusk.";
    let row = Row {
        file: QUESTS,
        rule: RowRule::of(QUESTS),
        key: &keys[0],
        source,
        lines: &keys,
    };
    // The lamp and its colour came into the second line.
    let said = "해 지기 전에 낡은 방앗간으로\n&6등불&f을 가져오세요.";
    assert_eq!(row.refusals(said), Vec::<String>::new());
    let rows = row.split(said).unwrap();
    assert_eq!(
        rows[1],
        (
            "description[1]",
            "old mill before dusk.",
            "&6등불&f을 가져오세요."
        )
    );
    assert_eq!(row.journaled(said).len(), 2);
    // The checks see one text, wherever its colour went.
    let (had, has) = row.beside(said).unwrap();
    assert_eq!(had, "Bring the &6Lamp&f to the old mill before dusk.");
    assert_eq!(has, "해 지기 전에 낡은 방앗간으로 &6등불&f을 가져오세요.");
    for wrong in ["&6등불&f을 가져오세요.", "해 지기 전에\n "] {
        assert!(!row.refusals(wrong).is_empty(), "{wrong}");
    }
    assert_eq!(row.split("한 줄"), None);
    let first = |key: &str, _: &str| (key == "description[0]").then_some("&6등불&f을");
    assert_eq!(row.whole(first), None);

    let entry = |status, text: &str| EntryResult {
        file: QUESTS.into(),
        key: "description[0]".into(),
        source_text: source.into(),
        translated_text: Some(text.into()),
        status,
        errors: Vec::new(),
    };
    let keys = ["description[0]", "description[1]"].map(str::to_owned);
    let rows = into_rows(entry(EntryStatus::Passed, said), &keys);
    let rows: Vec<_> = rows
        .iter()
        .map(|row| (row.key.as_str(), row.translated_text.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            ("description[0]", Some("해 지기 전에 낡은 방앗간으로")),
            ("description[1]", Some("&6등불&f을 가져오세요.")),
        ]
    );
    let failed = into_rows(entry(EntryStatus::Failed, "한 줄"), &keys);
    assert!(failed.iter().all(|row| row.translated_text.is_none()));
    assert_eq!(failed[1].source_text, "old mill before dusk.");
}
