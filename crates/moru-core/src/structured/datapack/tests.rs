use super::{accepts, extract, work_only_with_text};
use crate::handlers::Handler;
use crate::parsers::Entries;

mod loot;
mod structure;

const LEGACY_FUNCTION: &str = "data/trail/functions/vault.mcfunction";
const MODERN_FUNCTION: &str = "datapacks/trail.zip!/data/trail/function/vault.mcfunction";

fn apply(path: &str, bytes: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    crate::structured::written(Handler::Datapack, path, bytes, translated)
}

/// The file as written, and the refused slots.
fn partly(path: &str, bytes: &[u8], translated: &Entries) -> (Vec<u8>, Vec<String>) {
    let written =
        crate::structured::apply(Handler::Datapack, path, bytes, translated, &Entries::new())
            .unwrap();
    let refused = written.refused.into_iter().map(|(key, _)| key).collect();
    (written.contents, refused)
}

fn round_trip(path: &str, source: &str, expected: &str, pairs: &[(&str, &str)]) {
    let entries = extract(path, source.as_bytes()).unwrap();
    assert_eq!(
        entries.values().map(String::as_str).collect::<Vec<_>>(),
        pairs.iter().map(|(before, _)| *before).collect::<Vec<_>>(),
    );
    assert_eq!(
        apply(path, source.as_bytes(), &entries).unwrap(),
        source.as_bytes()
    );
    let translated: Entries = entries
        .keys()
        .cloned()
        .zip(pairs.iter().map(|(_, after)| (*after).to_owned()))
        .collect();
    let bytes = apply(path, source.as_bytes(), &translated).unwrap();
    assert_eq!(bytes, expected.as_bytes());
    assert_eq!(extract(path, &bytes).unwrap(), translated);
}

#[test]
fn matches_only_function_and_advancement_resource_paths() {
    for path in [
        LEGACY_FUNCTION,
        MODERN_FUNCTION,
        "config/openloader/data/Trail Pack/data/trail/advancements/guide/vault.json",
        "datapacks/trail/data/trail/advancement/vault.json",
        "overrides_1_21/data/trail/function/intro.mcfunction",
    ] {
        assert!(accepts(path), "{path}");
    }
    for path in [
        "scripts/vault.mcfunction",
        "assets/trail/function/vault.mcfunction",
        "data/trail/functions/vault.json",
        "data/trail/tags/function/load.json",
        "data/trail/advancement/vault.mcfunction",
        "data//advancement/vault.json",
        "data/trail/function/../vault.mcfunction",
    ] {
        assert!(!accepts(path), "{path}");
    }
}

/// The names stay beside what the mod goes by: a command, a pattern, an item.
#[test]
fn reads_the_names_a_modpack_gives_in_the_files_of_mods() {
    for (path, source, expected, names) in [
        (
            "config/openloader/data/Trail/data/bountiful/bounty_pools/bountiful/all_rews.json",
            r#"{"content": {"low": {"name": "Hunting Experience+", "type": "command", "content": "/xp add %PLAYER_NAME% 5"}, "log": {"type": "item", "content": "minecraft:oak_log"}}}"#,
            r#"{"content": {"low": {"name": "사냥 경험치+", "type": "command", "content": "/xp add %PLAYER_NAME% 5"}, "log": {"type": "item", "content": "minecraft:oak_log"}}}"#,
            vec![("Hunting Experience+", "사냥 경험치+")],
        ),
        (
            "kubejs/data/trail/bounty_decrees/trail/smith.json",
            r#"{"objectives": ["smith_objs"], "name": "Smith"}"#,
            r#"{"objectives": ["smith_objs"], "name": "대장장이"}"#,
            vec![("Smith", "대장장이")],
        ),
        (
            "config/keyflow/pack-profile.json",
            r#"{"profileId": "a pack", "displayNameOverrides": {"keyflow:key/key.map": "World Map"}}"#,
            r#"{"profileId": "a pack", "displayNameOverrides": {"keyflow:key/key.map": "세계 지도"}}"#,
            vec![("World Map", "세계 지도")],
        ),
        (
            "config/firstjoinmessage.json5",
            "{\n\t// Said to all. \"%s\" is the player.\n\t\"serverBroadcastMessage\": \"%s is new\",\n\t\"firstJoinMessage\": \"Press H, %s!\",\n}",
            "{\n\t// Said to all. \"%s\" is the player.\n\t\"serverBroadcastMessage\": \"%s 님이 처음 왔어요\",\n\t\"firstJoinMessage\": \"%s 님, H를 눌러요!\",\n}",
            vec![
                ("%s is new", "%s 님이 처음 왔어요"),
                ("Press H, %s!", "%s 님, H를 눌러요!"),
            ],
        ),
        (
            "config/roughlyenoughitems/collapsible.json5",
            r#"{"customGroups": [{"id": "custom:1", "name": "Lights", "stacks": ["{id:\"minecraft:light\"}"]}]}"#,
            r#"{"customGroups": [{"id": "custom:1", "name": "조명", "stacks": ["{id:\"minecraft:light\"}"]}]}"#,
            vec![("Lights", "조명")],
        ),
        (
            "config/chatplus/chatplus-v2.7.0.json",
            r#"{"chatWindows": [{"x": 3, "tabSettings": {"tabs": [{"name": "All", "pattern": "(?s).*"}, {"name": "Loot", "pattern": "You got .*"}]}}]}"#,
            r#"{"chatWindows": [{"x": 3, "tabSettings": {"tabs": [{"name": "전체", "pattern": "(?s).*"}, {"name": "전리품", "pattern": "You got .*"}]}}]}"#,
            vec![("All", "전체"), ("Loot", "전리품")],
        ),
    ] {
        assert!(accepts(path) && work_only_with_text(path), "{path}");
        round_trip(path, source, expected, &names);
    }
    for path in [
        "config/keyflow/user-state.json",
        "config/chatplus/old/chatplus-v2.json",
        "config/bountiful/bounty_pools.json",
    ] {
        assert!(!accepts(path), "{path}");
    }
}

#[test]
fn matches_loot_tables_item_modifiers_and_structures_under_both_directory_names() {
    for path in [
        "data/harbor/loot_tables/chests/dock.json",
        "mods/harbor.jar!/data/harbor/loot_table/chests/dock.json",
        "datapacks/harbor.zip!/data/harbor/item_modifiers/bless.json",
        "kubejs/data/harbor/item_modifier/relic.json",
        "mods/harbor.jar!/data/harbor/structures/dock/pier.nbt",
        "datapacks/harbor/data/minecraft/structure/village/plains/houses/plains_small_house_1.nbt",
    ] {
        assert!(accepts(path), "{path}");
        assert!(work_only_with_text(path), "{path}");
    }
    for path in [
        "data/harbor/loot_table/chests/dock.nbt",
        "data/harbor/structure/dock.json",
        "data/harbor/structures/dock.snbt",
        "assets/harbor/structures/dock.nbt",
        "data/harbor/loot_tables/Chests/dock.json",
        "data/harbor/structure/.nbt",
        "data/harbor/predicates/dock.json",
    ] {
        assert!(!accepts(path), "{path}");
    }
    for path in [LEGACY_FUNCTION, "data/trail/advancement/vault.json"] {
        assert!(!work_only_with_text(path), "{path}");
    }
}

#[test]
fn legacy_commands_keep_execute_operands_events_and_non_text_commands() {
    let source = r#"# tellraw @a "A comment"
$tellraw @a {"text":"Hello, $(name)!"}
execute run say run tellraw @a "This is part of say's message"
execute as @e[type=armor_stand,name="run tellraw @a"] if score run run = run run run execute at @s run tellraw @a[team=keepers] ["Welcome!", {"score":{"name":"@s","objective":"run"}}, {"text":"Press here", "clickEvent":{"action":"run_command","value":"/function trail:open"}, "hoverEvent":{"action":"show_text","contents":{"text":"Open the gate"}}}, {"translate":"trail.greeting","fallback":"Hello, %s!","with":[{"selector":"@s"},"Traveler"]}]
execute store result score run run run bossbar add trail:run "Portal"
bossbar set trail:run color red
bossbar set trail:run name { "text" : "Gate is open" }
title @a times 10 50 10
title @a title "The Vault"
title @a subtitle {"text":"Go inside"}
title @a actionbar {"text":"", "extra":["Watch out"]}
"#;
    let expected = r#"# tellraw @a "A comment"
$tellraw @a {"text":"Hello, $(name)!"}
execute run say run tellraw @a "This is part of say's message"
execute as @e[type=armor_stand,name="run tellraw @a"] if score run run = run run run execute at @s run tellraw @a[team=keepers] ["어서 오세요!", {"score":{"name":"@s","objective":"run"}}, {"text":"여기를 눌러요", "clickEvent":{"action":"run_command","value":"/function trail:open"}, "hoverEvent":{"action":"show_text","contents":{"text":"문을 열어요"}}}, {"translate":"trail.greeting","fallback":"안녕하세요, %s!","with":[{"selector":"@s"},"여행자"]}]
execute store result score run run run bossbar add trail:run "차원문"
bossbar set trail:run color red
bossbar set trail:run name { "text" : "문이 열렸어요" }
title @a times 10 50 10
title @a title "금고"
title @a subtitle {"text":"안으로 들어가요"}
title @a actionbar {"text":"", "extra":["조심해요"]}
"#;
    round_trip(
        LEGACY_FUNCTION,
        source,
        expected,
        &[
            ("Welcome!", "어서 오세요!"),
            ("Press here", "여기를 눌러요"),
            ("Open the gate", "문을 열어요"),
            ("Hello, %s!", "안녕하세요, %s!"),
            ("Traveler", "여행자"),
            ("Portal", "차원문"),
            ("Gate is open", "문이 열렸어요"),
            ("The Vault", "금고"),
            ("Go inside", "안으로 들어가요"),
            ("Watch out", "조심해요"),
        ],
    );
    let (_, raw) = expected
        .lines()
        .find_map(|line| line.split_once(" run tellraw @a[team=keepers] "))
        .unwrap();
    let json: serde_json::Value = serde_json::from_str(raw).unwrap();
    assert_eq!(json[2]["clickEvent"]["value"], "/function trail:open");
}

#[test]
fn snbt_keeps_mixed_components_typed_arrays_selectors_and_events() {
    let source = r#"execute positioned as @s facing entity @p eyes if data storage trail:state run run tellraw @a[scores={run=1..}] [Welcome,{text:'Gate\sopens \x41 \U0001F600',bold:bool(1),click_event:{action:run_command,command:'function trail:open'},hover_event:{action:show_text,value:{text:"Open the gate"}},extra:[{type:selector,selector:'@s',text:'Not rendered'},{text:'Guide',hover_event:{action:show_entity,id:'minecraft:pig',uuid:[I;0,1,2,3],name:{text:'Scout'}}},{text:'Key',hover_event:{action:show_item,id:'minecraft:stick',components:{'minecraft:custom_data':{text:'Private data'}}}},],}]
execute if predicate {condition:'minecraft:entity_properties',entity:this,predicate:{nbt:'{CustomName:"run tellraw @a"}'}} run title @s actionbar Find
bossbar add trail:gate 'The Gate\N{SNOWMAN}'
"#;
    let expected = r#"execute positioned as @s facing entity @p eyes if data storage trail:state run run tellraw @a[scores={run=1..}] ['어서 오세요',{text:'문이 열려요 \'지금\'\\\n😀',bold:bool(1),click_event:{action:run_command,command:'function trail:open'},hover_event:{action:show_text,value:{text:"문을 열어요"}},extra:[{type:selector,selector:'@s',text:'Not rendered'},{text:'안내자',hover_event:{action:show_entity,id:'minecraft:pig',uuid:[I;0,1,2,3],name:{text:'정찰병'}}},{text:'열쇠',hover_event:{action:show_item,id:'minecraft:stick',components:{'minecraft:custom_data':{text:'Private data'}}}},],}]
execute if predicate {condition:'minecraft:entity_properties',entity:this,predicate:{nbt:'{CustomName:"run tellraw @a"}'}} run title @s actionbar Search
bossbar add trail:gate 'The Gate\N{SNOWMAN}'
"#;
    round_trip(
        MODERN_FUNCTION,
        source,
        expected,
        &[
            ("Welcome", "어서 오세요"),
            ("Gate opens A 😀", "문이 열려요 '지금'\\\n😀"),
            ("Open the gate", "문을 열어요"),
            ("Guide", "안내자"),
            ("Scout", "정찰병"),
            ("Key", "열쇠"),
            ("Find", "Search"),
        ],
    );
}

#[test]
fn joined_commands_preserve_bom_line_endings_indentation_and_macro_lines() {
    let source = concat!(
        "\u{feff}execute as @a \\\t\r\n",
        "    positioned ~ ~ ~ run title @s actionbar {\"text\":\\\r\n",
        "        \"The vault \\\r\n",
        "        opens\", \"extra\": [\" now\"]} \t\r\n",
        "$execute as $(target) run \\\r\n",
        "  tellraw @s {\"text\":\"Macro label\"}\r\n",
        "tellraw @a \"Next \\\r\n",
        "line\"",
    );
    let expected = concat!(
        "\u{feff}execute as @a \\\t\r\n",
        "    positioned ~ ~ ~ run title @s actionbar {\"text\":\\\r\n",
        "        \"금고가 열려요\\\r\n",
        "        \", \"extra\": [\" 지금\"]} \t\r\n",
        "$execute as $(target) run \\\r\n",
        "  tellraw @s {\"text\":\"Macro label\"}\r\n",
        "tellraw @a \"다음 줄\\\r\n",
        "\"",
    );
    round_trip(
        MODERN_FUNCTION,
        source,
        expected,
        &[
            ("The vault opens", "금고가 열려요"),
            (" now", " 지금"),
            ("Next line", "다음 줄"),
        ],
    );
}

#[test]
fn display_title_and_description_splice_old_and_new_advancement_json() {
    // 1.20.1 JSON carries old icon.item/nbt; 1.21.5 JSON has icon.id/count
    // and inlines text components in item data (which are not display prose).
    // https://github.com/misode/mcmeta/tree/1.20.1-data/data/minecraft/advancements
    // https://github.com/misode/mcmeta/tree/1.21.5-data/data/minecraft/advancement
    let legacy = r#"{
  "parent": "trail:root",
  "criteria": {"description":{"trigger":"minecraft:impossible"}},
  "display":{
    "description": ["Find ", {"translate":"trail.landmark", "with":["The Gate"]}],
    "icon":{"item":"minecraft:compass","nbt":"{display:{Name:'{\"text\":\"Compass\"}'}}"},
    "title":"The Long Road",
    "frame":"task"
  },
  "rewards":{"function":"trail:open"}
}"#;
    let legacy_out = r#"{
  "parent": "trail:root",
  "criteria": {"description":{"trigger":"minecraft:impossible"}},
  "display":{
    "description": ["찾아요 ", {"translate":"trail.landmark", "with":["관문"]}],
    "icon":{"item":"minecraft:compass","nbt":"{display:{Name:'{\"text\":\"Compass\"}'}}"},
    "title":"먼 길",
    "frame":"task"
  },
  "rewards":{"function":"trail:open"}
}"#;
    round_trip(
        "data/trail/advancements/vault.json",
        legacy,
        legacy_out,
        &[
            ("Find ", "찾아요 "),
            ("The Gate", "관문"),
            ("The Long Road", "먼 길"),
        ],
    );
    let modern = r#"{"criteria":{"visit":{"trigger":"minecraft:impossible"}},"display": {
  "icon":{"id":"minecraft:compass","count":1,"components":{"minecraft:custom_name":{"text":"Compass"}}},
  "title":{"translate":"trail.title"},
  "description":{"text":"Walk \")","hover_event":{"action":"show_text","value":"Follow the signs \uD83D\uDE00"}}
}}"#;
    let modern_out = r#"{"criteria":{"visit":{"trigger":"minecraft:impossible"}},"display": {
  "icon":{"id":"minecraft:compass","count":1,"components":{"minecraft:custom_name":{"text":"Compass"}}},
  "title":{"translate":"trail.title"},
  "description":{"text":"\"표지판\"을 따라요\n다음 길","hover_event":{"action":"show_text","value":"표지판을 따라요 😀"}}
}}"#;
    round_trip(
        "data/trail/advancement/vault.json",
        modern,
        modern_out,
        &[
            ("Walk \")", "\"표지판\"을 따라요\n다음 길"),
            ("Follow the signs 😀", "표지판을 따라요 😀"),
        ],
    );
    let json: serde_json::Value = serde_json::from_str(modern_out).unwrap();
    assert_eq!(
        json["display"]["description"]["text"],
        "\"표지판\"을 따라요\n다음 길"
    );
}

#[test]
fn only_authored_component_literals_are_eligible() {
    let source = r#"tellraw @a [{"translate":"trail.msg"},{"nbt":"dynamic.text","storage":"trail:state","interpret":true},{"score":{"name":"run","objective":"quest"}},{"keybind":"key.drop"},{"text":"$(generated)"}]
execute if data storage trail:state run
execute run data modify storage trail:state command set value 'run tellraw @a "Opaque"'
"#;
    let guesses = Entries::from([("line.1.0001".to_owned(), "Not a slot".to_owned())]);
    assert!(
        extract(LEGACY_FUNCTION, source.as_bytes())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        apply(LEGACY_FUNCTION, source.as_bytes(), &guesses).unwrap(),
        source.as_bytes()
    );
    assert!(
        extract("data/trail/advancement/hidden.json", br#"{"criteria":{}}"#)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn malformed_components_and_non_json_advancements_fail_closed() {
    for command in [
        "tellraw @a {text:'Open'",
        "title @a title \"Open\" unexpected",
    ] {
        assert!(
            extract(MODERN_FUNCTION, command.as_bytes())
                .unwrap_err()
                .contains("mcfunction line 1")
        );
        assert!(apply(MODERN_FUNCTION, command.as_bytes(), &Entries::new()).is_err());
    }
    assert!(
        extract(
            "data/trail/advancement/vault.json",
            br#"{"display":{"title":'Gate'}}"#
        )
        .is_err()
    );
}
