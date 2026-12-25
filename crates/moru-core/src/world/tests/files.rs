//! Where a save lies, and what of it a copy has.

use super::*;
use crate::archive::Archive;
use crate::world::save;
use crate::world::scan::{open_pack, read_member};

/// The save in a zip, below `prefix`, among these other files.
fn zip_of(world: &World, prefix: &str, others: &[(&str, &[u8])]) -> Vec<u8> {
    let files: Vec<(String, Vec<u8>)> = files_below(&world.root)
        .into_iter()
        .filter(|(path, _)| path != "session.lock")
        .map(|(path, bytes)| (format!("{prefix}{path}"), bytes))
        .collect();
    let mut members: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect();
    members.extend(others);
    zipped(&members)
}

fn read_zip(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let files = Archive::open(path).unwrap().files().unwrap();
    files
        .into_iter()
        .map(|(name, _, bytes)| (name, bytes))
        .collect()
}

fn guide() -> World {
    small(3465, "1.20.1", "", "say Follow me\n")
}

const FUNCTION: &str = "datapacks/p/data/p/functions/f.mcfunction";

#[test]
fn chunks_of_their_own_are_found_beside_folders_of_like_names() {
    // `region-old` sorts before `region` as a path, and after it as a folder.
    let world = guide();
    let mut region = sample::anvil(&[(33, 2, vec![0])]);
    let at = sample::SECTOR * 2;
    region[at..at + 5].copy_from_slice(&[0, 0, 0, 1, 0x82]);
    world.file(TERRAIN, &region);
    world.file(
        "region/c.1.1.mcc",
        sample::zlib(&sample::nbt(&format!(
            "{{DataVersion:3465,block_entities:[{}]}}",
            sign(["Exit", "", "", ""])
        ))),
    );
    for old in 0..20 {
        world.file(&format!("region-old/r.0.{old}.mca"), b"");
    }
    let found = scan(&world.root);
    assert_eq!(found.map.as_ref().unwrap().unreadable.damaged_chunks, 0);
    assert!(rows(&found).iter().any(|(_, text)| text == "Exit"));
}

#[test]
fn a_file_too_large_to_hold_is_in_the_copy_as_it_was() {
    let world = guide();
    let large = vec![0x5A; usize::try_from(save::MAX_FILE).unwrap() + 1];
    world.file("DistantHorizons.sqlite", &large);
    let zip = copy_to(&world.root, &world.out, "copy.zip", |_, text| {
        Some(loud(text))
    });
    let files = read_zip(&zip.path);
    assert!(files["copy/DistantHorizons.sqlite"] == large);
    assert_eq!(files[&format!("copy/{FUNCTION}")], b"say FOLLOW ME\n");
    // And out of a zip again.
    let folder = copy_to(&zip.path, &world.out, "folder", |_, _| None);
    let unpacked = std::fs::read(folder.path.join("DistantHorizons.sqlite")).unwrap();
    assert!(unpacked == large);
}

#[test]
fn files_that_would_leave_the_folder_are_not_in_a_copy() {
    let world = guide();
    let evil: [(&str, &[u8]); 3] = [
        ("../evil.txt", b"out"),
        ("Map/../../evil.txt", b"out"),
        ("/etc/evil.txt", b"out"),
    ];
    let pack = zipped(&[
        ("pack.mcmeta", b"{}"),
        ("data/z/functions/f.mcfunction", b"say From a zip"),
        ("../../evil.txt", b"out"),
    ]);
    world.file("datapacks/z.zip", &pack);
    let mut others = evil.to_vec();
    others.push(("Read me.txt", b"Thanks"));
    let source = world.out.join("source.zip");
    std::fs::write(&source, zip_of(&world, "Map/", &others)).unwrap();
    let before = std::fs::read(&source).unwrap();

    let copy = copy_to(&source, &world.out, "copy.zip", |_, text| Some(loud(text)));
    let mut dropped: Vec<&str> = evil.iter().map(|(name, _)| *name).collect();
    dropped.push("datapacks/z.zip!/../../evil.txt");
    dropped.sort_unstable();
    assert_eq!(copy.dropped, dropped);
    let (from, to) = (read_zip(&source), read_zip(&copy.path));
    let kept = |name: &str| to.get(&name.replacen("Map/", "copy/", 1));
    for (name, bytes) in &from {
        if name.contains("..") || name.starts_with('/') {
            assert_eq!(kept(name), None, "{name}");
        } else if !name.ends_with(".mcfunction") && !name.ends_with("z.zip") {
            assert_eq!(kept(name), Some(bytes), "{name}");
        }
    }
    let pack = to["copy/datapacks/z.zip"].clone();
    let names = Archive::from_bytes(pack).unwrap().files().unwrap();
    let names: Vec<&str> = names.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(names, ["pack.mcmeta", "data/z/functions/f.mcfunction"]);

    let folder = copy_to(&source, &world.out, "folder", |_, text| Some(loud(text)));
    assert_eq!(folder.dropped, dropped);
    assert!(!world.out.join("evil.txt").exists());
    assert!(!world.out.parent().unwrap().join("evil.txt").exists());
    assert_eq!(std::fs::read(&source).unwrap(), before);
}

/// `zip` after a bad download: of these members either the header is gone or
/// what comes after it is wrong.
fn damaged(mut zip: Vec<u8>, members: &[&str], header: bool) -> Vec<u8> {
    for name in members {
        let name = name.as_bytes();
        let at = zip.windows(name.len()).position(|own| own == name).unwrap();
        zip[if header { at - 30 } else { at + name.len() }] ^= 0xFF;
    }
    zip
}

#[test]
fn a_damaged_file_in_a_pack_stays_and_the_rest_is_translated() {
    let (key, door) = ("assets/c/textures/key.png", "assets/c/textures/door.png");
    let (english, korean) = ("assets/c/lang/en_us.json", "assets/c/lang/ko_kr.json");
    let font = "assets/c/font/runes.json";
    let function = "data/z/functions/f.mcfunction";
    let resources = zipped(&[
        ("pack.mcmeta", br#"{"pack":{"description":"Castle looks"}}"#),
        (key, b"looks of a key"),
        (font, br#"{"providers":[]}"#),
        (korean, br#"{"c.door":"?"}"#),
        (english, br#"{"c.door":"The door is shut"}"#),
        (door, b"looks of a door"),
    ]);
    let pack = zipped(&[
        ("pack.mcmeta", b"{}"),
        ("pack.png", b"looks of a pack"),
        (function, b"say From a zip"),
    ]);
    for header in [true, false] {
        let world = guide();
        world.file(
            "resources.zip",
            damaged(resources.clone(), &[key, font, korean], header),
        );
        world.file(
            "datapacks/z.zip",
            damaged(pack.clone(), &["pack.png"], header),
        );
        let unreadable = scan(&world.root).map.unwrap().unreadable;
        assert_eq!(unreadable.files, [format!("resources.zip!/{korean}")]);

        let copy = copy_to(&world.root, &world.out, "copy", |_, text| Some(loud(text)));
        assert_eq!((refused(&copy).len(), copy.dropped.len()), (0, 0));
        let read = |root: &Path, pack: &str| {
            let bytes = std::fs::read(root.join(pack)).unwrap();
            let mut pack = open_pack(bytes).unwrap();
            let names: Vec<String> = pack
                .file_names()
                .map(|name| name.unwrap().into_owned())
                .collect();
            let read = names.into_iter().map(|name| {
                let index = pack.index_for_name(&name).unwrap();
                let bytes = read_member(&mut pack, index).ok();
                (name, bytes.map(|bytes| String::from_utf8(bytes).unwrap()))
            });
            read.collect::<BTreeMap<_, _>>()
        };
        for (pack, new) in [
            (
                "resources.zip",
                vec![
                    ("pack.mcmeta", r#"{"pack":{"description":"CASTLE LOOKS"}}"#),
                    (korean, "{\n    \"c.door\": \"THE DOOR IS SHUT\"\n}"),
                ],
            ),
            ("datapacks/z.zip", vec![(function, "say FROM A ZIP")]),
        ] {
            let mut expected = read(&world.root, pack);
            for (name, text) in new {
                expected.insert(name.to_owned(), Some(text.to_owned()));
            }
            assert_eq!(read(&copy.path, pack), expected, "{header}");
        }
        let pack = std::fs::read(copy.path.join("resources.zip")).unwrap();
        let looks = b"ooks of a key";
        assert!(pack.windows(looks.len()).any(|own| own == looks));
    }
}

#[test]
fn a_damaged_file_beside_the_map_is_not_in_its_copy() {
    let world = guide();
    let map = zip_of(&world, "Map/", &[]);
    let beside = [
        ("look.png", b"a look".as_slice()),
        ("Read me.txt", b"Thanks"),
    ];
    let around = zipped(&[&[("Map.zip", map.as_slice())], beside.as_slice()].concat());
    let path = world.out.join("around.zip");
    std::fs::write(&path, damaged(around, &["look.png"], true)).unwrap();
    let copy = copy_to(&path, &world.out, "copy.zip", |_, text| Some(loud(text)));
    assert_eq!(copy.dropped, ["look.png"]);
    let files = read_zip(&copy.path);
    assert!(files.keys().eq(["Map.zip", "Read me.txt"]));
    assert_eq!(rows(&scan(&copy.path))[0].1, "FOLLOW ME");
}

#[test]
fn a_size_no_file_can_have_is_refused_before_memory_is() {
    let world = guide();
    world.file("region/r.1.1.mca", b"small");
    let mut zip = zip_of(&world, "", &[]);
    // The size a member unpacks to, in its own header and in the directory.
    let claimed = u32::MAX - 1;
    let name = b"region/r.1.1.mca";
    let found: Vec<usize> = zip
        .windows(name.len())
        .enumerate()
        .filter(|(_, window)| window == name)
        .map(|(at, _)| at)
        .collect();
    let [own, directory] = found.as_slice() else {
        panic!("{found:?}");
    };
    zip[own - 8..own - 4].copy_from_slice(&claimed.to_le_bytes());
    zip[directory - 22..directory - 18].copy_from_slice(&claimed.to_le_bytes());
    let path = world.out.join("trap.zip");
    std::fs::write(&path, zip).unwrap();
    let error = Scanner::new("en_us", "ko_kr", &[])
        .scan(&path)
        .unwrap_err()
        .0;
    assert!(
        error.starts_with("world-large: region/r.1.1.mca"),
        "{error}"
    );
}

#[test]
fn a_save_is_found_below_folders_and_in_a_zip_in_a_zip() {
    let world = guide();
    let texts = rows(&scan(&world.root));
    let read_me: (&str, &[u8]) = ("Read me.txt", b"Thanks");
    let deep = world.out.join("deep.zip");
    std::fs::write(&deep, zip_of(&world, "Downloads/v2/The Map/", &[read_me])).unwrap();
    let inner = zip_of(&world, "The Map/", &[]);
    let nested = world.out.join("nested.zip");
    let around = zipped(&[
        read_me,
        ("maps/The Map.zip", &inner),
        ("resources.zip", &zipped(&[("pack.mcmeta", b"{}")])),
    ]);
    std::fs::write(&nested, &around).unwrap();
    for source in [&deep, &nested] {
        assert_eq!(rows(&scan(source)), texts);
        let cover = super::super::cover(source).unwrap();
        assert_eq!(cover.name, "The Map");
        assert_eq!(cover.release.as_deref(), Some("1.20.1"));
    }

    let loudly = |_: &str, text: &str| Some(loud(text));
    let copy = copy_to(&deep, &world.out, "copy.zip", loudly);
    let files = read_zip(&copy.path);
    assert_eq!(files["Read me.txt"], b"Thanks");
    assert_eq!(
        files[&format!("Downloads/v2/copy/{FUNCTION}")],
        b"say FOLLOW ME\n"
    );
    // The zip around the map's own stays, with everything else in it.
    let copy = copy_to(&nested, &world.out, "again.zip", loudly);
    let (from, mut to) = (read_zip(&nested), read_zip(&copy.path));
    assert_eq!(std::fs::read(&nested).unwrap(), around);
    assert!(from.keys().eq(to.keys()));
    let map = to.remove("maps/The Map.zip").unwrap();
    assert!(to.iter().all(|(name, bytes)| from[name] == *bytes));
    let mut map = Archive::from_bytes(map).unwrap();
    let function = map.read(&format!("again/{FUNCTION}")).unwrap();
    assert_eq!(function.as_deref(), Some(b"say FOLLOW ME\n".as_slice()));
    assert_eq!(rows(&scan(&copy.path))[0].1, "FOLLOW ME");
    let folder = copy_to(&nested, &world.out, "folder", loudly);
    assert_eq!(
        std::fs::read(folder.path.join(FUNCTION)).unwrap(),
        b"say FOLLOW ME\n"
    );

    // A modpack's worlds stay a part of it, in a zip of their own as well.
    for modpack in [
        zipped(&[("overrides/map.zip", &inner)]),
        zip_of(&world, "a/b/c/", &[("manifest.json", b"{}")]),
    ] {
        let path = world.out.join("modpack.zip");
        std::fs::write(&path, modpack).unwrap();
        assert!(!super::super::holds_save(&path).unwrap());
    }

    // Unpacked with the folders around it.
    let folders = world.out.join("Downloads/v2");
    std::fs::create_dir_all(&folders).unwrap();
    std::fs::rename(&world.root, folders.join("The Map")).unwrap();
    assert_eq!(rows(&scan(&world.out.join("Downloads"))), texts);
}

#[test]
fn a_copy_that_fails_leaves_nothing() {
    let world = guide();
    world.file("data/villages.dat", vec![7; 5_000]);
    let mut zip = zip_of(&world, "", &[]);
    // A file nobody translates, damaged where only unpacking it shows.
    let name = b"data/villages.dat";
    let at = zip
        .windows(name.len())
        .position(|window| window == name)
        .unwrap();
    let crc = at - 16;
    let directory = zip
        .windows(name.len())
        .rposition(|window| window == name)
        .unwrap();
    zip[crc] ^= 0xFF;
    zip[directory - 30] ^= 0xFF;
    let source = world.out.join("source.zip");
    std::fs::write(&source, zip).unwrap();
    let files = outputs(&scan(&source), |_, text| Some(loud(text)));
    let folder = world.out.join("folder");
    let error = translate(&source, &files, &[], &folder, "en_us", "ko_kr", &|_| ()).unwrap_err();
    assert!(error.contains("data/villages.dat"), "{error}");
    assert_eq!(std::fs::read_dir(&world.out).unwrap().count(), 1);
}

#[test]
fn thousands_of_things_with_one_name_take_no_longer_each() {
    let items: Vec<String> = (0..30_000)
        .map(|n| {
            format!(
                r#"{{Slot:0b,id:"minecraft:paper",Count:1b,tag:{{display:{{Name:'"Note"',Lore:['"Number {n}"']}}}}}}"#
            )
        })
        .collect();
    let chest = format!(
        r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{}]}}"#,
        items.join(",")
    );
    let world = small(3465, "1.20.1", &chest, "");
    let started = std::time::Instant::now();
    let found = scan(&world.root);
    let file = found.file("level.dat!/items").unwrap();
    let rows = file.entries.as_ref().unwrap();
    assert_eq!(rows.len(), 30_000);
    assert_eq!(rows["note.lore~30000"], "Number 29999");
    // One by one from the first free number it took minutes.
    assert!(started.elapsed().as_secs() < 60);
}
