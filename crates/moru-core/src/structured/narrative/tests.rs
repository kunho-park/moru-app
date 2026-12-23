use serde_json::json;

use super::*;
use crate::structured::written as apply;

fn entries(pairs: &[(&str, &str)]) -> Entries {
    pairs
        .iter()
        .map(|&(id, text)| (id.to_owned(), text.to_owned()))
        .collect()
}

fn check(
    handler: Handler,
    path: &str,
    mut source: Value,
    extracted: &[(&str, &str)],
    translations: &[(&str, &str)],
    changes: &[(&str, &str)],
) {
    let bytes = serde_json::to_vec(&source).unwrap();
    let actual = extract(handler, path, &bytes).unwrap();
    assert_eq!(actual, entries(extracted));
    assert!(
        actual
            .keys()
            .map(String::as_str)
            .eq(extracted.iter().map(|entry| entry.0))
    );
    let output = apply(handler, path, &bytes, &entries(translations)).unwrap();
    for &(pointer, expected) in changes {
        *source.pointer_mut(pointer).unwrap() = json!(expected);
    }
    let output: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(output, source);
}

#[test]
fn patchouli_pages_keep_macros_and_reference_keys() {
    let path = "patchouli_books/testbook/fr_fr/entries/basics/intro.json";
    let page = "$(l:trees/pawpaw)Pawpaw Tree$(/l)$(br2) Press $(k:inventory) with %s.";
    let translated = "$(l:trees/pawpaw)포포나무$(/l)$(br2) %s: $(k:inventory)을 누르세요.";
    check(
        Handler::Patchouli,
        path,
        json!({
            "name": "Getting Started",
            "icon": "minecraft:book",
            "category": "testbook:basics",
            "pages": [
                {"type": "patchouli:text", "text": page, "recipe": "testbook:table"},
                {"title": "Next steps", "text": "mod.book.entry.1.name", "url": "https://example.org/help"},
                {"title": " ", "text": "v1.20.1", "opaque": {"text": "Do not touch"}},
                "A short text page"
            ],
            "_metadata": {"title": "Author note"}
        }),
        &[
            ("name", "Getting Started"),
            ("pages[0].text", page),
            ("pages[1].title", "Next steps"),
            ("pages[2].text", "v1.20.1"),
            ("pages[3]", "A short text page"),
        ],
        &[
            ("pages[0].text", translated),
            ("pages[3]", "짧은 페이지"),
            ("pages[0].recipe", "wrong"),
            ("pages[1].text", "wrong"),
            ("pages[1].url", "wrong"),
            ("pages[2].opaque.text", "wrong"),
            ("_metadata.title", "wrong"),
        ],
        &[("/pages/0/text", translated), ("/pages/3", "짧은 페이지")],
    );

    // Locale is a routing concern: reading the localized partner produces
    // the same ids and never falls back to any default language.
    let target = extract(
        Handler::Patchouli,
        "patchouli_books/testbook/ja_jp/entries/basics/intro.json",
        r#"{"name":"はじめに","pages":[{"text":"入門ガイド"}]}"#.as_bytes(),
    )
    .unwrap();
    assert_eq!(
        target,
        entries(&[("name", "はじめに"), ("pages[0].text", "入門ガイド")])
    );
    assert!(
        extract(
            Handler::Patchouli,
            "mods/botania.jar!/data/botania/patchouli_books/lexicon/book.json",
            br#"{"name":"item.botania.lexicon","landing_text":"botania.landing"}"#,
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn patchouli_can_move_but_not_retarget_macros() {
    let path = "patchouli_books/a/en_us/entries/a.json";
    let bytes = br#"{"pages":[{"text":"$(l:one)first$(/l) then $(l:two)second$(/l)"}]}"#;
    assert!(
        apply(
            Handler::Patchouli,
            path,
            bytes,
            &entries(&[("pages[0].text", "$(l:two)둘째$(/l)보다 $(l:one)첫째$(/l)")]),
        )
        .is_ok()
    );
    for bad in [
        "$(l:wrong)첫째$(/l) 뒤에 $(l:two)둘째$(/l)",
        "$(l:one)첫째$(/l) 뒤에 둘째",
        "$(c:/say unexpected)첫째$(/c) 뒤에 $(l:two)둘째$(/l)",
    ] {
        let error = apply(
            Handler::Patchouli,
            path,
            bytes,
            &entries(&[("pages[0].text", bad)]),
        )
        .unwrap_err();
        assert!(error.starts_with("pages[0].text: markup $("), "{error}");
    }
}

/// Ad Astra's Korean book has a page fewer than the English one, so its
/// second page's text answers to the third.
#[test]
fn a_page_that_changed_its_macros_keeps_the_source_and_the_rest_is_written() {
    let path =
        "mods/ad_astra.jar!/assets/ad_astra/patchouli_books/astrodux/en_us/entries/the_moon.json";
    let bytes = br#"{"name":"The Moon","pages":[{"type":"patchouli:spotlight","text":"A dusty rock."},{"title":"The environment","text":"There is $(item)no oxygen$() here."},{"title":"Returning home","text":"Press $(k:jump) in a lander."}]}"#;
    let written = crate::structured::apply(
        Handler::Patchouli,
        path,
        bytes,
        &entries(&[
            ("name", "달"),
            ("pages[0].text", "먼지투성이 바위예요."),
            ("pages[1].text", "착륙선에서 $(k:jump) 키를 누르세요."),
            ("pages[2].title", "집으로 돌아가기"),
        ]),
        &Entries::new(),
    )
    .unwrap();
    assert_eq!(
        written.refused,
        [(
            "pages[1].text".to_owned(),
            vec![
                "markup $() dropped (1x); it must appear exactly as in the source".to_owned(),
                "markup $(item) dropped (1x); it must appear exactly as in the source".to_owned(),
                "markup $(k:jump) added or duplicated (1x); do not invent markup".to_owned(),
            ]
        )]
    );
    let page: Value = serde_json::from_slice(&written.contents).unwrap();
    assert_eq!(page["name"], "달");
    assert_eq!(page["pages"][0]["text"], "먼지투성이 바위예요.");
    assert_eq!(
        page["pages"][1]["text"],
        "There is $(item)no oxygen$() here."
    );
    assert_eq!(page["pages"][2]["title"], "집으로 돌아가기");
}

#[test]
fn patchouli_template_bindings_are_not_prose() {
    let path = "assets/test/patchouli_books/book/en_us/templates/material.json";
    let bytes = br##"{"components":[{"type":"patchouli:text","text":"#name"},{"type":"patchouli:header","text":"About #item->iname#"},{"type":"patchouli:custom","text":"Opaque configuration"}]}"##;
    assert_eq!(
        extract(Handler::Patchouli, path, bytes).unwrap(),
        entries(&[("components[1].text", "About #item->iname#")]),
    );
    assert!(
        apply(
            Handler::Patchouli,
            path,
            bytes,
            &entries(&[("components[1].text", "About #item->icount#")]),
        )
        .is_err()
    );
}

#[test]
fn tinkers_book_paragraphs_preserve_actions_and_items() {
    check(
        Handler::TConstruct,
        "mods/tconstruct.jar!/assets/tconstruct/book/fantastic_foundry/fr_fr/intro/intro.json",
        json!({
            "title": "Fonderie fantastique",
            "text": [
                {"text": "Bonjour !", "paragraph": true, "action": "open:foundry"},
                {"title": "À propos", "text": "Une nouvelle fonderie", "style": {"text": "Opaque style"}},
                "Une autre ligne",
                {"text": 42, "title": "tconstruct.book.foundry.title"}
            ],
            "recipe": {"title": "Internal recipe name", "id": "tconstruct:lava"},
            "position": [3, 8]
        }),
        &[
            ("title", "Fonderie fantastique"),
            ("text[0].text", "Bonjour !"),
            ("text[1].title", "À propos"),
            ("text[1].text", "Une nouvelle fonderie"),
            ("text[2]", "Une autre ligne"),
        ],
        &[
            ("title", "Fantastische Gießerei"),
            ("text[1].title", "Über"),
            ("text[0].action", "wrong"),
            ("text[1].style.text", "wrong"),
            ("text[3].text", "wrong"),
            ("text[3].title", "wrong"),
            ("recipe.title", "wrong"),
        ],
        &[
            ("/title", "Fantastische Gießerei"),
            ("/text/1/title", "Über"),
        ],
    );
}

#[test]
fn better_questing_monolith_routes_only_typed_prose() {
    let name = "questDatabase:9.0:10.properties:10.betterquesting:10.name:8";
    let line = "questLines:9.7:10.properties:10.betterquesting:10.desc:8";
    check(
        Handler::BetterQuesting,
        "config/betterquesting/DefaultQuests.json",
        json!({
            "format:8": "2.0.0",
            "questDatabase:9": {
                "0:10": {
                    "questIDLow:4": 9_223_372_036_854_775_807_i64,
                    "properties:10": {"betterquesting:10": {
                        "name:8": "Creative RF", "desc:8": "untitled.desc",
                        "partySingleReward:8": "false", "name:3": 7
                    }},
                    "rewards:9": {"0:10": {"command:8": "/say Keep Me", "title:8": "Run a command"}},
                    "tasks:9": {"0:10": {"tag:10": {"display:10": {"Name:8": "Iron Bolts"}}}}
                }
            },
            "questLines:9": {"7:10": {"properties:10": {"betterquesting:10": {
                "name:8": "susy.quest.ql.1.title", "desc:8": "The first chapter"
            }}}},
            "questSettings:10": {"betterquesting:10": {"pack_name:8": "Pack identity"}},
            (name): "Not a dotted address"
        }),
        &[(name, "Creative RF"), (line, "The first chapter")],
        &[
            (name, "크리에이티브 RF"),
            (line, "첫 장"),
            ("questDatabase:9.0:10.rewards:9.0:10.command:8", "wrong"),
            (
                "questLines:9.7:10.properties:10.betterquesting:10.name:8",
                "wrong",
            ),
            ("questSettings:10.betterquesting:10.pack_name:8", "wrong"),
        ],
        &[
            (
                "/questDatabase:9/0:10/properties:10/betterquesting:10/name:8",
                "크리에이티브 RF",
            ),
            (
                "/questLines:9/7:10/properties:10/betterquesting:10/desc:8",
                "첫 장",
            ),
        ],
    );
}

#[test]
fn better_questing_split_has_toast_prose_not_toast_options() {
    let title = "properties:10.betterquesting:10.notification_title:8";
    let subtitle = "properties:10.betterquesting:10.notification_subtitle:8";
    check(
        Handler::BetterQuesting,
        "config/betterquesting/DefaultQuests/Quests/Dyson.json",
        json!({
            "questIDLow:4": 3039,
            "properties:10": {"betterquesting:10": {
                "name:8": "§9§l§nDyson Swarm Ground Unit",
                "desc:8": "Infinite power\nNeeds coolant.",
                "notification_title:8": "Swarm online",
                "notification_subtitle:8": "Ground unit built",
                "notification_style:8": "default"
            }},
            "questDatabase:9": [{"properties:10": {"betterquesting:10": {"name:8": "Not NBT"}}}]
        }),
        &[
            (
                "properties:10.betterquesting:10.name:8",
                "§9§l§nDyson Swarm Ground Unit",
            ),
            (
                "properties:10.betterquesting:10.desc:8",
                "Infinite power\nNeeds coolant.",
            ),
            (title, "Swarm online"),
            (subtitle, "Ground unit built"),
        ],
        &[
            (title, "스웜 가동"),
            (
                "properties:10.betterquesting:10.notification_style:8",
                "wrong",
            ),
        ],
        &[(
            "/properties:10/betterquesting:10/notification_title:8",
            "스웜 가동",
        )],
    );
}

#[test]
fn heracles_components_and_nested_elements_keep_lookups_and_commands() {
    check(
        Handler::Heracles,
        "config/heracles/quests/main/eye.json",
        json!({
            "display": {
                "title": {
                    "translate": "The Eye Map",
                    "with": [{"text": "Substitution"}],
                    "extra": [{"text": " Last note", "extra": [{"translate": "cave.quests.1.bonus"}]}, " Here"]
                },
                "subtitle": "Anchors",
                "description": [
                    "<h2>Extract the sap</h2>",
                    "<text><translate>cave.quests.sap.desc</translate></text>",
                    "Read [the guide](manual/start#sap)"
                ],
                "groups": {"Main": {"title": "Group identity", "position": [-230, -200]}}
            },
            "tasks": {"any_crop": {"type": "heracles:composite", "tasks": {
                "carrot": {"title": "Grow a carrot", "description": {"text": "Near the gate"}, "item": "minecraft:carrot"},
                "tag": {"title": "Tag identity"}
            }}},
            "rewards": {"choice": {"type": "heracles:selectable", "rewards": {
                "shout": {"title": "Announce it", "command": "/say The hunt is done"},
                "bow": {"item": {"nbt": {"display": {"text": "Named bow identity"}}}}
            }}}
        }),
        &[
            ("display.title.translate", "The Eye Map"),
            ("display.title.extra[0].text", " Last note"),
            ("display.title.extra[1]", " Here"),
            ("display.subtitle", "Anchors"),
            ("display.description[0]", "<h2>Extract the sap</h2>"),
            (
                "display.description[2]",
                "Read [the guide](manual/start#sap)",
            ),
            ("tasks.any_crop.tasks.carrot.title", "Grow a carrot"),
            (
                "tasks.any_crop.tasks.carrot.description.text",
                "Near the gate",
            ),
            ("rewards.choice.rewards.shout.title", "Announce it"),
        ],
        &[
            ("display.title.translate", "눈 지도"),
            ("display.description[0]", "<h2>수액 추출하기</h2>"),
            (
                "display.description[2]",
                "[안내문](manual/start#sap)을 읽으세요",
            ),
            ("display.title.with[0].text", "wrong"),
            ("display.description[1]", "wrong"),
            ("display.groups.Main.title", "wrong"),
            ("tasks.any_crop.tasks.tag.title", "wrong"),
            ("rewards.choice.rewards.shout.command", "wrong"),
        ],
        &[
            ("/display/title/translate", "눈 지도"),
            ("/display/description/0", "<h2>수액 추출하기</h2>"),
            (
                "/display/description/2",
                "[안내문](manual/start#sap)을 읽으세요",
            ),
        ],
    );
    assert!(
        apply(
            Handler::Heracles,
            "config/heracles/quests/main/eye.json",
            br#"{"display":{"description":"Read [the guide](manual/start#sap)"}}"#,
            &entries(&[(
                "display.description",
                "[안내문](wrong/start#sap)을 읽으세요"
            )]),
        )
        .is_err()
    );
}

#[test]
fn origins_only_reads_display_slots_and_typed_subpowers() {
    check(
        Handler::Origins,
        "kubejs/data/fable/origin_layers/fable.json",
        json!({
            "order": 7,
            "name": {"translate": "layer.fable.name"},
            "missing_name": "No origin",
            "missing_description": ["You have none.", {"text": " Choose one.", "color": "gold"}],
            "gui_title": {
                "choose_origin": {"text": "Choose a fable", "extra": [{"text": " today"}]},
                "view_origin": "Your fable",
                "opaque": {"text": "Not a GUI title"}
            },
            "origins": ["fable:avian", {"condition": {"name": "Not a label"}, "origins": ["fable:feline"]}]
        }),
        &[
            ("missing_name", "No origin"),
            ("missing_description[0]", "You have none."),
            ("missing_description[1].text", " Choose one."),
            ("gui_title.choose_origin.text", "Choose a fable"),
            ("gui_title.choose_origin.extra[0].text", " today"),
            ("gui_title.view_origin", "Your fable"),
        ],
        &[
            ("gui_title.choose_origin.text", "설화를 고르세요"),
            ("missing_description[1].text", " 하나를 고르세요."),
            ("name.translate", "wrong"),
            ("origins[0]", "wrong"),
            ("origins[1].condition.name", "wrong"),
            ("gui_title.opaque.text", "wrong"),
        ],
        &[
            ("/gui_title/choose_origin/text", "설화를 고르세요"),
            ("/missing_description/1/text", " 하나를 고르세요."),
        ],
    );
    let power = br#"{
        "type":"origins:multiple",
        "name":"Origin powers",
        "jump":{"type":"origins:launch","description":{"text":"Jump up"},"badges":[{"text":"Skyward","sprite":"fable:sky"}]},
        "condition":{"type":"origins:command","name":"Condition argument","command":"/say keep"},
        "opaque":{"text":"Arbitrary payload"}
    }"#;
    assert_eq!(
        extract(Handler::Origins, "data/fable/powers/jump.json", power).unwrap(),
        entries(&[
            ("name", "Origin powers"),
            ("jump.description.text", "Jump up"),
            ("jump.badges[0].text", "Skyward")
        ]),
    );
}

#[test]
fn puffish_categories_and_definitions_preserve_opaque_rewards() {
    check(
        Handler::PuffishSkills,
        r"kubejs\data\fable\puffish_skills\categories\combat\category.json",
        json!({
            "title": "Combat",
            "description": {"text": "Fight monsters", "clickEvent": {"action": "open_url", "value": "https://example.org"}},
            "background": "fable:combat",
            "starting_points": 2,
            "icon": {"type": "item", "data": {"title": "Opaque icon", "item": "minecraft:iron_sword"}}
        }),
        &[("title", "Combat"), ("description.text", "Fight monsters")],
        &[
            ("description.text", "몬스터와 싸우세요"),
            ("background", "wrong"),
            ("icon.data.title", "wrong"),
        ],
        &[("/description/text", "몬스터와 싸우세요")],
    );
    check(
        Handler::PuffishSkills,
        "data/fable/puffish_skills/categories/combat/definitions.json",
        json!({
            "health.1": {
                "title": "+1 Heart",
                "description": {"translate": "puffish.skills.health.desc", "extra": [{"text": " per rank"}]},
                "cost": 3,
                "rewards": [{"type": "puffish_skills:command", "data": {"text": "Opaque reward", "command": "/say reward"}}]
            },
            "_comment": {"title": "Author note"}
        }),
        &[
            (r"health\.1.title", "+1 Heart"),
            (r"health\.1.description.extra[0].text", " per rank"),
        ],
        &[
            (r"health\.1.title", "하트 +1"),
            (r"health\.1.description.translate", "wrong"),
            (r"health\.1.rewards[0].data.text", "wrong"),
            ("health.1.title", "not the same path"),
            ("_comment.title", "wrong"),
        ],
        &[("/health.1/title", "하트 +1")],
    );
}

#[test]
fn vault_quests_touch_only_names_and_description_text() {
    check(
        Handler::TheVaultQuest,
        "config/the_vault/quest/quests.json",
        json!({
            "quests": [
                {"name": "First Vault", "id": "vault:intro", "descriptionData": {
                    "description": [
                        {"text": "Open the vault", "color": "blue", "url": "https://example.org/guide"},
                        {"text": 3}, "This shape is not a segment object"
                    ],
                    "text": "Opaque description metadata"
                }, "reward": {"name": "Reward identity", "count": 3}},
                {"name": "Second Vault", "parents": ["vault:intro"]}
            ],
            "quests[0].name": "Literal property, not a quest name"
        }),
        &[
            ("quests[0].name", "First Vault"),
            (
                "quests[0].descriptionData.description[0].text",
                "Open the vault",
            ),
            ("quests[1].name", "Second Vault"),
        ],
        &[
            ("quests[0].name", "첫 보물 창고"),
            (
                "quests[0].descriptionData.description[0].text",
                "보물 창고를 여세요",
            ),
            ("quests[0].descriptionData.description[0].url", "wrong"),
            ("quests[0].descriptionData.description[1].text", "wrong"),
            ("quests[0].descriptionData.text", "wrong"),
            ("quests[0].reward.name", "wrong"),
        ],
        &[
            ("/quests/0/name", "첫 보물 창고"),
            (
                "/quests/0/descriptionData/description/0/text",
                "보물 창고를 여세요",
            ),
        ],
    );
}

#[test]
fn json_recovery_preserves_quoted_links_and_reports_unrecoverable_templates() {
    let path = "patchouli_books/book/en_us/entries/link.json";
    let bytes = "\u{feff}// heading\n{\"pages\": [{\"text\": \"See https://example.org/start\", \"url\": \"https://example.org/help\",},],}".as_bytes();
    assert_eq!(
        extract(Handler::Patchouli, path, bytes).unwrap(),
        entries(&[("pages[0].text", "See https://example.org/start")]),
    );
    let output = apply(
        Handler::Patchouli,
        path,
        bytes,
        &entries(&[("pages[0].text", "https://example.org/start 문서를 읽으세요")]),
    )
    .unwrap();
    let output: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        output,
        json!({"pages": [{"text": "https://example.org/start 문서를 읽으세요", "url": "https://example.org/help"}]})
    );
    for invalid in [
        b"{\"pages\": }".as_slice(),
        b"// note\n[\"not an object\"]",
        b"\xff",
    ] {
        let extraction = extract(Handler::Patchouli, path, invalid).unwrap_err();
        let applied = apply(Handler::Patchouli, path, invalid, &Entries::new()).unwrap_err();
        assert_eq!(extraction, applied);
        assert!(extraction.contains(path), "{extraction}");
    }
}
