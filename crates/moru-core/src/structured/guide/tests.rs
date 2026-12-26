use super::*;
use crate::handlers::Handler;
use crate::structured::inline::{KEEP_OPEN, LINK_OPEN};

fn apply(path: &str, page: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    crate::structured::written(Handler::Guide, path, page, translated)
}

fn entries(pairs: &[(&str, &str)]) -> Entries {
    pairs
        .iter()
        .map(|&(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

fn applied(path: &str, page: &str, translated: &[(&str, &str)]) -> String {
    String::from_utf8(apply(path, page.as_bytes(), &entries(translated)).unwrap()).unwrap()
}

const AE2: &str = "mods/ae2.jar!/assets/ae2/ae2guide/ae2-mechanics/channels.md";
const ORITECH: &str =
    "mods/oritech.jar!/assets/oracle_index/books/oritech/content/machines/pulverizer.mdx";

#[test]
fn pages_and_their_language_folders() {
    assert!(accepts(AE2));
    assert_eq!(
        locale_slot(AE2),
        Some((
            "assets/ae2/ae2guide/ae2-mechanics/channels.md".to_owned(),
            "en_us".to_owned()
        ))
    );
    assert_eq!(
        locale_slot("mods/ae2.jar!/assets/ae2/ae2guide/_ko_kr/ae2-mechanics/channels.md"),
        locale_slot(AE2).map(|(base, _)| (base, "ko_kr".to_owned()))
    );
    assert_eq!(
        target_path(AE2, "ko_kr").as_deref(),
        Some("mods/ae2.jar!/assets/ae2/ae2guide/_ko_kr/ae2-mechanics/channels.md")
    );
    // GuideME's default folder for a guide with id mymod:manual.
    assert_eq!(
        target_path(
            "mods/m.jar!/assets/mymod/guides/mymod/manual/index.md",
            "ja_jp"
        )
        .as_deref(),
        Some("mods/m.jar!/assets/mymod/guides/mymod/manual/_ja_jp/index.md")
    );

    assert_eq!(
        target_path(ORITECH, "ko_kr").as_deref(),
        Some(
            "mods/oritech.jar!/assets/oracle_index/books/oritech/translated/ko_kr/content/machines/pulverizer.mdx"
        )
    );
    assert_eq!(
        locale_slot(
            "mods/oritech.jar!/assets/oracle_index/books/oritech/translated/ko_kr/content/machines/pulverizer.mdx"
        ),
        locale_slot(ORITECH).map(|(base, _)| (base, "ko_kr".to_owned()))
    );
    assert_eq!(
        target_path(
            "mods/o.jar!/assets/oracle_index/books/oritech/docs/_meta.json",
            "ko_kr"
        )
        .as_deref(),
        Some("mods/o.jar!/assets/oracle_index/books/oritech/translated/ko_kr/docs/_meta.json")
    );
    // Books from before content/ and docs/ read .translated/.
    assert_eq!(
        target_path(
            "mods/o.jar!/assets/oracle_index/books/oritech/.content/a.mdx",
            "ko_kr"
        )
        .as_deref(),
        Some("mods/o.jar!/assets/oracle_index/books/oritech/.translated/ko_kr/.content/a.mdx")
    );
    assert_eq!(
        target_path(
            "mods/o.jar!/assets/oracle_index/books/oritech/resources/a.mdx",
            "ko_kr"
        )
        .as_deref(),
        Some("mods/o.jar!/assets/oracle_index/books/oritech/.translated/ko_kr/resources/a.mdx")
    );

    for other in [
        "mods/ae2.jar!/assets/ae2/ae2guide/assets/diagrams/channels.png",
        "mods/ae2.jar!/assets/ae2/ae2guide/assemblies/channels.snbt",
        "mods/o.jar!/assets/oracle_index/books/oritech/sinytra-wiki.json",
        "mods/o.jar!/assets/oracle_index/books/oritech/data/oritech/properties/item.json",
        "mods/o.jar!/assets/oracle_index/books/oritech/assets/oritech/a.mdx",
        "mods/x.jar!/assets/x/lang/en_us.json",
        "mods/create.jar!/assets/create/lang/README.md",
        "mods/x.jar!/assets/x/credits.md",
        "config/notes/readme.md",
    ] {
        assert!(!accepts(other), "{other}");
    }
}

#[test]
fn a_guide_in_a_folder_its_mod_has_named() {
    const PAGE: &str =
        "mods/mi.jar!/assets/modern_industrialization/mi_guidebook/lategame/fusion.md";
    let korean = PAGE.replace("mi_guidebook/", "mi_guidebook/_ko_kr/");
    assert!(accepts(PAGE) && accepts(&korean));
    assert_eq!(
        locale_slot(&korean),
        locale_slot(PAGE).map(|(base, _)| (base, "ko_kr".to_owned()))
    );
    assert_eq!(target_path(PAGE, "ko_kr").as_deref(), Some(korean.as_str()));

    let found = |page: &str| {
        crate::structured::extract(Handler::Guide, PAGE, page.as_bytes()).expect("a page")
    };
    let page = "---\r
item_ids:\r
  - modern_industrialization:fusion_reactor\r
navigation:\r
  title: \"Fusion\"\r
---\r
\r
Needs a lot of power.\r
";
    assert_eq!(
        found(page),
        entries(&[
            ("navigation.title", "Fusion"),
            ("text.1", "Needs a lot of power.")
        ])
    );
    // What else can lie there: notes for translators, books of other mods.
    for other in [
        "# Actions\n\nEvery mode has four.\n",
        "---\ntitle: Notes\n---\n\nnavigation:\n",
        "",
    ] {
        assert_eq!(found(other), Entries::new(), "{other}");
    }
}

const CHANNELS: &str = "---
navigation:
  parent: ae2-mechanics/ae2-mechanics-index.md
  title: Channels
  icon: controller
categories:
- network infrastructure
item_ids:
- ae2:controller
---

# Channels

Each <ItemLink id=\"controller\" /> face carries 32 channels, see [meteorites](ae2-mechanics/meteorites.md).
The `ae2:spatial` tag
stays as is.

<GameScene zoom=\"4\" interactive={true}>
  <ImportStructure src=\"../assets/assemblies/channels.snbt\" />
  <BoxAnnotation color=\"#dddddd\" min=\"0 0 0\" max=\"1 1 1\">
        More than 8 channels are cut off.
  </BoxAnnotation>
</GameScene>

* A smart cable carries **all** of them.
1.  Place the controller.

| Cell | Bytes |
| ---- | ----: |
| <ItemLink id=\"cell_1k\" /> | 1,024 |

![A diagram](../assets/diagrams/channels.png)
";

#[test]
fn guideme_prose_is_text_and_markup_is_kept() {
    let found = extract(AE2, CHANNELS.as_bytes()).unwrap();
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        entries(&[
            ("navigation.title", "Channels"),
            ("heading.1", "Channels"),
            (
                "text.1",
                "Each <ItemLink id=\"controller\" /> face carries 32 channels, see \
                 <md-link to=\"ae2-mechanics/meteorites.md\">meteorites</md-link>. \
                 The <md-keep raw=\"`ae2:spatial`\"/> tag stays as is."
            ),
            ("text.2", "More than 8 channels are cut off."),
            ("text.3", "A smart cable carries **all** of them."),
            ("text.4", "Place the controller."),
            ("cell.1", "Cell"),
            ("cell.2", "Bytes"),
        ])
        .into_iter()
        .collect::<Vec<_>>()
    );
}

#[test]
fn untranslated_pages_come_back_byte_for_byte() {
    let same = extract(AE2, CHANNELS.as_bytes()).unwrap();
    assert_eq!(
        apply(AE2, CHANNELS.as_bytes(), &same).unwrap(),
        CHANNELS.as_bytes()
    );
    let crlf = CHANNELS.replace('\n', "\r\n");
    assert_eq!(apply(AE2, crlf.as_bytes(), &same).unwrap(), crlf.as_bytes());
}

#[test]
fn translations_replace_only_their_text() {
    let page = applied(
        AE2,
        CHANNELS,
        &[
            ("navigation.title", "채널"),
            ("heading.1", "채널"),
            (
                "text.1",
                "<ItemLink id=\"controller\" /> 면마다 채널 32개가 지나가요. \
                 <md-link to=\"ae2-mechanics/meteorites.md\">운석</md-link>도 보세요. \
                 <md-keep raw=\"`ae2:spatial`\"/> 태그는\n그대로예요.",
            ),
            ("text.2", "채널이 8개를 넘으면 끊겨요."),
            ("cell.1", "셀|종류"),
        ],
    );
    let expected = CHANNELS
        .replace("  title: Channels", "  title: 채널")
        .replace("# Channels", "# 채널")
        .replace(
            "Each <ItemLink id=\"controller\" /> face carries 32 channels, see [meteorites](ae2-mechanics/meteorites.md).\nThe `ae2:spatial` tag\nstays as is.",
            "<ItemLink id=\"controller\" /> 면마다 채널 32개가 지나가요. [운석](ae2-mechanics/meteorites.md)도 보세요. `ae2:spatial` 태그는 그대로예요.",
        )
        .replace(
            "        More than 8 channels are cut off.",
            "        채널이 8개를 넘으면 끊겨요.",
        )
        .replace("| Cell | Bytes |", "| 셀\\|종류 | Bytes |");
    assert_eq!(page, expected);
}

const PULVERIZER: &str = "---
title: Pulverizer
id: oritech:pulverizer
type: block
custom:
    RF Capacity: \"50,000\"
---

The pulverizer grinds ores into dust using [motors](@oritech:motor).

**Crafting**
<CraftingRecipe
    slots={[
        '', 'oritech:motor', '',
    ]}
    result=\"oritech:pulverizer\"
    count={1}
/>

<Callout variant=\"info\">
    The spawner cannot be set to mob types in the `oritech:spawner_blacklist` tag.
</Callout>
<center>
<ModAsset location=\"oritech:area/enchanting\" width={640} />
</center>

> progress = 0.2 × energy^0.45
> [!NOTE]
";

#[test]
fn oracle_index_pages_keep_components_and_property_data() {
    let found = extract(ORITECH, PULVERIZER.as_bytes()).unwrap();
    assert_eq!(
        found.keys().map(String::as_str).collect::<Vec<_>>(),
        ["title", "text.1", "text.2", "text.3", "text.4"]
    );
    assert_eq!(found["title"], "Pulverizer");
    assert_eq!(
        found["text.1"],
        "The pulverizer grinds ores into dust using <md-link to=\"@oritech:motor\">motors</md-link>."
    );
    assert_eq!(found["text.2"], "**Crafting**");
    assert_eq!(found["text.4"], "progress = 0.2 × energy^0.45");

    let page = applied(
        ORITECH,
        PULVERIZER,
        &[
            ("title", "분쇄기: 기초"),
            (
                "text.3",
                "스포너는 <md-keep raw=\"`oritech:spawner_blacklist`\"/> 태그의 몹으로 바꿀 수 없어요.",
            ),
        ],
    );
    let expected = PULVERIZER
        .replace("title: Pulverizer", "title: \"분쇄기: 기초\"")
        .replace(
            "    The spawner cannot be set to mob types in the `oritech:spawner_blacklist` tag.",
            "    스포너는 `oritech:spawner_blacklist` 태그의 몹으로 바꿀 수 없어요.",
        );
    assert_eq!(page, expected);
}

#[test]
fn meta_titles_are_translated_and_names_kept() {
    let path = "mods/o.jar!/assets/oracle_index/books/oritech/docs/_meta.json";
    let meta = r#"{
  "getting_started": {
    "name": "\uD83D\uDCD5 Getting Started",
    "icon": null
  },
  "multiblocks.mdx": "Multiblocks",
  "index.mdx": "1"
}"#;
    let found = extract(path, meta.as_bytes()).unwrap();
    assert_eq!(
        found,
        entries(&[
            ("getting_started/name", "📕 Getting Started"),
            ("multiblocks.mdx", "Multiblocks"),
        ])
    );
    let written = applied(
        path,
        meta,
        &[
            ("getting_started/name", "📕 시작하기"),
            ("multiblocks.mdx", "멀티블록"),
        ],
    );
    assert_eq!(
        written,
        "{\n  \"getting_started\": {\n    \"name\": \"📕 시작하기\",\n    \"icon\": null\n  },\n  \"multiblocks.mdx\": \"멀티블록\",\n  \"index.mdx\": \"1\"\n}\n"
    );
}

#[test]
fn markup_reaches_the_model_as_whole_tokens() {
    // `{640}` alone would be its own placeholder and split the tag.
    let text = protect_inline(
        "See <ModAsset location=\"a\" width={640} /> and `100%` here.",
        0,
    );
    let protected = placeholder::protect(&text);
    assert_eq!(protected.placeholders.len(), 2, "{text}");
    assert!(
        protected
            .placeholders
            .iter()
            .all(|p| p.original.starts_with(KEEP_OPEN))
    );
    assert_eq!(
        restore_inline(&text, false),
        "See <ModAsset location=\"a\" width={640} /> and `100%` here."
    );
}

#[test]
fn links_in_links_have_an_end() {
    let nested = |deep: usize| {
        let (opens, closes) = ("[".repeat(deep), "](a.md)".repeat(deep));
        format!("See {opens}the page{closes}.")
    };
    let text = protect_inline(&nested(2), 0);
    assert_eq!(
        text,
        "See <md-link to=\"a.md\"><md-link to=\"a.md\">the page</md-link></md-link>."
    );
    // A page of a mod can have any number of them.
    let text = protect_inline(&nested(20_000), 0);
    assert_eq!(text.matches(LINK_OPEN).count(), MAX_LINKS);
    assert_eq!(text.matches(KEEP_OPEN).count(), 1);
}

#[test]
fn links_returned_out_of_order_keep_their_words() {
    assert_eq!(
        restore_inline("</md-link>운석<md-link to=\"a.md\"> 참고", false),
        "운석 참고"
    );
    assert_eq!(
        restore_inline(
            "<md-link to=\"a.md\">운석</md-link>과 <md-link to=\"b.md\">하늘</md-link>",
            false
        ),
        "[운석](a.md)과 [하늘](b.md)"
    );
}

#[test]
fn titles_are_quoted_only_when_yaml_needs_it() {
    assert_eq!(yaml_scalar("채널", Style::Plain), "채널");
    assert_eq!(yaml_scalar("채널: 기초", Style::Plain), "\"채널: 기초\"");
    assert_eq!(
        yaml_scalar("#1 \"채널\" \\", Style::Plain),
        "\"#1 \\\"채널\\\" \\\\\""
    );
    assert_eq!(yaml_scalar("It's", Style::Single), "'It''s'");
    assert_eq!(
        yaml_value("\"a \\\"b\\\" c\""),
        Some(("a \"b\" c".to_owned(), Style::Double))
    );
    assert_eq!(
        yaml_value("'it''s'"),
        Some(("it's".to_owned(), Style::Single))
    );
    assert_eq!(yaml_value("|"), None);
}
