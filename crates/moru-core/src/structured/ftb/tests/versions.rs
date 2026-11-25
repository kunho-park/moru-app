//! Authored sample quests following the actual writers, not modpack prose.
//! FTBTeam/FTB-Quests upstream:
//! - 1.12 @ 85b7652bd69f3bc4c03ba9ba24909ddea0605a53 (1202.9.0): QuestFile,
//!   QuestObjectBase.loadText, Quest.writeData, Chapter.writeData, util/SNBT.
//! - 1.20.1/main @ a74ee04bf80e7fba2c8475112a07ace4a4abd0a6 (2001.4.22):
//!   BaseQuestFile.writeDataFull, Chapter, Quest, QuestLink, ChapterImage.
//! - 1.21.1/main @ c4e3bac40eb303ac58ecef45642c639042fa3ab2 (2101.1.39):
//!   BaseQuestFile, TranslationManager, TranslationTable, TranslationKey.

use super::super::legacy_ftb_data;
use super::{Entries, apply, entries, extract, nbt, nbt_string, tag};

const LEGACY_INDEX: &str = "config/ftbquests/normal/chapters/index.snbt";
const LEGACY_CHAPTER: &str = "config/ftbquests/normal/chapters/1a000020/chapter.snbt";
const LEGACY_QUEST: &str = "config/ftbquests/normal/chapters/1a000020/8b000021.snbt";
const LEGACY_NBT: &str = "config/ftbquests/normal/chapters/1a000020/8b000021.nbt";
const MODERN_CHAPTER: &str = "config/ftbquests/quests/chapters/copper.snbt";
const MODERN_DATA: &str = "config/ftbquests/quests/data.snbt";
const MODERN_GROUPS: &str = "config/ftbquests/quests/chapter_groups.snbt";
const MONOLITH: &str = "config/ftbquests/quests/lang/ja_jp.snbt";

fn rewrite(path: &str, source: &str, change: &Entries, edits: &[(&str, &str)]) -> Vec<u8> {
    let output = apply(path, source.as_bytes(), change).unwrap();
    let mut expected = source.to_owned();
    for &(original, translated) in edits {
        assert_eq!(
            expected.matches(original).count(),
            1,
            "fixture edit is unambiguous"
        );
        expected = expected.replacen(original, translated, 1);
    }
    assert_eq!(output, expected.as_bytes());
    output
}

#[test]
fn legacy_binary_precedence_needs_an_exact_book_object_path() {
    for path in [
        LEGACY_INDEX,
        LEGACY_CHAPTER,
        LEGACY_QUEST,
        LEGACY_NBT,
        r"instance\config\ftbquests\expert\file.NBT",
        "config/ftbquests/expert/reward_tables/8a000023.snbt",
        "config/ftbquests/expert/reward_tables/index.nbt",
    ] {
        assert!(legacy_ftb_data(path), "{path}");
    }
    for path in [
        MODERN_CHAPTER,
        MODERN_DATA,
        MODERN_GROUPS,
        MONOLITH,
        "config/ftbquests/normal/chapters/1a000020/8b000021.snbt.nbt",
        "config/ftbquests/normal/chapters/1a000020/folder/8b000021.nbt",
        "config/ftbquests/normal/chapters/1a000020//8b000021.nbt",
        "config/ftbquests//chapters/1a000020/8b000021.nbt",
        "config/ftbquests/normal/chapters/index.snbt/extra.nbt",
        "config/ftbquests/normal/text/en_us/8b000021.txt",
    ] {
        assert!(!legacy_ftb_data(path), "{path}");
    }
}

#[test]
fn v1_12_2_split_files_keep_8_hex_paths_int_groups_and_object_uids() {
    let index = r#"{ index: ["00000020", "1a000020"] }"#;
    assert!(extract(LEGACY_INDEX, index.as_bytes()).unwrap().is_empty());
    assert_eq!(
        apply(LEGACY_INDEX, index.as_bytes(), &Entries::new()).unwrap(),
        index.as_bytes()
    );
    let old_index = b"{ index: [I; 32, 436207648] }";
    assert!(extract(LEGACY_INDEX, old_index).unwrap().is_empty());
    assert_eq!(
        apply(LEGACY_INDEX, old_index, &Entries::new()).unwrap(),
        old_index
    );

    let chapter = r#"{
    title: "Foundry Basics",
    icon: "minecraft:brick_block",
    description: ["Shape your first ingot", "{sample.chapter.tip}"],
    always_invisible: 0b,
    group: 32,
    default_quest_shape: ""
}"#;
    assert_eq!(
        extract(LEGACY_CHAPTER, chapter.as_bytes()).unwrap(),
        entries([
            ("title", "Foundry Basics"),
            ("description[0]", "Shape your first ingot"),
        ])
    );
    let out = rewrite(
        LEGACY_CHAPTER,
        chapter,
        &entries([("description[0]", "첫 주괴를 만드세요")]),
        &[("Shape your first ingot", "첫 주괴를 만드세요")],
    );
    assert_eq!(
        extract(LEGACY_CHAPTER, &out).unwrap()["description[0]"],
        "첫 주괴를 만드세요"
    );

    let quest = r#"{
    title: "{quests.8b000021.title}",
    x: 7.5d,
    y: -5.5d,
    description: "Start hammering",
    text: ["{sample.quest.recipe}", "Craft \"plates\" & rods at {sample.station}.", ""],
    dependencies: ["62d00011"],
    tasks: [{
        uid: "c7d80010",
        type: "item",
        title: "Collect blocks",
        items: [{ item: "minecraft:brick_block" }]
    }],
    rewards: [{ uid: "519e0015", type: "command", command: "/say unchanged" }]
}"#;
    assert_eq!(
        extract(LEGACY_QUEST, quest.as_bytes()).unwrap(),
        entries([
            ("description", "Start hammering"),
            ("text[1]", "Craft \"plates\" & rods at {sample.station}."),
            ("tasks[0].title", "Collect blocks"),
        ])
    );
    let out = rewrite(
        LEGACY_QUEST,
        quest,
        &entries([
            ("title", "Do not replace the lang lookup"),
            ("description", "망치질 시작"),
            ("text[0]", "Do not replace the fallback key"),
            ("text[1]", "{sample.station}에서 \"판\" & 막대를 만드세요."),
            ("tasks[0].uid", "Do not replace the task ID"),
            ("rewards[0].command", "/say not written"),
        ]),
        &[
            ("Start hammering", "망치질 시작"),
            (
                r#"Craft \"plates\" & rods at {sample.station}."#,
                r#"{sample.station}에서 \"판\" & 막대를 만드세요."#,
            ),
        ],
    );
    assert_eq!(
        extract(LEGACY_QUEST, &out).unwrap()["text[1]"],
        "{sample.station}에서 \"판\" & 막대를 만드세요."
    );
    for bad in ["Dropped lookup", "Changed {sample.other}"] {
        assert!(apply(LEGACY_QUEST, quest.as_bytes(), &entries([("text[1]", bad)])).is_err());
    }
    assert!(
        apply(
            LEGACY_QUEST,
            quest.as_bytes(),
            &entries([("description", "First\nSecond")])
        )
        .is_err()
    );
    assert!(extract(LEGACY_QUEST, br#"{title: "First\nSecond"}"#).is_err());
}

#[test]
fn v1_12_2_external_text_keeps_sections_fallback_and_line_coordinates() {
    let source_path = "config/ftbquests/expert/text/ja_jp/8b000021.txt";
    let target_path = "config/ftbquests/expert/text/ko_kr/8b000021.txt";
    let source = concat!(
        "Pack notes stay here\r\n",
        "[title]\r\nSuperseded title\r\n",
        "[description]\r\n\r\nTap the button\r\nNot visible as the subtitle\r\n",
        "[title]\r\n\r\nCopper Inventory\r\nNot visible as the title\r\n",
        "[unknown]\r\nKeep this raw value\r\n",
        "[text]\r\n\r\nFind a copper vein.\r\n\r\nCraft a tool.\r\n\r\n",
        "[text]\r\n\r\n", // An empty duplicate does not override the useful section.
    );
    assert_eq!(
        extract(source_path, source.as_bytes()).unwrap(),
        entries([
            ("description", "Tap the button"),
            ("title", "Copper Inventory"),
            ("text[0]", "Find a copper vein."),
            ("text[2]", "Craft a tool."),
        ])
    );
    let translated = entries([
        ("description", "버튼을 누르세요"),
        ("title", "구리 보관함"),
        ("text[2]", "도구를 만드세요."),
    ]);
    let output = rewrite(
        source_path,
        source,
        &translated,
        &[
            ("Tap the button", "버튼을 누르세요"),
            ("Copper Inventory", "구리 보관함"),
            ("Craft a tool.", "도구를 만드세요."),
        ],
    );
    let reparsed = extract(target_path, &output).unwrap();
    assert_eq!(reparsed["title"], "구리 보관함");
    assert_eq!(reparsed["text[0]"], "Find a copper vein.");
    assert_eq!(reparsed["text[2]"], "도구를 만드세요.");
    for not_a_line in ["[title]", "One\r\nTwo", ""] {
        assert!(
            apply(
                source_path,
                source.as_bytes(),
                &entries([("text[0]", not_a_line)])
            )
            .is_err()
        );
    }
    assert!(
        extract(
            "config/ftbquests/expert/text/ja_jp/notes.txt",
            source.as_bytes()
        )
        .is_err()
    );
}

#[test]
fn v1_12_2_legacy_raw_and_gzip_nbt_keep_unnamed_root_and_quest_types() {
    fn fixture(title: &str) -> Vec<u8> {
        let mut data = Vec::new();
        tag(&mut data, 10, ""); // Minecraft named TAG_Compound with an empty name.
        tag(&mut data, 6, "x");
        data.extend(7.5_f64.to_be_bytes());
        tag(&mut data, 6, "y");
        data.extend((-5.5_f64).to_be_bytes());
        tag(&mut data, 8, "title");
        nbt_string(&mut data, title.as_bytes());
        tag(&mut data, 8, "description");
        nbt_string(&mut data, b"A subtitle");
        tag(&mut data, 9, "text");
        data.extend([8, 0, 0, 0, 2]);
        nbt_string(&mut data, b"Craft a tool");
        nbt_string(&mut data, b"{sample.quest.tip}");
        tag(&mut data, 11, "dependencies");
        data.extend(1_i32.to_be_bytes());
        data.extend(0x62d00011_i32.to_be_bytes());
        data.push(0);
        data
    }
    let source = fixture("Chisel a block");
    let compressed = nbt::deflate(&source).unwrap();
    for (input, compressed) in [(&source, false), (&compressed, true)] {
        assert_eq!(
            extract(LEGACY_NBT, input).unwrap(),
            entries([
                ("title", "Chisel a block"),
                ("description", "A subtitle"),
                ("text[0]", "Craft a tool"),
            ])
        );
        let out = apply(LEGACY_NBT, input, &entries([("title", "블록 조각하기")])).unwrap();
        assert_eq!(extract(LEGACY_NBT, &out).unwrap()["title"], "블록 조각하기");
        let raw = if compressed {
            nbt::inflate(&out).unwrap()
        } else {
            out
        };
        assert_eq!(raw, fixture("블록 조각하기"));
    }
}

#[test]
fn v1_20_1_inline_subtitles_descriptions_tooltips_and_links_keep_ids_and_positions() {
    let chapter = r#"{
  filename: "copper"
  group: "00000000000000A1"
  id: "00000000000000A2"
  order_index: 2
  title: "Copper Smelting"
  subtitle: ["From ore to ingots", "{sample.chapter.sub}"]
  images: [{
    hover: ["Alloy diagram"]
    image: "sample:textures/quests/alloy.png"
    click: "https://example.invalid/guide"
    x: -1.25d
    y: 0.75d
    width: 2.0d
    height: 1.0d
    rotation: 0.0d
  }]
  quests: [{
    id: "00000000000000A3"
    x: 1.0d
    y: -2.0d
    subtitle: "Heat the furnace"
    description: [
      "{sample.quest.instructions}"
      "&#345ABCUse {sample.tool.name} now"
      "{@pagebreak}"
    ]
    tasks: [{ id: "00000000000000A4", type: "item", item: "minecraft:copper_ingot", title: "Make an ingot" }]
    rewards: [{ id: "00000000000000A5", type: "toast", description: "Smelting complete" }]
  }]
  quest_links: [{
    id: "00000000000000A6"
    linked_quest: "00000000000000A3"
    x: 4.5d
    y: -2.0d
    title: "Return to the furnace"
  }]
}"#;
    assert_eq!(
        extract(MODERN_CHAPTER, chapter.as_bytes()).unwrap(),
        entries([
            ("title", "Copper Smelting"),
            ("subtitle[0]", "From ore to ingots"),
            ("images[0].hover[0]", "Alloy diagram"),
            ("quests[0].subtitle", "Heat the furnace"),
            (
                "quests[0].description[1]",
                "&#345ABCUse {sample.tool.name} now"
            ),
            ("quests[0].tasks[0].title", "Make an ingot"),
            ("quests[0].rewards[0].description", "Smelting complete"),
            ("quest_links[0].title", "Return to the furnace"),
        ])
    );
    let out = rewrite(
        MODERN_CHAPTER,
        chapter,
        &entries([
            ("subtitle[0]", "광석에서 주괴까지"),
            (
                "quests[0].description[1]",
                "&#345ABC지금 {sample.tool.name}을 쓰세요",
            ),
            ("quests[0].description[2]", "Do not write the page break"),
            ("quest_links[0].title", "화로로 돌아가기"),
            ("quest_links[0].linked_quest", "Do not change the target"),
            ("images[0].hover[0]", "합금 배치도"),
            ("images[0].click", "Do not change the URL"),
        ]),
        &[
            ("From ore to ingots", "광석에서 주괴까지"),
            (
                "&#345ABCUse {sample.tool.name} now",
                "&#345ABC지금 {sample.tool.name}을 쓰세요",
            ),
            ("Return to the furnace", "화로로 돌아가기"),
            ("Alloy diagram", "합금 배치도"),
        ],
    );
    assert_eq!(
        extract(MODERN_CHAPTER, &out).unwrap()["quest_links[0].title"],
        "화로로 돌아가기"
    );
    assert_eq!(
        extract(MODERN_CHAPTER, &out).unwrap()["images[0].hover[0]"],
        "합금 배치도"
    );
    assert!(
        apply(
            MODERN_CHAPTER,
            chapter.as_bytes(),
            &entries([(
                "quests[0].description[1]",
                "&#FF0000지금 {sample.tool.name}을 쓰세요"
            ),]),
        )
        .is_err()
    );

    let groups = r#"{ chapter_groups: [{ id: "00000000000000A1", title: "Alloys" }] }"#;
    let out = rewrite(
        MODERN_GROUPS,
        groups,
        &entries([("chapter_groups[0].title", "합금")]),
        &[("Alloys", "합금")],
    );
    assert_eq!(
        extract(MODERN_GROUPS, &out).unwrap()["chapter_groups[0].title"],
        "합금"
    );
    let data =
        r#"{ version: 13, lock_message: "Unlock the foundry", default_quest_shape: "circle" }"#;
    let out = rewrite(
        MODERN_DATA,
        data,
        &entries([("lock_message", "주조소 잠금 해제")]),
        &[("Unlock the foundry", "주조소 잠금 해제")],
    );
    assert_eq!(
        extract(MODERN_DATA, &out).unwrap()["lock_message"],
        "주조소 잠금 해제"
    );
}

#[test]
fn v1_21_1_native_snbt_lang_table_joins_objects_by_type_and_16_hex_id() {
    let chapter = r#"{
  filename: "copper"
  id: "00000000000000A2"
  group: "00000000000000A1"
  order_index: 2
  icon: { id: "minecraft:compass", components: { "minecraft:custom_name": "Survey compass" } }
  images: [{
    id: "00000000000000A7"
    image: "sample:textures/quests/alloy.png"
    click_action: "open_uri:https://example.invalid/guide"
    x: -1.0d
    y: 2.0d
    height: 2.5d
    width: 4.0d
    rotation: 0.0d
  }]
  quests: [{
    id: "00000000000000A3"
    tasks: [{ id: "00000000000000A4", type: "checkmark" }]
    rewards: [{ id: "00000000000000A5", type: "item", item: { id: "minecraft:gold_nugget" } }]
    x: 1.0d
    y: -2.0d
  }]
  quest_links: [{ id: "00000000000000A6", linked_quest: "00000000000000A3", x: 3.0d, y: -1.0d }]
}"#;
    assert!(
        extract(MODERN_CHAPTER, chapter.as_bytes())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        apply(
            MODERN_CHAPTER,
            chapter.as_bytes(),
            &entries([("quests[0].title", "Not inline")])
        )
        .unwrap(),
        chapter.as_bytes()
    );
    let settings = br#"{ version: 13, fallback_locale: "ja_jp", lock_message: "" }"#;
    assert!(extract(MODERN_DATA, settings).unwrap().is_empty());

    let source = r#"{
  file.0000000000000001.title: "合金の手引き"
  chapter_group.00000000000000A1.title: "製錬"
  chapter.00000000000000A2.title: "銅の章"
  chapter.00000000000000A2.chapter_subtitle: ["採掘と精錬"]
  quest.00000000000000A3.title: "銅インゴット"
  quest.00000000000000A3.quest_subtitle: "銅を溶かす"
  quest.00000000000000A3.quest_desc: ["炉を使う", "", "{@pagebreak}", "銅を入れる"]
  task.00000000000000A4.title: "完了を確認"
  reward.00000000000000A5.title: "金のかけら"
  quest_link.00000000000000A6.title: "銅に戻る"
  image.00000000000000A7.title: "合金の図"
  reward_table.00000000000000A8.title: "道具の賞品"
}"#;
    let found = extract(MONOLITH, source.as_bytes()).unwrap();
    assert_eq!(
        found,
        entries([
            ("file.0000000000000001.title", "合金の手引き"),
            ("chapter_group.00000000000000A1.title", "製錬"),
            ("chapter.00000000000000A2.title", "銅の章"),
            ("chapter.00000000000000A2.chapter_subtitle[0]", "採掘と精錬"),
            ("quest.00000000000000A3.title", "銅インゴット"),
            ("quest.00000000000000A3.quest_subtitle", "銅を溶かす"),
            ("quest.00000000000000A3.quest_desc[0]", "炉を使う"),
            ("quest.00000000000000A3.quest_desc[3]", "銅を入れる"),
            ("task.00000000000000A4.title", "完了を確認"),
            ("reward.00000000000000A5.title", "金のかけら"),
            ("quest_link.00000000000000A6.title", "銅に戻る"),
            ("image.00000000000000A7.title", "合金の図"),
            ("reward_table.00000000000000A8.title", "道具の賞品"),
        ])
    );
    let replacements = entries([
        ("quest.00000000000000A3.quest_desc[3]", "구리를 넣으세요"),
        ("quest_link.00000000000000A6.title", "구리로 돌아가기"),
        ("image.00000000000000A7.title", "합금 배치도"),
    ]);
    let expected = [
        ("銅を入れる", "구리를 넣으세요"),
        ("銅に戻る", "구리로 돌아가기"),
        ("合金の図", "합금 배치도"),
    ];
    for path in [
        MONOLITH,
        "config/ftbquests/quests/lang/ja_jp/chapters/copper.snbt",
    ] {
        // Split SNBT is also shipped by packs; the pinned upstream reader
        // reads the monolith. Reapplication does not convert either layout.
        assert_eq!(extract(path, source.as_bytes()).unwrap(), found);
        let output = rewrite(path, source, &replacements, &expected);
        let actual = extract(path, &output).unwrap();
        for (key, value) in &replacements {
            assert_eq!(&actual[key], value);
        }
    }
}
