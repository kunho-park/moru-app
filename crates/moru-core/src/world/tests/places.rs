//! Places a text can be in that few maps have one in, each read and written.

use super::*;

const WINTER: (i32, &str) = (4189, "1.21.4");
/// The first with dialogs, and JSON to the letter.
const DIALOGS: (i32, &str) = (4435, "1.21.6");
/// What a loot table does is a `type` here.
const TYPES: (i32, &str) = (5023, "26.3");

/// A map of `version` with these files in its data pack.
fn packed((version, release): (i32, &str), files: &[(&str, &str)]) -> World {
    let world = World::new(version, release, "");
    for (path, contents) in files {
        world.file(&format!("datapacks/p/data/p/{path}"), contents);
    }
    world
}

/// The texts of a map's rows, and what `path` in the data pack is in a copy
/// that says all of them loud.
fn copied(world: &World, path: &str) -> (Vec<String>, String) {
    let found = rows(&scan(&world.root));
    let out = tempfile::tempdir().unwrap();
    let copy = copy_to(&world.root, out.path(), "copy", |_, text| Some(loud(text)));
    assert!(copy.refused.is_empty(), "{:?}", copy.refused);
    let file = std::fs::read_to_string(copy.path.join("datapacks/p/data/p").join(path)).unwrap();
    (found.into_iter().map(|(_, text)| text).collect(), file)
}

#[test]
fn a_file_written_by_hand_is_read_as_the_game_did() {
    let table = "\u{feff}// What the smith leaves\n\
        {pools: [{'rolls': 1; entries: [{type: 'item', name: 'iron_sword', functions: [\n\
          {function: set_name, name: {text: Excalibur}}, # no quotes at all\n\
          {function = 'set_lore', lore: ['It\\'s \"sharp\"', {\"text\": \"Handle\nwith care\"},]},\n\
          /* and a tag */ {function: set_components, components: {custom_name: '\"Old blade\"'}}\n\
        ]}]}]}}";
    let path = "loot_table/smith.json";
    let world = packed(WINTER, &[(path, table)]);
    let (texts, file) = copied(&world, path);
    let lore = ["It's \"sharp\"", "Handle\nwith care"];
    assert_eq!(texts, ["Excalibur", "Old blade", lore[0], lore[1]]);
    let written = table
        .replace("text: Excalibur", "text: EXCALIBUR")
        .replace("It\\'s \"sharp\"", "IT\\'S \"SHARP\"")
        .replace("Handle\nwith care", "HANDLE\\nWITH CARE")
        .replace("Old blade", "OLD BLADE");
    assert_eq!(file, written);

    // A newer game doesn't load such a file, so nobody reads what it says.
    let world = packed(DIALOGS, &[(path, table)]);
    assert!(rows(&scan(&world.root)).is_empty());
}

#[test]
fn what_a_loot_table_does_is_read_by_either_name_for_it() {
    let table = r#"{"pools":[{"rolls":{"type":"score","target":{"type":"fixed","name":"Miner"},"score":"ore"},"entries":[
  {"type":"minecraft:item","name":"minecraft:iron_sword","condition":{"type":"entity_properties","entity":"this","predicate":{"components":{"minecraft:custom_name":"Smith"}}},
   "modifier":[{"type":"minecraft:set_name","name":"Rusty Blade"},{"type":"set_lore","lore":["Found by the gate"]},
     {"type":"filtered","item_filter":{},"on_pass":{"type":"set_components","components":{"minecraft:lore":["Still sharp"]}}},
     {"type":"set_custom_data","tag":"{note:{text:\"Keep it dry\"}}"}]},
  {"type":"loot_table","value":[{"pools":[{"rolls":1,"entries":[{"type":"item","name":"apple","modifier":{"type":"set_name","name":"Red Apple"}}]}]}]}]}]}"#;
    let path = "loot_table/gate.json";
    let world = packed(TYPES, &[(path, table)]);
    let (texts, file) = copied(&world, path);
    let wanted = [
        "Red Apple",
        "Rusty Blade",
        "Found by the gate",
        "Still sharp",
        "Keep it dry",
    ];
    assert_eq!(texts, wanted);
    let written = wanted.iter().fold(table.to_owned(), |file, text| {
        file.replace(text, &text.to_uppercase())
    });
    assert_eq!(file, written);

    // An advancement can have the whole table in it.
    let path = "advancement/gate.json";
    let advancement = format!(r#"{{"criteria":{{}},"rewards":{{"loot":[{table}]}}}}"#);
    let world = packed(TYPES, &[(path, &advancement)]);
    let (texts, file) = copied(&world, path);
    assert_eq!(texts, wanted);
    assert_eq!(file, advancement.replace(table, &written));
}

#[test]
fn a_trade_in_a_data_pack_shows_and_compares_what_it_asks_for() {
    let trade = r#"{"wants":{"id":"minecraft:emerald","count":3,"components":{"minecraft:custom_name":"Old Coin"}},
 "gives":{"id":"minecraft:bow","components":{"minecraft:item_name":"Storm Bow"}},
 "given_item_modifiers":[{"function":"minecraft:set_lore","lore":["Strung by the wind"]}],
 "merchant_predicate":{"condition":"entity_properties","entity":"this","predicate":{"nbt":"{CustomName:\"Bowyer\"}"}}}"#;
    let path = "villager_trade/bow.json";
    let world = packed((4786, "26.1"), &[(path, trade)]);
    world.region(
        ENTITIES,
        &[(
            0,
            2,
            r#"{DataVersion:4786,Entities:[{id:"minecraft:villager",Pos:[1.5d,64.0d,2.5d],CustomName:"Bowyer"}]}"#,
        )],
    );
    let (texts, file) = copied(&world, path);
    assert_eq!(
        texts,
        ["Bowyer", "Old Coin", "Storm Bow", "Strung by the wind"]
    );
    let written = texts.iter().fold(trade.to_owned(), |file, text| {
        file.replace(text, &text.to_uppercase())
    });
    assert_eq!(file, written);
    let compared = |row: &(String, String)| row.0.ends_with(".compared");
    let names = rows(&scan(&world.root));
    let names = names.iter().filter(|row| compared(row));
    let names: Vec<&str> = names.map(|(_, text)| text.as_str()).collect();
    assert_eq!(names, ["Bowyer", "Old Coin"]);
}

#[test]
fn an_item_command_fills_and_overrides_too() {
    let function = "item fill entity @p hotbar.* with paper[item_name='Torn Page']\n\
        item override block 1 2 3 {type:'filtered',item_filter:{components:{custom_name:'Vault Key'}},slot_source:{type:'contents'}} from entity @p {type:'group',terms:[]} {type:'set_name',name:'Worn Key'}\n\
        give @p stone[custom_name='Vault Key']\n";
    let path = "function/f.mcfunction";
    let world = packed(TYPES, &[(path, function)]);
    let (texts, file) = copied(&world, path);
    assert_eq!(texts, ["Torn Page", "Vault Key", "Worn Key"]);
    let written = texts.iter().fold(function.to_owned(), |file, text| {
        file.replace(text, &text.to_uppercase())
    });
    assert_eq!(file, written);
}

#[test]
fn a_name_changes_in_the_number_and_the_enchantment_that_ask_for_it() {
    let function = "scoreboard objectives setdisplay sidebar ore\nscoreboard players set Miner ore 3\n\
        summon villager ~ ~ ~ {CustomName:'Smith'}\n";
    let number = r#"{"type":"score","target":{"type":"fixed","name":"Miner"},"score":"ore"}"#;
    let edge = r#"{"description":"Keen Edge","effects":{"minecraft:damage":[{"effect":{},"requirements":{"type":"entity_properties","entity":"attacker","predicate":{"nbt":"{CustomName:'Smith'}"}}}]}}"#;
    let world = packed(
        TYPES,
        &[
            ("function/f.mcfunction", function),
            ("context_int_provider/ore.json", number),
            ("enchantment/edge.json", edge),
        ],
    );
    let (texts, file) = copied(&world, "context_int_provider/ore.json");
    assert!(texts.iter().any(|text| text == "Miner") && texts.iter().any(|text| text == "Smith"));
    assert_eq!(file, number.replace("Miner", "MINER"));
    let (_, file) = copied(&world, "enchantment/edge.json");
    let written = edge.replace("Keen Edge", "KEEN EDGE");
    assert_eq!(file, written.replace("Smith", "SMITH"));
}
