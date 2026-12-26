use moru_core::glossary::filter::select_terms;

use super::*;

fn rows(answer: &str) -> Vec<(String, String)> {
    parse_translations(answer).unwrap().into_iter().collect()
}

#[test]
fn an_answer_is_read_however_a_model_wraps_it() {
    let wanted = [("1", "하나"), ("2.1", "둘")].map(|(id, text)| (id.to_owned(), text.to_owned()));
    for answer in [
        r#"{"1": "하나", "2.1": "둘"}"#,
        "Here you go:\n```json\n{\"1\": \"하나\", \"2.1\": \"둘\"}\n```\nDone.",
        r#"{"translations": {"1": "하나", "2.1": "둘"}}"#,
        r#"[{"id": 1, "translation": "하나"}, {"id": "2.1", "text": "둘"}]"#,
        r##"{"row 1": {"text": "하나"}, "#2.1": "둘"}"##,
        "1. 하나\n2.1 [title] \"둘\"",
    ] {
        assert_eq!(rows(answer), wanted, "{answer}");
    }
    // A row without a text is one the model forgot.
    assert_eq!(
        rows(r#"{"1": null, "2": "둘"}"#),
        [("2".to_owned(), "둘".to_owned())]
    );
    assert!(parse_translations("I cannot help with that.").is_err());
}

fn listed(texts: &[&str]) -> String {
    let vanilla = |source: &str, target: &str| TermRule::new(source, target, TermOrigin::Vanilla);
    let rules = [
        vanilla("Infested", "벌레 먹음"),
        vanilla("Mending", "수선"),
        vanilla("Drowned", "드라운드"),
        vanilla("Hoglin", "호글린"),
        TermRule::new("Frost Hammer", "서리 망치", TermOrigin::Extracted),
        TermRule::new("Source", "소스", TermOrigin::Extracted),
    ];
    let texts: Vec<(&str, &str)> = texts.iter().map(|text| ("", *text)).collect();
    let rules = select_terms(&rules, texts.iter().copied());
    names_in("en_us", &rules, &texts)
}

#[test]
fn a_word_is_listed_as_a_name_only_where_it_may_be_one() {
    // Everyday words of the game are names when they are written as such.
    assert_eq!(listed(&["The cellar is infested with rats."]), "");
    assert!(listed(&["It needs Mending to last."]).contains("Mending → 수선 (enchantment)"));
    // A name with one of them in it says it as the game does, or in its way.
    let part = listed(&["Go through the Drowned Gate."]);
    assert!(part.contains("Drowned → 드라운드 (mob)"), "{part}");
    assert!(!part.contains("## Decided names"), "{part}");
    assert!(listed(&["Killed by hoglins."]).contains("Hoglin → 호글린 (mob)"));
    // A pack's own name binds; the word in a sentence may be only the word.
    let both = listed(&["Swing &6Frost Hammers&r at the source of the noise."]);
    let (decided, maybe) = both
        .split_once("## Names, where a row means that thing")
        .unwrap();
    assert!(decided.contains("Frost Hammer → 서리 망치"));
    assert!(maybe.contains("Source → 소스"));
}

#[test]
fn another_mods_word_for_something_is_told_but_never_for_a_button() {
    let poppet = TermRule {
        hint: true,
        ..TermRule::new("Poppet", "부적", TermOrigin::Extracted)
    };
    let told = |key: &str, text: &str| {
        let rules = std::slice::from_ref(&poppet);
        names_in("en_us", rules, &[(key, text)])
    };
    let title = told("quests[0].title", "Poppet");
    let heading = "## Names, where a row means that thing\nPoppet → 부적";
    assert!(title.starts_with(heading), "{title}");
    assert!(told("gui.dolls.help", "Name the Poppet first").starts_with(heading));
    assert_eq!(told("gui.dolls.poppet", "Poppet"), "");
    assert_eq!(told("moru.dolls.0123456789abcdef", "[Poppet]"), "");
}

fn sign(id: &str, text: &str, note: &str) -> Line {
    Line::Row(Row {
        id: id.into(),
        key: String::new(),
        note: note.into(),
        text: text.into(),
    })
}

#[test]
fn what_holds_for_every_sign_and_a_long_note_are_said_once() {
    let note = "sign; only if the bell has rung twice";
    let room = "A sign has 4 lines of about 15 characters.";
    let ask = Ask {
        names: String::new(),
        passages: vec![
            Passage {
                heading: format!("Signs near 3 64 9. {room}"),
                lines: vec![sign("1", "Row 1", note), sign("2", "Row 2", note)],
            },
            Passage {
                heading: format!("Signs near 9 64 9. {room}"),
                lines: vec![sign("3", "Row 3", note)],
            },
        ],
    };
    let user = Prompts::new(Tier::Default, "en_us", "ko_kr")
        .translate(&ask)
        .user;
    assert_eq!(user.matches(room).count(), 1);
    assert!(user.contains("2 [as above] \"Row 2\""));
    // Each scene is read by itself.
    assert!(user.contains(&format!("3 [{note}] \"Row 3\"")));
    assert_eq!(asked(&user).len(), 3);
    assert_eq!(
        target_of(&Messages {
            system: String::new(),
            user
        }),
        Some("ko_kr")
    );
}
