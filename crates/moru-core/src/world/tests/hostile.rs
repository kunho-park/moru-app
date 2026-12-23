//! A map made to bring down whoever reads it: everything in it that can hold
//! another of its kind does, more often than any stack has room for.

use super::*;
use crate::world::nbt::encoded_string;
use sample::{anvil, gzip};

/// Java 1.21.8, whose components are NBT and whose menus are files.
const VERSION: i32 = 4440;
/// What is read, what the game reads and moru doesn't, and what nobody reads.
const DEPTHS: [usize; 3] = [40, 120, 5_000];
/// The same for NBT, which the game reads 512 deep.
const NBT_DEPTHS: [usize; 3] = [40, 250, 600];
/// The longest command of a command block.
const COMMAND: usize = 32_500;

const TEXT: &str = "\"Deep down\"";
/// What stands before, opens, is in the middle, closes and stands after.
type Nest = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

const COMMANDS: &[Nest] = &[
    ("tellraw @a ", "[", TEXT, "]", ""),
    ("tellraw @a ", "{text:a,extra:[", TEXT, "]}", ""),
    (
        "tellraw @a ",
        "{text:a,hover_event:{action:show_text,value:",
        TEXT,
        "}}",
        "",
    ),
    ("tellraw @a ", "{translate:\"a.b\",with:[", TEXT, "]}", ""),
    (
        "summon pig ~ ~ ~ ",
        "{Passengers:[",
        "{CustomName:\"Deep down\"}",
        "]}",
        "",
    ),
    (
        "give @s chest[container=[{slot:0,item:{id:chest,components:",
        "{container:[{slot:0,item:{id:chest,components:",
        "{custom_name:\"Deep down\"}",
        "}}]}",
        "}}]]",
    ),
    ("give @s stone[custom_data=", "{a:", TEXT, "}", "]"),
    (
        "execute as @e[nbt=",
        "{a:",
        TEXT,
        "}",
        "] run say Deep down",
    ),
    (
        "execute if data storage p:x ",
        "{a:",
        TEXT,
        "}",
        " run say Deep down",
    ),
    (
        "execute if predicate ",
        "{condition:any_of,terms:[",
        "{}",
        "]}",
        " run say Deep down",
    ),
    (
        "item modify entity @s weapon ",
        "[",
        "{function:set_name,name:\"Deep down\"}",
        "]",
        "",
    ),
    ("data get storage p:x a", "[{b:", "[{b:1b}]", "}]", ""),
    ("data modify storage p:x a set value ", "{a:", TEXT, "}", ""),
    (
        "data modify storage p:x a append value ",
        "[",
        TEXT,
        "]",
        "",
    ),
    ("data merge storage p:x ", "{a:", TEXT, "}", ""),
    (
        "data merge entity @s ",
        "{Passengers:[",
        "{CustomName:\"Deep down\"}",
        "]}",
        "",
    ),
    ("function p:runs ", "{a:", TEXT, "}", ""),
];

/// Each with the folder of a data pack it is in.
const FILES: &[(&str, Nest)] = &[
    (
        "advancement",
        (
            r#"{"display":{"title":"#,
            r#"{"text":"a","extra":["#,
            TEXT,
            "]}",
            "}}",
        ),
    ),
    (
        "loot_table",
        (
            r#"{"pools":[{"entries":["#,
            r#"{"type":"alternatives","children":["#,
            "{}",
            "]}",
            "]}]}",
        ),
    ),
    (
        "predicate",
        ("", r#"{"condition":"any_of","terms":["#, "{}", "]}", ""),
    ),
    ("item_modifier", ("", "[", "{}", "]", "")),
    (
        "dialog",
        (
            "",
            r#"{"type":"multi_action","title":"Deep down","after":"#,
            "{}",
            "}",
            "",
        ),
    ),
];

const RESOURCES: &[(&str, Nest)] = &[
    (
        "pack.mcmeta",
        (
            r#"{"pack":{"description":"#,
            r#"{"text":"a","extra":["#,
            TEXT,
            "]}",
            "}}",
        ),
    ),
    (
        "assets/minecraft/texts/credits.json",
        ("", "[", TEXT, "]", ""),
    ),
];

/// `Deep down` is written as deep as the first of the depths, and other words
/// deeper: a name in what can't be read stays as it is everywhere.
fn nested((before, open, inside, close, after): Nest, deep: usize) -> String {
    let text = [
        before,
        &open.repeat(deep),
        inside,
        &close.repeat(deep),
        after,
    ]
    .concat();
    if deep == DEPTHS[0] {
        text
    } else {
        text.replace("Deep down", "Too deep")
    }
}

fn named(ty: u8, name: &str, payload: &[u8]) -> Vec<u8> {
    [&[ty], encoded_string(name).unwrap().as_slice(), payload].concat()
}

fn string(name: &str, text: &str) -> Vec<u8> {
    named(8, name, &encoded_string(text).unwrap())
}

/// A list of one compound.
fn list(name: &str, element: &[u8]) -> Vec<u8> {
    let head = [&[10], 1i32.to_be_bytes().as_slice()].concat();
    named(9, name, &[&head, element].concat())
}

/// A compound with `own`, and in its list `name` another one.
fn lists(deep: usize, name: &str, own: &[u8]) -> Vec<u8> {
    (0..deep).fold([own, &[0]].concat(), |inside, _| {
        [own, &list(name, &inside), &[0]].concat()
    })
}

/// A file whose `fields` have no others around them.
fn root(fields: &[Vec<u8>]) -> Vec<u8> {
    [&[10, 0, 0], fields.concat().as_slice(), &[0]].concat()
}

#[test]
fn a_map_of_things_in_things_is_read_to_its_end() {
    let world = World::new(VERSION, "1.21.8", "");
    let function = |name: &str, lines: &[String]| {
        let path = format!("datapacks/p/data/p/function/{name}.mcfunction");
        world.file(&path, lines.join("\n"));
    };
    let runs = [
        "execute run ",
        "execute as @s run ",
        "return run ",
        "execute @p ~ ~ ~ ",
    ];
    let runs = runs.map(|run| run.repeat(COMMAND / run.len()) + "say Far down");
    function("runs", &runs);
    // Functions that run each other in a ring.
    for at in 0..300 {
        let next = format!("function p:ring/{}", (at + 1) % 300);
        function(
            &format!("ring/{at}"),
            &[next, "say Round and round".to_owned()],
        );
    }
    for deep in DEPTHS {
        let commands: Vec<_> = COMMANDS.iter().map(|nest| nested(*nest, deep)).collect();
        function(&format!("deep_{deep}"), &commands);
        for (folder, nest) in FILES {
            let path = format!("datapacks/p/data/p/{folder}/deep_{deep}.json");
            world.file(&path, nested(*nest, deep));
        }
        let texts = RESOURCES
            .iter()
            .map(|(path, nest)| (*path, nested(*nest, deep)));
        let texts: Vec<_> = texts.collect();
        let mut texts: Vec<_> = texts
            .iter()
            .map(|(path, text)| (*path, text.as_bytes()))
            .collect();
        world.file(&format!("datapacks/deep_{deep}.zip"), zipped(&texts));
        let words = nested(("", r#"{"a":"#, "\"Deep words\"", "}", ""), 100);
        texts.push(("assets/p/lang/en_us.json", words.as_bytes()));
        world.file("resources.zip", zipped(&texts));
    }

    let mut chunks = Vec::new();
    for deep in NBT_DEPTHS {
        let pig = string("id", "pig");
        let entities = [
            [
                pig.clone(),
                named(
                    10,
                    "CustomName",
                    &lists(deep, "extra", &string("text", "Deep pig ")),
                ),
                vec![0],
            ]
            .concat(),
            [
                pig.clone(),
                named(10, "data", &lists(deep, "a", &string("b", "Deep data"))),
                vec![0],
            ]
            .concat(),
            lists(
                deep,
                "Passengers",
                &[pig, string("CustomName", "Rider")].concat(),
            ),
        ];
        for entity in entities {
            let version = named(3, "DataVersion", &VERSION.to_be_bytes());
            let chunk = root(&[version, list("Entities", &entity)]);
            chunks.push((chunks.len(), 2, chunk));
        }
        let stored = named(10, "x", &lists(deep, "a", &string("b", "Deep store")));
        let stored = named(10, "contents", &[stored.as_slice(), &[0]].concat());
        let stored = root(&[named(10, "data", &[stored.as_slice(), &[0]].concat())]);
        world.file(&format!("data/command_storage_p{deep}.dat"), gzip(&stored));
    }
    world.file(ENTITIES, anvil(&chunks));

    let found = rows(&scan(&world.root));
    for text in [
        "Far down",
        "Round and round",
        "Deep down",
        "Deep pig",
        "Deep words",
        "Rider",
    ] {
        let read = found.iter().any(|(_, own)| own.contains(text));
        assert!(read, "{text}: {found:#?}");
    }
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    assert_eq!(refused(&copy), []);
    let copied = |path: &str| std::fs::read_to_string(copy.path.join(path)).unwrap();
    let runs = copied("datapacks/p/data/p/function/runs.mcfunction");
    assert_eq!(runs.matches("run say FAR DOWN").count(), 3);
    assert_eq!(runs.matches("~ say FAR DOWN").count(), 1);
}
