use serde_json::json;

use super::*;
use crate::archive::{NewMember, write_zip};

/// Built from `tests/fixtures/code`: a mod for Java 17 with one class for
/// Java 8, and another mod in a jar inside it.
const SAMPLE: &[u8] = include_bytes!("../../../tests/fixtures/code/sample.jar");
/// The rows of it. The game mod's tests ask for a mark for each of them.
const ROWS: &str = include_str!("../../../tests/fixtures/code/texts.json");

fn sample() -> Archive<std::io::Cursor<Vec<u8>>> {
    Archive::from_bytes(SAMPLE.to_vec()).unwrap()
}

#[test]
fn every_text_on_its_way_to_the_screen_is_found_once() {
    let mods = find(&mut sample(), "en_us", &|| false).unwrap();
    let declared: Vec<_> = mods
        .iter()
        .map(|found| (&*found.id, found.version.as_deref(), &*found.jar))
        .collect();
    assert_eq!(
        declared,
        [
            ("sample", Some("1.2"), ""),
            ("inner", Some("0.3"), "META-INF/jarjar/inner.jar")
        ]
    );
    let rows: Vec<Value> = mods
        .iter()
        .flat_map(|found| {
            found.texts.iter().map(|text| {
                let mut row = json!(text);
                row["key"] = key(&found.id, &text.text).into();
                row
            })
        })
        .collect();
    let expected: Vec<Value> = serde_json::from_str(ROWS).unwrap();
    for (row, expected) in rows.iter().zip(&expected) {
        assert_eq!(row, expected);
    }
    assert_eq!(rows.len(), expected.len());
}

#[test]
fn every_text_the_code_uses_is_there_with_its_place() {
    let mut texts = Vec::new();
    written(&mut sample(), &mut |at| {
        texts.push([at.jar, at.class, at.method, at.text].map(str::to_owned));
    });
    for place in [
        // A line's key, which nobody sees.
        ["", "sample/Shown", "withALine", "sample.title"],
        // Joined with a value, which has a character of its own.
        ["", "sample/Shown", "joined", "Speed: \u{1}% RPM"],
        [
            "META-INF/jarjar/inner.jar",
            "inner/Inner",
            "text",
            "Said by the inner mod",
        ],
    ] {
        assert!(texts.iter().any(|text| *text == place), "{place:?}");
    }
}

/// Some mods ask for a line by the English itself.
#[test]
fn a_text_with_a_line_in_the_language_file_is_that_line() {
    const TEXT: &str = "Nobody wrote a line for this";
    let mut zip = sample();
    let mut files: Vec<(String, Vec<u8>)> = zip
        .names()
        .into_iter()
        .map(|name| (name.clone(), zip.read(&name).unwrap().unwrap()))
        .collect();
    let mut is_found = || {
        let members: Vec<NewMember> = files
            .iter()
            .map(|(name, data)| NewMember {
                name,
                data,
                deflate: true,
            })
            .collect();
        let mut zip = Archive::from_bytes(write_zip(&members).unwrap()).unwrap();
        let mods = find(&mut zip, "en_us", &|| false).unwrap();
        let is_found = mods[0].texts.iter().any(|text| text.text == TEXT);
        let lang = files
            .iter_mut()
            .find(|(name, _)| name.ends_with("/en_us.json"))
            .unwrap();
        lang.1 = serde_json::to_vec(&json!({TEXT: "Somebody did"})).unwrap();
        is_found
    };
    assert!(is_found());
    assert!(!is_found());
}

/// Whatever a jar holds, looking through it ends, and ends without a panic.
#[test]
fn broken_classes_are_no_reason_to_fail() {
    let mut zip = sample();
    let classes: Vec<(String, Vec<u8>)> = zip
        .names()
        .into_iter()
        .filter(|name| name.ends_with(".class"))
        .map(|name| (name.clone(), zip.read(&name).unwrap().unwrap()))
        .collect();
    let texts = |bytes: &[u8]| {
        let mut classes: Vec<&[u8]> = classes.iter().map(|(_, bytes)| &**bytes).collect();
        classes.push(bytes);
        let read: Vec<ClassFile> = classes
            .iter()
            .filter_map(|bytes| ClassFile::read(bytes, |_| true))
            .collect();
        flow::texts(&read, &|| false).unwrap().len()
    };
    for (_, whole) in &classes {
        for at in (0..whole.len()).step_by(3) {
            let mut bytes = whole.clone();
            bytes[at] = bytes[at].wrapping_add(1 + (at % 250) as u8);
            texts(&bytes);
            if at % 5 == 0 {
                texts(&whole[..at]);
            }
        }
    }
}

#[test]
fn looking_stops_when_asked() {
    assert!(find(&mut sample(), "en_us", &|| true).is_none());
}

#[test]
fn a_component_written_as_json_has_a_row_for_each_text() {
    let mut texts = Vec::new();
    let json = json!([
        "First, ",
        {"text": "second", "extra": [{"translate": "a.key", "fallback": "and third", "with": ["a value"]}],
         "hoverEvent": {"action": "show_text", "contents": "On the way"}, "color": "red"}
    ]);
    component_texts(&json, &mut texts);
    assert_eq!(
        texts,
        ["First, ", "second", "and third", "a value", "On the way"]
    );
}
