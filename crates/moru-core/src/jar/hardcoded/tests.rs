//! v1's precision cases, with class files built byte by byte.

use super::*;
use crate::archive::{NewMember, write_zip};
use crate::jar::class_file::fixtures::literal_class;

const BOOK_PAGE: &str = r#"{"text":"Entry #12\n\nThe captain went down to the seabed at dawn and has not come back up."}"#;

fn mod_jar(classes: &[(&str, Vec<u8>)], lang: Option<Value>) -> Archive<std::io::Cursor<Vec<u8>>> {
    let toml = "modLoader=\"javafml\"\n[[mods]]\nmodId=\"testmod\"\nversion=\"1.0\"\n";
    let lang = lang
        .unwrap_or_else(|| serde_json::json!({"item.testmod.thing": "Thing"}))
        .to_string();
    let mut members = vec![
        NewMember {
            name: "META-INF/mods.toml",
            data: toml.as_bytes(),
            deflate: true,
        },
        NewMember {
            name: "assets/testmod/lang/en_us.json",
            data: lang.as_bytes(),
            deflate: true,
        },
    ];
    for (name, body) in classes {
        members.push(NewMember {
            name,
            data: body,
            deflate: true,
        });
    }
    Archive::from_bytes(write_zip(&members).unwrap()).unwrap()
}

fn find(mut zip: Archive<std::io::Cursor<Vec<u8>>>) -> (Vec<HardcodedString>, usize) {
    find_hardcoded(&mut zip, "en_us", &|| false).unwrap()
}

// lang index: the three ways a literal legitimately matches the lang file

/// Verbatim from Occultism 1.20.1-1.158.0: the datagen literal carries
/// `%1$s`, the generated en_us.json the substituted colour.
const OCCULTISM_LANG: &str = "Familiar Rings consist of a [](item://occultism:soul_gem), that contains a [#](ad03fc)Djinni[#](), mounted on a ring.";
const OCCULTISM_LITERAL: &str = "Familiar Rings consist of a [](item://occultism:soul_gem), that contains a [#](%1$s)Djinni[#](), mounted on a ring.";

#[test]
fn lang_index_matches_exact_and_substring() {
    let lang = LangIndex::new([
        "Simple Value",
        "Monitoring kinetic information using the Speedometer",
    ]);
    assert!(lang.contains("Simple Value"));
    assert!(lang.contains("simple value"));
    // javac splits `"Monitoring … the " + name` into a fragment.
    assert!(lang.contains("Monitoring kinetic information using the"));
    assert!(!lang.contains("Something else entirely"));
}

#[test]
fn lang_index_matches_across_a_substituted_placeholder() {
    assert!(LangIndex::new([OCCULTISM_LANG]).contains(OCCULTISM_LITERAL));
}

/// Only the span before the first substitution compares, so an early
/// placeholder leaves too little to trust. That costs recall, never
/// precision: a person sees the candidate instead of it being dropped on a
/// 20-character coincidence.
#[test]
fn early_placeholder_leaves_too_little_to_match_on() {
    let lang = LangIndex::new(["Rings contain a spirit, mounted on a ring for the wearer"]);
    assert!(!lang.contains("Rings contain a %1$s, mounted on a ring for the wearer"));
}

#[test]
fn lang_index_substring_does_not_span_two_values() {
    let lang = LangIndex::new(["first value here", "second value here"]);
    assert!(!lang.contains("value herefirst"));
}

#[test]
fn own_packages_cover_the_bulk_and_exclude_a_vendored_tail() {
    let mut names: Vec<String> = (0..20)
        .map(|i| format!("com/example/mod/C{i}.class"))
        .collect();
    names.extend((0..5).map(|i| format!("blue/endless/jankson/J{i}.class")));
    assert_eq!(
        own_packages(names.iter().map(String::as_str), 3, 0.6),
        HashSet::from(["com/example/mod".to_owned()])
    );
}

// end-to-end detection

#[test]
fn component_literal_is_reported() {
    let (strings, count) = find(mod_jar(
        &[(
            "com/example/testmod/Books.class",
            literal_class(&[BOOK_PAGE]),
        )],
        None,
    ));
    assert_eq!(count, 1);
    assert_eq!(strings[0].kind, HardcodedKind::Component);
    assert!(strings[0].text.starts_with("Entry #12"));
    assert_eq!(strings[0].class_name, "com/example/testmod/Books.class");
}

/// The 47-of-49 case: logger messages, registry ids and NBT keys are what a
/// normal jar is full of, and none of them may be reported.
#[test]
fn ordinary_mod_reports_nothing() {
    let (strings, count) = find(mod_jar(
        &[(
            "com/example/testmod/Setup.class",
            literal_class(&[
                "Failed to register {} for mod {}",
                "testmod:copper_ingot",
                "net/minecraft/world/item/Item",
                "item.testmod.thing",
                "textures/gui/widget.png",
                "pages",
            ]),
        )],
        None,
    ));
    assert!(strings.is_empty());
    assert_eq!(count, 0);
}

/// The same page shipped through a lang key is translatable: this is what
/// separates two versions of one mod.
#[test]
fn string_already_in_lang_is_not_reported() {
    let (strings, _) = find(mod_jar(
        &[(
            "com/example/testmod/Books.class",
            literal_class(&[BOOK_PAGE]),
        )],
        Some(serde_json::json!({
            "book.testmod.page_1": "Entry #12\n\nThe captain went down to the seabed at dawn and has not come back up."
        })),
    ));
    assert!(strings.is_empty());
}

/// `{"translate": …}` refers to a lang key: the opposite of a hardcode, and
/// the shape a mod migrates to when it fixes one.
#[test]
fn translate_only_component_is_not_a_hardcode() {
    let (strings, _) = find(mod_jar(
        &[(
            "com/example/testmod/Books.class",
            literal_class(&[
                r#"{"translate":"book.testmod.page_%s"}"#,
                r#"{"color":"dark_green","translate":"book.testmod.accent"}"#,
            ]),
        )],
        None,
    ));
    assert!(strings.is_empty());
}

/// A datagen provider's literals become en_us.json: reporting them is the
/// highest-volume false positive there is.
#[test]
fn lang_provider_class_is_muted() {
    let (strings, _) = find(mod_jar(
        &[(
            "com/example/testmod/data/ENUSProvider.class",
            literal_class(&[BOOK_PAGE]),
        )],
        None,
    ));
    assert!(strings.is_empty());
}

#[test]
fn class_calling_a_language_provider_is_muted() {
    use crate::jar::class_file::fixtures::*;
    let provider = class_file(
        &[
            utf8(BOOK_PAGE),
            string(1),
            utf8("net/neoforged/neoforge/common/data/LanguageProvider"),
            class_entry(3),
            utf8("add"),
            name_and_type(5),
            methodref(4, 6),
        ],
        &[0x00, 0x21],
    );
    let (strings, _) = find(mod_jar(
        &[("com/example/testmod/data/Pages.class", provider)],
        None,
    ));
    assert!(strings.is_empty());
}

/// Text belonging to a shaded library is not the pack's to fix.
#[test]
fn vendored_package_is_muted() {
    let mut classes: Vec<(String, Vec<u8>)> = (0..10)
        .map(|i| {
            (
                format!("com/example/testmod/C{i}.class"),
                literal_class(&["item.testmod.thing"]),
            )
        })
        .collect();
    classes.push((
        "blue/endless/jankson/Parser.class".to_owned(),
        literal_class(&[BOOK_PAGE]),
    ));
    let classes: Vec<(&str, Vec<u8>)> = classes
        .iter()
        .map(|(name, body)| (name.as_str(), body.clone()))
        .collect();
    let (strings, _) = find(mod_jar(&classes, None));
    assert!(strings.is_empty());
}

/// "Pillagers Ship Logbook" is indistinguishable from an internal constant
/// alone, so it is trusted only inside a class proven to hardcode. Single
/// words stay out: they are the NBT keys beside book text in that class.
#[test]
fn associated_labels_ride_along_only_in_a_proven_class() {
    let (strings, count) = find(mod_jar(
        &[
            (
                "com/example/testmod/Books.class",
                literal_class(&[
                    BOOK_PAGE,
                    "Pillagers Ship Logbook",
                    "title",
                    "author",
                    "pages",
                    "Unknown",
                    "item.testmod.logbook",
                ]),
            ),
            // The same kind of label in an ordinary class: no hit, no trust.
            (
                "com/example/testmod/Registry.class",
                literal_class(&["Pillagers Outpost Logbook"]),
            ),
        ],
        None,
    ));
    let kinds: HashMap<_, _> = strings
        .iter()
        .map(|found| (found.text.as_str(), found.kind))
        .collect();
    assert_eq!(
        kinds.get("Pillagers Ship Logbook"),
        Some(&HardcodedKind::Associated)
    );
    assert!(!kinds.contains_key("Pillagers Outpost Logbook"));
    for noise in [
        "title",
        "author",
        "pages",
        "Unknown",
        "item.testmod.logbook",
    ] {
        assert!(!kinds.contains_key(noise), "{noise}");
    }
    // Components come first.
    assert_eq!(strings[0].kind, HardcodedKind::Component);
    assert_eq!(count, 2);
}

/// Data-only mods are common and have nothing to parse.
#[test]
fn jar_without_classes_is_skipped() {
    assert_eq!(find(mod_jar(&[], None)), (Vec::new(), 0));
}

/// One bad entry must not cost the real hit in the next class.
#[test]
fn unparseable_class_does_not_sink_the_jar() {
    let (_, count) = find(mod_jar(
        &[
            (
                "com/example/testmod/Broken.class",
                br#"not a class file "text" at all"#.to_vec(),
            ),
            (
                "com/example/testmod/Books.class",
                literal_class(&[BOOK_PAGE]),
            ),
        ],
        None,
    ));
    assert_eq!(count, 1);
}

#[test]
fn unparseable_component_keeps_its_text_payloads() {
    // A concatenation template does not parse as JSON; its text parts do.
    let template = "{\"text\":\"The ancient guardian \"} \u{1}{\"text\":\" awakens below\"}";
    let (strings, _) = find(mod_jar(
        &[("com/example/testmod/Boss.class", literal_class(&[template]))],
        None,
    ));
    assert_eq!(strings[0].text, "The ancient guardian  awakens below");
}

#[test]
fn hover_text_and_extra_are_part_of_the_display_text() {
    let value = serde_json::json!({
        "text": "Click ",
        "extra": [{"text": "here"}, " now"],
        "hoverEvent": {"action": "show_text", "contents": {"text": "Opens the guide"}}
    });
    assert_eq!(component_text(&value), "Click here now Opens the guide");
    let legacy = serde_json::json!({"text": "a", "hoverEvent": {"contents": null, "value": "b"}});
    assert_eq!(component_text(&legacy), "a");
}

#[test]
fn per_mod_ceiling_keeps_the_real_count() {
    let pages: Vec<String> = (0..MAX_STRINGS_PER_MOD + 5)
        .map(|i| format!(r#"{{"text":"Logbook page number {i} tells the story"}}"#))
        .collect();
    let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
    let (strings, count) = find(mod_jar(
        &[("com/example/testmod/Books.class", literal_class(&pages))],
        None,
    ));
    assert_eq!(strings.len(), MAX_STRINGS_PER_MOD);
    assert_eq!(count, MAX_STRINGS_PER_MOD + 5);
}

#[test]
fn interruption_stops_the_jar() {
    let mut zip = mod_jar(
        &[(
            "com/example/testmod/Books.class",
            literal_class(&[BOOK_PAGE]),
        )],
        None,
    );
    assert_eq!(find_hardcoded(&mut zip, "en_us", &|| true), None);
}

#[test]
fn declared_version_reads_the_loader_metadata() {
    let mut zip = mod_jar(&[], None);
    assert_eq!(
        declared_version(&mut zip, "testmod").as_deref(),
        Some("1.0")
    );
    let toml = "[[mods]]\nmodId=\"jarversion\"\nversion=\"${file.jarVersion}\"\n";
    let manifest = "Manifest-Version: 1.0\r\nImplementation-Version: 2.4.1\r\n";
    let mut zip = Archive::from_bytes(
        write_zip(&[
            NewMember {
                name: "META-INF/mods.toml",
                data: toml.as_bytes(),
                deflate: false,
            },
            NewMember {
                name: "META-INF/MANIFEST.MF",
                data: manifest.as_bytes(),
                deflate: false,
            },
        ])
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        declared_version(&mut zip, "jarversion").as_deref(),
        Some("2.4.1")
    );
    let fabric = r#"{"id": "fab", "version": "0.5.0+1.20.1"}"#;
    let mut zip = Archive::from_bytes(
        write_zip(&[NewMember {
            name: "fabric.mod.json",
            data: fabric.as_bytes(),
            deflate: false,
        }])
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        declared_version(&mut zip, "fab").as_deref(),
        Some("0.5.0+1.20.1")
    );
    assert_eq!(declared_version(&mut zip, "other"), None);
}
