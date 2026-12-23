//! Authored loot tables in the shapes of the vanilla generator's output for
//! 1.20.1 (`set_nbt`), 1.21.1 (flattened components) and 1.21.5 (components).

use super::{apply, extract, partly, round_trip};
use crate::parsers::Entries;

const LEGACY: &str = "mods/harbor.jar!/data/harbor/loot_tables/chests/shipwreck.json";
const FLAT: &str = "mods/harbor.jar!/data/harbor/loot_table/chests/library.json";
const MODERN: &str = "datapacks/harbor/data/harbor/loot_table/chests/office.json";

fn keys(path: &str, source: &str) -> Vec<String> {
    extract(path, source.as_bytes())
        .unwrap()
        .into_keys()
        .collect()
}

#[test]
fn formatting_codes_and_placeholders_reach_the_lane_as_written() {
    let source = r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:paper","functions":[{"function":"minecraft:set_name","name":"§6Captain %s's §lMap"},{"function":"minecraft:set_lore","lore":["{\"text\":\"Found at %1$s, depth %2$d\"}"]}]}]}]}"#;
    let entries = extract(MODERN, source.as_bytes()).unwrap();
    assert_eq!(
        entries.values().collect::<Vec<_>>(),
        ["§6Captain %s's §lMap", "Found at %1$s, depth %2$d"]
    );
    for text in entries.values() {
        assert!(crate::placeholder::has_placeholder(text), "{text}");
    }
    round_trip(
        MODERN,
        source,
        &source
            .replace("§6Captain %s's §lMap", "§6%s 선장의 §l지도")
            .replace("Found at %1$s, depth %2$d", "%1$s, 깊이 %2$d에서 발견"),
        &[
            ("§6Captain %s's §lMap", "§6%s 선장의 §l지도"),
            ("Found at %1$s, depth %2$d", "%1$s, 깊이 %2$d에서 발견"),
        ],
    );
}

#[test]
fn legacy_set_nbt_names_lore_and_books_splice_through_every_escape() {
    let source = r#"{
  "type": "minecraft:chest",
  "pools": [
    {
      "bonus_rolls": 0.0,
      "entries": [
        {
          "type": "minecraft:item",
          "functions": [
            {
              "function": "minecraft:set_nbt",
              "tag": "{display:{Name:'{\"text\":\"Captain\\'s Log\",\"italic\":false}',Lore:['{\"text\":\"Water-stained\"}','{\"translate\":\"harbor.lore.sealed\"}']},title:\"The Last Voyage\",author:\"Captain Reyes\",pages:['{\"text\":\"Day 1: The sea is calm.\"}','[\"\",{\"text\":\"Day 2: \",\"bold\":true},{\"text\":\"Storm.\\\\nNo stars.\"}]'],generation:0}"
            }
          ],
          "name": "minecraft:written_book"
        },
        {
          "type": "minecraft:alternatives",
          "children": [
            {
              "type": "minecraft:item",
              "conditions": [{"condition": "minecraft:random_chance", "chance": 0.5}],
              "functions": [
                {"function": "minecraft:set_name", "name": {"text": "Rusty Key", "color": "gray"}},
                {"function": "minecraft:set_lore", "lore": [{"text": "Opens the hold"}, {"translate": "item.minecraft.tripwire_hook"}], "replace": false}
              ],
              "name": "minecraft:tripwire_hook"
            },
            {"type": "minecraft:empty", "weight": 2}
          ]
        }
      ],
      "functions": [{"function": "minecraft:set_count", "count": {"type": "minecraft:uniform", "min": 1.0, "max": 3.0}}],
      "rolls": 2.0
    }
  ],
  "functions": [{"function": "set_name", "name": "Salvage"}],
  "random_sequence": "harbor:chests/shipwreck"
}"#;
    let expected = r#"{
  "type": "minecraft:chest",
  "pools": [
    {
      "bonus_rolls": 0.0,
      "entries": [
        {
          "type": "minecraft:item",
          "functions": [
            {
              "function": "minecraft:set_nbt",
              "tag": "{display:{Name:'{\"text\":\"선장의 일지\",\"italic\":false}',Lore:['{\"text\":\"물에 젖음\"}','{\"translate\":\"harbor.lore.sealed\"}']},title:\"마지막 항해\",author:\"Captain Reyes\",pages:['{\"text\":\"1일: 바다는 \\\\\"잔잔\\\\\"해요.\"}','[\"\",{\"text\":\"2일: \",\"bold\":true},{\"text\":\"폭풍.\\\\n별이 없어요.\"}]'],generation:0}"
            }
          ],
          "name": "minecraft:written_book"
        },
        {
          "type": "minecraft:alternatives",
          "children": [
            {
              "type": "minecraft:item",
              "conditions": [{"condition": "minecraft:random_chance", "chance": 0.5}],
              "functions": [
                {"function": "minecraft:set_name", "name": {"text": "녹슨 열쇠", "color": "gray"}},
                {"function": "minecraft:set_lore", "lore": [{"text": "화물칸을 열어요"}, {"translate": "item.minecraft.tripwire_hook"}], "replace": false}
              ],
              "name": "minecraft:tripwire_hook"
            },
            {"type": "minecraft:empty", "weight": 2}
          ]
        }
      ],
      "functions": [{"function": "minecraft:set_count", "count": {"type": "minecraft:uniform", "min": 1.0, "max": 3.0}}],
      "rolls": 2.0
    }
  ],
  "functions": [{"function": "set_name", "name": "인양품"}],
  "random_sequence": "harbor:chests/shipwreck"
}"#;
    assert_eq!(
        keys(LEGACY, source),
        [
            "pools.0.entries.0.functions.0.tag.display.Name.0001",
            "pools.0.entries.0.functions.0.tag.display.Lore.0.0001",
            "pools.0.entries.0.functions.0.tag.title.0001",
            "pools.0.entries.0.functions.0.tag.pages.0.0001",
            "pools.0.entries.0.functions.0.tag.pages.1.0002",
            "pools.0.entries.0.functions.0.tag.pages.1.0003",
            "pools.0.entries.1.children.0.functions.0.name.0001",
            "pools.0.entries.1.children.0.functions.1.lore.0.0001",
            "functions.0.name.0001",
        ]
    );
    round_trip(
        LEGACY,
        source,
        expected,
        &[
            ("Captain's Log", "선장의 일지"),
            ("Water-stained", "물에 젖음"),
            ("The Last Voyage", "마지막 항해"),
            ("Day 1: The sea is calm.", "1일: 바다는 \"잔잔\"해요."),
            ("Day 2: ", "2일: "),
            ("Storm.\nNo stars.", "폭풍.\n별이 없어요."),
            ("Rusty Key", "녹슨 열쇠"),
            ("Opens the hold", "화물칸을 열어요"),
            ("Salvage", "인양품"),
        ],
    );
    let json: serde_json::Value = serde_json::from_str(expected).unwrap();
    assert!(
        json["pools"][0]["entries"][0]["functions"][0]["tag"]
            .as_str()
            .unwrap()
            .contains(r#"author:"Captain Reyes""#)
    );
}

#[test]
fn flattened_components_book_functions_and_inline_tables_keep_filtered_text_and_authors() {
    let source = r#"{
  "type": "minecraft:chest",
  "pools": [
    {
      "rolls": 1,
      "entries": [
        {
          "type": "minecraft:item",
          "name": "minecraft:written_book",
          "functions": [
            {
              "function": "minecraft:set_components",
              "components": {
                "minecraft:custom_name": "{\"text\":\"Field Notes\",\"italic\":false}",
                "minecraft:lore": ["\"Smells of ink\"", "{\"translate\":\"harbor.lore\"}"],
                "minecraft:written_book_content": {
                  "title": {"raw": "Notes", "filtered": "Notes"},
                  "author": "Ada",
                  "pages": ["\"The vault opens at dusk.\"", {"raw": "{\"text\":\"Bring a torch.\"}", "filtered": "{\"text\":\"Bring a torch.\"}"}]
                },
                "!minecraft:enchantments": {},
                "minecraft:custom_data": {"note": "Keep this"}
              }
            },
            {"function": "minecraft:set_written_book_pages", "pages": [{"text": "Appendix"}], "mode": "append"},
            {"function": "minecraft:set_book_cover", "title": "Notes, Vol. 2", "author": "Ada", "generation": 1},
            {"function": "minecraft:sequence", "functions": [{"function": "minecraft:set_name", "name": "Annotated", "target": "item_name"}]},
            {"function": "minecraft:filtered", "item_filter": {"items": "minecraft:written_book"}, "modifier": {"function": "minecraft:set_lore", "lore": [{"text": "Signed", "italic": false}], "mode": "append"}}
          ]
        },
        {
          "type": "minecraft:loot_table",
          "value": {"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "minecraft:paper", "functions": [{"function": "minecraft:set_name", "name": {"text": "Torn Page"}}]}]}]}
        },
        {
          "type": "minecraft:item",
          "name": "minecraft:writable_book",
          "functions": [{"function": "minecraft:set_writable_book_pages", "pages": ["Ask for Ada.", {"raw": "Pier 9", "filtered": "Pier 9"}], "mode": "replace_all"}]
        }
      ]
    }
  ]
}"#;
    let expected = r#"{
  "type": "minecraft:chest",
  "pools": [
    {
      "rolls": 1,
      "entries": [
        {
          "type": "minecraft:item",
          "name": "minecraft:written_book",
          "functions": [
            {
              "function": "minecraft:set_components",
              "components": {
                "minecraft:custom_name": "{\"text\":\"현장 기록\",\"italic\":false}",
                "minecraft:lore": ["\"잉크 냄새가 나요\"", "{\"translate\":\"harbor.lore\"}"],
                "minecraft:written_book_content": {
                  "title": {"raw": "기록", "filtered": "Notes"},
                  "author": "Ada",
                  "pages": ["\"금고는 해 질 녘에 열려요.\"", {"raw": "{\"text\":\"횃불을 챙겨요.\"}", "filtered": "{\"text\":\"Bring a torch.\"}"}]
                },
                "!minecraft:enchantments": {},
                "minecraft:custom_data": {"note": "Keep this"}
              }
            },
            {"function": "minecraft:set_written_book_pages", "pages": [{"text": "부록"}], "mode": "append"},
            {"function": "minecraft:set_book_cover", "title": "기록 2권", "author": "Ada", "generation": 1},
            {"function": "minecraft:sequence", "functions": [{"function": "minecraft:set_name", "name": "주석본", "target": "item_name"}]},
            {"function": "minecraft:filtered", "item_filter": {"items": "minecraft:written_book"}, "modifier": {"function": "minecraft:set_lore", "lore": [{"text": "서명됨", "italic": false}], "mode": "append"}}
          ]
        },
        {
          "type": "minecraft:loot_table",
          "value": {"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "minecraft:paper", "functions": [{"function": "minecraft:set_name", "name": {"text": "찢어진 쪽"}}]}]}]}
        },
        {
          "type": "minecraft:item",
          "name": "minecraft:writable_book",
          "functions": [{"function": "minecraft:set_writable_book_pages", "pages": ["에이다를 찾아요.", {"raw": "9번 부두", "filtered": "Pier 9"}], "mode": "replace_all"}]
        }
      ]
    }
  ]
}"#;
    assert_eq!(
        keys(FLAT, source),
        [
            "pools.0.entries.0.functions.0.components.custom_name.0001",
            "pools.0.entries.0.functions.0.components.lore.0.0001",
            "pools.0.entries.0.functions.0.components.written_book_content.title.0001",
            "pools.0.entries.0.functions.0.components.written_book_content.pages.0.0001",
            "pools.0.entries.0.functions.0.components.written_book_content.pages.1.0001",
            "pools.0.entries.0.functions.1.pages.0.0001",
            "pools.0.entries.0.functions.2.title.0001",
            "pools.0.entries.0.functions.3.functions.0.name.0001",
            "pools.0.entries.0.functions.4.modifier.lore.0.0001",
            "pools.0.entries.1.value.pools.0.entries.0.functions.0.name.0001",
            "pools.0.entries.2.functions.0.pages.0.0001",
            "pools.0.entries.2.functions.0.pages.1.0001",
        ]
    );
    round_trip(
        FLAT,
        source,
        expected,
        &[
            ("Field Notes", "현장 기록"),
            ("Smells of ink", "잉크 냄새가 나요"),
            ("Notes", "기록"),
            ("The vault opens at dusk.", "금고는 해 질 녘에 열려요."),
            ("Bring a torch.", "횃불을 챙겨요."),
            ("Appendix", "부록"),
            ("Notes, Vol. 2", "기록 2권"),
            ("Annotated", "주석본"),
            ("Signed", "서명됨"),
            ("Torn Page", "찢어진 쪽"),
            ("Ask for Ada.", "에이다를 찾아요."),
            ("Pier 9", "9번 부두"),
        ],
    );
}

#[test]
fn direct_components_from_1_21_5_translate_names_lore_and_pages() {
    let source = r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:written_book","functions":[{"function":"minecraft:set_components","components":{"minecraft:custom_name":{"text":"Ledger","color":"gold"},"minecraft:item_name":"Old Ledger","minecraft:lore":["Faded",{"text":"","extra":["Ink ",{"text":"smudged","italic":true}]}],"minecraft:written_book_content":{"title":"Ledger","author":"Bram","pages":[{"text":"Debts paid: none."},{"raw":"Debts owed: all.","filtered":"***"}]}}}]}]}]}"#;
    let expected = r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:written_book","functions":[{"function":"minecraft:set_components","components":{"minecraft:custom_name":{"text":"장부","color":"gold"},"minecraft:item_name":"낡은 장부","minecraft:lore":["바램",{"text":"","extra":["잉크가 ",{"text":"번졌어요","italic":true}]}],"minecraft:written_book_content":{"title":"장부","author":"Bram","pages":[{"text":"갚은 빚: 없음."},{"raw":"남은 빚: 전부.","filtered":"***"}]}}}]}]}]}"#;
    let prefix = "pools.0.entries.0.functions.0.components";
    assert_eq!(
        keys(MODERN, source),
        [
            "custom_name.0001",
            "item_name.0001",
            "lore.0.0001",
            "lore.1.0002",
            "lore.1.0003",
            "written_book_content.title.0001",
            "written_book_content.pages.0.0001",
            "written_book_content.pages.1.0001",
        ]
        .map(|key| format!("{prefix}.{key}"))
    );
    round_trip(
        MODERN,
        source,
        expected,
        &[
            ("Ledger", "장부"),
            ("Old Ledger", "낡은 장부"),
            ("Faded", "바램"),
            ("Ink ", "잉크가 "),
            ("smudged", "번졌어요"),
            ("Ledger", "장부"),
            ("Debts paid: none.", "갚은 빚: 없음."),
            ("Debts owed: all.", "남은 빚: 전부."),
        ],
    );
}

#[test]
fn book_and_quill_components_translate_raw_pages_only() {
    let source = r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:writable_book","functions":[{"function":"minecraft:set_components","components":{"minecraft:writable_book_content":{"pages":["Buy rope",{"raw":"Fix the sail","filtered":"***"},{"filtered":"Moderated"}]}}}]}]}]}"#;
    let prefix = "pools.0.entries.0.functions.0.components.writable_book_content.pages";
    assert_eq!(
        keys(MODERN, source),
        [format!("{prefix}.0.0001"), format!("{prefix}.1.0001")]
    );
    round_trip(
        MODERN,
        source,
        &source
            .replace("Buy rope", "밧줄 사기")
            .replace("Fix the sail", "돛 고치기"),
        &[("Buy rope", "밧줄 사기"), ("Fix the sail", "돛 고치기")],
    );
}

#[test]
fn item_modifiers_are_one_function_or_a_list() {
    round_trip(
        "data/harbor/item_modifiers/bless.json",
        r#"{"function":"minecraft:set_lore","lore":[{"text":"Blessed by the tide"}],"mode":"append"}"#,
        r#"{"function":"minecraft:set_lore","lore":[{"text":"물결의 축복"}],"mode":"append"}"#,
        &[("Blessed by the tide", "물결의 축복")],
    );
    let list = r#"[{"function":"minecraft:set_name","name":{"text":"Relic"}},{"function":"minecraft:set_count","count":2}]"#;
    assert_eq!(
        keys("data/harbor/item_modifier/relic.json", list),
        ["modifier.0.name.0001"]
    );
    round_trip(
        "data/harbor/item_modifier/relic.json",
        list,
        &list.replace("Relic", "유물"),
        &[("Relic", "유물")],
    );
}

#[test]
fn ids_translate_components_macros_and_unreadable_strings_are_left_alone() {
    let source = r#"{
  "pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "minecraft:compass", "functions": [
    {"function": "minecraft:set_name", "name": {"translate": "item.harbor.compass"}},
    {"function": "minecraft:set_lore", "lore": [{"keybind": "key.use"}, {"score": {"name": "@s", "objective": "depth"}}, {"text": "$(depth) m"}, {"text": "  "}]},
    {"function": "minecraft:set_nbt", "tag": "{display:{Name:'{bad'},HideFlags:1}"},
    {"function": "minecraft:set_nbt", "tag": "{display:"},
    {"function": "minecraft:set_components", "components": {"!minecraft:lore": {}, "minecraft:custom_data": {"label": "Do not translate"}, "minecraft:custom_name": "{not json"}},
    {"function": "minecraft:set_book_cover", "author": "Ada"},
    {"function": "minecraft:copy_name", "source": "block_entity"},
    {"function": "minecraft:reference", "name": "harbor:bless"}
  ]}]}]
}"#;
    assert!(extract(LEGACY, source.as_bytes()).unwrap().is_empty());
    let guesses = Entries::from([(
        "pools.0.entries.0.functions.0.name.0001".to_owned(),
        "나침반".to_owned(),
    )]);
    assert_eq!(
        apply(LEGACY, source.as_bytes(), &guesses).unwrap(),
        source.as_bytes()
    );
    assert!(extract(LEGACY, b"{\"pools\":[}").is_err());
    assert!(extract(LEGACY, b"\xff").is_err());
}

#[test]
fn book_strings_past_their_cap_and_plain_text_that_would_read_as_json_stay_original() {
    let source = r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:written_book","functions":[{"function":"minecraft:set_book_cover","title":"Tides","author":"Ada"},{"function":"minecraft:set_components","components":{"minecraft:custom_name":"Plain Name","minecraft:lore":["Line"]}},{"function":"minecraft:set_writable_book_pages","pages":["Note"]}]}]}]}"#;
    let mut translated = extract(FLAT, source.as_bytes()).unwrap();
    assert_eq!(translated.len(), 4);
    let long_page = "쪽".repeat(1025);
    let values = [
        "밀물과 썰물이 오가는 바다에 관한 아주 길고 자세한 기록이에요",
        "{\"text\":\"이름\"}",
        "[\"줄\"]",
        &long_page,
    ];
    for (value, translation) in translated.values_mut().zip(values) {
        *value = translation.to_owned();
    }
    assert!(values[0].encode_utf16().count() > 32);
    let keys: Vec<String> = translated.keys().cloned().collect();
    assert_eq!(
        partly(FLAT, source.as_bytes(), &translated),
        (source.as_bytes().to_vec(), keys.clone())
    );
    *translated.get_index_mut(0).unwrap().1 = "밀물".to_owned();
    *translated.get_index_mut(2).unwrap().1 = "[줄] 하나".to_owned();
    *translated.get_index_mut(3).unwrap().1 = "쪽".repeat(1024);
    let (bytes, refused) = partly(FLAT, source.as_bytes(), &translated);
    assert_eq!(refused, keys[1..2]);
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap(),
        source
            .replace(r#""title":"Tides""#, r#""title":"밀물""#)
            .replace(r#"["Line"]"#, r#"["[줄] 하나"]"#)
            .replace(r#"["Note"]"#, &format!(r#"["{}"]"#, "쪽".repeat(1024)))
    );
}
