//! Authored structure templates in the layout `StructureTemplate` saves:
//! `DataVersion`, `size`, `palette`, `blocks` with block entity `nbt`, and
//! `entities`. Each fixture is built twice, with the source text and with the
//! translation, so the translated file must match byte for byte once inflated.

use std::io::{Read, Write};

use flate2::{Compression, GzBuilder, read::GzDecoder, write::GzEncoder};

use super::{apply, extract, partly};
use crate::parsers::Entries;

const LEGACY: &str = "mods/harbor.jar!/data/harbor/structures/harbor.nbt";
const MODERN: &str = "datapacks/harbor/data/harbor/structure/office.nbt";

fn string(text: &str) -> Vec<u8> {
    let bytes = simd_cesu8::mutf8::encode(text);
    let mut payload = u16::try_from(bytes.len()).unwrap().to_be_bytes().to_vec();
    payload.extend_from_slice(&bytes);
    payload
}

fn named(ty: u8, name: &str, payload: Vec<u8>) -> Vec<u8> {
    let mut tag = vec![ty];
    tag.extend(string(name));
    tag.extend(payload);
    tag
}

fn compound(members: Vec<Vec<u8>>) -> Vec<u8> {
    let mut payload = members.concat();
    payload.push(0);
    payload
}

fn list(ty: u8, items: Vec<Vec<u8>>) -> Vec<u8> {
    let mut payload = vec![ty];
    payload.extend(i32::try_from(items.len()).unwrap().to_be_bytes());
    payload.extend(items.concat());
    payload
}

fn s(name: &str, text: &str) -> Vec<u8> {
    named(8, name, string(text))
}

fn c(name: &str, members: Vec<Vec<u8>>) -> Vec<u8> {
    named(10, name, compound(members))
}

fn l(name: &str, ty: u8, items: Vec<Vec<u8>>) -> Vec<u8> {
    named(9, name, list(ty, items))
}

fn i(name: &str, value: i32) -> Vec<u8> {
    named(3, name, value.to_be_bytes().to_vec())
}

fn b(name: &str, value: u8) -> Vec<u8> {
    named(1, name, vec![value])
}

fn ints(values: [i32; 3]) -> Vec<Vec<u8>> {
    values.map(|value| value.to_be_bytes().to_vec()).to_vec()
}

fn root(members: Vec<Vec<u8>>) -> Vec<u8> {
    named(10, "", compound(members))
}

fn block(state: i32, x: i32, nbt: Option<Vec<Vec<u8>>>) -> Vec<u8> {
    let mut members = vec![i("state", state), l("pos", 3, ints([x, 0, 0]))];
    members.extend(nbt.map(|nbt| c("nbt", nbt)));
    compound(members)
}

fn entity(x: f64, nbt: Vec<Vec<u8>>) -> Vec<u8> {
    let position = [x, 1.0, 0.5]
        .map(|value| value.to_be_bytes().to_vec())
        .to_vec();
    compound(vec![
        l("pos", 6, position),
        l("blockPos", 3, ints([x as i32, 1, 0])),
        c("nbt", nbt),
    ])
}

fn palette(names: &[&str]) -> Vec<u8> {
    l(
        "palette",
        10,
        names
            .iter()
            .map(|name| compound(vec![s("Name", name)]))
            .collect(),
    )
}

/// A JSON text component holding `text`.
fn json(text: &str) -> String {
    format!(r#"{{"text":{}}}"#, serde_json::to_string(text).unwrap())
}

fn gzip(nbt: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(nbt).unwrap();
    encoder.finish().unwrap()
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut nbt = Vec::new();
    GzDecoder::new(bytes).read_to_end(&mut nbt).unwrap();
    nbt
}

fn translator(pairs: &[(&str, &str, &str)]) -> impl Fn(&str) -> String {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(_, before, after)| ((*before).to_owned(), (*after).to_owned()))
        .collect();
    move |text| {
        pairs
            .iter()
            .find(|(before, _)| before == text)
            .map_or_else(|| text.to_owned(), |(_, after)| after.clone())
    }
}

/// Extract, rewrite nothing (same bytes), then translate; `build` makes the
/// template with a text mapping.
fn round_trip(
    path: &str,
    compressed: impl Fn(&[u8]) -> Vec<u8>,
    build: impl Fn(&dyn Fn(&str) -> String) -> Vec<u8>,
    pairs: &[(&str, &str, &str)],
) -> Vec<u8> {
    let source = compressed(&build(&|text: &str| text.to_owned()));
    let entries = extract(path, &source).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()))
            .collect::<Vec<_>>(),
        pairs
            .iter()
            .map(|(key, before, _)| (*key, *before))
            .collect::<Vec<_>>()
    );
    assert_eq!(apply(path, &source, &entries).unwrap(), source);
    let translated: Entries = pairs
        .iter()
        .map(|(key, _, after)| ((*key).to_owned(), (*after).to_owned()))
        .collect();
    let output = apply(path, &source, &translated).unwrap();
    assert_eq!(gunzip(&output), build(&translator(pairs)));
    assert_eq!(extract(path, &output).unwrap(), translated);
    output
}

fn harbor(t: &dyn Fn(&str) -> String) -> Vec<u8> {
    let text = |source: &str| json(&t(source));
    let chest = vec![
        s("id", "minecraft:chest"),
        s("CustomName", &text("Captain's Chest")),
        l(
            "Items",
            10,
            vec![
                compound(vec![
                    b("Slot", 0),
                    s("id", "minecraft:written_book"),
                    b("Count", 1),
                    c(
                        "tag",
                        vec![
                            c(
                                "display",
                                vec![
                                    s(
                                        "Name",
                                        &format!(
                                            r#"{{"text":{},"italic":false}}"#,
                                            serde_json::to_string(&t("Ship's Log")).unwrap()
                                        ),
                                    ),
                                    l("Lore", 8, vec![string(&text("Salt-stained"))]),
                                ],
                            ),
                            s("title", &t("The Last Voyage")),
                            s("author", "Reyes"),
                            l(
                                "pages",
                                8,
                                vec![
                                    string(&text("Day 1: calm seas.")),
                                    string(&format!(
                                        r#"["",{{"text":{},"bold":true}},{{"translate":"harbor.storm"}}]"#,
                                        serde_json::to_string(&t("Day 2: ")).unwrap()
                                    )),
                                ],
                            ),
                            b("resolved", 1),
                        ],
                    ),
                ]),
                compound(vec![
                    b("Slot", 1),
                    s("id", "minecraft:writable_book"),
                    b("Count", 1),
                    c(
                        "tag",
                        vec![l(
                            "pages",
                            8,
                            vec![string(&t("Remember the tide.")), string("")],
                        )],
                    ),
                ]),
                compound(vec![
                    b("Slot", 2),
                    s("id", "minecraft:compass"),
                    b("Count", 1),
                    c(
                        "tag",
                        vec![c(
                            "display",
                            vec![s("Name", r#"{"translate":"item.harbor.compass"}"#)],
                        )],
                    ),
                ]),
            ],
        ),
        s("Lock", ""),
    ];
    let lectern = vec![
        s("id", "minecraft:lectern"),
        c(
            "Book",
            vec![
                s("id", "minecraft:written_book"),
                b("Count", 1),
                c(
                    "tag",
                    vec![
                        s("title", &t("Harbor Rules")),
                        s("author", "Keeper"),
                        l(
                            "pages",
                            8,
                            vec![string(
                                &serde_json::to_string(&t("Rule one: no running.")).unwrap(),
                            )],
                        ),
                    ],
                ),
            ],
        ),
        i("Page", 0),
    ];
    let side = |lines: [&str; 4]| {
        vec![
            l("messages", 8, lines.map(string).to_vec()),
            s("color", "black"),
            b("has_glowing_text", 0),
        ]
    };
    let (dock, keep_out) = (text("Dock 3"), text("Keep out"));
    let sign = vec![
        s("id", "minecraft:sign"),
        c(
            "front_text",
            side([dock.as_str(), "\"\"", keep_out.as_str(), "\"\""]),
        ),
        c(
            "back_text",
            side([r#"{"translate":"harbor.sign"}"#, "\"\"", "\"\"", "\"\""]),
        ),
        b("is_waxed", 0),
    ];
    let jigsaw = vec![
        s("id", "minecraft:jigsaw"),
        s("name", "harbor:dock"),
        s("target", "harbor:house"),
        s("pool", "harbor:houses"),
        s("final_state", "minecraft:air"),
        s("joint", "rollable"),
    ];
    let command = vec![
        s("id", "minecraft:command_block"),
        s("Command", "say Welcome aboard"),
        s("CustomName", r#"{"text":"Harbor Bell"}"#),
        b("auto", 0),
    ];
    root(vec![
        i("DataVersion", 3465),
        l("size", 3, ints([6, 2, 1])),
        palette(&[
            "minecraft:stone",
            "minecraft:chest",
            "minecraft:lectern",
            "minecraft:oak_sign",
            "minecraft:jigsaw",
            "minecraft:command_block",
        ]),
        l(
            "blocks",
            10,
            vec![
                block(0, 0, None),
                block(1, 1, Some(chest)),
                block(2, 2, Some(lectern)),
                block(3, 3, Some(sign)),
                block(4, 4, Some(jigsaw)),
                block(5, 5, Some(command)),
            ],
        ),
        l(
            "entities",
            10,
            vec![
                entity(
                    0.5,
                    vec![
                        s("id", "minecraft:villager"),
                        s("CustomName", &text("Old Sailor")),
                    ],
                ),
                entity(
                    1.5,
                    vec![
                        s("id", "minecraft:armor_stand"),
                        s("CustomName", r#"{"text":"Dock Marker"}"#),
                        b("Invisible", 1),
                        b("Marker", 1),
                    ],
                ),
                entity(
                    2.5,
                    vec![
                        s("id", "minecraft:armor_stand"),
                        s("CustomName", &text("Shop")),
                        b("CustomNameVisible", 1),
                    ],
                ),
                entity(
                    3.5,
                    vec![
                        s("id", "minecraft:item_frame"),
                        c(
                            "Item",
                            vec![
                                s("id", "minecraft:filled_map"),
                                b("Count", 1),
                                c(
                                    "tag",
                                    vec![
                                        c("display", vec![s("Name", &text("Sea Chart"))]),
                                        i("map", 7),
                                    ],
                                ),
                            ],
                        ),
                        b("Facing", 3),
                    ],
                ),
                entity(
                    4.5,
                    vec![
                        s("id", "minecraft:boat"),
                        l(
                            "Passengers",
                            10,
                            vec![compound(vec![
                                s("id", "minecraft:parrot"),
                                s("CustomName", &text("Polly")),
                            ])],
                        ),
                    ],
                ),
                entity(
                    5.5,
                    vec![
                        s("id", "minecraft:marker"),
                        s("CustomName", r#"{"text":"Spawn Point"}"#),
                    ],
                ),
            ],
        ),
    ])
}

#[test]
fn legacy_template_translates_containers_lecterns_signs_and_shown_names_only() {
    let pairs = [
        (
            "container.1.custom_name.0001",
            "Captain's Chest",
            "선장의 상자",
        ),
        ("container.1.0.name.0001", "Ship's Log", "항해 일지"),
        ("container.1.0.lore.0.0001", "Salt-stained", "소금기 밴"),
        (
            "container.1.0.pages.0.0001",
            "Day 1: calm seas.",
            "1일: 잔잔한 바다.",
        ),
        ("container.1.0.pages.1.0002", "Day 2: ", "2일: "),
        ("container.1.0.title.0001", "The Last Voyage", "마지막 항해"),
        (
            "container.1.1.pages.0.0001",
            "Remember the tide.",
            "물때를 기억해요.",
        ),
        (
            "lectern.2.pages.0.0001",
            "Rule one: no running.",
            "규칙 하나: 뛰지 않기.",
        ),
        ("lectern.2.title.0001", "Harbor Rules", "항구 규칙"),
        ("sign.3.front.0.0001", "Dock 3", "3번 부두"),
        ("sign.3.front.2.0001", "Keep out", "\"출입 금지\""),
        ("entities.0.custom_name.0001", "Old Sailor", "늙은 선원"),
        ("entities.2.custom_name.0001", "Shop", "상점"),
        ("entities.3.held.name.0001", "Sea Chart", "해도"),
        ("entities.4.passengers.0.custom_name.0001", "Polly", "폴리"),
    ];
    // Java's GZIPOutputStream header; the copy keeps a file name and time too.
    let named = |nbt: &[u8]| {
        let mut encoder = GzBuilder::new()
            .filename("harbor.nbt")
            .mtime(1_700_000_000)
            .operating_system(0)
            .write(Vec::new(), Compression::best());
        encoder.write_all(nbt).unwrap();
        encoder.finish().unwrap()
    };
    let output = round_trip(LEGACY, named, harbor, &pairs);
    let source = named(&harbor(&|text: &str| text.to_owned()));
    let header = 10 + "harbor.nbt".len() + 1;
    assert_eq!(output[..header], source[..header]);
}

fn office(t: &dyn Fn(&str) -> String) -> Vec<u8> {
    let book = c(
        "minecraft:written_book_content",
        vec![
            c("title", vec![s("raw", &t("Field Notes"))]),
            s("author", "Ada"),
            // 1.21.5 wraps the strings of a mixed list in a compound.
            l(
                "pages",
                10,
                vec![
                    compound(vec![s("", &t("Day 1: calm."))]),
                    compound(vec![c(
                        "raw",
                        vec![
                            s("text", &t("Day 2: ")),
                            l(
                                "extra",
                                10,
                                vec![compound(vec![s("text", &t("storm")), b("bold", 1)])],
                            ),
                        ],
                    )]),
                    compound(vec![s("filtered", "Filtered page")]),
                ],
            ),
        ],
    );
    let items = vec![
        compound(vec![
            b("Slot", 0),
            s("id", "minecraft:written_book"),
            i("count", 1),
            c(
                "components",
                vec![
                    book,
                    c(
                        "minecraft:custom_name",
                        vec![s("text", &t("Logbook")), b("italic", 0)],
                    ),
                    l(
                        "minecraft:lore",
                        10,
                        vec![
                            compound(vec![s("", &t("Damp"))]),
                            compound(vec![s("translate", "harbor.lore")]),
                        ],
                    ),
                    c("minecraft:custom_data", vec![s("note", "Private")]),
                ],
            ),
        ]),
        compound(vec![
            b("Slot", 1),
            s("id", "minecraft:paper"),
            i("count", 1),
            c("components", vec![s("minecraft:item_name", &t("Torn Map"))]),
        ]),
        compound(vec![
            b("Slot", 2),
            s("id", "minecraft:writable_book"),
            i("count", 1),
            c(
                "components",
                vec![c(
                    "minecraft:writable_book_content",
                    vec![l("pages", 8, vec![string(&t("Buy rope"))])],
                )],
            ),
        ]),
    ];
    let messages = |lines: [String; 4]| {
        vec![
            l("messages", 8, lines.map(|line| string(&line)).to_vec()),
            s("color", "black"),
            b("has_glowing_text", 0),
        ]
    };
    let sign = vec![
        s("id", "minecraft:sign"),
        c(
            "front_text",
            messages([t("North"), t("Dock"), String::new(), String::new()]),
        ),
        c("back_text", messages(Default::default())),
        b("is_waxed", 0),
    ];
    root(vec![
        i("DataVersion", 4325),
        l("size", 3, ints([2, 1, 1])),
        palette(&["minecraft:chest", "minecraft:oak_sign"]),
        l(
            "blocks",
            10,
            vec![
                block(
                    0,
                    0,
                    Some(vec![s("id", "minecraft:chest"), l("Items", 10, items)]),
                ),
                block(1, 1, Some(sign)),
            ],
        ),
        l(
            "entities",
            10,
            vec![
                entity(
                    0.5,
                    vec![
                        s("id", "minecraft:text_display"),
                        c("text", vec![s("text", &t("Welcome to Port"))]),
                    ],
                ),
                entity(
                    1.5,
                    vec![
                        s("id", "minecraft:wandering_trader"),
                        s("CustomName", &t("Odd Trader")),
                    ],
                ),
                entity(
                    2.5,
                    vec![
                        s("id", "minecraft:marker"),
                        c("CustomName", vec![s("text", "spawn_point")]),
                    ],
                ),
            ],
        ),
    ])
}

#[test]
fn template_from_1_21_5_rewrites_component_leaves_and_keeps_filtered_pages() {
    round_trip(
        MODERN,
        gzip,
        office,
        &[
            ("container.0.0.pages.0.0001", "Day 1: calm.", "1일: 잔잔함."),
            ("container.0.0.pages.1.0001", "Day 2: ", "2일: "),
            ("container.0.0.pages.1.0002", "storm", "폭풍"),
            ("container.0.0.title.0001", "Field Notes", "현장 기록"),
            ("container.0.0.name.0001", "Logbook", "항해 일지"),
            ("container.0.0.lore.0.0001", "Damp", "축축함"),
            ("container.0.1.item_name.0001", "Torn Map", "찢어진 지도"),
            ("container.0.2.pages.0.0001", "Buy rope", "밧줄 사기"),
            ("sign.1.front.0.0001", "North", "북쪽"),
            ("sign.1.front.1.0001", "Dock", "부두"),
            (
                "entities.0.text.0001",
                "Welcome to Port",
                "항구에 어서 오세요",
            ),
            ("entities.1.custom_name.0001", "Odd Trader", "이상한 상인"),
        ],
    );
}

fn old_signs(t: &dyn Fn(&str) -> String) -> Vec<u8> {
    let text = |source: &str| json(&t(source));
    let key = vec![
        s("id", "minecraft:tripwire_hook"),
        b("Count", 1),
        c(
            "tag",
            vec![c(
                "display",
                vec![
                    s("Name", &t("Rusty Key")),
                    l("Lore", 8, vec![string(&t("Opens the hold"))]),
                ],
            )],
        ),
    ];
    let mut slot = vec![b("Slot", 4)];
    slot.extend(key);
    root(vec![
        i("DataVersion", 1343),
        l("size", 3, ints([2, 1, 1])),
        palette(&["minecraft:standing_sign", "minecraft:chest"]),
        l(
            "blocks",
            10,
            vec![
                block(
                    0,
                    0,
                    Some(vec![
                        s("id", "minecraft:sign"),
                        s("Text1", &text("Welcome")),
                        // Java 1.12 wrote it for a line with nothing on it.
                        s("Text2", "null"),
                        s("Text3", &text("to the")),
                        s("Text4", &text("§lHarbor")),
                    ]),
                ),
                block(
                    1,
                    1,
                    Some(vec![
                        s("id", "minecraft:chest"),
                        l("Items", 10, vec![compound(slot)]),
                    ]),
                ),
            ],
        ),
        l("entities", 0, Vec::new()),
    ])
}

#[test]
fn signs_before_1_20_and_plain_item_names_before_1_13_still_read() {
    round_trip(
        LEGACY,
        gzip,
        old_signs,
        &[
            ("sign.0.Text1.0001", "Welcome", "어서 오세요"),
            ("sign.0.Text3.0001", "to the", "여기는"),
            ("sign.0.Text4.0001", "§lHarbor", "§l항구"),
            ("container.1.0.name.0001", "Rusty Key", "녹슨 열쇠"),
            (
                "container.1.0.lore.0.0001",
                "Opens the hold",
                "화물칸을 열어요",
            ),
        ],
    );
}

#[test]
fn rules_and_unreadable_templates_fail_closed() {
    let source = gzip(&harbor(&|text: &str| text.to_owned()));
    let mut translated = extract(LEGACY, &source).unwrap();
    // A title over 32 UTF-16 units would stop the book opening.
    *translated.get_mut("container.1.0.title.0001").unwrap() =
        "마지막 항해에 관한 정말 아주 길고 자세하며 끝나지 않는 이야기".to_owned();
    assert!(
        translated["container.1.0.title.0001"]
            .encode_utf16()
            .count()
            > 32
    );
    assert_eq!(
        partly(LEGACY, &source, &translated),
        (source.clone(), vec!["container.1.0.title.0001".to_owned()])
    );

    // An old plain name must not start to read as JSON.
    let old = gzip(&old_signs(&|text: &str| text.to_owned()));
    let mut names = extract(LEGACY, &old).unwrap();
    *names.get_mut("container.1.0.name.0001").unwrap() = "{\"text\":\"열쇠\"}".to_owned();
    assert_eq!(
        partly(LEGACY, &old, &names),
        (old.clone(), vec!["container.1.0.name.0001".to_owned()])
    );

    let nbt = harbor(&|text: &str| text.to_owned());
    assert!(extract(LEGACY, &nbt).is_err(), "uncompressed NBT");
    let mut trailing = source.clone();
    trailing.extend_from_slice(&source);
    assert!(extract(LEGACY, &trailing).is_err(), "two gzip members");
    assert!(extract(LEGACY, &gzip(&nbt[..nbt.len() - 1])).is_err());
    assert!(extract(LEGACY, &gzip(b"\x08\x00\x00")).is_err());
}
