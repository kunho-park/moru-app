use super::*;

const QUEST: &str = "config/ftbquests/quests/chapters/old_mill.snbt";

/// The texts of `rows`, each as the keys of its lines.
fn found<'r>(path: &str, rows: &[(&'r str, &'r str)]) -> Vec<Vec<&'r str>> {
    let texts = texts(path, rows.iter().copied());
    let keys = |text: Vec<usize>| text.into_iter().map(|at| rows[at].0).collect();
    texts.into_iter().map(keys).collect()
}

#[test]
fn a_sentence_over_several_rows_is_one_text() {
    let quest = [
        ("quests[0].title", "Rats!"),
        (
            "quests[0].description[0]",
            "Before we can enter the &6Mill&f, We need",
        ),
        ("quests[0].description[1]", "to find the key and the"),
        ("quests[0].description[10]", "Come back soon."),
        ("quests[0].description[2]", "Old lamp!"),
        ("quests[0].description[3]", "Then come back."),
        // The blank row between them is not in the file's list.
        ("quests[0].description[5]", "It is dark down there, so"),
        ("quests[0].description[6]", "take the lamp with you."),
    ];
    assert_eq!(
        found(QUEST, &quest),
        [
            vec![
                "quests[0].description[0]",
                "quests[0].description[1]",
                "quests[0].description[2]",
            ],
            vec!["quests[0].description[5]", "quests[0].description[6]"],
        ]
    );
    let lang = "mods/mill.jar!/assets/mill/lang/en_us.json";
    let tooltip = [
        ("item.mill.lamp.tooltip.1", "Lights up the cellar when the"),
        ("item.mill.lamp.tooltip.2", "wind is strong."),
        ("item.mill.lamp.lore_1", "이 등불로 오래된 방앗간의 문을"),
        ("item.mill.lamp.lore_2", "열 수 있습니다."),
    ];
    assert_eq!(found(lang, &tooltip).len(), 2);
}

#[test]
fn lists_lines_of_dialogue_and_what_cannot_be_told_apart_stay_rows() {
    let lines = |lines: &[&str]| {
        let keys: Vec<String> = (0..lines.len()).map(|n| format!("text[{n}]")).collect();
        let rows: Vec<_> = keys
            .iter()
            .map(String::as_str)
            .zip(lines.iter().copied())
            .collect();
        found(QUEST, &rows).len()
    };
    assert_eq!(
        lines(&[
            "The Miller: 7-10 coins",
            "The Baker: 4-7 coins",
            "Ask them nicely."
        ]),
        0
    );
    assert_eq!(lines(&["red", "blue", "green"]), 0);
    assert_eq!(lines(&["Frost Hammer", "Frost Lamp", "Old Key"]), 0);
    // It breaks by itself, has two values, or a colour for every letter.
    assert_eq!(
        lines(&["The mill turns and the\\nwheel sings and", "you listen."]),
        0
    );
    assert_eq!(lines(&["Give %s lamps to %s and", "come back."]), 0);
    assert_eq!(lines(&["&1T&2h&3e&4 &5m&6i&1l&2l and the", "wheel."]), 0);
    let spoken = [
        ("dialogue.mill.miller.1", "Come in, but do not wake the"),
        ("dialogue.mill.miller.2", "rats in the cellar."),
    ];
    assert!(found("assets/mill/lang/en_us.json", &spoken).is_empty());
    let pieces = [
        ("description[0]::jsonseg[0]", "Find the "),
        ("description[0]::jsonseg[1]", "key."),
    ];
    assert!(found(QUEST, &pieces).is_empty());
}

/// What a model that answers `answer` leaves in the rows of `lines`.
fn answered(lines: &[&str], answer: &str) -> Result<String, String> {
    let text = shield(lines);
    let restored = text.restore(answer).map_err(|error| error.to_string())?;
    text.laid_out(&restored)
}

#[test]
fn words_and_their_colours_go_to_any_line_and_the_lines_keep_their_place() {
    let source = [
        "       I need you to get a &bBucket&f of",
        "        &9Water&f to finish creating the",
        "                     &6Portal&f.",
    ];
    assert_eq!(
        shield(&source).protected,
        "I need you to get a {{COLOR1}}Bucket{{COLOR2}} of\n{{COLOR3}}Water{{COLOR2}} to finish creating the\n{{COLOR4}}Portal{{COLOR2}}."
    );
    let answer = "{{COLOR4}}차원문{{COLOR2}}을 완성하려면\n{{COLOR3}}물{{COLOR2}}을 담은\n{{COLOR1}}양동이{{COLOR2}}를 가져오세요.";
    let translated = answered(&source, answer).unwrap();
    assert_eq!(
        split(&translated, 3).unwrap(),
        [
            "       &6차원문&f을 완성하려면",
            "        &9물&f을 담은",
            "                     &b양동이&f를 가져오세요.",
        ]
    );
    let lines = split(&translated, 3).unwrap();
    let (had, has) = as_rows(&source, &lines).unwrap();
    let codes = |text: &str| {
        let mut codes: Vec<String> = text
            .match_indices('&')
            .map(|(at, _)| text[at..at + 2].to_owned())
            .collect();
        codes.sort();
        codes
    };
    assert_eq!(codes(&had), codes(&has));
}

#[test]
fn a_style_that_runs_into_the_next_line_ends_and_begins_there() {
    // It does so in the source too, where it is one style.
    let source = ["Take the &6Old&r", "&6Lamp&r with you and", "be careful."];
    let text = shield(&source);
    assert_eq!(
        text.protected,
        "Take the {{COLOR}}Old\nLamp{{RESET}} with you and\nbe careful."
    );
    assert_eq!(
        answered(
            &source,
            "조심하세요. 그리고\n{{COLOR}}낡은\n등불{{RESET}}을 가져가세요."
        )
        .unwrap(),
        "조심하세요. 그리고\n&6낡은&r\n&6등불&r을 가져가세요."
    );
    let on_one = answered(
        &source,
        "{{COLOR}}낡은 등불{{RESET}}을\n가져가고\n조심하세요.",
    )
    .unwrap();
    assert_eq!(on_one, "&6낡은 등불&r을\n가져가고\n조심하세요.");
    let (had, has) = as_rows(&source, &split(&on_one, 3).unwrap()).unwrap();
    assert_eq!((had.matches('&').count(), has.matches('&').count()), (2, 2));
}

#[test]
fn what_every_line_has_around_it_is_no_part_of_the_text() {
    let source = ["&7Lights the &ecellar&7 when the", "  &7wind is strong."];
    let text = shield(&source);
    assert_eq!(
        text.protected,
        "Lights the {{COLOR1}}cellar{{COLOR2}} when the\nwind is strong."
    );
    let translated = answered(
        &source,
        "바람이 세면\n{{COLOR1}}지하실{{COLOR2}}을 밝힙니다.",
    )
    .unwrap();
    assert_eq!(translated, "&7바람이 세면\n  &7&e지하실&7을 밝힙니다.");
    assert_eq!(
        unframed(&text, &translated),
        "바람이 세면\n&e지하실&7을 밝힙니다."
    );
    // A line without its grey is not like its source.
    let lines = ["바람이 세면", "  &7&e지하실&7을 밝힙니다."];
    assert_eq!(as_rows(&source, &lines), Err(Unlike::Style(0, "&7".into())));
}

#[test]
fn a_value_stays_in_its_line() {
    let source = [
        "Hold %s to see how the",
        "lamp burns in the <click:open_url:'a'>cellar</click>.",
    ];
    let text = shield(&source);
    assert!(
        text.laid_out(
            &text
                .restore("{{ARG}} 키를 누르면\n{{TAG1}}지하실{{TAG2}}이 보입니다.")
                .unwrap()
        )
        .is_ok()
    );
    let moved = text
        .restore("{{TAG1}}지하실{{TAG2}}을 보려면\n{{ARG}} 키를 누르세요.")
        .unwrap();
    assert_eq!(
        text.laid_out(&moved).unwrap_err(),
        "{{ARG}} belongs in line 1 and in no other"
    );
}

#[test]
fn a_text_in_too_few_or_too_many_lines_is_cut_anew() {
    let source = [
        "Before the tide comes in, bring",
        "the lamp to the harbour and",
        "wait.",
    ];
    let one = answered(
        &source,
        "밀물이 들어오기 전에 등불을 항구로 가져가서 기다리세요.",
    )
    .unwrap();
    assert_eq!(
        one,
        "밀물이 들어오기 전에 등불을\n항구로 가져가서\n기다리세요."
    );
    let four = answered(
        &source,
        "밀물이 들어오기\n전에 등불을\n항구로 가져가서\n기다리세요.",
    )
    .unwrap();
    assert_eq!(four.split('\n').count(), 3);
    // Without spaces it is cut between letters, not before a mark.
    let japanese = answered(&source, "潮が満ちる前に、港へ灯りを運んで待て。").unwrap();
    assert_eq!(japanese.split('\n').count(), 3);
    assert!(
        japanese
            .split('\n')
            .all(|line| !line.is_empty() && !line.starts_with(['、', '。']))
    );
    // Nothing tells where a value would go.
    let bound = ["Hold %s to see how the", "lamp burns and", "why."];
    assert!(answered(&bound, "{{ARG}} 키를 누르면 등불이 보입니다.").is_err());
    assert!(answered(&source, "기다려").is_err());
}
