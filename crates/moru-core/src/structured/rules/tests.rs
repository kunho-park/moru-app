use super::*;
use crate::structured::{Written, apply};

const BOOK: &str =
    "mods/pneumaticcraft.jar!/assets/pneumaticcraft/patchouli_books/book/en_us/entries/a.json";
const QUESTS: &str = "config/ftbquests/quests/chapters/intro.snbt";
const LAYOUT: &str = "config/fancymenu/customization/title.txt";
const LOOT: &str = "mods/harbor.jar!/data/harbor/loot_table/chests/dock.json";

fn refused(path: &str, key: &str, source: &str, target: &str) -> Vec<String> {
    RowRule::of(path).refusals(path, key, source, target)
}

#[test]
fn a_lang_file_takes_any_text() {
    for path in [
        "mods/a.jar!/assets/a/lang/en_us.json",
        "config/a/en_us.lang",
        "notes/readme.txt",
    ] {
        assert_eq!(
            refused(path, "a", "$(item)Drones/$ <b>", "{ \n"),
            Vec::<String>::new()
        );
    }
}

#[test]
fn each_reason_is_one_line_that_names_what_is_wrong() {
    for (path, key, source, target, reasons) in [
        (
            BOOK,
            "pages[0].text",
            "$(item)Drones/$ and [docs](https://moru.gg/a)",
            "$(item)드론$은 [문서](https://moru.gg/b)",
            vec![
                "markup /$ dropped (1x); it must appear exactly as in the source",
                "markup https://moru.gg/a dropped (1x); it must appear exactly as in the source",
                "markup https://moru.gg/b added or duplicated (1x); do not invent markup",
            ],
        ),
        (
            BOOK,
            "components[1].text",
            "About #item->iname#",
            "소개",
            vec!["markup #item->iname# dropped (1x); it must appear exactly as in the source"],
        ),
        (
            QUESTS,
            "quests[0].description[0]",
            "Use {pack.tool} now",
            "{\"text\":\"지금\"}",
            vec![
                "markup {pack.tool} dropped (1x); it must appear exactly as in the source",
                "markup {\"text\":\"지금\"} added or duplicated (1x); do not invent markup",
                "text reads as code here; it must stay plain text",
            ],
        ),
        (
            LAYOUT,
            "element[0].label",
            "Play",
            "시작\n끝",
            vec!["markup \\n added or duplicated (1x); do not invent markup"],
        ),
        (
            LOOT,
            "pools.0.entries.0.functions.0.title.0001",
            "Tides",
            "밀물과 썰물이 오가는 바다에 관한 아주 길고 자세한 기록이에요",
            vec!["text is too long here (34, at most 32); shorten it"],
        ),
        (BOOK, "name", "Drones", " ", vec!["translation is empty"]),
    ] {
        assert_eq!(refused(path, key, source, target), reasons, "{target}");
    }
}

/// The page a link points at may hold the same address in a macro.
#[test]
fn a_link_inside_a_macro_is_reported_with_the_macro() {
    assert_eq!(
        refused(
            BOOK,
            "pages[0].text",
            "$(l:https://moru.gg/a)Docs$(/l)",
            "문서"
        ),
        [
            "markup $(/l) dropped (1x); it must appear exactly as in the source",
            "markup $(l:https://moru.gg/a) dropped (1x); it must appear exactly as in the source",
        ]
    );
}

#[test]
fn the_writer_refuses_exactly_what_the_rule_refuses() {
    let book = br#"{"name":"Drones","pages":[{"text":"$(item)Drones/$ fly"},{"text":"$(item)Pads/$ land"}]}"#;
    let translated: Entries = [
        ("name", "드론"),
        ("pages[0].text", "$(item)드론은 날아요"),
        ("pages[1].text", "$(item)발판/$에 내려요"),
        ("pages[7].text", "없는 쪽"),
    ]
    .into_iter()
    .map(|(key, text)| (key.to_owned(), text.to_owned()))
    .collect();
    let Written {
        contents,
        taken,
        refused,
    } = apply(Handler::Patchouli, BOOK, book, &translated, &Entries::new()).unwrap();
    let source = super::super::extract(Handler::Patchouli, BOOK, book).unwrap();
    let written = super::super::extract(Handler::Patchouli, BOOK, &contents).unwrap();
    for (key, text) in &source {
        let reasons = self::refused(BOOK, key, text, &translated[key]);
        let kept = if reasons.is_empty() {
            &translated[key]
        } else {
            text
        };
        assert_eq!(&written[key], kept);
        assert_eq!(
            refused.iter().find(|(id, _)| id == key).map(|(_, r)| r),
            (!reasons.is_empty()).then_some(&reasons)
        );
    }
    assert_eq!((taken, refused.len()), (2, 1));
}

const TOLD: &str = r##"{ quests: [{
    description: [
        "   Bring me the &#3AADE4Frost Lamp&f and"
        "   some oil to light the &#FF8800Old Mill&f."
        "It is dark in there."
    ]
    id: "3A3AADE4FF880011"
}] }"##;

/// The quest above with its text of two lines translated as `lines`.
fn told(lines: [&str; 2]) -> (Vec<String>, String, Vec<String>) {
    let sources = crate::structured::extract(Handler::FtbQuests, QUESTS, TOLD.as_bytes()).unwrap();
    let keys: Vec<String> = sources.keys().cloned().collect();
    let translated = Entries::from_iter(keys.iter().cloned().zip([
        lines[0].to_owned(),
        lines[1].to_owned(),
        "그 안은 어둡습니다.".to_owned(),
    ]));
    let Written {
        contents, refused, ..
    } = apply(
        Handler::FtbQuests,
        QUESTS,
        TOLD.as_bytes(),
        &translated,
        &sources,
    )
    .unwrap();
    let left_out = refused.into_iter().map(|(key, _)| key).collect();
    (keys, String::from_utf8(contents).unwrap(), left_out)
}

#[test]
fn a_colour_may_move_to_another_line_of_its_text_and_a_text_is_written_whole_or_not() {
    let (_, written, refused) = told([
        "   &#FF8800오래된 방앗간&f을 밝히게",
        "   &#3AADE4서리 등불&f과 기름을 가져오세요.",
    ]);
    assert!(refused.is_empty(), "{refused:?}");
    assert!(
        written.contains("&#FF8800오래된 방앗간&f을 밝히게"),
        "{written}"
    );
    // One line lost a colour: both keep their source, the next text does not.
    let (keys, written, refused) = told([
        "   오래된 방앗간을 밝히게",
        "   &#3AADE4서리 등불&f과 기름을 가져오세요.",
    ]);
    assert_eq!(refused, keys[..2]);
    assert!(
        written.contains("Frost Lamp") && written.contains("to light the"),
        "{written}"
    );
    assert!(written.contains("그 안은 어둡습니다."), "{written}");
}

#[test]
fn a_packs_own_lines_of_a_text_are_kept_or_translated_anew_together() {
    let sources = crate::structured::extract(Handler::FtbQuests, QUESTS, TOLD.as_bytes()).unwrap();
    let own = |lines: [&str; 3]| {
        let lines = lines.into_iter().map(str::to_owned);
        let mut existing = Entries::from_iter(sources.keys().cloned().zip(lines));
        RowRule::of(QUESTS).retain_writable(QUESTS, &sources, &mut existing);
        existing.len()
    };
    let moved = [
        "&#FF8800방앗간&f에",
        "&#3AADE4등불&f을 가져오세요.",
        "어둡습니다.",
    ];
    assert_eq!(own(moved), 3);
    let lost = ["방앗간에", "&#3AADE4등불&f을 가져오세요.", "어둡습니다."];
    assert_eq!(own(lost), 1);
}
