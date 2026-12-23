//! Lines a map types out: a letter in each element of a list, and commands
//! that each show or add a little more.

use super::scenes::{chunk, command};
use super::*;

const LIST: &str = "datapacks/p/data/p/functions/f.mcfunction";

/// A list with one component for each part of `line` between its bars.
fn spelled(line: &str) -> String {
    let letters = line.split('|');
    let letters = letters.map(|text| format!("'{{\"text\":\"{text}\"}}'"));
    format!("[{}]", letters.collect::<Vec<_>>().join(","))
}

/// `Hi` as `H|i`.
fn barred(line: &str) -> String {
    let letters: Vec<String> = line.chars().map(String::from).collect();
    letters.join("|")
}

/// The texts of the lists in a function, barred.
fn lists(function: &str) -> Vec<String> {
    let texts = |line: &str| {
        let texts = line.split("{\"text\":\"").skip(1);
        let texts = texts.map(|rest| rest.split('"').next().unwrap());
        texts.collect::<Vec<_>>().join("|")
    };
    function.lines().map(texts).collect()
}

/// The rows of a map with only this function, and the function in a copy with
/// these translations, whose rows have to be those.
fn translated(function: &str, translations: &[(&str, &str)]) -> (Vec<(String, String)>, String) {
    let world = small(3465, "1.20.1", "", function);
    let own = rows(&scan(&world.root));
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        let found = translations.iter().find(|(source, _)| *source == text);
        Some(found.unwrap_or_else(|| panic!("{text:?}")).1.to_owned())
    });
    assert_eq!(copy.refused, []);
    let read = rows(&scan(&copy.path));
    let wanted = |(key, text): &(String, String)| {
        let new = translations.iter().find(|(source, _)| source == text);
        (key.clone(), new.unwrap().1.to_owned())
    };
    assert_eq!(read, own.iter().map(wanted).collect::<Vec<_>>());
    let written = std::fs::read_to_string(copy.path.join(LIST)).unwrap();
    (own, written)
}

#[test]
fn a_line_in_letters_is_one_text_that_keeps_its_signals() {
    // `^1` is a pause, `\E2` a face, `\[C]` a name; a space of the map's own
    // font stands behind each letter of the last.
    let lines = [
        r"\\|E|2|*| |H|e|l|l|o|^|1|!|\\n  |*| |H|o|w| |a|r|e| |y|o|u|?|/",
        r"\\\\[C]|,| |w|a|i|t|.|.|.|/|%|%",
        "R\u{f801}|u\u{f801}|n\u{f801}|!\u{f801}",
        "G|o| |a|w|a|y",
        // Only the point has one.
        "*\u{f801}| |I| |k|n|o|w",
    ];
    let function = |lines: &[&str]| {
        let line = |line: &&str| {
            format!(
                "data modify storage p:talk line set value {}",
                spelled(line)
            )
        };
        lines.iter().map(line).collect::<Vec<_>>().join("\n")
    };
    let translations = [
        ("* Hello%1$s!\n* How are you?", "* 안녕%1$s!\n* 요즘 어때?"),
        ("%1$s, wait...", "%1$s, 잠깐만..."),
        ("Run!", "도망쳐!"),
        ("Go away", "Weg da, du"),
        ("* I know", "* 알아"),
    ];
    let (own, written) = translated(&function(&lines), &translations);
    let own: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(own, translations.map(|(source, _)| source));
    assert_eq!(
        lists(&written),
        [
            r"\\|E|2|*| |안||녕|||^|1|!|\\n  |*| |요||즘|| ||어||때|||?|/",
            r"\\\\[C]|,| |잠|깐|만||.|.|.|/|%|%",
            "도\u{f801}|망\u{f801}|쳐\u{f801}|!\u{f801}",
            "We|g| d|a|, |d|u",
            "*\u{f801}| |알|||아||",
        ]
    );
}

#[test]
fn a_line_in_letters_breaks_anew_and_keeps_its_columns() {
    let function = format!(
        "data modify storage p:talk line set value {}",
        spelled(&format!(
            r"{}|\\n  | | |{}|\\n  |{}|{}|{}|{}",
            barred("* This is a long"),
            barred("line."),
            barred("        "),
            barred("Yes"),
            barred("         "),
            barred("No")
        ))
    );
    let source = "* This is a long\nline.\nYes         No";
    for (translation, expected) in [
        // As it was broken.
        (
            "* 이건 긴\n문장이야.\n네         아니요",
            r"*| |이|||건|||| |||긴||||\\n  | | |문|장|이|야|.|\\n  | | | | | | | | |네||| | | | | | | | | |아니|요",
        ),
        // On fewer lines than there are, and all of them wider than any was.
        (
            "* 이건 정말로 아주 긴 문장이라서 다시 나눠야 해.",
            r"*| |이|건|| |정||말|로|| |아||주||\\n  | | |긴 |문장|이라|서 |다시|\\n  | | | | | | | | |나||눠||야||| ||해||.||",
        ),
    ] {
        let copy = |_: &str, text: &str| {
            assert_eq!(text, source);
            Some(translation.to_owned())
        };
        let written = function_with(3465, &function, copy);
        let written = lists(&written).remove(0);
        assert_eq!(
            written.split('|').count(),
            lists(&function)[0].split('|').count()
        );
        assert_eq!(written, expected, "{translation}");
    }
}

#[test]
fn colours_in_a_line_of_letters_are_pieces_and_drawn_letters_stay() {
    let part = |line: &str, look: &str| {
        let letter =
            |c: char| format!("'{{\"text\":\"{c}\"{look}}}'").replace("{c}", &c.to_string());
        line.chars().map(letter).collect::<Vec<_>>().join(",")
    };
    let drawn: Vec<String> = "You idiot"
        .chars()
        .map(|c| match c {
            ' ' => "'{\"text\":\" \"}'".to_owned(),
            c => format!(
                "'{{\"text\":\"{c}\",\"font\":\"p:shake/{}\"}}'",
                c.to_lowercase()
            ),
        })
        .collect();
    let world = small(
        3465,
        "1.20.1",
        "",
        &format!(
            "data modify storage p:t a set value [{},{},{}]\n\
             data modify storage p:t b set value [{}]\n\
             data modify storage p:t keys set value {}",
            part("I am ", ""),
            part("Rose", ",\"color\":\"red\""),
            part(" now.", ""),
            drawn.join(","),
            spelled(&barred("abcdefghijkl")),
        ),
    );
    assert_eq!(left(&world), [("You idiot".to_owned(), Reason::Drawn)]);
    let copy = copy_to(&world.root, &world.out, "copy", |key, text| {
        assert_eq!(
            (key, text),
            ("f#1.typed.styled.fixed", "I am <2>Rose<3> now.")
        );
        Some("이제 난 <2>장미<3>야.".to_owned())
    });
    assert_eq!(refused(&copy), []);
    let written = std::fs::read_to_string(copy.path.join(LIST)).unwrap();
    assert_eq!(lists(&written)[0], "이|제| |난| |장||미||야||||.");
    assert_eq!(written.matches("\"color\":\"red\"").count(), 4);
    // A character the map would act on.
    let copy = copy_to(&world.root, &world.out, "signal", |_, _| {
        Some("나/너는 <2>장미<3>야.".to_owned())
    });
    let why = crate::world::Refusal::ReadsAsCode.to_string();
    assert_eq!(refused(&copy), [("f#1.typed.styled.fixed", why)]);
}

/// Every text `template` shows in place of `{}`, line by line of `written`:
/// nothing else in a line may be another.
fn shown(templates: &[&str], written: &str) -> Vec<String> {
    let lines = written.lines().enumerate().map(|(at, line)| {
        let (before, after) = templates[at % templates.len()].split_once("{}").unwrap();
        let text = line
            .strip_prefix(before)
            .and_then(|rest| rest.strip_suffix(after));
        text.unwrap_or_else(|| panic!("{line}")).to_owned()
    });
    lines.collect()
}

#[test]
fn commands_that_show_more_and_more_are_one_line() {
    let grown = |line: &str| -> Vec<String> {
        let ends = line.char_indices().map(|(at, c)| at + c.len_utf8());
        ends.map(|end| line[..end].to_owned()).collect()
    };
    for (template, source, translation, steps, expected) in [
        (
            r#"title @a actionbar {"text":"{}","color":"gold"}"#,
            "Hello there!",
            "안녕하세요!",
            grown("Hello there!"),
            "안|안|안녕|안녕|안녕하|안녕하|안녕하세|안녕하세|안녕하세요|안녕하세요|안녕하세요|안녕하세요!",
        ),
        // Whoever counts to three sees it, and something blinks.
        (
            r#"execute as @a[scores={t=1}] run title @s title "{}""#,
            "Wake up",
            "Wach endlich auf",
            ["W_", "Wa", "Wak_", "Wake", "Wake _", "Wake u", "Wake up"]
                .map(str::to_owned)
                .to_vec(),
            "W_|Wa|Wach _|Wach end|Wach endlic_|Wach endlich a|Wach endlich auf",
        ),
        // Typed and wiped away again.
        (
            "bossbar set p:talk name \"{}\"",
            "Go on",
            "계속해",
            ["G", "Go", "Go ", "Go o", "Go on", "Go o", "Go", "G"]
                .map(str::to_owned)
                .to_vec(),
            "계|계속|계속|계속해|계속해|계속해|계속|계",
        ),
        // The name in brackets is there from the start.
        (
            r#"tellraw @a ["{}"]"#,
            "[Guide] Come in!",
            "[안내자] 들어와!",
            [
                "[Guide] C",
                "[Guide] Com",
                "[Guide] Come i",
                "[Guide] Come in!",
            ]
            .map(str::to_owned)
            .to_vec(),
            "[안내자] 들|[안내자] 들어|[안내자] 들어와|[안내자] 들어와!",
        ),
        // Whole words, one after the other.
        (
            r#"title @a subtitle "{}""#,
            "One of us will not return",
            "우리 중 한 명은 돌아오지 못한다",
            [
                "One",
                "One of",
                "One of us",
                "One of us will",
                "One of us will not",
                "One of us will not return",
            ]
            .map(str::to_owned)
            .to_vec(),
            "우리 |우리 중 |우리 중 한 |우리 중 한 명은 돌아오지|우리 중 한 명은 돌아오지|우리 중 한 명은 돌아오지 못한다",
        ),
        // A colour code, an argument and a letter of many parts are never cut.
        (
            r#"$tellraw @a "{}""#,
            "Stay §cclose, $(who)",
            "§c$(who), e\u{301}👩‍👧‍👦!",
            [
                "S",
                "Sta",
                "Stay §cc",
                "Stay §cclo",
                "Stay §cclose,",
                "Stay §cclose, $(who)",
            ]
            .map(str::to_owned)
            .to_vec(),
            "§c$(who)|§c$(who)|§c$(who)|§c$(who)|§c$(who),|§c$(who), e\u{301}👩‍👧‍👦!",
        ),
    ] {
        let function: Vec<String> = steps
            .iter()
            .map(|step| template.replace("{}", step))
            .collect();
        let world = small(4440, "1.21.10", "", &function.join("\n"));
        let own = rows(&scan(&world.root));
        assert_eq!(own.len(), 1, "{own:?}");
        assert_eq!(own[0].1, source);
        let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
            Some(translation.to_owned())
        });
        assert_eq!(copy.refused, []);
        let written = std::fs::read_to_string(copy.path.join(function_path(4440))).unwrap();
        assert_eq!(shown(&[template], &written).join("|"), expected);
    }
}

#[test]
fn a_letter_taken_back_is_no_part_of_the_line() {
    let steps = [
        "C",
        "Ca",
        "Caf",
        "Cafe",
        "Caf",
        "Café",
        "Café i",
        "Café ici",
    ];
    let step = |text: &&str| format!("title @a actionbar \"{text}\"");
    let function: Vec<String> = steps.iter().map(step).collect();
    let world = small(3465, "1.20.1", "", &function.join("\n"));
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        let translations = [("Cafe", "Kafe"), ("Café ici", "Kaffee hier")];
        let found = translations.iter().find(|(source, _)| *source == text);
        Some(found.unwrap_or_else(|| panic!("{text:?}")).1.to_owned())
    });
    let written = std::fs::read_to_string(copy.path.join(LIST)).unwrap();
    let written: Vec<&str> = written.split('"').skip(1).step_by(2).collect();
    let expected = "Ka|Kaf|Kaffe|Kafe|Kaffe|Kaffee|Kaffee hi|Kaffee hier";
    assert_eq!(written.join("|"), expected);
}

#[test]
fn letters_that_draw_a_bar_are_no_line() {
    let line = |letters: &str| {
        format!(
            "data modify storage p:x line set value {}",
            spelled(&barred(letters))
        )
    };
    let lines = ["FFFF200000", "0123456789", "Ooooh", "zzzz..."].map(line);
    let world = small(3465, "1.20.1", "", &lines.join("\n"));
    let own = rows(&scan(&world.root));
    let own: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(own, ["Ooooh", "zzzz..."]);
}

#[test]
fn a_line_pauses_where_its_translation_does() {
    // Each function waits before the next letter, and longer after a stop.
    let steps = [
        "W",
        "Wa",
        "Wai",
        "Wait",
        "Wait.",
        "Wait. W",
        "Wait. Wh",
        "Wait. Who",
        "Wait. Who,",
        "Wait. Who, me",
        "Wait. Who, me?",
    ];
    let world = small(3465, "1.20.1", "", "");
    let path = |at: usize| format!("datapacks/p/data/p/functions/talk{at}.mcfunction");
    for (at, step) in steps.iter().enumerate() {
        let after = if step.ends_with(['.', ',']) { 20 } else { 2 };
        let next = at + 1;
        let line =
            format!("title @a actionbar \"{step}\"\nschedule function p:talk{next} {after}t");
        world.file(&path(at), line);
    }
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        assert_eq!(text, "Wait. Who, me?");
        Some("Un momento. ¿Quién, yo?".to_owned())
    });
    let shown = |at: usize| {
        let written = std::fs::read_to_string(copy.path.join(path(at))).unwrap();
        written.split('"').nth(1).unwrap().to_owned()
    };
    let shown: Vec<String> = (0..steps.len()).map(shown).collect();
    let stop = |text: &str| text.chars().last().filter(|c| ".,?".contains(*c));
    for (step, shown) in steps.iter().zip(&shown) {
        assert_eq!(stop(step), stop(shown), "{shown}");
    }
    assert!(
        shown.windows(2).all(|pair| pair[1].starts_with(&pair[0])),
        "{shown:?}"
    );
    assert_eq!(
        (shown[4].as_str(), shown[8].as_str()),
        ("Un momento.", "Un momento. ¿Quién,")
    );
}

#[test]
fn a_line_is_typed_on_whatever_shows_it() {
    let steps = ["O", "Op", "Ope", "Open", "Open ", "Open m", "Open me"];
    for template in [
        r#"data merge entity @e[tag=door,limit=1] {CustomName:'"{}"'}"#,
        r#"data modify entity @e[tag=door,limit=1] text set value '{"text":"{}"}'"#,
        r#"data merge block 1 2 3 {front_text:{messages:['"To the brave:"','"{}"','""','""']}}"#,
        r#"data merge block 1 2 3 {Text2:'{"text":"{}"}'}"#,
        r#"team modify door prefix {"text":"{}"}"#,
        r#"tellraw @a ["",{"text":"[Door] ","color":"gold"},{"text":"{}"}]"#,
        r#"scoreboard objectives modify door displayname "{}""#,
        r#"function p:g {words:"{}"}"#,
    ] {
        let function: Vec<String> = steps
            .iter()
            .map(|step| template.replace("{}", step))
            .collect();
        let world = small(3465, "1.20.1", "", &function.join("\n"));
        world.file(
            "datapacks/p/data/p/functions/g.mcfunction",
            "$title @a actionbar \"$(words)\"",
        );
        let own = rows(&scan(&world.root));
        assert_eq!(own.len(), 1, "{own:?}");
        let translation = own[0].1.replace("Open me", "나를 열어 봐");
        assert_ne!(translation, own[0].1);
        let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
            Some(translation.clone())
        });
        assert_eq!(copy.refused, []);
        let written = std::fs::read_to_string(copy.path.join(LIST)).unwrap();
        assert_eq!(
            shown(&[template], &written).join("|"),
            "나|나를|나를 |나를 열|나를 열어|나를 열어 |나를 열어 봐"
        );
        let read = rows(&scan(&copy.path));
        assert_eq!(read, [(read[0].0.clone(), translation)]);
    }
}

#[test]
fn two_lines_at_once_and_one_after_the_other_stay_apart() {
    let templates = [
        r#"title @a[team=red] actionbar "{}""#,
        r#"title @a[team=blue] actionbar "{}""#,
    ];
    let at_once = |one: &str, other: &str| {
        [
            templates[0].replace("{}", one),
            templates[1].replace("{}", other),
        ]
        .join("\n")
    };
    let first: Vec<String> = [
        ("T", "T"),
        ("Th", "Th"),
        ("The", "The"),
        ("The k", "The l"),
        ("The key", "The lid"),
    ]
    .map(|(one, other)| at_once(one, other))
    .to_vec();
    let world = small(3465, "1.20.1", "", &first.join("\n"));
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(match text {
            "The key" => "열쇠야".to_owned(),
            "The lid" => "뚜껑인가".to_owned(),
            other => panic!("{other}"),
        })
    });
    assert_eq!(copy.refused, []);
    let written = std::fs::read_to_string(copy.path.join(LIST)).unwrap();
    assert_eq!(
        shown(&templates, &written).join("|"),
        "열|뚜|열|뚜껑|열쇠|뚜껑|열쇠야|뚜껑인|열쇠야|뚜껑인가"
    );
}

#[test]
fn a_line_goes_on_in_the_next_function_and_the_next_command_block() {
    let steps = ["R", "Ru", "Run", "Run a", "Run away"];
    let show = |step: &str| format!("title @a title \"{step}\"");
    let world = small(3465, "1.20.1", "", "say hello");
    let folder = "datapacks/p/data/p/functions";
    for (at, step) in steps.iter().enumerate() {
        // Each schedules the next, and the names of the others are numbered.
        let next = format!(
            "{}\nschedule function p:run/{} 2t",
            show(step),
            ["b", "z", "k", "y", "stop"][at]
        );
        let name = ["go", "b", "z", "k", "y"][at];
        world.file(&format!("{folder}/run/{name}.mcfunction"), &next);
        let numbered = show(step).replace("title @a title", "title @a subtitle");
        world.file(&format!("{folder}/step{}.mcfunction", at + 8), &numbered);
    }
    let commands: Vec<String> = steps
        .iter()
        .enumerate()
        .map(|(at, step)| {
            let at = i32::try_from(at).unwrap();
            command(
                [1 + at, 1, 1],
                at > 0,
                &show(step).replace("title @a", "title @p"),
            )
        })
        .collect();
    let blocks: Vec<([i32; 3], &str)> = (0..5)
        .map(|at| {
            let block = if at == 0 {
                "command_block[facing=east,conditional=false]"
            } else {
                "chain_command_block[facing=east,conditional=false]"
            };
            ([1 + at, 1, 1], block)
        })
        .collect();
    let terrain = chunk(&blocks, &commands.join(","));
    world.region(TERRAIN, &[(0, 2, &terrain)]);
    let found = scan(&world.root);
    let own = rows(&found);
    let texts: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["Run away", "hello"], "{own:?}");
    let typed = found.scenes.iter().flat_map(|scene| &scene.notes);
    let typed = typed.filter(|note| note.contains("typed out letter by letter"));
    assert_eq!(typed.count(), 1);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        Some(
            if text == "hello" {
                "hi"
            } else {
                "어서 도망쳐"
            }
            .to_owned(),
        )
    });
    let texts: Vec<String> = rows(&scan(&copy.path))
        .into_iter()
        .map(|row| row.1)
        .collect();
    assert_eq!(texts, ["어서 도망쳐", "hi"]);
}

#[test]
fn texts_that_only_begin_alike_are_texts_of_their_own() {
    let function = |texts: &[&str]| {
        let lines = texts.iter().map(|text| format!("tellraw @a \"{text}\""));
        lines.collect::<Vec<_>>().join("\n")
    };
    for texts in [
        ["Part I", "Part II", "Part III", "Part IIII"].as_slice(),
        &["Sword ✪", "Sword ✪✪", "Sword ✪✪✪", "Sword ✪✪✪✪"],
        &["Floor 1", "Floor 11", "Floor 111", "Floor 1111"],
        &["V", "VI", "VII", "VIII"],
        &["Loading", "Loading.", "Loading..", "Loading..."],
        &[
            "Find the key",
            "Find the key in the cave",
            "Find the key in the cave by the sea",
            "Find the key in the cave by the sea at night",
        ],
        &["No", "Not", "Now", "Nowhere"],
    ] {
        let world = small(3465, "1.20.1", "", &function(texts));
        let own = rows(&scan(&world.root));
        let own: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(own, texts);
    }
}

#[test]
fn letters_that_commands_add_are_one_line() {
    let add = |target: &str, text: &str| {
        format!(r#"data modify {target} append value '{{"text":"{text}"}}'"#)
    };
    let line = |target: &str, text: &str| {
        let letters = text.chars().map(|c| add(target, &c.to_string()));
        letters.collect::<Vec<_>>().join("\n")
    };
    let own = "entity @e[tag=npc,limit=1] data.line";
    let function = [
        line("storage p:talk line", "Who is it?"),
        "data modify storage p:talk line set value []".to_owned(),
        line("storage p:talk line", "Go home."),
        line(own, "Shh, quiet!"),
        add("storage p:talk keys", "W"),
        add("storage p:talk keys", "S"),
    ]
    .join("\n");
    let (rows, written) = translated(
        &function,
        &[
            ("Who is it?", "누구세요?"),
            ("Go home.", "집에 가."),
            ("Shh, quiet!", "쉿, 조용히!"),
        ],
    );
    assert_eq!(rows.len(), 3, "{rows:?}");
    let letters: String = lists(&written).join("|");
    assert_eq!(
        letters,
        "누||구||세||요|||?||집|에|| ||가||.|쉿|||,| |조|용||히||!|W|S"
    );
    let bare = |text: &str| {
        let lines = text
            .lines()
            .map(|line| line.split("\"text\":\"").next().unwrap().to_owned());
        lines.collect::<Vec<_>>()
    };
    assert_eq!(bare(&written), bare(&function));
}

/// Functions that each do one of `steps`, run the next with what `p:x` holds,
/// and show that by `shows`.
fn chain(steps: &[String], shows: &str) -> World {
    let world = small(3578, "1.20.2", "", "");
    let path = |name: &str| format!("datapacks/p/data/p/functions/{name}.mcfunction");
    for (at, step) in steps.iter().enumerate() {
        let next = match at + 1 {
            next if next < steps.len() => format!("function p:talk{next} with storage p:x"),
            _ => String::new(),
        };
        let lines = format!("{step}\n{shows}\n{next}");
        world.file(&path(&format!("talk{at}")), &lines);
    }
    world.file(&path("show"), "$title @a actionbar \"$(line)\"");
    world
}

/// The commands of a [`chain`], as a copy has them.
fn done(copy: &Copied, steps: usize) -> Vec<String> {
    let step = |at: usize| {
        let path = format!("datapacks/p/data/p/functions/talk{at}.mcfunction");
        let function = std::fs::read_to_string(copy.path.join(path)).unwrap();
        function.lines().next().unwrap().to_owned()
    };
    (0..steps).map(step).collect()
}

const IN_A_LIST: &str = r#"tellraw @a {"storage":"p:x","nbt":"line[]","separator":""}"#;
const IN_A_STRING: &str = "function p:show with storage p:x";

#[test]
fn a_line_has_the_letter_it_begins_with() {
    let component = [
        r#"data modify storage p:x line set value ['{"text":"~"}']"#,
        r#"data modify storage p:x line append value '{"text":"~"}'"#,
    ];
    let string = [
        r#"data modify storage p:x line set value ["~"]"#,
        r#"data modify storage p:x line insert -1 value "~""#,
    ];
    let own = [
        r#"data modify storage p:x line set value "~""#,
        r#"$data modify storage p:x line set value "$(line)~""#,
    ];
    let merged = [r#"data merge storage p:x {line:["~"],at:0}"#, string[1]];
    let backwards = [
        r#"data modify storage p:x line set value "~""#,
        r#"$data modify storage p:x line set value "~$(line)""#,
    ];
    let front = [
        string[0],
        r#"data modify storage p:x line prepend value "~""#,
    ];
    for ([first, more], shows, back) in [
        (component, IN_A_LIST, false),
        (string, IN_A_LIST, false),
        (merged, IN_A_LIST, false),
        (own, IN_A_STRING, false),
        (front, IN_A_LIST, true),
        (backwards, IN_A_STRING, true),
    ] {
        let steps = |line: &[&str]| -> Vec<String> {
            let mut letters = line.to_vec();
            if back {
                letters.reverse();
            }
            let step = |(at, letter): (usize, &&str)| {
                let command = if at == 0 { first } else { more };
                command.replace('~', letter)
            };
            letters.iter().enumerate().map(step).collect()
        };
        let source = ["G", "o", "o", "d", " ", "n", "i", "g", "h", "t", "."];
        let world = chain(&steps(&source), shows);
        let own = rows(&scan(&world.root));
        let texts: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(texts, ["Good night."], "{first} {:?}", left(&world));
        let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
            Some("안녕히 주무세요.".to_owned())
        });
        assert_eq!(copy.refused, []);
        let wanted = ["안", "녕", "히", " ", "", "주", "무", "세", "요", "", "."];
        assert_eq!(done(&copy, source.len()), steps(&wanted));
    }
}

#[test]
fn a_line_ends_where_the_map_clears_it() {
    let add = |letter: char| {
        format!(r#"data modify storage p:x line append value '{{"text":"{letter}"}}'"#)
    };
    for clear in [
        "data remove storage p:x line",
        "data modify storage p:x line set value []",
        "data modify storage p:x line set from storage p:x none",
        "data merge storage p:x {line:[]}",
    ] {
        let first = "Who is it?".chars().map(add);
        let next = "Go home!".chars().map(add);
        let steps: Vec<String> = first.chain([clear.to_owned()]).chain(next).collect();
        let world = chain(&steps, IN_A_LIST);
        let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
            let new = match text {
                "Who is it?" => "누구?",
                "Go home!" => "집으로 돌아가란 말이야!",
                _ => panic!("{text:?}"),
            };
            Some(new.to_owned())
        });
        let letters = done(&copy, steps.len()).join("\n");
        let letters = lists(&letters).concat();
        assert_eq!(letters, "누구?집으로 돌아가란 말이야!", "{clear}");
    }
}

#[test]
fn a_signal_is_put_in_front_of_a_line() {
    // `{"text":"\"}`, which only the map can read.
    let signal = r#"data modify storage p:x line prepend value '{"text":"\\"}'"#;
    let add = |letter: char| {
        format!(r#"data modify storage p:x line append value '{{"text":"{letter}"}}'"#)
    };
    let mut steps: Vec<String> = "Go home!".chars().map(add).collect();
    steps.push(signal.to_owned());
    let world = chain(&steps, IN_A_LIST);
    assert_eq!(left(&world), []);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        assert_eq!(text, "Go home!");
        Some("집에 가!".to_owned())
    });
    let written = done(&copy, steps.len());
    assert_eq!(written[8], signal);
    assert_eq!(lists(&written[..8].join("\n")).concat(), "집에 가!");
}

#[test]
fn a_line_stays_when_the_map_needs_its_letters() {
    let letters = |command: &str| -> Vec<String> {
        let letters = "Good night.".chars();
        letters
            .map(|c| command.replace('~', &c.to_string()))
            .collect()
    };
    let mut own = letters(r#"$data modify storage p:x line set value "$(line)~""#);
    own[0] = r#"data modify storage p:x line set value "G""#.to_owned();
    let line = || vec![("Good night.".to_owned(), Reason::Stored)];
    // It knows from the text when all of it is there.
    let shows = r#"execute if data storage p:x {line:"Good night."} run say hi"#;
    let world = chain(&own, &format!("{IN_A_STRING}\n{shows}"));
    assert_eq!(left(&world), line());
    // Each letter in a font of its own, which draws no other.
    let mut drawn =
        letters(r#"data modify storage p:x line append value '{"text":"~","font":"p:~"}'"#);
    drawn[4] = r#"data modify storage p:x line append value '{"text":" "}'"#.to_owned();
    let world = chain(&drawn, IN_A_LIST);
    assert_eq!(left(&world), [("Good night.".to_owned(), Reason::Drawn)]);
    // Quotes would end the string a macro puts the line into.
    let world = chain(&own, IN_A_STRING);
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some(r#"He said "bye"."#.to_owned())
    });
    let written = done(&copy, own.len()).concat();
    let written: String = written
        .split("data modify storage p:x line set value \"")
        .map(|rest| rest.trim_start_matches("$(line)").trim_end_matches('$'))
        .map(|rest| rest.trim_end_matches('"'))
        .collect();
    assert_eq!(written, "He said “bye”.");
}

#[test]
fn what_a_map_adds_that_is_no_line_is_read_on_its_own() {
    let add = |text: &str| format!(r#"data modify storage p:x list append value "{text}""#);
    let texts = ["W", "S", "Iron sword", "금", "은"].map(add);
    let shows = r#"tellraw @a {"storage":"p:x","nbt":"list[]"}"#;
    let world = chain(&texts, shows);
    let own = rows(&scan(&world.root));
    let own: Vec<&str> = own.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(own, ["Iron sword", "금", "은"]);
    assert_eq!(left(&world), []);
}
