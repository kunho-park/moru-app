//! Names that have a score, which players read on the sidebar.

use super::*;
use crate::world::Refusal;

const FUNCTION: &str = "datapacks/p/data/p/functions/f.mcfunction";

/// A map with this scoreboard and one function.
fn scored(version: i32, scoreboard: &str, function: &str) -> World {
    let world = small(version, "1.20.1", "", function);
    world.data(
        "data/scoreboard.dat",
        &format!("{{DataVersion:{version},data:{{{scoreboard}}}}}"),
    );
    world
}

fn copied(copy: &Copied, path: &str) -> String {
    std::fs::read_to_string(copy.path.join(path)).unwrap()
}

/// Two names on the sidebar, one of them with a team around it.
pub fn board() -> World {
    scored(
        3465,
        r#"Objectives:[{Name:"hud",DisplayName:'"Round"'}],DisplaySlots:{slot_1:"hud"},
           Teams:[{Name:"side",MemberNamePrefix:'"Your "',Players:["Kills"]}],
           PlayerScores:[{Name:"Kills",Objective:"hud",Score:3}]"#,
        "scoreboard players add Kills hud 1\nscoreboard players set Time_left hud 60",
    )
}

/// `translations`, and every other text as it is.
fn some<'t>(translations: &'t [(&str, &str)]) -> impl Fn(&str, &str) -> Option<String> + 't {
    move |_, text| {
        let found = translations.iter().find(|(source, _)| *source == text);
        Some(found.map_or(text, |(_, text)| text).to_owned())
    }
}

#[test]
fn a_name_on_the_sidebar_changes_wherever_it_has_a_score() {
    let function = r#"scoreboard objectives setdisplay sidebar hud
scoreboard players set Kills hud 0
scoreboard players operation Kills hud += @s kills
scoreboard players operation Best hud > Kills hud
execute if score Kills hud matches 5.. unless score Best hud > Kills hud run say Well done
execute store result score Kills hud run data get entity @s Score
tellraw @a ["You have ",{"score":{"name":"Kills","objective":"hud"}}]
team join side Kills
team leave Kills
scoreboard players reset Kills
scoreboard players set Killsteal hud 1
scoreboard players set #kills hud 1
scoreboard players set turn game 1
summon minecart ~ ~ ~ {Command:"scoreboard players add Kills hud 1"}"#;
    let world = scored(
        3465,
        r#"Objectives:[{Name:"hud",DisplayName:'"Round"'}],DisplaySlots:{},
           Teams:[{Name:"side",DisplayName:'"side"',MemberNamePrefix:'"Your "',MemberNameSuffix:'" so far"',Players:["Kills","Mira"]}],
           PlayerScores:[{Name:"Kills",Objective:"hud",Score:3},{Name:"turn",Objective:"game",Score:3}]"#,
        function,
    );
    world.file(
        "datapacks/p/data/p/loot_tables/prize.json",
        r#"{"pools":[{"rolls":{"type":"score","target":{"type":"minecraft:fixed","name":"Kills"},"score":"hud"},"entries":[]}]}"#,
    );
    world.file(
        "datapacks/p/data/p/predicates/won.json",
        r#"{"condition":"value_check","value":{"type":"score","target":{"type":"fixed","name":"Kills"},"score":"hud"},"range":3}"#,
    );
    let found = scan(&world.root);
    let names: Vec<_> = rows(&found)
        .into_iter()
        .filter(|(key, _)| key.starts_with("names#"))
        .collect();
    assert_eq!(
        listed(&names),
        [
            ("names#score.kills.compared", "Kills"),
            ("names#score.best.compared", "Best"),
            ("names#score.killsteal.compared", "Killsteal"),
        ]
    );
    assert_eq!(left(&world), []);
    // Read as the line it is a part of.
    let scene = found
        .scenes
        .iter()
        .find(|scene| {
            scene
                .rows
                .iter()
                .any(|row| row.key == "score.kills.compared")
        })
        .unwrap();
    let texts: Vec<&str> = scene.rows.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(
        texts,
        [
            "objective.hud.name",
            "team.side.prefix",
            "score.kills.compared",
            "team.side.suffix"
        ]
    );
    let line = "on the sidebar, in the line \"Your Kills so far\"";
    assert_eq!(scene.notes, ["scoreboard title", line, line, line]);

    let copy = copy_to(
        &world.root,
        &world.out,
        "copy",
        some(&[("Kills", "처치한 수"), ("Best", "최고")]),
    );
    assert_eq!(refused(&copy), []);
    // A space would end the name.
    let expected = function
        .replace("Killsteal", "\0")
        .replace("Kills", "처치한\u{a0}수")
        .replace("Best", "최고")
        .replace('\0', "Killsteal");
    assert_eq!(copied(&copy, FUNCTION), expected);
    for path in ["loot_tables/prize.json", "predicates/won.json"] {
        let json = copied(&copy, &format!("datapacks/p/data/p/{path}"));
        assert!(json.contains("\"name\":\"처치한\u{a0}수\""), "{json}");
    }
    let scores = gzipped_text(&std::fs::read(copy.path.join("data/scoreboard.dat")).unwrap());
    let name = format!("{:?}", "처치한\u{a0}수");
    for part in [
        format!("Players:[{name},\"Mira\"]"),
        format!("{{Name:{name},Objective:\"hud\""),
        "{Name:\"turn\",Objective:\"game\"".to_owned(),
    ] {
        assert!(scores.contains(&part), "{scores}");
    }
    // The copy reads as the map did.
    let read = rows(&scan(&copy.path));
    let held = read.iter().find(|(key, _)| key.contains("score.처치"));
    assert_eq!(held.unwrap().1, "처치한 수");
}

#[test]
fn only_names_players_can_read_are_told() {
    let scores = r##"Objectives:[],Teams:[],PlayerScores:[
      {Name:"§6Coins:",Objective:"hud",Score:9},
      {Name:"Mira",Objective:"hud",Score:8},
      {Name:"Hidden",Objective:"hud",Score:7,display:'"Shown instead"'},
      {Name:"#speed",Objective:"hud",Score:6},
      {Name:"f3a1c2d4-0000-4000-8000-0123456789ab",Objective:"hud",Score:5},
      {Name:"Time left",Objective:"hud",Score:4},
      {Name:"Elsewhere now",Objective:"other",Score:3}]"##;
    for slot in ["slot_1", "sidebar", "sidebar.team.red", "slot_7"] {
        let slots = format!("DisplaySlots:{{{slot}:\"hud\"}}");
        let world = scored(3839, &format!("{slots},{scores}"), "");
        // Who may be a player is called what players call themselves.
        assert_eq!(left(&world), [("Mira".to_owned(), Reason::Score)], "{slot}");
        let names: Vec<_> = rows(&scan(&world.root))
            .into_iter()
            .map(|row| row.1)
            .collect();
        assert_eq!(names, ["§6Coins:", "Time left", "Shown instead"], "{slot}");
    }
    // Below a name or in the list of players there are only players, and
    // nothing shows the other objective.
    for slots in [
        r#"slot_0:"hud",slot_2:"hud""#,
        r#"list:"hud",below_name:"hud""#,
        "",
    ] {
        let world = scored(3839, &format!("DisplaySlots:{{{slots}}},{scores}"), "");
        assert_eq!(left(&world), [], "{slots}");
        let names: Vec<_> = rows(&scan(&world.root))
            .into_iter()
            .map(|row| row.1)
            .collect();
        assert_eq!(names, ["Shown instead"], "{slots}");
    }
    // A command can call it something else.
    let world = scored(
        3839,
        r#"Objectives:[],DisplaySlots:{sidebar:"hud"}"#,
        "scoreboard players set line_1 hud 1\nscoreboard players display name line_1 hud \"Its text\"",
    );
    assert_eq!(left(&world), []);
    assert_eq!(rows(&scan(&world.root)).len(), 1);
}

#[test]
fn a_scoreboard_with_the_scores_of_a_long_life_is_read() {
    use std::io::{Read, Write};

    let world = board();
    let mut nbt = Vec::new();
    flate2::read::GzDecoder::new(&world.read("data/scoreboard.dat")[..])
        .read_to_end(&mut nbt)
        .unwrap();
    // What mobs left behind, in one piece.
    let many = 70 * 1024 * 1024;
    nbt.pop();
    nbt.extend([7, 0, 4]);
    nbt.extend(b"mobs");
    nbt.extend(i32::try_from(many).unwrap().to_be_bytes());
    nbt.resize(nbt.len() + many, 0);
    nbt.push(0);
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&nbt).unwrap();
    world.file("data/scoreboard.dat", packed.finish().unwrap());

    let found = scan(&world.root);
    assert_eq!(found.map.as_ref().unwrap().unreadable.files, [""; 0]);
    assert!(rows(&found).iter().any(|(_, text)| text == "Kills"));
}

#[test]
fn an_objective_without_a_title_gets_one_where_players_read_its_id() {
    let titles = |world: &World| -> Vec<String> {
        let rows = rows(&scan(&world.root)).into_iter();
        rows.map(|(_, text)| text).collect()
    };
    let made = r#"scoreboard objectives add Deaths deathCount
tellraw @a {"text":"","clickEvent":{"action":"run_command","value":"/scoreboard objectives add Deaths deathCount"}}
scoreboard objectives add Hidden dummy"#;
    let board = |slots: &str| {
        format!(
            r#"Objectives:[{{Name:"Deaths",DisplayName:'"Deaths"'}},{{Name:"Hidden",DisplayName:'"Hidden"'}},
               {{Name:"Named",DisplayName:'"Its name"'}}],DisplaySlots:{{{slots}}},
               Teams:[{{Name:"Reds",DisplayName:'"Reds"'}}]"#
        )
    };
    // Only numbers show in the list of players.
    for (slots, shows, titled) in [
        (r#"slot_1:"Deaths""#, "", true),
        (r#"below_name:"Deaths""#, "", true),
        (
            "",
            "\nscoreboard objectives setdisplay sidebar.team.red Deaths",
            true,
        ),
        (
            "",
            "\nscoreboard objectives setdisplay belowName Deaths",
            true,
        ),
        ("", "\nscoreboard objectives setdisplay list Deaths", false),
        (r#"slot_0:"Deaths""#, "", false),
    ] {
        let world = scored(3465, &board(slots), &format!("{made}{shows}"));
        let expected: &[&str] = match titled {
            true => &["Deaths", "Its name"],
            false => &["Its name"],
        };
        assert_eq!(titles(&world), expected, "{slots}{shows}");
        assert_eq!(left(&world), []);
        if !titled {
            continue;
        }
        let copy = copy_to(
            &world.root,
            &world.out,
            "copy",
            some(&[("Deaths", "죽은 \"횟수\"")]),
        );
        assert_eq!(refused(&copy), []);
        let function = copied(&copy, FUNCTION);
        for made in [
            r#"add Deaths deathCount "죽은 \"횟수\"""#,
            r#"add Deaths deathCount \"죽은 \\\"횟수\\\"\""}}"#,
        ] {
            assert!(function.contains(made), "{function}");
        }
        assert!(function.contains("add Hidden dummy"), "{function}");
        let board = gzipped_text(&std::fs::read(copy.path.join("data/scoreboard.dat")).unwrap());
        assert!(
            board.contains("횟수") && board.contains("Hidden"),
            "{board}"
        );
    }

    // Java 1.12 takes the rest of the line, 32 characters of it.
    let function =
        "scoreboard objectives add Kills dummy\nscoreboard objectives setdisplay sidebar Kills";
    let world = scored(
        1343,
        r#"Objectives:[{Name:"Kills",DisplayName:"Kills"}]"#,
        function,
    );
    assert_eq!(titles(&world), ["Kills"]);
    let copy = copy_to(
        &world.root,
        &world.out,
        "copy",
        some(&[("Kills", "처치한 수")]),
    );
    assert_eq!(refused(&copy), []);
    assert_eq!(
        copied(&copy, FUNCTION),
        function.replacen("dummy", "dummy 처치한 수", 1)
    );
}

#[test]
fn a_name_on_the_sidebar_stays_when_one_place_cant_follow() {
    let shown =
        "scoreboard objectives setdisplay sidebar hud\nscoreboard players set Red_wins hud 1\n";
    for function in [
        // Which of them it is comes in when the function runs.
        "$scoreboard players add $(team)_wins hud 1",
        "$scoreboard players add $(who) hud 1\nfunction p:g {who:\"Red_wins\"}",
        "data modify storage p:x next set value \"Red_wins\"",
        // Nobody can tell what this does.
        "some_mod:rank \"Red_wins hud",
    ] {
        let world = scored(3839, "Objectives:[]", &format!("{shown}{function}"));
        let found = scan(&world.root);
        assert!(rows(&found).iter().all(|(_, text)| text != "Red_wins"));
        let kept = found.map.unwrap().left;
        let kept = kept.iter().find(|left| left.text == "Red_wins").unwrap();
        assert_eq!(
            (kept.reason, kept.place.as_str()),
            (Reason::Score, "level.dat!/functions/p/p#f#2.score"),
            "{function}"
        );
    }
    // A macro that makes other names has nothing to do with this one.
    let world = scored(
        3839,
        "Objectives:[]",
        &format!("{shown}$scoreboard players add Blue_$(n) hud 1"),
    );
    assert!(
        rows(&scan(&world.root))
            .iter()
            .any(|row| row.1 == "Red_wins")
    );
    assert_eq!(left(&world), [("Blue_$(n)".to_owned(), Reason::Score)]);
    // What only a macro gives a score is told as the map passes it on.
    let world = scored(
        3839,
        "Objectives:[]",
        "scoreboard objectives setdisplay sidebar hud
$scoreboard players add $(who) hud 1
$scoreboard players add $(other) elsewhere 1
function p:f {who:\"Blue wins\",other:\"Coins\"}
data modify storage p:x next.who set value \"Green\"
function p:f with storage p:x next",
    );
    assert_eq!(
        left(&world),
        ["Blue wins", "Green"].map(|name| (name.to_owned(), Reason::Score))
    );
    // One that a macro shows, by its whole name or a part of it.
    for shows in [
        "$scoreboard objectives setdisplay sidebar page_$(n)",
        "$scoreboard objectives setdisplay sidebar $(page)\nfunction p:g {page:\"page_1\"}",
    ] {
        let function = format!("{shows}\nscoreboard players set Lives page_1 3");
        let world = scored(3839, "Objectives:[]", &function);
        let names = rows(&scan(&world.root));
        assert!(names.iter().any(|(_, text)| text == "Lives"), "{shows}");
    }
}

#[test]
fn two_names_with_a_score_never_become_one() {
    let function = "scoreboard objectives setdisplay sidebar hud
scoreboard players set Lives hud 3
scoreboard players set Life hud 1
scoreboard players set Coins hud 5
scoreboard players set 동전 bank 5
give @s paper{display:{Name:'\"Coin\"'}}
clear @s paper{display:{Name:'\"Coin\"'}}";
    let world = scored(3465, "Objectives:[]", function);
    let translation = |_: &str, text: &str| {
        Some(
            match text {
                "Lives" | "Life" => "목숨",
                "Coins" | "Coin" => "동전",
                _ => text,
            }
            .to_owned(),
        )
    };
    let copy = copy_to(&world.root, &world.out, "copy", translation);
    let same = Refusal::SameName;
    assert_eq!(
        refused(&copy),
        [
            "score.coins.compared",
            "score.life.compared",
            "score.lives.compared"
        ]
        .map(|key| (key, same.to_string()))
    );
    // The item is another thing, whatever it is called.
    let expected = function.replace("\"Coin\"", "\"동전\"");
    assert_eq!(copied(&copy, FUNCTION), expected);

    // The job sees what the list shows of it.
    let found = scan(&world.root);
    let pair = found.all_translation_pairs().next().unwrap();
    let names = found.source_entries(pair).unwrap();
    let texts: Entries = names
        .iter()
        .map(|(key, text)| (key.clone(), translation(key, text).unwrap()))
        .collect();
    assert_eq!(
        crate::world::conflicts(&pair.source_path, pairs(&names), |key| texts
            .get(key)
            .map(String::as_str)),
        ["score.life.compared", "score.lives.compared"].map(|key| (key, same))
    );
    let refusal = |text: &str| {
        crate::world::refusal("level.dat!/names", "score.coins.compared", "Coins", text)
    };
    assert_eq!(refusal("남은 동전"), None);
    for text in ["@a", "#동전", "*"] {
        assert_eq!(refusal(text), Some(Refusal::ReadsAsCode), "{text}");
    }
    assert_eq!(refusal(" "), Some(Refusal::Unwritable));
    assert_eq!(refusal("동전\n남음"), Some(Refusal::LineBreak));
    assert_eq!(
        refusal(&"가".repeat(41)),
        Some(Refusal::TooLong {
            length: 41,
            limit: 40
        })
    );
}

#[test]
fn java_1_12_gives_scores_in_its_own_ways() {
    let function = "scoreboard objectives setdisplay sidebar hud
scoreboard players set Time hud 60 {OnGround:1b}
scoreboard players test Time hud 0 0
scoreboard teams join side Time Score
scoreboard teams leave Time
stats entity @e[type=ArmorStand] set SuccessCount Time hud
stats block 1 2 3 set AffectedItems Score hud
setblock ~ ~ ~ command_block 0 replace {CommandStats:{SuccessCountName:\"Time\",SuccessCountObjective:\"hud\"}}";
    let world = scored(1343, "Objectives:[]", function);
    let copy = copy_to(
        &world.root,
        &world.out,
        "copy",
        some(&[("Time", "시간"), ("Score", "점수")]),
    );
    assert_eq!(refused(&copy), []);
    assert_eq!(
        copied(&copy, FUNCTION),
        function.replace("Time", "시간").replace("Score", "점수")
    );
}
