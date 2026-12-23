use moru_core::batching::Entries;

use super::*;

#[test]
fn a_sentence_wrapped_into_lines_is_one_text_and_a_list_is_not() {
    let on = |lines: &[&str]| {
        let keys: Vec<String> = (0..lines.len())
            .map(|n| format!("quests[0].description[{n}]"))
            .collect();
        let rows: Vec<(&str, &str)> = keys
            .iter()
            .map(String::as_str)
            .zip(lines.iter().copied())
            .collect();
        goes_on(&rows)
    };
    assert_eq!(
        on(&[
            "Before we can enter the &6Mill&f, We need",
            "To find the key and the",
            "Old lamp!"
        ]),
        [true, true, false]
    );
    assert_eq!(on(&["Bring the lamp.", "Then come back."]), [false, false]);
    // Colours of a whole line stay with the line, those of words with them.
    assert_eq!(
        on(&["&7We need the dust", "&7from the cellar."]),
        [true, false]
    );
    assert_eq!(
        on(&["We need the &dmagic dust&f", "from the &cCellar&f."]),
        [false, false]
    );
    assert_eq!(
        on(&[
            "The Miller: 7-10 coins",
            "The Baker: 4-7 coins",
            "Ask them nicely."
        ]),
        [false, false, false]
    );
    assert_eq!(
        on(&["Frost Hammer", "Frost Lamp", "Old Key"]),
        [false, false, false]
    );
    assert_eq!(
        on(&["이 열쇠로 오래된 방앗간의 문을", "열 수 있습니다."]),
        [true, false]
    );
    // Pieces of one line in different styles, and another field.
    let rows = [
        ("description[0]::jsonseg[0]", "Find the "),
        ("description[0]::jsonseg[1]", "key."),
        ("description[1]", "Find the"),
        ("title", "Old Key"),
    ];
    assert_eq!(goes_on(&rows), [true, false, false, false]);
}

fn file(path: &str, handler: Handler, rows: &[(&str, &str)]) -> LaneFile {
    let rows = rows
        .iter()
        .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()));
    LaneFile {
        path: path.into(),
        handler: handler.name().into(),
        namespace: String::new(),
        source: rows.collect::<Entries>(),
        existing: Entries::new(),
    }
}

/// `heading: [note] key, …` of every scene.
fn shown(file: LaneFile) -> Vec<String> {
    scenes(&[file], &[])
        .into_iter()
        .map(|scene| {
            let rows = scene.rows.iter().enumerate().map(|(at, row)| {
                let note = scene.notes.get(at).map_or("", String::as_str);
                format!("[{note}] {}", row.key)
            });
            format!("{}: {}", scene.about, rows.collect::<Vec<_>>().join(", "))
        })
        .collect()
}

#[test]
fn a_mods_rows_stand_with_what_they_are_about() {
    let found = shown(file(
        "mods/mill.jar!/assets/mill/lang/en_us.json",
        Handler::Language,
        &[
            ("item.mill.hammer.tooltip", "Hits hard and then some more."),
            ("item.mill.hammer", "Frost Hammer"),
            ("item.mill.lamp", "Frost Lamp"),
            ("death.attack.mill:cold", "%s froze"),
            ("dialogue.mill.miller.1", "Who goes there?"),
            ("dialogue.mill.miller.2", "Oh, you again"),
        ],
    ));
    assert_eq!(
        found,
        [
            "Things of the mod mill, each with the lines that explain it: [name] item.mill.hammer, [] item.mill.hammer.tooltip",
            "Names of the mod mill, all of the kind item: [] item.mill.lamp",
            "Interface and messages of the mod mill: [death.attack.cold] death.attack.mill:cold",
            "Dialogue `dialogue.mill.miller` of the mod mill, one of these lines at a time: [] dialogue.mill.miller.1, [] dialogue.mill.miller.2",
        ]
    );
}

#[test]
fn a_quest_is_its_title_its_text_in_order_and_its_tasks() {
    let found = shown(file(
        "config/ftbquests/quests/chapters/old_mill.snbt",
        Handler::FtbQuests,
        &[
            ("quests[0].description[10]", "Good luck."),
            ("quests[0].description[2]", "Take a lamp."),
            ("quests[0].tasks[0].title", "Enter the mill"),
            ("quests[0].title", "Rats!"),
            ("title", "The Old Mill"),
        ],
    ));
    assert_eq!(
        found,
        [
            "Quests of the chapter \"The Old Mill\": [title] title, [title] quests[0].title, [] quests[0].description[2], [] quests[0].description[10], [task] quests[0].tasks[0].title"
        ]
    );
}
