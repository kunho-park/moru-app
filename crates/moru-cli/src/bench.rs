//! `moru bench make-pack`: a synthetic modpack shaped like a real one —
//! jars full of class files, textures and models with a few lang files of
//! very different sizes, zipped and loose resource packs, KubeJS and FTB
//! Quests — so scan timings can be compared on the same bytes. The same
//! arguments always produce the same files.

mod map;

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use clap::Subcommand;
use moru_core::archive::{NewMember, write_zip};

#[derive(Subcommand)]
pub enum BenchCommand {
    /// Write a deterministic synthetic modpack into an empty folder.
    MakePack {
        dir: std::path::PathBuf,
        /// How many mod jars.
        #[arg(long, default_value_t = 300)]
        jars: usize,
    },
    /// Write a deterministic synthetic map into an empty folder.
    MakeMap {
        dir: std::path::PathBuf,
        /// How many region files.
        #[arg(long, default_value_t = 200)]
        regions: usize,
        /// How many chunks each has, 1024 at most.
        #[arg(long, default_value_t = 1024, value_parser = clap::value_parser!(u64).range(1..=1024))]
        chunks: u64,
    },
}

/// SplitMix64: small, fast, and the same sequence on every machine.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn range(&mut self, low: usize, high: usize) -> usize {
        low + self.below(high - low)
    }

    /// Skewed towards `low`: most mods are small, a few are huge.
    fn skewed(&mut self, low: usize, high: usize) -> usize {
        let a = self.range(low, high);
        let b = self.range(low, high);
        let c = self.range(low, high);
        a.min(b).min(c)
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const WORDS: &[&str] = &[
    "copper", "arcane", "stone", "wand", "crystal", "ancient", "golden", "iron", "frost", "ember",
    "shadow", "storm", "block", "ingot", "dust", "gear", "engine", "pipe", "tank", "seed",
    "flower", "tree", "sapling", "altar", "rune", "scroll", "potion", "sword", "bow", "armor",
    "helmet", "boots", "chest", "furnace", "press", "mixer", "conveyor", "drill",
];

/// Bytecode-like bytes: compresses about as well as real class files.
fn class_bytes(rng: &mut Rng, size: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(size);
    data.extend_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 61]);
    while data.len() < size {
        if rng.below(3) == 0 {
            let word = rng.pick(WORDS);
            data.extend_from_slice(word.as_bytes());
            data.push(b'/');
        } else {
            data.push((rng.next() & 0x3F) as u8);
        }
    }
    data.truncate(size);
    data
}

/// PNG-like bytes: barely compressible, like real textures.
fn texture_bytes(rng: &mut Rng, size: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(size);
    data.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    while data.len() < size {
        data.extend_from_slice(&rng.next().to_le_bytes());
    }
    data.truncate(size);
    data
}

fn phrase(rng: &mut Rng, words: usize) -> String {
    let mut out: Vec<String> = (0..words)
        .map(|_| {
            let word = rng.pick(WORDS);
            let mut chars = word.chars();
            let first = chars.next().unwrap().to_ascii_uppercase();
            format!("{first}{}", chars.as_str())
        })
        .collect();
    match rng.below(12) {
        0 => out.push("%s".to_owned()),
        1 => out.insert(0, "§a".to_owned()),
        2 => out.push("(%d)".to_owned()),
        _ => {}
    }
    out.join(" ")
}

fn lang_json(rng: &mut Rng, namespace: &str, entries: usize) -> String {
    let mut lines = Vec::with_capacity(entries);
    for index in 0..entries {
        let kind = rng.pick(&["item", "block", "tooltip", "gui", "advancement"]);
        let words = rng.range(1, 9);
        let value = phrase(rng, words).replace('"', "'");
        lines.push(format!(
            "  \"{kind}.{namespace}.entry_{index}\": \"{value}\""
        ));
    }
    format!("{{\n{}\n}}\n", lines.join(",\n"))
}

fn lang_legacy(rng: &mut Rng, namespace: &str, entries: usize) -> String {
    (0..entries)
        .map(|index| {
            let words = rng.range(1, 6);
            format!(
                "item.{namespace}.entry_{index}.name={}\n",
                phrase(rng, words)
            )
        })
        .collect()
}

struct Member {
    name: String,
    data: Vec<u8>,
}

fn member(name: String, data: impl Into<Vec<u8>>) -> Member {
    Member {
        name,
        data: data.into(),
    }
}

fn write_archive(path: &Path, members: &[Member]) -> Result<u64, String> {
    let new: Vec<NewMember<'_>> = members
        .iter()
        .map(|m| NewMember {
            name: &m.name,
            data: &m.data,
            deflate: true,
        })
        .collect();
    let bytes = write_zip(&new).map_err(|error| format!("{}: {error}", path.display()))?;
    write_file(path, &bytes)?;
    Ok(bytes.len() as u64)
}

fn write_file(path: &Path, data: impl AsRef<[u8]>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    fs::write(path, data).map_err(|error| format!("{}: {error}", path.display()))
}

fn mod_jar(index: usize) -> (String, Vec<Member>) {
    let mut rng = Rng::new(0x6D6F_7275 ^ (index as u64).wrapping_mul(0x1000_0001));
    let namespace = format!("{}{}{index:03}", rng.pick(WORDS), rng.pick(WORDS));
    let loader = rng.pick(&["forge", "neoforge", "fabric"]);
    let jar_name = format!(
        "{namespace}-1.20.1-{loader}-{}.{}.jar",
        rng.below(9),
        rng.below(20)
    );
    let mut members = Vec::new();
    members.push(match loader {
        "fabric" => member(
            "fabric.mod.json".to_owned(),
            format!(r#"{{"schemaVersion": 1, "id": "{namespace}", "version": "1.0.0"}}"#),
        ),
        _ => member(
            "META-INF/mods.toml".to_owned(),
            format!("modLoader=\"javafml\"\n[[mods]]\nmodId=\"{namespace}\"\nversion=\"1.0.0\"\n"),
        ),
    });
    for class in 0..rng.skewed(30, 1600) {
        let size = rng.skewed(300, 16_000);
        members.push(member(
            format!("com/example/{namespace}/p{}/C{class}.class", class % 17),
            class_bytes(&mut rng, size),
        ));
    }
    for texture in 0..rng.skewed(10, 900) {
        let size = rng.skewed(150, 9_000);
        let kind = rng.pick(&["item", "block", "entity", "gui"]);
        members.push(member(
            format!("assets/{namespace}/textures/{kind}/t{texture}.png"),
            texture_bytes(&mut rng, size),
        ));
    }
    for model in 0..rng.skewed(10, 700) {
        let kind = rng.pick(&["item", "block"]);
        members.push(member(
            format!("assets/{namespace}/models/{kind}/m{model}.json"),
            format!(
                r#"{{"parent": "minecraft:{kind}/generated", "textures": {{"layer0": "{namespace}:{kind}/t{model}"}}}}"#
            ),
        ));
    }
    for recipe in 0..rng.skewed(5, 500) {
        members.push(member(
            format!("data/{namespace}/recipes/r{recipe}.json"),
            format!(r#"{{"type": "minecraft:crafting_shaped", "result": {{"item": "{namespace}:x{recipe}"}}}}"#),
        ));
    }
    let entries = rng.skewed(5, 4000);
    if rng.below(20) == 0 {
        members.push(member(
            format!("assets/{namespace}/lang/en_US.lang"),
            lang_legacy(&mut rng, &namespace, entries),
        ));
    } else {
        members.push(member(
            format!("assets/{namespace}/lang/en_us.json"),
            lang_json(&mut rng, &namespace, entries),
        ));
        for other in ["de_de", "zh_cn", "ru_ru", "ja_jp", "ko_kr"] {
            if rng.below(3) == 0 {
                let partial = rng.range(1, entries + 1);
                members.push(member(
                    format!("assets/{namespace}/lang/{other}.json"),
                    lang_json(&mut rng, &namespace, partial),
                ));
            }
        }
    }
    if rng.below(30) == 0 {
        for page in 0..rng.range(5, 40) {
            members.push(member(
                format!("data/{namespace}/patchouli_books/guide/en_us/entries/p{page}.json"),
                format!(
                    r#"{{"name": "{}", "pages": [{{"type": "text", "text": "{}"}}]}}"#,
                    phrase(&mut rng, 3),
                    phrase(&mut rng, 30)
                ),
            ));
        }
    }
    (jar_name, members)
}

fn empty(dir: &Path) -> Result<(), String> {
    if dir.exists()
        && fs::read_dir(dir)
            .map_err(|error| format!("{}: {error}", dir.display()))?
            .next()
            .is_some()
    {
        return Err(format!("{} is not empty", dir.display()));
    }
    Ok(())
}

fn make_pack(dir: &Path, jars: usize) -> Result<ExitCode, String> {
    empty(dir)?;
    let mut total = 0u64;
    let mut namespaces = Vec::new();
    for index in 0..jars {
        let (jar_name, members) = mod_jar(index);
        namespaces.push(jar_name.split('-').next().unwrap_or_default().to_owned());
        total += write_archive(&dir.join("mods").join(jar_name), &members)?;
    }

    let mut rng = Rng::new(0x7061_636B);
    for pack in 0..3 {
        let mut members = vec![member(
            "pack.mcmeta".to_owned(),
            r#"{"pack": {"pack_format": 15, "description": "textures"}}"#,
        )];
        for texture in 0..rng.range(200, 1500) {
            let size = rng.skewed(150, 9_000);
            members.push(member(
                format!("assets/minecraft/textures/block/p{pack}_{texture}.png"),
                texture_bytes(&mut rng, size),
            ));
        }
        for namespace in namespaces.iter().take(5 + pack * 3) {
            members.push(member(
                format!("assets/{namespace}/lang/en_us.json"),
                lang_json(&mut rng, namespace, 20),
            ));
        }
        total += write_archive(&dir.join(format!("resourcepacks/Pack{pack}.zip")), &members)?;
    }
    let loose = dir.join("resourcepacks/LoosePack");
    write_file(
        &loose.join("pack.mcmeta"),
        r#"{"pack": {"pack_format": 15, "description": "loose"}}"#,
    )?;
    write_file(
        &loose.join("assets/minecraft/lang/en_us.json"),
        lang_json(&mut rng, "minecraft", 300),
    )?;
    write_file(
        &dir.join("options.txt"),
        "version:3465\nresourcePacks:[\"vanilla\",\"file/Pack1.zip\",\"file/LoosePack\"]\nlang:en_us\n",
    )?;

    write_file(
        &dir.join("kubejs/assets/kubejs/lang/en_us.json"),
        lang_json(&mut rng, "kubejs", 400),
    )?;
    for script in 0..25 {
        write_file(
            &dir.join(format!("kubejs/server_scripts/s{script}.js")),
            format!(
                "ServerEvents.recipes(event => {{\n  event.shaped('kubejs:x{script}', ['AAA'], {{A: 'minecraft:stone'}})\n}})\n// {}\n",
                phrase(&mut rng, 12)
            ),
        )?;
    }
    write_file(
        &dir.join("kubejs/startup_scripts/items.js"),
        "StartupEvents.registry('item', event => {\n  event.create('gem').displayName('Shiny Gem')\n})\n",
    )?;
    for chapter in 0..40 {
        let quests: String = (0..rng.range(5, 40))
            .map(|quest| {
                format!(
                    "\t\t{{ id: \"{chapter:02X}{quest:02X}\" title: \"{}\" description: [\"{}\"] }}\n",
                    phrase(&mut rng, 3),
                    phrase(&mut rng, 20)
                )
            })
            .collect();
        write_file(
            &dir.join(format!(
                "config/ftbquests/quests/chapters/chapter_{chapter}.snbt"
            )),
            format!("{{\n\tid: \"{chapter:016X}\"\n\tquests: [\n{quests}\t]\n}}\n"),
        )?;
    }
    for config in 0..60 {
        write_file(
            &dir.join(format!("config/mod{config}-common.toml")),
            format!("[general]\nenabled = true\nlimit = {config}\n"),
        )?;
    }
    println!(
        "wrote {} jars, 3 resource-pack zips, KubeJS and FTB Quests to {} ({:.1} MiB of archives)",
        jars,
        dir.display(),
        total as f64 / (1024.0 * 1024.0)
    );
    Ok(ExitCode::SUCCESS)
}

pub fn run(command: BenchCommand) -> Result<ExitCode, String> {
    match command {
        BenchCommand::MakePack { dir, jars } => make_pack(&dir, jars),
        BenchCommand::MakeMap {
            dir,
            regions,
            chunks,
        } => map::make(&dir, regions, chunks as usize),
    }
}
