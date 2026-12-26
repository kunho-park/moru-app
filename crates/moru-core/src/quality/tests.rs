use super::{Flaw, FlawKind, Line, Mention, flaws, mention, says, stays, tidied, uneven};
use crate::glossary::{LangPair, TermOrigin, TermRule};

fn pair(source: &str, target: &str) -> LangPair {
    LangPair::new(source, target)
}

fn rule(source: &str, target: &str) -> TermRule {
    TermRule::new(source, target, TermOrigin::Extracted)
}

fn found(
    target: &str,
    source: &str,
    translated: &str,
    terms: &[TermRule],
) -> Vec<(FlawKind, String)> {
    flaws(&pair("en_us", target), source, translated, terms)
        .into_iter()
        .map(|flaw| (flaw.kind, flaw.about))
        .collect()
}

fn tidy(target: &str, source: &str, translated: &str) -> String {
    tidied(&pair("en_us", target), source, translated.to_owned())
}

// --- names ------------------------------------------------------------------

#[test]
fn an_agreed_name_is_missed_inside_colours_in_the_plural_and_in_lower_case() {
    let terms = [rule("Ember Core", "잉걸불 핵"), rule("Ember", "잉걸불")];
    let missed = vec![(FlawKind::Term, "Ember Core → 잉걸불 핵".to_owned())];
    for source in [
        "Drop an &cEmber Core&r into it.",
        "Three $(item)Ember Cores$(0) are enough.",
        "You will need an ember core for this.",
    ] {
        assert_eq!(
            found("ko_kr", source, "불씨 코어가 필요해요.", &terms),
            missed,
            "{source}"
        );
        // Spaces and particles are up to the sentence.
        assert_eq!(
            found("ko_kr", source, "잉걸불핵을 넣어요.", &terms),
            [],
            "{source}"
        );
    }
}

#[test]
fn a_word_that_only_looks_like_the_name_is_let_be() {
    let terms = [
        rule("Charge", "돌진"),
        TermRule::new("Infested", "벌레 먹음", TermOrigin::Vanilla),
        TermRule::new("Dark Forest", "어두운 숲", TermOrigin::Vanilla),
    ];
    for (source, translated) in [
        ("Charge the battery first.", "먼저 배터리를 충전해요."),
        (
            "The mines are infested with spiders.",
            "광산에 거미가 들끓어요.",
        ),
        ("Infested Mines", "거미가 들끓는 광산"),
        ("Somewhere in a dark forest.", "캄캄한 숲 어딘가에 있어요."),
    ] {
        assert_eq!(found("ko_kr", source, translated, &terms), [], "{source}");
    }
    assert_eq!(
        found("ko_kr", "Its Charge hurts.", "충전이 아파요.", &terms),
        [(FlawKind::Term, "Charge → 돌진".to_owned())]
    );
}

#[test]
fn either_meaning_of_a_word_with_two_will_do() {
    let mut energy = rule("Charge", "충전량");
    energy.note = Some("stored energy".to_owned());
    let terms = [rule("Charge", "돌진"), energy];
    assert_eq!(found("ko_kr", "Charge", "충전량", &terms), []);
    assert_eq!(found("ko_kr", "Charge", "돌진", &terms), []);
    assert_eq!(
        found("ko_kr", "Charge", "요금", &terms),
        [(FlawKind::Term, "Charge → 돌진 / 충전량".to_owned())]
    );
}

#[test]
fn a_name_is_recognised_however_the_language_bends_it() {
    assert!(says(
        "de_de",
        "Lege zwei glühende Kerne hinein.",
        "Glühender Kern"
    ));
    assert!(says(
        "ru_ru",
        "Положите тлеющее ядро в печь",
        "Тлеющее ядро"
    ));
    assert!(says("fr_fr", "Deux noyaux ardents", "Noyau ardent"));
    assert!(says("ja_jp", "エンダー・パールを投げる", "エンダーパール"));
    assert!(!says("de_de", "Lege die Kohle hinein.", "Glühender Kern"));
    assert!(!says("ko_kr", "불씨를 넣어요", "잉걸불 핵"));
}

#[test]
fn names_of_other_scripts_are_mentioned_too() {
    let ko = |text: &str, name: &str| mention("ko_kr", text, &rule(name, "x"));
    assert_eq!(
        ko("잿불 화로에 잉걸불 핵을 넣어요", "잉걸불 핵"),
        Some(Mention::Firm)
    );
    assert_eq!(ko("구리로 만들어요", "구리"), Some(Mention::Loose));
    assert_eq!(ko("너구리가 있어요", "구리"), None);
    let ja = |text: &str, name: &str| mention("ja_jp", text, &rule(name, "x"));
    assert_eq!(ja("灯籠の鍵を使う", "灯籠の鍵"), Some(Mention::Firm));
    assert_eq!(ja("スコアを見る", "コア"), None);
    // The game's peony is written like every button.
    let peony = TermRule::new("ボタン", "Peony", TermOrigin::Vanilla);
    let button = "ボタンを押してください";
    assert_eq!(mention("ja_jp", button, &peony), Some(Mention::Loose));
}

// --- what is left or strange ------------------------------------------------

#[test]
fn words_of_the_source_that_stayed_are_told_from_names_and_commands() {
    assert_eq!(
        found(
            "ko_kr",
            "Unknown registry entry",
            "알 수 없는 registry entry",
            &[]
        ),
        [(FlawKind::Untranslated, "registry entry".to_owned())]
    );
    assert_eq!(
        found(
            "ko_kr",
            "Bring me some of the ash",
            "Bring me some of the ash",
            &[]
        ),
        [(
            FlawKind::Untranslated,
            "Bring me some of the ash".to_owned()
        )]
    );
    for (source, translated) in [
        (
            "Powered by Applied Energistics",
            "Applied Energistics로 작동해요",
        ),
        (
            "Type '/create overlay reset' now",
            "'/create overlay reset'을 입력해요",
        ),
        (
            "Needs minecraft:stone here",
            "minecraft:stone이 있어야 해요",
        ),
        ("Every 20 ticks :D", "20틱마다 :D"),
        ("Visit example.com today", "example.com에 들러 보세요"),
        ("Holds 32 mB", "32 mB를 담아요"),
    ] {
        assert_eq!(found("ko_kr", source, translated, &[]), [], "{source}");
    }
}

#[test]
fn a_reviewer_is_told_what_a_line_may_have_lost() {
    let pair = LangPair::new("en_us", "ko_kr");
    let terms = [
        TermRule::new("Mending", "수선", TermOrigin::Vanilla),
        TermRule::new("Create", "Create", TermOrigin::Extracted),
    ];
    let left = |source: &str, translated: &str| super::left_out(&pair, source, translated, &terms);
    for (source, translated, lost) in [
        (
            "It doesn't open",
            "문이 열립니다",
            "maybe left out: \"n't\"",
        ),
        (
            "Bring a lamp, some rope and a map",
            "등불과 밧줄을 가져오세요",
            "maybe left out: one of the 3 things it lists",
        ),
        (
            "The &6old&r &6gate&r",
            "&6오래된&r &6&r문",
            "maybe left out: a coloured word (2 there, 1 here)",
        ),
        (
            "Did it open?",
            "문이 열렸습니다",
            "maybe left out: that it is a question",
        ),
        (
            "It needs Mending to last",
            "오래 쓰려면 마법이 필요해요",
            "maybe left out: Mending, in Minecraft 수선",
        ),
        (
            "Old Bram came in",
            "Bram 영감이 들어왔어",
            "maybe not translated: Bram",
        ),
    ] {
        assert_eq!(left(source, translated), [lost], "{source}");
    }
    for (source, translated) in [
        ("Not enough rope", "밧줄이 부족합니다"),
        (
            "With a key, you can open and lock it",
            "열쇠로 열고 잠급니다",
        ),
        ("&6The &r&6lamp&r", "&6등불&r"),
        ("Made with Create", "Create로 만들어요"),
    ] {
        assert!(left(source, translated).is_empty(), "{source}");
    }
}

#[test]
fn a_name_has_not_one_letter_of_another_language() {
    let mixed = |source: &str, target: &str, name: &str, called: &str| {
        super::is_mixed(&LangPair::new(source, target), name, called)
    };
    assert!(mixed("en_us", "ja_jp", "Frost Forge", "가Frost Forge"));
    assert!(mixed("en_us", "ko_kr", "Frost Forge", "서리의 대장간の"));
    assert!(mixed("ko_kr", "en_us", "서리 망치", "Frost 망치"));
    assert!(mixed("ja_jp", "ko_kr", "霜の槌", "霜 망치"));
    // What stays as it is, and what the original shows itself.
    assert!(!mixed("en_us", "ko_kr", "Create", "Create"));
    assert!(!mixed("ko_kr", "en_us", "서리", "서리"));
    assert!(!mixed("en_us", "ko_kr", "漢 Sword", "漢 검"));
    assert!(!mixed("en_us", "ja_jp", "Frost Hammer", "霜のハンマー"));
}

#[test]
fn letters_of_a_third_language_are_no_translation() {
    assert_eq!(
        found("ko_kr", "Open the gate", "대문을 打开해요", &[]),
        [(FlawKind::Script, "打开".to_owned())]
    );
    assert_eq!(
        found("zh_cn", "Open the gate now", "現在打開這扇門", &[]),
        [(FlawKind::Script, "現開這門".to_owned())]
    );
    assert_eq!(
        found("ja_jp", "Open the gate now", "这の門を開ける", &[]),
        [(FlawKind::Script, "这".to_owned())]
    );
    assert_eq!(
        found("ja_jp", "Open the old gate", "古い門を開ける", &[]),
        []
    );
    assert_eq!(
        found("zh_tw", "Open the gate now", "現在打開這扇門", &[]),
        []
    );
    let kept = flaws(
        &pair("ja_jp", "ko_kr"),
        "古いコアが光る",
        "오래된 コア가 빛나요",
        &[],
    );
    assert_eq!(kept[0].kind, FlawKind::Untranslated);
}

#[test]
fn numbers_and_commands_have_to_be_there() {
    let value = |about: &str| vec![(FlawKind::Value, about.to_owned())];
    assert_eq!(
        found("ko_kr", "Bring 40 lanterns", "등불 14개를 가져와요", &[]),
        value("40")
    );
    assert_eq!(
        found("ko_kr", "Drops some coins", "동전 12개를 떨어뜨려요", &[]),
        value("12")
    );
    assert_eq!(
        found(
            "ko_kr",
            "Run /home to go back",
            "/집을 입력해 돌아가요",
            &[]
        ),
        value("/home")
    );
    assert_eq!(
        found("ko_kr", "Press F3 for more", "F4를 눌러요", &[]).len(),
        2
    );
    assert_eq!(
        found(
            "ko_kr",
            "_Gears_ add _Stress_",
            "톱니는 _부하_를 더해요",
            &[]
        ),
        value("_…_ around the words")
    );
    for (target, source, translated) in [
        ("ko_kr", "_Gears_ add _Stress_", "_톱니_는 _부하_를 더해요"),
        (
            "ko_kr",
            "Use snake_case_names, 3 * 4",
            "이름은 스네이크로, 3 x 4",
        ),
        ("ko_kr", "*Laughs* You!", "*웃음* 너!"),
        ("ko_kr", "Bring forty lanterns", "등불 40개를 가져와요"),
        ("ko_kr", "Takes 3 keys", "열쇠가 세 개 필요해요"),
        ("ko_kr", "Holds 100,000 FE", "10만 FE를 담아요"),
        ("ko_kr", "Holds 10k FE", "10,000 FE를 담아요"),
        ("ja_jp", "Lasts 30 seconds", "３０秒間続く"),
        ("zh_cn", "Needs 2 keys", "需要两把钥匙"),
        ("de_de", "Holds 1,000.5 mB", "Fasst 1.000,5 mB"),
        ("ko_kr", "Heals %s%% at &6night&r", "&6밤&r에 %s%% 회복해요"),
        ("ko_kr", "Works in 1.20.1", "1.20.1에서 작동해요"),
        ("ko_kr", "Slots 1, 2 and 3", "1·2·3번 칸"),
        ("fa_ir", "Lasts 15 seconds", "۱۵ ثانیه طول می‌کشد"),
        ("ru_ru", "Holds 25,000 mB", "Вмещает 25 000 mB"),
        (
            "fr_fr",
            "Costs 1,250,000 coins",
            "Coûte 1\u{202f}250\u{202f}000 pièces",
        ),
    ] {
        assert_eq!(found(target, source, translated, &[]), [], "{source}");
    }
}

#[test]
fn a_month_is_a_name_in_one_language_and_a_number_in_another() {
    let changed = |source: &str, text: &str, target: &str, translated: &str| {
        let flaws = flaws(&pair(source, target), text, translated, &[]);
        flaws.iter().any(|flaw| flaw.kind == FlawKind::Value)
    };
    let soon = "COMING SOON ON NOVEMBER 2037";
    assert!(!changed("en_us", soon, "ko_kr", "2037년 11월 개봉 예정"));
    assert!(!changed("en_us", soon, "ja_jp", "2037年11月公開予定"));
    assert!(!changed("en_us", "Sept. 5", "ko_kr", "9월 5일"));
    assert!(!changed("ko_kr", "2037년 11월", "en_us", "November 2037"));
    assert!(!changed("ko_kr", "2037년 11월", "de_de", "November 2037"));
    // Another month, or none at all.
    assert!(changed("en_us", soon, "ko_kr", "2037년 12월 개봉 예정"));
    assert!(changed(
        "en_us",
        "Wait for 2037",
        "ko_kr",
        "2037년 11월까지"
    ));
    assert!(changed("ko_kr", "2037년 11월", "en_us", "December 2037"));
    assert!(changed("ko_kr", "2037년 11월", "ja_jp", "2037年10月"));
}

#[test]
fn half_a_sentence_and_a_padded_one_are_told_by_length() {
    let source = "Place the lantern on the altar, wait for the moon to rise, and only then ring the bell twice.";
    assert_eq!(
        found("ko_kr", source, "제단에 등불을 놓아요.", &[]),
        [(FlawKind::Short, String::new())]
    );
    let whole = "제단에 등불을 놓고, 달이 뜨기를 기다렸다가, 그때 종을 두 번 울려요.";
    assert_eq!(found("ko_kr", source, whole, &[]), []);
    let padded =
        "이것을 먹으면 몸에 아주 좋은 영양이 듬뿍 들어와서 오래오래 건강하게 지낼 수 있답니다.";
    assert_eq!(
        found("ko_kr", "It is quite good for your health.", padded, &[]),
        [(FlawKind::Long, String::new())]
    );
    // A name is as long as it is.
    assert_eq!(found("ko_kr", "Nourishment", "영양", &[]), []);
}

#[test]
fn one_text_speaks_to_its_reader_in_one_way() {
    let kinds = |target: &str, translated: &str| -> Vec<FlawKind> {
        found(
            target,
            "Take it. Put it back when you are done.",
            translated,
            &[],
        )
        .into_iter()
        .map(|(kind, _)| kind)
        .collect()
    };
    assert_eq!(
        kinds("ko_kr", "가져가세요. 다 쓰면 제자리에 돌려놓아야 한다."),
        [FlawKind::Register]
    );
    assert_eq!(
        kinds("ko_kr", "가져가세요. 다 쓰면 제자리에 돌려놓습니다."),
        []
    );
    assert_eq!(
        kinds(
            "ko_kr",
            "이건 장난이 아니다. 다 쓰면 제자리에 돌려놓아야 한다."
        ),
        []
    );
    assert_eq!(
        kinds("ja_jp", "持っていってください。使い終わったら戻すのだ。"),
        [FlawKind::Register]
    );
    assert_eq!(
        kinds("zh_cn", "你拿去用吧。您用完请放回原处。"),
        [FlawKind::Register]
    );
}

// --- putting right ----------------------------------------------------------

#[test]
fn korean_particles_follow_the_sound_before_them() {
    for (given, right) in [
        // After a consonant and after a vowel.
        ("검를 들어요", "검을 들어요"),
        ("열쇠을 찾아요", "열쇠를 찾아요"),
        ("나무은 단단해요", "나무는 단단해요"),
        ("등불와 열쇠", "등불과 열쇠"),
        // `로` follows a vowel and ㄹ.
        ("나무으로 만들어요", "나무로 만들어요"),
        ("물으로는 안 돼요", "물로는 안 돼요"),
        // Both forms where the word is known.
        ("검을(를) 주워요", "검을 주워요"),
        ("열쇠이(가) 없어요", "열쇠가 없어요"),
        ("물(으)로 가요", "물로 가요"),
        ("집(으)로 가요", "집으로 가요"),
        ("등불(이)나 횃불", "등불이나 횃불"),
        // Digits and letters as they are read.
        ("3를 눌러요", "3을 눌러요"),
        ("10와 20", "10과 20"),
        ("50%을 넘어요", "50%를 넘어요"),
        ("JEI을 열어요", "JEI를 열어요"),
        // Codes make no sound.
        ("&c잉걸불 핵&r를 넣어요", "&c잉걸불 핵&r을 넣어요"),
        ("$(item)열쇠$(0)을 챙겨요", "$(item)열쇠$(0)를 챙겨요"),
        // What the game fills in can end either way.
        ("%s를 얻었어요", "%s을(를) 얻었어요"),
        ("%1$s이 %2$s로 갔어요", "%1$s이(가) %2$s(으)로 갔어요"),
        ("%s%%을 채워요", "%s%%를 채워요"),
        // A word begins after any blank, whatever its size in bytes.
        ("두\u{a0}열쇠을 찾아요", "두\u{a0}열쇠를 찾아요"),
        ("나무\u{2028}열쇠을 찾아요", "나무\u{2028}열쇠를 찾아요"),
    ] {
        assert_eq!(tidy("ko_kr", "x", given), right);
        assert_eq!(tidy("ko_kr", "x", right), right, "stays as it is");
    }
}

#[test]
fn korean_words_that_only_look_like_particles_stay() {
    for text in [
        "마을로 가요",
        "가을에는 노을을 봐요",
        "집을 지을 거예요",
        "더 나은 도구",
        "모은 재료",
        "먹는 법과 있는 곳",
        "사과와 효과",
        "작가가 쓴 국가",
        "반응로 경로",
        "%s이(가) 있어요",
        "%s가지 방법",
        "JAR를 열어요",
        "Create을(를) 설치해요",
        "앞으로 가요",
    ] {
        assert_eq!(tidy("ko_kr", "x", text), text);
        assert!(
            found("ko_kr", "x", text, &[])
                .iter()
                .all(|(kind, _)| *kind != FlawKind::Grammar)
        );
    }
}

#[test]
fn the_original_in_brackets_goes_unless_the_source_has_brackets_too() {
    assert_eq!(
        tidy(
            "ko_kr",
            "Add an Ember Core.",
            "잉걸불 핵(Ember Core)을 넣어요."
        ),
        "잉걸불 핵을 넣어요."
    );
    assert_eq!(
        tidy(
            "ko_kr",
            "Add a core (Ember Core).",
            "핵(Ember Core)을 넣어요."
        ),
        "핵(Ember Core)을 넣어요."
    );
    assert_eq!(
        tidy("ko_kr", "See $(item)Ember$(0)", "$(item)잉걸불$(0) 참고"),
        "$(item)잉걸불$(0) 참고"
    );
    assert_eq!(
        tidy("de_de", "Add an Ember Core.", "Kern (Ember Core)"),
        "Kern (Ember Core)"
    );
}

#[test]
fn a_page_keeps_the_paragraphs_of_its_source() {
    let page = "Dear Mira,\n\nthe mill is lost.\nRun!\n";
    let right = "미라에게\n\n방앗간을 잃었다.\n도망쳐!\n";
    assert_eq!(
        tidy("ko_kr", page, "미라에게\n방앗간을 잃었다.\n\n도망쳐!"),
        right
    );
    assert_eq!(tidy("ko_kr", page, right), right);
    // With another number of them nobody can say which is which.
    let one = "미라에게 방앗간을 잃었다. 도망쳐!";
    assert_eq!(tidy("ko_kr", page, one), one);
}

#[test]
fn how_a_text_talks_shows_at_the_end_of_its_sentences() {
    for (locale, text, polite) in [
        ("ko_kr", "&6등불&r을 켜세요!", Some(true)),
        ("ko_kr", "둑이 버팁니다.", Some(true)),
        ("ko_kr", "곡식이 말랐다.", Some(false)),
        ("ko_kr", "한번 튕겨 봐!", Some(false)),
        // A name, and one way first and then the other.
        ("ko_kr", "판다", None),
        ("ko_kr", "말랐다. 켜세요!", None),
        ("ja_jp", "灯りをつけてください。", Some(true)),
        ("ja_jp", "灯りは消えていた。", None),
        ("en_us", "Light it!", None),
    ] {
        assert_eq!(super::is_polite(locale, text), polite, "{text}");
    }
}

#[test]
fn chinese_and_japanese_take_full_width_punctuation() {
    assert_eq!(
        tidy("zh_cn", "Wait, stop! Now?", "等等,停下! 现在?"),
        "等等，停下！现在？"
    );
    assert_eq!(tidy("ja_jp", "Name: ", "名前: "), "名前： ");
    assert_eq!(
        tidy("zh_cn", "Wait... 1.5x, ok", "等等... 1.5倍, ok"),
        "等等... 1.5倍，ok"
    );
    assert_eq!(tidy("zh_cn", "%s%% more, %s", "多%s%%, %s"), "多%s%%, %s");
    // A mark that begins a file name or a command is part of it.
    assert_eq!(
        tidy(
            "zh_cn",
            "Add the .jar, type !help.",
            "放入.jar文件,输入!help。"
        ),
        "放入.jar文件，输入!help。"
    );
    assert_eq!(tidy("ko_kr", "One two", "하나  둘"), "하나 둘");
    // A sentence keeps its full stop; a task has none, whatever its source.
    assert_eq!(
        tidy("ko_kr", "Drops from ghosts. ", "유령이 떨어뜨립니다 "),
        "유령이 떨어뜨립니다. "
    );
    assert_eq!(tidy("ko_kr", "Go home.", "집으로 가기"), "집으로 가기");
    assert_eq!(tidy("ko_kr", "Wait...", "기다리세요"), "기다리세요");
    assert_eq!(tidy("ko_kr", "One  two", "하나  둘"), "하나  둘");
}

#[test]
fn a_text_without_words_to_translate_is_known() {
    let kept = [
        rule("Lantern Bay", "Lantern Bay"),
        rule("MiraDev", "MiraDev"),
        rule("Ember", "잉걸불"),
    ];
    for text in [
        "F102-O",
        "C",
        "3 / 8",
        "> miradev.com",
        "> youtube.com/@MiraDev",
        "&6Lantern Bay",
        "⌆⌅ MiraDev",
        "/trigger start",
    ] {
        assert!(stays(text, &kept), "{text}");
    }
    for text in [
        "Ember",
        "row 3",
        "Visit miradev.com",
        "Lantern Bays",
        "EXIT",
        "Room C",
    ] {
        assert!(!stays(text, &kept), "{text}");
    }
}

// --- the same twice ---------------------------------------------------------

#[test]
fn the_same_name_translated_two_ways_is_found_and_other_things_are_not() {
    let line = |key, source, translated| Line {
        key,
        source,
        translated,
    };
    let rows = [
        line("item.a.cage", "Cursed Cage", "저주받은 우리"),
        line("block.a.cage", "Cursed Cage", "저주받은 우리"),
        line("item.b.cage", "Cursed Cage", "저주받은 새장"),
        // Another kind of thing, and a label that depends on its place.
        line("effect.a.cage", "Cursed Cage", "저주의 감옥"),
        line("gui.a.close", "Close", "닫기"),
        line("gui.a.near", "Close", "가까움"),
        line("quest.1", "Bring it back to me.", "나에게 가져와요."),
        line("quest.2", "Bring it back to me.", "내게 돌려줘요."),
    ];
    let expected = |about: &str| Flaw {
        kind: FlawKind::Uneven,
        about: about.to_owned(),
    };
    assert_eq!(
        uneven("ko_kr", false, rows),
        [
            (2, expected("저주받은 우리")),
            (7, expected("나에게 가져와요."))
        ]
    );
    // The scenes of a map give the same words other meanings, but not to one
    // row of a series.
    assert!(uneven("ko_kr", true, rows).is_empty());
    let series = [
        line("sign.1", "Row 1", "1열"),
        line("sign.2", "Row 2", "2열"),
        line("sign.3", "Row 3", "3번 줄"),
        line("sign.4", "§cRow 4", "§c4열"),
        line("sign.5", "Level 2: 40 %", "2단계: 40 %"),
        line("sign.6", "Level 3: 55 %", "레벨 3: 55 %"),
        line("sign.7", "F-101", "F-101"),
        line("sign.8", "F-102", "F-102"),
        line("say.1", "Gate 1 opened.", "문 1이 열렸어요."),
        line("say.2", "Gate 2 opened.", "문 2가 열렸어요."),
        line("say.3", "Gate 3 opened.", "문 3을 열었어요."),
        line("say.4", "Gate 4 opened.", "문 4를 열었어요."),
    ];
    let found = [
        (2, expected("3열")),
        (5, expected("3단계: 55 %")),
        (10, expected("문 3이 열렸어요.")),
        (11, expected("문 4가 열렸어요.")),
    ];
    assert_eq!(uneven("ko_kr", true, series), found);
    // `1 дом`, `2 дома`, `5 домов`.
    assert!(uneven("ru_ru", true, series).is_empty());
}

#[test]
fn the_games_words_are_names_only_where_they_are_written_as_names() {
    let vanilla = |source: &str| TermRule::new(source, "", TermOrigin::Vanilla);
    let of = |text: &str, source: &str| mention("en_us", text, &vanilla(source));
    assert_eq!(
        of("It needs Mending to last", "Mending"),
        Some(Mention::Likely)
    );
    assert_eq!(
        of("We are mending the roof", "Mending"),
        Some(Mention::Loose)
    );
    assert_eq!(
        of("Go through the Drowned Gate", "Drowned"),
        Some(Mention::Part)
    );
    // Who speaks is a name wherever the line begins.
    let guide = TermRule::new("Guide", "안내인", TermOrigin::Extracted);
    assert_eq!(
        mention("en_us", "[Guide]: Come in!", &guide),
        Some(Mention::Firm)
    );
}

#[test]
fn a_word_that_only_looks_like_a_wrong_particle_is_left_alone() {
    let pair = LangPair::new("en_us", "ko_kr");
    let tidy = |text: &str| tidied(&pair, "", text.to_owned());
    assert_eq!(tidy("내 몰래 블록을 부습니다"), "나 몰래 블록을 부숩니다");
    for text in [
        "수은 유출",
        "하은 님",
        "바닷가 마을",
        "가을을 지나",
        "아말감과 액체수은",
    ] {
        assert_eq!(tidy(text), text);
    }
    assert_eq!(
        tidy("망치을 들고 열쇠은 두세요"),
        "망치를 들고 열쇠는 두세요"
    );
}

#[test]
fn values_in_the_wrong_place_are_seen() {
    let turned = |source: &str, translated: &str| {
        let found = found("ko_kr", source, translated, &[]);
        found.iter().any(|(kind, _)| *kind == FlawKind::Value)
    };
    assert!(turned("Page %s of %s", "페이지 %s 중 %s"));
    assert!(turned(
        "Showing %d of %d recipes",
        "제작법 %d개 중 %d개 표시"
    ));
    assert!(turned("%s out of %s players", "%s명 중 %s명"));
    assert!(turned("Kicked %s from %s!", "%s에서 %s님을 추방했습니다!"));
    assert!(turned(
        "Removed enchantment %s from %s's item",
        "%s의 아이템에서 마법 부여 %s을(를) 삭제했습니다"
    ));
    assert!(turned(
        "%s was executed by %s using %s",
        "%s이(가) %s을(를) 사용하여 %s에 의해 처형당했습니다"
    ));
    assert!(turned(
        "The %s of %s is now %s.",
        "%s의 %s이(가) 이제 %s입니다."
    ));
    assert!(!turned("Page %s of %s", "%2$s쪽 중 %1$s쪽"));
    assert!(!turned("Moved from %s to %s", "%s에서 %s(으)로 옮겼습니다"));
    assert!(!turned(
        "%s was slain by %s",
        "%s이(가) %s에게 살해당했습니다"
    ));
    assert!(!turned("%s's team of %s", "%s의 팀: %s"));
    assert!(turned("%1$d of %2$d Channels", "%1$d의 %2$d 채널"));
    assert!(!turned(
        "%1$s was slain by %2$s's %3$s",
        "%1$s은(는) %2$s의 %3$s에 의해 죽었습니다"
    ));
    assert!(!turned(
        "%1$s was poisoned by %2$s using %3$s",
        "%2$s이(가) %3$s을(를) 사용해 %1$s에게 독을 퍼뜨렸습니다"
    ));
    assert!(!turned("Page %s of %s", "%s / %s쪽"));
    assert!(turned("%s, one of %s", "%s 중 하나인 %s"));
    assert!(!turned("%s, one of %s", "%s: %s 중 하나"));
    assert!(!turned("Sword of %s", "%s의 검"));
}
