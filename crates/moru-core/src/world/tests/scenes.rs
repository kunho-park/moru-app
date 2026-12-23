//! Where a text shows, to whom and when, and which are read together.

use std::collections::BTreeMap;

use super::*;
use crate::scene::{Area, BlockKind, Scene, SceneKind, Shown, Unknown};

/// The first chunk of the overworld with these blocks in it, named as
/// commands do: `repeater[facing=west,delay=4]`.
pub fn chunk(blocks: &[([i32; 3], &str)], entities: &str) -> String {
    let mut sections: BTreeMap<i32, Vec<([i32; 3], &str)>> = BTreeMap::new();
    for (at, block) in blocks {
        sections.entry(at[1] >> 4).or_default().push((*at, block));
    }
    let sections: Vec<String> = sections
        .into_iter()
        .map(|(y, blocks)| {
            let mut palette = vec!["air"];
            let mut states = vec![0u64; 4096];
            for ([x, y, z], block) in blocks {
                let index = palette
                    .iter()
                    .position(|known| *known == block)
                    .unwrap_or_else(|| {
                        palette.push(block);
                        palette.len() - 1
                    });
                states[((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize] = index as u64;
            }
            assert!(palette.len() <= 16, "four bits each");
            let palette: Vec<String> = palette.iter().map(|block| state(block)).collect();
            let data: Vec<String> = states
                .chunks(16)
                .map(|states| {
                    let long = states
                        .iter()
                        .rev()
                        .fold(0u64, |long, state| long << 4 | state);
                    format!("{}L", long as i64)
                })
                .collect();
            format!(
                "{{Y:{y}b,block_states:{{palette:[{}],data:[L;{}]}}}}",
                palette.join(","),
                data.join(",")
            )
        })
        .collect();
    format!(
        "{{DataVersion:3465,xPos:0,zPos:0,sections:[{}],block_entities:[{entities}]}}",
        sections.join(",")
    )
}

fn state(block: &str) -> String {
    match block.trim_end_matches(']').split_once('[') {
        None => format!(r#"{{Name:"minecraft:{block}"}}"#),
        Some((name, properties)) => {
            let properties: Vec<String> = properties
                .split(',')
                .map(|property| {
                    let (key, value) = property.split_once('=').unwrap();
                    format!("{key}:\"{value}\"")
                })
                .collect();
            format!(
                r#"{{Name:"minecraft:{name}",Properties:{{{}}}}}"#,
                properties.join(",")
            )
        }
    }
}

pub fn command(at: [i32; 3], always: bool, command: &str) -> String {
    let [x, y, z] = at;
    let command = command.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        r#"{{id:"minecraft:command_block",x:{x},y:{y},z:{z},auto:{}b,Command:"{command}"}}"#,
        u8::from(always)
    )
}

fn board([x, y, z]: [i32; 3], text: &str) -> String {
    format!(
        r#"{{id:"minecraft:sign",x:{x},y:{y},z:{z},front_text:{{messages:['{{"text":"{text}"}}','""','""','""']}}}}"#
    )
}

fn built(chunk: &str) -> World {
    let world = World::new(3465, "1.20.1", "");
    world.region(TERRAIN, &[(0, 2, chunk)]);
    world
}

/// A data pack `p` of these functions, `load` and `tick` of them started by
/// the game.
fn pack(functions: &[(&str, &str)]) -> World {
    let world = World::new(3465, "1.20.1", "");
    for (name, lines) in functions {
        world.file(
            &format!("datapacks/p/data/p/functions/{name}.mcfunction"),
            lines,
        );
        if let "load" | "tick" = *name {
            world.file(
                &format!("datapacks/p/data/minecraft/tags/functions/{name}.json"),
                format!(r#"{{"values":["p:{name}"]}}"#),
            );
        }
    }
    world
}

/// The scene with a row of this text, the row's note, and where it shows.
fn met<'s>(scan: &'s ScanResult, text: &str) -> (&'s Scene, &'s str, Vec<&'s Shown>) {
    for scene in &scan.scenes {
        for (index, row) in scene.rows.iter().enumerate() {
            let entries = scan.file(&row.file).unwrap().entries.as_ref().unwrap();
            if entries[&row.key] == text {
                let shown = scene.shown.iter().filter(|shown| shown.row == index);
                let note = scene.notes.get(index).map_or("", String::as_str);
                return (scene, note, shown.collect());
            }
        }
    }
    panic!("{text} in no scene");
}

fn texts_of(scan: &ScanResult, scene: &Scene) -> Vec<String> {
    let text = |row: &crate::scene::RowRef| {
        scan.file(&row.file).unwrap().entries.as_ref().unwrap()[&row.key].clone()
    };
    scene.rows.iter().map(text).collect()
}

#[test]
fn every_row_is_in_one_scene() {
    for world in [castle(), vault()] {
        let scan = scan(&world.root);
        let mut told: Vec<(&str, &str)> = scan
            .scenes
            .iter()
            .flat_map(|scene| &scene.rows)
            .map(|row| (row.file.as_str(), row.key.as_str()))
            .collect();
        told.sort_unstable();
        let mut rows: Vec<(&str, &str)> = scan
            .translation_files
            .iter()
            .filter(|file| super::super::is_rows(&file.input_path))
            .flat_map(|file| {
                let keys = file.entries.as_ref().unwrap().keys();
                keys.map(|key| (file.input_path.as_str(), key.as_str()))
            })
            .collect();
        rows.sort_unstable();
        assert_eq!(told, rows);
        for scene in &scan.scenes {
            assert!(!scene.about.is_empty(), "{}", scene.id);
            assert!(scene.notes.is_empty() || scene.notes.len() == scene.rows.len());
            for row in 0..scene.rows.len() {
                let shown = scene.shown.iter().any(|shown| shown.row == row);
                assert!(shown, "{} {row}", scene.id);
            }
        }
    }
}

#[test]
fn a_function_is_followed_through_what_starts_it() {
    let world = pack(&[
        (
            "load",
            "tellraw @a \"The bell tolls\"\nschedule function p:second 3s",
        ),
        (
            "second",
            "execute if score Door quest matches 1 run title @a title \"It is open now\"\n\
             schedule function p:third 2s append",
        ),
        // And round again.
        ("third", "tellraw @a[tag=guard] \"Light\"\nfunction p:load"),
    ]);
    let scan = scan(&world.root);
    let (scene, _, bell) = met(&scan, "The bell tolls");
    assert_eq!(
        texts_of(&scan, scene),
        ["The bell tolls", "It is open now", "Light"]
    );
    assert_eq!(
        scene.notes,
        [
            "chat; to all players",
            "title; 3 s later; to all players; if Door quest = 1",
            "chat; 2 s later; to @a[tag=guard]",
        ]
    );
    let file = |name: &str| Some(format!("datapacks/p/data/p/functions/{name}.mcfunction"));
    assert_eq!(bell[0].file, file("load"));
    assert_eq!(bell[0].via, ["#minecraft:load"]);
    let (_, _, open) = met(&scan, "It is open now");
    assert_eq!(
        *open[0],
        Shown {
            row: 1,
            holder: "functions".into(),
            file: file("second"),
            line: Some(1),
            to: Some("@a".into()),
            when: vec!["if score Door quest matches 1".into()],
            after: Some(60),
            via: vec!["function p:load".into(), "#minecraft:load".into()],
            ..Shown::default()
        }
    );
    let (_, _, light) = met(&scan, "Light");
    assert_eq!(light[0].after, Some(100));
    assert_eq!(
        light[0].via,
        ["function p:second", "function p:load", "#minecraft:load"]
    );
    assert_eq!(light[0].to.as_deref(), Some("@a[tag=guard]"));
}

#[test]
fn functions_that_only_run_each_other_are_told_once() {
    let world = pack(&[
        ("a", "say Ping\nfunction p:b"),
        ("b", "say Pong\nfunction p:a"),
        ("c", "function p:c\nsay Alone"),
    ]);
    let scan = scan(&world.root);
    let (scene, _, ping) = met(&scan, "Ping");
    assert_eq!(texts_of(&scan, scene), ["Ping", "Pong"]);
    assert_eq!(ping[0].via, ["function p:b"]);
    let (_, _, alone) = met(&scan, "Alone");
    assert_eq!(alone[0].via, Vec::<String>::new());
    assert_eq!(alone[0].unknown, [Unknown::Start]);
}

#[test]
fn a_functions_lines_stay_around_what_it_runs() {
    let world = pack(&[
        ("load", "say First\nfunction p:inner\nsay Third"),
        ("inner", "say Second"),
    ]);
    let scan = scan(&world.root);
    let (scene, ..) = met(&scan, "First");
    assert_eq!(texts_of(&scan, scene), ["First", "Second", "Third"]);
}

#[test]
fn what_only_the_game_knows_is_called_unknown() {
    let world = pack(&[
        (
            "load",
            "$tellraw @a \"You have $(count) keys left\"\n\
             execute at @s run summon text_display ~ ~2 ~ {text:'\"Somewhere\"'}\n\
             summon text_display 5 70 -6 {text:'\"Right here\"'}\n\
             $schedule function p:later $(wait)",
        ),
        ("later", "say Now or never"),
        ("nobody", "say Nobody calls me"),
    ]);
    let scan = scan(&world.root);
    let shown = |text: &str| met(&scan, text).2[0].clone();
    let keys = shown("You have $(count) keys left");
    assert_eq!(keys.unknown, [Unknown::Argument]);
    let somewhere = shown("Somewhere");
    assert_eq!((somewhere.at, somewhere.dimension), (None, None));
    assert_eq!(somewhere.unknown, [Unknown::Place]);
    let here = shown("Right here");
    assert_eq!((here.at, here.unknown), (Some([5, 70, -6]), Vec::new()));
    let later = shown("Now or never");
    assert_eq!(
        (later.after, later.unknown),
        (None, vec![Unknown::Argument])
    );
    assert_eq!(shown("Nobody calls me").unknown, [Unknown::Start]);
}

#[test]
fn a_click_leads_to_what_it_starts() {
    let world = pack(&[
        (
            "load",
            r#"tellraw @a [{"text":"[Yes]","clickEvent":{"action":"run_command","value":"/trigger answer set 1"}},{"text":" "},{"text":"[Leave]","clickEvent":{"action":"run_command","value":"/function p:leave"}}]"#,
        ),
        (
            "tick",
            "execute as @a[scores={answer=1}] run tellraw @s \"A brave choice\"",
        ),
        ("leave", "tellraw @s \"Farewell then\""),
    ]);
    let scan = scan(&world.root);
    let (scene, _, brave) = met(&scan, "A brave choice");
    assert_eq!(
        brave[0].via,
        ["#minecraft:tick", "trigger answer", "click [Yes]"]
    );
    assert_eq!(brave[0].to.as_deref(), Some("@a[scores={answer=1}]"));
    assert!(scene.about.contains("Runs after a click on \"[Yes]\"."));
    let (scene, _, leave) = met(&scan, "Farewell then");
    assert_eq!(
        leave[0].via,
        ["click [Leave]", "function p:load", "#minecraft:load"][..1]
    );
    assert!(scene.about.contains("Shown to the player who clicked."));
}

#[test]
fn an_advancement_and_a_tag_start_functions() {
    let world = pack(&[
        ("gate", "say The gate moves"),
        ("bell", "say The bell rings"),
        ("load", "function #p:all"),
    ]);
    world.file(
        "datapacks/p/data/p/advancements/key.json",
        r#"{"criteria":{"a":{"trigger":"minecraft:impossible"}},"rewards":{"function":"p:gate"}}"#,
    );
    world.file(
        "datapacks/p/data/p/tags/functions/all.json",
        r#"{"values":[{"id":"p:bell","required":false}]}"#,
    );
    let scan = scan(&world.root);
    assert_eq!(met(&scan, "The gate moves").2[0].via, ["advancement p:key"]);
    assert_eq!(
        met(&scan, "The bell rings").2[0].via,
        ["#p:all", "function p:load", "#minecraft:load"]
    );
}

#[test]
fn redstone_says_what_comes_after_what() {
    // A button on a block. Beside that block a command block, and behind a
    // repeater another one with the next of its chain.
    let world = built(&chunk(
        &[
            ([1, 64, 1], "stone_button[face=wall,facing=west]"),
            ([2, 64, 1], "stone"),
            ([3, 64, 1], "command_block[facing=up,conditional=false]"),
            ([2, 64, 2], "repeater[facing=north,delay=4]"),
            ([2, 64, 3], "command_block[facing=south,conditional=false]"),
            (
                [2, 64, 4],
                "chain_command_block[facing=south,conditional=true]",
            ),
            // Nothing leads here.
            ([9, 64, 9], "command_block[facing=up,conditional=false]"),
        ],
        &[
            command([3, 64, 1], false, "tellraw @a \"Who rang?\""),
            command([2, 64, 3], false, "tellraw @a \"Wait for it\""),
            command([2, 64, 4], true, "tellraw @a \"There it is\""),
            command([9, 64, 9], false, "tellraw @a \"Unheard\""),
        ]
        .join(","),
    ));
    let scan = scan(&world.root);
    let (scene, ..) = met(&scan, "Who rang?");
    assert_eq!(
        texts_of(&scan, scene),
        ["Who rang?", "Wait for it", "There it is"]
    );
    assert_eq!(scene.notes[..2], ["", "0.4 s later"]);
    assert!(
        scene
            .about
            .contains("Runs when a player presses a button at 1 64 1."),
        "{}",
        scene.about
    );
    let (_, _, last) = met(&scan, "There it is");
    assert_eq!(
        last[0].via,
        ["block overworld 2 64 3", "button overworld 1 64 1"]
    );
    assert_eq!(last[0].after, Some(8));
    let block = last[0].block.as_ref().unwrap();
    assert_eq!(
        (block.at, block.kind, block.redstone, block.conditional),
        ([2, 64, 4], Some(BlockKind::Chain), false, true)
    );
    // What a command prints in the chat is nowhere in the world.
    assert_eq!((last[0].at, &last[0].dimension), (None, &None));
    let (_, _, unheard) = met(&scan, "Unheard");
    assert_eq!(unheard[0].unknown, [Unknown::Start]);
}

#[test]
fn a_test_before_java_1_13_is_told_as_the_command_it_is() {
    let world = built(&chunk(
        &[
            ([5, 64, 5], "command_block[facing=up,conditional=false]"),
            ([6, 64, 5], "comparator[facing=west,mode=compare]"),
            ([7, 64, 5], "command_block[facing=up,conditional=false]"),
        ],
        &[
            command(
                [5, 64, 5],
                true,
                "execute @p[r=5] ~ ~ ~ testforblock ~ ~-1 ~ stone",
            ),
            command([7, 64, 5], false, "say On the path"),
        ]
        .join(","),
    ));
    let scan = scan(&world.root);
    let (scene, ..) = met(&scan, "On the path");
    let test = "Only if testforblock ~ ~-1 ~ stone.";
    assert!(scene.about.contains(test), "{}", scene.about);
}

#[test]
fn where_a_command_block_stands_is_not_where_it_looks() {
    let world = built(&chunk(
        &[
            (
                [5, 64, 5],
                "repeating_command_block[facing=up,conditional=false]",
            ),
            ([6, 64, 5], "comparator[facing=west,mode=compare]"),
            ([7, 64, 5], "command_block[facing=up,conditional=false]"),
        ],
        &[
            command(
                [5, 64, 5],
                true,
                "execute if entity @a[x=100,y=60,z=-20,dx=5,dy=4,dz=3]",
            ),
            command(
                [7, 64, 5],
                false,
                "summon text_display 101 62 -18 {text:'{\"text\":\"Welcome in\"}'}",
            ),
        ]
        .join(","),
    ));
    let scan = scan(&world.root);
    let (scene, _, shown) = met(&scan, "Welcome in");
    let shown = shown[0];
    assert_eq!(shown.block.as_ref().unwrap().at, [7, 64, 5]);
    assert_eq!(shown.at, Some([101, 62, -18]));
    assert_eq!(
        shown.area,
        Some(Area {
            dimension: Some("overworld".into()),
            from: [100, 60, -20],
            to: [105, 64, -17],
        })
    );
    assert_eq!(shown.via, ["block overworld 5 64 5"]);
    assert!(
        scene.about.contains(
            "Checked all the time by a command block at 5 64 5. \
             Only if entity @a[x=100,y=60,z=-20,dx=5,dy=4,dz=3]."
        ),
        "{}",
        scene.about
    );
}

#[test]
fn signs_beside_each_other_are_read_along_the_wall() {
    let wall = |x| ([x, 64, 1], "oak_wall_sign[facing=north]");
    let world = built(&chunk(
        &[
            wall(1),
            wall(2),
            wall(3),
            ([14, 64, 14], "oak_sign[rotation=0]"),
        ],
        // Someone in front of them looks south, so east is left.
        &[
            board([1, 64, 1], "ever again"),
            board([2, 64, 1], "comes back"),
            board([3, 64, 1], "Nobody"),
            board([14, 64, 14], "Far away"),
        ]
        .join(","),
    ));
    let scan = scan(&world.root);
    let (scene, ..) = met(&scan, "Nobody");
    assert_eq!(
        texts_of(&scan, scene),
        ["Nobody", "comes back", "ever again"]
    );
    assert_eq!(scene.kind, SceneKind::World);
    let (scene, _, shown) = met(&scan, "Far away");
    assert_eq!(scene.rows.len(), 1);
    assert_eq!(shown[0].at, Some([14, 64, 14]));
}

#[test]
fn the_same_word_is_two_rows_where_it_means_two_things() {
    let signs = [
        ([1, 64, 1], "Light"),
        ([2, 64, 1], "Switch it off at night"),
        ([14, 64, 1], "Light"),
        ([13, 64, 1], "Heavy"),
    ];
    let world = built(&chunk(
        &[],
        &signs.map(|(at, text)| board(at, text)).join(","),
    ));
    let source = scan(&world.root);
    let light = |key: &str| match key {
        "1_64_1.front" => "조명",
        "14_64_1.front" => "가벼움",
        other => panic!("{other}"),
    };
    let copy = copy_to(&world.root, &world.out, "copy", |key, text| {
        (text == "Light").then(|| light(key).to_owned())
    });
    let copied = scan(&copy.path);
    let read = |scan: &ScanResult, key: &str| {
        let file = scan.file("level.dat!/signs/overworld").unwrap();
        file.entries.as_ref().unwrap()[key].clone()
    };
    for (key, before) in [("1_64_1.front", "Light"), ("14_64_1.front", "Light")] {
        assert_eq!(read(&source, key), before);
        assert_eq!(read(&copied, key), light(key));
    }

    // A word that stands everywhere means the same everywhere.
    let doors: Vec<String> = (0..5)
        .flat_map(|n| {
            let [x, z] = [1 + 14 * (n % 2), 1 + 6 * (n / 2)];
            [
                board([x, 64, z], "Exit"),
                board([x, 65, z], &format!("Door number {n}")),
            ]
        })
        .collect();
    let world = built(&chunk(&[], &doors.join(",")));
    let scan = scan(&world.root);
    let (scene, _, shown) = met(&scan, "Exit");
    assert_eq!(scene.rows.len(), 2);
    assert_eq!(shown.len(), 5);
}

#[test]
fn a_thing_and_a_person_of_one_name_are_told_apart_unless_a_command_does() {
    let blocks = r#"{id:"minecraft:chest",x:1,y:1,z:1,Items:[{Slot:0b,id:"minecraft:poppy",Count:1b,tag:{display:{Name:'{"text":"Rose"}'}}}]},
        {id:"minecraft:spawner",x:2,y:1,z:1,SpawnData:{entity:{id:"minecraft:villager",CustomName:'{"text":"Rose"}'}}}"#;
    let names = |world: &World| -> Vec<(String, String)> {
        let rows = rows(&scan(&world.root));
        rows.into_iter()
            .filter(|(key, _)| key.starts_with("names#"))
            .collect()
    };
    let world = small(3465, "1.20.1", blocks, "");
    assert_eq!(
        listed(&names(&world)),
        [("names#item.rose", "Rose"), ("names#entity.rose", "Rose")]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |key, _| {
        Some(
            if key == "item.rose" {
                "장미"
            } else {
                "로즈"
            }
            .to_owned(),
        )
    });
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    assert!(
        text.contains(r#"display:{Name:"{\"text\":\"장미\"}""#),
        "{text}"
    );
    assert!(
        text.contains(r#"CustomName:"{\"text\":\"로즈\"}""#),
        "{text}"
    );

    let world = small(
        3465,
        "1.20.1",
        blocks,
        "clear @a poppy{display:{Name:'{\"text\":\"Rose\"}'}}",
    );
    assert_eq!(
        listed(&names(&world)),
        [("names#item.rose.compared", "Rose")]
    );
}

#[test]
fn words_a_function_passes_on_are_text_only_if_they_are_all_shown() {
    let say = "$tellraw @a [{\"text\":\"$(who): \"},{\"text\":\"$(line)\"}]";
    let start = "function p:say {who:\"The Old Guide\",line:\"Follow me, quickly!\"}";
    let world = pack(&[("load", start), ("say", say)]);
    let found = scan(&world.root);
    assert_eq!(
        listed(&rows(&found)),
        [
            ("functions/p/p#load#1.who.words", "The Old Guide"),
            ("functions/p/p#load#1.line.words", "Follow me, quickly!"),
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(
            if text.contains("Guide") {
                "늙은 \"안내자\""
            } else {
                "얼른 따라와!"
            }
            .to_owned(),
        )
    });
    let read = |copy: &Copied, name: &str| {
        let path = format!("datapacks/p/data/p/functions/{name}.mcfunction");
        std::fs::read_to_string(copy.path.join(path)).unwrap()
    };
    // The game puts them into the JSON of another command as they are, so
    // nothing in them may end a string there.
    assert_eq!(
        read(&copy, "load"),
        "function p:say {who:\"늙은 “안내자”\",line:\"얼른 따라와!\"}"
    );
    assert_eq!(read(&copy, "say"), say);

    // One comparison, and both the words and the reason stay.
    let compares = format!("{say}\n$execute if entity @e[name=\"$(who)\"] run say hi");
    let world = pack(&[("load", start), ("say", &compares)]);
    let found = scan(&world.root);
    assert!(!rows(&found).iter().any(|(_, text)| text == "The Old Guide"));
    assert_eq!(
        left(&world),
        [("The Old Guide".to_owned(), Reason::Argument)]
    );
}
