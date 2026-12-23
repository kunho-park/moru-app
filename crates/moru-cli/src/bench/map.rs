//! `moru bench make-map`: a synthetic 1.20.1 world the size of a big
//! adventure map — full region files whose chunks weigh and compress like
//! terrain, with signs, books, named items and entities, command blocks and
//! a data pack in them — so map scans and copies can be timed on the same
//! bytes.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};
use serde_json::json;

use super::{Rng, phrase, write_file};

const DATA_VERSION: i32 = 3465;
const SECTOR: usize = 4096;

const BYTE: u8 = 1;
const INT: u8 = 3;
const LONG: u8 = 4;
const DOUBLE: u8 = 6;
const BYTES: u8 = 7;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;
const LONGS: u8 = 12;

/// NBT written front to back.
struct Nbt(Vec<u8>);

impl Nbt {
    fn root(fill: impl FnOnce(&mut Nbt)) -> Vec<u8> {
        let mut nbt = Nbt(vec![COMPOUND, 0, 0]);
        fill(&mut nbt);
        nbt.0.push(0);
        nbt.0
    }

    fn text(&mut self, text: &str) {
        let length = u16::try_from(text.len()).expect("a short string");
        self.0.extend(length.to_be_bytes());
        self.0.extend(text.as_bytes());
    }

    fn named(&mut self, ty: u8, name: &str) {
        self.0.push(ty);
        self.text(name);
    }

    fn count(&mut self, count: usize) {
        self.0.extend((count as i32).to_be_bytes());
    }

    fn byte(&mut self, name: &str, value: u8) {
        self.named(BYTE, name);
        self.0.push(value);
    }

    fn int(&mut self, name: &str, value: i32) {
        self.named(INT, name);
        self.0.extend(value.to_be_bytes());
    }

    fn long(&mut self, name: &str, value: i64) {
        self.named(LONG, name);
        self.0.extend(value.to_be_bytes());
    }

    fn string(&mut self, name: &str, value: &str) {
        self.named(STRING, name);
        self.text(value);
    }

    fn bytes(&mut self, name: &str, value: &[u8]) {
        self.named(BYTES, name);
        self.count(value.len());
        self.0.extend(value);
    }

    fn longs(&mut self, name: &str, value: impl ExactSizeIterator<Item = u64>) {
        self.named(LONGS, name);
        self.count(value.len());
        for long in value {
            self.0.extend(long.to_be_bytes());
        }
    }

    fn compound(&mut self, name: &str, fill: impl FnOnce(&mut Nbt)) {
        self.named(COMPOUND, name);
        fill(self);
        self.0.push(0);
    }

    /// A list of `count` compounds.
    fn list(&mut self, name: &str, count: usize, mut item: impl FnMut(&mut Nbt, usize)) {
        self.named(LIST, name);
        self.0.push(if count == 0 { 0 } else { COMPOUND });
        self.count(count);
        for index in 0..count {
            item(self, index);
            self.0.push(0);
        }
    }

    fn strings(&mut self, name: &str, values: &[String]) {
        self.named(LIST, name);
        self.0.push(STRING);
        self.count(values.len());
        for value in values {
            self.text(value);
        }
    }
}

fn component(text: &str) -> String {
    json!({ "text": text }).to_string()
}

#[derive(Clone, Copy)]
enum Thing {
    Sign,
    Chest,
    Command,
    Lectern,
}

/// Twelve sections of stone, dirt and air with light, about 60 KiB of NBT.
fn terrain(nbt: &mut Nbt, rng: &mut Rng) {
    const PALETTE: [&str; 6] = ["stone", "deepslate", "dirt", "gravel", "water", "air"];
    nbt.list("sections", 12, |nbt, index| {
        nbt.byte("Y", (index as i8 - 4) as u8);
        nbt.compound("block_states", |nbt| {
            nbt.list("palette", PALETTE.len(), |nbt, block| {
                nbt.string("Name", &format!("minecraft:{}", PALETTE[block]));
            });
            let common = 0x1111_1111_1111_1111 * (index as u64 % 6);
            nbt.longs(
                "data",
                (0..256).map(|_| match rng.below(4) {
                    0 => common ^ (0x7 << (4 * rng.below(16))),
                    _ => common,
                }),
            );
        });
        nbt.compound("biomes", |nbt| {
            nbt.strings("palette", &["minecraft:plains".to_owned()]);
        });
        let lit = if index < 6 { 0x00 } else { 0xFF };
        nbt.bytes("BlockLight", &[0; 2048]);
        nbt.bytes("SkyLight", &[lit; 2048]);
    });
    nbt.compound("Heightmaps", |nbt| {
        for name in ["MOTION_BLOCKING", "WORLD_SURFACE"] {
            let height = rng.next();
            nbt.longs(name, (0..37).map(|_| height));
        }
    });
}

fn block_entity(nbt: &mut Nbt, rng: &mut Rng, thing: Thing, at: [i32; 3]) {
    for (name, value) in ["x", "y", "z"].into_iter().zip(at) {
        nbt.int(name, value);
    }
    match thing {
        Thing::Sign => {
            nbt.string("id", "minecraft:sign");
            for side in ["front_text", "back_text"] {
                nbt.compound(side, |nbt| {
                    let lines: Vec<String> = (0..4)
                        .map(|line| {
                            let words = if side == "front_text" && line < 3 {
                                2
                            } else {
                                0
                            };
                            component(&phrase(rng, words))
                        })
                        .collect();
                    nbt.strings("messages", &lines);
                    nbt.string("color", "black");
                });
            }
        }
        Thing::Chest => {
            nbt.string("id", "minecraft:chest");
            nbt.string("CustomName", &component(&phrase(rng, 2)));
            nbt.list("Items", 9, |nbt, slot| {
                nbt.byte("Slot", slot as u8);
                nbt.string("id", "minecraft:paper");
                nbt.byte("Count", 1);
                if slot % 3 == 0 {
                    nbt.compound("tag", |nbt| {
                        nbt.compound("display", |nbt| {
                            nbt.string("Name", &component(&phrase(rng, 2)));
                            let lore = [component(&phrase(rng, 5)), component(&phrase(rng, 4))];
                            nbt.strings("Lore", &lore);
                        });
                    });
                }
            });
        }
        Thing::Command => {
            nbt.string("id", "minecraft:command_block");
            let message = json!([
                { "text": "<Guide> ", "color": "gold" },
                { "text": phrase(rng, 8) },
            ]);
            nbt.string(
                "Command",
                &format!("execute as @a[distance=..8] run tellraw @s {message}"),
            );
            nbt.byte("auto", 0);
        }
        Thing::Lectern => {
            nbt.string("id", "minecraft:lectern");
            nbt.compound("Book", |nbt| {
                nbt.string("id", "minecraft:written_book");
                nbt.byte("Count", 1);
                nbt.compound("tag", |nbt| {
                    nbt.string(
                        "title",
                        &phrase(rng, 2).chars().take(32).collect::<String>(),
                    );
                    nbt.string("author", "Mapmaker");
                    let pages: Vec<String> = (0..6).map(|_| component(&phrase(rng, 24))).collect();
                    nbt.strings("pages", &pages);
                });
            });
        }
    }
}

fn chunk(rng: &mut Rng, x: i32, z: i32) -> Vec<u8> {
    let mut things = Vec::new();
    for (thing, one_in) in [
        (Thing::Sign, 4),
        (Thing::Chest, 40),
        (Thing::Command, 60),
        (Thing::Lectern, 200),
    ] {
        if rng.below(one_in) == 0 {
            things.push(thing);
        }
    }
    Nbt::root(|nbt| {
        nbt.int("DataVersion", DATA_VERSION);
        nbt.int("xPos", x);
        nbt.int("yPos", -4);
        nbt.int("zPos", z);
        nbt.string("Status", "minecraft:full");
        terrain(nbt, rng);
        nbt.list("block_entities", things.len(), |nbt, index| {
            let at = [x * 16 + index as i32, 64, z * 16 + rng.below(16) as i32];
            block_entity(nbt, rng, things[index], at);
        });
    })
}

fn entities(rng: &mut Rng, x: i32, z: i32) -> Vec<u8> {
    Nbt::root(|nbt| {
        nbt.int("DataVersion", DATA_VERSION);
        nbt.list("Entities", 2, |nbt, index| {
            nbt.named(LIST, "Pos");
            nbt.0.push(DOUBLE);
            nbt.count(3);
            for at in [f64::from(x * 16), 64.0, f64::from(z * 16)] {
                nbt.0.extend(at.to_be_bytes());
            }
            if index == 0 {
                nbt.string("id", "minecraft:villager");
                nbt.string("CustomName", &component(&phrase(rng, 1)));
            } else {
                nbt.string("id", "minecraft:text_display");
                nbt.string("text", &component(&phrase(rng, 7)));
            }
        });
    })
}

/// A region file of `chunks` chunks, as the game lays them out.
fn region(chunks: usize, mut chunk: impl FnMut(i32, i32) -> Vec<u8>) -> Result<Vec<u8>, String> {
    let mut file = vec![0; 2 * SECTOR];
    for index in 0..chunks {
        let nbt = chunk(index as i32 % 32, index as i32 / 32);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&nbt).map_err(|error| error.to_string())?;
        let data = encoder.finish().map_err(|error| error.to_string())?;
        let first = file.len() / SECTOR;
        file.extend((data.len() as u32 + 1).to_be_bytes());
        file.push(2);
        file.extend(&data);
        file.resize(file.len().next_multiple_of(SECTOR), 0);
        let sectors = file.len() / SECTOR - first;
        let location = (first as u32) << 8 | sectors as u32;
        file[index * 4..index * 4 + 4].copy_from_slice(&location.to_be_bytes());
        file[SECTOR + index * 4..][..4].copy_from_slice(&1_700_000_000_u32.to_be_bytes());
    }
    Ok(file)
}

pub fn make(dir: &Path, regions: usize, chunks: usize) -> Result<ExitCode, String> {
    super::empty(dir)?;
    let side = regions.isqrt().max(1);
    let total = AtomicU64::new(0);
    let next = AtomicUsize::new(0);
    let write = || -> Result<(), String> {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= regions {
                return Ok(());
            }
            let (x, z) = ((index % side) as i32, (index / side) as i32);
            let mut rng = Rng::new(0x006D_6170 ^ (index as u64).wrapping_mul(0x1000_0001));
            let terrain = region(chunks, |cx, cz| chunk(&mut rng, x * 32 + cx, z * 32 + cz))?;
            let people = region(chunks.min(16), |cx, cz| {
                entities(&mut rng, x * 32 + cx, z * 32 + cz)
            })?;
            for (folder, bytes) in [("region", terrain), ("entities", people)] {
                total.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                write_file(&dir.join(format!("{folder}/r.{x}.{z}.mca")), bytes)?;
            }
        }
    };
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..workers.min(regions))
            .map(|_| scope.spawn(write))
            .collect();
        workers
            .into_iter()
            .try_for_each(|worker| worker.join().expect("a region worker"))
    })?;

    let level = Nbt::root(|nbt| {
        nbt.compound("Data", |nbt| {
            nbt.int("DataVersion", DATA_VERSION);
            nbt.int("version", 19133);
            nbt.string("LevelName", "Benchmark Map");
            nbt.long("LastPlayed", 1_700_000_000_000);
            nbt.compound("Version", |nbt| {
                nbt.int("Id", DATA_VERSION);
                nbt.string("Name", "1.20.1");
            });
        });
    });
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&level)
        .map_err(|error| error.to_string())?;
    let level = encoder.finish().map_err(|error| error.to_string())?;
    write_file(&dir.join("level.dat"), level)?;
    write_file(&dir.join("session.lock"), "☃")?;

    let mut rng = Rng::new(0x7061_636B);
    let pack = dir.join("datapacks/story");
    write_file(
        &pack.join("pack.mcmeta"),
        r#"{"pack": {"pack_format": 15, "description": "Story"}}"#,
    )?;
    for scene in 0..300 {
        let lines: String = (0..12)
            .map(|line| match line % 3 {
                0 => format!("scoreboard players set #scene story {scene}\n"),
                1 => format!("tellraw @a {}\n", json!({ "text": phrase(&mut rng, 9) })),
                _ => format!(
                    "title @a actionbar {}\n",
                    json!({ "text": phrase(&mut rng, 4) })
                ),
            })
            .collect();
        write_file(
            &pack.join(format!("data/story/functions/scene_{scene}.mcfunction")),
            lines,
        )?;
    }
    println!(
        "wrote {regions} regions of {chunks} chunks to {} ({:.1} MiB)",
        dir.display(),
        total.into_inner() as f64 / (1024.0 * 1024.0)
    );
    Ok(ExitCode::SUCCESS)
}
