use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::*;
use crate::archive::{NewMember, write_zip};

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn zip(path: &Path, members: &[(&str, &str)]) {
    let members: Vec<NewMember<'_>> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data: data.as_bytes(),
            deflate: false,
        })
        .collect();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, write_zip(&members).unwrap()).unwrap();
}

fn scan(modpack: &Path, blacklist: &[&str]) -> ScanResult {
    let blacklist: Vec<String> = blacklist.iter().map(|s| (*s).to_owned()).collect();
    scan_modpack(modpack, "en_us", "ko_kr", &blacklist).unwrap()
}

fn namespaces(result: &ScanResult, mods_only: bool) -> BTreeSet<String> {
    result
        .translation_files
        .iter()
        .filter(|file| !mods_only || file.file_type == "mod")
        .filter_map(|file| {
            let parts: Vec<&str> = file.input_path.split('/').collect();
            let index = parts.iter().position(|&part| part == "assets")?;
            parts.get(index + 1).map(|&ns| ns.to_owned())
        })
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn name(path: &str) -> &str {
    handlers::file_name(path)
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
fn zipped_packs_are_read_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    zip(
        &modpack.join("openloader/resources/Pack.zip"),
        &[
            ("assets/fromopenloader/lang/en_us.json", LANG),
            (".hidden/assets/x/lang/en_us.json", LANG),
        ],
    );
    zip(
        &modpack.join("paxi/resourcepacks/Pack.zip"),
        &[("assets/frompaxi/lang/en_us.json", LANG)],
    );
    let result = scan(&modpack, &[]);
    let paths: Vec<&str> = result
        .translation_files
        .iter()
        .map(|f| f.input_path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "openloader/resources/Pack.zip!/assets/fromopenloader/lang/en_us.json",
            "paxi/resourcepacks/Pack.zip!/assets/frompaxi/lang/en_us.json",
        ]
    );
    for file in &result.translation_files {
        assert_eq!(file.file_type, "resourcepacks");
        assert_eq!(file.entries.as_ref().unwrap()["smoke.key"], "Hello");
    }
}

#[test]
fn roman_numeral_chapters_all_survive_pairing() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    let names = ["act_0", "act_i", "act_ii", "act_iii", "act_iv", "act_v"];
    for chapter in names {
        write(
            &modpack.join(format!("config/ftbquests/quests/chapters/{chapter}.snbt")),
            &format!("{{\n\tfilename: \"{chapter}\"\n}}\n"),
        );
    }
    let result = scan(&modpack, &[]);
    let found: BTreeSet<String> = result
        .all_translation_pairs()
        .map(|pair| name(&pair.source_path).to_owned())
        .collect();
    assert_eq!(
        found,
        names
            .iter()
            .map(|chapter| format!("{chapter}.snbt"))
            .collect()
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
    assert_eq!(pair.source_path, "kubejs/assets/testmod/lang/en_us.json");
    assert_eq!(
        pair.target_path.as_deref(),
        Some("kubejs/assets/testmod/lang/ko_kr.json")
    );
    assert_eq!(
        (pair.namespace.as_str(), pair.mod_id.as_str()),
        ("testmod", "testmod")
    );
}

#[test]
fn language_slots_pair_regionless_and_script_locales_without_renaming_a_namespace() {
    let tmp = tempfile::tempdir().unwrap();
    let lang = tmp.path().join("kubejs/assets/bar/lang");
    for locale in ["bar", "be_latn", "tok", "en_us"] {
        write(&lang.join(format!("{locale}.json")), LANG);
    }
    let result = Scanner::new("bar", "be_latn", &[])
        .scan(tmp.path())
        .unwrap();
    assert_eq!(
        (
            result.total_source_files,
            result.total_target_files,
            result.total_paired
        ),
        (1, 1, 1)
    );
    let pair = &result.paired_files[0];
    assert_eq!(pair.source_path, "kubejs/assets/bar/lang/bar.json");
    let expected = "kubejs/assets/bar/lang/be_latn.json";
    assert_eq!(pair.target_path.as_deref(), Some(expected));
    assert_eq!(
        crate::output::replace_locale_in_path(&pair.source_path, "bar", "be_latn", true),
        expected
    );
}

#[test]
fn file_hashes_cover_the_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    write(&modpack.join("kubejs/assets/a/lang/en_us.json"), LANG);
    let result = scan(&modpack, &[]);
    assert_eq!(result.translation_files[0].hash, xxh3_64(LANG.as_bytes()));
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
    assert!(
        result
            .file("mods/content-mod.jar!/assets/contentmod/lang/en_us.json")
            .is_some()
    );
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
fn mod_names_drop_loader_and_version_tags() {
    assert_eq!(clean_mod_name("Jade-1.20.1-forge-11.6.1.jar"), "Jade");
    assert_eq!(clean_mod_name("jade_1.20.1.jar"), "jade");
    assert_eq!(
        clean_mod_name("archers-expansion-1.2.3-forge.jar"),
        "archers-expansion"
    );
    assert_eq!(clean_mod_name("x-QUILT.jar"), "x");
    assert_eq!(mod_category("my_cool-mod-1.0.jar"), "Mod: My Cool");
}

const KEY: &str = "item.archers_expansion.deadeye_spell_book";
const JAR: &str = "archers-expansion-1.2.3-forge.jar";
const JAR_LANG: &str =
    "mods/archers-expansion-1.2.3-forge.jar!/assets/archers_expansion/lang/en_us.json";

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
        .map(|pack| format!("\"{pack}\""))
        .collect::<Vec<_>>()
        .join(", ");
    write(
        path,
        &format!(
            "version:3465\nresourcePacks:[{list}]\nincompatibleResourcePacks:[{list}]\nlang:en_us\n"
        ),
    );
}

fn source_entries<'a>(result: &'a ScanResult, path: &str) -> &'a Entries {
    result.file(path).unwrap().entries.as_ref().unwrap()
}

fn pair_for<'a>(scan: &'a ScanResult, path: &str) -> &'a LanguageFilePair {
    scan.all_translation_pairs()
        .find(|pair| pair.source_path == path)
        .unwrap()
}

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
    assert_eq!(source_entries(&result, JAR_LANG)[KEY], "Bounty List");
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
    let source = source_entries(&result, JAR_LANG);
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
    assert_eq!(source_entries(&result, JAR_LANG)[KEY], "Alnilam's Sight");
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
    assert_eq!(source_entries(&result, JAR_LANG)[KEY], "Bounty List");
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
    let source = source_entries(
        &result,
        "mods/legacy-mod.jar!/assets/legacymod/lang/en_us.lang",
    );
    assert_eq!(
        source.iter().collect::<Vec<_>>(),
        [
            (
                &"item.legacymod.wand.name".to_owned(),
                &"Brass Wand".to_owned()
            ),
            (&"item.legacymod.rod.name".to_owned(), &"Rod".to_owned()),
        ]
    );
    assert_eq!(overrides_summary(&result), [("Legacy.zip", 1)]);
}

#[test]
fn enabled_target_only_packs_override_jar_korean_per_key() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path();
    zip(
        &modpack.join("mods/demo.jar"),
        &[
            (
                "assets/demo/lang/en_us.json",
                r#"{"shipped":"Shipped","low":"Low","high":"High","copy":"Copy","blank":"Blank","missing":"Missing"}"#,
            ),
            (
                "assets/demo/lang/ko_kr.json",
                r#"{"shipped":"제작자 번역","high":"모드 번역","copy":"복사 아님","blank":"빈 값 아님"}"#,
            ),
        ],
    );
    zip(
        &modpack.join("resourcepacks/Z-low.zip"),
        &[
            (
                "assets/demo/lang/ko_kr.json",
                r#"{"low":"낮은 팩","high":"낮은 우선순위","blank":"낮은 팩 번역"}"#,
            ),
            (
                "assets/other/lang/ko_kr.json",
                r#"{"missing":"다른 네임스페이스"}"#,
            ),
        ],
    );
    write(
        &modpack.join("resourcepacks/A-high/assets/demo/lang/ko_kr.json"),
        r#"{"high":"높은 우선순위","copy":"Copy","blank":""}"#,
    );
    write(
        &modpack.join("resourcepacks/A-high/assets/demo/lang/ko_kr.lang"),
        "missing=다른 파일 형식\n",
    );
    write(
        &modpack.join("resourcepacks/Disabled/assets/demo/lang/ko_kr.json"),
        r#"{"high":"꺼진 팩","missing":"꺼진 팩 번역"}"#,
    );
    write(
        &modpack.join("resourcepacks/vanilla/assets/demo/lang/ko_kr.json"),
        r#"{"missing":"바닐라가 아닌 꺼진 팩"}"#,
    );
    write(
        &modpack.join("config/other/assets/demo/lang/ko_kr.json"),
        r#"{"missing":"임의 설정 파일"}"#,
    );
    options(
        &modpack.join("options.txt"),
        &["vanilla", "file/Z-low.zip", "file/A-high"],
    );

    let before = crate::golden::tree_bytes(modpack).unwrap();
    let result = scan(modpack, &[]);
    let pair = pair_for(&result, "mods/demo.jar!/assets/demo/lang/en_us.json");
    let existing = result.target_entries(pair);
    assert_eq!(existing["shipped"], "제작자 번역");
    assert_eq!(existing["low"], "낮은 팩");
    assert_eq!(existing["high"], "높은 우선순위");
    assert_eq!(existing["copy"], "Copy");
    assert_eq!(existing["blank"], "");
    assert!(!existing.contains_key("missing"));
    assert_eq!(
        source_entries(&result, "mods/demo.jar!/assets/demo/lang/ko_kr.json")["high"],
        "모드 번역"
    );
    assert_eq!(crate::golden::tree_bytes(modpack).unwrap(), before);
}

#[test]
fn active_layer_owns_duplicate_sources_and_optional_keys_cannot_shadow_it() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path();
    zip(
        &modpack.join("mods/demo.jar"),
        &[
            (
                "assets/demo/lang/en_us.json",
                r#"{"shared":"Jar name","jar":"Only jar"}"#,
            ),
            (
                "assets/demo/lang/ko_kr.json",
                r#"{"shared":"사람 번역","target_only":"한국어 전용"}"#,
            ),
        ],
    );
    write(
        &modpack.join("resourcepacks/Low/assets/demo/lang/en_us.json"),
        r#"{"shared":"Low name","low":"Only low"}"#,
    );
    write(
        &modpack.join("resourcepacks/High/assets/demo/lang/en_us.json"),
        r#"{"shared":"High name","high":"Only high"}"#,
    );
    write(
        &modpack.join("resourcepacks/Unused/assets/demo/lang/en_us.json"),
        r#"{"shared":"Unused name","target_only":"Potentially destructive","ambiguous":"A","optional":"Optional"}"#,
    );
    write(
        &modpack.join("resourcepacks/Unused/assets/demo/lang/ko_kr.json"),
        r#"{"shared":"꺼진 번역","optional":"따로 번역된 선택 키"}"#,
    );
    write(
        &modpack.join("resourcepacks/Another/assets/demo/lang/en_us.json"),
        r#"{"ambiguous":"B"}"#,
    );
    options(&modpack.join("options.txt"), &["file/Low", "file/High"]);

    let result = scan(modpack, &[]);
    let jar_path = "mods/demo.jar!/assets/demo/lang/en_us.json";
    assert_eq!(source_entries(&result, jar_path)["shared"], "High name");
    assert_eq!(overrides_summary(&result), [("High", 1)]);
    let jar_pair = pair_for(&result, jar_path);
    let low = pair_for(&result, "resourcepacks/Low/assets/demo/lang/en_us.json");
    let high = pair_for(&result, "resourcepacks/High/assets/demo/lang/en_us.json");
    let unused = pair_for(&result, "resourcepacks/Unused/assets/demo/lang/en_us.json");
    let another = pair_for(&result, "resourcepacks/Another/assets/demo/lang/en_us.json");
    for (pair, key) in [(jar_pair, "jar"), (low, "low"), (unused, "optional")] {
        let entries = result.source_entries(pair).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries.contains_key(key));
    }
    assert!(result.source_entries(another).unwrap().is_empty());
    assert_eq!(result.source_entries(high).unwrap()["shared"], "High name");
    assert_eq!(result.target_entries(high)["shared"], "사람 번역");
    let unused_korean = result.target_entries(unused);
    assert_eq!(unused_korean.len(), 1);
    assert_eq!(unused_korean["optional"], "따로 번역된 선택 키");
}

#[test]
fn legacy_lang_uses_a_target_only_pack_in_the_launcher_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path();
    zip(
        &modpack.join("mods/legacy.jar"),
        &[
            ("assets/legacy/lang/en_US.lang", "a=Apple\nb=Book\nc=Club\n"),
            ("assets/legacy/lang/ko_KR.lang", "a=사과\nb=책\n"),
        ],
    );
    zip(
        &modpack.join(".minecraft/resourcepacks/Enabled.zip"),
        &[("assets/legacy/lang/ko_KR.lang", "b=Book\nc=곤봉\n")],
    );
    zip(
        &modpack.join(".minecraft/resourcepacks/Disabled.zip"),
        &[("assets/legacy/lang/ko_KR.lang", "a=꺼진 번역\n")],
    );
    options(
        &modpack.join(".minecraft/options.txt"),
        &["file/Enabled.zip"],
    );
    let result = scan(modpack, &[]);
    let pair = pair_for(&result, "mods/legacy.jar!/assets/legacy/lang/en_US.lang");
    let old_korean = result.target_entries(pair);
    assert_eq!(old_korean["a"], "사과");
    assert_eq!(old_korean["b"], "Book");
    assert_eq!(old_korean["c"], "곤봉");
    assert!(
        result
            .file(".minecraft/resourcepacks/Disabled.zip!/assets/legacy/lang/ko_KR.lang")
            .is_none()
    );
}

#[test]
fn an_explicit_config_pack_id_does_not_merge_unrelated_config_tables() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path();
    zip(
        &modpack.join("mods/demo.jar"),
        &[("assets/demo/lang/en_us.json", r#"{"a":"Apple","b":"Book"}"#)],
    );
    zip(
        &modpack.join("config/openloader/resources/Korean.zip"),
        &[("assets/demo/lang/ko_kr.json", r#"{"a":"사과"}"#)],
    );
    write(
        &modpack.join("config/openloader/resources/Unselected/assets/demo/lang/ko_kr.json"),
        r#"{"b":"꺼진 번역"}"#,
    );
    write(
        &modpack.join("config/demo/lang/en_us.json"),
        r#"{"a":"Setting"}"#,
    );
    write(
        &modpack.join("config/demo/lang/ko_kr.json"),
        r#"{"a":"설정"}"#,
    );
    options(&modpack.join("options.txt"), &["resources/Korean.zip"]);

    let result = scan(modpack, &[]);
    let jar = pair_for(&result, "mods/demo.jar!/assets/demo/lang/en_us.json");
    let config = pair_for(&result, "config/demo/lang/en_us.json");
    let jar_korean = result.target_entries(jar);
    assert_eq!(jar_korean.len(), 1);
    assert_eq!(jar_korean["a"], "사과");
    assert_eq!(result.target_entries(config)["a"], "설정");
}

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/modpack")
}

#[test]
fn the_fixture_modpack_scans_as_expected() {
    let result = scan(&fixture(), &[]);
    let paths: Vec<&str> = result
        .translation_files
        .iter()
        .map(|f| f.input_path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "config/ftbquests/quests/chapters/welcome.snbt",
            "kubejs/assets/test/lang/en_us.json",
            "kubejs/assets/test/lang/ko_kr.json",
            "patchouli_books/testbook/en_us/entries/basics/intro.json",
            "mods/testmod-1.0.0.jar!/assets/testmod/lang/en_us.json",
        ]
    );
    assert_eq!(result.total_paired, 1);
}

#[test]
fn a_cached_scan_matches_a_cold_one() {
    let cache = tempfile::tempdir().unwrap();
    let options = ScanOptions {
        cache_dir: Some(cache.path().to_path_buf()),
    };
    let scanner = Scanner::new("en_us", "ko_kr", &[]);
    let (cold, cold_timings) = scanner.scan_with(&fixture(), &options).unwrap();
    let (warm, warm_timings) = scanner.scan_with(&fixture(), &options).unwrap();
    assert_eq!(cold, warm);
    assert_eq!(cold_timings.archives_cached, 0);
    assert_eq!(warm_timings.archives_cached, 1);
    assert_eq!(warm_timings.members_read, 0);
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 1);

    // A blacklist the cache was not built with still applies.
    let blocked = Scanner::new("en_us", "ko_kr", &["testmod".to_owned()])
        .scan_with(&fixture(), &options)
        .unwrap()
        .0;
    assert_eq!(blocked.excluded_mods.len(), 1);
}

#[test]
fn a_changed_jar_is_read_again() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    let options = ScanOptions {
        cache_dir: Some(cache.path().to_path_buf()),
    };
    let scanner = Scanner::new("en_us", "ko_kr", &[]);
    mod_jar(&modpack.join("mods/a.jar"), Some("a"), "fabric", None);
    scanner.scan_with(&modpack, &options).unwrap();
    zip(
        &modpack.join("mods/a.jar"),
        &[("assets/a/lang/en_us.json", r#"{"k": "changed text"}"#)],
    );
    let (result, timings) = scanner.scan_with(&modpack, &options).unwrap();
    assert_eq!(timings.archives_cached, 0);
    assert_eq!(
        source_entries(&result, "mods/a.jar!/assets/a/lang/en_us.json")["k"],
        "changed text"
    );
}

#[test]
fn a_scan_leaves_the_modpack_byte_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let modpack = tmp.path().join("modpack");
    overrides_mod(&modpack, "");
    pack_zip(
        &modpack.join("resourcepacks/High.zip"),
        "Alnilam's Sight",
        "archers_expansion",
    );
    options(&modpack.join("options.txt"), &["file/High.zip"]);
    write(&modpack.join("kubejs/assets/a/lang/en_us.json"), LANG);
    for root in [modpack.clone(), fixture()] {
        let before = crate::golden::tree_bytes(&root).unwrap();
        let cache = tempfile::tempdir().unwrap();
        Scanner::new("en_us", "ko_kr", &[])
            .scan_with(
                &root,
                &ScanOptions {
                    cache_dir: Some(cache.path().to_path_buf()),
                },
            )
            .unwrap();
        assert_eq!(crate::golden::tree_bytes(&root).unwrap(), before);
    }
}
