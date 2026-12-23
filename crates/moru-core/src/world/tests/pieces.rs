//! Another language puts the pieces of a sentence in another order.

use super::*;
use crate::world::Refusal;

const LIST: &str = "level.dat!/functions/p/p";

/// The one function of a map as it is after `translations`, by their source.
fn function(line: &str, translations: &[(&str, &str)]) -> (String, Vec<(String, String)>) {
    let world = small(3465, "1.20.1", "", line);
    let copy = copy_to(&world.root, &world.out, "copy", |_, text| {
        let found = translations.iter().find(|(source, _)| *source == text);
        Some(found.unwrap_or_else(|| panic!("{text}")).1.to_owned())
    });
    assert_eq!(copy.refused, []);
    let path = "datapacks/p/data/p/functions/f.mcfunction";
    let written = std::fs::read_to_string(copy.path.join(path)).unwrap();
    // What was written reads as what was asked for.
    let read = rows(&scan(&copy.path));
    (written, read)
}

#[test]
fn a_piece_moves_with_its_colour_and_what_it_does() {
    let (written, read) = function(
        r#"tellraw @a ["",{"text":"Take the "},{"text":"Golden Key","color":"gold","hoverEvent":{"action":"show_text","contents":"It is heavy"}},{"text":" to the "},{"text":"gate","color":"red","clickEvent":{"action":"run_command","value":"/tellraw @s \"Not yet\""}},"!"]"#,
        &[
            (
                "Take the <hover:2>Golden Key<3> to the <click:4>gate<5>!",
                "자, <click:4>성문<3>으로 <hover:2>황금 열쇠<5>를 가져가세요!",
            ),
            ("It is heavy", "무거워요"),
            ("Not yet", "아직이에요"),
        ],
    );
    assert_eq!(
        written,
        r#"tellraw @a ["",{"text":"자, "},{"text":"성문","color":"red","clickEvent":{"action":"run_command","value":"/tellraw @s \"아직이에요\""}},{"text":"으로 "},{"text":"황금 열쇠","color":"gold","hoverEvent":{"action":"show_text","contents":"무거워요"}},"를 가져가세요!"]"#
    );
    let read: Vec<&str> = read.iter().map(|(_, text)| text.as_str()).collect();
    assert!(
        read.contains(&"자, <click:2>성문<3>으로 <hover:4>황금 열쇠<5>를 가져가세요!"),
        "{read:?}"
    );
}

#[test]
fn a_value_moves_and_words_may_follow_it() {
    let line = r#"tellraw @a ["",{"selector":"@s"}," was slain by ",{"selector":"@p","color":"red"}," with ",{"nbt":"x","storage":"a:b"}]"#;
    let source = "<1>%1$s was slain by %2$s with %3$s";
    let (written, _) = function(
        line,
        &[(source, "<1>%1$s 님이 %3$s 들고 온 %2$s에게 당했어요")],
    );
    // The text after a value goes along with it, and new words get a place.
    assert_eq!(
        written,
        r#"tellraw @a ["",{"selector":"@s"}," 님이 ",{"nbt":"x","storage":"a:b"}," 들고 온 ",{"selector":"@p","color":"red"},"에게 당했어요"]"#
    );
    let last = "<1>%1$s 님이 %2$s 님의 %3$s 때문에 쓰러졌어요";
    let (written, read) = function(line, &[(source, last)]);
    assert_eq!(
        written,
        r#"tellraw @a ["",{"selector":"@s"}," 님이 ",{"selector":"@p","color":"red"}," 님의 ",{"nbt":"x","storage":"a:b"}," 때문에 쓰러졌어요"]"#
    );
    assert_eq!(read[0].1, last);
    // One can come first, too.
    let (written, _) = function(line, &[(source, "<1>%2$s 님의 %3$s에 당한 %1$s")]);
    assert_eq!(
        written,
        r#"tellraw @a ["",{"selector":"@p","color":"red"}," 님의 ",{"nbt":"x","storage":"a:b"},"에 당한 ",{"selector":"@s"},""]"#
    );
}

#[test]
fn pieces_move_in_every_place_a_text_can_be_in() {
    // In a sign's strings, a command of a command block, and a book.
    let sign = r#"{id:"minecraft:sign",x:1,y:1,z:1,front_text:{messages:['["",{"text":"To "},{"text":"the hill","color":"gold"},{"text":" by "},{"text":"night","color":"blue"}]','""','""','""']}}"#;
    let block = r#"{id:"minecraft:command_block",x:2,y:1,z:1,Command:"/give @p written_book{title:\"T\",author:\"A_1\",pages:['[\"\",{\"text\":\"Bring \"},{\"text\":\"bread\",\"bold\":true},\" to \",{\"selector\":\"@p\"}]']}"}"#;
    let world = small(3465, "1.20.1", &[sign, block].join(","), "");
    let copy = copy_to(&world.root, &world.out, "copy", |key, text| {
        Some(match text {
            "To <2>the hill<3> by <4>night" => "꼭 <4>밤<3>에 <2>언덕".to_owned(),
            "Bring <2>bread<3> to %1$s" => "꼭 %1$s 님께 <2>빵<3>을".to_owned(),
            "T" => text.to_owned(),
            text => panic!("{key} {text}"),
        })
    });
    assert_eq!(refused(&copy), []);
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    let sign = r#"["",{"text":"꼭 "},{"text":"밤","color":"blue"},{"text":"에 "},{"text":"언덕","color":"gold"}]"#;
    assert!(text.contains(&format!("{sign:?}")), "{text}");
    let block = r#"/give @p written_book{title:"T",author:"A_1",pages:['["",{"text":"꼭 "},{"selector":"@p"}," 님께 ",{"text":"빵","bold":true},"을"]']}"#;
    assert!(text.contains(&format!("{block:?}")), "{text}");

    // Components that are NBT themselves, where a list of mixed ones wraps
    // its strings.
    let sign = r#"{id:"minecraft:sign",x:1,y:1,z:1,front_text:{messages:["","","",""]}},
        {id:"minecraft:command_block",x:2,y:1,z:1,Command:"title @a title [\"\",\"Hello \",{selector:'@s'},', find ',{text:'the exit',color:red}]"}"#;
    let world = small(4440, "1.21.8", sign, "");
    world.region(
        ENTITIES,
        &[(
            0,
            2,
            r#"{DataVersion:4440,Entities:[
              {id:"minecraft:text_display",Pos:[1.0d,2.0d,3.0d],text:["","Open ",{text:"the chest",color:"gold"}," with ",{text:"a key",color:"red"}]},
              {id:"minecraft:text_display",Pos:[9.0d,2.0d,3.0d],text:["","Kills of ",{selector:"@p"}]},
              {id:"minecraft:text_display",Pos:[9.0d,2.0d,9.0d],text:{text:"",extra:[{text:"Best of "},{selector:"@p"}]}}]}"#,
        )],
    );
    let copy = copy_to(&world.root, &world.out, "copy", |key, text| {
        Some(match text {
            "Hello %1$s, find <3>the exit" => "자, <3>출구를 찾으세요, %1$s 님".to_owned(),
            "Open <2>the chest<3> with <4>a key" => "자, <4>열쇠<3>로 <2>상자".to_owned(),
            "Kills of %1$s" => "기록: %1$s 님".to_owned(),
            "Best of %1$s" => "최고: %1$s 님".to_owned(),
            text => panic!("{key} {text}"),
        })
    });
    assert_eq!(refused(&copy), []);
    let text = chunk_text(&std::fs::read(copy.path.join(TERRAIN)).unwrap(), 0);
    let title =
        r#"title @a title ["","자, ",{text:'출구를 찾으세요, ',color:red},{selector:'@s'},' 님']"#;
    assert!(text.contains(&format!("{title:?}")), "{text}");
    let text = chunk_text(&std::fs::read(copy.path.join(ENTITIES)).unwrap(), 0);
    for list in [
        r#"text:["","자, ",{text:"열쇠",color:"red"},"로 ",{text:"상자",color:"gold"}]"#,
        r#"text:["","기록: ",{selector:"@p"}," 님"]"#,
        // Compounds only, so the new string is one of them.
        r#"extra:[{text:"최고: "},{selector:"@p"}," 님"]"#,
    ] {
        assert!(text.contains(list), "{list}\n{text}");
    }
    let mut read = texts(&copy.path);
    read.sort_unstable();
    assert_eq!(
        read,
        [
            "기록: %1$s 님",
            "자, <2>열쇠<3>로 <4>상자",
            "자, <2>출구를 찾으세요, %1$s 님",
            "최고: %1$s 님",
        ]
    );
}

#[test]
fn pieces_that_hang_on_their_order_keep_it() {
    // What is in `extra` is red because it is in there.
    let nested = r#"tellraw @a ["Find ",{"text":"the ","color":"red","extra":["red key"]}," or ",{"text":"the door","color":"blue"}]"#;
    // The same words where each piece is one of the list.
    let flat = r#"tellraw @a ["Find ",{"text":"the ","color":"red"},{"text":"red key","color":"red"}," or ",{"text":"the door","color":"blue"}]"#;
    let source = "Find <2>the <3>red key<4> or <5>the door";
    for (lines, key) in [
        (nested.to_owned(), "f#1.tellraw.styled.fixed"),
        (flat.to_owned(), "f#1.tellraw.styled"),
        // One of them can't, so none does.
        (format!("{flat}\n{nested}"), "f#1.tellraw.styled.fixed"),
    ] {
        let world = small(3465, "1.20.1", "", &lines);
        assert_eq!(
            listed(&rows(&scan(&world.root))),
            [(format!("functions/p/p#{key}").as_str(), source)]
        );
        let refusal = |text| super::super::refusal(LIST, key, source, text);
        assert_eq!(refusal("자, <2>그 <3>빨간 열쇠<4>나 <5>문을 찾아요"), None);
        let moved = "자, <5>문<4>이나 <2>그 <3>빨간 열쇠";
        let fixed = key.ends_with("fixed");
        assert_eq!(refusal(moved), fixed.then_some(Refusal::Order));
        let copy = copy_to(&world.root, &world.out, key, |_, _| Some(moved.to_owned()));
        assert_eq!(copy.refused.is_empty(), !fixed);
        assert_eq!(copy.changed, usize::from(!fixed));
    }
}

#[test]
fn a_line_break_stays_at_the_end_of_its_message() {
    let line = r#"tellraw @a ["",{"text":"Enter"},{"text":" ","color":"gold"},{"text":"the cave","color":"red"},{"text":" for a fight.\n"},{"text":"Or leave."}]"#;
    let (written, read) = function(
        line,
        &[
            (
                "Enter<2> <3>the cave<4> for a fight.",
                "싸우려면<4> 어서 <3>동굴로<2> ",
            ),
            ("Or leave.", "아니면 떠나요."),
        ],
    );
    assert_eq!(
        written,
        r#"tellraw @a ["",{"text":"싸우려면"},{"text":" 어서 "},{"text":"동굴로","color":"red"},{"text":"\n","color":"gold"},{"text":"아니면 떠나요."}]"#
    );
    assert_eq!(read.len(), 2);
}

#[test]
fn letters_in_many_colours_are_one_text() {
    let line = r#"tellraw @a [{"text":"S","color":"red","hoverEvent":{"action":"show_text","value":"Of all"}},{"text":"C","color":"gold"},{"text":"O","color":"red"},{"text":"R","color":"gold"},{"text":"E","color":"red"},{"text":" "},{"score":{"name":"@s","objective":"o"}},{"text":" of 9"}]"#;
    let (written, _) = function(
        line,
        &[
            (
                "<hover:1>SCORE<2> %1$s of 9",
                "<hover:1>내 점수판<2> 9점 중 %1$s점",
            ),
            ("Of all", "모두"),
        ],
    );
    assert_eq!(
        written,
        r#"tellraw @a [{"text":"내","color":"red","hoverEvent":{"action":"show_text","value":"모두"}},{"text":" ","color":"gold"},{"text":"점","color":"red"},{"text":"수","color":"gold"},{"text":"판","color":"red"},{"text":" 9점 중 "},{"score":{"name":"@s","objective":"o"}},{"text":"점"}]"#
    );
    // Buttons of a letter each are no text.
    let button = |letter: &str| {
        format!(
            r#"{{"text":"{letter}","clickEvent":{{"action":"run_command","value":"/trigger {letter}"}}}}"#
        )
    };
    let buttons = ["N", "E", "S", "W"].map(button).join(",");
    let world = small(
        3465,
        "1.20.1",
        "",
        &format!(r#"tellraw @a ["Go to ",{buttons}]"#),
    );
    assert_eq!(
        rows(&scan(&world.root))[0].1,
        "Go to <click:2>N<click:3>E<click:4>S<click:5>W"
    );
}

#[test]
fn letters_are_dealt_out_around_what_stays() {
    let line = |pieces: &[&str]| {
        let pieces = pieces.iter().map(|text| format!(r#"{{"text":"{text}"}}"#));
        format!("tellraw @a [{}]", pieces.collect::<Vec<_>>().join(","))
    };
    for (pieces, translation, expected) in [
        // A rule drawn above a title, and the points behind it.
        (
            ["---------\\nS", "C", "O", "R", "E", ":"].as_slice(),
            "---------\n점수판:",
            ["---------\\n점", "수", "", "판", "", ":"].as_slice(),
        ),
        // As long a line as the source's wouldn't end where that does.
        (
            &["Race to the hill ", "0", ":", "3"],
            "언덕까지 0:3",
            &["언덕까지 ", "0", ":", "3"],
        ),
        // A code and the letter it colours are one.
        (
            &["§lG", "o", "l", "d", "!"],
            "§l황§o금!",
            &["§l황", "", "§o금", "", "!"],
        ),
    ] {
        let source = pieces.concat().replace("\\n", "\n");
        let (written, _) = function(&line(pieces), &[(source.trim(), translation)]);
        let expected: Vec<&str> = expected.to_vec();
        assert_eq!(written, line(&expected), "{translation}");
    }

    // One word in many colours is a piece of its sentence.
    let (written, _) = function(
        &line(&[
            "In the deep ",
            "G",
            "o",
            "l",
            "d",
            " sleeps",
            " till it is found",
        ]),
        &[(
            "In the deep <2>Gold<3> sleeps<4> till it is found",
            "깊은 곳에서 <2>황금<3>은<4> 누가 찾을 때까지 잠들어 있어요",
        )],
    );
    assert_eq!(
        written,
        line(&[
            "깊은 곳에서 ",
            "황",
            "",
            "금",
            "",
            "은",
            " 누가 찾을 때까지 잠들어 있어요"
        ])
    );
    // A letter that looks different is still in its word.
    let (written, _) = function(
        &line(&["W", "elcome to a d", "ar", "k cellar", ", ", "Mira"]),
        &[(
            "Welcome to a dark cellar<2>, <3>Mira",
            "어두운 지하실이에요<2>, <3>미라",
        )],
    );
    assert_eq!(
        written,
        line(&["어", "두운 지하", "실", "이에요", ", ", "미라"])
    );
}

#[test]
fn a_page_in_many_letters_keeps_what_is_written_below_it() {
    let page = |text: [&str; 4]| {
        let [a, b, c, d] = text;
        format!(
            r#"give @p written_book{{title:"T",author:"A_1",pages:['[{{"text":"{a}"}},{{"text":"{b}"}},{{"text":"{c}"}},{{"text":"{d}"}}]']}}"#
        )
    };
    let (written, _) = function(
        &page(["G", "o", "l", "d\\\\n"]),
        &[("Gold\n", "황금\n열쇠"), ("T", "T")],
    );
    assert_eq!(written, page(["황", "", "금", "\\\\n열쇠"]));
}

#[test]
fn a_message_that_only_names_another_function_is_the_same_text() {
    let error = |name: &str| {
        format!(
            r#"tellraw @a [{{"text":"ERROR","color":"red"}}," The function ",{{"text":"rig:{name}","color":"gold"}}," must be run by the rig"]"#
        )
    };
    let lines = ["body/turn", "body/turn_back", "arm/lift"].map(error);
    let world = small(3465, "1.20.1", "", &lines.join("\n"));
    assert_eq!(
        listed(&rows(&scan(&world.root))),
        [(
            "functions/p/p#f#1.tellraw.styled",
            "ERROR<2> The function <3>rig:body/turn<4> must be run by the rig"
        )]
    );
    let copy = copy_to(&world.root, &world.out, "copy", |_, _| {
        Some("오류<2>: 장치가 <3>rig:body/turn<4> 함수를 실행해야 해요".to_owned())
    });
    assert!(copy.refused.is_empty());
    let path = "datapacks/p/data/p/functions/f.mcfunction";
    let written = std::fs::read_to_string(copy.path.join(path)).unwrap();
    let error = |name: &str| {
        format!(
            r#"tellraw @a [{{"text":"오류","color":"red"}},": 장치가 ",{{"text":"rig:{name}","color":"gold"}}," 함수를 실행해야 해요"]"#
        )
    };
    let lines = ["body/turn", "body/turn_back", "arm/lift"].map(error);
    assert_eq!(written, lines.join("\n"));
}
