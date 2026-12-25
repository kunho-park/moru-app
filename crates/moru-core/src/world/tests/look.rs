//! What a player sees of a text, before and with its translation.

use super::TERRAIN;
use super::sample::World;
use crate::world::ROWS_ROOT;
use crate::world::look::{Line, Look, Looks, PlaceLook, Span};

/// A look at one row: its first place, with these translations.
fn look(world: &World, file: &str, key: &str, texts: &[(&str, &str, &str)]) -> PlaceLook {
    looks(world, file, key, texts).remove(0)
}

fn looks(world: &World, file: &str, key: &str, texts: &[(&str, &str, &str)]) -> Vec<PlaceLook> {
    let list = |file: &str| format!("{ROWS_ROOT}{file}");
    let translated = |path: &str, key: &str| {
        let mut texts = texts.iter();
        let own = texts.find(|(file, own, _)| list(file) == path && *own == key);
        own.map(|(.., text)| *text)
    };
    let mut open = Looks::open(&world.root, "en_us", "ko_kr").unwrap();
    let look = open.of(&list(file), key, &translated).unwrap();
    look.unwrap_or_else(|| panic!("no row {file}#{key}")).places
}

fn lines(look: &Look) -> &[Line] {
    match look {
        Look::Sign { lines, .. }
        | Look::Book { lines, .. }
        | Look::Display { lines, .. }
        | Look::Chat { lines, .. }
        | Look::Tooltip { lines, .. }
        | Look::Text { lines } => lines,
        other => panic!("no lines in {other:?}"),
    }
}

fn text(spans: &[Span]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

fn shown(look: &Look) -> Vec<String> {
    lines(look).iter().map(|line| text(&line.spans)).collect()
}

/// A world with one chunk, whose blocks below 16 are the first of `palette`
/// but for those at `placed`.
fn signs(version: i32, palette: &[&str], placed: &[([i32; 3], u64)], signs: &str) -> World {
    let mut states = [0u64; 256];
    for ([x, y, z], state) in placed {
        let at = ((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize;
        states[at / 16] |= state << (4 * (at % 16));
    }
    let longs: Vec<String> = states
        .iter()
        .map(|long| format!("{}L", *long as i64))
        .collect();
    let world = World::new(version, "test", "");
    world.region(
        TERRAIN,
        &[(
            0,
            2,
            &format!(
                r#"{{DataVersion:{version},xPos:0,zPos:0,Status:"full",
  sections:[{{Y:4b,block_states:{{palette:[{}],data:[L;{}]}}}}],
  block_entities:[{signs}]}}"#,
                palette.join(","),
                longs.join(",")
            ),
        )],
    );
    world
}

const PALETTE: [&str; 4] = [
    r#"{Name:"minecraft:air"}"#,
    r#"{Name:"minecraft:spruce_wall_sign",Properties:{facing:"north"}}"#,
    r#"{Name:"minecraft:cherry_hanging_sign",Properties:{attached:"false",rotation:"0"}}"#,
    r#"{Name:"minecraft:pale_oak_sign",Properties:{rotation:"4"}}"#,
];

/// Java 1.20.4: components are JSON in strings, and a sign has two sides.
fn quay() -> World {
    signs(
        3700,
        &PALETTE,
        &[([3, 64, 3], 1), ([4, 64, 3], 2), ([5, 64, 3], 3)],
        r#"
    {id:"minecraft:sign",x:3,y:64,z:3,
      front_text:{color:"red",has_glowing_text:0b,messages:['{"text":"Mind the gap"}','{"text":"between train"}','{"text":"and platform"}','{"text":""}']},
      back_text:{color:"black",has_glowing_text:1b,messages:['["",{"text":"Track ","color":"gold"},{"text":"9","bold":true},{"text":" is shut","underlined":true}]','""','""','""']}},
    {id:"minecraft:hanging_sign",x:4,y:64,z:3,front_text:{messages:['""','{"text":"Fishmonger of the old harbour"}','""','""']}},
    {id:"minecraft:sign",x:5,y:64,z:3,front_text:{messages:['{"text":"Boats leave\\nand come"}','{"text":"at noon"}','""','{"translate":"block.minecraft.chest"}']}}"#,
    )
}

const SIGNS: &str = "signs/overworld";

#[test]
fn a_sign_shows_its_lines_in_the_middle_of_their_room() {
    let place = look(&quay(), SIGNS, "3_64_3.front", &[]);
    assert_eq!(place.dimension.as_deref(), Some("overworld"));
    assert_eq!(place.at, Some([3, 64, 3]));
    assert_eq!(place.after, None);
    let Look::Sign {
        wood,
        hanging,
        wall,
        back,
        dye,
        glowing,
        outline,
        width,
        line_height,
        lines,
    } = &place.before
    else {
        panic!("no sign: {place:?}");
    };
    assert_eq!(wood.as_deref(), Some("spruce"));
    assert_eq!(
        (*hanging, *wall, *back, *glowing),
        (false, true, false, false)
    );
    assert_eq!((dye.as_str(), outline), ("red", &None));
    assert_eq!((*width, *line_height), (90, 10));
    let line = &lines[0];
    // 62 of 90 pixels, and red dye at two fifths of its brightness.
    assert_eq!(line.width, Some(62.0));
    let [span] = line.spans.as_slice() else {
        panic!("one look is one span: {line:?}");
    };
    assert_eq!((span.x, span.width), (Some(14.0), Some(62.0)));
    assert_eq!((span.color.as_str(), span.row), ("#660000", Some(0)));
    assert!(line.cut.is_empty());
    assert_eq!(lines.len(), 4);
}

#[test]
fn a_line_of_three_looks_is_three_spans() {
    let place = look(&quay(), SIGNS, "3_64_3.bold_back.styled", &[]);
    let Look::Sign {
        back,
        glowing,
        outline,
        lines,
        ..
    } = &place.before
    else {
        panic!("no sign: {place:?}");
    };
    assert_eq!((*back, *glowing), (true, true));
    assert_eq!(outline.as_deref(), Some("#f0ebcc"));
    let spans = &lines[0].spans;
    let look = |span: &Span| {
        (
            span.text.clone(),
            span.color.clone(),
            span.bold,
            span.underlined,
        )
    };
    assert_eq!(
        spans.iter().map(look).collect::<Vec<_>>(),
        [
            ("Track ".to_owned(), "#ffaa00".to_owned(), false, false),
            ("9".to_owned(), "#000000".to_owned(), true, false),
            (" is shut".to_owned(), "#000000".to_owned(), false, true),
        ]
    );
    // Each goes on where the one before it ends, a bold letter a pixel wider.
    assert_eq!(spans[1].width, Some(7.0));
    assert_eq!(
        spans[1].x,
        spans[0].x.zip(spans[0].width).map(|(x, width)| x + width)
    );
    assert_eq!(spans[2].x, spans[1].x.map(|x| x + 7.0));
}

/// What a translation does to the sign is what the copy has: it is broken
/// anew when it fits.
#[test]
fn a_translated_sign_is_as_the_copy_has_it() {
    let text = "승강장과 열차 사이의 틈을 조심하세요";
    let place = look(
        &quay(),
        SIGNS,
        "3_64_3.front",
        &[(SIGNS, "3_64_3.front", text)],
    );
    let after = place.after.unwrap();
    assert_eq!(
        shown(&after),
        ["승강장과 열차 사이의", "틈을 조심하세요", "", ""]
    );
    assert!(place.refused.is_empty());
    let spans = &lines(&after)[1].spans;
    // Eight pixels a syllable, and four for the space.
    assert_eq!(spans[0].width, Some(60.0));
    assert_eq!(spans[0].x, Some(15.0));
}

#[test]
fn what_a_sign_has_no_room_for_is_cut_and_told() {
    let text = "오래된 항구의\n생선 가게 주인이 새벽마다 직접 잡아 온 싱싱한 생선을 파는 곳";
    let key = "4_64_3.hanging_front";
    let place = look(&quay(), SIGNS, key, &[(SIGNS, key, text)]);
    let Look::Sign {
        wood,
        hanging,
        wall,
        width,
        line_height,
        ..
    } = &place.before
    else {
        panic!("no sign: {place:?}");
    };
    assert_eq!(
        (wood.as_deref(), *hanging, *wall),
        (Some("cherry"), true, false)
    );
    assert_eq!((*width, *line_height), (60, 9));
    // The map's own is too long as well: cut at the last space that fits.
    let own = &lines(&place.before)[1];
    assert_eq!(
        (text_of(&own.spans), text_of(&own.cut)),
        ("Fishmonger", " of the old harbour")
    );
    let after = place.after.unwrap();
    let long = &lines(&after)[2];
    assert_eq!(text_of(&long.spans), "생선 가게");
    assert_eq!(
        text_of(&long.cut),
        " 주인이 새벽마다 직접 잡아 온 싱싱한 생선을 파는 곳"
    );
    // It goes on where the line ends.
    let end = long
        .spans
        .iter()
        .map(|span| span.x.unwrap() + span.width.unwrap())
        .next_back();
    assert_eq!(long.cut[0].x, end);
    assert_eq!(place.refused.len(), 1);
    assert_eq!(place.refused[0].row, 0);
    assert!(place.refused[0].why.contains("too long for a hanging sign"));
}

fn text_of(spans: &[Span]) -> &str {
    let [span] = spans else {
        panic!("one span: {spans:?}");
    };
    &span.text
}

/// A line break in the text of a line hides the rest of it, which makes two
/// rows of one side.
#[test]
fn two_rows_of_one_side_are_told_apart() {
    let world = quay();
    let rows = Looks::open(&world.root, "en_us", "ko_kr").unwrap();
    let keys: Vec<String> = rows
        .rows()
        .filter(|(_, key, _)| key.starts_with("5_64_3"))
        .map(|(_, key, _)| key.to_owned())
        .collect();
    assert_eq!(
        keys,
        ["5_64_3.front.0001.styled", "5_64_3.front.0002.styled"]
    );
    let texts = [(SIGNS, keys[1].as_str(), "정시에")];
    let place = look(&world, SIGNS, &keys[0], &texts);
    let names: Vec<&str> = place.rows.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(names, keys);
    let rows_of = |line: &Line| line.spans.iter().map(|span| span.row).collect::<Vec<_>>();
    let before = lines(&place.before);
    assert_eq!(
        (rows_of(&before[0]), rows_of(&before[1])),
        (vec![Some(0)], vec![Some(1)])
    );
    // The game says what a chest is called, and in each player's language.
    let chest = &before[3].spans[0];
    assert_eq!(chest.text, "Chest");
    assert_eq!(chest.value.as_ref().unwrap().name, "block.minecraft.chest");
    let after = place.after.unwrap();
    assert_eq!(shown(&after)[..2], ["Boats leave", "정시에"]);
}

/// Java 1.16, whose signs have a line in each of four fields, and Java 1.12,
/// whose blocks are numbers.
#[test]
fn old_signs_have_one_side_and_the_wood_of_their_time() {
    let line = |n: u8, text: &str| format!(r#"Text{n}:'{{"text":"{text}"}}'"#);
    let sign = format!(
        r#"{{id:"minecraft:sign",x:1,y:4,z:2,Color:"lime",GlowingText:1b,{},{},{},{}}}"#,
        line(1, "Keep off"),
        line(2, "잔디"),
        line(3, ""),
        line(4, "")
    );
    let world = World::new(2586, "1.16.5", "");
    let mut blocks = [0i8; 4096];
    blocks[4 << 8 | 2 << 4 | 1] = 68;
    let blocks: Vec<String> = blocks.iter().map(|block| format!("{block}b")).collect();
    let data = vec!["0b"; 2048].join(",");
    let numbered = format!(
        r#"{{DataVersion:1343,Level:{{Sections:[{{Y:0b,Blocks:[B;{}],Data:[B;{data}]}}],
  TileEntities:[{sign}]}}}}"#,
        blocks.join(",")
    );
    world.region(TERRAIN, &[(0, 2, &numbered)]);
    let place = look(
        &world,
        SIGNS,
        "1_4_2.front",
        &[(SIGNS, "1_4_2.front", "잔디 보호")],
    );
    let Look::Sign {
        wood,
        wall,
        dye,
        outline,
        lines,
        ..
    } = &place.before
    else {
        panic!("no sign: {place:?}");
    };
    assert_eq!((wood.as_deref(), *wall), (Some("oak"), true));
    assert_eq!(
        (dye.as_str(), outline.as_deref()),
        ("lime", Some("#4c6600"))
    );
    assert_eq!(lines[1].spans[0].color, "#bfff00");
    assert_eq!(shown(&place.before), ["Keep off", "잔디", "", ""]);
    assert_eq!(shown(&place.after.unwrap())[0], "잔디 보호");
}

/// Java 26.3: a block without properties is its name alone.
#[test]
fn the_newest_palettes_tell_the_wood_too() {
    let world = signs(
        5023,
        &[
            r#""minecraft:air""#,
            r#"{id:"minecraft:crimson_wall_hanging_sign",properties:{facing:"east"}}"#,
        ],
        &[([3, 64, 3], 1)],
        r#"{id:"minecraft:hanging_sign",x:3,y:64,z:3,front_text:{messages:["","Inn","",""]}}"#,
    );
    let place = look(&world, SIGNS, "3_64_3.hanging_front", &[]);
    let Look::Sign { wood, wall, .. } = &place.before else {
        panic!("no sign: {place:?}");
    };
    assert_eq!((wood.as_deref(), *wall), (Some("crimson"), true));
}

/// Java 1.21.5 on: components are NBT.
fn library() -> World {
    let page = |text: &str| format!(r#"{{raw:"{text}"}}"#);
    let long = "Line\\n".repeat(13) + "The last line that fits is this one";
    signs(
        4440,
        &PALETTE,
        &[],
        &format!(
            r#"{{id:"minecraft:lectern",x:5,y:64,z:3,Book:{{id:"minecraft:written_book",count:1,components:{{"minecraft:written_book_content":
    {{title:{{raw:"Field Notes"}},author:"Old Mira",generation:2,pages:[{},{{raw:["Day ",{{text:"two",color:"dark_red"}}," was long and the road went on for ever"]}},{}]}}}}}}}}"#,
            page("Day one"),
            page(&long)
        ),
    )
}

const BOOKS: &str = "books";

#[test]
fn a_page_is_broken_as_the_book_screen_breaks_it() {
    let texts = [(
        BOOKS,
        "field_notes.page.2.styled",
        "<1>둘째 날은 <2>길고<3> 길은 끝없이 이어졌다",
    )];
    let place = look(&library(), BOOKS, "field_notes.page.2.styled", &[]);
    let Look::Book {
        signed,
        title,
        author,
        generation,
        page,
        pages,
        width,
        line_height,
        over,
        ..
    } = &place.before
    else {
        panic!("no book: {place:?}");
    };
    assert_eq!((*signed, *generation), (true, 2));
    assert_eq!((*page, *pages), (Some(2), 3));
    assert_eq!((*width, *line_height), (114, 9));
    assert!(over.is_empty());
    let cover = |line: &Option<Line>| text(&line.as_ref().unwrap().spans);
    assert_eq!(
        (cover(title), cover(author)),
        ("Field Notes".into(), "Old Mira".into())
    );
    assert_eq!(
        shown(&place.before),
        ["Day two was long and", "the road went on for", "ever"]
    );
    // The title and the author are rows of their own.
    let rows: Vec<&str> = place.rows.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(
        rows,
        [
            "field_notes.page.2.styled",
            "field_notes.title",
            "entity.old_mira"
        ]
    );
    let place = look(&library(), BOOKS, "field_notes.page.2.styled", &texts);
    assert!(place.after.is_some());
}

#[test]
fn what_runs_over_a_page_is_apart() {
    let key = "field_notes.page.3";
    let place = look(&library(), BOOKS, key, &[]);
    let Look::Book { lines, over, .. } = &place.before else {
        panic!("no book: {place:?}");
    };
    assert_eq!(lines.len(), 14);
    let over: Vec<String> = over.iter().map(|line| text(&line.spans)).collect();
    assert_eq!(over, ["is this one"]);
    // Too long for a copy, and shown all the same.
    let text = "줄\n".repeat(15) + "끝";
    let place = look(&library(), BOOKS, key, &[(BOOKS, key, &text)]);
    let Some(Look::Book { lines, over, .. }) = &place.after else {
        panic!("no book: {place:?}");
    };
    assert_eq!((lines.len(), over.len()), (14, 2));
    assert!(place.refused[0].why.contains("too long for a book page"));
}

#[test]
fn the_title_of_a_book_is_on_no_page() {
    let key = "field_notes.title";
    let place = look(&library(), BOOKS, key, &[(BOOKS, key, "현장 기록")]);
    let Some(Look::Book {
        title, page, lines, ..
    }) = &place.after
    else {
        panic!("no book: {place:?}");
    };
    assert_eq!((page, lines.len()), (&None, 0));
    assert_eq!(text(&title.as_ref().unwrap().spans), "현장 기록");
}
