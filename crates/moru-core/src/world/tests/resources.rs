//! What a world's own resource pack says, and draws.

use super::*;
use crate::scanner::Scanner;
use crate::world::{MapSource, MapWay};

const TEXTS: &str = "assets/minecraft/texts";

fn members(pack: Vec<u8>) -> BTreeMap<String, Vec<u8>> {
    let files = crate::archive::Archive::from_bytes(pack)
        .unwrap()
        .files()
        .unwrap();
    files
        .into_iter()
        .map(|(name, _, bytes)| (name, bytes))
        .collect()
}

#[test]
fn a_maps_ending_and_its_other_files_of_text_are_translated_in_its_pack() {
    let world = small(3465, "1.20.1", "", "say hi");
    let mcmeta = r#"{"pack": {"pack_format": 15, "description": ["Old ", {"text": "Castle", "color": "gold"}]}}"#;
    let ending = "§3So you came back, PLAYERNAME.\r\n\r\n§2The gate is open.\r\n";
    let splashes = "Mind the moat!\nMade in Sweden!\nAwesome!\n";
    let credits = r#"[{"section": "Mojang Studios", "titles": [{"title": "Studio Head", "names": ["A. B."]}]},
        {"section": "Castle Crew", "disciplines": [{"discipline": "", "titles": [{"title": "Stone Masons", "names": ["Ann Example", "Bob"]}]}]}]"#;
    let pack = zipped(&[
        ("pack.mcmeta", mcmeta.as_bytes()),
        (&format!("{TEXTS}/end.txt"), ending.as_bytes()),
        (&format!("{TEXTS}/splashes.txt"), splashes.as_bytes()),
        (&format!("{TEXTS}/credits.json"), credits.as_bytes()),
        (
            "assets/castle/lang/en_us.json",
            br#"{"castle.door":"Door"}"#,
        ),
        ("assets/minecraft/textures/block/stone.png", b"\x89PNG"),
    ]);
    world.file("resources.zip", &pack);
    let found = scan(&world.root);
    assert_eq!(
        listed(&rows(&found)),
        [
            ("functions/p/p#f#1.say", "hi"),
            ("resources#pack.description.styled", "Old <2>Castle"),
            (
                "resources#texts_end#1.line.styled",
                "§3So you came back, %1$s."
            ),
            ("resources#texts_end#3.line", "§2The gate is open."),
            ("resources#texts_splashes#1.line", "Mind the moat!"),
            ("resources#texts_credits.2.section.line", "Castle Crew"),
            ("resources#texts_credits.2.1.1.title.line", "Stone Masons"),
            (
                "resources.zip!/assets/castle/lang/en_us.json#castle.door",
                "Door"
            ),
        ]
    );
    let about = |text: &str| {
        found
            .scenes
            .iter()
            .any(|scene| scene.about.starts_with(text))
    };
    assert!(about("What scrolls by after the End"), "{:?}", found.scenes);
    assert_eq!(found.map.as_ref().unwrap().sources["resources"], 6);

    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        let new = match text {
            "Old <2>Castle" => "오래된 <2>성",
            "§3So you came back, %1$s." => "%1$s, §3돌아왔구나.",
            "§2The gate is open." => "§2문이\n열려 있어.",
            "Mind the moat!" => "해자 조심!",
            "Castle Crew" => "성을 만든 사람들",
            "Stone Masons" => "석공",
            "Door" => "문",
            _ => return None,
        };
        Some(new.to_owned())
    });
    let line = crate::world::Refusal::LineBreak.to_string();
    assert_eq!(refused(&copy), [("texts_end#3.line", line)]);
    let (before, mut after) = (
        members(pack),
        members(std::fs::read(copy.path.join("resources.zip")).unwrap()),
    );
    let mut text = |name: &str| String::from_utf8(after.remove(name).unwrap()).unwrap();
    assert_eq!(
        text("pack.mcmeta"),
        mcmeta.replace("Old ", "오래된 ").replace("Castle", "성")
    );
    assert_eq!(
        text(&format!("{TEXTS}/end.txt")),
        ending.replace(
            "§3So you came back, PLAYERNAME.",
            "PLAYERNAME, §3돌아왔구나."
        )
    );
    assert_eq!(
        text(&format!("{TEXTS}/splashes.txt")),
        splashes.replace("Mind the moat!", "해자 조심!")
    );
    assert_eq!(
        text(&format!("{TEXTS}/credits.json")),
        credits
            .replace("Castle Crew", "성을 만든 사람들")
            .replace("Stone Masons", "석공")
    );
    assert_eq!(
        text("assets/castle/lang/ko_kr.json"),
        "{\n    \"castle.door\": \"문\"\n}"
    );
    let same = |(name, bytes): (&String, &Vec<u8>)| before[name] == *bytes;
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(same));
}

#[test]
fn what_a_pack_calls_its_sounds_and_says_in_an_overlay_is_text_too() {
    let world = small(4189, "1.21.4", "", "say hi");
    let sounds = r#"{"door.creak":{"subtitle":"A door creaks","sounds":["castle:creak"]},
        "door.slam":{"subtitle":"Slam","sounds":[]},"door.knock":{"subtitle":"castle.sound.knock","sounds":[]}}"#;
    let ending = "The gate is open.\n";
    let pack = zipped(&[
        ("pack.mcmeta", br#"{"pack":{"pack_format":46}}"#),
        ("assets/castle/sounds.json", sounds.as_bytes()),
        ("winter/assets/minecraft/texts/end.txt", ending.as_bytes()),
        (
            "winter/assets/castle/lang/en_us.json",
            br#"{"castle.sound.knock":"Someone knocks"}"#,
        ),
    ]);
    world.file("resources.zip", &pack);
    let found = scan(&world.root);
    assert_eq!(
        listed(&rows(&found)),
        [
            ("functions/p/p#f#1.say", "hi"),
            ("resources#sounds.door_creak.subtitle", "A door creaks"),
            ("resources#sounds.door_slam.subtitle", "Slam"),
            ("resources#minecraft_texts_end#1.line", "The gate is open."),
            (
                "resources.zip!/winter/assets/castle/lang/en_us.json#castle.sound.knock",
                "Someone knocks"
            ),
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
    let mut after = members(std::fs::read(copy.path.join("resources.zip")).unwrap());
    let mut text = |name: &str| String::from_utf8(after.remove(name).unwrap()).unwrap();
    assert_eq!(
        text("assets/castle/sounds.json"),
        sounds
            .replace("A door creaks", "A DOOR CREAKS")
            .replace("Slam", "SLAM")
    );
    assert_eq!(
        text("winter/assets/minecraft/texts/end.txt"),
        "THE GATE IS OPEN.\n"
    );
    assert!(text("winter/assets/castle/lang/ko_kr.json").contains("SOMEONE KNOCKS"));
}

#[test]
fn old_credits_are_lines_with_names_that_stay() {
    let world = small(2586, "1.16.5", "", "say hi");
    let credits = "[C]§f============\n[C]§eMojang\n[C]§eThe Castle\n\n§7Stone Masons\n§f          Ann Example\n";
    let name = format!("{TEXTS}/credits.txt");
    let pack = zipped(&[(&name, credits.as_bytes())]);
    world.file("resources.zip", &pack);
    let own = rows(&scan(&world.root));
    assert_eq!(
        listed(&own)[1..],
        [
            ("resources#texts_credits#3.line", "§eThe Castle"),
            ("resources#texts_credits#5.line", "§7Stone Masons"),
        ]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(
            text.replace("The Castle", "성")
                .replace("Stone Masons", "석공"),
        )
    });
    let pack = std::fs::read(copy.path.join("resources.zip")).unwrap();
    assert_eq!(
        String::from_utf8(members(pack).remove(&name).unwrap()).unwrap(),
        credits
            .replace("The Castle", "성")
            .replace("Stone Masons", "석공")
    );
}

#[test]
fn a_maps_own_fonts_get_the_letters_a_translation_needs() {
    let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let font = |chars: &str| {
        format!(
            "{{\n  \"providers\": [\n    {{\"type\": \"bitmap\", \"file\": \"p:f.png\", \"ascent\": 7, \"chars\": [\"{chars}\"]}}\n  ]\n}}"
        )
    };
    let alphabet = font(letters);
    let fonts: Vec<(&str, String)> = vec![
        ("assets/p/font/talk.json", alphabet.clone()),
        ("assets/minecraft/font/tall.json", alphabet.clone()),
        // The game's own letters are in it, or below it.
        ("assets/minecraft/font/default.json", alphabet.clone()),
        (
            "assets/p/font/whole.json",
            alphabet.replace(
                "\n  ]",
                ",\n    {\"type\": \"reference\", \"id\": \"minecraft:include/unifont\"}\n  ]",
            ),
        ),
        // Pictures.
        ("assets/p/font/icons.json", font("ABC")),
        ("assets/p/font/broken.json", "{\"providers\": [".to_owned()),
    ];
    let files: Vec<(&str, &[u8])> = fonts
        .iter()
        .map(|(name, font)| (*name, font.as_bytes()))
        .collect();
    let reference = "{\"type\":\"reference\",\"id\":\"minecraft:include/unifont\"}";
    let pages = "{\"type\":\"legacy_unicode\",\"sizes\":\"minecraft:font/glyph_sizes.bin\",\"template\":\"minecraft:font/unicode_page_%s.png\"}";
    for (version, translation, provider) in [
        (3465, "안녕", Some(reference)),
        (3105, "안녕", Some(pages)),
        // A component couldn't choose a font yet.
        (2230, "안녕", None),
        (3465, "Hallo", None),
        (3465, "Hello", None),
    ] {
        let world = small(version, "1", "", "tellraw @a \"Hello\"");
        world.file("resources.zip", zipped(&files));
        let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
            Some(translation.to_owned())
        });
        let after = members(std::fs::read(copy.path.join("resources.zip")).unwrap());
        for (index, (name, font)) in fonts.iter().enumerate() {
            let expected = match provider.filter(|_| index < 2) {
                Some(provider) => font.replace("\n  ]", &format!("\n  ,{provider}]")),
                None => font.clone(),
            };
            let written = String::from_utf8(after[*name].clone()).unwrap();
            assert_eq!(written, expected, "{name} {version} {translation}");
        }
        let files = copy.changed;
        let translated = usize::from(translation != "Hello");
        assert_eq!(files, translated + usize::from(provider.is_some()));
    }
}

/// A map with a line of its own in the world and others in its pack.
fn lined(version: i32, release: &str, pack: &[(&str, &[u8])]) -> World {
    let function = "tellraw @a {\"translate\":\"castle.gate\"}\nsay hi\n";
    let world = small(version, release, "", function);
    world.file("resources.zip", zipped(pack));
    world
}

/// The pack with what `translation` makes of a map's lines, how many of them
/// that is, and how many the scan says it can be.
fn line_pack(
    world: &World,
    translation: impl Fn(&str, &str) -> Option<String>,
) -> (BTreeMap<String, Vec<u8>>, usize, usize) {
    let found = scan(&world.root);
    let files = outputs(&found, translation);
    let before = files_below(&world.root);
    let pack = crate::world::pack(&world.root, &files, ("en_us", "ko_kr")).unwrap();
    assert_eq!(files_below(&world.root), before);
    let of = found.map.unwrap().pack_rows;
    (members(pack.bytes), pack.translated, of)
}

#[test]
fn the_lines_of_a_maps_own_files_need_only_a_pack() {
    let own = br#"{"castle.gate":"The gate is open","castle.bell":"The bell rings","castle.moat":"Mind the moat"}"#;
    let runes = r#"{"providers":[{"type":"bitmap","file":"castle:font/runes.png","ascent":7,"chars":["abcdefghijklm","nopqrstuvwxyz"]}]}"#;
    let world = lined(
        4189,
        "1.21.4",
        &[
            ("pack.mcmeta", br#"{"pack":{"pack_format":46},"overlays":{"entries":[
                {"formats":[42,60],"directory":"winter"},{"formats":{"min_inclusive":1,"max_inclusive":34},"directory":"old"}]}}"#),
            ("assets/castle/lang/en_us.json", own),
            ("assets/castle/lang/ko_kr.json", br#"{"castle.moat":"MOAT"}"#),
            ("winter/assets/castle/lang/en_us.json", br#"{"castle.bell":"The bell is frozen"}"#),
            ("old/assets/castle/lang/en_us.json", br#"{"castle.bell":"An old bell"}"#),
            ("assets/castle/font/runes.json", runes.as_bytes()),
            ("assets/castle/textures/item/key.png", b"\x89PNG"),
        ],
    );
    let (mut pack, translated, of) = line_pack(&world, |key, text| match key {
        "castle.gate" => Some("문이 열렸다".to_owned()),
        "castle.bell" if text == "The bell is frozen" => Some("종이 얼었다".to_owned()),
        "castle.bell" => Some(format!("종 {text}")),
        _ => None,
    });
    // The line of the overlay for other versions is not in it.
    assert_eq!((translated, of), (3, 5));
    let mut text = |name: &str| String::from_utf8(pack.remove(name).unwrap()).unwrap();
    assert_eq!(
        text("assets/castle/lang/ko_kr.json"),
        "{\n    \"castle.gate\": \"문이 열렸다\",\n    \"castle.bell\": \"종이 얼었다\"\n}"
    );
    assert_eq!(
        text("assets/castle/font/runes.json"),
        r#"{"providers":[{"type":"reference","id":"minecraft:include/unifont"}]}"#
    );
    let about: serde_json::Value = serde_json::from_str(&text("pack.mcmeta")).unwrap();
    assert_eq!(about["pack"]["pack_format"], 46);
    assert!(
        about["pack"]["description"]
            .as_str()
            .unwrap()
            .contains("한국어")
    );
    assert_eq!(pack.keys().collect::<Vec<_>>(), ["pack.png"]);
}

#[test]
fn a_pack_is_written_as_the_maps_release_reads_it() {
    let line = |_: &str, text: &str| Some(loud(text));
    // Java 1.12 has other language files, and 26.3 another `pack.mcmeta`.
    let old = lined(
        1343,
        "1.12.2",
        &[(
            "assets/castle/lang/en_us.lang",
            b"castle.gate=The gate\ncastle.bell=A bell\n",
        )],
    );
    let (mut pack, ..) = line_pack(&old, line);
    let mut text = |name: &str| String::from_utf8(pack.remove(name).unwrap()).unwrap();
    let lines = text("assets/castle/lang/ko_kr.lang");
    assert_eq!(lines.trim_end(), "castle.bell=A BELL\ncastle.gate=THE GATE");
    let about: serde_json::Value = serde_json::from_str(&text("pack.mcmeta")).unwrap();
    assert_eq!(about["pack"]["pack_format"], 3);

    let new = lined(
        5023,
        "26.3",
        &[(
            "assets/castle/lang/en_us.json",
            br#"{"castle.gate":"The gate"}"#,
        )],
    );
    let (pack, ..) = line_pack(&new, line);
    let about: serde_json::Value = serde_json::from_slice(&pack["pack.mcmeta"]).unwrap();
    let formats = ["pack_format", "min_format", "max_format"].map(|key| about["pack"][key].clone());
    assert_eq!(formats, [serde_json::Value::Null, 97.into(), 97.into()]);

    // Nothing to put into one.
    let none = lined(5023, "26.3", &[("pack.mcmeta", br#"{"pack":{}}"#)]);
    let files = outputs(&scan(&none.root), line);
    let error = crate::world::pack(&none.root, &files, ("en_us", "ko_kr")).unwrap_err();
    assert!(error.starts_with("pack-empty: "), "{error}");
}

#[test]
fn a_copy_counts_the_lines_of_its_pack_too() {
    let world = lined(
        4189,
        "1.21.4",
        &[(
            "assets/castle/lang/en_us.json",
            br#"{"castle.gate":"The gate is open","castle.bell":"Bong","castle.moat":"42"}"#,
        )],
    );
    let copy = copy_to(&world.root, &world.out, "copy", |key, text| match key {
        "castle.bell" => Some(text.to_owned()),
        _ => Some(loud(text)),
    });
    assert_eq!((copy.changed, copy.translated), (2, 2));
}

#[test]
fn a_pack_beside_a_map_goes_into_the_maps_own() {
    let function = concat!(
        "give @p stone{display:{Name:'{\"text\":\"Old Key\"}'}}\n",
        "say Welcome\n",
    );
    let beside = zipped(&[
        (
            "pack.mcmeta",
            br#"{"pack":{"pack_format":9,"description":"Castle"}}"#,
        ),
        (
            "assets/castle/lang/en_us.json",
            br#"{"castle.gate":"The gate is open","castle.bell":"The bell rings"}"#,
        ),
        (
            "assets/minecraft/optifine/cit/key.properties",
            b"type=item\nitems=stone\nnbt.display.Name=Old Key\ntexture=key",
        ),
    ]);
    let gate = "castle.gate".to_owned();
    for own in [None, Some(br#"{"castle.bell":"DONG"}"#.as_slice())] {
        let world = small(3105, "1.19", "", function);
        if let Some(lines) = own {
            let own = zipped(&[("assets/castle/lang/ko_kr.json", lines)]);
            world.file("resources.zip", own);
        }
        // In the zip a map is shared in, and in the world itself.
        let mut files = files_below(&world.root);
        let alone = crate::world::patch::fingerprint(&world.root).unwrap();
        world.file("Castle Pack.zip", beside.clone());
        let unpacked = world.root.clone();
        let named: Vec<(String, Vec<u8>)> = std::mem::take(&mut files)
            .into_iter()
            .map(|(name, bytes)| (format!("Castle/{name}"), bytes))
            .chain([("Castle Pack.zip".to_owned(), beside.clone())])
            .collect();
        let all: Vec<(&str, &[u8])> = named
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let shared = world.out.join("shared.zip");
        std::fs::write(&shared, zipped(&all)).unwrap();
        assert_eq!(crate::world::patch::fingerprint(&shared).unwrap(), alone);

        for source in [unpacked, shared] {
            let found = scan(&source);
            let rows = rows(&found);
            let mut texts: Vec<&str> = rows.iter().map(|(_, text)| text.as_str()).collect();
            texts.sort_unstable();
            assert_eq!(texts, ["The bell rings", "The gate is open", "Welcome"]);
            let map = found.map.as_ref().unwrap();
            assert_eq!(map.pack_rows, 2);
            assert!(map.left.iter().any(|left| left.reason == Reason::Texture));

            let out = tempfile::tempdir().unwrap();
            let copy = copy_to(&source, out.path(), "copy", |_, text| Some(loud(text)));
            let covered = usize::from(own.is_some());
            assert_eq!((copy.changed, copy.translated), (2, 3 - covered));
            let pack = std::fs::read(copy.path.join("resources.zip")).unwrap();
            let pack = members(pack);
            let lines = &pack["assets/castle/lang/ko_kr.json"];
            let lines: BTreeMap<String, String> = serde_json::from_slice(lines).unwrap();
            // What the map has in the language itself stays.
            let bell = own.map_or("THE BELL RINGS", |_| "DONG");
            assert_eq!(lines[&gate], "THE GATE IS OPEN");
            assert_eq!(lines["castle.bell"], bell);
            assert_eq!(pack.contains_key("pack.mcmeta"), own.is_none());
            let files = outputs(&found, |_, text| Some(loud(text)));
            let small = crate::world::pack(&source, &files, ("en_us", "ko_kr")).unwrap();
            assert_eq!(small.translated, 2 - covered);
            let small = members(small.bytes);
            let about: serde_json::Value = serde_json::from_slice(&small["pack.mcmeta"]).unwrap();
            assert_eq!(about["pack"]["pack_format"], 9);
            assert!(small.contains_key("assets/castle/lang/ko_kr.json"));
        }
    }
}

#[test]
fn a_line_the_map_has_untranslated_in_the_language_needs_a_copy() {
    let world = lined(
        4189,
        "1.21.4",
        &[
            (
                "assets/castle/lang/en_us.json",
                br#"{"castle.gate":"The gate is open","castle.bell":"The bell rings","castle.moat":"Mind the moat"}"#,
            ),
            (
                "assets/castle/lang/ko_kr.json",
                br#"{"castle.gate":"The gate is open","castle.bell":"DONG"}"#,
            ),
        ],
    );
    // As a job has them: what the map says in the language itself is done.
    let mut files = outputs(&scan(&world.root), |key, text| {
        (key != "castle.bell").then(|| loud(text))
    });
    for file in &mut files {
        if file.source.contains_key("castle.bell") {
            let own = ("castle.bell".to_owned(), "DONG".to_owned());
            file.full.extend([own]);
        }
    }
    let pack = crate::world::pack(&world.root, &files, ("en_us", "ko_kr")).unwrap();
    let lines = members(pack.bytes).remove("assets/castle/lang/ko_kr.json");
    assert_eq!(
        String::from_utf8(lines.unwrap()).unwrap(),
        "{\n    \"castle.moat\": \"MIND THE MOAT\"\n}"
    );
    // All but the gate, whose line in the map's own pack is above any other.
    let found = scan(&world.root).map.unwrap();
    assert_eq!((pack.translated, found.pack_rows), (2, 2));
    let needs_copy = [("functions".to_owned(), 1), ("languages".to_owned(), 1)];
    assert_eq!(found.map_rows, BTreeMap::from(needs_copy));
}

/// The scan of a map with the pack at `pack` chosen for it.
fn scan_with(world: &World, pack: &Path) -> Result<ScanResult, String> {
    let scanner = Scanner::new("en_us", "ko_kr", &[]).with_map_pack(Some(pack));
    let scan = scanner.scan(&world.root);
    scan.map_err(|error| error.to_string())
}

#[test]
fn a_chosen_pack_is_read_and_written_instead_of_the_maps_own() {
    let say = |line: &str| format!(r#"{{"castle.gate":"{line}"}}"#);
    let named = |line: &str, format: u32| {
        let about = format!(r#"{{"pack":{{"pack_format":{format},"description":""}}}}"#);
        zipped(&[
            ("pack.mcmeta", about.as_bytes()),
            ("assets/castle/lang/en_us.json", say(line).as_bytes()),
            ("assets/castle/textures/key.png", b"\x89PNG"),
        ])
    };
    for (version, release, place, format) in [
        (4189, "1.21.4", "resources.zip", 46),
        (5023, "26.3", "resourcepacks/resources.zip", 97),
    ] {
        for own in [None, Some(named("The old gate", format))] {
            let world = small(version, release, "", "say Welcome\n");
            if let Some(own) = &own {
                world.file(place, own);
            }
            let alone = crate::world::patch::fingerprint(&world.root).unwrap();
            // A download, or the folder it was unpacked to.
            let zip = world.out.join("Castle Pack.zip");
            std::fs::write(&zip, named("The gate is open", format)).unwrap();
            let folder = world.out.join("Castle Pack");
            for (name, bytes) in members(std::fs::read(&zip).unwrap()) {
                let file = folder.join(name);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }
            std::fs::create_dir(folder.join(".git")).unwrap();
            std::fs::write(folder.join(".git/config"), "[core]").unwrap();
            // Whoever packed it may have packed the folder around it.
            let around = world.out.join("Download");
            let nested = members(std::fs::read(&zip).unwrap());
            let nested: Vec<(String, Vec<u8>)> = nested
                .into_iter()
                .map(|(name, bytes)| (format!("Castle Pack v2/{name}"), bytes))
                .collect();
            let of_folder: Vec<(&str, &[u8])> = nested
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                .collect();
            let download = world.out.join("Download.zip");
            std::fs::write(&download, zipped(&of_folder)).unwrap();
            for (name, bytes) in &nested {
                let file = around.join(name);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }

            for pack in [&zip, &folder, &download, &around] {
                let found = scan_with(&world, pack).unwrap();
                let line = format!("{place}!/assets/castle/lang/en_us.json#castle.gate");
                assert_eq!(
                    listed(&rows(&found)),
                    [
                        ("functions/p/p#f#1.say", "Welcome"),
                        (line.as_str(), "The gate is open")
                    ]
                );
                let map = found.map.as_ref().unwrap();
                let told = map.pack.as_ref().unwrap();
                let name = pack.file_name().unwrap().to_str().unwrap();
                assert_eq!(
                    (told.name.as_str(), told.chosen, told.fits),
                    (name, true, true)
                );
                assert_eq!(map.pack_rows, 1);
                // The map is the same one, whatever pack somebody chose.
                assert_eq!(map.fingerprint, alone);

                let files = outputs(&found, |_, text| Some(loud(text)));
                let source = MapSource {
                    save: &world.root,
                    pack: Some(pack),
                };
                let out = tempfile::tempdir().unwrap();
                let locales = ("en_us", "ko_kr");
                let copy = out.path().join("copy");
                let copy =
                    translate(source, &files, &[], &copy, "en_us", "ko_kr", &|_| ()).unwrap();
                assert_eq!((copy.changed, copy.translated), (2, 2));
                let written = members(std::fs::read(copy.path.join(place)).unwrap());
                let names: Vec<&str> = written.keys().map(String::as_str).collect();
                assert_eq!(
                    names,
                    [
                        "assets/castle/lang/en_us.json",
                        "assets/castle/lang/ko_kr.json",
                        "assets/castle/textures/key.png",
                        "pack.mcmeta"
                    ]
                );
                let line = String::from_utf8_lossy(&written["assets/castle/lang/ko_kr.json"]);
                assert!(line.contains("THE GATE IS OPEN"), "{line}");
                let small = crate::world::pack(source, &files, locales).unwrap();
                assert_eq!(small.translated, 1);

                // It is in the copy whatever of it is translated.
                let nothing = out.path().join("same.zip");
                let same =
                    translate(source, &[], &[], &nothing, "en_us", "ko_kr", &|_| ()).unwrap();
                let same = members(std::fs::read(same.path).unwrap());
                let own = same.keys().filter(|name| name.ends_with(place));
                assert_eq!(own.count(), 1);
                let within = members(same[&format!("same/{place}")].clone());
                assert!(within.contains_key("assets/castle/textures/key.png"));
                let line = String::from_utf8_lossy(&within["assets/castle/lang/en_us.json"]);
                assert!(line.contains("The gate is open"), "{line}");
            }
        }
    }
}

#[test]
fn a_line_a_chosen_pack_has_untranslated_needs_no_copy() {
    let world = small(4189, "1.21.4", "", "say Welcome\n");
    let pack = world.out.join("Castle.zip");
    let line = br#"{"castle.gate":"The gate is open"}"#;
    let pack_with = |format: &[u8]| {
        zipped(&[
            ("pack.mcmeta", format),
            ("assets/castle/lang/en_us.json", line),
            ("assets/castle/lang/ko_kr.json", line),
        ])
    };
    std::fs::write(&pack, pack_with(br#"{"pack":{"pack_format":46}}"#)).unwrap();
    let found = scan_with(&world, &pack).unwrap();
    assert_eq!(found.map.as_ref().unwrap().pack_rows, 1);
    let files = outputs(&found, |_, text| Some(loud(text)));
    let source = MapSource {
        save: &world.root,
        pack: Some(&pack),
    };
    let small = crate::world::pack(source, &files, ("en_us", "ko_kr")).unwrap();
    assert_eq!(small.translated, 1);
}

#[test]
fn a_pack_for_another_game_version_is_told_and_read_as_the_map_does() {
    let world = small(4189, "1.21.4", "", "say Welcome\n");
    let pack = world.out.join("Castle.zip");
    let lines: &[u8] = br#"{"castle.gate":"The gate is open"}"#;
    for (about, language, fits, of) in [
        (r#"{"pack_format":15}"#, "en_us.json", false, 1),
        (
            r#"{"pack_format":15,"supported_formats":[15,46]}"#,
            "en_us.json",
            true,
            1,
        ),
        (
            r#"{"pack_format":42,"supported_formats":{"min_inclusive":42,"max_inclusive":60}}"#,
            "en_us.json",
            true,
            1,
        ),
        (
            r#"{"min_format":[69,0],"max_format":84}"#,
            "en_us.json",
            false,
            1,
        ),
        // Before Java 1.13 a pack has other files, which no later game reads.
        (r#"{"pack_format":3}"#, "en_us.lang", false, 0),
    ] {
        let about = format!(r#"{{"pack":{about}}}"#);
        let language = format!("assets/castle/lang/{language}");
        let lines = if language.ends_with(".lang") {
            b"castle.gate=The gate is open".as_slice()
        } else {
            lines
        };
        let zip = zipped(&[("pack.mcmeta", about.as_bytes()), (&language, lines)]);
        std::fs::write(&pack, zip).unwrap();
        let map = scan_with(&world, &pack).unwrap().map.unwrap();
        assert_eq!(
            (map.pack.unwrap().fits, map.pack_rows),
            (fits, of),
            "{about}"
        );
    }
}

#[test]
fn what_is_no_resource_pack_is_refused_with_its_reason() {
    let world = small(4189, "1.21.4", "", "say Welcome\n");
    let about: &[u8] = br#"{"pack":{"pack_format":61}}"#;
    let refused = |path: &Path| scan_with(&world, path).err().unwrap();
    let gone = world.out.join("gone.zip");
    assert!(refused(&gone).starts_with("map-pack-gone: "));
    let data = world.out.join("data.zip");
    let function = ("data/p/function/f.mcfunction", b"say hi".as_slice());
    std::fs::write(&data, zipped(&[("pack.mcmeta", about), function])).unwrap();
    let text = world.out.join("pack.txt");
    std::fs::write(&text, "no zip").unwrap();
    let folder = world.out.join("folder");
    std::fs::create_dir_all(folder.join("assets/castle/lang")).unwrap();
    for path in [&data, &text, &folder, &world.root] {
        let error = refused(path);
        assert!(error.starts_with("map-pack-invalid: "), "{error}");
        assert_eq!(crate::world::check_pack(path), Err(error));
    }
}

#[test]
fn a_shared_line_finds_its_place_in_whatever_pack_it_is() {
    use crate::world::patch::{Patch, apply};
    let lines: &[u8] = br#"{"castle.gate":"The gate is open"}"#;
    let pack = zipped(&[
        ("pack.mcmeta", br#"{"pack":{"pack_format":46}}"#),
        ("assets/castle/lang/en_us.json", lines),
    ]);
    let made = small(4189, "1.21.4", "", "say Welcome\n");
    let chosen = made.out.join("Castle.zip");
    std::fs::write(&chosen, &pack).unwrap();
    let found = scan_with(&made, &chosen).unwrap();
    let print = &found.map.as_ref().unwrap().fingerprint;
    let patch = |all: bool| {
        let mut files = outputs(&found, |_, text| Some(loud(text)));
        files.retain(|file| all || !crate::world::is_rows(&file.source_path));
        Patch::new("Castle", None, print, ("en_us", "ko_kr"), None, &files).unwrap()
    };
    assert_eq!(
        (patch(true).way(), patch(false).way()),
        (MapWay::Copy, MapWay::Pack)
    );

    // Beside the world, and in it.
    for place in ["Castle Pack.zip", "resources.zip"] {
        let theirs = small(4189, "1.21.4", "", "say Welcome\n");
        theirs.file(place, &pack);
        let copy = theirs.out.join("copy");
        let applied = apply(&theirs.root, &patch(true), &copy).unwrap();
        assert_eq!((applied.unmatched, applied.missing), (0, 0), "{place}");
        let written = members(std::fs::read(copy.join("resources.zip")).unwrap());
        assert!(written.contains_key("assets/castle/lang/ko_kr.json"));
    }
}
