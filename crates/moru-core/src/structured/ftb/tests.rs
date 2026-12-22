use super::{MAX_DEPTH, extract, nbt};
use crate::handlers::Handler;
use crate::parsers::Entries;

mod versions;

const SNBT: &str = "config/ftbquests/quests/chapters/intro.snbt";
const JSON5: &str = "config/ftbquests/quests/lang/ja_jp/chapters/powah.json5";
const NBT: &str = "config/ftbquests/quests/chapters/intro.NBT";

fn entries<const N: usize>(fields: [(&str, &str); N]) -> Entries {
    fields
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

fn apply(path: &str, book: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    crate::structured::written(Handler::FtbQuests, path, book, translated)
}

#[test]
fn snbt_preserves_comments_layout_item_tags_and_typed_arrays() {
    let source = br#"{
  # An FTB chapter with the usual comma-free style.
  id: "0000000000000001"
  title: "&6Welcome&r"
  icon: {
    id: "minecraft:book"
    Count: 1b
    tag: { display: { Name: '{"text":"Guide Icon","italic":true}', Lore: ["Open %s"] } }
  }
  quests: [{
    title: First
    subtitle: "Find the crafting table"
    description: [
      "Craft %s"
      ""
      "{@pagebreak}"
      '{"value":3}'
    ]
    rewards: [{ type: "command", command: "/say untouched" }]
    x: 1.25d
    y: -0.0f
    optional: false
    opaque: [B; 1b, -128b]
    scores: [I; 1, 2]
    history: [L; 3L]
    ids: [L;]
  }]
}"#;
    let found = extract(SNBT, source).unwrap();
    assert_eq!(
        found,
        entries([
            ("title", "&6Welcome&r"),
            ("icon.tag.display.Name::jsonseg[0]", "Guide Icon"),
            ("icon.tag.display.Lore[0]", "Open %s"),
            ("quests[0].title", "First"),
            ("quests[0].subtitle", "Find the crafting table"),
            ("quests[0].description[0]", "Craft %s"),
        ])
    );
    let out = apply(
        SNBT,
        source,
        &entries([
            ("title", "&6환영&r"),
            ("quests[0].title", "첫 단계"),
            ("quests[0].description[0]", "\"%s\" 만들기\n탐험 & 제작"),
            ("quests[0].description[3]", "not a component replacement"),
            ("quests[0].rewards[0].command", "/say modified"),
        ]),
    )
    .unwrap();
    let output = std::str::from_utf8(&out).unwrap();
    for unchanged in [
        "# An FTB chapter with the usual comma-free style.",
        "Count: 1b",
        "x: 1.25d",
        "y: -0.0f",
        "optional: false",
        "\"\"",
        "{@pagebreak}",
        r#"'{"value":3}'"#,
        "/say untouched",
        "[B; 1b, -128b]",
        "[I; 1, 2]",
        "[L; 3L]",
        "[L;]",
    ] {
        assert!(output.contains(unchanged));
    }
    let rewritten = extract(SNBT, &out).unwrap();
    assert_eq!(rewritten["title"], "&6환영&r");
    assert_eq!(rewritten["quests[0].title"], "첫 단계");
    assert_eq!(
        rewritten["quests[0].description[0]"],
        "\"%s\" 만들기\n탐험 \\& 제작"
    );
    assert_eq!(apply(SNBT, source, &found).unwrap(), source);
}

#[test]
fn raw_components_use_legacy_dfs_order_and_keep_event_payloads_literal() {
    let source = br#"{
  quests: [{ description: [
    '["", {"extra":[{"text":"Extra"}, " Tail"], "text":"Click Here", "underlined":true, "clickEvent": { "value" : "/open_guideme ftb:guide open" }, "hoverEvent":{"contents":{"text":"Secret"}}}]',
    '{"translate":"game.opaque"}',
    '{@pagebreak}',
  ] }]
}"#;
    let found = extract(SNBT, source).unwrap();
    assert_eq!(
        found,
        entries([
            ("quests[0].description[0]::jsonseg[0]", "Click Here"),
            ("quests[0].description[0]::jsonseg[1]", "Extra"),
            ("quests[0].description[0]::jsonseg[2]", " Tail"),
        ])
    );
    let out = apply(
        SNBT,
        source,
        &entries([
            ("quests[0].description[0]::jsonseg[0]", "여기 & 저기"),
            ("quests[0].description[0]::jsonseg[1]", "더 보기"),
            ("quests[0].description[0]::jsonseg[9]", "does not exist"),
            (
                "quests[0].description[0]",
                "unsafe whole component replacement",
            ),
            ("quests[0].description[1]", "opaque"),
        ]),
    )
    .unwrap();
    let rewritten = extract(SNBT, &out).unwrap();
    assert_eq!(
        rewritten,
        entries([
            ("quests[0].description[0]::jsonseg[0]", "여기 & 저기"),
            ("quests[0].description[0]::jsonseg[1]", "더 보기"),
            ("quests[0].description[0]::jsonseg[2]", " Tail"),
        ])
    );
    let text = std::str::from_utf8(&out).unwrap();
    assert!(text.contains(r#"\"clickEvent\": { \"value\" : \"/open_guideme ftb:guide open\" }"#));
    assert!(text.contains(r#"\"hoverEvent\":{\"contents\":{\"text\":\"Secret\"}}"#));
    assert!(text.contains(r#"'{"translate":"game.opaque"}'"#));
}

#[test]
fn json5_locale_keys_and_inline_rewards_keep_item_components_opaque() {
    let source = concat!(
        "\u{feff}",
        r#"{
  // Japanese source locale, not inferred from the text or the filename.
  "quest.33816AF0E699F19F.quest_desc": ["このブロックは充電します。", "", "{@pagebreak}",],
  "quest.6B2027DA7AA6FF34.quest_subtitle": 'Forbidden \\& Arcane power',
  "chapter.2A6EBEEBAB882679.chapter_subtitle": ['Energy \
Cables',],
  tit\u006ce: '電気 \uD83D\uDE3A',
  icon: { id: 'powah:energy_cell_basic', count: 1, components: {
    'minecraft:custom_name': { text: 'R', extra: [{ text: 'a' }] },
  } },
  quests: [{
    id: '6B2027DA7AA6FF34', size: 0x2, x: +.5, optional: true,
    rewards: [{ type: 'toast', description: 'Found &aUraninite&r!', },],
  }],
  π: 0x80000000000000001, maxPower: Infinity, notSet: NaN, offset: -0,
}"#
    );
    let found = extract(JSON5, source.as_bytes()).unwrap();
    assert_eq!(
        found,
        entries([
            (
                "quest.33816AF0E699F19F.quest_desc[0]",
                "このブロックは充電します。"
            ),
            (
                "quest.6B2027DA7AA6FF34.quest_subtitle",
                r"Forbidden \& Arcane power"
            ),
            (
                "chapter.2A6EBEEBAB882679.chapter_subtitle[0]",
                "Energy Cables"
            ),
            ("title", "電気 😺"),
            ("quests[0].rewards[0].description", "Found &aUraninite&r!"),
        ])
    );
    let out = apply(
        JSON5,
        source.as_bytes(),
        &entries([
            (
                "quest.33816AF0E699F19F.quest_desc[0]",
                "이 블록은 충전해요.",
            ),
            ("quests[0].rewards[0].description", "&aUraninite&r 발견!"),
            ("icon.components.minecraft:custom_name.text", "Do not write"),
            ("quests[0].id", "Do not write"),
        ]),
    )
    .unwrap();
    assert_eq!(
        out,
        source
            .replacen(
                "\"このブロックは充電します。\"",
                "\"이 블록은 충전해요.\"",
                1
            )
            .replacen("'Found &aUraninite&r!'", "\"&aUraninite&r 발견!\"", 1)
            .as_bytes(),
    );
    assert_eq!(
        extract(JSON5, &out).unwrap()["quest.33816AF0E699F19F.quest_desc[0]"],
        "이 블록은 충전해요."
    );
}

fn nbt_string(output: &mut Vec<u8>, bytes: &[u8]) {
    output.extend(u16::try_from(bytes.len()).unwrap().to_be_bytes());
    output.extend_from_slice(bytes);
}

fn tag(output: &mut Vec<u8>, kind: u8, name: &str) {
    output.push(kind);
    nbt_string(output, name.as_bytes());
}

fn nbt_book(title: &[u8], description: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    tag(&mut data, 10, "chapter");
    tag(&mut data, 8, "title");
    nbt_string(&mut data, title);
    tag(&mut data, 5, "scale");
    data.extend([0x7f, 0xc0, 0x00, 0x42]); // Preserve the NaN bits.
    tag(&mut data, 2, "short");
    data.extend(1_i16.to_be_bytes());
    tag(&mut data, 7, "flags");
    data.extend(2_i32.to_be_bytes());
    data.extend([0xff, 0x7f]);
    tag(&mut data, 11, "scores");
    data.extend(2_i32.to_be_bytes());
    data.extend(i32::MIN.to_be_bytes());
    data.extend(2_i32.to_be_bytes());
    tag(&mut data, 12, "times");
    data.extend(1_i32.to_be_bytes());
    data.extend(i64::MIN.to_be_bytes());
    tag(&mut data, 9, "emptyLongs");
    data.extend([4, 0, 0, 0, 0]);
    tag(&mut data, 9, "quests");
    data.push(10);
    data.extend(1_i32.to_be_bytes());
    tag(&mut data, 8, "id");
    nbt_string(&mut data, b"867AF0FF");
    tag(&mut data, 9, "description");
    data.push(8);
    data.extend(2_i32.to_be_bytes());
    nbt_string(&mut data, b"");
    nbt_string(&mut data, description);
    data.extend([0, 0]); // Quest and root TAG_End.
    data
}

#[test]
fn nbt_preserves_named_root_binary_types_and_raw_or_gzip_wrapper() {
    let title = [b'N', 0xc0, 0x80, 0xed, 0xa0, 0xbd, 0xed, 0xb8, 0xba];
    let raw = nbt_book(&title, b"Follow the guide");
    let updated = nbt_book("첫 퀘스트".as_bytes(), "가이드를 보세요".as_bytes());
    let translated = entries([
        ("chapter.title", "첫 퀘스트"),
        ("chapter.quests[0].description[1]", "가이드를 보세요"),
        ("chapter.quests[0].id", "cannot change ids"),
    ]);
    let gzip = nbt::deflate(&raw).unwrap();
    for (source, compressed) in [(&raw, false), (&gzip, true)] {
        let extracted = extract(NBT, source).unwrap();
        assert_eq!(
            extracted,
            entries([
                ("chapter.title", "N\0😺"),
                ("chapter.quests[0].description[1]", "Follow the guide"),
            ])
        );
        assert_eq!(apply(NBT, source, &extracted).unwrap(), *source);
        let output = apply(NBT, source, &translated).unwrap();
        if compressed {
            assert!(output.starts_with(&[0x1f, 0x8b]));
            assert_eq!(nbt::inflate(&output).unwrap(), updated);
        } else {
            assert_eq!(output, updated);
        }
    }
    // Legacy v1 also read ordinary UTF-8 binary strings, including astral text.
    let source = nbt_book("Guide 😺".as_bytes(), b"Read");
    let target = apply(NBT, &source, &entries([("chapter.title", "책 😺")])).unwrap();
    assert_eq!(target, nbt_book("책 😺".as_bytes(), b"Read"));
}

#[test]
fn malformed_documents_and_oversized_nbt_strings_fail_without_output() {
    let valid = nbt_book(b"First Quest", b"Read this");
    let mut trailing = valid.clone();
    trailing.push(0);
    let mut invalid_length = vec![10, 0, 0];
    tag(&mut invalid_length, 7, "bytes");
    invalid_length.extend((-1_i32).to_be_bytes());
    let mut broken_gzip = nbt::deflate(&valid).unwrap();
    broken_gzip.truncate(broken_gzip.len() - 1);
    let malformed = [
        (SNBT, br#"{title 'no colon'}"#.as_slice()),
        (SNBT, br#"{title: 'Valid', opaque: [I; 1, 'not a number']}"#),
        (SNBT, br#"{title: 'Valid', tags: [1, 2L]}"#),
        (JSON5, br#"{title: 'First',,}"#),
        (JSON5, br#"{title: 'First' amount: 1}"#),
        (JSON5, br#"{title: 'First', opaque: '\uD800'}"#),
        (NBT, &valid[..valid.len() - 1]),
        (NBT, &trailing),
        (NBT, &invalid_length),
        (NBT, &broken_gzip),
    ];
    for (path, data) in malformed {
        assert!(extract(path, data).is_err(), "{path}: {data:?}");
        assert!(
            apply(path, data, &Entries::new()).is_err(),
            "{path}: {data:?}"
        );
    }
    let too_long = "😺".repeat(11_000); // < 65535 bytes in UTF-8, > 65535 in MUTF-8.
    let result = apply(NBT, &valid, &entries([("chapter.title", &too_long)]));
    assert_eq!(
        result.unwrap_err(),
        "chapter.title: text is too long here (66000, at most 65535); shorten it"
    );
}

#[test]
fn quest_and_component_nesting_is_bounded() {
    let depth = MAX_DEPTH + 2;
    let document = format!(
        "{{title: {}\"Nested\"{}}}",
        "[".repeat(depth),
        "]".repeat(depth)
    );
    for path in [SNBT, JSON5] {
        assert!(
            extract(path, document.as_bytes())
                .unwrap_err()
                .contains("nesting")
        );
    }
    let raw_component = format!("{}\"Deep\"{}", "[".repeat(depth), "]".repeat(depth));
    let document = format!(
        "{{title: {}}}",
        serde_json::to_string(&raw_component).unwrap()
    );
    assert!(
        extract(JSON5, document.as_bytes())
            .unwrap_err()
            .contains("embedded component")
    );
    let mut raw = vec![10, 0, 0];
    for _ in 0..depth {
        tag(&mut raw, 10, "quest");
    }
    raw.resize(raw.len() + depth + 1, 0);
    assert!(extract(NBT, &raw).unwrap_err().contains("nesting"));
}
