use super::*;
use crate::archive::Archive;

fn class(name: &str) -> Vec<u8> {
    const SAMPLE: &[u8] = include_bytes!("../../../tests/fixtures/code/sample.jar");
    let mut zip = Archive::from_bytes(SAMPLE.to_vec()).unwrap();
    zip.read(name).unwrap().unwrap()
}

fn texts<'a>(class: &ClassFile<'a>) -> Vec<Cow<'a, str>> {
    (0..=u16::MAX)
        .filter_map(|at| class.pool.text(at))
        .collect()
}

#[test]
fn a_class_is_read_with_its_code() {
    let bytes = class("sample/Ways.class");
    let ways = ClassFile::read(&bytes, |_| false).unwrap();
    assert_eq!(
        (ways.name, ways.superclass),
        ("sample/Ways", "java/lang/Object")
    );
    assert!(ways.fields.contains(&"LABELS"));
    let branches = ways
        .methods
        .iter()
        .find(|method| method.name == "throughBranches")
        .unwrap();
    let code = branches.code.as_ref().unwrap();
    assert!(!code.handlers.is_empty());
    assert!(!code.bytes.is_empty());
    // One after a long, and one with a letter that takes four bytes.
    assert!(texts(&ways).contains(&"Nothing new".into()));
    assert!(texts(&ways).contains(&"New record 🎉".into()));
    // A name is no text, though it is among the same constants.
    assert!(!texts(&ways).contains(&"throughBranches".into()));
}

#[test]
fn annotations_are_read_when_somebody_wants_them() {
    let bytes = class("sample/MixinDebugScreenOverlay.class");
    let mixin = "Lorg/spongepowered/asm/mixin/Mixin;";
    let read = ClassFile::read(&bytes, |desc| desc == mixin).unwrap();
    let into = read.annotations[0].values[0].1.each().next();
    assert!(matches!(
        into,
        Some(Value::Class(
            "Lnet/minecraft/client/gui/components/DebugScreenOverlay;"
        ))
    ));
    assert!(
        ClassFile::read(&bytes, |_| false)
            .unwrap()
            .annotations
            .is_empty()
    );
}

#[test]
fn a_file_that_ends_too_early_is_no_class() {
    let bytes = class("sample/Shown.class");
    for end in 0..bytes.len() {
        assert!(ClassFile::read(&bytes[..end], |_| true).is_none(), "{end}");
    }
    assert!(ClassFile::read(b"PK\x03\x04 and more", |_| true).is_none());
}
