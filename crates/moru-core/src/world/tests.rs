//! Authored fixtures; no player's save and no published map.

mod files;
mod hostile;
mod look;
mod patch;
mod pictures;
mod pieces;
mod places;
mod resources;
mod sample;
mod scenes;
mod scores;
mod screens;
mod typed;

use std::collections::BTreeMap;
use std::path::Path;

use sample::{World, chunk_text, files_below, gzipped_text, sectors, zipped};

use super::{Copied, Reason, translate};
use crate::output::FileOutput;
use crate::parsers::Entries;
use crate::scanner::{ScanResult, Scanner};

const TERRAIN: &str = "region/r.0.0.mca";
const ENTITIES: &str = "entities/r.0.0.mca";
const NETHER: &str = "DIM-1/region/r.-1.0.mca";

fn scan(path: &Path) -> ScanResult {
    Scanner::new("en_us", "ko_kr", &[]).scan(path).unwrap()
}

/// `path#key` and text of every row, a map's lists without their root.
fn rows(scan: &ScanResult) -> Vec<(String, String)> {
    scan.all_translation_pairs()
        .flat_map(|pair| {
            let path = pair.source_path.trim_start_matches(super::ROWS_ROOT);
            scan.source_entries(pair)
                .unwrap()
                .into_iter()
                .map(move |(key, text)| (format!("{path}#{key}"), text))
        })
        .collect()
}

fn listed(rows: &[(String, String)]) -> Vec<(&str, &str)> {
    rows.iter()
        .map(|(row, text)| (row.as_str(), text.as_str()))
        .collect()
}

fn pairs(rows: &Entries) -> impl Iterator<Item = (&str, &str)> {
    rows.iter().map(|(key, text)| (key.as_str(), text.as_str()))
}

/// Every row with what `translation` makes of its text.
fn outputs(
    scan: &ScanResult,
    translation: impl Fn(&str, &str) -> Option<String>,
) -> Vec<FileOutput> {
    scan.all_translation_pairs()
        .map(|pair| {
            let source = scan.source_entries(pair).unwrap();
            let fresh: Entries = source
                .iter()
                .filter_map(|(key, text)| Some((key.clone(), translation(key, text)?)))
                .collect();
            FileOutput {
                source_path: pair.source_path.clone(),
                full: fresh.clone(),
                fresh,
                source,
                ..FileOutput::default()
            }
        })
        .collect()
}

fn copy_to<F: Fn(&str, &str) -> Option<String>>(
    source: &Path,
    out: &Path,
    name: &str,
    translation: F,
) -> Copied {
    let files = outputs(&scan(source), translation);
    let destination = out.join(name);
    translate(source, &files, &[], &destination, "en_us", "ko_kr", &|_| ()).unwrap()
}

/// The keys of the rows a copy refused, each with its one reason.
fn refused(copy: &Copied) -> Vec<(&str, String)> {
    let rows = copy.refused.iter();
    rows.map(|row| (row.key.as_str(), row.reasons.join("\n")))
        .collect()
}

/// The words of `text` in capitals, its codes and arguments as they are:
/// different from the source everywhere, and no wider than it.
fn loud(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['§', '$', '%', '@']) {
        out.push_str(&rest[..at].to_uppercase());
        let kept = if rest[at..].starts_with("$(") {
            rest[at..].find(')').unwrap() + 1
        } else {
            rest[at..].chars().take(2).map(char::len_utf8).sum()
        };
        out.push_str(&rest[at..at + kept]);
        rest = &rest[at + kept..];
    }
    out + &rest.to_uppercase()
}

/// Java 1.20.1: components are JSON in strings.
fn castle() -> World {
    let world = World::new(
        3465,
        "1.20.1",
        r#",LevelName:"§lOld Castle",CustomBossEvents:{"castle:siege":{Name:'{"text":"The Siege"}',Value:3}},
           Player:{Inventory:[{Slot:0b,id:"minecraft:tripwire_hook",Count:1b,
             tag:{display:{Name:'{"text":"Golden Key","color":"gold"}'}}}]}"#,
    );
    world.region(
        TERRAIN,
        &[
            (
                0,
                2,
                r#"{DataVersion:3465,xPos:0,zPos:0,Status:"full",
  sections:[{Y:0b,block_states:{palette:[{Name:"minecraft:oak_sign"}],data:[L;1L,2L]}}],
  block_entities:[
    {id:"minecraft:sign",x:3,y:64,z:3,is_waxed:0b,
      front_text:{color:"black",messages:['{"text":"Welcome to"}','{"text":"the old"}','{"text":"castle"}','{"text":""}']},
      back_text:{color:"black",messages:['{"text":""}','{"text":""}','{"text":""}','{"text":""}']}},
    {id:"minecraft:hanging_sign",x:4,y:64,z:3,
      front_text:{messages:['""','{"text":"Shop","clickEvent":{"action":"run_command","value":"tellraw @s {\\"text\\":\\"Closed today\\"}"}}','""','""']}},
    {id:"minecraft:lectern",x:5,y:64,z:3,Page:0,Book:{id:"minecraft:written_book",Count:1b,
      tag:{title:"Old Diary",author:"Mira",pages:['{"text":"Day one.\\nIt rained."}','["",{"text":"Day two","bold":true},{"text":"\\n\\nThe gate was shut."}]']}}},
    {id:"minecraft:chest",x:6,y:64,z:3,CustomName:'{"text":"Supply Chest"}',Items:[
      {Slot:0b,id:"minecraft:tripwire_hook",Count:1b,tag:{display:{Name:'{"text":"Golden Key","color":"gold"}',Lore:['{"text":"Opens the gate"}','{"text":"of the old castle"}']}}},
      {Slot:1b,id:"minecraft:writable_book",Count:1b,tag:{pages:["Write your name here"]}},
      {Slot:2b,id:"minecraft:shulker_box",Count:1b,tag:{BlockEntityTag:{Items:[{Slot:0b,id:"minecraft:paper",Count:1b,tag:{display:{Name:'{"text":"Torn Map"}'}}}]}}}]},
    {id:"minecraft:command_block",x:7,y:64,z:3,Command:"/give @p tripwire_hook{display:{Name:'{\"text\":\"Golden Key\",\"color\":\"gold\"}'}} 1",LastOutput:'{"text":"Gave Golden Key"}',CustomName:'{"text":"@"}'},
    {id:"minecraft:command_block",x:8,y:64,z:3,Command:"execute as @e[type=villager,name=\"Old Guide\"] run tellraw @a [\"\",{\"text\":\"<Old Guide> Take the \\\"key\\\"\\nand go\"}]"},
    {id:"minecraft:command_block",x:9,y:64,z:3,Command:"clear @p tripwire_hook{display:{Name:'{\"text\":\"Golden Key\",\"color\":\"gold\"}'}} 1"},
    {id:"minecraft:spawner",x:10,y:64,z:3,SpawnData:{entity:{id:"minecraft:zombie",CustomName:'{"text":"Gate Keeper"}'}}}
  ]}"#,
            ),
            (1, 1, r#"{DataVersion:3465,block_entities:[]}"#),
            (
                40,
                4,
                r#"{DataVersion:3465,block_entities:[{id:"minecraft:sign",x:130,y:70,z:20,front_text:{messages:['{"text":"North tower"}','{"text":""}','{"text":""}','{"text":""}']}}]}"#,
            ),
        ],
    );
    world.region(
        ENTITIES,
        &[(
            0,
            2,
            r#"{DataVersion:3465,Position:[I;0,0],Entities:[
  {id:"minecraft:villager",Pos:[1.5d,64.0d,2.5d],CustomName:'{"text":"Old Guide"}',Tags:["guide"],
    Offers:{Recipes:[{buy:{id:"minecraft:tripwire_hook",Count:1b,tag:{display:{Name:'{"text":"Golden Key","color":"gold"}'}}},buyB:{id:"minecraft:air",Count:0b},sell:{id:"minecraft:bread",Count:3b,tag:{display:{Name:'{"text":"Warm Bread"}'}}}}]}},
  {id:"minecraft:armor_stand",Pos:[2.0d,64.0d,2.0d],CustomName:'{"text":"spawn_point"}'},
  {id:"minecraft:text_display",Pos:[3.0d,66.0d,2.0d],text:'{"text":"Choose a door"}'},
  {id:"minecraft:item_frame",Pos:[4.0d,65.0d,2.0d],Item:{id:"minecraft:filled_map",Count:1b,tag:{display:{Name:'{"text":"Castle Map"}'}}}},
  {id:"minecraft:chest_minecart",Pos:[5.0d,64.0d,2.0d],Items:[{Slot:0b,id:"minecraft:written_book",Count:1b,tag:{title:"Rules",author:"Mira",pages:['{"text":"Do not dig."}']}}]},
  {id:"minecraft:command_block_minecart",Pos:[6.0d,64.0d,2.0d],Command:"say The cart is leaving, @p!"}
  ]}"#,
        )],
    );
    world.region(
        NETHER,
        &[(
            31,
            3,
            r#"{DataVersion:2586,Level:{TileEntities:[{id:"minecraft:sign",x:-10,y:40,z:5,Text1:'{"text":"Turn back"}',Text2:'{"text":""}',Text3:'{"text":""}',Text4:'{"text":""}'}],Entities:[]}}"#,
        )],
    );
    world.data(
        "data/scoreboard.dat",
        r#"{DataVersion:3465,data:{
  Objectives:[{Name:"gold",CriteriaName:"dummy",DisplayName:'{"text":"Gold Found"}',RenderType:"integer"},
    {Name:"timer",CriteriaName:"dummy",DisplayName:'{"text":"timer"}',RenderType:"integer"},
    {Name:"Lives",CriteriaName:"dummy",DisplayName:'{"text":"Lives"}',RenderType:"integer"}],
  DisplaySlots:{sidebar:"Lives"},
  Teams:[{Name:"red",DisplayName:'{"text":"Red Team"}',MemberNamePrefix:'{"text":"[Red] "}',MemberNameSuffix:'{"text":""}',Players:["Mira"]}],
  PlayerScores:[{Name:"Golden Key",Objective:"gold",Score:3}]}}"#,
    );
    world.data(
        "data/command_storage_castle.dat",
        r#"{DataVersion:3465,data:{contents:{lines:{first:'{"text":"The storm is near"}',mode:"night"}}}}"#,
    );
    world.file(
        "datapacks/quest/pack.mcmeta",
        r#"{"pack":{"pack_format":15,"description":"Quests"}}"#,
    );
    world.file(
        "datapacks/quest/data/quest/functions/intro.mcfunction",
        INTRO,
    );
    world.file(
        "datapacks/quest/data/quest/advancements/gate.json",
        r#"{"display":{"icon":{"item":"minecraft:tripwire_hook","nbt":"{display:{Name:'{\"text\":\"Golden Key\",\"color\":\"gold\"}'}}"},"title":"Open Sesame","description":{"text":"Open the gate"}},
 "criteria":{"key":{"trigger":"minecraft:inventory_changed","conditions":{"items":[{"items":["minecraft:tripwire_hook"],"nbt":"{display:{Name:'{\"text\":\"Golden Key\",\"color\":\"gold\"}'}}"}]}}}}"#,
    );
    world.file(
        "datapacks/quest/data/quest/loot_tables/chests/gate.json",
        r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:iron_sword","functions":[
 {"function":"minecraft:set_name","name":{"text":"Rusty Blade"}},
 {"function":"minecraft:set_lore","lore":["Found by the gate"]}]}]}]}"#,
    );
    world.file(
        "datapacks/extra.zip",
        zipped(&[
            (
                "pack.mcmeta",
                br#"{"pack":{"pack_format":15,"description":""}}"#,
            ),
            (
                "data/extra/functions/bell.mcfunction",
                b"title @a actionbar {\"text\":\"The bell rings\"}\n",
            ),
        ]),
    );
    world.file(
        "resources.zip",
        zipped(&[
            (
                "pack.mcmeta",
                br#"{"pack":{"pack_format":15,"description":"Castle"}}"#,
            ),
            ("assets/quest/textures/item/key.png", b"\x89PNG not really"),
            (
                "assets/quest/lang/en_us.json",
                br#"{"quest.done":"Quest complete"}"#,
            ),
        ]),
    );
    world.file("icon.png", b"\x89PNG icon");
    world.file("poi/r.0.0.mca", b"");
    std::fs::create_dir(world.root.join("advancements")).unwrap();
    world
}

const INTRO: &str = r#"# The first thing anyone hears
tellraw @a {"text":"The gates are open","color":"yellow"}
execute as @a at @s run title @s subtitle ["Find the ",{"text":"Golden Key","color":"gold"}]
bossbar set castle:siege name "The Second Siege"
scoreboard objectives add deaths deathCount {"text":"Times Fallen"}
team modify red prefix {"text":"[Crimson] "}
tell @a[tag=late] You are late
summon minecraft:zombie ~ ~ ~ {CustomName:'{"text":"Night Watch"}',CustomNameVisible:1b}
$tellraw @a {"text":"Welcome, $(name)!"}
setblock 1 64 1 oak_sign{front_text:{messages:['{"text":"Beware"}','{"text":""}','{"text":""}','{"text":""}']}}
data modify entity @e[type=villager,name="Old Guide",limit=1] CustomName set value '{"text":"Old Guide"}'
scoreboard players set Golden\ Key gold 3
execute if entity @a[name=Mira] run say Mira is here
"#;

/// Java 1.21.8: components are NBT, and a list of mixed ones wraps its strings.
fn vault() -> World {
    let world = World::new(4440, "1.21.8", "");
    world.region(
        TERRAIN,
        &[(
            0,
            2,
            r#"{DataVersion:4440,xPos:0,zPos:0,sections:[],block_entities:[
  {id:"minecraft:sign",x:3,y:64,z:3,front_text:{messages:["Mind the","gap","",""]},back_text:{messages:["","","",""]}},
  {id:"minecraft:hanging_sign",x:4,y:64,z:3,front_text:{messages:["",{text:"Inn",click_event:{action:"run_command",command:"say Come in"}},"",""]}},
  {id:"minecraft:lectern",x:5,y:64,z:3,Book:{id:"minecraft:written_book",count:1,components:{"minecraft:written_book_content":
    {title:{raw:"Field Notes"},author:"Mira",pages:[{raw:"Day one"},{raw:{text:"Day two",bold:1b,extra:[" and three"]}}]}}}},
  {id:"minecraft:chest",x:6,y:64,z:3,CustomName:"Lost Property",Items:[
    {Slot:0b,id:"minecraft:trial_key",count:1,components:{"minecraft:custom_name":{text:"Vault Key",color:"gold"},"minecraft:lore":["For the vault",{text:"Keep it dry"}],"minecraft:custom_data":{quest:"vault_key"}}},
    {Slot:1b,id:"minecraft:shulker_box",count:1,components:{"minecraft:container":[{slot:0,item:{id:"minecraft:paper",count:1,components:{"minecraft:item_name":"Torn Page"}}}]}}]},
  {id:"minecraft:command_block",x:7,y:64,z:3,Command:"give @p trial_key[custom_name={text:\"Vault Key\",color:\"gold\"},lore=[\"For the vault\",{text:'Keep it dry'}]] 1"},
  {id:"minecraft:command_block",x:8,y:64,z:3,Command:"execute if items entity @p weapon.mainhand trial_key[custom_name={text:\"Vault Key\",color:\"gold\"}] run title @p title \"You may enter\""},
  {id:"minecraft:command_block",x:9,y:64,z:3,Command:"dialog show @a {type:notice,title:'Gate keeper',body:[{type:plain_message,contents:\"Who goes there?\"}],action:{label:Leave,action:{type:run_command,command:\"say Goodbye\"}}}"}
  ]}"#,
        )],
    );
    world.region(
        ENTITIES,
        &[(
            0,
            2,
            r#"{DataVersion:4440,Entities:[
  {id:"minecraft:villager",Pos:[1.5d,64.0d,2.5d],CustomName:"Rina",Offers:{Recipes:[
    {buy:{id:"minecraft:trial_key",count:1,components:{"minecraft:custom_name":{text:"Vault Key",color:"gold"}}},sell:{id:"minecraft:map",count:1,components:{"minecraft:custom_name":"Vault Map"}}}]}},
  {id:"minecraft:text_display",Pos:[3.0d,66.0d,2.0d],text:["Floor ",{text:"Two",bold:1b}]}
  ]}"#,
        )],
    );
    world.data(
        "data/scoreboard.dat",
        r#"{DataVersion:4440,data:{Objectives:[{Name:"keys",DisplayName:"Keys Found",format:{type:"fixed",value:{text:"many"}}}],Teams:[],PlayerScores:[]}}"#,
    );
    let pack = |path: &str, contents: &str| {
        world.file(&format!("datapacks/vault/data/vault/{path}"), contents);
    };
    pack(
        "function/start.mcfunction",
        "tellraw @a [{text:\"The vault \",color:gold},'is open',{\"text\":\"\\u0021\"}]\n\
         execute as @e[type=villager,name=Rina] run say Hello\n\
         $tellraw @a {text:\"Room $(room) is next\",hover_event:{action:show_text,value:\"Go there\"}}\n\
         item replace entity @p hotbar.0 with paper[item_name='Torn Page',written_book_content={pages:[]}]\n\
         function vault:line {who:\"Rina\"}\n",
    );
    pack(
        "dialog/rules.json",
        r#"{"type":"minecraft:confirmation","title":"House rules","body":{"type":"minecraft:plain_message","contents":{"text":"No running."}},"yes":{"label":"Agree"},"no":{"label":"Refuse","tooltip":"You can't stay"}}"#,
    );
    pack(
        "jukebox_song/theme.json",
        r#"{"sound_event":"vault:theme","description":"Song of the Vault","length_in_seconds":90,"comparator_output":3}"#,
    );
    pack(
        "recipe/lamp.json",
        r#"{"type":"minecraft:crafting_shapeless","ingredients":["minecraft:coal"],"result":{"id":"minecraft:torch","count":1,"components":{"minecraft:custom_name":"Old Lamp"}}}"#,
    );
    pack(
        "predicate/has_key.json",
        r#"{"condition":"minecraft:entity_properties","entity":"this","predicate":{"equipment":{"mainhand":{"components":{"minecraft:custom_name":{"text":"Vault Key","color":"gold"}}}}}}"#,
    );
    world
}

#[test]
fn every_source_of_a_1_20_map_becomes_a_row() {
    let world = castle();
    let scan = scan(&world.root);
    assert_eq!(
        listed(&rows(&scan)),
        [
            ("names#item.castle_map", "Castle Map"),
            ("names#entity.gate_keeper", "Gate Keeper"),
            ("names#item.golden_key.compared", "Golden Key"),
            ("names#entity.mira", "Mira"),
            ("names#entity.night_watch", "Night Watch"),
            ("names#entity.old_guide.compared", "Old Guide"),
            ("names#item.rusty_blade", "Rusty Blade"),
            ("names#container.supply_chest", "Supply Chest"),
            ("names#item.torn_map", "Torn Map"),
            ("names#item.warm_bread", "Warm Bread"),
            ("items#golden_key.lore", "Opens the gate\nof the old castle"),
            ("items#rusty_blade.lore", "Found by the gate"),
            ("books#rules.title", "Rules"),
            ("books#rules.page.1", "Do not dig."),
            ("books#old_diary.title", "Old Diary"),
            ("books#old_diary.page.1", "Day one.\nIt rained."),
            (
                "books#old_diary.page.2.styled",
                "Day two<2>\n\nThe gate was shut."
            ),
            ("books#book.quill.1", "Write your name here"),
            (
                "signs/overworld#3_64_3.front",
                "Welcome to\nthe old\ncastle"
            ),
            ("signs/overworld#4_64_3.hanging_front", "Shop"),
            ("signs/overworld#130_70_20.front", "North tower"),
            ("signs/quest/quest#intro#10.front", "Beware"),
            ("signs/the_nether#-10_40_5.front", "Turn back"),
            ("displays/overworld#3_66_2.text", "Choose a door"),
            ("commands/overworld#6_64_2.say", "The cart is leaving, @p!"),
            ("commands/overworld#4_64_3.tellraw", "Closed today"),
            (
                "commands/overworld#8_64_3.tellraw",
                "Take the \"key\"\nand go"
            ),
            ("functions/extra/extra#bell#1.actionbar", "The bell rings"),
            (
                "functions/quest/quest#intro#2.tellraw",
                "The gates are open"
            ),
            (
                "functions/quest/quest#intro#3.subtitle.styled",
                "Find the <2>Golden Key"
            ),
            ("functions/quest/quest#intro#4.bossbar", "The Second Siege"),
            ("functions/quest/quest#intro#5.objective", "Times Fallen"),
            ("functions/quest/quest#intro#6.prefix", "[Crimson]"),
            ("functions/quest/quest#intro#7.tell", "You are late"),
            ("functions/quest/quest#intro#9.tellraw", "Welcome, $(name)!"),
            ("functions/quest/quest#intro#13.say", "Mira is here"),
            ("advancements/quest/quest#gate.title", "Open Sesame"),
            ("advancements/quest/quest#gate.description", "Open the gate"),
            ("level#objective.gold.name", "Gold Found"),
            ("level#objective.lives.name", "Lives"),
            ("level#team.red.name", "Red Team"),
            ("level#team.red.prefix", "[Red]"),
            ("level#level.name", "§lOld Castle"),
            ("level#bossbar.castle_siege.name", "The Siege"),
            ("storage#castle.lines.first.text", "The storm is near"),
            ("resources#pack.description", "Castle"),
            (
                "resources.zip!/assets/quest/lang/en_us.json#quest.done",
                "Quest complete"
            ),
        ]
    );
    let map = scan.map.unwrap();
    assert_eq!(
        (
            map.name.as_str(),
            map.release.as_deref(),
            map.regions,
            map.chunks
        ),
        ("Old Castle", Some("1.20.1"), 3, 5)
    );
    assert_eq!(map.sources["signs"], 5);
    assert_eq!(map.sources["item_names"], 8);
    assert_eq!((map.unreadable.chunks(), map.left.len()), (0, 0));
}

#[test]
fn every_source_of_a_1_21_map_becomes_a_row() {
    let world = vault();
    let scan = scan(&world.root);
    assert_eq!(
        listed(&rows(&scan)),
        [
            ("names#container.lost_property", "Lost Property"),
            ("names#entity.mira", "Mira"),
            ("names#item.old_lamp", "Old Lamp"),
            ("names#item.torn_page", "Torn Page"),
            ("names#item.vault_key.compared", "Vault Key"),
            ("names#item.vault_map", "Vault Map"),
            ("items#vault_key.lore", "For the vault\nKeep it dry"),
            ("books#field_notes.title", "Field Notes"),
            ("books#field_notes.page.1", "Day one"),
            ("books#field_notes.page.2.styled", "Day two<2> and three"),
            ("signs/overworld#3_64_3.front", "Mind the\ngap"),
            ("signs/overworld#4_64_3.hanging_front", "Inn"),
            ("displays/overworld#3_66_2.text.styled", "Floor <2>Two"),
            ("commands/overworld#4_64_3.say", "Come in"),
            ("commands/overworld#8_64_3.title", "You may enter"),
            ("commands/overworld#9_64_3.dialog.title", "Gate keeper"),
            (
                "commands/overworld#9_64_3.dialog.body.1.contents",
                "Who goes there?"
            ),
            ("commands/overworld#9_64_3.dialog.action.label", "Leave"),
            (
                "commands/overworld#9_64_3.dialog.action.action.say",
                "Goodbye"
            ),
            (
                "functions/vault/vault#start#1.tellraw.styled",
                "The vault <2>is open<3>!"
            ),
            ("functions/vault/vault#start#2.say", "Hello"),
            (
                "functions/vault/vault#start#3.tellraw",
                "Room $(room) is next"
            ),
            ("functions/vault/vault#start#3.tellraw.hover", "Go there"),
            ("dialogs/vault/vault#rules.title", "House rules"),
            ("dialogs/vault/vault#rules.body.contents", "No running."),
            ("dialogs/vault/vault#rules.yes.label", "Agree"),
            ("dialogs/vault/vault#rules.no.label", "Refuse"),
            ("dialogs/vault/vault#rules.no.tooltip", "You can't stay"),
            (
                "descriptions/vault/vault#theme.description",
                "Song of the Vault"
            ),
            ("level#objective.keys.name", "Keys Found"),
            ("level#objective.keys.score", "many"),
        ]
    );
    // A function passes her name on, and nothing says what for.
    let left = scan.map.unwrap().left;
    assert_eq!(
        left.iter()
            .map(|left| (left.text.as_str(), left.reason))
            .collect::<Vec<_>>(),
        [("Rina", Reason::Stored)]
    );
}

/// The texts of a map, without the keys they are listed by.
fn texts(path: &Path) -> Vec<String> {
    let mut texts: Vec<String> = rows(&scan(path))
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    texts.sort();
    texts
}

#[test]
fn a_copy_without_translations_is_the_same_save() {
    for world in [castle(), vault()] {
        // A language file is added even when its text stays the same.
        let own = |key: &str, text: &str| (key != "quest.done").then(|| text.to_owned());
        let same = copy_to(&world.root, &world.out, "same", own);
        assert_eq!((same.changed, same.translated), (0, 0));
        assert_eq!(files_below(&world.root), files_below(&same.path));
        let none = copy_to(&world.root, &world.out, "none", |_, _| None);
        assert_eq!(files_below(&world.root), files_below(&none.path));
        assert!(same.refused.is_empty() && none.refused.is_empty());
        let time = |path: &Path| {
            std::fs::metadata(path.join(TERRAIN))
                .unwrap()
                .modified()
                .unwrap()
        };
        assert_eq!(time(&world.root), time(&same.path));
    }
    // Folders without files are part of a save too.
    let world = castle();
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| None);
    assert!(copy.path.join("advancements").is_dir());
}

#[test]
fn a_translated_copy_has_every_text_and_nothing_else_changed() {
    for world in [castle(), vault()] {
        let before = files_below(&world.root);
        let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
        assert_eq!(
            files_below(&world.root),
            before,
            "the source stays as it was"
        );
        assert!(copy.refused.is_empty(), "{:?}", copy.refused);
        assert!(copy.left.iter().all(|left| left.reason == Reason::Stored));

        let mut expected: Vec<String> = texts(&world.root).iter().map(|text| loud(text)).collect();
        expected.sort();
        let mut found = texts(&copy.path);
        // The world's pack keeps its English beside the new Korean.
        if let Some(english) = found.iter_mut().find(|text| *text == "Quest complete") {
            *english = loud(english);
        }
        found.sort();
        assert_eq!(found, expected);

        let after: BTreeMap<_, _> = files_below(&copy.path).into_iter().collect();
        for (path, bytes) in &before {
            let same = after[path] == *bytes;
            let opaque = ["icon.png", "session.lock", "pack.mcmeta", "poi/r.0.0.mca"]
                .iter()
                .any(|name| path.ends_with(name));
            assert!(same || !opaque, "{path} changed");
        }
    }
}

#[test]
fn only_the_chunks_with_text_are_written_again() {
    let world = castle();
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    let before = world.read(TERRAIN);
    let after = std::fs::read(copy.path.join(TERRAIN)).unwrap();
    assert_eq!(sectors(&before, 1), sectors(&after, 1));
    // The timestamps, the locations and each record's compression.
    assert_eq!(
        before[sample::SECTOR..2 * sample::SECTOR],
        after[sample::SECTOR..2 * sample::SECTOR]
    );
    assert_eq!((sectors(&after, 0)[4], sectors(&after, 40)[4]), (2, 4));
    let source = chunk_text(&before, 0);
    let mut expected = source.clone();
    for (from, to) in [
        ("Welcome to", "WELCOME TO"),
        ("the old\\\"}", "THE OLD\\\"}"),
        ("\\\"castle\\\"", "\\\"CASTLE\\\""),
        ("\\\"Shop\\\"", "\\\"SHOP\\\""),
        ("Closed today", "CLOSED TODAY"),
        ("Old Diary", "OLD DIARY"),
        ("Mira", "MIRA"),
        ("Day one.\\\\nIt rained.", "DAY ONE.\\\\nIT RAINED."),
        ("Day two", "DAY TWO"),
        ("The gate was shut.", "THE GATE WAS SHUT."),
        ("Supply Chest", "SUPPLY CHEST"),
        ("Opens the gate", "OPENS THE GATE"),
        ("of the old castle", "OF THE OLD CASTLE"),
        ("Write your name here", "WRITE YOUR NAME HERE"),
        ("Torn Map", "TORN MAP"),
        ("Golden Key", "GOLDEN KEY"),
        ("Gave GOLDEN KEY", "Gave Golden Key"),
        ("Old Guide", "OLD GUIDE"),
        ("Take the", "TAKE THE"),
        ("key\\\\\\\"\\\\nand go", "KEY\\\\\\\"\\\\nAND GO"),
        ("Gate Keeper", "GATE KEEPER"),
    ] {
        assert!(expected.contains(from), "{from}");
        expected = expected.replace(from, to);
    }
    assert_eq!(chunk_text(&after, 0), expected);
}

/// One word for each test name, so a mix-up shows.
fn korean(_: &str, text: &str) -> Option<String> {
    Some(
        match text {
            "Golden Key" => "황금 열쇠",
            "Old Guide" => "늙은 \"안내자\"",
            "Vault Key" => "금고 열쇠",
            "Take the \"key\"\nand go" => "\"열쇠\"를\n가져가",
            _ => return None,
        }
        .to_owned(),
    )
}

#[test]
fn a_name_changes_in_every_command_trade_and_test_that_compares_it() {
    let world = castle();
    let copy = copy_to(&world.root, &world.out, "copy", korean);
    let count = |text: &str, name: &str| text.matches(name).count();
    let terrain = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    // The chest's key, `give` and `clear`; the log of a command stays.
    assert_eq!(
        (count(&terrain, "황금 열쇠"), count(&terrain, "Golden Key")),
        (3, 1)
    );
    assert!(terrain.contains(r#"\"text\":\"Gave Golden Key\""#));
    assert!(
        terrain.contains(r#"name=\"늙은 \\\"안내자\\\"\"]"#),
        "{terrain}"
    );
    assert!(
        terrain.contains(r#"<늙은 \\\"안내자\\\"> \\\"열쇠\\\"를\\n가져가"#),
        "{terrain}"
    );
    let entities = chunk_text(&std::fs::read(copy.path.join(ENTITIES)).unwrap(), 0);
    assert_eq!(
        (
            count(&entities, "황금 열쇠"),
            count(&entities, "Golden Key")
        ),
        (1, 0)
    );
    assert!(
        entities.contains(r#"CustomName:"{\"text\":\"늙은 \\\"안내자\\\"\"}""#),
        "{entities}"
    );
    let level = gzipped_text(&std::fs::read(copy.path.join("level.dat")).unwrap());
    assert!(level.contains("황금 열쇠") && !level.contains("Golden Key"));
    let read = |path: &str| {
        std::fs::read_to_string(copy.path.join("datapacks/quest/data/quest").join(path)).unwrap()
    };
    let advancement = read("advancements/gate.json");
    assert_eq!(
        (
            count(&advancement, "황금 열쇠"),
            count(&advancement, "Golden Key")
        ),
        (2, 0)
    );
    let intro = read("functions/intro.mcfunction");
    assert!(intro.contains(
        r#"entity @e[type=villager,name="늙은 \"안내자\"",limit=1] CustomName set value '{"text":"늙은 \\"안내자\\""}'"#
    ), "{intro}");
    // Who holds a score is no name, whatever it reads.
    assert!(intro.contains(r"scoreboard players set Golden\ Key gold 3"));
    let scores = gzipped_text(&std::fs::read(copy.path.join("data/scoreboard.dat")).unwrap());
    assert!(scores.contains(r#"{Name:"Golden Key",Objective:"gold""#));

    let world = vault();
    let copy = copy_to(&world.root, &world.out, "copy", korean);
    let terrain = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert_eq!(
        (count(&terrain, "금고 열쇠"), count(&terrain, "Vault Key")),
        (3, 0)
    );
    assert!(terrain.contains(r#"{quest:"vault_key"}"#));
    let predicate = "datapacks/vault/data/vault/predicate/has_key.json";
    let predicate = std::fs::read_to_string(copy.path.join(predicate)).unwrap();
    assert!(predicate.contains(r#""minecraft:custom_name":{"text":"금고 열쇠","color":"gold"}"#));
}

/// A map of one chunk with these block entities, and one function.
fn small(version: i32, release: &str, blocks: &str, function: &str) -> World {
    let world = World::new(version, release, "");
    world.region(
        TERRAIN,
        &[(
            0,
            2,
            &format!("{{DataVersion:{version},block_entities:[{blocks}]}}"),
        )],
    );
    world.file(function_path(version), function);
    world
}

/// Java 1.21 renamed the folder.
fn function_path(version: i32) -> &'static str {
    if version < 3953 {
        "datapacks/p/data/p/functions/f.mcfunction"
    } else {
        "datapacks/p/data/p/function/f.mcfunction"
    }
}

fn left(world: &World) -> Vec<(String, Reason)> {
    scan(&world.root)
        .map
        .unwrap()
        .left
        .into_iter()
        .map(|left| (left.text, left.reason))
        .collect()
}

#[test]
fn a_name_stays_everywhere_when_one_place_cant_follow() {
    let chest = |name: &str| {
        format!(
            r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{{Slot:0b,id:"minecraft:paper",Count:1b,tag:{{display:{{Name:'{{"text":"{name}"}}'}}}}}}]}}"#
        )
    };
    for (function, reason) in [
        // Which command it is comes in when the function runs.
        (
            "$$(command) @s paper{display:{Name:'{\"text\":\"Pass\"}'}}",
            Reason::Stored,
        ),
        ("function p:check {name:\"Pass\"}", Reason::Stored),
        (
            "data modify storage p:x wanted set value '{\"text\":\"Pass\"}'\ndata modify storage p:x plain set value \"Pass\"",
            Reason::Stored,
        ),
        (
            "say who has it, @a[nbt={Inventory:[{tag:{display:{Name:'{\"text\":\"Pass\"}'}}}]}]?",
            Reason::UnreadCommand,
        ),
        ("some_mod:check \"Pass", Reason::UnreadCommand),
    ] {
        let world = small(3465, "1.20.1", &chest("Pass"), function);
        let scan = scan(&world.root);
        assert!(
            !rows(&scan).iter().any(|(_, text)| text == "Pass"),
            "{function}"
        );
        assert_eq!(left(&world), [("Pass".to_owned(), reason)], "{function}");
    }
    // Only the same words count: a passport is no pass.
    let world = small(
        3465,
        "1.20.1",
        &chest("Pass"),
        "function p:check {name:\"Passport\"}",
    );
    assert_eq!(left(&world), [("Passport".to_owned(), Reason::Argument)]);

    // The resource pack draws it by name.
    let world = small(3465, "1.20.1", &chest("Royal Pass"), "");
    world.file(
        "resources.zip",
        zipped(&[(
            "assets/minecraft/optifine/cit/pass.properties",
            b"type=item\nitems=paper\nnbt.display.Name=ipattern:*royal pass*\n",
        )]),
    );
    assert_eq!(left(&world), [("Royal Pass".to_owned(), Reason::Texture)]);

    // A chunk this version of moru can't read could hold the other one.
    let world = small(
        3465,
        "1.20.1",
        &chest("Pass"),
        "clear @p paper{display:{Name:'{\"text\":\"Pass\"}'}}",
    );
    assert_eq!(left(&world), []);
    world.region("region/r.1.0.mca", &[(3, 127, "{}")]);
    assert_eq!(left(&world), [("Pass".to_owned(), Reason::UnreadChunks)]);
    assert_eq!(
        scan(&world.root).map.unwrap().unreadable.compressions,
        BTreeMap::from([(127, 1)])
    );
}

#[test]
fn a_name_no_one_ever_sees_is_no_work() {
    let summon = |entity: &str, tag: &str| format!("summon {entity} ~ ~ ~ {{{tag}}}");
    let name = |name: &str| format!(r#"CustomName:'{{"text":"{name}"}}'"#);
    let lines = [
        // Shown over its head, or when someone looks at it.
        summon("pig", &name("Sir Oink")),
        summon("pig", &name("bacon")),
        summon("armor_stand", &(name("Shop") + ",CustomNameVisible:1b")),
        summon("armor_stand", &(name("shop_2") + ",CustomNameVisible:1b")),
        r#"data modify entity @e[type=cat,limit=1] CustomName set value '"tabby"'"#.to_owned(),
        // Chat shows it.
        summon("armor_stand", &name("Old Voice")),
        r#"execute as @e[type=armor_stand,name="Old Voice"] run say Who goes there?"#.to_owned(),
        // For commands.
        summon("armor_stand", &name("Spawn Point")),
        summon("item_display", &name("Left Arm")),
        summon(
            "text_display",
            &(name("Title Card") + r#",text:'"Chapter One"'"#),
        ),
        summon("marker", &(name("Door") + ",CustomNameVisible:1b")),
        summon("rabbit", &name("ball_2")),
        summon("rabbit", &name("ballTwo")),
        format!("data merge entity @s {{{}}}", name("mossling")),
        r#"data modify entity @s CustomName set value '"mossling"'"#.to_owned(),
    ];
    let world = small(3465, "1.20.1", "", &lines.join("\n"));
    let texts = rows(&scan(&world.root));
    let texts: Vec<&str> = texts.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "bacon",
            "Old Voice",
            "Shop",
            "shop_2",
            "Sir Oink",
            "tabby",
            "Chapter One",
            "Who goes there?",
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(
            if text == "Old Voice" {
                "늙은이"
            } else {
                text
            }
            .to_owned(),
        )
    });
    let path = "datapacks/p/data/p/functions/f.mcfunction";
    let written = std::fs::read_to_string(copy.path.join(path)).unwrap();
    assert_eq!(written.matches("늙은이").count(), 2, "{written}");
}

#[test]
fn selectors_only_follow_where_they_can_hold_another_language() {
    let guide = r#"{id:"minecraft:mob_spawner",x:1,y:1,z:1,SpawnData:{id:"minecraft:villager",CustomName:"Guide"}}"#;
    // Java 1.12's selectors take letters, digits and underscores only.
    let world = small(
        1343,
        "1.12.2",
        guide,
        "execute @e[name=Guide] ~ ~ ~ say Hello there",
    );
    assert_eq!(left(&world), [("Guide".to_owned(), Reason::Command)]);
    let named: Vec<_> = rows(&scan(&world.root))
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert_eq!(named, ["Hello there"]);
    // `testfor` compares NBT, which holds anything.
    let world = small(
        1343,
        "1.12.2",
        guide,
        "testfor @e[type=villager] {CustomName:\"Guide\"}",
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some("안내자".to_owned())
    });
    let function = copy.path.join("datapacks/p/data/p/functions/f.mcfunction");
    assert_eq!(
        std::fs::read_to_string(function).unwrap(),
        "testfor @e[type=villager] {CustomName:\"안내자\"}"
    );

    // Players keep their own names, and a negated test is still one.
    let mob = r#"{id:"minecraft:spawner",x:1,y:1,z:1,SpawnData:{entity:{id:"minecraft:villager",CustomName:'{"text":"Guide"}'}}}"#;
    let world = small(
        3465,
        "1.20.1",
        mob,
        "kill @e[type=villager,name=!Guide]\nsay hi\ntag @a[name=Guide] add x\ntellraw @a {\"selector\":\"@e[name=Guide]\"}",
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        (text == "Guide").then(|| "안내자".to_owned())
    });
    let function = copy.path.join("datapacks/p/data/p/functions/f.mcfunction");
    assert_eq!(
        std::fs::read_to_string(function).unwrap(),
        "kill @e[type=villager,name=!\"안내자\"]\nsay hi\ntag @a[name=Guide] add x\ntellraw @a {\"selector\":\"@e[name=\\\"안내자\\\"]\"}"
    );
}

#[test]
fn names_a_command_tells_apart_never_get_one_translation() {
    let item = |slot: u8, name: &str| {
        format!(
            r#"{{Slot:{slot}b,id:"minecraft:paper",Count:1b,tag:{{display:{{Name:'{{"text":"{name}"}}'}}}}}}"#
        )
    };
    let chest = format!(
        r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{},{},{},{}]}}"#,
        item(0, "Red Key"),
        item(1, "Crimson Key"),
        item(2, "Bread"),
        item(3, "Loaf"),
    );
    let world = small(
        3465,
        "1.20.1",
        &chest,
        "clear @p paper{display:{Name:'{\"text\":\"Red Key\"}'}}",
    );
    let translation = |_: &str, text: &str| {
        Some(
            if text.ends_with("Key") {
                "빨간 열쇠"
            } else {
                "빵"
            }
            .to_owned(),
        )
    };
    let copy = copy_to(&world.root, &world.out, "copy", translation);
    let terrain = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert!(terrain.contains("Red Key") && terrain.contains("Crimson Key"));
    // Nothing tells these two apart, so they may share a word.
    assert_eq!(terrain.matches('빵').count(), 2);
    let same_name = super::Refusal::SameName;
    assert_eq!(
        refused(&copy),
        ["item.crimson_key", "item.red_key.compared"].map(|key| (key, same_name.to_string()))
    );

    // The job sees it too, by the names' own rows.
    let scan = scan(&world.root);
    let pair = scan.all_translation_pairs().next().unwrap();
    let names = scan.source_entries(pair).unwrap();
    let texts: Entries = names
        .iter()
        .map(|(key, text)| (key.clone(), translation(key, text).unwrap()))
        .collect();
    assert_eq!(
        super::conflicts(&pair.source_path, pairs(&names), |key| texts
            .get(key)
            .map(String::as_str)),
        ["item.crimson_key", "item.red_key.compared"].map(|key| (key, same_name))
    );
}

/// What `translation` makes of a function in a save of `version`.
fn function_with(
    version: i32,
    source: &str,
    translation: impl Fn(&str, &str) -> Option<String>,
) -> String {
    let world = small(version, "1", "", source);
    let copy = copy_to(&world.root, &world.out, "copy", translation);
    std::fs::read_to_string(copy.path.join(function_path(version))).unwrap()
}

#[test]
fn every_layer_of_escapes_is_kept() {
    let said = |_: &str, text: &str| {
        let score = if text.contains("%1$s") { "%1$s" } else { "" };
        Some(format!("그는 \"네\"라고 \\ 했다{score}"))
    };
    for (version, source, expected) in [
        (
            3465,
            r#"tellraw @a {"text":"He said \"yes\""}"#,
            r#"tellraw @a {"text":"그는 \"네\"라고 \\ 했다"}"#,
        ),
        // JSON in SNBT, in either quote.
        (
            3465,
            r#"summon pig ~ ~ ~ {CustomName:'{"text":"It\u0027s \\"Bob\\""}'}"#,
            r#"summon pig ~ ~ ~ {CustomName:'{"text":"그는 \\"네\\"라고 \\\\ 했다"}'}"#,
        ),
        (
            3465,
            r#"summon pig ~ ~ ~ {CustomName:"{\"text\":\"Bob\",\"color\":\"\u0072ed\"}"}"#,
            r#"summon pig ~ ~ ~ {CustomName:"{\"text\":\"그는 \\\"네\\\"라고 \\\\ 했다\",\"color\":\"\u0072ed\"}"}"#,
        ),
        // A command in a component in SNBT.
        (
            3465,
            r#"setblock 1 2 3 oak_sign{front_text:{messages:['{"text":"","clickEvent":{"action":"run_command","value":"tellraw @s \\"Hey\\""}}','""','""','""']}}"#,
            r#"setblock 1 2 3 oak_sign{front_text:{messages:['{"text":"","clickEvent":{"action":"run_command","value":"tellraw @s \\"그는 \\\\\\"네\\\\\\"라고 \\\\\\\\ 했다\\""}}','""','""','""']}}"#,
        ),
        // SNBT since 1.21.5, a bare word included.
        (
            4440,
            r#"give @s paper[custom_name={text:Letter,color:'\x72ed'}]"#,
            r#"give @s paper[custom_name={text:'그는 "네"라고 \\ 했다',color:'\x72ed'}]"#,
        ),
        // A line of dialogue in a macro keeps its argument.
        (
            4440,
            r#"$execute as $(who) run tellraw @a ["",{text:"<Bob> Hi"},{"score":{"name":"$(who)","objective":"x"}}]"#,
            r#"$execute as $(who) run tellraw @a ["",{text:"<그는 \"네\"라고 \\ 했다> 그는 \"네\"라고 \\ 했다"},{"score":{"name":"$(who)","objective":"x"}}]"#,
        ),
    ] {
        assert_eq!(function_with(version, source, said), expected, "{source}");
        assert_eq!(
            function_with(version, source, |_, text| Some(text.to_owned())),
            source
        );
    }
}

#[test]
fn line_breaks_and_continued_lines_keep_the_file_whole() {
    let two = |_: &str, _: &str| Some("하나\n둘".to_owned());
    // JSON writes the break; the lines around stay where they were.
    assert_eq!(
        function_with(
            3465,
            "\u{feff}# x\r\n\ttellraw @a {\"text\":\"One\\nTwo\"}\r\nkill @e[type=pig]\r\n",
            two
        ),
        "\u{feff}# x\r\n\ttellraw @a {\"text\":\"하나\\n둘\"}\r\nkill @e[type=pig]\r\n"
    );
    // Before 1.21.5 SNBT has no spelling for it, so the text stays.
    let give = "give @s written_book{title:\"T\",author:\"A_1\",pages:['{\"text\":\"One\"}']}";
    assert!(function_with(3465, give, two).contains(r#"{"text":"하나\\n둘"}"#));
    assert_eq!(function_with(3465, "say One", two), "say One");
    // A command over several lines is one command.
    let source = "give @s paper{display:{Name:'{\"text\":\\\n    \"Long \\\n    Letter\"}'}} \\\n    2\nsay ok";
    let long = |_: &str, text: &str| (text == "Long Letter").then(|| "긴 편지".to_owned());
    assert_eq!(
        function_with(3465, source, long),
        "give @s paper{display:{Name:'{\"text\":\\\n    \"긴 편지\"\\\n    }'}} \\\n    2\nsay ok"
    );
    // A file's last line has to have something, or the game finds nothing that
    // the line before goes on to, and drops the function.
    let friend = |_: &str, _: &str| Some("안녕, 친구!".to_owned());
    for (source, expected) in [
        ("say Hello \\\nthere", "say 안녕, 친구\\\n!"),
        ("say Hello \\\nmy \\\nfriend", "say 안녕, 친구\\\n\\\n!"),
        (
            "tellraw @a \"Hello \\\nthere\"",
            "tellraw @a \"안녕, 친구!\\\n\"",
        ),
        ("say \\\nHello", "say \\\n안녕, 친구!"),
    ] {
        assert_eq!(function_with(3578, source, friend), expected);
    }
}

#[test]
fn chat_commands_keep_their_selectors_and_stay_on_one_line() {
    let world = small(3465, "1.20.1", "", "say Run, @p! @a[distance=..5] saw you");
    for (text, fits) in [
        ("@p, 뛰어! @a[distance=..5]가 봤어", true),
        ("뛰어, @p!", false),
        ("뛰어, @p! @a가 봤어", false),
        ("@p, 뛰어!\n@a[distance=..5]가 봤어", false),
    ] {
        let copy = copy_to(
            &world.root,
            &world.out,
            text.split('\n').next().unwrap(),
            |_, _| Some(text.to_owned()),
        );
        let function = copy.path.join("datapacks/p/data/p/functions/f.mcfunction");
        let expected = if fits {
            text
        } else {
            "Run, @p! @a[distance=..5] saw you"
        };
        assert_eq!(
            std::fs::read_to_string(function).unwrap(),
            format!("say {expected}")
        );
        assert_eq!(copy.refused.is_empty(), fits, "{text}");
        assert_eq!(
            super::refusal(
                "level.dat!/functions/p/p",
                "f#1.say",
                "Run, @p! @a[distance=..5] saw you",
                text
            )
            .is_none(),
            fits
        );
    }
    // The game reads no function with a `say` that says nothing.
    let world = small(3465, "1.20.1", "", "say Follow me");
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| Some(" ".to_owned()));
    let function = copy.path.join("datapacks/p/data/p/functions/f.mcfunction");
    let function = std::fs::read_to_string(function).unwrap();
    assert_eq!(
        (function.as_str(), copy.refused.len()),
        ("say Follow me", 1)
    );
}

fn sign(lines: [&str; 4]) -> String {
    let lines = lines
        .map(|line| format!("'{{\"text\":\"{line}\"}}'"))
        .join(",");
    format!(r#"{{id:"minecraft:sign",x:1,y:1,z:1,front_text:{{messages:[{lines}]}}}}"#)
}

/// The lines of the copy's first sign, and why its row was refused.
fn sign_with(lines: [&str; 4], translation: &str) -> (Vec<String>, Vec<String>) {
    let world = small(3465, "1.20.1", &sign(lines), "");
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some(translation.to_owned())
    });
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    let lines = text
        .split("\\\"text\\\":\\\"")
        .skip(1)
        .map(|rest| rest.split("\\\"").next().unwrap().to_owned())
        .collect();
    let why = refused(&copy).into_iter().map(|(_, why)| why).collect();
    (lines, why)
}

#[test]
fn the_name_of_a_function_stays_in_a_message_about_it() {
    // One row, as a tool says the same of each of its functions.
    let source = "Run /function p:set_up/doors to go on";
    let function = [source, &source.replace("doors", "walls")]
        .map(|text| format!("tellraw @a \"{text}\""))
        .join("\n");
    let world = small(3465, "1.20.1", "", &function);
    let found = scan(&world.root);
    assert_eq!(
        listed(&rows(&found)),
        [("functions/p/p#f#1.tellraw", source)]
    );
    for (name, translation, refusal) in [
        ("kept", "이어서 하려면 /function p:set_up/doors 실행", None),
        (
            "changed",
            "이어서 하려면 /function p:준비/문 실행",
            Some(crate::world::Refusal::Id),
        ),
    ] {
        let copy = copy_to(&world.root, &world.out, name, |_, _| {
            Some(translation.to_owned())
        });
        let why: Vec<String> = refused(&copy).into_iter().map(|(_, why)| why).collect();
        assert_eq!(
            why,
            refusal
                .map(|why| why.to_string())
                .into_iter()
                .collect::<Vec<_>>()
        );
        let written = std::fs::read_to_string(copy.path.join(function_path(3465))).unwrap();
        let expected = match refusal {
            Some(_) => function.clone(),
            None => function
                .replace("Run", "이어서 하려면")
                .replace("to go on", "실행"),
        };
        assert_eq!(written, expected);
    }
}

#[test]
fn a_sign_is_one_sentence_broken_to_fit_its_board() {
    // Line for line while it fits.
    assert_eq!(
        sign_with(["Welcome to", "the castle", "", ""], "성에 온 걸\n환영해요").0,
        ["성에 온 걸", "환영해요", "", ""]
    );
    // Broken anew when it doesn't, over the free lines too.
    assert_eq!(
        sign_with(
            ["", "Beware of", "the dragon", ""],
            "성 안에 사는 무서운 용을\n언제나 조심하세요 모두"
        )
        .0,
        ["", "성 안에 사는 무서운", "용을 언제나 조심하세요", "모두"]
    );
    // A rule drawn around it stays around it.
    assert_eq!(
        sign_with(
            ["=======", "Keep out", "", "======="],
            "=======\n절대로 들어오지\n마세요 여러분\n======="
        )
        .0,
        ["=======", "절대로 들어오지", "마세요 여러분", "======="]
    );
    // Inside a Korean word only when the words don't fit otherwise.
    assert_eq!(
        sign_with(
            ["=====", "Keep out", "please", "====="],
            "=====\n절대로 이 안에 들어오지\n마세요 여러분 모두\n====="
        )
        .0,
        [
            "=====",
            "절대로 이 안에 들어오",
            "지 마세요 여러분 모두",
            "====="
        ]
    );
    // Never cut: too long for four lines leaves the source, with the reason.
    let long = "이 표지판에는 도저히 다 들어갈 수 없을 만큼 긴 글이 적혀 있어요";
    let (lines, refused) = sign_with(["Read me", "", "", ""], &long.repeat(2));
    assert_eq!(lines, ["Read me", "", "", ""]);
    let reason = super::Refusal::SignTooLong { lines: 4 };
    assert_eq!(refused, [reason.to_string()]);
    let row = ("level.dat!/signs/overworld", "1_1_1.front");
    assert_eq!(
        super::refusal(row.0, row.1, "Read me", &long.repeat(2)),
        Some(reason)
    );
    assert_eq!(super::refusal(row.0, row.1, "Read me", "읽어 보세요"), None);
    // A hanging sign has two thirds of the room.
    let line = "여기는 여관입니다";
    assert_eq!(
        super::refusal(row.0, "1_1_1.front", "Inn", &line.repeat(4)),
        None
    );
    assert_eq!(
        super::refusal(row.0, "1_1_1.hanging_front", "Inn", &line.repeat(4)),
        Some(super::Refusal::HangingSignTooLong { lines: 4 })
    );
}

#[test]
fn a_sign_a_command_gives_two_lines_has_room_for_two() {
    // Two of the four, which are one text all the same.
    let function = r#"setblock 1 2 3 oak_sign{Text2:'{"text":"Mind the"}',Text3:'{"text":"gap"}'}"#;
    let world = small(3337, "1.19.4", "", function);
    let (list, key) = ("level.dat!/signs/p/p", "f#1.2_lines_front");
    let source = scan(&world.root);
    assert_eq!(
        listed(&rows(&source)),
        [("signs/p/p#f#1.2_lines_front", "Mind the\ngap")]
    );
    // What passes the check is in the copy, and what isn't was refused.
    let (fits, long) = (
        "발밑의 틈을\n조심하세요",
        "발밑에 넓게 벌어진\n아주 위험한 틈을\n모두 꼭 조심하세요",
    );
    let refusal = |text| super::refusal(list, key, "Mind the\ngap", text);
    assert_eq!(refusal(fits), None);
    let too_long = super::Refusal::SignTooLong { lines: 2 };
    assert_eq!(refusal(long), Some(too_long));
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some(fits.to_owned())
    });
    let written = copy.path.join("datapacks/p/data/p/functions/f.mcfunction");
    assert_eq!(
        std::fs::read_to_string(written).unwrap(),
        r#"setblock 1 2 3 oak_sign{Text2:'{"text":"발밑의 틈을"}',Text3:'{"text":"조심하세요"}'}"#
    );
}

#[test]
fn a_line_that_says_null_is_an_empty_one() {
    // Java 1.8 to 1.12 stored a line without a component so.
    let sign = |x: i32, first: &str| {
        format!(
            "{{id:\"minecraft:sign\",x:{x},y:1,z:1,Text1:'{first}',Text2:\"null\",Text3:\"null\",Text4:\"\"}}"
        )
    };
    let book = r#"{id:"minecraft:chest",x:3,y:1,z:1,Items:[{Slot:0b,id:"minecraft:written_book",Count:1b,tag:{title:"Log",author:"Mira",pages:['{"text":"Day one"}',"null"]}}]}"#;
    let welcome = r#"{"text":"Welcome"}"#;
    let blocks = [&sign(1, welcome), &sign(2, "null"), book].map(|block| block.to_string());
    let said = |text: &str| match text {
        "Welcome" => "어서\n와요".to_owned(),
        text => text.to_owned(),
    };
    for (version, release) in [(0, "1.8.9"), (1343, "1.12.2")] {
        let world = small(version, release, &blocks.join(","), "");
        let own = rows(&scan(&world.root));
        let own: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(own, ["Mira", "Log", "Day one", "Welcome"]);
        // A line that gets words gets a component with them.
        let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(said(text)));
        assert_eq!(copy.refused, []);
        let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
        let written = r#"Text1:"{\"text\":\"어서\"}",Text2:"\"와요\"",Text3:"null",Text4:"""#;
        assert!(text.contains(written), "{text}");
        let blank = r#"x:#,y:#,z:#,Text1:"null",Text2:"null",Text3:"null",Text4:"""#;
        assert!(text.contains(blank), "{text}");
        assert!(
            text.contains(r#"pages:["{\"text\":\"Day one\"}","null"]"#),
            "{text}"
        );
        assert_eq!(rows(&scan(&copy.path))[3].1, "어서\n와요");
    }
}

#[test]
fn a_signs_room_depends_on_its_letters_and_its_age() {
    let signs = "level.dat!/signs/overworld";
    let too_long = Some(super::Refusal::SignTooLong { lines: 4 });
    // Eleven syllables fill a line, and a bold one holds fewer.
    let world = small(
        3465,
        "1.20.1",
        r#"{id:"minecraft:sign",x:1,y:1,z:1,front_text:{messages:['""','["",{"text":"Keep out","bold":"true"}]','""','""']}}"#,
        "",
    );
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [("signs/overworld#1_1_1.bold_front", "Keep out")]
    );
    for (line, plain, bold) in [
        ("가나다라마바사아자차", None, None),
        ("가나다라마바사아자차카", None, too_long),
        ("가나다라마바사아자차카타", too_long, too_long),
        // Thai and Arabic letters are narrow, those of Hindi are not.
        ("ยินดีต้อนรับนักเดินทาง", None, too_long),
        ("مرحبابالمسافرينالكرام", None, None),
        ("नमस्तेयात्रियों", too_long, too_long),
    ] {
        for (key, why) in [("1_1_1.front", plain), ("1_1_1.bold_front", bold)] {
            assert_eq!(
                super::refusal(signs, key, "Keep out", &line.repeat(4)),
                why,
                "{key} {line}"
            );
        }
    }

    // Java 1.7 cut a line after 15 characters, however narrow they are.
    let old = |version| {
        small(
            version,
            "1.7.10",
            r#"{id:"Sign",x:1,y:1,z:1,Text1:"To the hill",Text2:"",Text3:"",Text4:""}"#,
            "",
        )
    };
    let line = "Till it is still, little Bill";
    let world = old(0);
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [("signs/overworld#1_1_1.old_front", "To the hill")]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some(line.to_owned())
    });
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert!(
        text.contains(r#"Text1:"Till it is",Text2:"still, little",Text3:"Bill",Text4:"""#),
        "{text}"
    );
    // A chunk from then in a world a newer game plays has the usual room.
    let world = old(3465);
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some(line.to_owned())
    });
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert!(
        text.contains(r#"Text1:"Till it is still, little",Text2:"Bill""#),
        "{text}"
    );
}

#[test]
fn a_message_in_pieces_is_one_text_with_marks_where_they_meet() {
    for (source, text, translation, expected) in [
        // Words move between the pieces, and a piece can end up empty.
        (
            r#"["",{"text":"Adjust "},{"text":"Voice Acting ","color":"gold"},"in ",{"text":"Music","color":"gold"}," now"]"#,
            "Adjust <2>Voice Acting <3>in <4>Music<5> now",
            "<2>성우 음량<3>을 <4>음악<5>에서 지금 조정하세요",
            r#"["",{"text":""},{"text":"성우 음량","color":"gold"},"을 ",{"text":"음악","color":"gold"},"에서 지금 조정하세요"]"#,
        ),
        // A value has room for words where the source has some.
        (
            r#"["You have ",{"score":{"name":"@s","objective":"gold"}}," coins"]"#,
            "You have %1$s coins",
            "코인 %1$s개가 있어요",
            r#"["코인 ",{"score":{"name":"@s","objective":"gold"}},"개가 있어요"]"#,
        ),
        (
            r#"["",{"selector":"@s"}," joined"]"#,
            "<1>%1$s joined",
            "<1>Se unió %1$s",
            r#"["Se unió ",{"selector":"@s"},""]"#,
        ),
        // What is clicked keeps its words, and white space around it all stays.
        (
            r#"["  Click ",{"text":"here","clickEvent":{"action":"open_url","value":"https://a.b"}}," to vote \n"]"#,
            "Click <click:2>here<3> to vote",
            "투표하려면 <click:2>여기<3>를 누르세요",
            r#"["  투표하려면 ",{"text":"여기","clickEvent":{"action":"open_url","value":"https://a.b"}},"를 누르세요 \n"]"#,
        ),
        // A letter a colour: no one could translate those one by one.
        (
            r##"[{"text":"G","color":"#ff0000"},{"text":"o","color":"#ee0000"},{"text":"l","color":"#dd0000"},{"text":"d","color":"#cc0000"},{"text":" "},{"text":"K"},{"text":"e"},{"text":"y"}]"##,
            "Gold Key",
            "황금 열쇠",
            r##"[{"text":"황","color":"#ff0000"},{"text":"금","color":"#ee0000"},{"text":"","color":"#dd0000"},{"text":" ","color":"#cc0000"},{"text":"열"},{"text":""},{"text":"쇠"},{"text":""}]"##,
        ),
    ] {
        let source = format!("tellraw @a {source}");
        let world = small(3465, "1.20.1", "", &source);
        let key = if text.contains(['<', '%']) {
            "f#1.tellraw.styled"
        } else {
            "f#1.tellraw"
        };
        assert_eq!(
            listed(&rows(&scan(&world.root))),
            [(format!("functions/p/p#{key}").as_str(), text)]
        );
        assert_eq!(
            super::refusal("level.dat!/functions/p/p", key, text, translation),
            None
        );
        let written = function_with(3465, &source, |_, _| Some(translation.to_owned()));
        assert_eq!(written, format!("tellraw @a {expected}"));
    }
    // Words that look like marks keep their place among other ones, and a key
    // the game doesn't know is a text.
    for (source, text, translation, expected) in [
        (
            r#"["Pick: ",{"text":"<1> Easy ","insertion":"1"},{"text":"<2> Hard"},{"selector":"@s"}]"#,
            "Pick: <_click:2><1> Easy <_3><2> Hard<_value:1>",
            "선택: <_click:2><1> 쉬움 <_3><2> 어려움<_value:1>",
            r#"["선택: ",{"text":"<1> 쉬움 ","insertion":"1"},{"text":"<2> 어려움"},{"selector":"@s"}]"#,
        ),
        (
            r#"{"translate":"Well done, %s!","with":[{"selector":"@s"}]}"#,
            "Well done, %s!",
            "%s님, 잘했어요!",
            r#"{"translate":"%s님, 잘했어요!","with":[{"selector":"@s"}]}"#,
        ),
    ] {
        let source = format!("tellraw @a {source}");
        let world = small(3465, "1.20.1", "", &source);
        let rows = rows(&scan(&world.root));
        let [(row, source_text)] = rows.as_slice() else {
            panic!("{rows:?}");
        };
        assert_eq!(source_text, text);
        let key = row.strip_prefix("functions/p/p#").unwrap();
        assert_eq!(
            super::refusal("level.dat!/functions/p/p", key, text, translation),
            None
        );
        let written = function_with(3465, &source, |_, _| Some(translation.to_owned()));
        assert_eq!(written, format!("tellraw @a {expected}"));
    }
    // Every line of a longer message is a text of its own.
    let world = small(
        3465,
        "1.20.1",
        "",
        r#"tellraw @a ["\n","Thanks for playing\n",{"text":"Map by ","color":"gold"},"Mira",{"text":"\n\n"},"Goodbye"]"#,
    );
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [
            ("functions/p/p#f#1.tellraw.0001", "Thanks for playing"),
            ("functions/p/p#f#1.tellraw.0002.styled", "Map by <2>Mira"),
            ("functions/p/p#f#1.tellraw.0003", "Goodbye"),
        ]
    );
}

#[test]
fn marks_stay_and_words_go_where_there_is_room_for_them() {
    let refusal = |source: &str, text: &str| {
        super::refusal(
            "level.dat!/functions/p/p",
            "f#1.tellraw.styled",
            source,
            text,
        )
    };
    let find = "Find the <2>key<3> in the <4>castle";
    assert_eq!(refusal(find, "<2>열쇠<3>를 <4>성에서 찾으세요"), None);
    assert_eq!(refusal(find, "<4>성<3>에서 <2>열쇠를 찾으세요"), None);
    for wrong in [
        "<2>열쇠를 <3>성에서 찾으세요",
        "성에서 열쇠를 찾으세요",
        "<4>성<3>에서 <2>열쇠를 <4>찾으세요",
        "<4>성<3>에서 <2>열쇠를 <5>찾으세요",
    ] {
        assert_eq!(refusal(find, wrong), Some(super::Refusal::Marks), "{wrong}");
    }
    // The first piece is what the others are in.
    assert_eq!(
        refusal(
            "<click:1>Yes<2> or <click:3>no",
            "<click:3>아니요<2>나 <click:1>네"
        ),
        Some(super::Refusal::Marks)
    );
    // Words in front of the first mark are the first piece's.
    assert_eq!(
        refusal("<click:1>Vote<2> now", "지금 <click:1>투표<2>하세요"),
        None
    );
    assert_eq!(refusal("Coins: %1$s", "코인: %1$s "), None);
    assert_eq!(refusal("Coins: %1$s", "코인 %1$s개"), None);
    assert_eq!(
        refusal("%1$s joined", "Se unió %1$s"),
        Some(super::Refusal::NoPlace)
    );
    assert_eq!(
        refusal(
            "Click <click:2>here<3> to vote",
            "<click:2> <3>눌러서 투표하세요"
        ),
        Some(super::Refusal::Event)
    );

    // On a sign and a page the pieces have the room of all of them.
    let world = small(
        3465,
        "1.20.1",
        r#"{id:"minecraft:sign",x:1,y:1,z:1,front_text:{messages:['["Press ",{"text":"Start","color":"red"}]','"now"','""','""']}},
           {id:"minecraft:lectern",x:2,y:1,z:1,Book:{id:"minecraft:written_book",Count:1b,tag:{title:"T",author:"A_1",pages:['["One",{"text":"Two","bold":true}]']}}}"#,
        "",
    );
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [
            ("books#t.title", "T"),
            ("books#t.page.1.styled", "One<2>Two"),
            ("signs/overworld#1_1_1.front.styled", "Press <2>Start\nnow"),
        ]
    );
    let half = "가나다라마바사아자차카타".repeat(9);
    let long = |key: &str, text: &str| {
        Some(match key {
            "1_1_1.front.styled" => "지금 바로 <2>시작 단추를 꼭\n눌러요".to_owned(),
            "t.page.1.styled" => format!("{half}<2>{half}"),
            _ => text.to_owned(),
        })
    };
    let copy = copy_to(&world.root, &world.out, "long", long);
    assert_eq!(copy.changed, 0);
    assert_eq!(
        refused(&copy),
        [
            ("t.page.1.styled", super::Refusal::PageTooLong),
            (
                "1_1_1.front.styled",
                super::Refusal::SignTooLong { lines: 4 },
            ),
        ]
        .map(|(key, why)| (key, why.to_string()))
    );
    let copy = copy_to(&world.root, &world.out, "short", |key, _| {
        Some(
            if key == "1_1_1.front.styled" {
                "지금 <2>시작\n눌러요"
            } else {
                "하나<2>둘"
            }
            .to_owned(),
        )
    });
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert!(
        text.contains(r#"["[\"지금 \",{\"text\":\"시작\",\"color\":\"red\"}]","\"눌러요\""#),
        "{text}"
    );
}

#[test]
fn the_code_of_a_component_is_no_text() {
    // Data of the map's own with a component below `text`, and a lore with a
    // quote missing, which the game can't read either.
    let function = r#"data modify storage p:x timer set value {text:'{"text":"Storm in ","extra":[{"text":"3","color":"red"}]}'}
data modify entity @s Item.tag.display.Lore append value '["",{"text":"Broken",italic":false}]'"#;
    let world = small(3700, "1.20.4", "", function);
    let own = rows(&scan(&world.root));
    let own: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(own, ["Storm in <2>3"]);
    let written = function_with(3700, function, |_, _| Some("눈보라까지 <2>3".to_owned()));
    assert_eq!(written, function.replace("Storm in ", "눈보라까지 "));
}

#[test]
fn an_items_lore_is_one_text_that_keeps_its_lines() {
    let lore = r#"'""','{"text":"9 Sharp Damage"}','""','{"text":"  Forged when the old king,"}','{"text":"  long dead, was young"}'"#;
    let item = |lore: &str| {
        format!(
            r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{{Slot:0b,id:"minecraft:stick",Count:1b,tag:{{display:{{Lore:[{lore}]}}}}}}]}}"#
        )
    };
    let world = small(3465, "1.20.1", &item(lore), "");
    let source = "9 Sharp Damage\n\nForged when the old king,\nlong dead, was young";
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [("items#stick.lore", source)]
    );
    let lines = |name: &str, translation: &str| {
        let copy = copy_to(&world.root, &world.out, name, |_, _| {
            Some(translation.to_owned())
        });
        let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
        let lines: Vec<String> = text
            .split("\\\"text\\\":\\\"")
            .skip(1)
            .map(|rest| rest.split("\\\"").next().unwrap().to_owned())
            .collect();
        let why: Vec<_> = refused(&copy).into_iter().map(|(_, why)| why).collect();
        (lines, why)
    };
    // The indent is the lore's own, whatever comes back.
    assert_eq!(
        lines(
            "kept",
            "날카로운 피해 9\n\n오래전 죽은 늙은 왕이\n 젊었을 때 벼린 것"
        ),
        (
            [
                "날카로운 피해 9",
                "  오래전 죽은 늙은 왕이",
                "  젊었을 때 벼린 것"
            ]
            .map(str::to_owned)
            .to_vec(),
            Vec::new()
        )
    );
    // A line more, a line less, or the blank one somewhere else.
    let reason = super::Refusal::Lines(4);
    for (name, wrong) in [
        ("more", "피해 9\n\n늙은 왕이\n젊었을 때\n벼린 것"),
        ("less", "피해 9\n\n늙은 왕이 젊었을 때 벼린 것"),
        ("moved", "피해 9\n늙은 왕이\n\n젊었을 때 벼린 것"),
    ] {
        assert_eq!(
            super::refusal("level.dat!/items", "stick.lore", source, wrong),
            Some(reason)
        );
        let (kept, refused) = lines(name, wrong);
        assert_eq!(kept[0], "9 Sharp Damage");
        assert_eq!(refused, [reason.to_string()]);
    }
    // Where the colour changes in a line is marked.
    let world = small(
        3465,
        "1.20.1",
        &item(r#"'["+5 ",{"text":"Speed"}," when held"]','"Heavy"'"#),
        "",
    );
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [("items#stick.lore.styled", "+5 <2>Speed<3> when held\nHeavy"),]
    );
}

#[test]
fn a_blank_line_between_marked_ones_stays_blank() {
    let lore = r#"{id:"minecraft:chest",x:1,y:1,z:1,Items:[{Slot:0b,id:"minecraft:stick",Count:1b,tag:{display:{Lore:['{"text":"Forged long ago"}','""','[{"text":"Damage: "},{"text":"seven","color":"red"}]','[{"text":"Used "},{"score":{"name":"@s","objective":"used"}}]']}}}]}"#;
    let sign = r#"{id:"minecraft:sign",x:2,y:1,z:1,front_text:{messages:['"Beware"','""','["of the ",{"text":"dog","color":"red"}]','""']}}"#;
    let world = small(3465, "1.20.1", &format!("{lore},{sign}"), "");
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [
            (
                "items#stick.lore.styled",
                "Forged long ago\n\nDamage: <3>seven\nUsed %1$s"
            ),
            (
                "signs/overworld#2_1_1.front.styled",
                "Beware\n\nof the <3>dog"
            ),
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(
            match text.starts_with("Forged") {
                true => "오래전에 벼린 것\n\n피해: <3>칠\n쓴 횟수 %1$s",
                false => "조심\n\n무서운 <3>개",
            }
            .to_owned(),
        )
    });
    assert_eq!(refused(&copy), []);
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    for written in [
        r#"["{\"text\":\"오래전에 벼린 것\"}","\"\"","[{\"text\":\"피해: \"},{\"text\":\"칠\",\"color\":\"red\"}]""#,
        r#"["\"조심\"","\"\"","[\"무서운 \",{\"text\":\"개\",\"color\":\"red\"}]","\"\""]"#,
    ] {
        assert!(text.contains(written), "{text}");
    }
    // Words on the blank line have no place to go.
    let row = ("level.dat!/items", "stick.lore.styled");
    assert_eq!(
        super::refusal(row.0, row.1, "One\n\nTwo <2>red", "하나\n더\n둘 <2>빨강"),
        Some(super::Refusal::Lines(3))
    );
}

#[test]
fn a_maps_own_marks_stay_on_the_lines_without_any() {
    let lore = r#"{id:"minecraft:chest",x:1,y:1,z:1,Items:[{Slot:0b,id:"minecraft:stick",Count:1b,tag:{display:{Lore:['"Press <1> to jump"','["or ",{"text":"wait","color":"red"}]']}}}]}"#;
    let world = small(3465, "1.20.1", lore, "");
    let source = "Press <1> to jump\nor <_3>wait";
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [("items#stick.lore.styled", source)]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some("<1>을 눌러 뛰거나\n아니면 <_3>기다려요".to_owned())
    });
    assert_eq!(refused(&copy), []);
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert!(text.contains(r#"\"<1>을 눌러 뛰거나\""#), "{text}");
}

#[test]
fn who_wrote_a_book_is_read_with_it() {
    let book = |slot: usize, title: &str, author: &str| {
        format!(
            r#"{{Slot:{slot}b,id:"minecraft:written_book",Count:1b,tag:{{title:"{title}",author:"{author}",pages:['"Day one"']}}}}"#
        )
    };
    let books = [
        book(0, "Diary", "The High Priest"),
        book(1, "Letter", "Doctor"),
        // Those who sign a book in the game are the same in any language.
        book(2, "Credits", "Miner_64"),
        book(3, "Notes", "RedMiner"),
    ];
    let world = small(
        3465,
        "1.20.1",
        &format!(
            r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{}]}}"#,
            books.join(",")
        ),
        r#"execute if entity @s[nbt={SelectedItem:{tag:{author:"The High Priest"}}}] run say Amen
give @s written_book{title:"Psalm",author:"The High Priest",pages:['"Sing"']}"#,
    );
    world.file(
        "datapacks/p/data/p/loot_tables/prayer.json",
        r#"{"pools":[{"rolls":1,"entries":[{"type":"item","name":"written_book","functions":[
          {"function":"set_book_cover","title":"Prayer","author":"The High Priest"}]}]}]}"#,
    );
    let found = scan(&world.root);
    let names: Vec<_> = rows(&found)
        .into_iter()
        .filter(|(key, _)| key.starts_with("names#"))
        .collect();
    assert_eq!(
        listed(&names),
        [
            ("names#entity.doctor", "Doctor"),
            ("names#entity.the_high_priest.compared", "The High Priest"),
        ]
    );
    // Below the title, in the first of the books.
    let priest = "entity.the_high_priest.compared";
    let book = found.scenes.iter().find(|scene| {
        let mut rows = scene.rows.iter();
        rows.any(|row| row.key == priest)
    });
    let book = book.unwrap();
    let keys: Vec<&str> = book.rows.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(keys, ["psalm.title", priest, "psalm.page.1"]);
    assert_eq!(book.notes, ["title", "the author of a book", "page 1"]);

    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        (text == "The High Priest").then(|| "대제사장".to_owned())
    });
    assert_eq!(refused(&copy), []);
    let read = |path: &str| std::fs::read(copy.path.join(path)).unwrap();
    let chunk = chunk_text(&read(TERRAIN), 0);
    let function = String::from_utf8(read("datapacks/p/data/p/functions/f.mcfunction")).unwrap();
    let loot = String::from_utf8(read("datapacks/p/data/p/loot_tables/prayer.json")).unwrap();
    for (text, times) in [(&chunk, 1), (&function, 2), (&loot, 1)] {
        assert_eq!(text.matches("대제사장").count(), times, "{text}");
        assert!(!text.contains("Priest"), "{text}");
    }
    for author in ["Doctor", "Miner_64", "RedMiner"] {
        assert!(chunk.contains(&format!("author:{author:?}")), "{chunk}");
    }
}

#[test]
fn a_head_nobody_named_says_whose_it_is() {
    let head = |slot: usize, tag: &str| {
        format!(r#"{{Slot:{slot}b,id:"minecraft:player_head",Count:1b,tag:{{{tag}}}}}"#)
    };
    let heads = [
        head(
            0,
            r#"SkullOwner:{Id:[I;1,2,3,4],Name:"Fisher Folk",Properties:{textures:[{Value:"eyJ0"}]}}"#,
        ),
        // The game looks these up.
        head(1, r#"SkullOwner:"Ravager""#),
        head(2, r#"SkullOwner:{Name:"Miner_64"}"#),
        // A player's, as they got it from the game.
        head(
            3,
            r#"SkullOwner:{Name:"Mira",Properties:{textures:[{Value:"eyJ0",Signature:"c2ln"}]}}"#,
        ),
        head(4, r#"SkullOwner:"Farmer Folk",display:{Name:'"Mask"'}"#),
    ];
    let chest = format!(
        r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{}]}}"#,
        heads.join(",")
    );
    let function = r#"clear @a player_head{SkullOwner:{Name:"Fisher Folk"}}"#;
    let world = small(3465, "1.20.1", &chest, function);
    assert_eq!(left(&world), [("Ravager".to_owned(), Reason::Game)]);
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [
            ("names#item.fisher_folk.compared", "Fisher Folk"),
            ("names#item.mask", "Mask"),
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        (text == "Fisher Folk").then(|| "어부".to_owned())
    });
    let read = |path: &str| std::fs::read(copy.path.join(path)).unwrap();
    assert!(chunk_text(&read(TERRAIN), 0).contains(r#"Name:"어부""#));
    assert_eq!(
        String::from_utf8(read(function_path(3465))).unwrap(),
        function.replace("Fisher Folk", "어부")
    );

    // Java 1.20.5 takes no name an account can't have.
    let world = small(
        3839,
        "1.20.6",
        r#"{id:"minecraft:barrel",x:2,y:1,z:1,Items:[
          {Slot:0b,id:"minecraft:player_head",count:1,components:{"minecraft:profile":{name:"Ravager",properties:[{name:"textures",value:"eyJ0"}]}}}]}"#,
        "",
    );
    assert_eq!(left(&world), [("Ravager".to_owned(), Reason::Game)]);
}

#[test]
fn a_maps_own_data_is_read_as_far_as_it_is_text() {
    let named = r#"display:{Name:'{"text":"Frozen Shard"}'}"#;
    let blocks = [
        format!(
            r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[
              {{Slot:0b,id:"minecraft:paper",Count:1b,tag:{{{named},
                kept:{{name:'{{"text":"Frozen Shard"}}',hint:'{{"text":"Break the ice"}}',told:"Nobody came back",kind:"cold_things"}}}}}}]}}"#
        ),
        // Every mob that can come out, not only the next.
        r#"{id:"minecraft:mob_spawner",x:2,y:1,z:1,SpawnData:{entity:{id:"minecraft:zombie",CustomName:'"Gate Guard"'}},
            SpawnPotentials:[{weight:1,data:{entity:{id:"minecraft:zombie",CustomName:'"Gate Guard"'}}},
              {weight:1,data:{entity:{id:"minecraft:zombie",CustomName:'"Tower Guard"'}}}]}"#
            .to_owned(),
    ];
    let function = r#"summon marker ~ ~ ~ {data:{talk:'{"text":"Who goes there?"}'}}
data modify entity @e[type=marker,limit=1] data.talk set value '{"text":"Halt!"}'
execute if entity @s[nbt={SelectedItem:{tag:{kept:{hint:'{"text":"Break the ice"}'}}}}] run say Yes"#;
    let world = small(3465, "1.20.1", &blocks.join(","), function);
    assert_eq!(
        left(&world),
        [("Nobody came back".to_owned(), Reason::Argument)]
    );
    let scenes = scan(&world.root).scenes;
    let of_items = scenes
        .iter()
        .find(|scene| scene.about.starts_with("Texts the map keeps in its data"));
    assert_eq!(of_items.unwrap().rows.len(), 1);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    assert_eq!(refused(&copy), []);
    let read = |path: &str| std::fs::read(copy.path.join(path)).unwrap();
    let chunk = chunk_text(&read(TERRAIN), 0);
    for (text, times) in [
        ("FROZEN SHARD", 2),
        ("BREAK THE ICE", 1),
        ("Nobody came back", 1),
        ("cold_things", 1),
        ("GATE GUARD", 2),
        ("TOWER GUARD", 1),
    ] {
        assert_eq!(chunk.matches(text).count(), times, "{text} in {chunk}");
    }
    assert_eq!(
        String::from_utf8(read(function_path(3465))).unwrap(),
        function
            .replace("Who goes there?", "WHO GOES THERE?")
            .replace("Halt!", "HALT!")
            .replace("Break the ice", "BREAK THE ICE")
            .replace("say Yes", "say YES")
    );
}

#[test]
fn a_word_in_a_maps_data_follows_what_is_done_with_it() {
    let shown = r#"tellraw @a {"nbt":"data.name","entity":"@e[tag=mob,limit=1]"}"#;
    let from_storage = r#"tellraw @a {"nbt":"mob.name","storage":"p:x"}"#;
    let (yes, stored, passed) = (None, Some(Reason::Stored), Some(Reason::Argument));
    for (commands, reason) in [
        ([shown, ""], yes),
        (
            [
                shown,
                r#"execute if data entity @s data{name:"Dummy"} run say no"#,
            ],
            yes,
        ),
        (
            [
                shown,
                r#"execute if data entity @s data{name:"Mossling"} run say no"#,
            ],
            stored,
        ),
        ([shown, r#"kill @e[nbt={data:{name:"Mossling"}}]"#], stored),
        (
            [
                shown,
                r#"$execute if data entity @s data{name:"$(who)"} run say no"#,
            ],
            passed,
        ),
        (
            [
                from_storage,
                "data modify storage p:x mob set from entity @s data",
            ],
            yes,
        ),
        (
            [
                from_storage,
                "data modify storage p:x mob.name set from entity @s data.name",
            ],
            yes,
        ),
        (
            [
                r#"tellraw @a {"nbt":"name.data.name","storage":"p:x"}"#,
                "data modify storage p:x name set from entity @s",
            ],
            yes,
        ),
        ([shown, "function p:g with entity @s data"], yes),
        ([shown, "function p:h with entity @s data"], passed),
        // The words are typed out, and a comma makes them wait.
        (
            [
                r#"title @a actionbar {"nbt":"typed","storage":"p:x"}"#,
                r#"data modify storage p:x typed set string entity @s data.name 0 1
execute if data storage p:x {typed:","} run say wait"#,
            ],
            yes,
        ),
        // Every letter is looked up.
        (
            [
                r#"title @a actionbar {"nbt":"typed","storage":"p:x"}"#,
                r#"data modify storage p:x typed set string entity @s data.name 0 1
execute if data storage p:x {typed:"F"} run say f"#,
            ],
            stored,
        ),
    ] {
        let summon = r#"summon marker ~ ~ ~ {Tags:["mob"],data:{name:"Mossling",kind:"frog"}}"#;
        let function = format!("{summon}\n{}", commands.join("\n"));
        let world = small(3839, "1.20.6", "", &function);
        let folder = "datapacks/p/data/p/functions";
        world.file(
            &format!("{folder}/g.mcfunction"),
            r#"$tellraw @a "$(name) hops""#,
        );
        world.file(&format!("{folder}/h.mcfunction"), "$function p:mob/$(name)");
        let found = scan(&world.root);
        let row = rows(&found)
            .into_iter()
            .find(|(_, text)| text == "Mossling");
        assert_eq!(row.is_some(), reason.is_none(), "{function}");
        let told = left(&world)
            .into_iter()
            .find(|(text, _)| text == "Mossling");
        assert_eq!(told.map(|(_, reason)| reason), reason, "{function}");
        let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
            Some(
                if text == "Mossling" {
                    "이끼돌이"
                } else {
                    text
                }
                .to_owned(),
            )
        });
        let written = std::fs::read_to_string(copy.path.join(function_path(3839))).unwrap();
        let expected = match reason {
            None => function.replace("name:\"Mossling\"", "name:\"이끼돌이\""),
            Some(_) => function,
        };
        assert_eq!(written, expected);
    }
    // What a command finds an item by is no name, though one is called so.
    let function = r#"give @s paper{kind:["Mossling"],display:{Name:'"Mossling"'}}
execute as @a[nbt={SelectedItem:{tag:{kind:["Mossling"]}}}] run say ribbit"#;
    let world = small(3465, "1.20.1", "", function);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(
            if text == "Mossling" {
                "이끼돌이"
            } else {
                text
            }
            .to_owned(),
        )
    });
    assert_eq!(
        std::fs::read_to_string(copy.path.join(function_path(3465))).unwrap(),
        function.replace("'\"Mossling\"'", "'\"이끼돌이\"'")
    );
    // Nothing ever reads it.
    let world = small(
        3839,
        "1.20.6",
        "",
        r#"summon marker ~ ~ ~ {data:{name:"Mossling"}}"#,
    );
    assert_eq!((rows(&scan(&world.root)), left(&world)), (vec![], vec![]));
    // An item is named after it.
    world.file(
        "datapacks/p/data/p/item_modifiers/name.json",
        r#"{"function":"set_name","name":{"nbt":"data.name","entity":"@e[tag=mob]"}}"#,
    );
    assert_eq!(rows(&scan(&world.root))[0].1, "Mossling");
}

#[test]
fn a_newer_game_doesnt_look_into_the_old_folders() {
    for (version, release, texts) in [
        (
            3839,
            "1.20.6",
            ["From the new folder", "From the old folder"].as_slice(),
        ),
        (3953, "1.21", &["From the new folder"]),
    ] {
        let world = World::new(version, release, "");
        let pack = "datapacks/p/data/p";
        world.file(
            &format!("{pack}/functions/f.mcfunction"),
            "say From the old folder",
        );
        world.file(
            &format!("{pack}/function/f.mcfunction"),
            "say From the new folder",
        );
        let zip = zipped(&[
            (
                "data/z/advancements/a.json",
                br#"{"display":{"title":"From the old folder"}}"#,
            ),
            (
                "data/z/advancement/a.json",
                br#"{"display":{"title":"From the new folder"}}"#,
            ),
        ]);
        world.file("datapacks/z.zip", zip);
        let mut found: Vec<String> = rows(&scan(&world.root))
            .into_iter()
            .map(|row| row.1)
            .collect();
        found.sort();
        found.dedup();
        assert_eq!(found, texts, "{release}");
        assert_eq!(left(&world), []);
    }
}

#[test]
fn a_page_or_a_title_past_its_room_is_refused() {
    let books = "level.dat!/books";
    let page = "가나다라마바사아자차카타파하".repeat(14);
    assert_eq!(
        super::refusal(books, "diary.page.1", "Day one", &page),
        None
    );
    assert_eq!(
        super::refusal(books, "diary.page.1", "Day one", &format!("{page}끝")),
        Some(super::Refusal::PageTooLong)
    );
    // The game ends a line at its last space, though Han may break anywhere.
    let lines = format!("一 {} ", "漢".repeat(12));
    assert_eq!(
        super::refusal(books, "diary.page.1", "Day one", &lines.repeat(7)),
        None
    );
    assert_eq!(
        super::refusal(books, "diary.page.1", "Day one", &lines.repeat(8)),
        Some(super::Refusal::PageTooLong)
    );
    assert_eq!(
        super::refusal(books, "diary.title", "Diary", &"가".repeat(32)),
        None
    );
    assert_eq!(
        super::refusal(books, "diary~2.title", "Diary", &"가".repeat(33)),
        Some(super::Refusal::TooLong {
            length: 33,
            limit: 32
        })
    );
    assert_eq!(
        super::refusal("level.dat!/names", "item.key", "Key", "열쇠\n하나"),
        Some(super::Refusal::LineBreak)
    );
    assert_eq!(
        super::refusal("level.dat!/names", "item.key", "Key", "{열쇠}"),
        Some(super::Refusal::ReadsAsCode)
    );
    assert_eq!(
        super::refusal("mods/a.jar!/assets/a/lang/en_us.json", "k", "Key", &page),
        None
    );
    // A book can be called like a part of a key.
    assert_eq!(
        super::refusal(books, "title.page.1", "Day one", &page),
        None
    );
    assert_eq!(
        super::refusal(
            "level.dat!/signs/quest/quest",
            "old#3.front",
            "Go",
            &"i".repeat(30)
        ),
        None
    );
}

#[test]
fn chunks_past_a_region_files_room_go_to_files_of_their_own() {
    // Noise that zlib can't shrink, large enough that the chunk only just fits.
    let mut state = 1u32;
    let noise: Vec<String> = (0..260_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            format!("{}", state as i32)
        })
        .collect();
    let chunk = |text: &str| {
        format!(
            r#"{{DataVersion:3465,noise:[I;{}],block_entities:[{}]}}"#,
            noise.join(","),
            sign([text, "", "", ""])
        )
    };
    let world = small(3465, "1.20.1", "", "");
    world.region(
        TERRAIN,
        &[(33, 3, &chunk("Exit")), (34, 2, "{DataVersion:3465}")],
    );
    let grown = small(3465, "1.20.1", "", "");
    grown.region(
        TERRAIN,
        &[(33, 2, &chunk("Exit")), (34, 2, "{DataVersion:3465}")],
    );
    for world in [&world, &grown] {
        let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
            Some("출구".to_owned())
        });
        assert_eq!(copy.changed, 1);
        let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 33);
        assert!(text.contains("출구"));
    }
    // One more sector than a location can say.
    let mut bytes = world.read(TERRAIN);
    let slot = super::region::slots(&bytes)[0];
    let large = vec![7u8; 255 * sample::SECTOR];
    let outside = super::region::replace(&mut bytes, slot, 3, large.clone().into()).unwrap();
    assert_eq!(outside.as_deref(), Some(large.as_slice()));
    let slot = super::region::slots(&bytes)[0];
    let record = slot.record(&bytes).unwrap();
    assert_eq!((record.compression, record.external), (3, true));

    // Read back from there, translated there, and the region file is the same.
    let outside = small(3465, "1.20.1", "", "");
    let mut region = sample::anvil(&[(33, 2, vec![0])]);
    let at = sample::SECTOR * 2;
    region[at..at + 5].copy_from_slice(&[0, 0, 0, 1, 0x82]);
    outside.file(TERRAIN, &region);
    outside.file(
        "region/c.1.1.mcc",
        sample::zlib(&sample::nbt(&format!(
            "{{DataVersion:3465,block_entities:[{}]}}",
            sign(["Exit", "", "", ""])
        ))),
    );
    assert_eq!(
        listed(&rows(&scan(&outside.root))),
        [("signs/overworld#1_1_1.front", "Exit")]
    );
    let copy = copy_to(&outside.root, &outside.out, "copy", |_, _| {
        Some("출구".to_owned())
    });
    assert_eq!(std::fs::read(copy.path.join(TERRAIN)).unwrap(), region);
    let data = std::fs::read(copy.path.join("region/c.1.1.mcc")).unwrap();
    let mut buffer = Vec::new();
    assert!(sample::text(super::region::inflate(2, &data, &mut buffer).unwrap()).contains("출구"));
}

#[test]
fn lz4_chunks_are_read_and_written_the_way_the_game_does() {
    // Two blocks and one that doesn't compress.
    let mut data = b"castle gate ".repeat(9_000);
    data.extend((0..70_000u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8));
    let packed = super::region::deflate(4, &data).unwrap();
    assert_eq!(&packed[..9], b"LZ4Block\x26");
    let mut buffer = Vec::new();
    assert_eq!(
        super::region::inflate(4, &packed, &mut buffer).unwrap(),
        data
    );
    let mut broken = packed.into_owned();
    broken[60] ^= 1;
    assert_eq!(
        super::region::inflate(4, &broken, &mut buffer),
        Err(super::region::Unread::Damaged)
    );
}

#[test]
fn damaged_files_are_counted_and_copied_as_they_are() {
    let world = castle();
    let mut region = world.read(TERRAIN);
    // A record that says it is longer than its sectors, and one past the end.
    let start = 2 * sample::SECTOR;
    region[start..start + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    region[5 * 4..5 * 4 + 4].copy_from_slice(&[0, 0xFF, 0, 1]);
    world.file("region/r.5.5.mca", &region);
    world.file("region/r.6.6.mca", b"");
    world.file("data/map_3.dat", b"not gzip");
    world.file("datapacks/broken.zip", b"PK");
    let found = scan(&world.root);
    let unreadable = found.map.unwrap().unreadable;
    assert_eq!(unreadable.damaged_chunks, 2);
    assert_eq!(unreadable.files, ["data/map_3.dat", "datapacks/broken.zip"]);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    for path in ["region/r.6.6.mca", "data/map_3.dat", "datapacks/broken.zip"] {
        assert_eq!(
            world.read(path),
            std::fs::read(copy.path.join(path)).unwrap()
        );
    }
    let after = std::fs::read(copy.path.join("region/r.5.5.mca")).unwrap();
    assert_eq!(sectors(&region, 0), sectors(&after, 0));
    assert!(chunk_text(&after, 40).contains("NORTH TOWER"));
}

#[test]
fn a_26_1_world_is_read_where_it_keeps_things_now() {
    let world = World::new(4786, "26.1", "");
    let sign = r#"{DataVersion:4786,block_entities:[{id:"minecraft:sign",x:1,y:1,z:1,front_text:{messages:["PLACE","","",""]}}]}"#;
    for (dimension, place) in [
        ("minecraft/overworld", "Meadow"),
        ("minecraft/the_nether", "Furnace"),
        ("castle/deep/cellar", "Cellar"),
    ] {
        world.region(
            &format!("dimensions/{dimension}/region/r.0.0.mca"),
            &[(0, 2, &sign.replace("PLACE", place))],
        );
    }
    world.data(
        "data/minecraft/custom_boss_events.dat",
        r#"{DataVersion:4786,data:{"castle:siege":{name:"The Siege"}}}"#,
    );
    world.data(
        "data/castle/command_storage.dat",
        r#"{DataVersion:4786,data:{contents:{hint:{text:"Look up"}}}}"#,
    );
    world.data(
        "players/data/00000000-0000-0000-0000-000000000000.dat",
        r#"{DataVersion:4786,Inventory:[{id:"minecraft:paper",count:1,components:{"minecraft:custom_name":"Private note"}}]}"#,
    );
    world.file(
        "resourcepacks/resources.zip",
        zipped(&[(
            "assets/castle/lang/en_us.json",
            br#"{"castle.door":"Door"}"#,
        )]),
    );
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [
            ("signs/castle_deep_cellar#1_1_1.front", "Cellar"),
            ("signs/overworld#1_1_1.front", "Meadow"),
            ("signs/the_nether#1_1_1.front", "Furnace"),
            ("level#bossbar.castle_siege.name", "The Siege"),
            ("storage#castle.hint.text", "Look up"),
            (
                "resourcepacks/resources.zip!/assets/castle/lang/en_us.json#castle.door",
                "Door"
            ),
        ]
    );
}

#[test]
fn the_worlds_resource_pack_gains_the_language_and_loses_nothing() {
    let world = castle();
    let before = world.read("resources.zip");
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        (text == "Quest complete").then(|| "퀘스트 완료".to_owned())
    });
    assert_eq!(copy.changed, 1);
    let read = |bytes: Vec<u8>| {
        crate::archive::Archive::from_bytes(bytes)
            .unwrap()
            .files()
            .unwrap()
    };
    let (before, mut after) = (
        read(before),
        read(std::fs::read(copy.path.join("resources.zip")).unwrap()),
    );
    let (name, _, korean) = after.pop().unwrap();
    assert_eq!(after, before);
    assert_eq!(name, "assets/quest/lang/ko_kr.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&korean).unwrap(),
        serde_json::json!({"quest.done": "퀘스트 완료"})
    );
}

#[test]
fn a_pack_with_the_games_own_lines_is_only_work_where_it_changes_them() {
    let world = World::new(3465, "1.20.1", "");
    let pack = |lines: &str| {
        let lines = format!("{{{lines}}}");
        zipped(&[
            ("pack.mcmeta", b"{}"),
            ("assets/minecraft/lang/en_us.json", lines.as_bytes()),
        ])
    };
    let lines = r#""item.minecraft.stick":"Stick","item.minecraft.carrot_on_a_stick":"Grappling Hook","quest.first":"Diamond""#;
    std::fs::write(world.root.join("resources.zip"), pack(lines)).unwrap();
    let list = "resources.zip!/assets/minecraft/lang/en_us.json";
    let read = rows(&scan(&world.root));
    let hook = format!("{list}#item.minecraft.carrot_on_a_stick");
    let first = format!("{list}#quest.first");
    assert_eq!(
        listed(&read),
        [
            (hook.as_str(), "Grappling Hook"),
            (first.as_str(), "Diamond"),
        ]
    );
    // Nothing in the source language covers what the game has.
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        (text == "Grappling Hook").then(|| "갈고리".to_owned())
    });
    let copied = std::fs::read(copy.path.join("resources.zip")).unwrap();
    let mut files = crate::archive::Archive::from_bytes(copied).unwrap();
    let (name, _, korean) = files.files().unwrap().pop().unwrap();
    assert_eq!(name, "assets/minecraft/lang/ko_kr.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&korean).unwrap(),
        serde_json::json!({"item.minecraft.carrot_on_a_stick": "갈고리"})
    );
    // A line of another version of the game is the game's all the same.
    let old = r#""tile.woolCarpet.name":"Carpet","gui.toMenu":"Back to server list""#;
    let pack_of = |lines: &str| std::fs::write(world.root.join("resources.zip"), pack(lines));
    pack_of(&format!("{lines},{old}")).unwrap();
    assert_eq!(rows(&scan(&world.root)), read);
    // Every line of a version that called them otherwise.
    let games = crate::glossary::vanilla::lang_file("en_us").unwrap();
    let old = games.values().enumerate();
    let old = old.map(|(n, text)| format!("{:?}:{text:?}", format!("tile.{n}.name")));
    let lines = old.chain([lines.to_owned()]).collect::<Vec<_>>().join(",");
    std::fs::write(world.root.join("resources.zip"), pack(&lines)).unwrap();
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [(hook.as_str(), "Grappling Hook")]
    );
}

/// A save's files as members of a zip, below `prefix`, with the zip's own.
fn shared(world: &World, prefix: &str, name: &str) -> std::path::PathBuf {
    let files = files_below(&world.root);
    let named: Vec<(String, &[u8])> = files
        .iter()
        .map(|(path, bytes)| (format!("{prefix}{path}"), bytes.as_slice()))
        .collect();
    let mut members: Vec<(&str, &[u8])> = named
        .iter()
        .map(|(name, bytes)| (name.as_str(), *bytes))
        .collect();
    if !prefix.is_empty() {
        members.insert(0, ("Read me first.txt", b"Thanks for playing"));
    }
    let path = world.root.parent().unwrap().join(name);
    std::fs::write(&path, zipped(&members)).unwrap();
    path
}

#[test]
fn a_shared_zip_is_read_and_written_as_one() {
    let world = castle();
    let folder: Vec<_> = rows(&scan(&world.root));
    for (prefix, name) in [("Old Castle v2/", "download.zip"), ("", "Old Castle.zip")] {
        let source = shared(&world, prefix, name);
        let before = std::fs::read(&source).unwrap();
        let found = scan(&source);
        assert_eq!(rows(&found), folder);
        let map = found.map.unwrap();
        let expected = if prefix.is_empty() {
            "Old Castle"
        } else {
            "Old Castle v2"
        };
        assert_eq!(
            (map.name.as_str(), map.release.as_deref()),
            (expected, Some("1.20.1"))
        );
        assert_eq!(
            super::cover(&source),
            Some(super::Cover {
                name: expected.to_owned(),
                title: Some("Old Castle".to_owned()),
                release: Some("1.20.1".to_owned()),
                icon: Some(b"\x89PNG icon".to_vec()),
            })
        );

        // Nothing translated: the same members in the same order.
        let read = |path: &Path| {
            crate::archive::Archive::open(path)
                .unwrap()
                .files()
                .unwrap()
        };
        let same = copy_to(&source, &world.out, &format!("same {name}"), |_, _| None);
        let bytes = |path: &Path| {
            read(path)
                .into_iter()
                .map(|file| file.2)
                .collect::<Vec<_>>()
        };
        assert_eq!(bytes(&source), bytes(&same.path));

        let copy = copy_to(&source, &world.out, &format!("한글 {name}"), |_, text| {
            Some(loud(text))
        });
        assert_eq!(std::fs::read(&source).unwrap(), before);
        let translated = copy_to(
            &world.root,
            &world.out,
            &format!("folder {name}.d"),
            |_, text| Some(loud(text)),
        );
        let stem = format!("한글 {}", name.trim_end_matches(".zip"));
        let inside = |path: &str| {
            // The folder gets the copy's name, so unpacking both keeps both.
            if prefix.is_empty() {
                path.to_owned()
            } else {
                format!("{stem}/{path}")
            }
        };
        let mut expected: BTreeMap<String, Vec<u8>> = files_below(&translated.path)
            .into_iter()
            .map(|(path, bytes)| (inside(&path), bytes))
            .collect();
        if !prefix.is_empty() {
            expected.insert(
                "Read me first.txt".to_owned(),
                b"Thanks for playing".to_vec(),
            );
        }
        let found: BTreeMap<String, Vec<u8>> = read(&copy.path)
            .into_iter()
            .map(|(name, _, bytes)| (name, bytes))
            .collect();
        assert_eq!(
            found.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>()
        );
        for (name, bytes) in &expected {
            // Zips made twice differ in their times only.
            assert!(name.ends_with(".zip") || found[name] == *bytes, "{name}");
        }
        // From a zip to a folder and from a folder to a zip.
        let unpacked = copy_to(&source, &world.out, &format!("un{name}.d"), |_, text| {
            Some(loud(text))
        });
        assert_eq!(texts(&unpacked.path), texts(&translated.path));
        let packed = copy_to(
            &world.root,
            &world.out,
            &format!("packed {name}"),
            |_, text| Some(loud(text)),
        );
        assert_eq!(texts(&packed.path), texts(&translated.path));
    }
}

#[test]
fn a_copy_never_replaces_anything_nor_goes_into_its_source() {
    let world = castle();
    let files = outputs(&scan(&world.root), |_, text| Some(loud(text)));
    let refused = |destination: &Path| {
        let error = translate(
            &world.root,
            &files,
            &[],
            destination,
            "en_us",
            "ko_kr",
            &|_| (),
        )
        .unwrap_err();
        assert!(error.starts_with("world-destination:"), "{error}");
    };
    let taken = world.out.join("taken");
    std::fs::create_dir(&taken).unwrap();
    refused(&taken);
    std::fs::write(world.out.join("taken.zip"), "mine").unwrap();
    refused(&world.out.join("taken.zip"));
    assert_eq!(
        std::fs::read_to_string(world.out.join("taken.zip")).unwrap(),
        "mine"
    );
    refused(&world.root);
    refused(&world.root.join("copy"));
    refused(&world.root.join("datapacks/copy.zip"));
    refused(&world.out.join("missing/copy"));
    // Nothing half made is left behind.
    assert_eq!(std::fs::read_dir(&world.out).unwrap().count(), 2);
}

#[test]
fn only_a_java_save_is_a_map_and_only_one_at_a_time() {
    let error = |path: &Path| {
        Scanner::new("en_us", "ko_kr", &[])
            .scan(path)
            .unwrap_err()
            .0
    };
    let world = castle();
    let parent = world.root.parent().unwrap();
    // The folder an unpacked zip leaves around the world.
    std::fs::remove_dir(&world.out).unwrap();
    assert!(super::holds_save(parent).unwrap());
    // A second world next to it, and a modpack that has worlds.
    let second = parent.join("Second");
    std::fs::create_dir(&second).unwrap();
    std::fs::copy(world.root.join("level.dat"), second.join("level.dat")).unwrap();
    assert_eq!(
        error(parent),
        "world-several: There is more than one world here. Choose one: Old Castle, Second"
    );
    std::fs::create_dir(parent.join("mods")).unwrap();
    assert!(!super::holds_save(parent).unwrap());
    assert!(scan(parent).map.is_none());

    let bedrock = parent.join("bedrock");
    std::fs::create_dir_all(bedrock.join("db")).unwrap();
    std::fs::write(bedrock.join("db/CURRENT"), "MANIFEST").unwrap();
    std::fs::write(bedrock.join("level.dat"), [10, 0, 0, 0, 1, 2]).unwrap();
    assert!(error(&bedrock).starts_with("world-bedrock:"));
    std::fs::write(second.join("level.dat"), "not a level").unwrap();
    assert!(error(&second).starts_with("world-invalid:"));
    // Any other zip, and one with two worlds.
    let zip = parent.join("other.zip");
    std::fs::write(&zip, zipped(&[("readme.txt", b"hi")])).unwrap();
    assert!(!super::holds_save(&zip).unwrap());
    std::fs::write(&zip, zipped(&[("A/level.dat", b""), ("B/level.dat", b"")])).unwrap();
    assert!(error(&zip).contains("Choose one: A, B"));
    // A modpack's zip carries its worlds deeper down.
    std::fs::write(&zip, zipped(&[("overrides/saves/A/level.dat", b"")])).unwrap();
    assert!(!super::holds_save(&zip).unwrap());
}

#[test]
fn a_decorated_game_version_is_read_plain() {
    for (written, release) in [
        ("§a1.20.4", Some("1.20.4")),
        ("§l§61.21 §rPre-Release 1", Some("1.21 Pre-Release 1")),
        ("24w14a", Some("24w14a")),
        ("§cBest played with friends!", None),
    ] {
        let world = World::new(3700, written, "");
        assert_eq!(super::release(&world.root).as_deref(), release);
        assert_eq!(scan(&world.root).map.unwrap().release.as_deref(), release);
    }
}

#[test]
fn a_disabled_data_pack_is_no_work_but_told() {
    // The game loads a pack it doesn't know yet, and one that is on both
    // lists.
    let world = World::new(
        3465,
        "1.20.1",
        r#",DataPacks:{Enabled:["vanilla","file/on","file/both"],Disabled:["bundle","file/off","file/off.zip","file/both"]}"#,
    );
    let function = |text: &str| format!("# Says\ntellraw @a {text}");
    let give =
        "\ngive @p paper{display:{Name:'\"Pass\"'}}\nclear @p paper{display:{Name:'\"Pass\"'}}";
    let file = "data/a/functions/f.mcfunction";
    for (pack, text) in [("on", "Loaded"), ("both", "Loaded too"), ("new", "Found")] {
        let text = function(&format!("\"{text}\""));
        world.file(&format!("datapacks/{pack}/{file}"), text);
    }
    world.file(
        &format!("datapacks/off/{file}"),
        function(r#"["Not ",{"text":"loaded","color":"red"}]"#) + give,
    );
    world.file(
        "datapacks/off.zip",
        zipped(&[
            (file, function("\"Nor here\"").as_bytes()),
            ("data/a/loot_tables/broken.json", b"\xff"),
        ]),
    );
    // What it compares and can't be read there is nothing to the rest.
    world.region(
        TERRAIN,
        &[(
            0,
            2,
            r#"{DataVersion:3465,block_entities:[{id:"minecraft:chest",x:1,y:1,z:1,CustomName:'"Pass"'}]}"#,
        )],
    );
    let scan = scan(&world.root);
    assert_eq!(
        listed(&rows(&scan)),
        [
            ("names#container.pass", "Pass"),
            ("functions/both/a#f#2.tellraw", "Loaded too"),
            ("functions/new/a#f#2.tellraw", "Found"),
            ("functions/on/a#f#2.tellraw", "Loaded"),
        ]
    );
    let map = scan.map.unwrap();
    assert_eq!(map.unreadable.files, [""; 0]);
    let told = |text: &str, count, place: &str| super::Left {
        text: text.to_owned(),
        reason: Reason::Disabled,
        count,
        place: place.to_owned(),
    };
    assert_eq!(
        map.left,
        [
            told("Pass", 1, "datapacks/off/data/a/functions/f.mcfunction#3"),
            told(
                "Nor here",
                1,
                "datapacks/off.zip!/data/a/functions/f.mcfunction#2"
            ),
            told(
                "Not loaded",
                1,
                "datapacks/off/data/a/functions/f.mcfunction#2"
            ),
        ]
    );

    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    for file in ["datapacks/off.zip", &format!("datapacks/off/{file}")] {
        let copied = std::fs::read(copy.path.join(file)).unwrap();
        assert_eq!(copied, world.read(file), "{file}");
    }
    assert_eq!(copy.left.len(), 3);
}

#[test]
fn a_1_12_map_keeps_its_plain_names_and_old_commands() {
    let world = small(
        1343,
        "1.12.2",
        r#"{id:"minecraft:command_block",x:1,y:2,z:3,Command:"/give @p minecraft:paper 1 0 {display:{Name:\"§6Old Key\",Lore:[\"Do not lose it\"]}}"},
           {id:"minecraft:command_block",x:1,y:2,z:4,Command:"/testfor @p {Inventory:[{id:\"minecraft:paper\",tag:{display:{Name:\"§6Old Key\"}}}]}"},
           {id:"minecraft:sign",x:1,y:2,z:5,Text1:"{\"text\":\"Go\"}",Text2:"{\"text\":\"\"}",Text3:"{\"text\":\"\"}",Text4:"{\"text\":\"\"}"}"#,
        "",
    );
    world.file(
        "data/functions/map/intro.mcfunction",
        "scoreboard objectives add gold dummy Gold Found\nsay §lReady?",
    );
    world.data(
        "data/scoreboard.dat",
        r#"{data:{Objectives:[{Name:"keys",DisplayName:"[Keys]"}],Teams:[{Name:"red",DisplayName:"Reds",Prefix:"",MemberNamePrefix:"§c[Red] ",MemberNameSuffix:"§r"}],PlayerScores:[]}}"#,
    );
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [
            ("names#item.old_key.compared", "§6Old Key"),
            ("items#old_key.lore", "Do not lose it"),
            ("signs/overworld#1_2_5.front", "Go"),
            ("functions/world/map#intro#1.old_name", "Gold Found"),
            ("functions/world/map#intro#2.say", "§lReady?"),
            ("level#objective.keys.old_name", "[Keys]"),
            ("level#team.red.old_name", "Reds"),
            ("level#team.red.old_prefix", "§c[Red] "),
        ]
    );
    // Longer ones would keep players from joining.
    let limit = |key, limit: usize| {
        let refused = |text: &str| super::refusal("level.dat!/level", key, "§c[Red] ", text);
        assert_eq!(refused(&"가".repeat(limit)), None);
        assert_eq!(
            refused(&"가".repeat(limit + 1)),
            Some(super::Refusal::TooLong {
                length: limit + 1,
                limit
            })
        );
    };
    limit("objective.keys.old_name", 32);
    limit("team.red.old_prefix", 16);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert_eq!(text.matches("§6OLD KEY").count(), 2);
    assert_eq!(
        std::fs::read_to_string(copy.path.join("data/functions/map/intro.mcfunction")).unwrap(),
        "scoreboard objectives add gold dummy GOLD FOUND\nsay §lREADY?"
    );
}

#[test]
fn speakers_are_names_and_their_lines_are_text() {
    let guide = r#"{id:"minecraft:spawner",x:1,y:1,z:1,SpawnData:{entity:{id:"minecraft:villager",CustomName:'{"text":"Guide"}'}}}"#;
    let world = small(
        3465,
        "1.20.1",
        guide,
        "tellraw @a {\"text\":\"§7<§6Guide§7> Welcome\"}\n\
         tellraw @a [\"\",{\"text\":\"<Guide>\",\"color\":\"gold\"},{\"text\":\" Follow me\"}]\n\
         say <Mira> Not yet\n\
         tellraw @a {\"text\":\"<Click here>\"}\n\
         tellraw @a {\"text\":\"1 < 2 and 3 > 2\"}",
    );
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [
            ("names#entity.guide", "Guide"),
            ("names#entity.mira", "Mira"),
            ("functions/p/p#f#1.tellraw", "Welcome"),
            ("functions/p/p#f#2.tellraw", "Follow me"),
            ("functions/p/p#f#3.say", "Not yet"),
            ("functions/p/p#f#4.tellraw", "Click here"),
            ("functions/p/p#f#5.tellraw", "1 < 2 and 3 > 2"),
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(match text {
            "Guide" => "안내자".to_owned(),
            "Welcome" => "환영해요".to_owned(),
            _ => loud(text),
        })
    });
    assert_eq!(
        std::fs::read_to_string(copy.path.join("datapacks/p/data/p/functions/f.mcfunction"))
            .unwrap(),
        "tellraw @a {\"text\":\"§7<§6안내자§7> 환영해요\"}\n\
         tellraw @a [\"\",{\"text\":\"<안내자>\",\"color\":\"gold\"},{\"text\":\" FOLLOW ME\"}]\n\
         say <MIRA> NOT YET\n\
         tellraw @a {\"text\":\"<CLICK HERE>\"}\n\
         tellraw @a {\"text\":\"1 < 2 AND 3 > 2\"}"
    );
}

#[test]
fn a_detached_save_needs_no_lock_and_an_old_one_has_none() {
    let world = castle();
    std::fs::remove_file(world.root.join("session.lock")).unwrap();
    assert!(scan(&world.root).map.is_some());
    // Before 1.16 the file only said when the world was opened.
    world.file("session.lock", 1u64.to_be_bytes());
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| None);
    assert_eq!(
        std::fs::read(copy.path.join("session.lock")).unwrap(),
        1u64.to_be_bytes()
    );
}

#[test]
fn a_save_that_changes_while_it_is_read_is_not_used() {
    let world = castle();
    let save = super::save::Save::open(&world.root).unwrap();
    world.file("data/new.dat", "x");
    assert!(save.verify().unwrap_err().starts_with("world-changed:"));
}

#[cfg(unix)]
#[test]
fn links_are_neither_copied_nor_followed() {
    let world = castle();
    std::os::unix::fs::symlink(&world.out, world.root.join("alias")).unwrap();
    let error = Scanner::new("en_us", "ko_kr", &[])
        .scan(&world.root)
        .unwrap_err();
    assert!(error.0.contains("links"), "{error}");
}

// A real separate process is necessary: POSIX F_SETLK is scoped per process.
#[cfg(unix)]
#[test]
fn java_lock_child() {
    use std::io::{Read, Write};
    let Some(path) = std::env::var_os("MORU_TEST_WORLD_LOCK") else {
        return;
    };
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    rustix::fs::fcntl_lock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let mut out = std::io::stdout().lock();
    writeln!(out, "MORU_TEST_LOCK_READY").unwrap();
    out.flush().unwrap();
    let _ = std::io::stdin().read(&mut [0]);
}

#[cfg(unix)]
#[test]
fn a_world_open_in_minecraft_is_neither_read_nor_copied() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let world = castle();
    let files = outputs(&scan(&world.root), |_, _| None);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "world::tests::java_lock_child", "--nocapture"])
        .env("MORU_TEST_WORLD_LOCK", world.root.join("session.lock"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep the reader alive for libtest's final status line after stdin is closed.
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let ready = (&mut stdout)
        .lines()
        .take(10)
        .any(|line| line.unwrap().contains("MORU_TEST_LOCK_READY"));
    assert!(ready);
    let error = Scanner::new("en_us", "ko_kr", &[])
        .scan(&world.root)
        .unwrap_err();
    assert!(error.0.starts_with("world-open:"), "{error}");
    let error = translate(
        &world.root,
        &files,
        &[],
        &world.out.join("copy"),
        "en_us",
        "ko_kr",
        &|_| (),
    )
    .unwrap_err();
    assert!(error.starts_with("world-open:"), "{error}");
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    assert!(std::fs::read_dir(&world.out).unwrap().next().is_none());
}
