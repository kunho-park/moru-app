use super::{Entries, accepts, extract, pack_relative};
use crate::handlers::Handler;

const V2_PATH: &str = "config/fancymenu/customization/legacy.txt";
const V3_PATH: &str = "config/fancymenu/customization/drippy_loading_overlay_layout.txt";
const TIPS_PATH: &str = "assets/example_pack/tips/intro/mining.json";

fn apply(path: &str, bytes: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    crate::structured::written(Handler::Menu, path, bytes, translated)
}

fn edits(items: &[(&str, &str)]) -> Entries {
    items
        .iter()
        .map(|&(key, text)| (key.to_owned(), text.to_owned()))
        .collect()
}

fn round_trip(path: &str, original: &str, expected: &[(&str, &str)]) -> Entries {
    let bytes = original.as_bytes();
    let entries = extract(path, bytes).unwrap();
    assert_eq!(entries, edits(expected));
    assert_eq!(apply(path, bytes, &Entries::new()).unwrap(), bytes);
    assert_eq!(apply(path, bytes, &entries).unwrap(), bytes);
    entries
}

#[test]
fn claims_only_upstream_layout_and_resource_paths() {
    for path in [
        V2_PATH,
        V3_PATH,
        TIPS_PATH,
        "/config/fancymenu/customization/subdir/title.TXT",
        "mods/example.jar!/assets/example_pack/tips/intro/mining.json",
    ] {
        assert!(accepts(path), "{path}");
    }
    for path in [
        "config/fancymenu/customization/.disabled/title.txt",
        "config/fancymenu/customization/copy.json",
        "config/fancymenu/assets/license.txt",
        "config/drippyloadingscreen/options.txt",
        "config/tips.json",
        "config/unrelated/tips/intro.json",
        "data/example_pack/tips/intro/mining.json",
        "assets/example_pack/lang/tips.json",
        "notes/pack/assets/example_pack/tips/intro/mining.json",
        "resourcepacks/pack/random/assets/example_pack/tips/intro/mining.json",
        "config/resourcepacks/pack/assets/example_pack/tips/intro/mining.json",
        "datapacks/example.zip!/assets/example_pack/tips/intro/mining.json",
        "assets/example_pack/tips/../mining.json",
        "assets/example_pack/tips/intro/mining.JSON",
        "assets/Example_Pack/tips/intro/mining.json",
    ] {
        assert!(!accepts(path), "{path}");
    }
}

#[test]
fn mounted_tip_paths_share_one_exact_pack_member() {
    let original = r#"{"tip":{"text":"Keep a torch handy."}}"#;
    let expected = r#"{"tip":{"text":"횃불을 준비해요."}}"#;
    for path in [
        TIPS_PATH,
        "kubejs/assets/example_pack/tips/intro/mining.json",
        "resources/example_pack/tips/intro/mining.json",
        "resourcepacks/assets/assets/example_pack/tips/intro/mining.json",
        "openloader/resources/pack/assets/example_pack/tips/intro/mining.json",
        "paxi/resourcepacks/pack/assets/example_pack/tips/intro/mining.json",
        "config/paxi/resourcepacks/pack/assets/example_pack/tips/intro/mining.json",
        "config/openloader/resources/pack.zip!/assets/example_pack/tips/intro/mining.json",
        "mods/pack.jar!/assets/example_pack/tips/intro/mining.json",
    ] {
        assert_eq!(
            pack_relative(path),
            Some("example_pack/tips/intro/mining.json")
        );
        round_trip(path, original, &[("tip.text", "Keep a torch handy.")]);
        let translated = edits(&[("tip.text", "횃불을 준비해요.")]);
        assert_eq!(
            apply(path, original.as_bytes(), &translated).unwrap(),
            expected.as_bytes()
        );
    }
}

#[test]
fn v2_button_renames_and_direct_text_keep_bom_crlf_and_action_values() {
    let original = concat!(
        "\u{feff}type = menu\r\n\r\n",
        "customization-meta {\r\n  identifier = title_screen\r\n  custom_menu_title = Your journey\r\n}\r\n",
        "customization {\r\n  label = &6Start game  \r\n  action = addbutton\r\n",
        "  # label = note for pack author\r\n  hoverlabel = %local:menu.play%\r\n",
        "  actionid = begin\r\n  buttonaction = sendmessage\r\n  value = /say Keep this\r\n}\r\n",
        "customization {\r\n  action = setbuttonlabel\r\n  identifier = %id=2%\r\n",
        "  value = Local multiplayer\r\n}\r\n",
        "customization {\r\n  action = sethoverlabel\r\n  label = Open a world\r\n}\r\n",
        "customization {\r\n  action = addtext\r\n  value = Welcome, %playername%!%n%Ready = set\r\n}\r\n",
        "customization {\r\n  action = custom_layout_element:fancymenu_customization_item_text\r\n",
        "  source_mode = direct\r\n  source = \"Look around\"\r\n}\r\n",
        "customization {\r\n  action = custom_layout_element:fancymenu_customization_item_text\r\n",
        "  source = https://example.org/notes.txt\r\n  source_mode = web\r\n}\r\n",
        "customization {\r\n  action = loadworld\r\n  value = Main Level\r\n  label = Not a button\r\n}\r\n",
    );
    round_trip(
        V2_PATH,
        original,
        &[
            ("customization-meta[0].custom_menu_title", "Your journey"),
            ("customization[0].label", "Start game"),
            ("customization[1].value", "Local multiplayer"),
            ("customization[2].label", "Open a world"),
            ("customization[3].value", "Welcome,"),
            ("customization[3].value.part[1]", "Ready = set"),
            ("customization[4].source", "Look around"),
        ],
    );

    let translated = edits(&[
        ("customization[0].label", "게임 시작"),
        ("customization[1].value", "로컬 멀티플레이"),
        ("customization[3].value.part[1]", "준비 완료"),
        ("customization[4].source", "둘러보기"),
        ("customization[0].value", "Must not be used"),
    ]);
    let expected = original
        .replace("&6Start game", "&6게임 시작")
        .replace("Local multiplayer", "로컬 멀티플레이")
        .replace("Ready = set", "준비 완료")
        .replace("\"Look around\"", "\"둘러보기\"");
    assert_eq!(
        apply(V2_PATH, original.as_bytes(), &translated).unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn v3_drippy_layout_keeps_links_nested_placeholders_and_widget_actions() {
    let original = r#"type = fancymenu_layout

layout-meta {
  identifier = drippy_loading_overlay
}

layout_action_executable_blocks {
  [executable_action_instance:abc][action_type:openlink] = https://example.org/open
  label = Notes for the pack maker
}

element {
  label = {"text":"&eOpen the atlas","clickEvent":{"action":"run_command","value":"/say Leave untouched"}}
  hoverlabel = Show the atlas
  instance_identifier = atlas_button
  element_type = custom_button
  script {
    label = Keep nested action value
    description = Keep nested action description
  }
}

element {
  source = ^^^%n%# Welcome%n%Watch for **danger**%n%{"placeholder":"calc","values":{"expression":"{"placeholder":"maxram"} / 1024"}}%n%[Wiki](https://example.org/Caves_(world))%n%https://example.org/Mines_(deep)%n%/say Do not change this example command%n%Ready with $$pack:rank%n%^^^
  source_mode = direct
  parse_markdown = true
  element_type = text_v2
  custom_element_layer_name = Internal loading hint
}

element {
  source_mode = resource
  source = [source:local]/config/fancymenu/assets/hint.txt
  element_type = text_v2
}

vanilla_button {
  element_type = vanilla_button
  instance_identifier = mc_mod_list
  label = View mods
}
"#;
    round_trip(
        V3_PATH,
        original,
        &[
            ("element[0].label.text", "Open the atlas"),
            ("element[0].hoverlabel", "Show the atlas"),
            ("element[1].source", "Welcome"),
            (
                "element[1].source.part[1]",
                "Watch for <md-keep raw=\"**\"/>danger<md-keep raw=\"**\"/>",
            ),
            ("element[1].source.link[0]", "Wiki"),
            ("element[1].source.part[3]", "Ready with"),
            ("vanilla_button[0].label", "View mods"),
        ],
    );
    let translated = edits(&[
        ("element[0].label.text", "\"지도\" 열기"),
        ("element[1].source", "환영합니다"),
        (
            "element[1].source.part[1]",
            "<md-keep raw=\"**\"/>위험<md-keep raw=\"**\"/>을 조심하세요",
        ),
        ("element[1].source.link[0]", "위키"),
        ("element[1].source.part[3]", "준비 완료"),
        ("vanilla_button[0].label", "모드 보기"),
    ]);
    let expected = original
        .replace("Open the atlas", r#"\"지도\" 열기"#)
        .replace("# Welcome", "# 환영합니다")
        .replace("Watch for **danger**", "**위험**을 조심하세요")
        .replace("[Wiki]", "[위키]")
        .replace("Ready with", "준비 완료")
        .replace("View mods", "모드 보기");
    assert_eq!(
        apply(V3_PATH, original.as_bytes(), &translated).unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn classic_tips_preserve_json_events_and_escape_spelling() {
    let original = r#"{
  "tip" : {
    "extra": [{ "translate": "mod.tip.anchor", "fallback": "Fallback text", "with": ["Coal", {"keybind":"key.attack"}] }],
    "te\u0078t": "\uD83D\uDE00\u00a7aOre\u00a7r\nCarry more torches.\u0009",
    "bold": true,
    "clickEvent": {"action":"run_command","value":"/say Keep this"},
    "hoverEvent": {"action":"show_text","contents":{"text":"Nested text"}}
  },
  "title": "Mining tips",
  "cycleTime": 5e3,
  "conditions": {"text":"Only at night"}
}"#;
    round_trip(
        TIPS_PATH,
        original,
        &[
            ("title", "Mining tips"),
            ("tip.text", "Ore"),
            ("tip.text.part[1]", "Carry more torches."),
            ("tip.extra[0].fallback", "Fallback text"),
            ("tip.extra[0].with[0]", "Coal"),
        ],
    );
    let translated = edits(&[
        ("tip.text", "광석"),
        ("tip.text.part[1]", "횃불을 더 가져가세요."),
        ("tip.extra[0].with[0]", "석탄"),
        ("tip.hoverEvent.contents.text", "Do not insert"),
    ]);
    let expected = original
        .replace("Ore", "광석")
        .replace("Carry more torches.", "횃불을 더 가져가세요.")
        .replace("Coal", "석탄");
    assert_eq!(
        apply(TIPS_PATH, original.as_bytes(), &translated).unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn latest_simple_tips_rewrite_only_typed_component_text() {
    let original = r#"{
  "type": "tipsmod:simple",
  "text": ["Place a torch.", {"type":"text", "text": "Dig carefully.", "font": "minecraft:uniform"}],
  "title": {"translate":"pack.tips.mining"},
  "cycle_time": 5000,
  "tip": "Not used in this version",
  "conditions": {"text":"Also not a component"}
}"#;
    round_trip(
        TIPS_PATH,
        original,
        &[
            ("text[0]", "Place a torch."),
            ("text[1].text", "Dig carefully."),
        ],
    );
    let translated = edits(&[("text[1].text", "조심해서 채굴하세요.")]);
    let expected = original.replace("Dig carefully.", "조심해서 채굴하세요.");
    assert_eq!(
        apply(TIPS_PATH, original.as_bytes(), &translated).unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn non_layout_notes_and_other_json_schemas_do_not_supply_slots() {
    for (path, source) in [
        (
            V2_PATH,
            "type = menu\ncustomization {\n  action = addbutton\n  label = No layout metadata\n}\n",
        ),
        (
            V3_PATH,
            "Documentation for this pack\nelement {\n  element_type = custom_button\n  label = Example\n}\n",
        ),
        (
            TIPS_PATH,
            r#"{"type":"other:provider","tip":"Not ours","text":"Not ours"}"#,
        ),
        (TIPS_PATH, r#"{"title":"Not a tip","text":"Not a tip"}"#),
        (
            TIPS_PATH,
            r#"{"tip":{"notes":"Not display","extra":["Not a component"]}}"#,
        ),
    ] {
        round_trip(path, source, &[]);
    }
}

#[test]
fn the_words_of_a_link_are_read_and_its_address_and_pictures_are_not() {
    let original = "type = fancymenu_layout\nelement {\n  source = See the [**latest** log](https://example.org/a_(b)) first, ![a logo](https://example.org/l.png) or [ask](https://example.org/ask).\n  source_mode = direct\n  element_type = text_v2\n}\n";
    round_trip(
        V3_PATH,
        original,
        &[
            (
                "element[0].source",
                "See the <md-link to=\"https://example.org/a_(b)\"><md-keep raw=\"**\"/>latest<md-keep raw=\"**\"/> log</md-link> first,",
            ),
            (
                "element[0].source.part[2]",
                "or <md-link to=\"https://example.org/ask\">ask</md-link>.",
            ),
        ],
    );
    let moved = edits(&[(
        "element[0].source.part[2]",
        "또는 <md-link to=\"https://example.org/other\">질문</md-link>하세요.",
    )]);
    assert!(apply(V3_PATH, original.as_bytes(), &moved).is_err());
}

#[test]
fn a_sentence_goes_on_through_its_links() {
    let menu = |text: &str| {
        format!(
            "type = fancymenu_layout\nelement {{\n  source = {text}\n  source_mode = direct\n  element_type = text_v2\n}}\n"
        )
    };
    let original = menu(
        "## Welcome!%n%%n%Please view the latest changelog [here](https://example.org/a_(b)?x=1&y=2). Ask us on Discord!%n%[2.0](click:log) Read on [the wiki](https://example.org)%n%[&eAsk](https://example.org/a) | [Play](https://example.org/b)%n%&eBye",
    );
    let sentence = "Please view the latest changelog <md-link to=\"https://example.org/a_(b)?x=1&#38;y=2\">here</md-link>. Ask us on Discord!";
    round_trip(
        V3_PATH,
        &original,
        &[
            ("element[0].source", "Welcome!"),
            ("element[0].source.part[1]", sentence),
            (
                "element[0].source.part[3]",
                "<md-link to=\"click:log\">2.0</md-link> Read on <md-link to=\"https://example.org\">the wiki</md-link>",
            ),
            ("element[0].source.link[2]", "Ask"),
            ("element[0].source.link[3]", "Play"),
            ("element[0].source.part[4]", "Bye"),
        ],
    );
    assert_eq!(
        crate::placeholder::plain(sentence),
        "Please view the latest changelog here. Ask us on Discord!"
    );
    let translated = edits(&[(
        "element[0].source.part[1]",
        "최신 변경 사항은 <md-link to=\"https://example.org/a_(b)?x=1&#38;y=2\">여기</md-link>에서 확인해 주세요. 디스코드로 물어보세요!",
    )]);
    assert_eq!(
        apply(V3_PATH, original.as_bytes(), &translated).unwrap(),
        original
            .replace(
                "Please view the latest changelog [here](https://example.org/a_(b)?x=1&y=2). Ask us on Discord!",
                "최신 변경 사항은 [여기](https://example.org/a_(b)?x=1&y=2)에서 확인해 주세요. 디스코드로 물어보세요!"
            )
            .into_bytes()
    );
}

#[test]
fn a_sentence_goes_on_through_its_colours() {
    let menu = |text: &str| {
        format!(
            "type = fancymenu_layout\nelement {{\n  source = {text}\n  source_mode = direct\n  element_type = text_v2\n}}\n"
        )
    };
    let read = |text: &str| -> Vec<String> {
        extract(V3_PATH, menu(text).as_bytes())
            .unwrap()
            .into_values()
            .collect()
    };
    // Those at the ends stay with their words, for the words may go elsewhere.
    assert_eq!(
        read("&eOpen chests&r by hand. Some &lgood ones&r%n%&aare hidden&f"),
        ["&eOpen chests&r by hand. Some &lgood ones&r", "are hidden"]
    );
    // One colour for all of it is no part of it, nor is that of the next one.
    assert_eq!(read("&l&6Start game&r"), ["Start game"]);
    assert_eq!(
        read("&fA &chard&f way &6{\"placeholder\":\"ram\"}&r left"),
        ["&fA &chard&f way", "left"]
    );
    assert_eq!(read("**Read this**"), ["Read this"]);

    let original = menu("%#FF5500%Files missing%#%? Hold %#55FFFF%**T**%#% to fix &xit!");
    let hold = "Hold <md-keep raw=\"&#37;#55FFFF&#37;\"/><md-keep raw=\"**\"/>T<md-keep raw=\"**\"/><md-keep raw=\"&#37;#&#37;\"/>";
    let sentence = format!(
        "<md-keep raw=\"&#37;#FF5500&#37;\"/>Files missing<md-keep raw=\"&#37;#&#37;\"/>? {hold} to fix <md-keep raw=\"&#38;x\"/>it!"
    );
    round_trip(V3_PATH, &original, &[("element[0].source", &sentence)]);
    assert_eq!(
        crate::placeholder::plain(&sentence),
        "Files missing? Hold T to fix it!"
    );
    let translated = edits(&[(
        "element[0].source",
        &sentence
            .replace("Files missing", "파일이 없나요")
            .replace(
                &format!("{hold} to fix "),
                &format!("고치려면 {}를 누르고 있", hold.trim_start_matches("Hold ")),
            )
            .replace("it!", "으세요!"),
    )]);
    assert_eq!(
        apply(V3_PATH, original.as_bytes(), &translated).unwrap(),
        menu("%#FF5500%파일이 없나요%#%? 고치려면 %#55FFFF%**T**%#%를 누르고 있&x으세요!")
            .into_bytes()
    );
}

#[test]
fn yellow_lines_go_by_what_they_say() {
    let path = "config/openloader/resources/pack/assets/minecraft/texts/splashes.txt";
    for path in [
        path,
        "kubejs/assets/minecraft/texts/splashes.txt",
        "resourcepacks/pack.zip!/assets/minecraft/texts/splashes.txt",
    ] {
        assert_eq!(pack_relative(path), Some("minecraft/texts/splashes.txt"));
        assert_eq!(
            crate::output::route_for(path),
            crate::output::Route::ResourcePack
        );
    }
    assert!(!accepts("assets/example/texts/splashes.txt"));

    // "Made in Sweden!" is the game's own.
    let original = "Stay awhile, [friend]...\r\nMade in Sweden!\n\n  §eNow on 1.20!  \n!!!\nStay awhile, [friend]...\n";
    let entries = extract(path, original.as_bytes()).unwrap();
    let texts: Vec<&str> = entries.values().map(String::as_str).collect();
    assert_eq!(texts, ["Stay awhile, [friend]...", "§eNow on 1.20!"]);
    let turned = extract(path, "§eNow on 1.20!\nStay awhile, [friend]...".as_bytes()).unwrap();
    assert_eq!(
        turned.keys().rev().collect::<Vec<_>>(),
        entries.keys().collect::<Vec<_>>()
    );

    let key = entries.keys().next().unwrap().as_str();
    let translated = edits(&[(key, "잠시 쉬었다 가게, [친구]...")]);
    assert_eq!(
        apply(path, original.as_bytes(), &translated).unwrap(),
        original
            .replace("Stay awhile, [friend]...", "잠시 쉬었다 가게, [친구]...")
            .into_bytes()
    );
    let two = edits(&[(key, "잠시 쉬었다\n가게")]);
    assert!(apply(path, original.as_bytes(), &two).is_err());
}

#[test]
fn refuses_to_introduce_controls_or_link_targets() {
    let source = b"type = fancymenu_layout\nelement {\nsource = Hello\nelement_type = text_v2\n}\n";
    for target in [
        "안녕하세요\ncustomization {",
        "안녕하세요%n%다음 줄",
        "안녕하세요 {\"placeholder\":\"playername\"}",
        "안녕하세요 [Wiki](https://example.org/injected)",
        "# 안녕하세요",
        "&e안녕하세요",
        "안녕하세요 {",
        "/say 안녕하세요",
        "1~2명, 3~4명",
        " ",
    ] {
        let error = apply(V3_PATH, source, &edits(&[("element[0].source", target)])).unwrap_err();
        assert!(
            error.starts_with("element[0].source: "),
            "{target}: {error}"
        );
    }
}

#[test]
fn a_lone_tilde_joiners_and_the_sources_own_marks_are_text() {
    let layout = |text: &str| {
        format!(
            "type = fancymenu_layout\nelement {{\nsource = {text}\nelement_type = text_v2\n}}\n"
        )
    };
    for (source, target) in [
        ("Wait 10 to 20 minutes", "10~20분 기다리세요"),
        // Persian joins words with a zero-width non-joiner.
        ("Play now", "بازی می\u{200c}کنم"),
    ] {
        assert_eq!(
            apply(
                V3_PATH,
                layout(source).as_bytes(),
                &edits(&[("element[0].source", target)])
            )
            .unwrap(),
            layout(target).into_bytes()
        );
    }
    // After a placeholder a dash opens no list, but the part alone looks like one.
    let greeting = layout("%playername% - welcome back");
    assert_eq!(
        apply(
            V3_PATH,
            greeting.as_bytes(),
            &edits(&[("element[0].source", "- 다시 만나서 반가워요")])
        )
        .unwrap(),
        layout("%playername% - 다시 만나서 반가워요").into_bytes()
    );
}
