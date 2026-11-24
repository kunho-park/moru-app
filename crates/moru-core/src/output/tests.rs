use std::fs;
use std::path::Path;

use super::*;
use crate::archive::Archive;

fn write(path: &Path, text: &str) -> String {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    path.to_string_lossy().into_owned()
}

/// A jar at `modpack/mods/<name>` holding `members`.
fn jar(tmp: &Path, name: &str, members: &[(&str, &str)]) {
    let members: Vec<NewMember<'_>> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data: data.as_bytes(),
            deflate: true,
        })
        .collect();
    let path = tmp.join("modpack/mods").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, archive::write_zip(&members).unwrap()).unwrap();
}

fn entries(pairs: &[(&str, &str)]) -> Entries {
    pairs
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn file(
    source: &str,
    fresh: &[(&str, &str)],
    full: &[(&str, &str)],
    namespace: &str,
) -> FileOutput {
    FileOutput {
        source_path: source.to_owned(),
        fresh: entries(fresh),
        full: entries(full),
        namespace: namespace.to_owned(),
    }
}

fn config(tmp: &Path) -> OutputConfig {
    OutputConfig::new(
        &tmp.join("modpack").to_string_lossy(),
        &tmp.join("out").to_string_lossy(),
    )
}

fn read_json(path: &str) -> Entries {
    Format::Json.parse(Path::new(path)).unwrap()
}

#[test]
fn routes_by_where_the_file_lives() {
    for (path, expected) in [
        ("kubejs/assets/test/lang/en_us.json", Route::Override),
        (
            "config/ftbquests/quests/chapters/intro.snbt",
            Route::Override,
        ),
        ("patchouli_books/book/en_us/entries/a.json", Route::Override),
        ("mods/m.jar!/assets/m/lang/en_us.json", Route::ResourcePack),
        (
            "resourcepacks/pack/assets/m/lang/en_us.json",
            Route::ResourcePack,
        ),
        (
            "resourcepacks/pack.zip!/assets/m/lang/en_us.json",
            Route::ResourcePack,
        ),
        (
            "mods/m.jar!/data/m/patchouli_books/b/en_us/x.json",
            Route::SkipJarData,
        ),
        (
            "mods/m.jar!/config/something/en_us.json",
            Route::SkipExtracted,
        ),
        (
            "mods/m.jar!/assets/m/patchouli_books/b/en_us/x.json",
            Route::ResourcePack,
        ),
        ("config/extracted/en_us.json", Route::Override),
    ] {
        assert_eq!(route_for(path), expected, "{path}");
    }
    assert_eq!(jar_name_for("mods/m.jar!/data/x.json"), "m.jar");
    assert_eq!(jar_name_for("config/x.json"), "");
}

#[test]
fn pack_formats_follow_the_release_table() {
    for (version, expected) in [
        ("1.8.9", 1),
        ("1.10.2", 2),
        ("1.12.2", 3),
        ("1.16.1", 5),
        ("1.16.2", 6),
        ("1.19.3", 12),
        ("1.20.1", 15),
        ("1.20.4", 22),
        ("1.21.1", 34),
        ("1.21.8", 64),
        ("1.21.9", 69),
        ("1.21.10", 69),
        ("1.21.11", 75),
        ("26.1", 84),
        ("26.1.2", 84),
        ("26.2", 88),
        ("Minecraft 1.11.2 Forge", 3),
        ("v1.20.1", 15),
        ("27.1", 88),
        ("1.5.2", 15),
        ("not-a-version", 15),
        ("", 15),
    ] {
        assert_eq!(
            pack_format_for_minecraft_version(Some(version), DEFAULT_PACK_FORMAT),
            expected,
            "{version}"
        );
    }
    assert_eq!(pack_format_for_minecraft_version(None, 22), 22);
    assert_eq!(pack_format_for_minecraft_version(Some("garbage"), 22), 22);
    assert_eq!(pack_format_for_minecraft_version(Some("1.12.2"), 22), 3);
}

#[test]
fn locale_replacement_keeps_case_style() {
    assert_eq!(
        replace_locale_in_path("assets/foo/lang/en_us.json", "en_us", "ko_kr", true),
        "assets/foo/lang/ko_kr.json"
    );
    assert_eq!(
        replace_locale_in_path("assets/foo/lang/en_US.lang", "en_us", "ko_kr", true),
        "assets/foo/lang/ko_KR.lang"
    );
    assert_eq!(
        replace_locale_in_path("assets/foo/lang/en_US.lang", "en_us", "ko_kr", false),
        "assets/foo/lang/ko_kr.lang"
    );
    assert_eq!(
        replace_locale_in_path("a/xen_us/en_usx/EN_US", "en_us", "ko_kr", true),
        "a/xen_us/en_usx/KO_KR"
    );
    assert_eq!(
        replace_locale_in_path("en_usen_us/en_us", "en_us", "ko_kr", true),
        "en_usen_us/ko_kr"
    );
}

#[test]
fn resourcepack_lang_is_fresh_only_with_mcmeta() {
    let tmp = tempfile::tempdir().unwrap();
    jar(
        tmp.path(),
        "m.jar",
        &[(
            "assets/m/lang/en_us.json",
            r#"{"a": "Alpha", "b": "Beta", "c": "Gamma"}"#,
        )],
    );
    let config = config(tmp.path());
    let result = generate(
        &config,
        &[file(
            "mods/m.jar!/assets/m/lang/en_us.json",
            &[("a", "알파"), ("c", "감마")],
            &[("a", "알파"), ("b", "베타"), ("c", "감마")],
            "m",
        )],
    )
    .unwrap();
    let out = join(&config.output_dir, "resourcepack/assets/m/lang/ko_kr.json");
    assert_eq!(result.resourcepack_files, std::slice::from_ref(&out));
    assert_eq!(read_json(&out), entries(&[("a", "알파"), ("c", "감마")]));
    let mcmeta = fs::read_to_string(result.pack_mcmeta.unwrap()).unwrap();
    assert!(mcmeta.contains("\"pack_format\": 15") && mcmeta.contains("moru.gg"));
    assert_eq!(fs::read(result.pack_icon.unwrap()).unwrap(), PACK_ICON);
}

#[test]
fn mcmeta_switches_to_min_max_format_at_65() {
    let tmp = tempfile::tempdir().unwrap();
    let mut config = config(tmp.path());
    config.pack_format = 69;
    let path = write_pack_mcmeta(&config).unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains("\"min_format\": 69") && text.contains("\"max_format\": 69"));
    assert!(!text.contains("pack_format"));
}

#[test]
fn same_namespace_sources_merge_into_one_lang_file() {
    let tmp = tempfile::tempdir().unwrap();
    jar(
        tmp.path(),
        "m.jar",
        &[("assets/m/lang/en_us.json", r#"{"a": "Alpha"}"#)],
    );
    write(
        &tmp.path()
            .join("modpack/resourcepacks/pack/assets/m/lang/en_us.json"),
        r#"{"b": "Beta"}"#,
    );
    let result = generate(
        &config(tmp.path()),
        &[
            file(
                "mods/m.jar!/assets/m/lang/en_us.json",
                &[("a", "알파")],
                &[("a", "알파")],
                "m",
            ),
            file(
                "resourcepacks/pack/assets/m/lang/en_us.json",
                &[("b", "베타")],
                &[("b", "베타")],
                "m",
            ),
        ],
    )
    .unwrap();
    assert_eq!(result.resourcepack_files.len(), 1);
    assert_eq!(
        read_json(&result.resourcepack_files[0]),
        entries(&[("a", "알파"), ("b", "베타")])
    );
}

#[test]
fn format_three_lang_file_is_lowercase_and_loadable() {
    let tmp = tempfile::tempdir().unwrap();
    jar(
        tmp.path(),
        "m.jar",
        &[("assets/m/lang/en_US.lang", "a=Alpha\n")],
    );
    let mut config = config(tmp.path());
    config.pack_format = 3;
    let result = generate(
        &config,
        &[file(
            "mods/m.jar!/assets/m/lang/en_US.lang",
            &[("a", "알파")],
            &[("a", "알파")],
            "m",
        )],
    )
    .unwrap();
    let out = join(&config.output_dir, "resourcepack/assets/m/lang/ko_kr.lang");
    assert_eq!(result.resourcepack_files, std::slice::from_ref(&out));
    assert_eq!(fs::read_to_string(out).unwrap(), "a=알파");
}

#[test]
fn jar_lang_keeps_its_escape_directive() {
    let tmp = tempfile::tempdir().unwrap();
    jar(
        tmp.path(),
        "m.jar",
        &[("assets/m/lang/en_us.lang", "#PARSE_ESCAPES\na=A\\nB\n")],
    );
    let config = config(tmp.path());
    let result = generate(
        &config,
        &[file(
            "mods/m.jar!/assets/m/lang/en_us.lang",
            &[("a", "가\n나")],
            &[("a", "가\n나")],
            "m",
        )],
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(&result.resourcepack_files[0]).unwrap(),
        "#PARSE_ESCAPES\n\na=가\\n나"
    );
}

#[test]
fn skips_pretranslated_and_jar_data_files() {
    let tmp = tempfile::tempdir().unwrap();
    let result = generate(
        &config(tmp.path()),
        &[
            file(
                "mods/m.jar!/assets/m/lang/en_us.json",
                &[],
                &[("a", "알파")],
                "m",
            ),
            file(
                "mods/m.jar!/data/m/quests/chapter.json",
                &[("q", "퀘스트")],
                &[("q", "퀘스트")],
                "",
            ),
        ],
    )
    .unwrap();
    assert_eq!(result.skipped_existing, 1);
    assert_eq!(result.jar_data_losses.len(), 1);
    assert_eq!(result.jar_data_losses[0].r#mod, "m.jar");
    assert!(result.resourcepack_files.is_empty() && result.pack_mcmeta.is_none());
}

#[test]
fn override_carries_full_merged_state() {
    let tmp = tempfile::tempdir().unwrap();
    let source = write(
        &tmp.path()
            .join("modpack/kubejs/assets/test/lang/en_us.json"),
        r#"{"a": "Alpha", "b": "Beta"}"#,
    );
    let config = config(tmp.path());
    for source in [source.as_str(), "kubejs/assets/test/lang/en_us.json"] {
        let result = generate(
            &config,
            &[file(
                source,
                &[("a", "알파")],
                &[("a", "알파"), ("b", "베타")],
                "",
            )],
        )
        .unwrap();
        let out = join(
            &config.output_dir,
            "overrides/kubejs/assets/test/lang/ko_kr.json",
        );
        assert_eq!(result.override_files, std::slice::from_ref(&out));
        assert_eq!(read_json(&out), entries(&[("a", "알파"), ("b", "베타")]));
        assert!(result.pack_mcmeta.is_none());
    }
}

#[test]
fn stale_output_trees_are_wiped() {
    let tmp = tempfile::tempdir().unwrap();
    let stale = tmp
        .path()
        .join("out/resourcepack/assets/old/lang/ko_kr.json");
    write(&stale, "{}");
    write(&tmp.path().join("out/overrides/config/old.snbt"), "{}");
    let result = generate(&config(tmp.path()), &[]).unwrap();
    assert!(!stale.exists());
    assert!(!tmp.path().join("out/overrides/config/old.snbt").exists());
    assert_eq!(result, GenerationResult::default());
}

#[test]
fn files_of_other_handlers_are_refused_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        &tmp.path().join("modpack/patchouli_books/b/en_us/e.json"),
        r#"{"name": "Book"}"#,
    );
    let stale = tmp.path().join("out/resourcepack/x");
    write(&stale, "");
    let error = generate(
        &config(tmp.path()),
        &[file(
            "patchouli_books/b/en_us/e.json",
            &[("name", "책")],
            &[("name", "책")],
            "",
        )],
    )
    .unwrap_err();
    assert!(matches!(
        error,
        OutputError::Unsupported {
            handler: "patchouli",
            ..
        }
    ));
    assert!(stale.exists());
}

#[test]
fn zips_hold_the_tree_sorted_by_components() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree");
    write(&tree.join("a-b"), "1");
    write(&tree.join("a/b"), "2");
    fs::create_dir_all(tree.join("empty")).unwrap();
    let path = tmp.path().join("out.zip");
    create_zip_from_directory(&tree, &path).unwrap();
    let mut zip = Archive::open(&path).unwrap();
    assert_eq!(zip.names(), ["a/b", "a-b"]);
    assert_eq!(zip.read("a-b").unwrap().unwrap(), b"1");
}
