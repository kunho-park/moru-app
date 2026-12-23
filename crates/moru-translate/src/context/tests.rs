use moru_core::batching::Entries;

use super::*;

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

fn shown(file: LaneFile) -> Vec<String> {
    in_order(&[file], &QuestOrder::default())
}

/// `heading: [note] key, …` of every scene.
fn in_order(files: &[LaneFile], order: &QuestOrder) -> Vec<String> {
    scenes(files, &[], order)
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
            ("attribute.name.mill.grit", "Grit"),
            ("attribute.name.mill.heft", "Heft"),
            (
                "attribute.name.mill.grit.desc",
                "How much dust you can take",
            ),
            ("attribute.name.mill.heft.desc", "How much you can carry"),
            ("death.attack.mill:cold", "%s froze"),
            ("dialogue.mill.miller.1", "Who goes there?"),
            ("dialogue.mill.miller.2", "Oh, you again"),
            ("guard.dialogue.night/1", "Halt!"),
            ("guard.farewell/1", "Off with you."),
            ("welcome/1", "Good morning."),
        ],
    ));
    assert_eq!(
        found,
        [
            "Things of the mod mill, each with the lines that explain it: [name] item.mill.hammer, [] item.mill.hammer.tooltip",
            "Names of the mod mill, all of the kind item: [] item.mill.lamp",
            "Things of the mod mill, each with the lines that explain it: [name] attribute.name.mill.grit, [] attribute.name.mill.grit.desc, [name] attribute.name.mill.heft, [] attribute.name.mill.heft.desc",
            "Interface and messages of the mod mill: [death.attack.cold] death.attack.mill:cold",
            "Dialogue `dialogue.mill.miller` of the mod mill, one of these lines at a time: [said by miller] dialogue.mill.miller.1, [said by miller] dialogue.mill.miller.2",
            "Dialogue `guard.dialogue.night` of the mod mill, one of these lines at a time: [said by guard] guard.dialogue.night/1",
            "Dialogue `guard.farewell` of the mod mill, one of these lines at a time: [said by guard] guard.farewell/1",
            "Dialogue `welcome` of the mod mill, one of these lines at a time: [said by somebody] welcome/1",
        ]
    );
}

/// A guide in a language file has its titles in one part of it and its texts
/// in another.
#[test]
fn titles_stand_with_the_text_they_are_of() {
    let topics = ["mill", "dam", "weir"];
    let rows: Vec<(String, &str)> = [
        ("guide.entry.", "", "Grain"),
        ("guide.entry.", ".description", "What it is made of"),
        ("guide.page.headline.", "", "Grain"),
        ("guide.page.text.", ".1", "Water turns the wheel."),
        ("gui.confirm.", "", "Done"),
    ]
    .into_iter()
    .flat_map(|(part, field, text)| {
        topics.map(|topic| (format!("mill.{part}{topic}{field}"), text))
    })
    .collect();
    let mut rows: Vec<(&str, &str)> = rows
        .iter()
        .map(|(key, text)| (key.as_str(), *text))
        .collect();
    rows.push(("mill.gui.other.mill", "Mill"));
    let found = shown(file(
        "mods/mill.jar!/assets/mill/lang/en_us.json",
        Handler::Language,
        &rows,
    ));
    let keys: Vec<&str> = found[0]
        .split("] ")
        .skip(1)
        .map(|row| row.split(',').next().unwrap_or(row))
        .collect();
    assert_eq!(
        keys[..5],
        [
            "mill.guide.entry.mill",
            "mill.guide.entry.mill.description",
            "mill.guide.page.headline.mill",
            "mill.guide.page.text.mill.1",
            "mill.gui.confirm.mill",
        ]
    );
    assert_eq!(keys.last(), Some(&"mill.gui.other.mill"));
}

#[test]
fn a_quest_comes_with_what_its_book_shows_beside_it() {
    let path = "config/ftbquests/quests/chapters/mill.snbt";
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(path).parent().unwrap()).unwrap();
    let chapter = r#"{ id: "C1", quests: [
        {
            icon: { id: "minecraft:iron_pickaxe", Count: 1 }
            id: "A1"
            tasks: [
                { id: "T1", type: "item", item: "mill:frost_hammer" }
                { id: "T2", type: "item", item: { id: "itemfilters:or" } }
                { id: "T3", type: "kill", entity: "minecraft:zombie" }
            ]
        }
        { icon: "ftbquests:book", id: "A2", tasks: [{ id: "T4", type: "checkmark" }] }
    ] }"#;
    std::fs::write(dir.path().join(path), chapter).unwrap();
    let rows = [
        ("quests[0].title", "Breaking the Ice"),
        ("quests[0].description[0]", "Go north."),
        ("quests[1].title", "Rest"),
    ];
    let files = [file(path, Handler::FtbQuests, &rows)];
    assert_eq!(
        in_order(&files, &QuestOrder::read(dir.path(), &files)),
        [
            "Quests of the chapter \"mill\": [title; its icon: iron pickaxe; \
             asks for: frost hammer, zombie] quests[0].title, [] quests[0].description[0], \
             [title] quests[1].title"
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

/// From Minecraft 1.21 on a book's texts stand apart from its quests, sorted
/// by IDs.
#[test]
fn texts_apart_from_their_quests_are_read_in_the_order_of_the_book() {
    let texts = file(
        "config/ftbquests/quests/lang/en_us.snbt",
        Handler::FtbQuests,
        &[
            ("chapter.00000000000000C1.title", "The Old Mill"),
            ("chapter.00000000000000C2.title", "The Harbour"),
            ("file.0000000000000001.title", "Lantern Bay"),
            ("quest.0A.title", "Never in a chapter"),
            ("quest.1111111111111111.quest_desc[0]", "All aboard!"),
            ("quest.2222222222222222.quest_desc[10]", "Good luck."),
            ("quest.2222222222222222.quest_desc[2]", "Take a lamp."),
            ("quest.2222222222222222.title", "Rats!"),
            ("quest.33333333333333AB.title", "Flour"),
            ("reward.6666666666666666.title", "Cheese"),
            ("task.44444444444444AF.title", "Find the ladder"),
            ("task.5555555555555555.title", "Go down"),
        ],
    );
    let dir = tempfile::tempdir().unwrap();
    let chapters = dir.path().join("config/ftbquests/quests/chapters");
    std::fs::create_dir_all(&chapters).unwrap();
    let mill = r#"{
        id: "00000000000000C1"
        images: [{ click: "", icon: { id: "minecraft:bread" } }]
        quests: [
            { id: "33333333333333AB", tasks: [{ id: "77", item: { id: "2222222222222222" } }] }
            {
                dependencies: ["33333333333333AB"]
                id: "2222222222222222"
                rewards: [{ id: "6666666666666666" }]
                tasks: [{ id: "5555555555555555" } { id: "44444444444444AF" }]
            }
        ]
    }"#;
    std::fs::write(chapters.join("a_mill.snbt"), mill).unwrap();
    let harbour = r#"{ id: "00000000000000C2", quests: [{ id: "1111111111111111" }] }"#;
    std::fs::write(chapters.join("b_harbour.snbt"), harbour).unwrap();
    std::fs::write(chapters.join("broken.snbt"), "{ id: ").unwrap();
    let files = [texts];
    assert_eq!(
        in_order(&files, &QuestOrder::read(dir.path(), &files)),
        [
            "Quests of the chapter \"The Old Mill\": [title] chapter.00000000000000C1.title, \
             [title] quest.33333333333333AB.title, [title] quest.2222222222222222.title, \
             [] quest.2222222222222222.quest_desc[2], [] quest.2222222222222222.quest_desc[10], \
             [task] task.5555555555555555.title, [task] task.44444444444444AF.title, \
             [reward] reward.6666666666666666.title",
            "Quests of the chapter \"The Harbour\": [title] chapter.00000000000000C2.title, \
             [] quest.1111111111111111.quest_desc[0]",
            "Quests: [title] file.0000000000000001.title, [title] quest.0A.title",
        ]
    );
    // Without the pack at least the rows of a quest stay together.
    let apart = in_order(&files, &QuestOrder::default());
    assert_eq!(apart.len(), 1);
    let quest = "[title] quest.2222222222222222.title, [] quest.2222222222222222.quest_desc[2], \
                 [] quest.2222222222222222.quest_desc[10]";
    assert!(
        apart[0].starts_with("Quests: ") && apart[0].contains(quest),
        "{apart:?}"
    );
}

#[test]
fn a_piece_of_a_line_says_which_it_is() {
    let rows = [
        ("quests[0].title", "The Mill"),
        ("quests[0].description[0]::jsonseg[0]", "Read the "),
        ("quests[0].description[0]::jsonseg[1]", "guide"),
        ("quests[0].description[1]", "Then come back."),
    ];
    assert_eq!(
        shown(file(
            "config/ftbquests/quests/mill.snbt",
            Handler::FtbQuests,
            &rows
        )),
        ["Quests of the chapter \"mill\": [title] quests[0].title, \
          [piece 1 of 2] quests[0].description[0]::jsonseg[0], \
          [piece 2 of 2] quests[0].description[0]::jsonseg[1], [] quests[0].description[1]"]
    );
}
