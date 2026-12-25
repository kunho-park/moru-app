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

/// The rows of a small map, and its chunk and its function when all of them
/// are said loud.
fn spoken(world: &World, version: i32) -> (Vec<(String, String)>, String, String) {
    let found = scan(&world.root);
    assert_eq!(found.map.as_ref().unwrap().unreadable.chunks(), 0);
    let out = tempfile::tempdir().unwrap();
    let copy = copy_to(&world.root, out.path(), "copy", |_, text| Some(loud(text)));
    assert!(copy.refused.is_empty(), "{:?}", copy.refused);
    let read = |path: &str| std::fs::read(copy.path.join(path)).unwrap();
    let function = String::from_utf8(read(function_path(version))).unwrap();
    (rows(&found), chunk_text(&read(TERRAIN), 0), function)
}

fn said(rows: &[(String, String)]) -> Vec<&str> {
    rows.iter().map(|(_, text)| text.as_str()).collect()
}

#[test]
fn a_tooltip_has_lines_from_more_than_name_and_lore() {
    let chest = r#"{id:"minecraft:chest",x:1,y:2,z:3,Items:[{Slot:0b,id:"minecraft:goat_horn",count:1,components:{
  "minecraft:item_name":"War Horn",
  "minecraft:attribute_modifiers":[{type:"armor",amount:1.0d,operation:"add_value",id:"p:a",display:{type:"override",value:{text:"Calls the guard"}}}],
  "minecraft:instrument":{sound_event:"p:horn",use_duration:7.0f,range:256.0f,description:{text:"Deep and long"}},
  "minecraft:trim":{pattern:{asset_id:"p:wave",description:{text:"Wave Trim"}},material:{asset_name:"p",description:"Coral"}},
  "minecraft:potion_contents":{custom_name:"Healing"},
  "minecraft:sign_text_front":{messages:["Knock","twice","",""]}}}]}"#;
    let world = small(TYPES.0, TYPES.1, chest, "say Hello\n");
    let (rows, chunk, _) = spoken(&world, TYPES.0);
    assert_eq!(
        listed(&rows),
        [
            ("names#item.war_horn", "War Horn"),
            ("items#war_horn.tooltip", "Calls the guard"),
            ("items#war_horn.tooltip~2", "Deep and long"),
            ("items#war_horn.tooltip~3", "Wave Trim"),
            ("items#war_horn.tooltip~4", "Coral"),
            ("signs/overworld#1_2_3.front", "Knock\ntwice"),
            ("functions/p/p#f#1.say", "Hello"),
        ]
    );
    for text in [
        "CALLS THE GUARD",
        "DEEP AND LONG",
        "WAVE TRIM",
        "CORAL",
        "KNOCK",
        "Healing",
    ] {
        assert!(chunk.contains(&format!("\"{text}\"")), "{text} in {chunk}");
    }
}

#[test]
fn a_mannequin_says_what_it_is_below_its_name() {
    let function = "summon mannequin ~ ~ ~ {CustomName:\"Rina\",description:{text:\"Keeps the inn\"}}\n\
        data merge entity @e[tag=inn,limit=1] {description:\"Closed for today\"}\n\
        data modify entity @e[tag=inn,limit=1] description set value \"Open again\"\n\
        summon mannequin ~ ~ ~ {description:\"Never seen\",hide_description:1b}\n\
        summon pig ~ ~ ~ {description:\"No such thing\"}\n";
    let world = small(4554, "1.21.9", "", function);
    let (rows, _, function) = spoken(&world, 4554);
    assert_eq!(
        listed(&rows),
        [
            ("names#entity.rina", "Rina"),
            ("displays/p/p#f#1.description", "Keeps the inn"),
            ("displays/p/p#f#2.description", "Closed for today"),
            ("displays/p/p#f#3.description", "Open again"),
        ]
    );
    for text in [
        "KEEPS THE INN",
        "CLOSED FOR TODAY",
        "OPEN AGAIN",
        "Never seen",
    ] {
        assert!(function.contains(text), "{text} in {function}");
    }
}

#[test]
fn a_click_opens_a_dialog_that_is_all_there() {
    let function = "tellraw @a {text:'Ask',click_event:{action:'show_dialog',dialog:{type:'multi_action',title:'The Gate',\
        inputs:[{type:'text',key:'name',label:'Your name',initial:'A brave knight'},\
        {type:'number_range',key:'n',label:'Coins',label_format:'You pay %s: %s'},\
        {type:'number_range',key:'m',label:'Days',label_format:'options.generic_value'},\
        {type:'single_option',key:'road',label:'Road',options:['North',{id:'south'},{id:'e',display:'East'}]}],\
        actions:[{label:'Go',action:{type:'dynamic/run_command',template:'say $(name) goes $(road)'}}]}}}\n\
        tellraw @a {text:'More',click_event:{action:'show_dialog',dialog:'p:rules'}}\n";
    let world = small(DIALOGS.0, DIALOGS.1, "", function);
    let (rows, _, written) = spoken(&world, DIALOGS.0);
    assert_eq!(
        listed(&rows),
        [
            ("functions/p/p#f#1.dialog.title", "The Gate"),
            ("functions/p/p#f#1.dialog.inputs.1.label", "Your name"),
            ("functions/p/p#f#1.dialog.inputs.2.label", "Coins"),
            (
                "functions/p/p#f#1.dialog.inputs.2.label_format",
                "You pay %s: %s"
            ),
            ("functions/p/p#f#1.dialog.inputs.3.label", "Days"),
            ("functions/p/p#f#1.dialog.inputs.4.label", "Road"),
            (
                "functions/p/p#f#1.dialog.inputs.4.options.1.display",
                "North"
            ),
            (
                "functions/p/p#f#1.dialog.inputs.4.options.2.display",
                "south"
            ),
            (
                "functions/p/p#f#1.dialog.inputs.4.options.3.display",
                "East"
            ),
            ("functions/p/p#f#1.dialog.actions.1.label", "Go"),
            (
                "functions/p/p#f#1.dialog.actions.1.action.say",
                "$(name) goes $(road)",
            ),
            ("functions/p/p#f#1.tellraw", "Ask"),
            ("functions/p/p#f#2.tellraw", "More"),
        ]
    );
    // What a command gets of an option is what it always got.
    let options = r#"options:[{"id":'North',"display":"NORTH"},{id:'south',"display":"SOUTH"},{id:'e',display:'EAST'}]"#;
    assert!(written.contains(options), "{written}");
    assert!(
        written.contains("label_format:'YOU PAY %s: %s'"),
        "{written}"
    );
    assert!(written.contains("initial:'A brave knight'"), "{written}");
    let stays = ("A brave knight".to_owned(), Reason::Argument);
    assert_eq!(left(&world), [stays]);
}

#[test]
fn a_broken_tooltip_takes_nothing_with_it() {
    // The game shows an item by its ID, and nothing for what it can't read.
    for hover in [
        r#"{"action":"show_item","contents":"minecraft:bell"}"#,
        r#"{"action":"show_item","value":"{id:"}"#,
        r#"{"action":"show_item","contents":{"id":"bell","tag":"{display:"}}"#,
        r#"{"action":"show_text","contents":{"selector":"@e[type=cow"}}"#,
    ] {
        let sign = format!(
            r#"{{id:"minecraft:sign",x:1,y:1,z:1,Text1:'{{"text":"Knock","hoverEvent":{hover}}}'}}"#
        );
        let world = small(3465, "1.20.1", &sign, "say Hello\n");
        let (rows, chunk, _) = spoken(&world, 3465);
        assert_eq!(said(&rows), ["Knock", "Hello"], "{hover}");
        assert!(chunk.contains("KNOCK"), "{hover}");
    }
}

#[test]
fn a_tooltip_before_java_1_16_has_its_item_in_a_string() {
    let function = r#"tellraw @a {"text":"A","hoverEvent":{"action":"show_item","value":"{id:\"bell\",tag:{display:{Name:'{\"text\":\"Old Bell\"}'}}}"}}
tellraw @a {"text":"B","hoverEvent":{"action":"show_item","value":{"text":"{id:\"bell\",tag:{display:{Name:'{\"text\":\"New Bell\"}'}}}"}}}
tellraw @a {"text":"C","hoverEvent":{"action":"show_entity","value":"{type:\"cow\",name:'{\"text\":\"Bessy\"}'}"}}
"#;
    let world = small(2230, "1.15.2", "", function);
    let (rows, _, written) = spoken(&world, 2230);
    assert_eq!(
        said(&rows),
        ["Bessy", "New Bell", "Old Bell", "A", "B", "C"]
    );
    let wanted = ["Old Bell", "New Bell", "Bessy"].iter();
    let wanted = wanted.fold(function.to_owned(), |all, name| {
        all.replace(name, &name.to_uppercase())
    });
    assert_eq!(written, wanted);
}

#[test]
fn what_a_command_sets_is_read_by_where_it_goes() {
    let function = r#"data modify entity @e[tag=cart,limit=1] Passengers set value [{id:"text_display",text:"Mind the gap"}]
data modify entity @e[tag=cart,limit=1] Passengers[0].text set value "All aboard"
data modify block 1 2 3 SpawnData.entity.Passengers append value {id:"text_display",text:"Do not feed"}
data modify entity @p Item.components."minecraft:written_book_content" set value {title:"Log",author:"Mira",pages:["Day one"]}
data modify entity @p Item.components."minecraft:lore"[0] set value "Still warm"
data modify block 1 2 3 Lock set value "Rusty Key"
give @p stone[custom_name="Rusty Key"]
"#;
    let world = small(4325, "1.21.5", "", function);
    let (rows, _, written) = spoken(&world, 4325);
    let texts = [
        "Mind the gap",
        "All aboard",
        "Do not feed",
        "Log",
        "Mira",
        "Day one",
        "Still warm",
        "Rusty Key",
    ];
    let mut found = said(&rows);
    found.sort_unstable();
    let mut sorted = texts;
    sorted.sort_unstable();
    assert_eq!(found, sorted);
    let wanted = texts.iter().fold(function.to_owned(), |all, text| {
        all.replace(
            &format!("\"{text}\""),
            &format!("\"{}\"", text.to_uppercase()),
        )
    });
    assert_eq!(written, wanted);
}

#[test]
fn a_data_pack_describes_more_than_its_items() {
    let files = [
        (
            "painting_variant/dusk.json",
            r#"{"asset_id":"p:dusk","width":2,"height":1,"title":"Dusk","author":{"text":"The old keeper"}}"#,
        ),
        (
            "chat_type/shout.json",
            r#"{"chat":{"translation_key":"%s shouts: %s","parameters":["sender","content"]},"narration":{"translation_key":"chat.type.text.narrate","parameters":["sender","content"]}}"#,
        ),
        (
            "dimension_type/cave.json",
            r#"{"attributes":{"minecraft:gameplay/bed_rule":{"can_sleep":"never","error_message":{"text":"Too loud to sleep"}}}}"#,
        ),
        (
            "worldgen/processor_list/inn.json",
            r#"{"processors":[{"processor_type":"rule","rules":[{"block_entity_modifier":{"type":"append_static","data":{"front_text":{"messages":["The Inn","","",""]}}}}]}]}"#,
        ),
        (
            "worldgen/biome/cave.json",
            r#"{"effects":{"name":"Not a text"}}"#,
        ),
        (
            "enchantment/tide.json",
            r#"{"description":"Tide's Grip","max_level":3}"#,
        ),
        (
            "instrument/hunt.json",
            r#"{"description":{"text":"Call of the Hunt"},"range":256}"#,
        ),
        (
            "jukebox_song/dawn.json",
            r#"{"description":"Dawn over the Keep","comparator_output":3}"#,
        ),
        (
            "trim_material/ash.json",
            r#"{"asset_name":"ash","description":{"text":"Ash Material","color":"gray"}}"#,
        ),
        (
            "trim_pattern/keep.json",
            r#"{"asset_id":"p:keep","description":"Keep Trim"}"#,
        ),
        // Parts of the keys of lines, which are in language files.
        (
            "damage_type/chill.json",
            r#"{"message_id":"The chill","exhaustion":0}"#,
        ),
        (
            "banner_pattern/keep.json",
            r#"{"asset_id":"p:keep","translation_key":"The keep"}"#,
        ),
    ];
    let world = packed((4671, "1.21.11"), &files);
    let found = rows(&scan(&world.root));
    let mut texts: Vec<(&str, &str)> = listed(&found);
    texts.sort_unstable();
    assert_eq!(
        texts,
        [
            ("descriptions/p/p#ash.description", "Ash Material"),
            ("descriptions/p/p#cave.error_message", "Too loud to sleep"),
            ("descriptions/p/p#dawn.description", "Dawn over the Keep"),
            ("descriptions/p/p#dusk.author", "The old keeper"),
            ("descriptions/p/p#dusk.title", "Dusk"),
            ("descriptions/p/p#hunt.description", "Call of the Hunt"),
            ("descriptions/p/p#keep.description", "Keep Trim"),
            ("descriptions/p/p#shout.chat", "%s shouts: %s"),
            ("descriptions/p/p#tide.description", "Tide's Grip"),
            ("signs/p/p#processor_list_inn.front", "The Inn"),
        ]
    );
    for (path, contents) in files {
        let written = found.iter().fold(contents.to_owned(), |all, (_, text)| {
            all.replace(&format!("\"{text}\""), &format!("\"{}\"", loud(text)))
        });
        assert_eq!(copied(&world, path).1, written);
    }
}

#[test]
fn a_key_nobody_has_a_line_for_is_the_text() {
    let function = "tellraw @a {\"translate\":\"Welcome\"}\n\
        tellraw @a {\"translate\":\"Greeting\",\"with\":[\"Mira\"]}\n\
        tellraw @a {\"translate\":\"My Quest\"}\n\
        tellraw @a {\"translate\":\"quest.done\"}\n\
        tellraw @a {\"translate\":\"welcome_back\"}\n";
    let world = small(3465, "1.20.1", "", function);
    world.file(
        "resources.zip",
        zipped(&[
            (
                "pack.mcmeta",
                br#"{"pack":{"pack_format":15,"description":""}}"#,
            ),
            (
                "assets/quest/lang/en_us.json",
                br#"{"Greeting":"Hello, %s!","My Quest":"The Long Road"}"#,
            ),
        ]),
    );
    let (rows, _, written) = spoken(&world, 3465);
    assert_eq!(
        listed(&rows),
        [
            ("functions/p/p#f#1.tellraw", "Welcome"),
            ("functions/p/p#f#2.tellraw.hover", "Mira"),
            (
                "resources.zip!/assets/quest/lang/en_us.json#Greeting",
                "Hello, %s!"
            ),
            (
                "resources.zip!/assets/quest/lang/en_us.json#My Quest",
                "The Long Road"
            ),
        ]
    );
    let changed = function.replace("Welcome\"", "WELCOME\"");
    assert_eq!(written, changed.replace("Mira", "MIRA"));
}

#[test]
fn who_is_sent_away_is_told_why() {
    let world = small(3465, "1.20.1", "", "kick @s Come back tomorrow\nkick @s\n");
    let (rows, _, written) = spoken(&world, 3465);
    let row = ("functions/p/p#f#1.kick", "Come back tomorrow");
    assert_eq!(listed(&rows), [row]);
    assert_eq!(written, "kick @s COME BACK TOMORROW\nkick @s\n");
}

#[test]
fn a_1_12_item_can_have_its_name_where_a_key_goes() {
    let chest = r#"{id:"minecraft:chest",x:1,y:1,z:1,Items:[
        {Slot:0b,id:"minecraft:paper",Count:1b,tag:{display:{LocName:"Dark Vial"}}},
        {Slot:1b,id:"minecraft:paper",Count:1b,tag:{display:{LocName:"Token"}}},
        {Slot:2b,id:"minecraft:paper",Count:1b,tag:{display:{LocName:"item.paper.name"}}},
        {Slot:3b,id:"minecraft:paper",Count:1b,tag:{display:{Name:"Map",LocName:"Never seen"}}}]}"#;
    let world = World::new(1343, "1.12.2", "");
    let chunk = format!("{{DataVersion:1343,Level:{{TileEntities:[{chest}]}}}}");
    world.region(TERRAIN, &[(0, 2, &chunk)]);
    let function = "give @p paper 1 0 {display:{LocName:\"Token\"}}\n";
    world.file("data/functions/p/f.mcfunction", function);
    world.data(
        "structures/town/inn.nbt",
        r#"{DataVersion:1343,blocks:[],entities:[{nbt:{id:"minecraft:villager",CustomName:"Innkeeper"}}]}"#,
    );
    let found = scan(&world.root);
    assert_eq!(
        listed(&rows(&found)),
        [
            ("names#item.dark_vial", "Dark Vial"),
            ("names#entity.innkeeper", "Innkeeper"),
            ("names#item.map", "Map"),
            ("names#item.token", "Token"),
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    let read = |path: &str| std::fs::read(copy.path.join(path)).unwrap();
    let chunk = chunk_text(&read(TERRAIN), 0);
    for name in ["DARK VIAL", "TOKEN", "item.paper.name", "MAP", "Never seen"] {
        assert!(chunk.contains(&format!("\"{name}\"")), "{name} in {chunk}");
    }
    assert_eq!(
        String::from_utf8(read("data/functions/p/f.mcfunction")).unwrap(),
        function.replace("Token", "TOKEN")
    );
    assert!(gzipped_text(&read("structures/town/inn.nbt")).contains("INNKEEPER"));
}

#[test]
fn a_vault_opens_for_a_key_with_its_new_name() {
    let vault = r#"{id:"minecraft:vault",x:1,y:1,z:1,config:{key_item:{id:"minecraft:trial_key",count:1,components:{"minecraft:custom_name":"Rusty Key"}}}}"#;
    let function = "give @p trial_key[custom_name='Rusty Key']\n";
    let world = small(4325, "1.21.5", vault, function);
    let (rows, chunk, written) = spoken(&world, 4325);
    let name = ("names#item.rusty_key.compared", "Rusty Key");
    assert_eq!(listed(&rows), [name]);
    assert!(chunk.contains("\"RUSTY KEY\""), "{chunk}");
    assert_eq!(written, function.replace("Rusty Key", "RUSTY KEY"));
    // Nobody sees what a vault takes.
    assert!(self::rows(&scan(&small(4325, "1.21.5", vault, "").root)).is_empty());
}

#[test]
fn someone_in_a_chunk_that_isnt_finished_has_a_name() {
    let world = small(3465, "1.20.1", "", "");
    let chunk = r#"{DataVersion:3465,Status:"minecraft:features",block_entities:[],entities:[{id:"minecraft:villager",Pos:[1.5d,64.0d,2.5d],CustomName:'{"text":"Old Guide"}'}]}"#;
    world.region(TERRAIN, &[(0, 2, chunk)]);
    let (rows, chunk, _) = spoken(&world, 3465);
    assert_eq!(listed(&rows), [("names#entity.old_guide", "Old Guide")]);
    assert!(chunk.contains("OLD GUIDE"));
}

#[test]
fn an_item_whose_model_goes_by_its_name_keeps_that() {
    let function = "give @p stick[custom_name='Fire Wand']\ngive @p stick[custom_name={text:'Ice Wand'}]\n\
        give @p stick[custom_name='Storm Wand']\n";
    let world = small(4325, "1.21.5", "", function);
    let model = r#"{"model":{"type":"range_dispatch","entries":[{"model":{"type":"select","property":"component","component":"minecraft:custom_name",
        "cases":[{"when":"Fire Wand","model":{"type":"model","model":"p:fire"}},{"when":["Snow Wand",{"text":"Ice Wand"}],"model":{"type":"model","model":"p:ice"}}]}}]}}"#;
    world.file(
        "resources.zip",
        zipped(&[
            ("pack.mcmeta", br#"{"pack":{"pack_format":55}}"#),
            ("assets/minecraft/items/stick.json", model.as_bytes()),
        ]),
    );
    let found = rows(&scan(&world.root));
    assert_eq!(listed(&found), [("names#item.storm_wand", "Storm Wand")]);
    let stays = ["Fire Wand", "Ice Wand"].map(|name| (name.to_owned(), Reason::Texture));
    assert_eq!(left(&world), stays);
}

/// Every name in quotes, in the order they stand.
fn names(snbt: &str) -> Vec<&str> {
    let mut names: Vec<&str> = snbt
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|name| name.starts_with("Of "))
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn whatever_holds_a_thing_with_a_name_is_looked_through() {
    let item = |name: &str| {
        format!(r#"{{id:"stone",count:1,components:{{"minecraft:custom_name":"Of {name}"}}}}"#)
    };
    let holder = |id: &str, data: String| format!(r#"{{id:"minecraft:{id}",{data}}}"#);
    let slots = |name: &str| {
        let item = item(name);
        format!("[{{Slot:0b,{}]", &item[1..])
    };
    let blocks = [
        holder("barrel", format!("CustomName:\"Of the barrel\",Items:{}", slots("a barrel"))),
        holder("hopper", format!("Items:{}", slots("a hopper"))),
        holder("shulker_box", format!("Items:{}", slots("a box"))),
        holder("furnace", "CustomName:\"Of the furnace\"".to_owned()),
        holder("campfire", format!("Items:{}", slots("a fire"))),
        holder("chiseled_bookshelf", format!("Items:{}", slots("a shelf"))),
        holder("jukebox", format!("RecordItem:{}", item("a jukebox"))),
        holder("decorated_pot", format!("item:{}", item("a pot"))),
        holder("suspicious_sand", format!("item:{}", item("the sand"))),
        holder(
            "beehive",
            r#"bees:[{entity_data:{id:"bee",CustomName:"Of a bee"},ticks_in_hive:0}]"#.to_owned(),
        ),
        holder(
            "spawner",
            r#"SpawnPotentials:[{weight:1,data:{entity:{id:"zombie",CustomName:"Of a spawner"}}}]"#
                .to_owned(),
        ),
        holder(
            "trial_spawner",
            r#"normal_config:{spawn_potentials:[{weight:1,data:{entity:{id:"husk",CustomName:"Of a trial"}}}]}"#
                .to_owned(),
        ),
        holder(
            "chest",
            format!(
                r#"Items:[{{Slot:0b,id:"bundle",count:1,components:{{"minecraft:bundle_contents":[{}]}}}},
                {{Slot:1b,id:"shulker_box",count:1,components:{{"minecraft:container":[{{slot:0,item:{}}}]}}}},
                {{Slot:2b,id:"crossbow",count:1,components:{{"minecraft:charged_projectiles":[{}]}}}},
                {{Slot:3b,id:"bread",count:1,components:{{"minecraft:use_remainder":{}}}}}]"#,
                item("a bundle"),
                item("a boxed box"),
                item("a crossbow"),
                item("a meal"),
            ),
        ),
    ];
    let entities = [
        holder("glow_item_frame", format!("Item:{}", item("a frame"))),
        holder("item_display", format!("item:{}", item("a display"))),
        holder("item", format!("Item:{}", item("the floor"))),
        holder("hopper_minecart", format!("Items:{}", slots("a cart"))),
        holder(
            "armor_stand",
            format!(
                "CustomName:\"Of the air\",CustomNameVisible:1b,equipment:{{head:{}}}",
                item("a stand")
            ),
        ),
        holder("zombie", format!("HandItems:[{},{{}}]", item("a hand"))),
        holder("allay", format!("Inventory:[{}]", item("an allay"))),
        holder(
            "wandering_trader",
            format!(
                "Offers:{{Recipes:[{{buy:{},buyB:{},sell:{}}}]}}",
                item("a price"),
                item("a second price"),
                item("a trade")
            ),
        ),
        holder(
            "boat",
            r#"Passengers:[{id:"pig",CustomName:"Of a rider"}]"#.to_owned(),
        ),
    ];
    let in_chunk = |list: &[String]| list.join(",");
    let in_building = |list: &[String]| {
        let list = list.iter().map(|data| format!("{{nbt:{data}}}"));
        list.collect::<Vec<_>>().join(",")
    };
    let all = in_chunk(&blocks) + &in_chunk(&entities);
    let wanted = names(&all);
    assert_eq!(wanted.len(), 29);

    // The same things stand in a chunk and in a building a map puts up.
    let world = small(4325, "1.21.5", &in_chunk(&blocks), "");
    let chunk = format!("{{DataVersion:4325,Entities:[{}]}}", in_chunk(&entities));
    world.region(ENTITIES, &[(0, 2, &chunk)]);
    let mut found = rows(&scan(&world.root));
    found.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(said(&found), wanted);

    let building = format!(
        "{{DataVersion:4325,size:[I;1,1,1],palette:[],blocks:[{}],entities:[{}]}}",
        in_building(&blocks),
        in_building(&entities)
    );
    for path in [
        "datapacks/p/data/p/structure/town/inn.nbt",
        "generated/p/structures/town/inn.nbt",
    ] {
        let world = World::new(4325, "1.21.5", "");
        world.data(path, &building);
        let mut found = rows(&scan(&world.root));
        found.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(said(&found), wanted, "{path}");
        let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
        let written = gzipped_text(&std::fs::read(copy.path.join(path)).unwrap());
        let missing = wanted
            .iter()
            .find(|name| !written.contains(&format!("\"{}\"", name.to_uppercase())));
        assert_eq!(missing, None, "{path}");
    }
}

#[test]
fn a_component_is_read_in_every_form_it_has() {
    // Each with the texts a player reads of it.
    let forms: [(&str, &[&str]); 18] = [
        (r#""Plain words""#, &["Plain words"]),
        (r#"{"text":"In an object"}"#, &["In an object"]),
        (r#"["",{"text":"In a "},{"text":"list"}]"#, &["In a list"]),
        (
            r#"{"type":"text","text":"With a type","extra":[" and more"]}"#,
            &["With a type and more"],
        ),
        (
            r#"{"translate":"castle.none","fallback":"Instead of a key"}"#,
            &["Instead of a key"],
        ),
        (
            r#"{"translate":"castle.gate","with":[{"text":"A guest"},"3"]}"#,
            &["A guest"],
        ),
        (r#"{"translate":"castle.gate"}"#, &[]),
        (
            r#"{"text":"Point here","hoverEvent":{"action":"show_text","contents":"Under it"}}"#,
            &["Point here", "Under it"],
        ),
        (
            r#"{"text":"Point","hoverEvent":{"action":"show_item","contents":{"id":"stone","count":1,"tag":"{display:{Name:'\"Shown stone\"'}}"}}}"#,
            &["Shown stone", "Point"],
        ),
        (
            r#"{"text":"Who","hoverEvent":{"action":"show_entity","contents":{"type":"cow","id":"0-0-0-0-0","name":"The cow"}}}"#,
            &["Who", "The cow"],
        ),
        (
            r#"{"text":"Press","clickEvent":{"action":"run_command","value":"/say It runs"}}"#,
            &["It runs", "Press"],
        ),
        // What a click types, copies or opens is for no one to read.
        (
            r#"{"text":"Type","insertion":"Not this","clickEvent":{"action":"suggest_command","value":"/say Nor this"}}"#,
            &["Type"],
        ),
        (
            r#"{"text":"Open","clickEvent":{"action":"open_url","value":"https://example.com/no text"}}"#,
            &["Open"],
        ),
        (
            r#"{"text":"Turn","clickEvent":{"action":"change_page","value":"2"}}"#,
            &["Turn"],
        ),
        // What the game fills in is a value in the text.
        (
            r#"["Points: ",{"score":{"name":"@s","objective":"points"}}]"#,
            &["Points: %1$s"],
        ),
        (
            r#"{"selector":"@a","separator":{"text":" and then "}}"#,
            &[" and then "],
        ),
        (r#"["Press ",{"keybind":"key.jump"}]"#, &["Press %1$s"]),
        (
            r#"{"nbt":"lines[]","storage":"p:x","interpret":true,"separator":"next line"}"#,
            &["next line"],
        ),
    ];
    // Where the pieces of one meet there are marks.
    let marks = regex::Regex::new(r"<\d>").unwrap();
    for (component, wanted) in forms {
        let function = format!("tellraw @a {component}\n");
        let world = small(3465, "1.20.1", "", &function);
        let (rows, _, written) = spoken(&world, 3465);
        let texts = rows.iter().map(|(_, text)| marks.replace_all(text, ""));
        let texts: Vec<String> = texts.map(|text| text.trim().to_owned()).collect();
        let wanted: Vec<&str> = wanted.iter().map(|text| text.trim()).collect();
        assert_eq!(texts, wanted, "{component}");
        for text in [
            "Not this",
            "Nor this",
            "castle.gate",
            "key.jump",
            "example.com",
        ] {
            assert_eq!(
                function.contains(text),
                written.contains(text),
                "{component}"
            );
        }
    }
}

#[test]
fn every_command_that_shows_or_makes_something_is_read() {
    let sign = |line: &str| format!(r#"{{Text1:'{{"text":"{line}"}}'}}"#);
    let named = |name: &str| format!(r#"{{display:{{Name:'{{"text":"{name}"}}'}}}}"#);
    // Java 1.16.5 has the last `replaceitem`.
    let old = [
        format!("fill 0 1 0 1 1 0 oak_sign{} replace air", sign("Of fill")),
        format!(
            "replaceitem entity @p weapon stone{}",
            named("Of replaceitem")
        ),
        concat!(
            r#"loot give @p loot {"pools":[{"rolls":1,"entries":[{"type":"item","name":"stone","#,
            r#""functions":[{"function":"set_name","name":"Of loot"}]}]}]}"#
        )
        .to_owned(),
        "teammsg Of teammsg".to_owned(),
        "me Of me".to_owned(),
        "msg @a Of msg".to_owned(),
        "w @a Of w".to_owned(),
        "schedule function p:g 1t".to_owned(),
        "clone 0 0 0 1 1 1 2 2 2".to_owned(),
    ];
    let new = [
        "item replace block 1 2 3 container.0 with stone[item_name='Of item']",
        "item modify entity @p weapon {function:'set_lore',lore:['Of modify']}",
        "scoreboard objectives modify kills numberformat fixed 'Of a format'",
        "scoreboard players display name Mira kills 'Of display'",
        "scoreboard players display numberformat Mira kills fixed 'Of a number'",
        "team modify red suffix ' Of suffix'",
        "team modify red displayName 'Of a team'",
        "bossbar add p:b 'Of a bossbar'",
        "title @a actionbar 'Of the actionbar'",
        "execute if entity @p run return run tellraw @a 'Of return'",
        "$data modify storage p:x line set value '{\"text\":\"Of $(storage)\"}'",
        "setblock 1 2 3 command_block{Command:'say Of a block'}",
        "place template p:inn",
    ];
    for (version, release, lines) in [
        (2586, "1.16.5", old.to_vec()),
        (4189, "1.21.4", new.map(str::to_owned).to_vec()),
    ] {
        let function = lines.join("\n") + "\n";
        let world = small(version, release, "", &function);
        let found = scan(&world.root);
        assert_eq!(left(&world), [], "{release}");
        for (row, text) in rows(&found) {
            assert!(text.contains("Of "), "{row}: {text}");
        }
        let texts: String = rows(&found)
            .into_iter()
            .map(|(_, text)| text + "\n")
            .collect();
        let shown = lines.iter().filter(|line| line.contains("Of "));
        for line in shown {
            let from = line.rfind("Of ").unwrap();
            let words = line[from..].split(['"', '\'']).next().unwrap();
            assert!(texts.contains(words), "{line} in\n{texts}");
        }
    }
}

#[test]
fn a_picture_among_letters_stays_and_a_space_needs_not() {
    let function = "say [\u{e001}] The hunt has begun\n";
    let world = small(3465, "1.20.1", "", function);
    let said = |text: &str| {
        let out = tempfile::tempdir().unwrap();
        let copy = copy_to(&world.root, out.path(), "copy", |_, _| {
            Some(text.to_owned())
        });
        let written = std::fs::read_to_string(copy.path.join(function_path(3465))).unwrap();
        let refused = refused(&copy).into_iter().map(|(_, why)| why).next();
        (written, refused)
    };
    let kept = said("[\u{e001}] 사냥이 시작됐다");
    assert_eq!(kept, ("say [\u{e001}] 사냥이 시작됐다\n".to_owned(), None));
    for lost in ["사냥이 시작됐다", "[\u{e002}] 사냥이 시작됐다"] {
        let why = crate::world::Refusal::Picture('\u{e001}').to_string();
        assert_eq!(said(lost), (function.to_owned(), Some(why)));
    }
    // Some maps have letters that only move the next one closer.
    assert_eq!(
        crate::world::refusal(
            "level.dat!/displays/overworld",
            "1_2_3.text",
            "W\u{f801}hen",
            "언제"
        ),
        None
    );
}

#[test]
fn a_banner_and_its_mark_on_a_map_keep_one_name() {
    let banner = r#"{id:"minecraft:white_banner",x:1,y:70,z:1,CustomName:'{"text":"Watchtower"}'}"#;
    let world = small(3465, "1.20.1", banner, "say hi\n");
    let mark = r#"{Color:"white",Name:'{"text":"Watchtower"}',Pos:{X:1,Y:70,Z:1}}"#;
    let map = format!("{{data:{{scale:0b,banners:[{mark}]}}}}");
    world.data("data/map_0.dat", &map);
    let found = scan(&world.root);
    let named = rows(&found)
        .into_iter()
        .filter(|(_, text)| text == "Watchtower");
    assert_eq!(named.count(), 1);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    let map = gzipped_text(&std::fs::read(copy.path.join("data/map_0.dat")).unwrap());
    assert!(
        map.contains("WATCHTOWER") && !map.contains("Watchtower"),
        "{map}"
    );
    assert!(
        texts(&copy.path)
            .iter()
            .any(|text| text.contains("WATCHTOWER"))
    );
}
