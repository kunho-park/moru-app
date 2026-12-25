//! What a player sees of texts that are not on signs or in books: items,
//! messages, windows, and names.

use super::sample::{World, zipped};
use super::{ENTITIES, small};
use crate::world::look::{Align, Entry, Line, Look, Looks, Named, PlaceLook, Span, ValueKind};

const LANGUAGE: &str = "assets/minecraft/lang/en_us.json";

/// The first place of the row that says `source`, with `text` for it.
fn seen(world: &World, source: &str, text: Option<&str>) -> PlaceLook {
    let mut open = Looks::open(&world.root, "en_us", "ko_kr").unwrap();
    let rows: Vec<(String, String, String)> = open
        .rows()
        .map(|(file, key, own)| (file.to_owned(), key.to_owned(), own.to_owned()))
        .collect();
    let row = rows.iter().find(|(.., own)| own == source);
    let (file, key, _) = row.unwrap_or_else(|| panic!("nothing says {source:?} in {rows:?}"));
    let translated = |path: &str, own: &str| text.filter(|_| path == file && own == key);
    let mut look = open.of(file, key, &translated).unwrap().unwrap();
    look.places.remove(0)
}

fn before(world: &World, source: &str) -> Look {
    seen(world, source, None).before
}

fn after(world: &World, source: &str, text: &str) -> Look {
    let place = seen(world, source, Some(text));
    assert_eq!(place.refused, []);
    place.after.unwrap()
}

fn text(line: &Line) -> String {
    line.spans.iter().map(|span| span.text.as_str()).collect()
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(text).collect()
}

/// The words of each span with their colour, and `i`, `b` or both.
fn styles(line: &Line) -> Vec<(&str, &str, &str)> {
    let style = |span: &Span| match (span.italic, span.bold) {
        (true, true) => "ib",
        (true, false) => "i",
        (false, true) => "b",
        (false, false) => "",
    };
    line.spans
        .iter()
        .map(|span| (span.text.as_str(), span.color.as_str(), style(span)))
        .collect()
}

// --- items -------------------------------------------------------------------------

fn chest(version: i32, item: &str) -> World {
    let chest = format!(r#"{{id:"minecraft:chest",x:6,y:64,z:3,Items:[{{Slot:0b,{item}}}]}}"#);
    small(version, "test", &chest, "")
}

/// JSON in the strings of `tag`, JSON in the strings of components since Java
/// 1.20.5, and NBT since 1.21.5.
#[test]
fn an_item_looks_as_its_tooltip_does() {
    let lore = r#"'{"text":"Forged at sea"}','[{"text":"Sharp","color":"green","italic":false}," and old"]'"#;
    let items = [
        (
            3465,
            format!(
                r#"id:"minecraft:iron_sword",Count:1b,tag:{{Enchantments:[{{id:"minecraft:sharpness",lvl:1s}}],
                display:{{Name:'{{"text":"Dawn Edge"}}',Lore:[{lore}]}}}}"#
            ),
        ),
        (
            3953,
            format!(
                r#"id:"minecraft:iron_sword",count:1,components:{{"minecraft:enchantments":{{levels:{{"minecraft:sharpness":1}}}},
                "minecraft:custom_name":'{{"text":"Dawn Edge"}}',"minecraft:lore":[{lore}]}}"#
            ),
        ),
        (
            4440,
            r#"id:"minecraft:iron_sword",count:1,components:{"minecraft:enchantments":{"minecraft:sharpness":1},
            "minecraft:custom_name":"Dawn Edge","minecraft:lore":["Forged at sea",[{text:"Sharp",color:"green",italic:0b}," and old"]]}"#
                .to_owned(),
        ),
    ];
    for (version, item) in items {
        let world = chest(version, &item);
        let place = seen(&world, "Dawn Edge", Some("새벽의 칼날"));
        assert_eq!(place.at, Some([6, 64, 3]), "{version}");
        let Look::Item { id, name, lore, .. } = &place.before else {
            panic!("{version}: {place:?}");
        };
        assert_eq!(id.as_deref(), Some("iron_sword"));
        // An enchanted item is rare, and what someone called it is in italics.
        let name = name.as_ref().unwrap();
        assert_eq!(styles(name), [("Dawn Edge", "#55ffff", "i")], "{version}");
        assert_eq!(styles(&lore[0]), [("Forged at sea", "#aa00aa", "i")]);
        assert_eq!(
            styles(&lore[1]),
            [("Sharp", "#55ff55", ""), (" and old", "#55ff55", "")]
        );
        let Some(Look::Item {
            name: Some(name),
            lore,
            ..
        }) = &place.after
        else {
            panic!("{version}: {place:?}");
        };
        assert_eq!(styles(name), [("새벽의 칼날", "#55ffff", "i")], "{version}");
        assert_eq!(texts(lore), ["Forged at sea", "Sharp and old"]);
    }
}

#[test]
fn an_item_nobody_named_is_called_as_in_the_players_language() {
    let world = chest(
        4440,
        r#"id:"minecraft:blaze_rod",count:1,components:{"minecraft:rarity":"epic","minecraft:lore":["Still warm"]}"#,
    );
    let name = |look: &Look| match look {
        Look::Item {
            name: Some(name), ..
        } => {
            let value = name.spans[0].value.as_ref().unwrap();
            assert_eq!(value.name, "item.minecraft.blaze_rod");
            styles(name)[0].0.to_owned() + " " + &name.spans[0].color
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(name(&before(&world, "Still warm")), "Blaze Rod #ff55ff");
    assert_eq!(
        name(&after(&world, "Still warm", "아직 따뜻하다")),
        "블레이즈 막대기 #ff55ff"
    );
}

#[test]
fn what_an_item_does_is_said_around_its_lore() {
    let world = chest(
        4440,
        r#"id:"minecraft:goat_horn",count:1,components:{"minecraft:custom_name":"Old Horn","minecraft:lore":["Smells of salt"],
        "minecraft:instrument":{sound_event:"minecraft:item.goat_horn.sound.0",use_duration:7.0f,range:256.0f,description:"A low call"},
        "minecraft:attribute_modifiers":[{type:"minecraft:luck",id:"p:luck",amount:1.0d,operation:"add_value",
          display:{type:"override",value:{text:"Brings luck",color:"blue"}}}]}"#,
    );
    let Look::Item { lore, .. } = before(&world, "Old Horn") else {
        panic!("no item");
    };
    assert_eq!(
        texts(&lore),
        ["A low call", "Smells of salt", "Brings luck"]
    );
    let colors: Vec<_> = lore.iter().map(|line| &line.spans[0].color).collect();
    assert_eq!(colors, ["#aaaaaa", "#aa00aa", "#5555ff"]);
    let Look::Item { lore, .. } = after(&world, "Brings luck", "행운을 부른다") else {
        panic!("no item");
    };
    assert_eq!(
        texts(&lore),
        ["A low call", "Smells of salt", "행운을 부른다"]
    );
    assert_eq!(lore[2].spans[0].row, Some(0));
}

/// Java 1.16: a head is called by whose it is.
#[test]
fn a_head_is_called_by_its_owner() {
    let world = chest(
        2586,
        r#"id:"minecraft:player_head",Count:1b,tag:{SkullOwner:{Id:[I;1,2,3,4],Name:"Angry Bee",Properties:{textures:[{Value:"eA=="}]}}}"#,
    );
    let Look::Item {
        name: Some(name), ..
    } = after(&world, "Angry Bee", "화난 벌")
    else {
        panic!("no item");
    };
    assert_eq!(text(&name), "화난 벌의 머리");
    assert_eq!(name.spans[0].row, Some(0));
}

// --- the world ---------------------------------------------------------------------

#[test]
fn text_in_the_air_is_as_wide_as_its_widest_line() {
    let world = small(3465, "1.20.1", "", "");
    world.region(
        ENTITIES,
        &[(
            0,
            2,
            r#"{DataVersion:3465,Position:[I;0,0],Entities:[
  {id:"minecraft:text_display",Pos:[3.0d,66.0d,2.0d],text:'{"text":"Beware of the old ferryman"}',
    line_width:60,alignment:"right",background:-2147418368,see_through:1b,text_opacity:-56b},
  {id:"minecraft:text_display",Pos:[5.0d,66.0d,2.0d],text:'{"text":"Plain"}'},
  {id:"minecraft:villager",Pos:[4.0d,64.0d,2.0d],CustomName:'{"text":"Keeper Aldo"}'}]}"#,
        )],
    );
    let place = seen(&world, "Beware of the old ferryman", None);
    assert_eq!(place.at, Some([3, 66, 2]));
    let Look::Display {
        width,
        line_height,
        align,
        background,
        opacity,
        shadow,
        see_through,
        lines,
    } = &place.before
    else {
        panic!("no display: {place:?}");
    };
    assert_eq!((*width, *line_height, *align), (60, 10, Align::Right));
    assert_eq!(background.as_deref(), Some("#00ff0080"));
    assert_eq!((*opacity, *shadow, *see_through), (200, false, true));
    assert_eq!(texts(lines), ["Beware of", "the old", "ferryman"]);
    let widths: Vec<_> = lines.iter().map(|line| line.width.unwrap()).collect();
    let widest = widths.iter().copied().fold(0.0, f32::max);
    for (line, width) in lines.iter().zip(widths) {
        assert_eq!(line.spans[0].x, Some(widest - width));
    }

    let Look::Display {
        width,
        align,
        background,
        opacity,
        ..
    } = before(&world, "Plain")
    else {
        panic!("no display");
    };
    assert_eq!((width, align, opacity), (200, Align::Center, 255));
    assert_eq!(background.as_deref(), Some("#00000040"));

    let Look::Name { of, id, line } = after(&world, "Keeper Aldo", "문지기 알도") else {
        panic!("no name");
    };
    assert_eq!((of, id.as_deref()), (Named::Entity, Some("villager")));
    assert_eq!(styles(&line), [("문지기 알도", "#ffffff", "")]);
}

#[test]
fn a_mannequin_has_two_lines_over_it() {
    let world = small(4556, "1.21.9", "", "");
    world.region(
        ENTITIES,
        &[(
            0,
            2,
            r#"{DataVersion:4556,Position:[I;0,0],Entities:[
  {id:"minecraft:mannequin",Pos:[4.0d,64.0d,2.0d],CustomName:"Rina",description:"Keeps the inn"}]}"#,
        )],
    );
    for (source, said) in [("Rina", "리나"), ("Keeps the inn", "여관 주인")] {
        let Look::Name { of, id, line } = after(&world, source, said) else {
            panic!("no name");
        };
        assert_eq!((of, id.as_deref()), (Named::Entity, Some("mannequin")));
        assert_eq!(text(&line), said);
    }
}

#[test]
fn a_container_has_its_name_in_its_window() {
    let barrel = r#"{id:"minecraft:barrel",x:1,y:64,z:3,CustomName:'{"text":"Supplies"}'}"#;
    let Look::Name { of, id, line } = before(&small(3465, "1.20.1", barrel, ""), "Supplies") else {
        panic!("no name");
    };
    assert_eq!((of, id.as_deref()), (Named::Container, Some("barrel")));
    assert_eq!(line.spans[0].color, "#404040");
}

// --- commands ----------------------------------------------------------------------

fn runs(function: &str) -> World {
    small(3700, "1.20.4", "", function)
}

#[test]
fn chat_goes_on_below_and_a_score_stands_for_itself() {
    let world = runs(
        r#"tellraw @a ["",{"text":"[Guide] ","color":"gold"},"You have ",{"score":{"name":"@s","objective":"coins"}}," coins and a very long way to go"]
say The ferry leaves
tell @a Psst"#,
    );
    let row = "[Guide] <2>You have %1$s coins and a very long way to go";
    let place = seen(&world, row, None);
    assert_eq!(place.line, Some(1));
    let Look::Chat { width, lines, .. } = &place.before else {
        panic!("no chat: {place:?}");
    };
    assert_eq!(*width, 320);
    assert_eq!(lines.len(), 1);
    let score = lines[0].spans.iter().find(|span| span.value.is_some());
    let value = score.unwrap().value.as_ref().unwrap();
    assert_eq!(
        (value.kind, value.name.as_str()),
        (ValueKind::Score, "coins")
    );
    // Long enough to go on, a space further in.
    let long = "[안내자] <2>동전 %1$s개를 가지고 있지만 항구 건너편 등대까지는 아직 아주 먼 길을 더 가야만 합니다";
    let Look::Chat { lines, .. } = after(&world, row, long) else {
        panic!("no chat");
    };
    assert_eq!(lines.len(), 2);
    assert_eq!(
        (lines[0].spans[0].x, lines[1].spans[0].x),
        (Some(0.0), Some(4.0))
    );

    let Look::Chat { lines, .. } = before(&world, "The ferry leaves") else {
        panic!("no chat");
    };
    assert_eq!(text(&lines[0]), "[Server] The ferry leaves");
    assert_eq!(lines[0].spans[0].row, None);
    let Look::Chat { lines, .. } = before(&world, "Psst") else {
        panic!("no chat");
    };
    let whisper = styles(&lines[0]);
    assert_eq!(whisper.last(), Some(&("Psst", "#aaaaaa", "i")));
}

/// What a macro is called with nobody knows here.
#[test]
fn the_argument_of_a_macro_is_marked() {
    let world = runs(r#"$tellraw @a {"text":"Welcome, $(name)!"}"#);
    let row = "Welcome, $(name)!";
    let Look::Chat { lines, .. } = after(&world, row, "$(name) 님, 환영합니다!") else {
        panic!("no chat");
    };
    let spans: Vec<_> = lines[0]
        .spans
        .iter()
        .map(|span| {
            (
                span.text.as_str(),
                span.value.as_ref().map(|value| value.kind),
            )
        })
        .collect();
    assert_eq!(
        spans,
        [
            ("name", Some(ValueKind::Argument)),
            (" 님, 환영합니다!", None)
        ]
    );
}

#[test]
fn a_title_is_seen_with_its_subtitle() {
    let world = runs(
        r#"title @a subtitle {"text":"of the harbour"}
execute if score @a day matches 1 run title @a title {"text":"The Keeper","bold":true}
title @a actionbar {"text":"Press on"}
execute if score @a day matches 2 run title @a subtitle {"text":"of the hills"}
execute if score @a day matches 3 run title @a title {"text":"The Shepherd"}"#,
    );
    let place = seen(&world, "The Keeper", Some("문지기"));
    let both = |look: &Look| match look {
        Look::Title { title, subtitle } => [title, subtitle].map(|line| line.as_ref().map(text)),
        other => panic!("no title: {other:?}"),
    };
    let some = |text: &str| Some(text.to_owned());
    assert_eq!(
        both(&place.before),
        [some("The Keeper"), some("of the harbour")]
    );
    let keys: Vec<&str> = place.rows.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(keys, ["f#2.title", "f#1.subtitle"]);
    assert_eq!(
        both(&place.after.unwrap()),
        [some("문지기"), some("of the harbour")]
    );
    assert_eq!(
        both(&before(&world, "of the harbour")),
        [some("The Keeper"), some("of the harbour")]
    );
    // They come on different days.
    assert_eq!(
        both(&before(&world, "of the hills")),
        [None, some("of the hills")]
    );
    let Look::ActionBar { line } = before(&world, "Press on") else {
        panic!("no action bar");
    };
    assert_eq!(line.width, Some(46.0));
}

#[test]
fn a_boss_bar_has_the_colour_a_command_gives_it() {
    let world = runs(
        r#"bossbar add p:siege {"text":"The Siege"}
bossbar set p:truce color blue
bossbar set p:siege color red
bossbar set p:siege style notched_10
bossbar add p:truce {"text":"The Truce"}"#,
    );
    let bar = |look| match look {
        Look::BossBar {
            line,
            color,
            overlay,
        } => [text(&line), color, overlay],
        other => panic!("no boss bar: {other:?}"),
    };
    assert_eq!(
        bar(after(&world, "The Siege", "포위")),
        ["포위", "red", "notched_10"]
    );
    assert_eq!(
        bar(before(&world, "The Truce")),
        ["The Truce", "blue", "progress"]
    );
}

#[test]
fn a_tooltip_over_words_is_seen_by_itself() {
    let world = runs(
        r#"tellraw @a {"text":"Rules","hoverEvent":{"action":"show_text","contents":[{"text":"Leave the bells alone, ","color":"red"},"whoever asks you to ring one of them"]}}"#,
    );
    let row = "Leave the bells alone, <2>whoever asks you to ring one of them";
    let Look::Tooltip { width, lines, .. } = before(&world, row) else {
        panic!("no tooltip");
    };
    assert_eq!(width, 240);
    assert_eq!(
        texts(&lines),
        [
            "Leave the bells alone, whoever asks you to",
            "ring one of them"
        ]
    );
}

/// Each letter is in an element of its own; `/` waits for a click.
#[test]
fn a_line_in_letters_is_whole() {
    let world = runs(
        r#"data modify storage p:talk line set value ['{"text":"O","color":"red"}','{"text":"h","color":"red"}','{"text":" "}','{"text":"n"}','{"text":"o"}','{"text":"!"}','{"text":"/"}']"#,
    );
    let place = seen(&world, "Oh<2> no!", Some("안<2> 돼!"));
    let line = |look: &Look| match look {
        Look::Text { lines } => texts(lines),
        other => panic!("no text: {other:?}"),
    };
    assert_eq!(line(&place.before), ["Oh no!"]);
    assert_eq!(line(&place.after.unwrap()), ["안 돼!"]);
}

// --- the scoreboard ----------------------------------------------------------------

/// The names of a sidebar's lines with their scores.
fn entries(look: &Look) -> Vec<(String, String)> {
    let Look::Sidebar { entries, .. } = look else {
        panic!("no sidebar: {look:?}");
    };
    let entry =
        |Entry { name, score }: &Entry| (text(name), score.as_ref().map(text).unwrap_or_default());
    entries.iter().map(entry).collect()
}

#[test]
fn the_sidebar_has_its_lines_in_the_order_of_their_scores() {
    let world = small(3465, "1.20.1", "", "");
    world.data(
        "data/scoreboard.dat",
        r##"{data:{Objectives:[{Name:"quest",DisplayName:'{"text":"Tasks","bold":true}'},{Name:"hearts",DisplayName:'{"text":"Hearts"}'}],
  DisplaySlots:{sidebar:"quest",below_name:"hearts"},
  PlayerScores:[{Name:"Find_the_key",Objective:"quest",Score:3},{Name:"Open_the_gate",Objective:"quest",Score:5},
    {Name:"#timer",Objective:"quest",Score:9},{Name:"Someone",Objective:"hearts",Score:20}],
  Teams:[{Name:"now",TeamColor:"gold",MemberNamePrefix:'{"text":"Now: "}',MemberNameSuffix:'{"text":""}',Players:["Find_the_key"]},
    {Name:"crew",TeamColor:"reset",MemberNamePrefix:'{"text":"Captain "}',MemberNameSuffix:'{"text":""}',Players:[]}]}}"##,
    );
    let own = [
        ("Open_the_gate".to_owned(), "5".to_owned()),
        ("Now: Find_the_key".to_owned(), "3".to_owned()),
    ];
    let look = before(&world, "Tasks");
    assert_eq!(entries(&look), own);
    let Look::Sidebar {
        title: Some(title),
        entries: lines,
        width: Some(width),
        ..
    } = &look
    else {
        panic!("no sidebar: {look:?}");
    };
    assert_eq!(styles(title), [("Tasks", "#ffffff", "b")]);
    // The title is in the middle, and the scores end at the right.
    let half = |width: f32| (width / 2.0).floor();
    assert_eq!(
        title.spans[0].x,
        Some(half(*width) - half(title.width.unwrap()))
    );
    let score = lines[0].score.as_ref().unwrap();
    assert_eq!(score.spans[0].x, Some(width + 2.0 - score.width.unwrap()));
    assert_eq!(score.spans[0].color, "#ff5555");
    let team = &lines[1].name.spans;
    assert!(team.iter().all(|span| span.color == "#ffaa00"));

    // A team's words are on the same list, or around a player's name.
    let look = after(&world, "Now:", "지금:");
    assert_eq!(entries(&look)[1].0, "지금: Find_the_key");
    let name = |look| match look {
        Look::Name { id, line, .. } => (id.unwrap(), text(&line)),
        other => panic!("no name: {other:?}"),
    };
    assert_eq!(
        name(before(&world, "Captain")),
        ("player".to_owned(), "Captain Player".to_owned())
    );
    assert_eq!(
        name(before(&world, "Hearts")),
        ("player".to_owned(), "0 Hearts".to_owned())
    );
}

/// Whoever a command gives a score is a line of the sidebar.
#[test]
fn a_name_with_a_score_is_a_line_of_the_sidebar() {
    let world = runs(
        "scoreboard objectives add p dummy \"Points\"\n\
         scoreboard objectives setdisplay sidebar p\n\
         scoreboard players set Kills: p 0",
    );
    let place = seen(&world, "Kills:", Some("처치:"));
    let line = |name: &str| vec![(name.to_owned(), "0".to_owned())];
    assert_eq!(entries(&place.before), line("Kills:"));
    assert_eq!(entries(&place.after.unwrap()), line("처치:"));
    let Look::Sidebar {
        title: Some(title), ..
    } = before(&world, "Points")
    else {
        panic!("no sidebar");
    };
    assert_eq!(text(&title), "Points");
}

// --- windows -----------------------------------------------------------------------

#[test]
fn a_dialog_is_seen_as_a_whole() {
    let world = small(4440, "1.21.6", "", "");
    world.file(
        "datapacks/p/data/p/dialog/rules.json",
        r#"{"type":"minecraft:multi_action","title":"Harbour rules","external_title":"Rules","columns":1,
  "body":[{"type":"minecraft:plain_message","contents":"Nobody leaves the harbour at night","width":108},
    {"type":"minecraft:item","item":{"id":"minecraft:bell"},"description":{"contents":"Do not ring it"}}],
  "inputs":[{"type":"minecraft:text","key":"who","label":"Your name","width":120},
    {"type":"minecraft:single_option","key":"boat","label":"Boat","label_visible":false,"options":["oar",{"id":"sail","display":"With a sail"}]}],
  "actions":[{"label":"I promise","tooltip":"Everybody does","action":{"type":"run_command","command":"say yes"}},{"label":"Never","width":80}],
  "exit_action":{"label":"Leave"}}"#,
    );
    let Look::Dialog {
        title,
        body,
        inputs,
        buttons,
        columns,
        exit,
    } = after(&world, "Do not ring it", "울리지 마시오")
    else {
        panic!("no dialog");
    };
    assert_eq!(text(&title.unwrap()), "Harbour rules");
    // Four pixels on either side are free.
    assert_eq!((body[0].width, body[1].width), (100, 192));
    assert_eq!(
        texts(&body[0].lines),
        ["Nobody leaves the", "harbour at night"]
    );
    assert_eq!(body[1].item.as_deref(), Some("bell"));
    assert_eq!(texts(&body[1].lines), ["울리지 마시오"]);
    let label = |line: &Option<Line>| line.as_ref().map(text);
    assert_eq!(
        inputs
            .iter()
            .map(|input| (input.of.as_str(), input.width, label(&input.label)))
            .collect::<Vec<_>>(),
        [
            ("text", 120, Some("Your name".to_owned())),
            ("single_option", 200, None)
        ]
    );
    assert_eq!(text(&inputs[1].options[1]), "With a sail");
    let buttons: Vec<_> = buttons
        .iter()
        .map(|button| (button.width, text(&button.label), texts(&button.tooltip)))
        .collect();
    assert_eq!(
        buttons,
        [
            (
                150,
                "I promise".to_owned(),
                vec!["Everybody does".to_owned()]
            ),
            (80, "Never".to_owned(), vec![])
        ]
    );
    assert_eq!(
        (columns, text(&exit.unwrap().label)),
        (1, "Leave".to_owned())
    );

    // What it is called on the button of another one.
    let Look::Dialog { title, buttons, .. } = before(&world, "Rules") else {
        panic!("no dialog");
    };
    assert_eq!((title, text(&buttons[0].label)), (None, "Rules".to_owned()));
}

#[test]
fn a_slider_has_its_number_and_an_option_may_be_its_id() {
    let world = small(4440, "1.21.6", "", "");
    world.file(
        "datapacks/p/data/p/dialog/fare.json",
        r#"{"type":"minecraft:notice","title":"The ferry","inputs":[
  {"type":"minecraft:number_range","key":"coins","label":"You pay","label_format":"%s %s coins","start":1,"end":9},
  {"type":"minecraft:number_range","key":"tip","label":"Tip","start":0,"end":5,"initial":2},
  {"type":"minecraft:single_option","key":"seat","label":"Seat","options":["At the bow"]}]}"#,
    );
    let inputs = |look: Look| match look {
        Look::Dialog { inputs, .. } => inputs,
        other => panic!("{other:?}"),
    };
    let labels = |look: Look| {
        let labels = inputs(look).into_iter().map(|input| input.label.unwrap());
        labels.map(|label| text(&label)).collect::<Vec<_>>()
    };
    assert_eq!(
        labels(before(&world, "You pay")),
        ["You pay 5 coins", "Tip: 2", "Seat"]
    );
    assert_eq!(
        labels(after(&world, "%s %s coins", "%s: 동전 %s개")),
        ["You pay: 동전 5개", "Tip: 2", "Seat"]
    );
    let seat = inputs(after(&world, "At the bow", "뱃머리")).remove(2);
    assert_eq!(texts(&seat.options), ["뱃머리"]);
    assert_eq!(seat.options[0].spans[0].row, Some(0));
}

#[test]
fn an_advancement_is_a_note_and_a_box() {
    let world = small(3465, "1.20.1", "", "");
    world.file(
        "datapacks/p/data/p/advancements/end.json",
        r#"{"display":{"icon":{"item":"minecraft:bell"},"frame":"challenge",
    "title":{"text":"The bells of the old harbour"},"description":{"text":"Ring every bell there is before the last ferry leaves"}},
  "criteria":{"a":{"trigger":"minecraft:impossible"},"b":{"trigger":"minecraft:impossible"}}}"#,
    );
    let Look::Advancement {
        frame,
        icon,
        title,
        width,
        description,
        description_width,
    } = before(&world, "The bells of the old harbour")
    else {
        panic!("no advancement");
    };
    assert_eq!(
        (frame.as_str(), icon.as_deref()),
        ("challenge", Some("bell"))
    );
    assert_eq!(width, 125);
    assert_eq!(texts(&title), ["The bells of the old", "harbour"]);
    // The title on one line, the icon and `2/2` take 201 pixels. The game
    // tries ten more for a line that fills the box, and gives it that room.
    assert_eq!(
        texts(&description),
        ["Ring every bell there is before the last", "ferry leaves"]
    );
    assert_eq!(description[0].width, Some(202.0));
    assert_eq!(description_width, 202);
    assert_eq!(description[0].spans[0].color, "#aa00aa");
}

// --- the resource pack -------------------------------------------------------------

#[test]
fn a_key_no_language_has_is_seen_as_it_is() {
    let world = runs(r#"tellraw @a {"translate":"Onward","color":"gold"}"#);
    let line = |look: Look| match look {
        Look::Chat { mut lines, .. } => lines.remove(0),
        other => panic!("{other:?}"),
    };
    let own = line(before(&world, "Onward"));
    assert_eq!(styles(&own), [("Onward", "#ffaa00", "")]);
    assert_eq!((&own.spans[0].value, own.spans[0].row), (&None, Some(0)));
    let own = line(after(&world, "Onward", "앞으로"));
    assert_eq!(styles(&own), [("앞으로", "#ffaa00", "")]);
}

#[test]
fn a_line_of_a_language_file_is_seen_where_the_map_asks_for_it() {
    let world = runs(
        r#"tellraw @a {"translate":"castle.guide","color":"yellow","with":[{"text":"blue"}]}
title @a title {"text":"Unrelated"}"#,
    );
    let lines = r#"{"castle.guide":"Follow the %s lights","item.minecraft.echo_shard":"Key Fragment","castle.unused":"Nobody says this"}"#;
    world.file(
        "resources.zip",
        zipped(&[
            (LANGUAGE, lines.as_bytes()),
            (
                "assets/minecraft/lang/ko_kr.json",
                r#"{"castle.guide":"%s 등불"}"#.as_bytes(),
            ),
        ]),
    );
    let place = seen(&world, "Follow the %s lights", Some("%s 불빛을 따라가세요"));
    assert_eq!(place.line, Some(1));
    let files: Vec<&str> = place.rows.iter().map(|row| row.file.as_str()).collect();
    assert_eq!(files[0], format!("resources.zip!/{LANGUAGE}"));
    assert_eq!(files.len(), 2);
    let Look::Chat { lines, .. } = &place.before else {
        panic!("no chat: {place:?}");
    };
    let spans: Vec<_> = lines[0]
        .spans
        .iter()
        .map(|span| (span.text.as_str(), span.color.as_str(), span.row))
        .collect();
    assert_eq!(
        spans,
        [
            ("Follow the ", "#ffff55", Some(0)),
            ("blue", "#ffff55", Some(1)),
            (" lights", "#ffff55", Some(0))
        ]
    );
    let Some(Look::Chat { lines, .. }) = &place.after else {
        panic!("no chat: {place:?}");
    };
    assert_eq!(texts(lines), ["blue 불빛을 따라가세요"]);

    // The row beside it has the line in the player's language around it.
    let Look::Chat { lines, .. } = after(&world, "blue", "푸른") else {
        panic!("no chat");
    };
    assert_eq!(texts(&lines), ["푸른 등불"]);

    // A name the map gives an item of the game, which no text asks for.
    let Look::Item {
        id,
        name: Some(name),
        ..
    } = after(&world, "Key Fragment", "열쇠 조각")
    else {
        panic!("no item");
    };
    assert_eq!(id.as_deref(), Some("echo_shard"));
    assert_eq!(styles(&name), [("열쇠 조각", "#ffff55", "")]);
    let Look::Text { lines } = before(&world, "Nobody says this") else {
        panic!("no text");
    };
    assert_eq!(texts(&lines), ["Nobody says this"]);
}

/// Two cells of eight pixels, three columns of the first drawn on and five of
/// the second.
fn letters() -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, 16, 8);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut pixels = vec![0; 16 * 8 * 4];
    for (x, y) in [(0, 0), (2, 5), (8, 3), (12, 7)] {
        pixels[(y * 16 + x) * 4 + 3] = 255;
    }
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    file
}

#[test]
fn a_font_of_the_maps_is_measured_by_its_pictures() {
    let world = runs(
        r#"tellraw @a ["",{"text":"A A","font":"p:talk"},{"text":"B","font":"p:talk","bold":true},{"text":" done"}]
title @a actionbar {"text":"Fancy","font":"p:fancy"}"#,
    );
    let talk = r#"{"providers":[{"type":"space","advances":{" ":2.5}},
  {"type":"bitmap","file":"p:talk.png","ascent":7,"height":16,"chars":["AB"]}]}"#;
    let fancy = r#"{"providers":[{"type":"ttf","file":"p:fancy.ttf"}]}"#;
    world.file(
        "resources.zip",
        zipped(&[
            ("assets/p/font/talk.json", talk.as_bytes()),
            ("assets/p/font/fancy.json", fancy.as_bytes()),
            ("assets/p/textures/talk.png", &letters()),
        ]),
    );
    let Look::Chat { lines, .. } = before(&world, "A AB<2> done") else {
        panic!("no chat");
    };
    let spans: Vec<_> = lines[0]
        .spans
        .iter()
        .map(|span| (span.text.as_str(), span.x, span.width))
        .collect();
    // Drawn twice as large: six pixels and one between, ten and one, and one
    // more for bold.
    assert_eq!(
        spans,
        [
            ("A A", Some(0.0), Some(16.5)),
            ("B", Some(16.5), Some(12.0)),
            (" done", Some(28.5), Some(28.0))
        ]
    );
    let Look::ActionBar { line } = before(&world, "Fancy") else {
        panic!("no action bar");
    };
    assert_eq!(line.spans[0].font.as_deref(), Some("p:fancy"));
    assert_eq!((line.spans[0].width, line.width), (None, None));
}

// --- the map -----------------------------------------------------------------------

/// Minecraft can't open a world that someone holds, and nothing else here can.
#[test]
fn a_world_is_let_go_of_between_looks() {
    let world = runs("say First\nsay Second");
    let mut open = Looks::open(&world.root, "en_us", "ko_kr").unwrap();
    let list = "level.dat!/functions/p/p";
    for key in ["f#1.say", "f#2.say"] {
        assert!(Looks::open(&world.root, "en_us", "ko_kr").is_ok());
        assert!(open.of(list, key, &|_, _| None).unwrap().is_some());
    }
    assert_eq!(open.of(list, "f#3.say", &|_, _| None), Ok(None));
    world.file("datapacks/p/data/p/functions/f.mcfunction", "say Third");
    let mut open = Looks::open(&world.root, "en_us", "ko_kr").unwrap();
    world.file(
        "datapacks/p/data/p/functions/f.mcfunction",
        "say Other words",
    );
    let changed = open.of(list, "f#1.say", &|_, _| None).unwrap_err();
    assert!(changed.starts_with("world-changed"), "{changed}");
}
