use super::*;

fn tokens_by_literal(protected: &ProtectedText) -> Vec<(&str, &str)> {
    let mut pairs: Vec<(usize, &str, &str)> = protected
        .placeholders
        .iter()
        .map(|p| (p.position, p.original.as_str(), p.token.as_str()))
        .collect();
    pairs.sort();
    pairs.into_iter().map(|(_, o, t)| (o, t)).collect()
}

fn token_of<'a>(protected: &'a ProtectedText, literal: &str) -> &'a str {
    &protected
        .placeholders
        .iter()
        .find(|p| p.original == literal)
        .unwrap_or_else(|| panic!("{literal} protected"))
        .token
}

fn collapsed(token: &str, literal: &str, occurrences: usize) -> Option<CollapsedArg> {
    Some(CollapsedArg {
        token: token.to_owned(),
        literal: literal.to_owned(),
        occurrences,
    })
}

// --- the {{KIND}} roundtrip ------------------------------------------------

#[test]
fn protect_covers_all_token_kinds() {
    let protected = protect(r"§6Hello §b%s§6! Use %1$s and {player} plus <b>bold</b>\n done");
    for literal in ["§", "%s", "{player}", "<b>", r"\n"] {
        assert!(!protected.protected.contains(literal), "{literal} left");
    }
    assert!(protected.placeholders.len() >= 7);
}

#[test]
fn roundtrip_restores_original() {
    let protected = protect("§aTip:§r Press %s to open the §bQuest Book§r!");
    let translated = protected
        .protected
        .replace("Press", "누르세요")
        .replace("to open the", "열려면");
    let restored = protected.restore(&translated).unwrap();
    for literal in ["§a", "§r", "%s", "§b"] {
        assert!(restored.contains(literal));
    }
    assert!(!TOKEN_RE.is_match(&restored));
}

#[test]
fn missing_token_raises() {
    let protected = protect("Durability: %s / %s");
    let broken = protected
        .protected
        .replace(&protected.placeholders[0].token, "");
    assert!(protected.restore(&broken).is_err());
}

#[test]
fn leftover_unknown_token_raises() {
    let protected = protect("Level %s");
    assert!(
        protected
            .restore(&format!("{} {{{{PH99}}}}", protected.protected))
            .is_err()
    );
}

#[test]
fn error_names_the_original_text() {
    let error = protect("Level %s").restore("레벨").unwrap_err();
    assert_eq!(
        error.to_string(),
        "Placeholder validation failed for original text: 'Level %s'"
    );
}

#[test]
fn placeholder_only_detection() {
    assert!(protect("§a%s§r").is_only_placeholders());
    assert!(!protect("§aHello§r").is_only_placeholders());
    assert!(!protect("plain").is_only_placeholders());
}

#[test]
fn token_kinds_are_semantic() {
    let text = r"§aHello§r %s and &6gold&r {player} <b>\n";
    let protected = protect(text);
    for (literal, kind) in [
        ("§a", "{{COLOR"),
        ("§r", "{{RESET"),
        ("&6", "{{COLOR"),
        ("&r", "{{RESET"),
        ("%s", "{{ARG"),
        ("{player}", "{{VAR"),
        ("<b>", "{{TAG"),
        (r"\n", "{{BR"),
    ] {
        assert!(token_of(&protected, literal).starts_with(kind), "{literal}");
    }
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn identical_literals_share_one_bare_token() {
    let text = r"§6Gold§r %s / %s\n§6More§r";
    let protected = protect(text);
    assert_eq!(token_of(&protected, "§6"), "{{COLOR}}");
    assert_eq!(token_of(&protected, "§r"), "{{RESET}}");
    assert_eq!(token_of(&protected, "%s"), "{{ARG}}");
    assert_eq!(token_of(&protected, r"\n"), "{{BR}}");
    assert_eq!(
        protected.protected,
        "{{COLOR}}Gold{{RESET}} {{ARG}} / {{ARG}}{{BR}}{{COLOR}}More{{RESET}}"
    );
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn distinct_literals_get_numbered_by_literal() {
    let protected = protect("§6a§r §ab§r §6c");
    assert_eq!(
        tokens_by_literal(&protected),
        [
            ("§6", "{{COLOR1}}"),
            ("§r", "{{RESET}}"),
            ("§a", "{{COLOR2}}"),
            ("§r", "{{RESET}}"),
            ("§6", "{{COLOR1}}"),
        ]
    );
    assert_eq!(
        protected.restore(&protected.protected).unwrap(),
        "§6a§r §ab§r §6c"
    );
}

#[test]
fn positions_count_scalar_values_not_bytes() {
    let protected = protect("🍂 §a가 %s");
    let positions: Vec<usize> = protected.placeholders.iter().map(|p| p.position).collect();
    assert_eq!(positions, [6, 2]);
}

#[test]
fn reordered_tokens_restore_correct_literals() {
    let protected = protect("§6Gold§r and §aGreen§r");
    let reordered = "{{COLOR2}}초록{{RESET}} 그리고 {{COLOR1}}금색{{RESET}}";
    assert_eq!(
        protected.restore(reordered).unwrap(),
        "§a초록§r 그리고 §6금색§r"
    );
}

#[test]
fn partial_count_loss_raises() {
    let protected = protect("Durability: %s / %s");
    assert_eq!(protected.protected.matches("{{ARG}}").count(), 2);
    assert!(protected.restore("내구도: {{ARG}}").is_err());
}

#[test]
fn surplus_known_token_raises() {
    assert!(protect("Level %s").restore("레벨 {{ARG}} {{ARG}}").is_err());
}

#[test]
fn bracketed_prose_with_format_arg_roundtrips() {
    let text = "<Error occurred, plz report to %s>";
    let protected = protect(text);
    assert_eq!(
        protected.protected,
        "<Error occurred, plz report to {{ARG}}>"
    );
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn real_tags_still_protected() {
    let text = "<b>bold</b> and <color=red>red";
    let protected = protect(text);
    let mut tokens: Vec<&str> = protected
        .placeholders
        .iter()
        .map(|p| p.token.as_str())
        .collect();
    tokens.sort();
    assert_eq!(tokens, ["{{TAG1}}", "{{TAG2}}", "{{TAG3}}"]);
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

/// `<unnamed>` is what an empty field shows.
#[test]
fn a_word_in_brackets_that_formats_nothing_is_text() {
    for text in [
        "<unnamed>",
        " <none> ",
        "<무명>",
        "<이름 없음>",
        "対象: <未設定>",
        "Цель: <нет>",
    ] {
        assert!(protect(text).placeholders.is_empty(), "{text}");
    }
    for text in ["<br>", "<red>", "<gold>Name", "<item:sword>", "</gold>"] {
        assert_eq!(protect(text).placeholders.len(), 1, "{text}");
    }
}

#[test]
fn overlapping_matches_keep_earlier_pattern() {
    let protected = protect("<%s>");
    assert_eq!(protected.protected, "<{{ARG}}>");
    assert_eq!(protected.restore(&protected.protected).unwrap(), "<%s>");
}

#[test]
fn attribute_tags_with_spaces_stay_protected() {
    let text = "<font color=\"red\">hot</font> <a href='https://moru.gg'>link</a><br />";
    let protected = protect(text);
    let mut tags: Vec<&str> = protected
        .placeholders
        .iter()
        .filter(|p| p.kind == Kind::Tag)
        .map(|p| p.original.as_str())
        .collect();
    tags.sort();
    assert_eq!(
        tags,
        [
            "</a>",
            "</font>",
            "<a href='https://moru.gg'>",
            "<br />",
            "<font color=\"red\">"
        ]
    );
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn valueless_words_after_tag_name_read_as_prose() {
    assert!(
        protect("<Error occurred plz report>")
            .placeholders
            .is_empty()
    );
}

// --- values as a model sees them ----------------------------------------------

fn sent_and_back(source: &str, sent: &str, answer: &str, restored: &str) {
    let shielded = shield(source);
    assert_eq!(shielded.protected, sent);
    assert_eq!(shielded.restore(answer).as_deref(), Ok(restored));
    assert!(has_same_codes(source, restored, false), "{restored}");
    // Read over later, it looks as the model wrote it.
    assert_eq!(shielded.told(restored), answer);
}

#[test]
fn values_in_another_order_say_which_they_are() {
    sent_and_back(
        "Page %s of %s",
        "Page {{ARG1}} of {{ARG2}}",
        "{{ARG2}}쪽 중 {{ARG1}}쪽",
        "%2$s쪽 중 %1$s쪽",
    );
    sent_and_back(
        "Page %s of %s",
        "Page {{ARG1}} of {{ARG2}}",
        "{{ARG1}} / {{ARG2}}쪽",
        "%s / %s쪽",
    );
    sent_and_back(
        "Last modified %d day ago by %s",
        "Last modified {{ARG1}} day ago by {{ARG2}}",
        "{{ARG2}}이(가) {{ARG1}}일 전에 고침",
        "%2$s이(가) %1$d일 전에 고침",
    );
    sent_and_back(
        "Heals %.1f of %,d (%s%%)",
        "Heals {{ARG1}} of {{ARG2}} ({{ARG3}}%)",
        "{{ARG2}} 중 {{ARG1}} 회복({{ARG3}}%)",
        "%2$,d 중 %1$.1f 회복(%3$s%%)",
    );
    // One value alone, one the text numbers itself, and one it shows twice.
    sent_and_back("Level %s", "Level {{ARG}}", "레벨 {{ARG}}", "레벨 %s");
    sent_and_back(
        "%1$s trusts %2$s, and %1$s knows",
        "{{ARG1}} trusts {{ARG2}}, and {{ARG1}} knows",
        "{{ARG2}}을(를) 믿는 {{ARG1}}, {{ARG1}}도 알아요",
        "%2$s을(를) 믿는 %1$s, %1$s도 알아요",
    );
}

#[test]
fn each_line_counts_its_own_values() {
    let lines = ["Took %s from %s", "Gave %s"];
    let shielded = crate::lines::shield(&lines);
    assert_eq!(
        shielded.protected,
        "Took {{ARG1}} from {{ARG2}}\nGave {{ARG3}}"
    );
    let answer = "{{ARG2}}에게서 {{ARG1}} 받음\n{{ARG3}} 줌";
    let restored = shielded.restore(answer).unwrap();
    assert_eq!(restored, "%2$s에게서 %1$s 받음\n%s 줌");
    assert!(has_same_codes(&lines.join("\n"), &restored, true));
    assert_eq!(shielded.told(&restored), answer);
}

#[test]
fn values_turned_round_without_numbers_are_seen() {
    let source = "Last modified %d day ago by %s";
    let turned = "%s이(가) %d일 전에 고침";
    assert!(!has_same_codes(source, turned, false));
    assert_eq!(unreadable_format(source, turned), Some("%d"));
    assert_eq!(
        shield(source).told(turned),
        "%s이(가) %d일 전에 고침",
        "neither value is the one that stands there"
    );
    assert_eq!(unreadable_format(source, "%2$s이(가) %1$d일 전"), None);
    // "10%,d" is prose, and a hundred percent of a word too.
    assert_eq!(shield("+10%,decreases").protected, "+10%,decreases");
}

/// "Adding " is all a mod's code has of "Adding <item>", so a translation that
/// says where the item goes says it on the screen.
#[test]
fn a_value_of_the_translations_own_is_seen() {
    assert_eq!(added_value("Adding ", "%s을(를) 추가합니다 "), Some("%s"));
    assert_eq!(added_value("%s of ", "%2$s의 %1$s"), Some("%1$s"));
    assert_eq!(added_value("%s of %s", "%2$s의 %1$s"), None);
    assert_eq!(added_value("50% more", "50% 더"), None);
}

/// Codes as a model sees them in a translation that is there already.
#[test]
fn a_translation_is_told_in_the_tokens_of_its_source() {
    let told = |source: &str, text: &str| shield(source).told(text);
    assert_eq!(
        told("Bring an §6Ember Core§r, %s!", "§6불씨 코어§r, %s!"),
        "{{COLOR}}불씨 코어{{RESET}}, {{ARG}}!"
    );
    // In another order, and with a colour of its own.
    assert_eq!(
        told("§6Core§r of §cEmber", "§c불씨§r의 §6핵§l"),
        "{{COLOR2}}불씨{{RESET}}의 {{COLOR1}}핵§l"
    );
    // An answer nobody could use has them already.
    assert_eq!(told("%s logs", "{{ARG}} {{ARG}}"), "{{ARG}} {{ARG}}");
    assert_eq!(told("plain", "그냥"), "그냥");
}

// --- collapsed positional arguments ------------------------------------------

#[test]
fn repeated_positional_arg_is_reported_as_collapsed() {
    let protected = protect("Added %s to %s for %s (now %s)");
    assert_eq!(
        protected.protected,
        "Added {{ARG}} to {{ARG}} for {{ARG}} (now {{ARG}})"
    );
    assert_eq!(
        protected.collapsed_positional_arg(),
        collapsed("{{ARG}}", "%s", 4)
    );
}

#[test]
fn per_occurrence_numbering_resolves_to_indexed_literals() {
    let protected = protect("Added %s to %s for %s (now %s)");
    let reordered = "{{ARG3}}의 {{ARG2}}에 {{ARG1}}을(를) 더했습니다 (이제 {{ARG4}}입니다)";
    assert_eq!(
        protected.restore(reordered).unwrap(),
        "%3$s의 %2$s에 %1$s을(를) 더했습니다 (이제 %4$s입니다)"
    );
}

#[test]
fn collapsed_arg_resolution_keeps_other_kinds_intact() {
    let protected = protect("§6Gold§r %s / %s");
    assert_eq!(
        protected
            .restore("{{COLOR}}금{{RESET}} {{ARG2}} / {{ARG1}}")
            .unwrap(),
        "§6금§r %2$s / %1$s"
    );
}

#[test]
fn bare_shared_tokens_still_restore_unnumbered() {
    let text = "Added %s to %s for %s (now %s)";
    let protected = protect(text);
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn single_positional_arg_is_not_collapsed() {
    let protected = protect("Level %s");
    assert_eq!(protected.collapsed_positional_arg(), None);
    assert!(protected.restore("레벨 {{ARG1}}").is_err());
}

#[test]
fn indexed_source_args_are_never_collapsed() {
    let protected = protect("%1$s was slain by %2$s");
    assert_eq!(protected.collapsed_positional_arg(), None);
    assert!(
        protected
            .restore("{{ARG1}}이(가) {{ARG3}}에게 죽었습니다")
            .is_err()
    );
}

#[test]
fn repeated_indexed_arg_is_not_collapsed() {
    assert_eq!(protect("%1$s trusts %1$s").collapsed_positional_arg(), None);
}

#[test]
fn mixed_bare_and_numbered_arg_forms_still_raise() {
    let protected = protect("Added %s to %s for %s (now %s)");
    assert!(
        protected
            .restore("{{ARG}}의 {{ARG2}}에 {{ARG3}} {{ARG4}}")
            .is_err()
    );
}

#[test]
fn incomplete_occurrence_numbering_still_raises() {
    let protected = protect("Added %s to %s for %s (now %s)");
    assert!(protected.restore("{{ARG1}}의 {{ARG2}}").is_err());
}

#[test]
fn duplicated_occurrence_number_still_raises() {
    assert!(
        protect("Durability: %s / %s")
            .restore("내구도: {{ARG1}} / {{ARG1}}")
            .is_err()
    );
}

#[test]
fn percent_literal_is_not_a_positional_argument() {
    assert_eq!(protect("100%% of 100%%").collapsed_positional_arg(), None);
}

#[test]
fn digits_of_any_script_count() {
    // "%١$s" is an indexed specifier and "{{ARG١}}" is token-shaped.
    assert_eq!(protect("%\u{661}$s").placeholders[0].original, "%\u{661}$s");
    assert!(protect("%s").restore("{{ARG}} {{ARG\u{661}}}").is_err());
}

// --- Patchouli macros ----------------------------------------------------------

const REAL_PAGE: &str = "$(l)Stats$()$(li):coin: 80$(li)🍂 §4Autumn§r$(li)Yield: 1\
$(li)Grow stages: 8$(br2)$(l)Notes$()$(li)See: \
$(l:trees/pams/pawpaw)Pawpaw Tree$(/l)";

#[test]
fn macro_text_roundtrips_byte_identical() {
    for text in [
        "$()",
        "$(li)",
        "$(l)",
        "$(br)",
        "$(br2)",
        "$(/l)",
        "$(0)",
        "$(p)",
        "$(o)",
        "$(bold)",
        "$(clear)",
        "$(item)Enchanting Table$()",
        "$(thing)Prismatic Shard$()",
        "See: $(l:trees/pams/pawpaw)Pawpaw Tree$(/l)",
        "See: $(l:buildinggadgets2:copypaste)Copy Paste$(/l)",
        "Press $(k:inventory) to open your inventory.",
        "$(#b0b)purple$() and $(#490)green$()",
        "$(t:Hover me)tooltip$(/t)",
        "$(li2)nested bullet",
        "Hello $(playername)!",
        "$(c:/give @s stone)run$(/c)",
        REAL_PAGE,
    ] {
        let protected = protect(text);
        assert!(!protected.protected.contains("$("), "{text}");
        assert_eq!(protected.restore(&protected.protected).unwrap(), text);
    }
}

#[test]
fn a_real_page_survives_a_translation() {
    let protected = protect(REAL_PAGE);
    assert_eq!(
        protected.protected,
        "{{COLOR1}}Stats{{RESET1}}{{BR1}}:coin: 80{{BR1}}🍂 {{COLOR2}}Autumn\
{{RESET2}}{{BR1}}Yield: 1{{BR1}}Grow stages: 8{{BR2}}{{COLOR1}}Notes\
{{RESET1}}{{BR1}}See: {{TAG1}}Pawpaw Tree{{TAG2}}"
    );
    let translated = protected
        .protected
        .replace("Stats", "능력치")
        .replace("Notes", "참고")
        .replace("Yield", "수확량")
        .replace("Grow stages", "성장 단계")
        .replace("See:", "참조:")
        .replace("Pawpaw Tree", "포포나무")
        .replace("Autumn", "가을");
    let restored = protected.restore(&translated).unwrap();
    assert_eq!(
        restored,
        "$(l)능력치$()$(li):coin: 80$(li)🍂 §4가을§r$(li)수확량: 1\
$(li)성장 단계: 8$(br2)$(l)참고$()$(li)참조: \
$(l:trees/pams/pawpaw)포포나무$(/l)"
    );
    assert!(!TOKEN_RE.is_match(&restored));
}

#[test]
fn a_dropped_macro_fails_the_roundtrip() {
    let protected = protect("$(li)First$(li)Second");
    assert_eq!(protected.protected.matches("{{BR}}").count(), 2);
    assert!(protected.restore("첫째{{BR}}둘째").is_err());
}

#[test]
fn macro_only_text_is_placeholder_only() {
    assert!(protect("$(br2)$(li)").is_only_placeholders());
    assert!(!protect("$(li)Yield: 1").is_only_placeholders());
}

#[test]
fn macro_kinds_reuse_the_documented_vocabulary() {
    for (macro_, kind) in [
        ("$(br)", "BR"),
        ("$(br2)", "BR"),
        ("$(2br)", "BR"),
        ("$(p)", "BR"),
        ("$(li)", "BR"),
        ("$(li2)", "BR"),
        ("$()", "RESET"),
        ("$(reset)", "RESET"),
        ("$(clear)", "RESET"),
        ("$(nocolor)", "RESET"),
        ("$(l:entry/path)", "TAG"),
        ("$(/l)", "TAG"),
        ("$(t:Hover me)", "TAG"),
        ("$(/t)", "TAG"),
        ("$(c:/give @s stone)", "TAG"),
        ("$(/c)", "TAG"),
        ("$(k:inventory)", "VAR"),
        ("$(playername)", "VAR"),
        ("$(l)", "COLOR"),
        ("$(o)", "COLOR"),
        ("$(m)", "COLOR"),
        ("$(n)", "COLOR"),
        ("$(k)", "COLOR"),
        ("$(bold)", "COLOR"),
        ("$(italics)", "COLOR"),
        ("$(0)", "COLOR"),
        ("$(f)", "COLOR"),
        ("$(#b0b)", "COLOR"),
        ("$(#ff0000)", "COLOR"),
        ("$(item)", "COLOR"),
        ("$(thing)", "COLOR"),
    ] {
        let protected = protect(&format!("x{macro_}y"));
        assert_eq!(protected.placeholders.len(), 1, "{macro_}");
        assert_eq!(
            protected.placeholders[0].token,
            format!("{{{{{kind}}}}}"),
            "{macro_}"
        );
    }
}

#[test]
fn bold_l_and_link_l_are_told_apart() {
    let text = "$(l)Bold$() $(l:page)Link$(/l)";
    let protected = protect(text);
    assert_eq!(token_of(&protected, "$(l)"), "{{COLOR}}");
    assert_eq!(token_of(&protected, "$(l:page)"), "{{TAG1}}");
    assert_eq!(token_of(&protected, "$(/l)"), "{{TAG2}}");
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn repeated_identical_macros_share_one_bare_token() {
    assert_eq!(
        protect("$(li)a$(li)b$(li)c").protected,
        "{{BR}}a{{BR}}b{{BR}}c"
    );
}

#[test]
fn a_macro_is_atomic_and_wins_over_nested_matches() {
    let text = "$(t:Press %s now)Go$(/t)";
    let protected = protect(text);
    let literals: Vec<&str> = protected
        .placeholders
        .iter()
        .map(|p| p.original.as_str())
        .collect();
    assert!(literals.contains(&"$(t:Press %s now)"));
    assert!(!literals.contains(&"%s"));
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn a_bare_dollar_is_not_a_macro() {
    assert!(protect("Costs $5 per trade").placeholders.is_empty());
    assert!(protect("100$ reward").placeholders.is_empty());
}

/// PneumaticCraft writes every guidebook reset as `/$`.
const FILTER_PAGE: &str = "$(li)$(#800)@drone/$ matches $(l:tools/drone)Drones/$$(li)$(#800)'MineMaarten'/$ (or $(#800)\"Minemaarten\"/$) matches an entity named 'MineMaarten'";
const SIGN_PAGE: &str = "$(li)$(item)Aphorism Tiles/$ can be edited in-place by $(thing)right-clicking/$ with an empty hand ($(l:https://minecraft.gamepedia.com/Formatting_codes)standard Minecraft codes/$).";

#[test]
fn a_guidebook_reset_is_one_token() {
    let protected = protect(FILTER_PAGE);
    assert_eq!(
        protected.protected,
        "{{BR}}{{COLOR}}@drone{{RESET}} matches {{TAG}}Drones{{RESET}}{{BR}}{{COLOR}}'MineMaarten'{{RESET}} (or {{COLOR}}\"Minemaarten\"{{RESET}}) matches an entity named 'MineMaarten'"
    );
    assert_eq!(
        protected.restore(&protected.protected).unwrap(),
        FILTER_PAGE
    );
    // The path in a link is part of its macro.
    let link = "$(l:https://moru.gg/$x)moru/$";
    assert_eq!(protect(link).protected, "{{TAG}}moru{{RESET}}");
}

#[test]
fn prices_outside_a_guidebook_are_prose() {
    assert!(protect("Costs $5/$10 a day").placeholders.is_empty());
    assert!(!has_placeholder("Costs $5/$10 a day"));
    assert!(count_placeholders("Costs $5/$10 a day").is_empty());
}

#[test]
fn resets_a_model_broke_are_put_back() {
    for (source, broken, repaired) in [
        // Brackets glued to a reset get their space back.
        (
            FILTER_PAGE,
            "$(li)$(#800)@drone/$은 $(l:tools/drone)드론/$과 일치해요$(li)$(#800)'MineMaarten'/$(또는 $(#800)\"Minemaarten\"/$)는 이름이 'MineMaarten'인 엔티티와 일치해요",
            "$(li)$(#800)@drone/$은 $(l:tools/drone)드론/$과 일치해요$(li)$(#800)'MineMaarten'/$ (또는 $(#800)\"Minemaarten\"/$)는 이름이 'MineMaarten'인 엔티티와 일치해요",
        ),
        // A lone `$` regains its slash.
        (
            SIGN_PAGE,
            "$(li)$(item)격언 타일$은 빈손으로 $(thing)우클릭/$해서 편집할 수 있어요 ($(l:https://minecraft.gamepedia.com/Formatting_codes)마인크래프트 기본 코드/$).",
            "$(li)$(item)격언 타일/$은 빈손으로 $(thing)우클릭/$해서 편집할 수 있어요 ($(l:https://minecraft.gamepedia.com/Formatting_codes)마인크래프트 기본 코드/$).",
        ),
        // Both at once: the slash and the space are gone.
        (
            "$(#800)'MineMaarten'/$ (or $(#800)\"Minemaarten\"/$)",
            "$(#800)'MineMaarten'$(또는 $(#800)\"Minemaarten\"$)",
            "$(#800)'MineMaarten'/$ (또는 $(#800)\"Minemaarten\"/$)",
        ),
        // The next macro lost its own `$` to the reset before it.
        (
            "$(item)Drones/$$(li)Fly",
            "$(item)드론/$(li)날기",
            "$(item)드론/$$(li)날기",
        ),
        // `$()` is what `/$` stands for.
        (
            "$(item)Drones/$ fly",
            "$(item)드론$()은 날아요",
            "$(item)드론/$은 날아요",
        ),
    ] {
        assert_eq!(repair(source, broken), repaired);
        assert_eq!(repair(source, repaired), repaired);
        assert_eq!(
            protect(&repair(source, broken)).placeholders.len(),
            protect(source).placeholders.len()
        );
    }
}

#[test]
fn a_translation_with_more_than_one_reading_is_left_alone() {
    for (source, target) in [
        // Nothing marks where the reset was.
        ("$(item)Drones/$ fly", "$(item)드론은 날아요"),
        // One reset lost, two signs that could be it.
        ("$(item)Drones/$ fly", "$(item)드론$은 $날아요"),
        // The source has a price, so the lone `$` may be the price.
        ("$(item)Drones/$ cost $5", "$(item)드론은 $5예요"),
        // Another macro is gone too.
        ("$(item)Drones/$ $(br)fly", "$(item)드론$은 날아요"),
        // The source itself glues brackets to a reset.
        ("$(item)Drones/$(all) fly", "$(item)드론/$(모두) 날아요"),
        ("Costs $5/$10", "$5/$(10)"),
        ("Plain text", "$ 그대로"),
    ] {
        assert!(
            matches!(repair(source, target), Cow::Borrowed(text) if text == target),
            "{target}"
        );
    }
}

#[test]
fn percent_signs_before_other_letters_are_prose() {
    // Korean percentage points and a German adjective.
    assert!(protect("0.2%p 늘어요").placeholders.is_empty());
    assert!(protect("Eine 25%ige Chance").placeholders.is_empty());
    assert_eq!(protect("%d%%p").protected, "{{ARG1}}{{ARG2}}p");
}

#[test]
fn an_unterminated_macro_is_left_as_prose() {
    assert!(protect("$(l unterminated").placeholders.is_empty());
}

#[test]
fn collapsed_positional_args_still_resolve_next_to_macros() {
    let protected = protect("$(li)Added %s to %s for %s (now %s)");
    assert_eq!(
        protected.protected,
        "{{BR}}Added {{ARG}} to {{ARG}} for {{ARG}} (now {{ARG}})"
    );
    assert_eq!(
        protected.collapsed_positional_arg(),
        collapsed("{{ARG}}", "%s", 4)
    );
    let reordered = "{{BR}}{{ARG3}}의 {{ARG2}}에 {{ARG1}}을(를) 더했습니다 (이제 {{ARG4}}입니다)";
    assert_eq!(
        protected.restore(reordered).unwrap(),
        "$(li)%3$s의 %2$s에 %1$s을(를) 더했습니다 (이제 %4$s입니다)"
    );
}

#[test]
fn bare_shared_args_still_restore_unnumbered_next_to_macros() {
    let text = "$(li)Durability: %s / %s$(br)";
    let protected = protect(text);
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
}

#[test]
fn a_macro_does_not_become_a_positional_arg() {
    assert_eq!(protect("$(li)a$(li)b").collapsed_positional_arg(), None);
}

#[test]
fn count_placeholders_counts_each_pattern_independently() {
    // The macro and the nested %s both count: no overlap removal here.
    let counts = count_placeholders("$(t:Press %s now)Go$(/t)");
    assert_eq!(
        counts,
        [(Pattern::PatchouliMacro, 2), (Pattern::JavaFormat, 1)]
    );
}

// --- what a model and a reader see -------------------------------------------

#[test]
fn a_title_coloured_letter_by_letter_goes_out_bare_and_comes_back_coloured() {
    let source = "&#3AADE4T&#46B8E9h&#52C3EEe &#5ECEF3A&#6AD9F8s&#76E4FDh&r";
    let text = shield(source);
    assert_eq!(text.protected, "The Ash");
    assert!(text.placeholders.is_empty());
    // Every code is still there, in order, over the letters there are.
    assert_eq!(
        text.restore("재의 땅").unwrap(),
        "&#3AADE4재&#52C3EE의 &#6AD9F8땅&r"
    );
    assert_eq!(
        text.restore("Das Aschenland").unwrap(),
        "&#3AADE4Das &#46B8E9As&#52C3EEch&#5ECEF3en&#6AD9F8la&#76E4FDnd&r"
    );
    assert!(text.restore("{{COLOR}}재").is_err());
    assert!(text.restore(" ").is_err());
    // Coloured words are not letters.
    for source in [
        "&cEmber &6Core &7of &fAsh",
        "§aYes§r / §cNo§r",
        "&a%s&b/&cMax",
    ] {
        assert_eq!(
            shield(source).protected,
            protect(source).protected,
            "{source}"
        );
    }
}

#[test]
fn a_model_reads_the_percent_sign_a_player_does() {
    let text = shield("Heals %s%% of %s, up to 50%%");
    assert_eq!(text.protected, "Heals {{ARG1}}% of {{ARG2}}, up to 50%");
    assert_eq!(
        text.restore("최대 50%까지 {{ARG2}}의 {{ARG1}}%를 회복")
            .unwrap(),
        "최대 50%%까지 %2$s의 %1$s%%를 회복"
    );
    // One too few would leave the game with a broken format.
    assert!(text.restore("{{ARG1}}의 {{ARG2}}%를 회복").is_err());
    // A lone sign could not be told from a doubled one.
    let mixed = "Heals %s%% (50% more)";
    assert_eq!(shield(mixed).protected, protect(mixed).protected);
}

#[test]
fn a_name_between_percent_signs_is_one_placeholder() {
    let text = "Have you seen %supporter%, %s?";
    let protected = protect(text);
    assert_eq!(protected.protected, "Have you seen {{VAR}}, {{ARG}}?");
    assert_eq!(protected.restore(&protected.protected).unwrap(), text);
    assert_eq!(protect("%s%% of it").protected, "{{ARG1}}{{ARG2}} of it");
}

#[test]
fn a_percent_sign_that_is_no_value_breaks_a_line_with_values() {
    let points = "+%s percentage points";
    assert_eq!(unreadable_format(points, "+%s%p"), Some("%p"));
    assert_eq!(unreadable_format("%1$s more", "%1$s%"), Some("%"));
    assert_eq!(unreadable_format("%s of %s", "%2$d의 %1$s"), Some("%2$d"));
    assert_eq!(unreadable_format("%s percent", "%s% 증가"), Some("%"));
    assert_eq!(unreadable_format("%s percent", "%s % pendant"), Some("%"));
    assert_eq!(unreadable_format("%.1f of %d", "%d 중 %.1f"), Some("%d"));
    for (source, target) in [
        (points, "+%s퍼센트포인트"),
        (points, "%1$s, 50%% 더"),
        ("%s% faster", "%s% 더 빠르게"),
        ("%.1f of %d", "%2$d 중 %1$.1f"),
        ("%.1f of %s", "%s 중 %s"),
        // As the source has it, and a text without values.
        ("%d of %s", "%2$s의 %1$s, %d"),
        ("%d of %d", "%2$d의 %1$d"),
        ("Up to 50%%p, %s", "최대 50%%p, %s"),
        ("50 percentage points", "50%p"),
    ] {
        assert_eq!(unreadable_format(source, target), None, "{target}");
    }
}

#[test]
fn plain_is_what_a_reader_sees() {
    for (text, seen) in [
        ("Feed the &cEmber Core&r now", "Feed the Ember Core now"),
        ("$(l:tools/forge)Cinder Forge$(/l)", "Cinder Forge"),
        ("&#3AADE4Planes", "Planes"),
        ("%s of %s%%", "  of  %"),
        ("one\\ntwo<br>three", "one two three"),
        ("<2>gap", "gap"),
        ("nothing here", "nothing here"),
    ] {
        assert_eq!(plain(text), seen, "{text}");
        let whole: String = pieces(text)
            .into_iter()
            .map(|piece| match piece {
                Piece::Text(text) | Piece::Code(text) | Piece::Value(text) | Piece::Break(text) => {
                    text
                }
            })
            .collect();
        assert_eq!(whole, text);
    }
}

#[test]
fn values_numbered_in_their_own_order_stay_as_the_source_writes_them() {
    let protected = protect("Charge: %s / %s");
    assert_eq!(
        protected.restore("충전량: {{ARG1}} / {{ARG2}}").unwrap(),
        "충전량: %s / %s"
    );
    assert_eq!(
        protected.restore("전체 {{ARG2}} 중 {{ARG1}}").unwrap(),
        "전체 %2$s 중 %1$s"
    );
}

#[test]
fn an_outline_shows_where_a_value_goes() {
    assert_eq!(
        outline("&6Light&r: %s kg\nHold {key}"),
        "Light: … kg Hold …"
    );
}

#[test]
fn letters_in_one_colour_come_back_in_one_and_no_code_stands_for_nothing() {
    let one = shield("&#3AADE4T&#3AADE4h&#3AADE4e &#3AADE4L&#3AADE4a&#3AADE4m&#3AADE4p");
    assert_eq!(one.protected, "The Lamp");
    assert_eq!(one.restore("등불").unwrap(), "&#3AADE4등불");
    let gradient = shield("&1A&2b&3c&4d");
    assert_eq!(gradient.restore("가나").unwrap(), "&1가&3나");
    assert_eq!(
        gradient.restore("가나다라마").unwrap(),
        "&1가나&2다&3라&4마"
    );
    // The checks count no colour of a letter that is not there.
    for (source, target) in [("&1A&2b&3c&4d", "&1가&3나"), ("&1A&1b&1c", "&1가")] {
        let (had, has) = without_letter_colours(source, target);
        assert!(!had.contains('&') && !has.contains('&'), "{had} {has}");
    }
    // Another colour is one somebody made up.
    assert_eq!(without_letter_colours("&1A&2b&3c", "&7가").1, "&7가");
    assert_eq!(without_letter_colours("&1Abcd", "&1가").1, "&1가");
}
