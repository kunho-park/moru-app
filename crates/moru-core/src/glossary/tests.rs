//! Ported from v1's glossary scope, harvester, miner and community tests.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;

use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::community::{self, HttpReply, SnapshotHttp, SnapshotKind, manifest_url};
use super::filter::select_terms;
use super::harvest::{TranslatedTerm, build_term_rules, collect_translated_terms};
use super::miner::{DEFAULT_MAX_TERMS, DEFAULT_MIN_COUNT, mine_candidates, name_key_prefix};
use super::*;
use crate::tm::{self, COMMUNITY_ORIGIN, SHARED_VERSION, Tm};

fn term(target: &str, alias: &str, scope: &[&str]) -> TermRule {
    TermRule::new(alias, target, TermOrigin::Manual).with_scope(scope)
}

fn targets(rules: &[TermRule], key: &str, text: &str) -> Vec<String> {
    select_terms(rules, [(key, text)])
        .into_iter()
        .map(|rule| rule.target)
        .collect()
}

fn map(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn en_ko() -> LangPair {
    LangPair::new("en_us", "ko_kr")
}

fn de_ko() -> LangPair {
    LangPair::new("de_de", "ko_kr")
}

// --- scope matching ---------------------------------------------------------

#[test]
fn unscoped_rule_applies_to_every_key() {
    let rule = term("위더", "Wither", &[]);
    assert_eq!(
        rule.scope_rank("entity.minecraft.wither"),
        Some(UNSCOPED_RANK)
    );
    assert_eq!(rule.scope_rank(""), Some(UNSCOPED_RANK));
}

#[test]
fn trailing_wildcard_absorbs_remaining_segments() {
    let rule = term("시듦", "Wither", &["effect.*"]);
    assert_eq!(rule.scope_rank("effect.minecraft.wither"), Some((1, 2)));
    assert_eq!(
        rule.scope_rank("effect.somemod.deep.nested.key"),
        Some((1, 2))
    );
    assert_eq!(rule.scope_rank("effect"), Some((1, 2)));
    assert_eq!(rule.scope_rank("entity.minecraft.wither"), None);
}

#[test]
fn exact_and_inner_wildcard_scopes() {
    let exact = term("시듦", "Wither", &["effect.minecraft.wither"]);
    assert_eq!(exact.scope_rank("effect.minecraft.wither"), Some((3, 3)));
    assert_eq!(exact.scope_rank("effect.minecraft.wither_skeleton"), None);
    assert_eq!(exact.scope_rank("effect.minecraft"), None);
    assert_eq!(exact.scope_rank("effect.minecraft.wither.extra"), None);
    let inner = term("위더", "Wither", &["subtitles.*.wither"]);
    assert_eq!(inner.scope_rank("subtitles.entity.wither"), Some((2, 3)));
    assert_eq!(inner.scope_rank("subtitles.entity.wither.death"), None);
    assert_eq!(inner.scope_rank("subtitles.wither"), None);
}

#[test]
fn several_patterns_take_the_most_specific_match_and_scope_is_normalized() {
    let rule = term("위더", "Wither", &["entity.*", "entity.minecraft.wither"]);
    assert_eq!(rule.scope_rank("entity.minecraft.wither"), Some((3, 3)));
    assert_eq!(rule.scope_rank("entity.othermod.wither"), Some((1, 2)));
    let blanks = term("시듦", "Wither", &["  effect.*  ", "", "   ", "effect.*"]);
    assert_eq!(blanks.key_scope, ["effect.*"]);
}

#[test]
fn key_scope_grammar() {
    for pattern in [
        "effect.*",
        "effect.minecraft.wither",
        "subtitles.*.wither",
        "*",
        "itemGroup.coloredBlocks",
        "some-mod.thing_two.*",
    ] {
        assert!(is_key_scope_pattern(pattern), "{pattern}");
    }
    for pattern in [
        "effect.*;status_effect.*",
        "effect.*, entity.*",
        "effect..wither",
        ".effect",
        "effect.",
        "",
    ] {
        assert!(!is_key_scope_pattern(pattern), "{pattern}");
    }
    assert!(key_scope_covers(&[] as &[&str], "anything"));
    assert!(key_scope_covers(&["effect.*"], "effect.a.b"));
    assert!(!key_scope_covers(&["effect.*"], "entity.a"));
}

// --- precedence -------------------------------------------------------------

#[test]
fn scoped_rule_beats_unscoped_and_unscoped_serves_the_rest() {
    let rules = [
        term("시듦", "Wither", &["effect.*"]),
        term("위더", "Wither", &[]),
    ];
    assert_eq!(
        targets(&rules, "effect.minecraft.wither", "Wither"),
        ["시듦"]
    );
    assert_eq!(
        targets(&rules, "entity.minecraft.wither", "Wither"),
        ["위더"]
    );
    assert_eq!(
        targets(
            &rules,
            "enhanced_boss_bar.witherstormmod.witherstorm",
            "Wither Storm"
        ),
        ["위더"]
    );
}

#[test]
fn mixed_batch_keeps_both_readings() {
    let rules = [
        term("시듦", "Wither", &["effect.*"]),
        term("위더", "Wither", &[]),
    ];
    let picked = select_terms(
        &rules,
        [
            ("effect.minecraft.wither", "Wither"),
            ("entity.minecraft.wither", "Wither"),
        ],
    );
    let picked: Vec<&str> = picked.iter().map(|rule| rule.target.as_str()).collect();
    assert_eq!(picked, ["시듦", "위더"]);
}

#[test]
fn more_specific_scope_wins_and_ties_go_to_the_first_listed() {
    let rules = [
        term("네임스페이스", "Wither", &["effect.*"]),
        term("정확한 키", "Wither", &["effect.minecraft.wither"]),
    ];
    assert_eq!(
        targets(&rules, "effect.minecraft.wither", "Wither"),
        ["정확한 키"]
    );
    assert_eq!(
        targets(&rules, "effect.othermod.wither", "Wither"),
        ["네임스페이스"]
    );
    let deeper = [
        term("얕은 것", "Wither", &["effect.*"]),
        term("깊은 것", "Wither", &["effect.*.*"]),
    ];
    assert_eq!(
        targets(&deeper, "effect.minecraft.wither", "Wither"),
        ["깊은 것"]
    );
    let tied = [
        term("먼저", "Wither", &["effect.*.wither"]),
        term("나중", "Wither", &["*.minecraft.wither"]),
    ];
    assert_eq!(
        targets(&tied, "effect.minecraft.wither", "Wither"),
        ["먼저"]
    );
}

#[test]
fn scoped_rule_never_reaches_a_key_it_does_not_cover() {
    let rules = [term("시듦", "Wither", &["effect.*"])];
    assert!(targets(&rules, "item.minecraft.wither_sword", "Wither Sword").is_empty());
    assert_eq!(
        targets(&rules, "effect.minecraft.wither", "Wither"),
        ["시듦"]
    );
    // Per key, not per batch: the covered key does not hold the term.
    let picked = select_terms(
        &rules,
        [
            ("effect.minecraft.wither", "Decay"),
            ("item.foo.bar", "Wither Blade"),
        ],
    );
    assert!(picked.is_empty());
}

#[test]
fn unrelated_terms_and_uncontested_aliases_survive() {
    let rules = [
        term("시듦", "Wither", &["effect.*"]),
        term("주괴", "Ingot", &[]),
    ];
    assert_eq!(
        targets(&rules, "item.minecraft.iron_ingot", "Iron Ingot"),
        ["주괴"]
    );
    let mut multi = term("위더/네더", "Wither", &[]);
    multi.aliases = vec!["Nether".to_owned()];
    let rules = [term("시듦", "Wither", &["effect.*"]), multi];
    assert_eq!(
        targets(&rules, "effect.minecraft.wither", "Wither Nether"),
        ["시듦", "위더/네더"]
    );
}

#[test]
fn aliases_match_whole_words_and_multi_word_phrases() {
    let mut ingot = term("주괴", "Ingot", &[]);
    ingot.aliases = vec!["ingots".to_owned()];
    let rules = [
        ingot,
        term("마법 부여대", "Enchanting Table", &[]),
        term("네더", "Nether", &[]),
    ];
    assert_eq!(targets(&rules, "a", "Stack of INGOTS"), ["주괴"]);
    for text in [
        "Place an enchanting table here",
        "Two enchanting tables",
        "§6Enchanting Table§r",
        "an &5enchanting &dtable&r",
        "$(item)Enchanting Tables$(0)",
    ] {
        assert_eq!(targets(&rules, "a", text), ["마법 부여대"], "{text}");
    }
    // Substrings inside a longer word never match.
    assert!(
        targets(
            &rules,
            "a",
            "Netherite Ingotsmith tablecloth enchanting tabletop"
        )
        .is_empty()
    );
}

#[test]
fn names_are_not_put_together_from_two_rows() {
    let rules = [term("구리 열쇠", "Copper Key", &[])];
    let picked = select_terms(&rules, [("a", "Copper"), ("b", "Key"), ("c", "copper key")]);
    assert_eq!(picked.len(), 1);
    assert!(select_terms(&rules, [("a", "Copper"), ("b", "Key")]).is_empty());
}

#[test]
fn plurals_find_their_name_but_never_another_rules() {
    let rules = [
        term("하늘딸기", "Sky Berry", &[]),
        term("상자", "Box", &[]),
        term("늑대", "Wolf", &[]),
        term("유리판", "Glass", &[]),
        term("안경", "Glasses", &[]),
    ];
    assert_eq!(targets(&rules, "a", "sky berries"), ["하늘딸기"]);
    assert_eq!(targets(&rules, "a", "Boxes of wolves"), ["상자", "늑대"]);
    assert_eq!(targets(&rules, "a", "A pair of glasses"), ["안경"]);
    let rules = [term("구리 톱니들", "Copper Cogs", &[])];
    assert_eq!(targets(&rules, "a", "one copper cog"), ["구리 톱니들"]);
}

#[test]
fn a_plural_of_one_word_says_nothing_about_the_word() {
    let rules = [
        term("레즈", "Reds", &[]),
        term("들어 있습니다", "Holds", &[]),
        term("탐색자", "Seeker", &[]),
    ];
    assert!(targets(&rules, "a", "Hold the red lever").is_empty());
    assert_eq!(targets(&rules, "a", "All reds"), ["레즈"]);
    assert_eq!(targets(&rules, "a", "The Seekers know"), ["탐색자"]);
}

#[test]
fn a_mined_name_never_takes_the_place_of_a_word_of_the_game() {
    let run = store::RunGlossary::new(
        en_ko(),
        vec![
            TermRule::new("Orange", "주황색", TermOrigin::Vanilla),
            TermRule::new("Orange", "오렌지", TermOrigin::Extracted),
            TermRule::new("Orange Grove", "오렌지 숲", TermOrigin::Extracted),
        ],
    );
    assert!(run.terms_for(&run.pair, [("a", "An orange")]).is_empty());
    let grove = run.terms_for(&run.pair, [("a", "The Orange Grove")]);
    assert_eq!(grove[0].target, "오렌지 숲");
}

// --- names of one word --------------------------------------------------------

/// What `names` (`source`, its mods) come to in a pack of `texts`: the keys a
/// rule holds on, or `hint`.
fn confined(names: &[(&str, &[&str])], texts: &[(&str, &str)]) -> Vec<(String, String)> {
    let names = names.iter().map(|(source, homes)| {
        let rule = TermRule::new(*source, "이름", TermOrigin::Extracted);
        (rule, homes.iter().map(|home| home.to_string()).collect())
    });
    let rules = one_word::confined(names.collect(), texts.iter().copied(), || false).unwrap();
    let held = |rule: &TermRule| match (rule.hint, rule.key_scope.is_empty()) {
        (true, _) => "hint".to_owned(),
        (_, true) => "everywhere".to_owned(),
        _ => rule.key_scope.join(" "),
    };
    rules.iter().map(|r| (r.source.clone(), held(r))).collect()
}

#[test]
fn a_word_other_mods_use_is_a_name_in_its_own_mod_alone() {
    let texts = [
        ("naturalist", "Drops the hide of a deer"),
        ("jade", "Click here to hide the overlay"),
        ("xaero", "Whether to hide all waypoints"),
        ("emi", "Press it again to hide everything"),
        ("ftbquests", "Every poppet needs a soul"),
    ];
    let found = confined(
        &[
            ("Hide", &["naturalist"]),
            ("Poppet", &["enchanted"]),
            ("Stag Hide", &["naturalist"]),
        ],
        &texts,
    );
    let own = |source: &str, held: &str| (source.to_owned(), held.to_owned());
    assert_eq!(
        found,
        [
            own("Hide", "*.naturalist.* naturalist.*"),
            own("Poppet", "*.enchanted.* enchanted.*"),
            own("Poppet", "hint"),
            own("Stag Hide", "everywhere"),
        ]
    );
}

#[test]
fn a_word_counts_as_used_in_either_number_but_not_as_a_name_or_a_label() {
    let mut texts = vec![
        ("a", "Two gears turn each other"),
        ("b", "Take the gear off first"),
        ("c", "Gears"),
        ("c", "The Gears of Rust attack"),
    ];
    assert_eq!(confined(&[("Gears", &[])], &texts).len(), 1);
    texts.push(("c", "It has a gear for that"));
    assert!(confined(&[("Gears", &[])], &texts).is_empty());
}

#[test]
fn mods_abbreviations_and_initials_are_no_names_of_things() {
    let texts = [("sodium", "Sodium"), ("techreborn", "Sodium")];
    let found = confined(
        &[
            ("Sodium", &["techreborn"]),
            ("NBT", &["integrateddynamics"]),
            ("A", &[]),
        ],
        &texts,
    );
    let techreborn = "*.techreborn.* techreborn.*".to_owned();
    assert_eq!(found, [("Sodium".to_owned(), techreborn)]);
}

#[test]
fn a_name_from_no_mod_or_in_a_script_without_capitals_holds_everywhere() {
    let found = confined(&[("Mira", &[""]), ("구리", &["lamps"])], &[]);
    let everywhere = |source: &str| (source.to_owned(), "everywhere".to_owned());
    assert_eq!(found, [everywhere("Mira"), everywhere("구리")]);
}

#[test]
fn a_mods_word_holds_on_its_own_keys_and_is_only_told_elsewhere() {
    let names = vec![(
        TermRule::new("Altar", "마법 부여기", TermOrigin::Extracted),
        ["aether".to_owned()].into(),
    )];
    let rules = one_word::confined(names, [], || false).unwrap();
    let on = |key: &str| {
        let found = select_terms(&rules, [(key, "Altar")]);
        assert_eq!(found.len(), 1);
        found[0].hint
    };
    assert!(!on("block.aether.altar") && !on("aether.jei.altar"));
    assert!(on("quests[0].title") && on("block.neovitae.altar"));
}

#[test]
fn origin_precedence_manual_vanilla_community_extracted() {
    let rule = |target: &str, origin| TermRule::new("Iron Ingot", target, origin);
    let rules = [
        rule("철 주괴(추출)", TermOrigin::Extracted),
        rule("철 주괴(커뮤니티)", TermOrigin::Community),
        rule("철 주괴", TermOrigin::Vanilla),
        rule("철괴(수동)", TermOrigin::Manual),
    ];
    // The user's own edit wins in their run, whatever else is listed.
    assert_eq!(targets(&rules, "item.x", "Iron Ingot"), ["철괴(수동)"]);
    assert_eq!(targets(&rules[..3], "item.x", "Iron Ingot"), ["철 주괴"]);
    assert_eq!(
        targets(&rules[..2], "item.x", "Iron Ingot"),
        ["철 주괴(커뮤니티)"]
    );
    assert_eq!(
        targets(&rules[..1], "item.x", "Iron Ingot"),
        ["철 주괴(추출)"]
    );
    // Case-insensitive on the source, and a duplicate reading reaches the
    // prompt once.
    let rules = [
        TermRule::new("iron ingot", "철 주괴", TermOrigin::Community),
        TermRule::new("Iron Ingot", "철괴", TermOrigin::Vanilla),
        TermRule::new("iron ingot", "철 주괴", TermOrigin::Manual),
        TermRule::new("Iron Ingot", "철 주괴", TermOrigin::Manual),
    ];
    assert_eq!(targets(&rules, "item.x", "Iron Ingot"), ["철 주괴"]);
}

#[test]
fn origin_precedence_is_per_key_scope() {
    // A scoped manual reading is another rule, not a rival of the unscoped
    // vanilla one.
    let rules = [
        TermRule::new("Wither", "위더", TermOrigin::Vanilla),
        TermRule::new("Wither", "시듦", TermOrigin::Manual).with_scope(["effect.*"]),
    ];
    assert_eq!(
        targets(&rules, "effect.minecraft.wither", "Wither"),
        ["시듦"]
    );
    assert_eq!(
        targets(&rules, "entity.minecraft.wither", "Wither"),
        ["위더"]
    );
}

#[test]
fn pack_sized_index_reuses_scoped_readings_in_glossary_order() {
    let mut rules = Vec::new();
    let mut batch = Vec::new();
    for i in 0..12_000 {
        let name = format!("Resonant Crystal Variant {i}");
        let target = format!("공명 수정 {i}");
        // Not the game's own names: a vanilla origin would leave them out.
        rules.push(TermRule::new(&name, target, TermOrigin::Community));
        rules.push(
            TermRule::new(&name, format!("효과 {i}"), TermOrigin::Manual).with_scope(["effect.*"]),
        );
        batch.push((format!("effect.evolution.crystal_{i}"), name));
    }
    let run = super::store::RunGlossary::new(en_ko(), rules);
    let scoped = run.terms_for(&run.pair, batch.iter().map(|(k, v)| (k, v)));
    assert_eq!(scoped.len(), batch.len());
    assert!(
        scoped
            .iter()
            .enumerate()
            .all(|(i, r)| r.target == format!("효과 {i}"))
    );
    let picked = run.terms_for(
        &run.pair,
        [
            ("item.evolution.crystal", "Resonant Crystal Variant 9876"),
            ("effect.evolution.crystal", "Resonant Crystal Variant 9876"),
            ("item.other.copy", "xResonant Crystal Variant 1234"),
        ],
    );
    assert_eq!(
        picked.iter().map(|r| &*r.target).collect::<Vec<_>>(),
        ["공명 수정 9876", "효과 9876"]
    );
}

#[test]
fn harvesting_replaces_the_index_without_mutating_existing_readers() {
    let mut run = super::store::RunGlossary::new(en_ko(), vec![term("구리", "Copper", &[])]);
    assert_eq!(run.terms_for(&run.pair, [("", "Copper")]).len(), 1);
    let old = run.clone();
    run.append_harvested(vec![term("은", "Silver", &[])]);
    assert!(old.terms_for(&old.pair, [("", "Silver")]).is_empty());
    assert_eq!(run.terms_for(&run.pair, [("", "Silver")])[0].target, "은");
}

#[test]
fn scope_selection_and_binding_lookup_are_interruptible() {
    let mut rule = term("시듦", "Withering", &["effect.*"]);
    rule.aliases.push("Rot".to_owned());
    let terms = filter::IndexedTerms::new(vec![rule, term("철", "Iron", &[])]);
    assert!(terms.prepare(|| false));
    let texts = [("quest.title", "Withering"), ("effect.modrot", "Nothing")];
    let known = terms.known_for_bindings(texts, || false).unwrap();
    assert!(known.contains("iron"));
    assert!(!known.contains("withering"));
    let known = terms
        .known_for_bindings([("effect.modrot", "Rot")], || false)
        .unwrap();
    assert!(known.contains("withering"));
    let ticks = std::cell::Cell::new(0);
    let stop = || {
        ticks.set(ticks.get() + 1);
        ticks.get() >= 8
    };
    assert!(
        terms
            .select_controlled(std::iter::repeat_n(texts[0], 2000), stop)
            .is_none()
    );
    ticks.set(0);
    assert!(
        terms
            .known_for_bindings(std::iter::repeat_n(texts[0], 2000), stop)
            .is_none()
    );
    ticks.set(0);
    assert!(
        filter::IndexedTerms::new_controlled(vec![term("구리", "Copper", &[]); 2000], stop)
            .is_none()
    );
}

// --- the game's own names ----------------------------------------------------

#[test]
fn the_game_names_its_content_not_its_interface() {
    let game = vanilla::game("en_us").unwrap();
    for name in [
        "Diamond",
        "Stone",
        "Creeper",
        "Luck",
        "The End",
        "Sharpness",
        "Leatherworker",
        "Survival Mode",
    ] {
        assert!(game.names(name), "{name}");
    }
    assert_eq!(game.kind("Creative Mode"), Some("game mode"));
    assert!(game.is_everyday("Mason") && !game.is_everyday("Villager"));
    // Options, colours, menus and pieces under content keys
    // (`item.minecraft.firework_star.red`, `item.minecraft.bundle.empty`).
    for text in [
        "Hold",
        "Right",
        "Upgrade",
        "Red",
        "Empty",
        "Thing",
        "Dyed",
        "Survival",
        "Your game mode has been updated to %s",
    ] {
        assert!(!game.names(text), "{text}");
    }
    assert!(game.defines("item.minecraft.diamond"));
    assert!(game.defines("options.key.hold"));
    assert!(!game.defines("item.drills.diamond_drill"));
    assert!(vanilla::game("de_de").is_none());
}

#[test]
fn runs_prompt_with_the_games_names_and_keep_the_rest_on_record() {
    let pair = en_ko();
    let bundled = vanilla::rules(&pair).unwrap();
    let run = store::RunGlossary::new(pair.clone(), bundled.to_vec());
    // Saved with the job and counted in its memory version, as before, and
    // still known when a run decides which of its own names bind.
    assert_eq!(run.rules().len(), bundled.len());
    let known = run
        .known()
        .known_for_bindings([("item.gadgets.upgrade", "Upgrade")], || false)
        .unwrap();
    assert!(known.contains("upgrade") && known.contains("hold"));
    assert!(run.index().rules().len() < bundled.len());
    let picked = |run: &store::RunGlossary, text: &str| -> Vec<(String, String)> {
        run.terms_for(&run.pair, [("tooltip.drills.drill", text)])
            .into_iter()
            .map(|rule| (rule.source, rule.target))
            .collect()
    };
    let pick = |text| picked(&run, text);
    assert_eq!(
        pick("Hold right click to drill through Stone"),
        [("Stone".to_owned(), "돌".to_owned())]
    );
    assert!(pick("Red Alloy Upgrade").is_empty());
    assert_eq!(
        pick("Diamond Drill"),
        [("Diamond".to_owned(), "다이아몬드".to_owned())]
    );

    // Synced rows carry no key; their text tells. The user's own rules always
    // stay, and a reading the game's interface string used to outrank wins.
    let synced = store::RunGlossary::new(
        pair.clone(),
        vec![
            TermRule::new("Hold", "홀드", TermOrigin::Vanilla),
            TermRule::new("Right", "오른손", TermOrigin::Vanilla),
            TermRule::new("Creeper", "크리퍼", TermOrigin::Vanilla),
            TermRule::new("Hold", "길게 누르기", TermOrigin::Manual),
            TermRule::new("Right", "오른쪽", TermOrigin::Community),
        ],
    );
    assert_eq!(
        picked(&synced, "Hold Right near a Creeper"),
        [
            ("Creeper".to_owned(), "크리퍼".to_owned()),
            ("Hold".to_owned(), "길게 누르기".to_owned()),
            ("Right".to_owned(), "오른쪽".to_owned()),
        ]
    );

    // Without a bundled lang file of the source locale, nothing can tell.
    let other = store::RunGlossary::new(
        de_ko(),
        vec![TermRule::new("Halten", "홀드", TermOrigin::Vanilla)],
    );
    assert_eq!(picked(&other, "Halten").len(), 1);
}

// --- vanilla builder ---------------------------------------------------------

fn scopes_of(terms: &[vanilla::VanillaTerm]) -> HashMap<(String, String), Vec<String>> {
    terms
        .iter()
        .map(|term| {
            (
                (term.source.clone(), term.target.clone()),
                term.key_scope.clone(),
            )
        })
        .collect()
}

#[test]
fn vanilla_wither_splits_into_scoped_effect_and_default_entity() {
    let built = vanilla::build(
        &map(&[
            ("effect.minecraft.wither", "Wither"),
            ("entity.minecraft.wither", "Wither"),
            ("block.minecraft.wither_rose", "Wither Rose"),
        ]),
        &map(&[
            ("effect.minecraft.wither", "시듦"),
            ("entity.minecraft.wither", "위더"),
            ("block.minecraft.wither_rose", "위더 장미"),
        ]),
    );
    let scopes = scopes_of(&built);
    assert_eq!(scopes[&("Wither".into(), "시듦".into())], ["effect.*"]);
    assert!(scopes[&("Wither".into(), "위더".into())].is_empty());
    assert!(scopes[&("Wither Rose".into(), "위더 장미".into())].is_empty());
}

#[test]
fn vanilla_same_namespace_conflict_falls_back_to_exact_keys() {
    let built = vanilla::build(
        &map(&[
            ("gui.all", "All"),
            ("gui.socialInteractions.tab_all", "All"),
        ]),
        &map(&[
            ("gui.all", "모두"),
            ("gui.socialInteractions.tab_all", "전체"),
        ]),
    );
    let scopes: HashMap<&str, &[String]> = built
        .iter()
        .map(|term| (term.target.as_str(), term.key_scope.as_slice()))
        .collect();
    assert_eq!(scopes["모두"], ["gui.all"]);
    assert_eq!(scopes["전체"], ["gui.socialInteractions.tab_all"]);
}

#[test]
fn vanilla_conflict_without_an_open_namespace_scopes_every_sense() {
    let built = vanilla::build(
        &map(&[
            ("effect.minecraft.speed", "Speed"),
            ("attribute.name.generic.movement_speed", "Speed"),
        ]),
        &map(&[
            ("effect.minecraft.speed", "속도 증가"),
            ("attribute.name.generic.movement_speed", "속도"),
        ]),
    );
    let scopes: HashMap<&str, &[String]> = built
        .iter()
        .map(|term| (term.target.as_str(), term.key_scope.as_slice()))
        .collect();
    assert_eq!(scopes["속도 증가"], ["effect.*"]);
    assert_eq!(scopes["속도"], ["attribute.*"]);
    let rules: Vec<TermRule> = built.iter().map(vanilla::VanillaTerm::to_rule).collect();
    assert!(targets(&rules, "item.somemod.speed_boots", "Speed Boots").is_empty());
}

fn digest<'a>(rows: impl Iterator<Item = &'a vanilla::VanillaTerm>) -> String {
    let canonical = rows
        .map(|term| {
            [
                term.source.as_str(),
                &term.target,
                term.category,
                &term.key_scope.join(","),
            ]
            .join("\0")
        })
        .collect::<Vec<_>>()
        .join("\n");
    Sha256::digest(canonical.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `(source, target, rules, scoped rules, sequence sha, scoped sha)` of v1's
/// builder over the bundled lang files, dumped once from the v1 checkout.
/// en_us → ko_kr is also what moru.gg's vanilla dataset pins.
const VANILLA_DIGESTS: [(&str, &str, usize, usize, &str, &str); 12] = [
    (
        "en_us",
        "ja_jp",
        6486,
        84,
        "83f218058896fb6d5386779031b1d2e37645ac8d2acf88047f06aef58053364d",
        "523039bdfea75654e32150b0f78483ca3de8ad997c68f0022d8554ccb2f804fc",
    ),
    (
        "en_us",
        "ko_kr",
        6425,
        38,
        "0529579a40f96aea9c24931ac5d0ddceb629e5341b859bfdbdf2589090c6fe1a",
        "d024d3e48cdc986d6d7ea1e9d3434f855633ba5b7499c8703fe2d2bc1fe3b364",
    ),
    (
        "en_us",
        "zh_cn",
        6455,
        38,
        "4740d408385fbb062564c206313fa8b1e341f7eaaffe7e04ac0ca37fe8430881",
        "15391bb56db220bd936a77e43f1ba392e3c8575ba124492f67ed10ad4c42c8e0",
    ),
    (
        "ja_jp",
        "en_us",
        6511,
        128,
        "acfbe42839087a442a6c9ca4967e9e23dfadcb12409fb5b15a58400e2dee824f",
        "54ab827e8e5e432166c592bad499eeffeeffc0c2144e00470a893c6ef8de2006",
    ),
    (
        "ja_jp",
        "ko_kr",
        6457,
        70,
        "9ce0d708c012707495000f38f2232204edfa56727e5f07f805ff037da74e849b",
        "e24fcbc54ae77ba6c0f9cb219c98f089ff53cb85ebb8b85fab5f7d69606fa2cb",
    ),
    (
        "ja_jp",
        "zh_cn",
        6413,
        69,
        "8f6eb0b40dc1d8ac56e99c865df7475bf369e0eb1c3ba7eb534e3231ae54df05",
        "363ef2c847ae51ff22f8cce9d592d5775e2ea9ea2a314581051e4c1f346d8a56",
    ),
    (
        "ko_kr",
        "en_us",
        6481,
        135,
        "5f256c0f2460bfb0664cad6e2ef3eeff6476123c76e52c3ffa744d5e0c66f3a3",
        "62904b458dbc66022559adfae1b0c3159e2c18e433bf5ebcfbcefd2904e33eb4",
    ),
    (
        "ko_kr",
        "ja_jp",
        6489,
        121,
        "7cf6fe4ed416f64df456bfc8f86e924c6ccd9800f5060d212386c32cb122e586",
        "1335934cfbea93ee0db374ae32a53d5a181e3d054d90ea273d9c63d06c4fa9b9",
    ),
    (
        "ko_kr",
        "zh_cn",
        6457,
        70,
        "337c57594130cb5af985ffce06254367fad30f405050625a3c22cff6db690f8b",
        "5e6ea999580b9c25bdc5a06f1f3ebb53c6a79a8091f7ee9a1e43645b34fefe07",
    ),
    (
        "zh_cn",
        "en_us",
        6499,
        122,
        "cd97eab946c311759d7287fa4bb74297975ad502dfcf5604775a742eee6a6ee6",
        "892198771a94735506a8a130bb19ff586257dab432bab94e070fd90c1986fa5c",
    ),
    (
        "zh_cn",
        "ja_jp",
        6434,
        107,
        "410ce66490a6eb8eb1c3c69e6bc92078386606ba12a9c533bb8d93240fee26f6",
        "883605d7a931fb6a5add8a184eb462122301b1a139f49345a8917b61aac2c617",
    ),
    (
        "zh_cn",
        "ko_kr",
        6445,
        53,
        "54ba7afed32a8d5c22a33d5201af4a713b6aaafdbd33f6a4aac3228850e8001c",
        "569c68eb6e7ffa6c8dfca5761acb2265974670bb6fc4bf22adc89f40be048131",
    ),
];

#[test]
fn derived_vanilla_datasets_match_v1_for_every_bundled_pair() {
    for (source, target, total, scoped, sequence_sha, scoped_sha) in VANILLA_DIGESTS {
        let built = vanilla::build(
            &vanilla::lang_file(source).unwrap(),
            &vanilla::lang_file(target).unwrap(),
        );
        let label = format!("{source}→{target}");
        assert_eq!(built.len(), total, "{label}");
        assert_eq!(
            built
                .iter()
                .filter(|term| !term.key_scope.is_empty())
                .count(),
            scoped,
            "{label}"
        );
        assert_eq!(
            digest(built.iter().filter(|term| !term.key_scope.is_empty())),
            scoped_sha,
            "{label}"
        );
        assert_eq!(digest(built.iter()), sequence_sha, "{label}");
        for term in &built {
            assert!(
                term.key_scope.iter().all(|p| is_key_scope_pattern(p)),
                "{label}: {:?}",
                term.key_scope
            );
        }
    }
}

#[test]
fn bundled_vanilla_keeps_both_wither_senses_and_serves_the_right_one() {
    let rules = vanilla::rules(&en_ko()).unwrap();
    let wither: Vec<(&str, &[String])> = rules
        .iter()
        .filter(|rule| rule.source == "Wither")
        .map(|rule| (rule.target.as_str(), rule.key_scope.as_slice()))
        .collect();
    assert_eq!(wither.len(), 2);
    assert!(wither.contains(&("시듦", &["effect.*".to_owned()][..])));
    assert!(wither.contains(&("위더", &[][..])));
    assert!(rules.iter().all(|rule| rule.origin == TermOrigin::Vanilla));
    assert_eq!(
        targets(&rules, "effect.minecraft.wither", "Wither"),
        ["시듦"]
    );
    assert_eq!(
        targets(
            &rules,
            "enhanced_boss_bar.witherstormmod.witherstorm",
            "Wither Storm"
        ),
        ["위더"]
    );
    assert!(vanilla::rules(&de_ko()).is_none());
    assert!(vanilla::rules(&LangPair::new("ko_kr", "ko_kr")).is_none());
}

// --- harvesting -------------------------------------------------------------

#[test]
fn name_key_pairs_become_terms() {
    let terms = collect_translated_terms(
        "ko_kr",
        &map(&[
            ("item.testmod.storm_hammer", "Storm Hammer"),
            ("block.testmod.arcane_stone", "Arcane Stone"),
            ("gui.testmod.settings", "Settings"),
        ]),
        &map(&[
            ("item.testmod.storm_hammer", "폭풍 망치"),
            ("block.testmod.arcane_stone", "비전 석재"),
            ("gui.testmod.settings", "설정"),
        ]),
    );
    let got: Vec<(&str, &str, &str)> = terms
        .iter()
        .map(|t| (t.source.as_str(), t.target.as_str(), t.category))
        .collect();
    assert_eq!(
        got,
        [
            ("Storm Hammer", "폭풍 망치", "item"),
            ("Arcane Stone", "비전 석재", "block")
        ]
    );
}

#[test]
fn harvest_keeps_name_readings_but_skips_untranslated_filler() {
    let cjk = collect_translated_terms(
        "ja_jp",
        &map(&[("item.a.b", "Iron Ingot"), ("entity.a.c", "Iron Golem")]),
        &map(&[("item.a.b", "鉄インゴット"), ("entity.a.c", "철 골렘")]),
    );
    assert_eq!(cjk.len(), 2);
    let copies = collect_translated_terms(
        "ko_kr",
        &map(&[
            ("item.a.copied", "Copper Gear"),
            ("item.a.recolored", "§6Copper Ingot"),
            ("item.a.english", "Leather Bag"),
            ("item.a.translated", "Copper Wand"),
        ]),
        &map(&[
            ("item.a.copied", "Copper Gear"),
            ("item.a.recolored", "copper ingot"),
            ("item.a.english", "Use the bag"),
            ("item.a.translated", "구리 지팡이"),
        ]),
    );
    let got: Vec<(&str, &str)> = copies
        .iter()
        .map(|t| (t.source.as_str(), t.target.as_str()))
        .collect();
    assert_eq!(got, [("Copper Wand", "구리 지팡이")]);
    let source = map(&[("item.a.b", "Copper Gear"), ("block.a.c", "Arcane Stone")]);
    assert!(collect_translated_terms("ko_kr", &source, &source).is_empty());
    let skipped = collect_translated_terms(
        "ko_kr",
        &map(&[
            ("item.a.missing", "Void Orb"),
            ("item.a.placeholder", "%s Press"),
            ("item.a.tooltip", "Right-click to cast a spell."),
            ("item.a.initial", "i"),
        ]),
        &map(&[
            ("item.a.placeholder", "%s 프레스"),
            ("item.a.tooltip", "우클릭으로 주문을 시전합니다."),
            ("item.a.initial", "철"),
        ]),
    );
    assert!(skipped.is_empty());
    let stripped = collect_translated_terms(
        "ko_kr",
        &map(&[("item.a.b", "§6Storm Hammer§r")]),
        &map(&[("item.a.b", "§6폭풍 망치§r")]),
    );
    assert_eq!(
        (stripped[0].source.as_str(), stripped[0].target.as_str()),
        ("Storm Hammer", "폭풍 망치")
    );
}

fn translated(source: &str, target: &str, category: &'static str) -> TranslatedTerm {
    TranslatedTerm {
        source: source.to_owned(),
        target: target.to_owned(),
        category,
    }
}

#[test]
fn harvested_rules_are_unanimous_known_aliases_win_and_order_is_stable() {
    let rules = build_term_rules(
        [
            translated("Storm Hammer", "폭풍 망치", "item"),
            translated("storm hammer", "폭풍 망치", "item"),
        ],
        [],
    );
    assert_eq!(
        rules,
        [TermRule::new(
            "Storm Hammer",
            "폭풍 망치",
            TermOrigin::Extracted
        )]
    );
    let rules = build_term_rules(
        [
            translated("Tank", "탱크", "block"),
            translated("Tank", "탱크", "block"),
            translated("Tank", "수조", "block"),
            translated("Gear", "기어", "item"),
        ],
        [],
    );
    let sources: Vec<&str> = rules.iter().map(|rule| rule.source.as_str()).collect();
    assert_eq!(sources, ["Gear"]);
    assert!(
        build_term_rules([translated("Iron Ingot", "철괴", "item")], ["iron ingot"]).is_empty()
    );
    let terms = vec![
        translated("Iron Ingot", "철 주괴", "item"),
        translated("iron ingot", "철 주괴", "item"),
        translated("Arcane Stone", "비전 석재", "block"),
    ];
    let forward = build_term_rules(terms.clone(), []);
    let reverse = build_term_rules(terms.into_iter().rev(), []);
    assert_eq!(forward, reverse);
    let sources: Vec<&str> = forward.iter().map(|rule| rule.source.as_str()).collect();
    assert_eq!(sources, ["Arcane Stone", "Iron Ingot"]);
}

// --- mining -----------------------------------------------------------------

fn mine(
    entries: &[(&str, &str)],
    existing: &[&str],
    max: Option<usize>,
) -> Vec<miner::TermCandidate> {
    mine_candidates(
        entries.iter().copied(),
        existing.iter().copied(),
        max,
        DEFAULT_MIN_COUNT,
    )
}

fn terms(entries: &[(&str, &str)]) -> Vec<String> {
    let mut terms: Vec<String> = mine(entries, &[], None)
        .into_iter()
        .map(|candidate| candidate.term)
        .collect();
    terms.sort();
    terms
}

#[test]
fn a_name_counts_once_it_is_mentioned_and_a_phrase_once_it_recurs() {
    // Only in its own row: nothing can differ from it.
    assert!(terms(&[("item.mymod.storm_hammer", "Storm hammer")]).is_empty());
    let found = mine(
        &[
            ("item.mymod.storm_hammer", "Storm hammer"),
            ("quest.1.desc", "Swing a storm hammer at the gate."),
            ("quest.2.desc", "Bring the Void Orb to the altar."),
            ("quest.3.desc", "The Void Orb hums with power."),
            ("quest.4.desc", "A Lonely Phrase appears only once."),
        ],
        &[],
        Some(DEFAULT_MAX_TERMS),
    );
    let of = |term: &str| found.iter().find(|candidate| candidate.term == term);
    let hammer = of("Storm hammer").unwrap();
    assert_eq!((hammer.count, hammer.from_name_key), (2, true));
    assert_eq!(hammer.kind.as_deref(), Some("item"));
    assert_eq!(hammer.contexts, ["Swing a storm hammer at the gate."]);
    let orb = of("Void Orb").unwrap();
    assert_eq!((orb.count, orb.contexts.len()), (2, 2));
    assert!(of("Lonely Phrase").is_none());
}

/// `Piece of Dark Iron` may not get the name of `Dark Iron Nugget`.
#[test]
fn whoever_settles_names_sees_a_phrase_said_once_beside_the_name_it_shares() {
    let rows = [
        (
            "quest.1",
            "Smelt a Piece of Dark Iron for a Dark Iron Nugget.",
        ),
        ("quest.2", "Nine Dark Iron Nuggets and some Dark Iron."),
        ("item.a.key", "Blinding Dungeon Key"),
        ("quest.3", "It drops in the Hollow's Blinding Dungeon."),
        ("quest.4", "A Lonely Phrase appears only once."),
        ("quest.5", "Forge Dark Iron at home. > Melt Dark Iron there"),
    ];
    let mined = |alone| {
        let found =
            miner::mine_candidates_controlled(rows, [], None, DEFAULT_MIN_COUNT, alone, || false);
        let mut terms: Vec<String> = found.unwrap().into_iter().map(|name| name.term).collect();
        terms.sort();
        terms
    };
    assert_eq!(
        mined(false),
        ["Blinding Dungeon", "Dark Iron", "Dark Iron Nugget"]
    );
    assert_eq!(
        mined(true),
        [
            "Blinding Dungeon",
            "Blinding Dungeon Key",
            "Dark Iron",
            "Dark Iron Nugget",
            "Piece of Dark Iron"
        ]
    );
}

#[test]
fn settled_names_codes_and_tooltips_are_left_out() {
    let found = mine(
        &[
            ("item.mymod.table", "Enchanting Table"),
            ("quest.1", "Build an Enchanting Table."),
            ("item.mymod.blade", "§6Frost Blade§r"),
            (
                "tooltip.mymod.blade",
                "The %s &bFrost Blade&r cuts {target}.",
            ),
            // What explains a thing is not its name, however short.
            ("item.mymod.blade.tooltip", "Cuts deep"),
            ("quest.2", "It cuts deep."),
        ],
        &["enchanting table"],
        Some(DEFAULT_MAX_TERMS),
    );
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].term.as_str(), found[0].count), ("Frost Blade", 2));
    assert_eq!(found[0].contexts, ["The Frost Blade cuts ."]);
}

#[test]
fn names_without_a_key_are_found_by_how_they_are_written() {
    assert_eq!(
        terms(&[
            ("quest.1", "Travel to Ashfall before night."),
            ("quest.2", "Nobody returns from Ashfall alive."),
            ("quest.3", "Look for the &6warden's seal&r there."),
            (
                "quest.4",
                "Take the $(item)Pale Lantern/$(0)Pale Lamp with you."
            ),
            ("quest.5", "A pale lantern lights the way."),
            // A capital that a sentence or a title puts there.
            ("quest.6", "Then go. Then rest."),
            ("quest.7", "How To Rest Well"),
        ]),
        ["Ashfall", "Pale Lantern"]
    );
    assert_eq!(
        terms(&[
            ("quest.1", "「灯籠の鍵」を探してください。"),
            ("quest.2", "灯籠の鍵で扉が開きます。"),
            ("item.mymod.core", "잉걸불 핵"),
            ("quest.3", "화로에 잉걸불 핵을 넣어요."),
        ]),
        ["灯籠の鍵", "잉걸불 핵"]
    );
}

#[test]
fn a_word_many_names_share_is_settled_for_all_of_them() {
    let found = mine(
        &[
            ("entity.mymod.a", "Dread Hound"),
            ("entity.mymod.b", "Dread Knight"),
            ("item.mymod.c", "Dread Lord's Crown"),
            ("item.mymod.d", "Pale Crown"),
        ],
        &[],
        None,
    );
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].term.as_str(), found[0].count), ("Dread", 3));
    assert_eq!(found[0].kind.as_deref(), Some("part of names"));
    assert_eq!(
        found[0].contexts,
        ["Dread Hound, Dread Knight, Dread Lord's Crown"]
    );
}

#[test]
fn ranking_cap_and_determinism() {
    let entries = [
        ("item.mymod.a", "Alpha Gem"),
        ("quest.0", "One Alpha Gem will do."),
        (
            "quest.1",
            "Use the Beta Core. The Beta Core glows. Beta Core!",
        ),
        ("quest.2", "Beta Core again and Gamma Stone here."),
        ("quest.3", "Gamma Stone and Beta Core there."),
    ];
    let terms: Vec<String> = mine(&entries, &[], Some(2))
        .into_iter()
        .map(|c| c.term)
        .collect();
    assert_eq!(terms, ["Beta Core", "Alpha Gem"]);
    let entries = [
        ("quest.a", "Seek the Sunken Shrine."),
        ("quest.b", "The Sunken Shrine sleeps."),
        ("item.mymod.orb", "Void Orb"),
        ("quest.c", "The Void Orb sleeps too."),
    ];
    let reversed: Vec<(&str, &str)> = entries.iter().rev().copied().collect();
    let first: Vec<(String, usize)> = mine(&entries, &[], None)
        .into_iter()
        .map(|c| (c.term, c.count))
        .collect();
    let second: Vec<(String, usize)> = mine(&reversed, &[], None)
        .into_iter()
        .map(|c| (c.term, c.count))
        .collect();
    assert_eq!(first, second);
    assert_eq!(name_key_prefix("item.mymod.orb"), Some("item"));
    assert_eq!(name_key_prefix("mymod:Blocks/stone"), Some("Block"));
    assert_eq!(name_key_prefix("gui.mymod.title"), None);
    assert!(miner::is_name_key("item.mymod.text_scroll"));
    assert!(!miner::is_name_key("item.mymod.orb.tooltip"));
    assert!(!miner::is_name_key("effect.mymod.chill.desc_2"));
}

// --- store and CSV ----------------------------------------------------------

fn store() -> (tempfile::TempDir, GlossaryStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = GlossaryStore::new(dir.path().join("glossaries"));
    (dir, store)
}

#[test]
fn merge_extracted_appends_without_shadowing() {
    let (_dir, store) = store();
    store
        .save(
            &en_ko(),
            &[TermRule::new("Iron Ingot", "철 주괴", TermOrigin::Vanilla)],
        )
        .unwrap();
    let added = store
        .merge_extracted(
            &en_ko(),
            [
                ("iron ingot", "철괴"),
                ("Gear", "기어"),
                ("gear", "톱니"),
                (" ", "x"),
            ],
        )
        .unwrap();
    assert_eq!(added, 1);
    let rows = store.load(&en_ko());
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[1],
        TermRule::new("Gear", "기어", TermOrigin::Extracted)
    );
    assert!(
        store.load(&de_ko()).is_empty(),
        "pairs have their own documents"
    );
}

#[test]
fn store_reads_v1_documents_and_drops_malformed_rows() {
    let (_dir, store) = store();
    let path = store.path(&en_ko()).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        json!({"source_lang": "en_us", "target_lang": "ko_kr", "terms": [
            {"source": "Wither", "target": "위더"},
            {"source": "Wither", "target": "시듦", "origin": "vanilla", "key_scope": ["effect.*"]},
            {"source": "Bad", "target": "나쁨", "origin": "alien"},
            {"target": "no source"},
            "garbage"
        ]})
        .to_string(),
    )
    .unwrap();
    let rows = store.load(&en_ko());
    assert_eq!(
        rows,
        [
            TermRule::new("Wither", "위더", TermOrigin::Manual),
            TermRule::new("Wither", "시듦", TermOrigin::Vanilla).with_scope(["effect.*"]),
        ]
    );
    // A bare list, as documents were before the wrapper.
    std::fs::write(
        &path,
        json!([{"source": "A", "target": "에이", "origin": "manual"}]).to_string(),
    )
    .unwrap();
    assert_eq!(store.load(&en_ko()).len(), 1);
    std::fs::write(&path, "{not json").unwrap();
    assert!(store.load(&en_ko()).is_empty());
    assert_eq!(store.pairs(), [en_ko()]);
}

#[test]
fn store_identity_is_source_plus_scope_and_reset_keeps_server_rows() {
    let (_dir, store) = store();
    let pair = en_ko();
    assert!(
        !store
            .upsert(&pair, TermRule::new("Wither", "위더", TermOrigin::Manual))
            .unwrap()
    );
    assert!(
        !store
            .upsert(
                &pair,
                TermRule::new("Wither", "시듦", TermOrigin::Manual).with_scope(["effect.*"])
            )
            .unwrap()
    );
    assert!(
        store
            .upsert(&pair, TermRule::new("Wither", "위더!", TermOrigin::Manual))
            .unwrap()
    );
    store.merge_extracted(&pair, [("Gear", "기어")]).unwrap();
    let mut rows = store.load(&pair);
    rows.push(TermRule::new("Stone", "돌", TermOrigin::Community));
    store.save(&pair, &rows).unwrap();
    assert_eq!(store.load(&pair)[0].target, "위더!");
    let scope = ["effect.*".to_owned()];
    assert_eq!(store.remove_count(&pair, "Wither", &scope), 1);
    assert_eq!(store.remove_count(&pair, "Wither", &[]), 1);
    assert_eq!(store.load(&pair).len(), 4, "counting deletes nothing");
    assert!(store.remove(&pair, "Wither", &scope).unwrap());
    assert_eq!(store.remove_count(&pair, "Wither", &scope), 0);
    assert!(!store.remove(&pair, "Wither", &scope).unwrap());
    assert_eq!(store.reset_count(&pair), 2);
    assert_eq!(store.reset(&pair).unwrap(), 2);
    assert_eq!(store.reset_count(&pair), 0);
    assert_eq!(
        store.load(&pair),
        [TermRule::new("Stone", "돌", TermOrigin::Community)]
    );
}

#[test]
fn store_refuses_dead_scopes_and_bad_locales() {
    let (_dir, store) = store();
    let dead = TermRule::new("Wither", "시듦", TermOrigin::Manual)
        .with_scope(["effect.*;status_effect.*"]);
    assert!(matches!(
        store.save(&en_ko(), &[dead]),
        Err(store::StoreError::InvalidKeyScope(_))
    ));
    assert!(store.path(&LangPair::new("../x", "ko_kr")).is_err());
}

#[test]
fn csv_round_trip_keeps_origin_and_scope() {
    let (_dir, store) = store();
    let pair = en_ko();
    let rows = vec![
        TermRule::new("Wither", "시듦", TermOrigin::Vanilla).with_scope(["effect.*", "status.*"]),
        TermRule::new("Say \"hi\", ok", "안녕", TermOrigin::Community),
        TermRule::new("Gear", "기어", TermOrigin::Extracted),
    ];
    store.save(&pair, &rows).unwrap();
    let text = store.export_csv(&pair);
    assert!(text.starts_with("source,target,key_scope,origin\n"));
    assert!(text.contains("effect.*;status.*"));
    let (_other_dir, other) = self::store();
    assert_eq!(other.import_csv(&pair, &text).unwrap(), 3);
    assert_eq!(other.load(&pair), rows);
}

#[test]
fn csv_import_is_lenient_and_upserts_by_identity() {
    let (_dir, store) = store();
    let pair = en_ko();
    store
        .upsert(&pair, TermRule::new("Gear", "기어", TermOrigin::Manual))
        .unwrap();
    // Headerless: source,target only, imported manual and unscoped.
    assert_eq!(
        store
            .import_csv(&pair, "Gear,톱니\r\nStone,돌\n,빈칸\n")
            .unwrap(),
        2
    );
    assert_eq!(store.load(&pair)[0].target, "톱니");
    // Old ", "-joined scopes and unknown origins still import.
    let imported = csv::terms(&csv::parse(
        "target,source,key_scope,origin\n시듦,Wither,\"effect.*, entity.*\",weird\n",
    ));
    assert_eq!(
        imported,
        [
            TermRule::new("Wither", "시듦", TermOrigin::Manual)
                .with_scope(["effect.*", "entity.*"])
        ]
    );
}

#[test]
fn run_glossary_falls_back_to_bundled_vanilla_until_a_sync_delivers_it() {
    let (_dir, store) = store();
    let pair = en_ko();
    store
        .upsert(
            &pair,
            TermRule::new("Wither", "위더(수동)", TermOrigin::Manual),
        )
        .unwrap();
    let run = store.run_glossary(&pair, true);
    assert!(run.rules().len() > 6000);
    // The hand row outranks vanilla on the same term.
    assert_eq!(
        run.terms_for(&pair, [("entity.minecraft.wither", "Wither")])[0].target,
        "위더(수동)"
    );
    assert!(
        run.terms_for(&de_ko(), [("entity.minecraft.wither", "Wither")])
            .is_empty()
    );
    let without = store.run_glossary(&pair, false);
    assert_eq!(without.rules().len(), 1);
    store
        .replace_server_rows(
            &pair,
            vec![TermRule::new("Stone", "돌", TermOrigin::Vanilla)],
        )
        .unwrap();
    assert_eq!(store.run_glossary(&pair, true).rules().len(), 2);
}

// --- community sync ---------------------------------------------------------

const BASE: &str = "https://moru.test";

#[derive(Default)]
struct FakeServer {
    routes: HashMap<String, HttpReply>,
    calls: RefCell<Vec<String>>,
}

impl FakeServer {
    fn publish(&mut self, kind: SnapshotKind, pair: &LangPair, version: &str, body: &Value) {
        let url = format!(
            "https://r2.test/{kind:?}/{}/{}/{version}.json.gz",
            pair.source, pair.target
        );
        let count = body
            .get("entries")
            .or(Some(body))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let manifest =
            json!({"version": version, "hash": "h", "size": 1, "url": url, "entry_count": count});
        self.routes.insert(
            manifest_url(BASE, kind, pair),
            HttpReply {
                status: 200,
                body: manifest.to_string().into_bytes(),
            },
        );
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(body.to_string().as_bytes()).unwrap();
        self.routes.insert(
            url,
            HttpReply {
                status: 200,
                body: gz.finish().unwrap(),
            },
        );
    }

    fn snapshot_fetches(&self) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|url| url.starts_with("https://r2.test/"))
            .count()
    }
}

impl SnapshotHttp for FakeServer {
    fn get(&self, url: &str) -> Result<HttpReply, String> {
        self.calls.borrow_mut().push(url.to_owned());
        Ok(self.routes.get(url).cloned().unwrap_or(HttpReply {
            status: 404,
            body: b"{\"error\":\"none\"}".to_vec(),
        }))
    }
}

fn glossary_body(entries: Value) -> Value {
    json!({"kind": "glossary", "lang": "ko_kr", "version": "v", "entries": entries})
}

#[test]
fn sync_replaces_server_rows_and_keeps_local_ones() {
    let (_dir, store) = store();
    let memory = Tm::open_in_memory().unwrap();
    let pair = en_ko();
    store
        .save(
            &pair,
            &[
                TermRule::new("Old", "옛", TermOrigin::Community),
                TermRule::new("Iron", "쇠", TermOrigin::Manual),
                TermRule::new("Gear", "기어", TermOrigin::Extracted),
                TermRule::new("Ancient", "고대", TermOrigin::Vanilla),
            ],
        )
        .unwrap();
    let mut server = FakeServer::default();
    server.publish(
        SnapshotKind::Glossary,
        &pair,
        "20261124000000",
        &glossary_body(json!([
            {"source": "Wither", "target": "시듦", "scope": "vanilla", "notes": null, "key_scope": ["effect.*"]},
            {"source": "Stone", "target": "돌", "scope": "global", "notes": "", "key_scope": []},
            {"source": "Legacy", "target": "레거시", "scope": "mod:jei", "notes": null},
            {"source": "", "target": "빈", "scope": "global", "notes": null, "key_scope": []}
        ])),
    );
    let report = community::sync(&server, BASE, &pair, &store, &memory).unwrap();
    let glossary = report.glossary.unwrap();
    assert!(glossary.updated);
    assert_eq!(
        (glossary.version.as_str(), glossary.merged),
        ("20261124000000", 3)
    );
    assert_eq!(report.tm, None, "nothing published is a clean no-op");
    assert_eq!(
        store.load(&pair),
        [
            TermRule::new("Iron", "쇠", TermOrigin::Manual),
            TermRule::new("Gear", "기어", TermOrigin::Extracted),
            TermRule::new("Wither", "시듦", TermOrigin::Vanilla).with_scope(["effect.*"]),
            TermRule::new("Stone", "돌", TermOrigin::Community),
            TermRule::new("Legacy", "레거시", TermOrigin::Community),
        ]
    );
}

#[test]
fn unchanged_version_fetches_only_the_manifest() {
    let (_dir, store) = store();
    let memory = Tm::open_in_memory().unwrap();
    let pair = en_ko();
    let mut server = FakeServer::default();
    let body = glossary_body(
        json!([{"source": "Stone", "target": "돌", "scope": "global", "notes": null, "key_scope": []}]),
    );
    server.publish(SnapshotKind::Glossary, &pair, "v1", &body);
    server.publish(SnapshotKind::Tm, &pair, "t1", &json!([{"entry_key": "block.minecraft.stone", "source": "Stone", "target": "돌", "pack_id": "p"}]));
    community::sync(&server, BASE, &pair, &store, &memory).unwrap();
    assert_eq!(server.snapshot_fetches(), 2);
    store
        .upsert(&pair, TermRule::new("Mine", "내 것", TermOrigin::Manual))
        .unwrap();
    let report = community::sync(&server, BASE, &pair, &store, &memory).unwrap();
    assert_eq!(
        server.snapshot_fetches(),
        2,
        "no snapshot download for an unchanged version"
    );
    assert!(!report.glossary.unwrap().updated);
    assert!(!report.tm.unwrap().updated);
    assert_eq!(store.load(&pair).len(), 2);
    // A new version is fetched again.
    server.publish(SnapshotKind::Glossary, &pair, "v2", &body);
    assert!(
        community::sync(&server, BASE, &pair, &store, &memory)
            .unwrap()
            .glossary
            .unwrap()
            .updated
    );
    assert_eq!(server.snapshot_fetches(), 3);
}

#[test]
fn tm_snapshot_lands_as_shared_community_rows() {
    let (_dir, store) = store();
    let memory = Tm::open_in_memory().unwrap();
    let pair = en_ko();
    let mut server = FakeServer::default();
    server.publish(
        SnapshotKind::Tm,
        &pair,
        "t1",
        &json!({"entries": [
            {"entry_key": "block.minecraft.stone", "source": "Stone", "target": "돌", "pack_id": "p"},
            {"entry_key": "effect.minecraft.wither", "source": "Wither", "target": "시듦", "pack_id": "p", "key_scope": ["effect.*"]},
            {"entry_key": "x", "source": "Same", "target": "Same", "pack_id": "p"}
        ]}),
    );
    let report = community::sync(&server, BASE, &pair, &store, &memory).unwrap();
    assert_eq!(report.tm.unwrap().merged, 2);
    assert_eq!(
        memory.exact(&pair, "Stone", "any-fingerprint").as_deref(),
        Some("돌")
    );
    assert_eq!(
        memory
            .lookup(&pair, "Wither", "g", "effect.minecraft.wither")
            .unwrap()
            .as_deref(),
        Some("시듦")
    );
    assert_eq!(
        memory
            .lookup(&pair, "Wither", "g", "entity.minecraft.wither")
            .unwrap(),
        None
    );
    let rows = memory.export(&pair).unwrap();
    assert!(
        rows.iter()
            .all(|row| row.origin == COMMUNITY_ORIGIN && row.glossary_version == SHARED_VERSION)
    );
    assert_eq!(
        memory
            .get_meta(&tm::shared_version_meta(&pair))
            .unwrap()
            .as_deref(),
        Some("t1")
    );
}

#[test]
fn sync_keeps_language_pairs_apart() {
    let (_dir, store) = store();
    let memory = Tm::open_in_memory().unwrap();
    let (en, de) = (en_ko(), de_ko());
    let mut server = FakeServer::default();
    server.publish(
        SnapshotKind::Glossary,
        &en,
        "same-version",
        &glossary_body(json!([{"source": "Gift", "target": "선물", "scope": "global", "notes": null, "key_scope": [], "source_lang": "en_us"}])),
    );
    server.publish(
        SnapshotKind::Glossary,
        &de,
        "same-version",
        &glossary_body(json!([
            {"source": "Gift", "target": "독", "scope": "global", "notes": null, "key_scope": [], "source_lang": "de_de"},
            // English rules never leak into another source language, nor
            // do pre-v8 rows without source_lang (they were all English).
            {"source": "Stone", "target": "돌", "scope": "vanilla", "notes": null, "key_scope": [], "source_lang": "en_us"},
            {"source": "Iron", "target": "철", "scope": "global", "notes": null, "key_scope": []}
        ])),
    );
    // A TM snapshot under the German pair must never be asked for.
    server.publish(
        SnapshotKind::Tm,
        &de,
        "t1",
        &json!([{"entry_key": "k", "source": "Gift", "target": "독", "pack_id": "p"}]),
    );
    store
        .upsert(&en, TermRule::new("Mine", "내 것", TermOrigin::Manual))
        .unwrap();

    let report = community::sync(&server, BASE, &de, &store, &memory).unwrap();
    assert_eq!(report.tm, None, "TM snapshots are English-source only");
    assert!(
        !server
            .calls
            .borrow()
            .iter()
            .any(|url| url.contains("/api/tm/"))
    );
    assert!(server.calls.borrow()[0].ends_with("/api/glossary/manifest?lang=ko_kr&source=de_de"));
    assert_eq!(
        store.load(&de),
        [TermRule::new("Gift", "독", TermOrigin::Community)]
    );
    assert_eq!(
        store.load(&en),
        [TermRule::new("Mine", "내 것", TermOrigin::Manual)],
        "the English pair is untouched"
    );

    // The same version string under another pair is still fetched.
    let report = community::sync(&server, BASE, &en, &store, &memory).unwrap();
    assert!(report.glossary.unwrap().updated);
    assert_eq!(
        store.load(&en),
        [
            TermRule::new("Mine", "내 것", TermOrigin::Manual),
            TermRule::new("Gift", "선물", TermOrigin::Community)
        ]
    );
    assert_eq!(
        store.load(&de),
        [TermRule::new("Gift", "독", TermOrigin::Community)]
    );
    assert_eq!(memory.exact(&de, "Gift", "g"), None);
}

#[test]
fn sync_errors_are_reported_not_swallowed() {
    let (_dir, store) = store();
    let memory = Tm::open_in_memory().unwrap();
    let pair = en_ko();
    let mut server = FakeServer::default();
    server.routes.insert(
        manifest_url(BASE, SnapshotKind::Glossary, &pair),
        HttpReply {
            status: 500,
            body: Vec::new(),
        },
    );
    assert!(matches!(
        community::sync(&server, BASE, &pair, &store, &memory),
        Err(community::SyncError::Status { status: 500, .. })
    ));
    server.publish(
        SnapshotKind::Glossary,
        &pair,
        "v1",
        &json!({"no": "entries"}),
    );
    assert!(matches!(
        community::sync(&server, BASE, &pair, &store, &memory),
        Err(community::SyncError::Body { .. })
    ));
    assert_eq!(
        memory.get_meta(&tm::glossary_version_meta(&pair)).unwrap(),
        None,
        "a failed merge is retried next time"
    );
    assert!(
        community::sync(
            &server,
            BASE,
            &LangPair::new("EN", "ko_kr"),
            &store,
            &memory
        )
        .is_err()
    );
}

#[test]
fn speakers_are_names_and_plurals_titles_and_parts_of_names_are_not() {
    let found = terms(&[
        ("chat.1", "[Miller]: Who goes there?"),
        ("chat.2", "[Miller]: Oh, you again."),
        ("quest.1", "Take a Pale Lamp to the cellar."),
        (
            "quest.2",
            "Two Pale Lamps are better, says the Order of Rust.",
        ),
        ("quest.3", "Join the Order of Rust at the mill."),
        ("quest.4", "Removing Lamps"),
        ("quest.5", "Removing lamps from a wall is hard."),
        ("quest.6", "Beware of the Past, for the past is long."),
        ("gui.mod.item.uses", "Lamp uses left"),
        ("gui.mod.item.more", "More lamp uses left"),
    ]);
    assert_eq!(found, ["Miller", "Order of Rust", "Pale Lamp"]);
}
