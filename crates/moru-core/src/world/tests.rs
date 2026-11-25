//! Authored fixtures; no user saves or generated third-party world data.
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use flate2::{
    Compression,
    write::{GzEncoder, ZlibEncoder},
};

use super::{
    FieldKind, WorldChange, copy_reviewed,
    nbt::{self, Tag},
    scan, snapshot, verify,
};

const TERRAIN: &str = "region/r.0.0.mca";
const ENTITY: &str = "dimensions/moru/quest/intro/entities/r.-1.2.mca";
const OLD: &str = "DIM-1/region/r.0.0.mca";
const UNCHANGED: &str = "DIM1/region/r.-1.1.mca";
const PLAYER: &str = "playerdata/region/r.0.0.mca";
const COMMANDS: &str = "dimensions/moru/quest/data/commands/region/r.0.0.mca";
const EXTERNAL: &str = "region/c.2.0.mcc";
const SECTOR: usize = 4096;

struct World {
    _dir: tempfile::TempDir,
    source: PathBuf,
    output: PathBuf,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("demo");
        let output = dir.path().join("out");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&output).unwrap();
        let world = Self {
            _dir: dir,
            source,
            output,
        };
        world.file("session.lock", "☃".as_bytes());
        world.file(
            "level.dat",
            &gzip(&root(&compound(&[named(
                10,
                "Data",
                compound(&[
                    named(3, "version", int(19133)),
                    named(3, "DataVersion", int(4325)),
                    named(8, "LevelName", string("Original name")),
                    named(
                        10,
                        "Player",
                        compound(&[named(8, "Private", string("Don't translate"))]),
                    ),
                ]),
            )]))),
        );
        world
    }

    fn file(&self, path: &str, contents: &[u8]) {
        let target = self.source.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, contents).unwrap();
    }

    fn sample() -> Self {
        let world = Self::new();
        world.file(
            TERRAIN,
            &anvil(&[
                (0, 3, &terrain("Exit", "Turn", "West")),
                (1, 2, &untouched()),
                (2, 0x82, &[]),
                (3, 4, b"unknown bytes"),
            ]),
        );
        world.file(EXTERNAL, b"separate compressed data");
        world.file(OLD, &anvil(&[(0, 1, &legacy("Shop", "Rare", "Journal"))]));
        world.file(
            ENTITY,
            &anvil(&[
                (0, 2, &entities("First", "Compass", "Keeper")),
                (1000, 1, &untouched()),
            ]),
        );
        world.file(UNCHANGED, &anvil(&[(0, 1, &untouched())]));
        world.file(PLAYER, b"opaque player bytes");
        world.file(COMMANDS, b"opaque command storage");
        world.file("data/other.dat", b"not a target");
        fs::create_dir(world.source.join("empty")).unwrap();
        world
    }
}

fn named(ty: u8, name: &str, payload: Vec<u8>) -> Vec<u8> {
    let mut tag = vec![ty];
    tag.extend(string(name));
    tag.extend(payload);
    tag
}

fn compound(members: &[Vec<u8>]) -> Vec<u8> {
    let mut body: Vec<_> = members.iter().flatten().copied().collect();
    body.push(0);
    body
}

fn list(ty: u8, children: &[Vec<u8>]) -> Vec<u8> {
    let mut body = vec![ty];
    body.extend_from_slice(&i32::try_from(children.len()).unwrap().to_be_bytes());
    for child in children {
        body.extend_from_slice(child);
    }
    body
}

fn string(text: &str) -> Vec<u8> {
    nbt::encoded_string(text).unwrap()
}
fn int(value: i32) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}
fn root(compound: &[u8]) -> Vec<u8> {
    [b"\x0a\0\0".as_slice(), compound].concat()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn anvil(chunks: &[(usize, u8, &[u8])]) -> Vec<u8> {
    let mut out = vec![0; 2 * SECTOR];
    out[SECTOR..].fill(0xD5);
    for &(slot, compression, chunk) in chunks {
        let payload = match compression {
            1 => gzip(chunk),
            2 => {
                let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(chunk).unwrap();
                encoder.finish().unwrap()
            }
            _ => chunk.to_vec(),
        };
        let sector = out.len() / SECTOR;
        let allocated = (5 + payload.len()).div_ceil(SECTOR);
        out[slot * 4..slot * 4 + 4].copy_from_slice(
            &u32::try_from((sector << 8) | allocated)
                .unwrap()
                .to_be_bytes(),
        );
        out.extend_from_slice(&u32::try_from(payload.len() + 1).unwrap().to_be_bytes());
        out.push(compression);
        out.extend_from_slice(&payload);
        out.resize((sector + allocated) * SECTOR, 0xEE);
    }
    out
}

fn payload(data: &[u8], slot: usize) -> (u8, Vec<u8>) {
    use std::io::Read;
    let record = sectors(data, slot);
    let len = u32::from_be_bytes(record[..4].try_into().unwrap()) as usize;
    let mut raw = Vec::new();
    let payload = &record[5..4 + len];
    match record[4] {
        1 => {
            flate2::read::GzDecoder::new(payload)
                .read_to_end(&mut raw)
                .unwrap();
        }
        2 => {
            flate2::read::ZlibDecoder::new(payload)
                .read_to_end(&mut raw)
                .unwrap();
        }
        _ => raw.extend_from_slice(payload),
    }
    (record[4], raw)
}

fn sectors(data: &[u8], slot: usize) -> &[u8] {
    let entry = u32::from_be_bytes(data[slot * 4..slot * 4 + 4].try_into().unwrap());
    let start = (entry >> 8) as usize * SECTOR;
    let end = start + (entry & 255) as usize * SECTOR;
    &data[start..end]
}

fn action() -> Vec<u8> {
    named(
        10,
        "click_event",
        compound(&[
            named(8, "action", string("run_command")),
            named(8, "command", string("/say DO NOT SHARE")),
        ]),
    )
}

fn terrain(exit: &str, turn: &str, west: &str) -> Vec<u8> {
    let sign = compound(&[
        named(8, "id", string("minecraft:sign")),
        named(3, "x", int(3)),
        named(3, "y", int(73)),
        named(3, "z", int(9)),
        named(
            10,
            "front_text",
            compound(&[
                named(
                    9,
                    "messages",
                    list(
                        10,
                        &[
                            // Direct component + modern wrapper + two empty lines.
                            compound(&[
                                action(),
                                named(8, "text", string(exit)),
                                named(
                                    9,
                                    "extra",
                                    list(
                                        10,
                                        &[compound(&[named(
                                            8,
                                            "translate",
                                            string("quest.direction.key"),
                                        )])],
                                    ),
                                ),
                            ]),
                            compound(&[named(8, "", string(turn))]),
                            compound(&[named(8, "", string(""))]),
                            compound(&[named(8, "", string(""))]),
                        ],
                    ),
                ),
                named(
                    9,
                    "filtered_messages",
                    list(8, &[string("Do not send filtered message")]),
                ),
                named(8, "color", string("blue")),
                named(1, "has_glowing_text", vec![1]),
            ]),
        ),
        named(
            10,
            "back_text",
            compound(&[named(
                9,
                "messages",
                list(8, &[string("Back"), string(""), string(""), string("")]),
            )]),
        ),
    ]);
    let hanging = compound(&[
        named(8, "id", string("minecraft:hanging_sign")),
        named(
            10,
            "front_text",
            compound(&[named(
                9,
                "messages",
                list(8, &[string(west), string(""), string(""), string("")]),
            )]),
        ),
    ]);
    let command = compound(&[
        named(8, "id", string("minecraft:command_block")),
        named(8, "Text1", string("Command block fake sign")),
        action(),
    ]);
    root(&compound(&[
        named(3, "DataVersion", int(4325)),
        named(3, "xPos", int(0)),
        named(3, "zPos", int(0)),
        named(
            9,
            "sections",
            list(
                10,
                &[compound(&[named(
                    10,
                    "block_states",
                    compound(&[
                        named(
                            9,
                            "palette",
                            list(
                                10,
                                &[compound(&[named(8, "Name", string("minecraft:blue_wool"))])],
                            ),
                        ),
                        named(
                            12,
                            "data",
                            [int(1), 0x1234_5678_9abc_def0u64.to_be_bytes().to_vec()].concat(),
                        ),
                    ]),
                )])],
            ),
        ),
        named(9, "block_entities", list(10, &[sign, hanging, command])),
    ]))
}

fn legacy(shop: &str, lore: &str, journal: &str) -> Vec<u8> {
    let sign_line = format!(
        r#"{{"extra" : [{{"translate":"sign.original"}}], "clickEvent" : {{"action":"run_command", "value":"/say secret"}}, "text" : "{shop}"}}"#
    );
    let sign = compound(&[
        named(8, "id", string("Sign")),
        named(8, "Text1", string(&sign_line)),
    ]);
    let lectern = compound(&[
        named(8, "id", string("minecraft:lectern")),
        named(3, "Page", int(1)),
        named(
            10,
            "Book",
            compound(&[
                named(8, "id", string("minecraft:written_book")),
                named(
                    10,
                    "tag",
                    compound(&[
                        named(
                            9,
                            "pages",
                            list(
                                8,
                                &[
                                    string(r#"{"text":"Old page"}"#),
                                    string(&format!(r#""{journal}""#)),
                                ],
                            ),
                        ),
                        named(8, "author", string("Private author")),
                    ]),
                ),
            ]),
        ),
    ]);
    let frame = compound(&[
        named(8, "id", string("minecraft:item_frame")),
        named(
            10,
            "Item",
            compound(&[
                named(8, "id", string("minecraft:map")),
                named(
                    10,
                    "tag",
                    compound(&[named(
                        10,
                        "display",
                        compound(&[
                            named(8, "Name", string(r#"{"text":"Treasure Map"}"#)),
                            named(
                                9,
                                "Lore",
                                list(8, &[string(&format!(r#"{{"text":"{lore}"}}"#))]),
                            ),
                        ]),
                    )]),
                ),
            ]),
        ),
    ]);
    root(&compound(&[
        named(3, "DataVersion", int(2586)),
        named(
            10,
            "Level",
            compound(&[
                named(9, "TileEntities", list(10, &[sign, lectern])),
                named(9, "Entities", list(10, &[frame])),
            ]),
        ),
    ]))
}

fn entities(first: &str, compass: &str, keeper: &str) -> Vec<u8> {
    let displayed = compound(&[
        named(8, "id", string("minecraft:item_display")),
        named(
            10,
            "item",
            compound(&[
                named(8, "id", string("minecraft:compass")),
                named(
                    10,
                    "components",
                    compound(&[
                        named(
                            10,
                            "minecraft:custom_name",
                            compound(&[
                                named(8, "text", string(compass)),
                                named(8, "color", string("red")),
                            ]),
                        ),
                        named(
                            9,
                            "minecraft:lore",
                            list(8, &[string("North"), string("South")]),
                        ),
                        named(
                            10,
                            "minecraft:custom_data",
                            compound(&[named(8, "text", string("Item custom data"))]),
                        ),
                    ]),
                ),
            ]),
        ),
    ]);
    let text = compound(&[
        named(8, "id", string("minecraft:text_display")),
        named(
            9,
            "text",
            list(
                10,
                &[
                    compound(&[named(8, "", string(first))]),
                    compound(&[named(8, "text", string(" direction"))]),
                ],
            ),
        ),
        named(8, "CustomName", string(keeper)),
        named(5, "view_range", 0x7fc0_4242u32.to_be_bytes().to_vec()),
    ]);
    let mob = compound(&[
        named(8, "id", string("minecraft:zombie")),
        named(8, "CustomName", string("Lookalike")),
        named(9, "Passengers", list(10, &[displayed, text])),
    ]);
    root(&compound(&[
        named(3, "DataVersion", int(4325)),
        named(9, "Entities", list(10, &[mob])),
    ]))
}

fn untouched() -> Vec<u8> {
    root(&compound(&[named(
        8,
        "text",
        string("Not an actual entity"),
    )]))
}

fn pick(scan: &super::WorldScan, source: &str, text: &str) -> WorldChange {
    let field = scan
        .fields
        .iter()
        .find(|field| field.source == source)
        .unwrap_or_else(|| panic!("missing {source}"));
    WorldChange {
        id: field.id.clone(),
        text: text.into(),
    }
}

#[test]
fn scoped_scan_and_byte_exact_world_copy() {
    let world = World::sample();
    let reviewed = scan(&world.source).unwrap();
    assert_eq!((reviewed.regions, reviewed.chunks), (4, 8));
    let mut found: Vec<_> = reviewed
        .fields
        .iter()
        .map(|field| field.source.as_str())
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            " direction",
            "Back",
            "Compass",
            "Exit",
            "First",
            "Journal",
            "Keeper",
            "North",
            "Old page",
            "Rare",
            "Shop",
            "South",
            "Treasure Map",
            "Turn",
            "West"
        ]
    );
    assert_eq!(
        reviewed
            .unsupported
            .iter()
            .map(|c| (c.compression, c.external, c.count))
            .collect::<Vec<_>>(),
        [(2, true, 1), (4, false, 1)]
    );
    let terrain_before = fs::read(world.source.join(TERRAIN)).unwrap();
    let old_before = fs::read(world.source.join(OLD)).unwrap();
    let entity_before = fs::read(world.source.join(ENTITY)).unwrap();
    let copy = copy_reviewed(
        &world.source,
        &reviewed.digest,
        &world.output,
        &[
            pick(&reviewed, "Exit", "출구"),
            pick(&reviewed, "West", "서쪽"),
            pick(&reviewed, "Shop", "상"),
            pick(&reviewed, "Rare", "희귀"),
            pick(&reviewed, "Journal", "일지"),
            pick(&reviewed, "First", "첫 번째"),
            pick(&reviewed, "Compass", "나침반"),
            pick(&reviewed, "Keeper", "관리인"),
        ],
    )
    .unwrap();
    assert_eq!(copy, world.output.canonicalize().unwrap().join("demo-moru"));
    let terrain_after = fs::read(copy.join(TERRAIN)).unwrap();
    let old_after = fs::read(copy.join(OLD)).unwrap();
    let entity_after = fs::read(copy.join(ENTITY)).unwrap();
    assert_eq!(
        payload(&terrain_after, 0),
        (3, terrain("출구", "Turn", "서쪽"))
    );
    assert_eq!(payload(&old_after, 0), (1, legacy("상", "희귀", "일지")));
    assert_eq!(
        payload(&entity_after, 0),
        (2, entities("첫 번째", "나침반", "관리인"))
    );
    assert_eq!(sectors(&entity_before, 1000), sectors(&entity_after, 1000));
    for slot in 1..=3 {
        assert_eq!(
            sectors(&terrain_before, slot),
            sectors(&terrain_after, slot)
        );
    }
    assert_eq!(&terrain_before[..2 * SECTOR], &terrain_after[..2 * SECTOR]);
    assert_eq!(
        terrain_before,
        fs::read(world.source.join(TERRAIN)).unwrap()
    );
    assert_eq!(old_before, fs::read(world.source.join(OLD)).unwrap());
    assert_eq!(entity_before, fs::read(world.source.join(ENTITY)).unwrap());
    for path in [
        PLAYER,
        COMMANDS,
        EXTERNAL,
        UNCHANGED,
        "level.dat",
        "session.lock",
        "data/other.dat",
    ] {
        assert_eq!(
            fs::read(world.source.join(path)).unwrap(),
            fs::read(copy.join(path)).unwrap()
        );
    }
    assert!(copy.join("empty").is_dir());
}

#[test]
fn direct_book_pages_keep_filtering_and_segmentation() {
    let world = World::new();
    fn book(first: &str, second: &str) -> Vec<u8> {
        let block = compound(&[
            named(8, "id", string("minecraft:lectern")),
            named(3, "Page", int(1)),
            named(
                10,
                "Book",
                compound(&[
                    named(8, "id", string("minecraft:written_book")),
                    named(
                        10,
                        "components",
                        compound(&[named(
                            10,
                            "minecraft:written_book_content",
                            compound(&[
                                named(
                                    9,
                                    "pages",
                                    list(
                                        10,
                                        &[
                                            compound(&[
                                                named(8, "filtered", string("Filtered value")),
                                                named(
                                                    10,
                                                    "raw",
                                                    compound(&[
                                                        action(),
                                                        named(8, "text", string(first)),
                                                    ]),
                                                ),
                                            ]),
                                            compound(&[named(8, "", string(second))]),
                                        ],
                                    ),
                                ),
                                named(8, "title", string("Do not translate title")),
                                named(8, "author", string("Do not translate author")),
                            ]),
                        )]),
                    ),
                ]),
            ),
        ]);
        root(&compound(&[named(9, "block_entities", list(10, &[block]))]))
    }
    world.file(
        TERRAIN,
        &anvil(&[(0, 2, &book("Open page", "Another page"))]),
    );
    let reviewed = scan(&world.source).unwrap();
    assert_eq!(
        reviewed
            .fields
            .iter()
            .map(|field| (field.kind, field.part, field.source.as_str()))
            .collect::<Vec<_>>(),
        [
            (FieldKind::BookPage, Some(1), "Open page"),
            (FieldKind::BookPage, Some(2), "Another page"),
        ]
    );
    let out = copy_reviewed(
        &world.source,
        &reviewed.digest,
        &world.output,
        &[pick(&reviewed, "Open page", "첫째 쪽\n열기")],
    )
    .unwrap();
    assert_eq!(
        payload(&fs::read(out.join(TERRAIN)).unwrap(), 0),
        (2, book("첫째 쪽\n열기", "Another page"))
    );
}

#[test]
fn stale_unreviewed_unsafe_or_overlong_changes_are_not_published() {
    let world = World::sample();
    let reviewed = scan(&world.source).unwrap();
    let safe = || pick(&reviewed, "Turn", "돌기");
    let reject = |digest, parent: &Path, changes: &[WorldChange], code: &str| {
        assert!(
            copy_reviewed(&world.source, digest, parent, changes)
                .unwrap_err()
                .starts_with(code)
        );
        assert!(fs::read_dir(&world.output).unwrap().next().is_none());
    };
    reject("wrong digest", &world.output, &[safe()], "world-changed:");
    reject(
        &reviewed.digest,
        &world.source,
        &[safe()],
        "world-destination:",
    );
    reject(
        &reviewed.digest,
        &world.output,
        &[safe(), safe()],
        "world-changed:",
    );
    reject(
        &reviewed.digest,
        &world.output,
        &[WorldChange {
            id: "../../unreviewed#0:0:0".into(),
            text: "No".into(),
        }],
        "world-changed:",
    );
    reject(
        &reviewed.digest,
        &world.output,
        &[pick(&reviewed, "West", "Too wide for the hanging sign")],
        "world-text:",
    );
    reject(
        &reviewed.digest,
        &world.output,
        &[pick(&reviewed, "Turn", "Two\nlines")],
        "world-text:",
    );
    reject(
        &reviewed.digest,
        &world.output,
        &[pick(&reviewed, "Journal", &"1234567890".repeat(60))],
        "world-text:",
    );
    fs::write(world.source.join(PLAYER), b"opaque player data!").unwrap();
    assert!(
        verify(&world.source, &reviewed.digest)
            .unwrap_err()
            .starts_with("world-changed:")
    );
    reject(&reviewed.digest, &world.output, &[safe()], "world-changed:");
}

#[test]
fn existing_destination_is_never_replaced() {
    let world = World::sample();
    let reviewed = scan(&world.source).unwrap();
    let existing = world.output.join("demo-moru");
    fs::create_dir(&existing).unwrap();
    assert!(
        copy_reviewed(
            &world.source,
            &reviewed.digest,
            &world.output,
            &[pick(&reviewed, "Turn", "돌기")]
        )
        .unwrap_err()
        .starts_with("world-destination:")
    );
    assert!(existing.is_dir());
    let scratch = tempfile::tempdir_in(&world.output).unwrap();
    assert!(crate::output::publish_new_directory(scratch.path(), &existing).is_err());
    assert!(existing.is_dir() && scratch.path().is_dir());
}

#[test]
fn chunk_growth_updates_only_its_own_location() {
    let world = World::new();
    fn large(padding: usize, text: &str) -> Vec<u8> {
        root(&compound(&[
            named(
                7,
                "raw",
                [int(padding.try_into().unwrap()), vec![0xBA; padding]].concat(),
            ),
            named(
                9,
                "Entities",
                list(
                    10,
                    &[compound(&[
                        named(8, "id", string("minecraft:text_display")),
                        named(8, "text", string(text)),
                    ])],
                ),
            ),
        ]))
    }
    let padding = SECTOR - 6 - large(0, "Start").len();
    let before = anvil(&[(0, 3, &large(padding, "Start")), (5, 1, &untouched())]);
    world.file(ENTITY, &before);
    let reviewed = scan(&world.source).unwrap();
    let out = copy_reviewed(
        &world.source,
        &reviewed.digest,
        &world.output,
        &[pick(&reviewed, "Start", "Translation grows")],
    )
    .unwrap();
    let after = fs::read(out.join(ENTITY)).unwrap();
    assert_ne!(&before[..4], &after[..4]);
    assert_eq!(&before[4..], &after[4..before.len()]);
    assert_eq!(payload(&after, 0), (3, large(padding, "Translation grows")));
}

#[test]
fn requires_java_level_and_rejects_old_session_lock() {
    let world = World::new();
    world.file("session.lock", &1u64.to_be_bytes());
    assert!(
        scan(&world.source)
            .unwrap_err()
            .starts_with("world-lock-format:")
    );
    world.file("session.lock", "☃".as_bytes());
    world.file("level.dat", b"not a Java level file");
    assert!(
        scan(&world.source)
            .unwrap_err()
            .starts_with("world-invalid:")
    );
    assert!(Tag::root(&[0x0a, 0, 0, 9, 0, 0, 0, 0, 0, 0, 1, 0]).is_err());
}

#[test]
fn detached_backup_does_not_gain_a_lock_and_detects_one_appearing() {
    let world = World::sample();
    let lock = world.source.join("session.lock");
    fs::remove_file(&lock).unwrap();
    let reviewed = scan(&world.source).unwrap();
    verify(&world.source, &reviewed.digest).unwrap();
    let copy = copy_reviewed(
        &world.source,
        &reviewed.digest,
        &world.output,
        &[pick(&reviewed, "Turn", "돌기")],
    )
    .unwrap();
    assert!(!lock.exists() && !copy.join("session.lock").exists());
    let snapshot = snapshot::Snapshot::open(&world.source).unwrap();
    fs::write(lock, "☃").unwrap();
    assert!(
        snapshot
            .verify_inventory()
            .unwrap_err()
            .starts_with("world-changed:")
    );
}

#[cfg(unix)]
#[test]
fn symlink_is_not_copied_or_followed() {
    let world = World::new();
    std::os::unix::fs::symlink(&world.output, world.source.join("alias")).unwrap();
    assert!(scan(&world.source).unwrap_err().contains("Symbolic links"));
}

// A real separate process is necessary: POSIX F_SETLK is scoped per process.
#[cfg(unix)]
#[test]
fn java_lock_child() {
    use std::io::Read;
    let Some(path) = std::env::var_os("MORU_TEST_WORLD_LOCK") else {
        return;
    };
    let lock = fs::File::options()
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
fn active_java_lock_blocks_scan_copy_and_model_rescan() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    let world = World::sample();
    let reviewed = scan(&world.source).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "world::tests::java_lock_child", "--nocapture"])
        .env("MORU_TEST_WORLD_LOCK", world.source.join("session.lock"))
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
    assert!(scan(&world.source).unwrap_err().starts_with("world-open:"));
    assert!(
        verify(&world.source, &reviewed.digest)
            .unwrap_err()
            .starts_with("world-open:")
    );
    assert!(
        copy_reviewed(
            &world.source,
            &reviewed.digest,
            &world.output,
            &[pick(&reviewed, "Turn", "돌기")]
        )
        .unwrap_err()
        .starts_with("world-open:")
    );
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    assert!(fs::read_dir(&world.output).unwrap().next().is_none());
}
