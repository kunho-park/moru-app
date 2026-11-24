//! Ports of `tests/test_scanner_pack_roots.py`,
//! `test_scanner_locale_boundaries.py`, `test_scanner_mod_blacklist.py`
//! and `test_scanner_resource_overrides.py`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::*;
use crate::zipfile::{NewMember, STORED, write_archive};

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn zip(path: &Path, members: &[(&str, &str)]) {
    let members: Vec<NewMember<'_>> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            method: STORED,
            data: data.as_bytes(),
        })
        .collect();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, write_archive(&members).unwrap()).unwrap();
}

fn scan(modpack: &Path, blacklist: &[&str]) -> ScanResult {
    let blacklist: Vec<String> = blacklist.iter().map(|s| (*s).to_owned()).collect();
    scan_modpack(modpack.to_str().unwrap(), "en_us", "ko_kr", &blacklist).unwrap()
}

fn namespaces(result: &ScanResult, mods_only: bool) -> BTreeSet<String> {
    result
        .translation_files
        .iter()
        .filter(|file| !mods_only || file.file_type == "mod")
        .filter_map(|file| {
            let parts = pypath::parts(&file.input_path);
            let index = parts.iter().position(|part| part == "assets")?;
            parts.get(index + 1).cloned()
        })
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

const LANG: &str = r#"{"smoke.key": "Hello"}"#;

#[test]
fn loose_packs_found_in_every_pack_root() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    let mut expected = BTreeSet::new();
    for (rel_root, file_type) in PACK_ROOTS {
        if file_type != "resourcepacks" {
            continue;
        }
        let namespace = rel_root.replace('/', "_");
        write(
            &modpack
                .join(rel_root)
                .join(format!("Pack/assets/{namespace}/lang/en_us.json")),
            LANG,
        );
        expected.insert(namespace);
    }
    assert_eq!(namespaces(&scan(&modpack, &[]), false), expected);
}

#[test]
fn zipped_pack_roots_are_extracted_once_per_root() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    zip(
        &modpack.join("openloader/resources/Pack.zip"),
        &[("assets/fromopenloader/lang/en_us.json", LANG)],
    );
    zip(
        &modpack.join("paxi/resourcepacks/Pack.zip"),
        &[("assets/frompaxi/lang/en_us.json", LANG)],
    );
    let result = scan(&modpack, &[]);
    assert!(set(&["fromopenloader", "frompaxi"]).is_subset(&namespaces(&result, false)));
    assert!(modpack.join(".mct_cache/resourcepacks").is_dir());
    for file in &result.translation_files {
        assert_eq!(file.file_type, "resourcepacks");
    }
}

#[test]
fn roman_numeral_chapters_all_survive_pairing() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    let names = ["act_0", "act_i", "act_ii", "act_iii", "act_iv", "act_v"];
    for name in names {
        write(
            &modpack.join(format!("config/ftbquests/quests/chapters/{name}.snbt")),
            &format!("{{\n\tfilename: \"{name}\"\n}}\n"),
        );
    }
    let result = scan(&modpack, &[]);
    let found: BTreeSet<String> = result
        .all_translation_pairs()
        .map(|pair| pypath::name(&pair.source_path))
        .collect();
    assert_eq!(
        found,
        names.iter().map(|name| format!("{name}.snbt")).collect()
    );
}

#[test]
fn base_path_keeps_roman_numeral_files_distinct() {
    assert_ne!(
        base_path("config/ftbquests/quests/chapters/act_ii.snbt"),
        base_path("config/ftbquests/quests/chapters/act_iv.snbt")
    );
    assert_eq!(
        base_path("assets/mod/lang/en_us.json"),
        base_path("assets/mod/lang/ko_kr.json")
    );
    assert_eq!(
        base_path("patchouli_books/almanac/en_us/entries/apple.json"),
        base_path("patchouli_books/almanac/ko_kr/entries/apple.json")
    );
    assert_eq!(
        base_path("config/foo_en_us.json"),
        base_path("config/foo_ko_kr.json")
    );
}

#[test]
fn locale_classification_ignores_mid_word_chunks() {
    assert!(!path_has_locale("config/quests/tako_kraken.json", "ko_kr"));
    assert!(!path_has_locale("config/chapters/act_ii.snbt", "ct_ii"));
    assert!(path_has_locale("assets/mod/lang/ko_kr.json", "ko_kr"));
    assert!(path_has_locale("books/guide/ko_kr/page.json", "ko_kr"));
    assert!(path_has_locale("config/foo_ko_kr.json", "ko_kr"));
}

#[test]
fn lang_pairing_still_works_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    let lang = modpack.join("kubejs/assets/testmod/lang");
    write(&lang.join("en_us.json"), r#"{"item.testmod.gem": "Gem"}"#);
    write(&lang.join("ko_kr.json"), r#"{"item.testmod.gem": "보석"}"#);
    let result = scan(&modpack, &[]);
    assert_eq!(result.total_paired, 1);
    let pair = &result.paired_files[0];
    assert_eq!(pypath::name(&pair.source_path), "en_us.json");
    assert_eq!(
        pypath::name(pair.target_path.as_deref().unwrap()),
        "ko_kr.json"
    );
    assert_eq!(
        (pair.namespace.as_str(), pair.mod_id.as_str()),
        ("testmod", "testmod")
    );
}

fn mod_jar(path: &Path, mod_id: Option<&str>, metadata: &str, namespace: Option<&str>) {
    let namespace = namespace.or(mod_id).unwrap_or("anon");
    let lang = format!(r#"{{"item.{namespace}.thing": "Thing"}}"#);
    let lang_name = format!("assets/{namespace}/lang/en_us.json");
    let mut members = vec![(lang_name.as_str(), lang.as_str())];
    let meta;
    if let Some(id) = mod_id {
        meta = match metadata {
            "forge" => (
                "META-INF/mods.toml",
                format!("modLoader=\"javafml\"\n[[mods]]\nmodId=\"{id}\"\nversion=\"1.0\"\n"),
            ),
            "neoforge" => (
                "META-INF/neoforge.mods.toml",
                format!("[[mods]]\nmodId=\"{id}\"\n"),
            ),
            "flat_toml" => ("META-INF/mods.toml", format!("modId=\"{id}\"\n")),
            "fabric" => (
                "fabric.mod.json",
                format!(r#"{{"id": "{id}", "version": "1"}}"#),
            ),
            "quilt" => (
                "quilt.mod.json",
                format!(r#"{{"quilt_loader": {{"id": "{id}"}}}}"#),
            ),
            "legacy" => (
                "mcmod.info",
                format!(r#"[{{"modid": "{id}", "name": "{id}"}}]"#),
            ),
            other => panic!("unknown metadata flavour {other}"),
        };
        members.push((meta.0, meta.1.as_str()));
    }
    zip(path, &members);
}

#[test]
fn no_blacklist_scans_every_mod() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    mod_jar(
        &modpack.join("mods/jade-1.20.1-forge.jar"),
        Some("jade"),
        "forge",
        None,
    );
    mod_jar(
        &modpack.join("mods/content-mod.jar"),
        Some("contentmod"),
        "forge",
        None,
    );
    let result = scan(&modpack, &[]);
    assert_eq!(namespaces(&result, true), set(&["jade", "contentmod"]));
    assert!(result.excluded_mods.is_empty());
}

#[test]
fn blacklisted_mod_contributes_no_files() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    mod_jar(
        &modpack.join("mods/jade-1.20.1-forge-11.6.1.jar"),
        Some("jade"),
        "forge",
        None,
    );
    mod_jar(
        &modpack.join("mods/content-mod.jar"),
        Some("contentmod"),
        "forge",
        None,
    );
    let result = scan(&modpack, &["jade"]);
    assert_eq!(namespaces(&result, true), set(&["contentmod"]));
    assert_eq!(
        result.excluded_mods,
        [ExcludedMod {
            mod_id: "jade".to_owned(),
            jar_name: "jade-1.20.1-forge-11.6.1.jar".to_owned()
        }]
    );
    assert!(
        !modpack
            .join(".mct_cache/extracted/jade-1.20.1-forge-11.6.1.jar")
            .exists()
    );
}

#[test]
fn matching_follows_the_declared_id_not_the_file_name() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    mod_jar(
        &modpack.join("mods/Jade-1.20.1-forge-11.6.1.jar"),
        Some("jade"),
        "forge",
        Some("jade"),
    );
    mod_jar(
        &modpack.join("mods/jade_1.20.1.jar"),
        Some("jade"),
        "forge",
        Some("jade2"),
    );
    mod_jar(
        &modpack.join("mods/jade-addons-forge.jar"),
        Some("jadeaddons"),
        "forge",
        None,
    );
    let result = scan(&modpack, &["jade"]);
    let excluded: BTreeSet<String> = result
        .excluded_mods
        .iter()
        .map(|m| m.jar_name.clone())
        .collect();
    assert_eq!(
        excluded,
        set(&["Jade-1.20.1-forge-11.6.1.jar", "jade_1.20.1.jar"])
    );
    assert_eq!(namespaces(&result, true), set(&["jadeaddons"]));
}

#[test]
fn every_loader_metadata_flavour_is_read() {
    for metadata in [
        "forge",
        "neoforge",
        "flat_toml",
        "fabric",
        "quilt",
        "legacy",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let modpack = tmp.path().join("modpack");
        mod_jar(
            &modpack.join("mods/opt.jar"),
            Some("modernfix"),
            metadata,
            None,
        );
        let result = scan(&modpack, &["modernfix"]);
        let ids: Vec<&str> = result
            .excluded_mods
            .iter()
            .map(|m| m.mod_id.as_str())
            .collect();
        assert_eq!(ids, ["modernfix"], "{metadata}");
    }
}

#[test]
fn metadata_less_jar_falls_back_to_asset_namespace_and_spelling_is_relaxed() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    mod_jar(
        &modpack.join("mods/bare.jar"),
        None,
        "forge",
        Some("clumps"),
    );
    mod_jar(
        &modpack.join("mods/ec.jar"),
        Some("entityculling"),
        "fabric",
        None,
    );
    mod_jar(
        &modpack.join("mods/sdl.jar"),
        Some("sodiumdynamiclights"),
        "fabric",
        None,
    );
    let result = scan(&modpack, &["clumps", "Entity Culling", "sodium"]);
    let ids: BTreeSet<String> = result
        .excluded_mods
        .iter()
        .map(|m| m.mod_id.clone())
        .collect();
    assert_eq!(ids, set(&["clumps", "entityculling"]));
    assert_eq!(namespaces(&result, true), set(&["sodiumdynamiclights"]));
}

#[test]
fn normalize_keeps_distinct_ids_distinct() {
    assert_eq!(
        normalize_mod_id("Entity Culling"),
        normalize_mod_id("entityculling")
    );
    assert_eq!(
        normalize_mod_id("Modern-Fix"),
        normalize_mod_id("modernfix")
    );
    assert_eq!(
        normalize_mod_id("archers_expansion"),
        normalize_mod_id("ArchersExpansion")
    );
    assert_ne!(
        normalize_mod_id("sodium"),
        normalize_mod_id("sodiumdynamiclights")
    );
}

#[test]
fn mod_names_follow_v1() {
    assert_eq!(clean_mod_name("Jade-1.20.1-forge-11.6.1.jar"), "Jade");
    assert_eq!(clean_mod_name("jade_1.20.1.jar"), "jade");
    assert_eq!(
        clean_mod_name("archers-expansion-1.2.3-forge.jar"),
        "archers-expansion"
    );
    assert_eq!(clean_mod_name("x-qu\u{130}lt.jar"), "x");
    assert_eq!(mod_category("my_cool-mod-1.0.jar"), "Mod: My Cool");
}

const KEY: &str = "item.archers_expansion.deadeye_spell_book";
const JAR: &str = "archers-expansion-1.2.3-forge.jar";

fn overrides_mod(modpack: &Path, extra: &str) {
    let lang = format!("{{\n  \"{KEY}\": \"Bounty List\"{extra}\n}}");
    zip(
        &modpack.join("mods").join(JAR),
        &[
            (
                "META-INF/mods.toml",
                "[[mods]]\nmodId=\"archers_expansion\"\n",
            ),
            ("assets/archers_expansion/lang/en_us.json", &lang),
        ],
    );
}

fn pack_zip(path: &Path, value: &str, namespace: &str) {
    let lang = format!(r#"{{"{KEY}": "{value}"}}"#);
    zip(
        path,
        &[
            ("pack.mcmeta", r#"{"pack": {"pack_format": 15}}"#),
            (&format!("assets/{namespace}/lang/en_us.json"), &lang),
        ],
    );
}

fn options(path: &Path, enabled: &[&str]) {
    let list = enabled
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    write(
        path,
        &format!(
            "version:3465\nresourcePacks:[{list}]\nincompatibleResourcePacks:[{list}]\nlang:en_us\n"
        ),
    );
}

fn extracted_source(modpack: &Path) -> Entries {
    let path = modpack
        .join(".mct_cache/extracted")
        .join(JAR)
        .join("assets/archers_expansion/lang/en_us.json");
    crate::parsers::json::parse_file(&path).unwrap()
}

use crate::parsers::Entries;

fn overrides_summary(result: &ScanResult) -> Vec<(&str, usize)> {
    result
        .source_overrides
        .iter()
        .map(|o| (o.pack.as_str(), o.keys))
        .collect()
}

#[test]
fn without_options_txt_the_source_text_is_the_mods_own() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    overrides_mod(&modpack, "");
    pack_zip(
        &modpack.join("resourcepacks/Renamer.zip"),
        "Alnilam's Sight",
        "archers_expansion",
    );
    let result = scan(&modpack, &[]);
    assert_eq!(extracted_source(&modpack)[KEY], "Bounty List");
    assert!(result.source_overrides.is_empty());
}

#[test]
fn enabled_pack_replaces_the_source_string_and_later_packs_win() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    overrides_mod(
        &modpack,
        ",\n  \"item.archers_expansion.plain\": \"Plain Bow\"",
    );
    pack_zip(
        &modpack.join("resourcepacks/Low.zip"),
        "Overridden Once",
        "archers_expansion",
    );
    pack_zip(
        &modpack.join("resourcepacks/High.zip"),
        "Alnilam's Sight",
        "archers_expansion",
    );
    options(
        &modpack.join("options.txt"),
        &[
            "vanilla",
            "fabric",
            "file/Deleted.zip",
            "file/Low.zip",
            "file/High.zip",
        ],
    );
    let result = scan(&modpack, &[]);
    let source = extracted_source(&modpack);
    assert_eq!(source[KEY], "Alnilam's Sight");
    assert_eq!(source["item.archers_expansion.plain"], "Plain Bow");
    assert_eq!(overrides_summary(&result), [("High.zip", 1)]);
}

#[test]
fn unpacked_pack_directory_and_shipped_defaults_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    overrides_mod(&modpack, "");
    write(
        &modpack.join("resourcepacks/Loose/assets/archers_expansion/lang/en_us.json"),
        &format!(r#"{{"{KEY}": "Alnilam's Sight"}}"#),
    );
    options(
        &modpack.join("configureddefaults/options.txt"),
        &["file/Loose"],
    );
    let result = scan(&modpack, &[]);
    assert_eq!(extracted_source(&modpack)[KEY], "Alnilam's Sight");
    assert_eq!(overrides_summary(&result), [("Loose", 1)]);
}

#[test]
fn pack_entry_for_another_namespace_is_not_applied() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    overrides_mod(&modpack, "");
    pack_zip(
        &modpack.join("resourcepacks/Other.zip"),
        "Wrong Namespace",
        "someothermod",
    );
    options(&modpack.join("options.txt"), &["file/Other.zip"]);
    let result = scan(&modpack, &[]);
    assert_eq!(extracted_source(&modpack)[KEY], "Bounty List");
    assert!(result.source_overrides.is_empty());
}

#[test]
fn legacy_lang_pack_overrides_a_legacy_lang_mod() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    zip(
        &modpack.join("mods/legacy-mod.jar"),
        &[
            ("mcmod.info", r#"[{"modid": "legacymod"}]"#),
            (
                "assets/legacymod/lang/en_us.lang",
                "# a comment\nitem.legacymod.wand.name=Copper Wand\nitem.legacymod.rod.name=Rod\n",
            ),
        ],
    );
    zip(
        &modpack.join("resourcepacks/Legacy.zip"),
        &[(
            "assets/legacymod/lang/en_us.lang",
            "item.legacymod.wand.name=Brass Wand\n",
        )],
    );
    options(&modpack.join("options.txt"), &["file/Legacy.zip"]);
    let result = scan(&modpack, &[]);
    let extracted = fs::read_to_string(
        modpack.join(".mct_cache/extracted/legacy-mod.jar/assets/legacymod/lang/en_us.lang"),
    )
    .unwrap();
    assert!(extracted.contains("item.legacymod.wand.name=Brass Wand"));
    assert!(extracted.contains("item.legacymod.rod.name=Rod"));
    assert_eq!(overrides_summary(&result), [("Legacy.zip", 1)]);
}
