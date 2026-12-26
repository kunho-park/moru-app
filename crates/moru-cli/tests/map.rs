//! A map on the command line: scanned, translated by a job that stops and
//! goes on, corrected in review, and written as a copy, folder or zip.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use flate2::{Compression, write::GzEncoder};
use moru_core::archive::{Archive, NewMember, write_zip};
use moru_core::scanner::Scanner;
use serde_json::{Value, json};

/// The JSON a command prints, and whether it was content with the outcome.
fn moru(args: &[&str]) -> (Value, bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(args)
        .output()
        .unwrap();
    let printed = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "moru {args:?}: {error}\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (printed, output.status.success())
}

/// Every text of the map at `path`, by the place it is listed under.
fn texts(path: &Path) -> BTreeMap<String, String> {
    let scan = Scanner::new("en_us", "ko_kr", &[]).scan(path).unwrap();
    scan.translation_files
        .iter()
        .flat_map(|file| {
            file.entries
                .iter()
                .flatten()
                .map(|(key, text)| (format!("{}#{key}", file.input_path), text.clone()))
        })
        .collect()
}

fn files_below(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, folder: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                files.insert(name.replace('\\', "/"), fs::read(&path).unwrap());
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(folder, folder, &mut files);
    files
}

#[test]
fn a_map_job_pauses_resumes_and_ends_in_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let at = |name: &str| root.join(name).to_str().unwrap().to_owned();
    let (map, data, copy) = (at("Ruins"), at("data"), at("copy"));
    let (dry, echo) = (at("dry.json"), at("echo.json"));
    let made = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args([
            "bench",
            "make-map",
            &map,
            "--regions",
            "1",
            "--chunks",
            "240",
        ])
        .output()
        .unwrap();
    assert!(made.status.success());
    let before = files_below(Path::new(&map));

    let (scan, ok) = moru(&["scan", &map, "--json"]);
    assert!(ok);
    assert_eq!(scan["map"]["name"], "Ruins");
    assert_eq!(scan["map"]["release"], "1.20.1");
    assert_eq!(scan["map"]["chunks"], 240 + 16);
    assert_eq!(scan["map"]["sources"]["functions"], 2400);
    let sources = texts(Path::new(&map));
    let sign = "level.dat!/signs/overworld";
    assert!(sources.keys().any(|key| key.starts_with(sign)));

    // The account runs dry at the first request about signs.
    fs::write(
        &dry,
        json!({"turns": [{"match": "## A sign", "error": {"status": 402, "message": "Payment Required: insufficient credits"}}], "then": "echo"}).to_string(),
    )
    .unwrap();
    fs::write(&echo, r#"{"then": "echo"}"#).unwrap();
    let common = ["--data-dir", &data, "--out", &copy, "--offline", "--mock"];
    let start = [
        &[
            "translate",
            &map,
            "--target",
            "ko_kr",
            "--model",
            "test/echo",
        ][..],
        &common,
        &[&dry],
    ]
    .concat();
    let (paused, _) = moru(&start);
    assert_eq!(paused["state"], "paused", "{paused}");
    assert_eq!(paused["map"], Value::Null);
    assert!(!Path::new(&copy).exists(), "half a map is no copy");
    let job = paused["job"].as_str().unwrap();
    let resume = [&["translate", "--resume", job][..], &common, &[&echo]].concat();
    let (done, _) = moru(&resume);
    assert_eq!(done["state"], "completed");
    assert_eq!(done["map"]["path"], copy.as_str());
    assert_eq!(files_below(Path::new(&map)), before, "the map is only read");

    // What failed is listed with its cause; everything else is translated.
    let withheld: BTreeMap<String, &str> = done["map"]["withheld"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            assert_eq!(row["status"], "failed", "{row}");
            let part = |name: &str| row["id"][name].as_str().unwrap();
            (
                format!("{}#{}", part("file"), part("key")),
                row["reasons"][0].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(done["stats"]["failed_entries"], withheld.len());
    let (tight, why) = withheld
        .iter()
        .find(|(place, _)| place.starts_with(sign))
        .unwrap();
    assert!(why.contains("too long for a sign"), "{why}");
    let translated = texts(Path::new(&copy));
    let (mut changed, mut kept) = (0, 0);
    // A sign's words can be on other lines now, each with its colour again.
    let words = |text: &str| {
        let mut plain = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '§' => drop(chars.next()),
                c if c.is_whitespace() => {}
                c => plain.push(c),
            }
        }
        plain
    };
    let expected: BTreeSet<String> = sources
        .iter()
        .map(|(place, text)| {
            if withheld.contains_key(place) {
                kept += 1;
                text.clone()
            } else {
                changed += 1;
                format!("ko_kr: {text}")
            }
        })
        .map(|text| words(&text))
        .collect();
    let found: BTreeSet<String> = translated.values().map(|text| words(text)).collect();
    assert_eq!(
        found.symmetric_difference(&expected).collect::<Vec<_>>(),
        [&""; 0]
    );
    assert!(changed > 1000 && kept == withheld.len(), "{changed} {kept}");

    // Review says why a row failed, refuses one that doesn't fit either, and
    // takes a shorter one, which the next copy has.
    let (file, key) = tight.split_once('#').unwrap();
    let review = |args: &[&str]| moru(&[&["review", job, "--data-dir", &data][..], args].concat());
    let (rows, _) = review(&["list", "--filter", "failed"]);
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"]["file"] == file && row["id"]["key"] == key)
        .unwrap();
    assert_eq!(row["status"], "failed");
    let edit = |text: &str| {
        fs::write(
            at("edits.json"),
            json!([{"id": row["id"], "text": text}]).to_string(),
        )
        .unwrap();
        let (preview, _) = review(&["edit", &at("edits.json")]);
        fs::write(at("preview.json"), preview.to_string()).unwrap();
        preview
    };
    let kept_codes: Vec<&str> = sources[tight]
        .split_whitespace()
        .filter(|word| word.contains(['§', '%']))
        .collect();
    let codes = kept_codes.join(" ");
    let refused = edit(&format!("{codes} {}", "가".repeat(60)));
    let issues = refused["changes"][0]["issues"].as_array().unwrap();
    let blocking: Vec<_> = issues
        .iter()
        .filter(|issue| issue["blocking"] == true)
        .collect();
    assert_eq!(blocking.len(), 1, "{refused}");
    assert_eq!(blocking[0]["code"], "file_format");
    let short = format!("{codes} 짧게");
    edit(&short);
    let (batch, ok) = review(&["apply", &at("preview.json")]);
    assert!(ok, "{batch}");
    let (again, ok) = review(&["export", &at("shared.zip")]);
    assert!(ok, "{again}");
    let still = again["withheld"]["rows"].as_array().unwrap();
    assert_eq!(still.len(), withheld.len() - 1);
    let zipped = texts(Path::new(&at("shared.zip")));
    assert!(zipped.values().any(|text| words(text) == words(&short)));

    // The translation alone, and from it the same copy again.
    let (exported, _) = review(&["export", &at("direct")]);
    let patch = at("ruins.moru-map");
    let (written, ok) = moru(&["map", "patch", job, "--data-dir", &data, "-o", &patch]);
    assert!(ok, "{written}");
    assert_eq!(written["withheld"], exported["withheld"]);
    assert_eq!(written["bytes"], fs::metadata(&patch).unwrap().len());
    let (applied, ok) = moru(&["map", "apply", &map, &patch, "-o", &at("applied")]);
    assert!(ok, "{applied}");
    assert_eq!(applied["unmatched"], 0, "{applied}");
    assert_eq!(applied["missing"].as_u64().unwrap() as usize, still.len());
    assert_eq!(applied["translated"], exported["translated"]);
    assert!(
        files_below(Path::new(&at("applied"))) == files_below(Path::new(&at("direct"))),
        "both copies are the same, byte for byte"
    );
    let print = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(["map", "fingerprint", &map])
        .output()
        .unwrap();
    let print = String::from_utf8(print.stdout).unwrap();
    assert_eq!(written["fingerprint"], print.trim());
    // A patch never takes another file's place.
    let again = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(["map", "patch", job, "--data-dir", &data, "-o", &patch])
        .output()
        .unwrap();
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("world-destination:"));

    // A name alone is one in the current folder.
    let here = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(["review", job, "export", "here", "--data-dir", &data])
        .current_dir(at(""))
        .output()
        .unwrap();
    assert!(here.status.success(), "{here:?}");
    assert!(Path::new(&at("here/level.dat")).is_file());

    // Its patch is what goes to moru.gg, which nobody answers for here.
    let sent = Command::new(env!("CARGO_BIN_EXE_moru"))
        .args(["publish", job, "--name", "Ruins", "--data-dir", &data])
        .args(["--web", "http://127.0.0.1:9"])
        .output()
        .unwrap();
    assert!(!sent.status.success());
    let error = String::from_utf8_lossy(&sent.stderr);
    assert!(error.contains("request upload slots"), "{error}");

    // The same map as it is shared, answered from the memory alone.
    let members: Vec<(String, &Vec<u8>)> = before
        .iter()
        .map(|(name, bytes)| (format!("Ruins/{name}"), bytes))
        .collect();
    let members: Vec<NewMember<'_>> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data,
            deflate: true,
        })
        .collect();
    fs::write(at("Ruins.zip"), write_zip(&members).unwrap()).unwrap();
    let (shared, _) = moru(&[
        "translate",
        &at("Ruins.zip"),
        "--target",
        "ko_kr",
        "--model",
        "test/echo",
        "--data-dir",
        &data,
        "--offline",
        "--mock",
        &echo,
    ]);
    assert_eq!(shared["state"], "completed");
    assert_eq!(
        shared["stats"]["tm_hits"],
        done["stats"]["translated_entries"]
    );
    let path = Path::new(shared["map"]["path"].as_str().unwrap());
    assert_eq!(path.file_name().unwrap(), "Ruins 한글패치.zip");
    assert_eq!(texts(path), translated);
}

/// The payload of an NBT compound with these tags, each by its type.
fn compound(tags: &[(u8, &str, &[u8])]) -> Vec<u8> {
    let mut nbt = Vec::new();
    for (kind, name, payload) in tags {
        nbt.extend([*kind, 0, name.len() as u8]);
        nbt.extend([name.as_bytes(), payload].concat());
    }
    nbt.push(0);
    nbt
}

fn write_nbt(path: &Path, root: &[(u8, &str, &[u8])]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = GzEncoder::new(fs::File::create(path).unwrap(), Compression::fast());
    file.write_all(&[&[10, 0, 0][..], &compound(root)].concat())
        .unwrap();
    file.finish().unwrap();
}

/// A `level.dat` that says Java 1.20.1.
fn write_level(map: &Path) {
    let version = 3465i32.to_be_bytes();
    let release = compound(&[(8, "Name", b"\0\x061.20.1")]);
    let level = compound(&[(3, "DataVersion", &version), (10, "Version", &release)]);
    write_nbt(&map.join("level.dat"), &[(10, "Data", &level)]);
}

/// Of a map's texts only those in its own language file need no copy of it.
#[test]
fn the_lines_of_a_maps_language_file_come_as_a_pack() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let at = |name: &str| root.join(name).to_str().unwrap().to_owned();
    let (map, data, echo) = (at("Moat"), at("data"), at("echo.json"));
    write_level(Path::new(&map));
    let function = root.join("Moat/datapacks/moat/data/moat/functions/open.mcfunction");
    fs::create_dir_all(function.parent().unwrap()).unwrap();
    fs::write(function, "say Mind the moat\n").unwrap();
    let member = |name, data| NewMember {
        name,
        data,
        deflate: true,
    };
    let own = write_zip(&[
        member(
            "assets/moat/lang/en_us.json",
            br#"{"moat.gate":"The gate","moat.bell":"The bell"}"#,
        ),
        member("assets/moat/textures/item/key.png", b"\x89PNG"),
    ]);
    fs::write(at("Moat/resources.zip"), own.unwrap()).unwrap();
    fs::write(&echo, r#"{"then": "echo"}"#).unwrap();

    let (scan, _) = moru(&["scan", &map, "--json"]);
    assert_eq!(scan["map"]["pack_rows"], 2);
    let model = ["--target", "ko_kr", "--model", "test/echo", "--data-dir"];
    let mock = ["--offline", "--mock", &echo, "--out", &at("copy")];
    let (done, _) = moru(&[&["translate", &map], &model[..], &[&data], &mock].concat());
    assert_eq!(done["map"]["translated"], 3, "{done}");
    let job = done["job"].as_str().unwrap();
    let pack = |out: &str| ["map", "pack", job, "--data-dir", &data, "-o", out].map(str::to_owned);
    let written = pack(&at("lines.zip"));
    let written: Vec<&str> = written.iter().map(String::as_str).collect();
    let (made, ok) = moru(&written);
    assert!(ok, "{made}");
    assert_eq!(
        (&made["translated"], &made["of"], &made["withheld"]["rows"]),
        (&json!(2), &json!(2), &json!([]))
    );
    let files = Archive::open(Path::new(&at("lines.zip")))
        .and_then(|mut pack| pack.files())
        .unwrap();
    let names: Vec<&str> = files.iter().map(|(name, ..)| name.as_str()).collect();
    let lines = "assets/moat/lang/ko_kr.json";
    assert_eq!(names, [lines, "pack.mcmeta", "pack.png"]);
    let lines: Value = serde_json::from_slice(&files[0].2).unwrap();
    assert_eq!(
        lines,
        json!({"moat.gate": "ko_kr: The gate", "moat.bell": "ko_kr: The bell"})
    );
    let about: Value = serde_json::from_slice(&files[1].2).unwrap();
    assert_eq!(about["pack"]["pack_format"], 15);
}

/// Its texts are translated all the same, and the picture stays as it is.
#[test]
fn a_picture_whose_font_cannot_be_had_names_the_font() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let at = |name: &str| root.join(name).to_str().unwrap().to_owned();
    let (map, data, copy) = (at("Gate"), at("data"), at("copy"));
    write_level(Path::new(&map));
    let cells: Vec<u8> = (0..128 * 128).map(|cell| 4 + (cell % 97) as u8).collect();
    let cells = [&(cells.len() as i32).to_be_bytes()[..], &cells].concat();
    let item = compound(&[(1, "locked", &[1]), (7, "colors", &cells)]);
    let picture = root.join("Gate/data/map_0.dat");
    write_nbt(&picture, &[(10, "data", &item)]);
    let function = "datapacks/gate/data/gate/functions/open.mcfunction";
    let commands = "tellraw @a {\"text\":\"Open the gate\"}\ngive @a filled_map{map:0}\n";
    fs::create_dir_all(root.join("Gate").join(function).parent().unwrap()).unwrap();
    fs::write(root.join("Gate").join(function), commands).unwrap();

    // What an earlier job read in it, so that no model has to look.
    let (listed, ok) = moru(&["map", "pictures", &map, "--out", &at("pictures")]);
    assert!(ok, "{listed}");
    let id = listed[0]["id"].as_str().unwrap();
    let words = json!({"text": "Way out", "box": [100, 100, 900, 300], "face": "brush", "color": "#000000"});
    let kept = root.join("data/pictures/test_echo");
    fs::create_dir_all(&kept).unwrap();
    let kept = kept.join(format!("{id}.json"));
    fs::write(kept, json!({"by": 2, "pieces": [words]}).to_string()).unwrap();
    fs::write(at("echo.json"), r#"{"then": "echo"}"#).unwrap();
    let (done, _) = moru(
        &[
            &[
                "translate",
                &map,
                "--target",
                "ko_kr",
                "--model",
                "test/echo",
            ][..],
            &["--data-dir", &data, "--out", &copy, "--offline", "--mock"],
            &[&at("echo.json")],
        ]
        .concat(),
    );
    assert_eq!(done["state"], "completed", "{done}");
    let made = &done["map"];
    assert_eq!(
        (&made["translated"], &made["pictures"]),
        (&json!(1), &json!(0))
    );
    let [left] = &made["withheld"]["rows"].as_array().unwrap()[..] else {
        panic!("{made}");
    };
    assert_eq!(left["id"]["key"], format!("{id}.0_text"));
    assert_eq!(
        left["reasons"],
        json!(["the font East Sea Dokdo could not be fetched: offline mode (--offline)"])
    );
    let copy = Path::new(&copy);
    assert_eq!(
        fs::read_to_string(copy.join(function)).unwrap(),
        commands.replace("Open the gate", "ko_kr: Open the gate")
    );
    assert_eq!(
        fs::read(copy.join("data/map_0.dat")).unwrap(),
        fs::read(picture).unwrap()
    );
}
