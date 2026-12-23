use moru_core::glossary::{TermOrigin, TermRule};

use super::*;
use crate::terms::{Ledger, LedgerEntry, LedgerOrigin};

fn entry(
    source: &str,
    rendering: Option<&str>,
    scope: &[&str],
    origin: LedgerOrigin,
) -> LedgerEntry {
    LedgerEntry {
        source: source.into(),
        rendering: rendering.map(str::to_owned),
        key_scope: scope.iter().map(|s| (*s).to_owned()).collect(),
        note: None,
        origin,
        version: 1,
    }
}

fn ledger(entries: Vec<LedgerEntry>) -> Ledger {
    let mut ledger = Ledger::default();
    ledger.apply(entries);
    ledger
}

const CREATE: &str = "mods/create.jar!/assets/create/lang/en_us.json";
const QUESTS: &str = "config/ftbquests/quests/chapters/intro.snbt";
const BOOK: &str = "mods/guide.jar!/assets/guide/patchouli_books/guide/en_us/entries/start.json";

fn row<'a>(file: &'a str, key: &'a str, text: &'a str) -> SourceRow<'a> {
    SourceRow { file, key, text }
}

fn picked(ledger: &Ledger, rows: Vec<SourceRow<'_>>, glossary: &[TermRule]) -> Vec<Proposal> {
    pick(ledger, rows, glossary, "ko_kr", || false).unwrap()
}

#[test]
fn picks_decisions_used_in_three_keys_or_two_files_most_used_first() {
    let ledger = ledger(vec![
        entry(
            "Sunken Shrine",
            Some("가라앉은 성지"),
            &[],
            LedgerOrigin::Curated,
        ),
        entry("Storm Hammer", Some("폭풍 망치"), &[], LedgerOrigin::Answer),
        entry("Gate Key", Some("관문 열쇠"), &[], LedgerOrigin::Curated),
    ]);
    let rows = vec![
        row(CREATE, "item.create.shrine_map", "Map to the Sunken Shrine"),
        row(CREATE, "tooltip.create.shrine", "Found in a Sunken Shrine."),
        row(
            CREATE,
            "advancement.create.shrine",
            "Enter the sunken shrine",
        ),
        row(CREATE, "item.create.storm_hammer", "Storm Hammer"),
        row(QUESTS, "quest.intro.title", "Forge a Storm Hammer"),
        // Two keys of one file: not enough.
        row(CREATE, "item.create.gate_key", "Gate Key"),
        row(CREATE, "tooltip.create.gate_key", "Opens with a Gate Key"),
    ];
    let picks = picked(&ledger, rows, &[]);
    assert_eq!(
        picks
            .iter()
            .map(|p| (p.source.as_str(), p.uses, p.files))
            .collect::<Vec<_>>(),
        [("Sunken Shrine", 3, 1), ("Storm Hammer", 2, 2)]
    );
    let shrine = &picks[0];
    assert_eq!(shrine.target, "가라앉은 성지");
    assert_eq!(shrine.origin, ProposalOrigin::Model);
    assert_eq!(
        shrine.keys,
        [
            "item.create.shrine_map",
            "tooltip.create.shrine",
            "advancement.create.shrine"
        ]
    );
    assert_eq!(shrine.mod_id.as_deref(), Some("create"));
    // A quest file names no namespace; the jar's lang file does.
    assert_eq!(picks[1].mod_id.as_deref(), Some("create"));
}

#[test]
fn two_files_of_one_mod_count_as_two_files() {
    let ledger = ledger(vec![entry(
        "Ether Gem",
        Some("에테르 보석"),
        &[],
        LedgerOrigin::Curated,
    )]);
    let rows = vec![
        row(BOOK, "entries.start.text", "Hold an Ether Gem"),
        row(
            "mods/guide.jar!/assets/guide/patchouli_books/guide/en_us/entries/gems.json",
            "entries.gems.title",
            "Ether Gem",
        ),
    ];
    let picks = picked(&ledger, rows, &[]);
    assert_eq!(picks.len(), 1);
    assert_eq!((picks[0].uses, picks[0].files), (2, 2));
    assert_eq!(picks[0].mod_id.as_deref(), Some("guide"));
}

#[test]
fn only_the_models_own_readings_are_picked() {
    let ledger = ledger(vec![
        // Label rules and the person's settled questions are not the model's.
        entry(
            "Better Blockz",
            Some("베터 블록즈"),
            &[],
            LedgerOrigin::Rule,
        ),
        entry("Iron Lord", Some("강철 군주"), &[], LedgerOrigin::User),
        // Keeping the source proposes nothing.
        entry("Create", None, &[], LedgerOrigin::Answer),
        // The game, moru.gg and the person's glossary already read these.
        entry("Nether Star", Some("네더의 별"), &[], LedgerOrigin::Curated),
        entry("Brass Ingot", Some("황동 괴"), &[], LedgerOrigin::Curated),
        entry(
            "Ender Pouch",
            Some("엔더 주머니"),
            &[],
            LedgerOrigin::Curated,
        ),
        // An alias of the person's rule is theirs too.
        entry("Soul Jar", Some("영혼 병"), &[], LedgerOrigin::Curated),
        // Only this one is.
        entry("Void Lantern", Some("공허 랜턴"), &[], LedgerOrigin::Answer),
    ]);
    let glossary = [
        TermRule::new("Nether Star", "네더의 별", TermOrigin::Vanilla),
        TermRule::new("brass ingot", "황동 주괴", TermOrigin::Community),
        TermRule::new("Ender Pouch", "엔더 가방", TermOrigin::Manual),
        TermRule {
            aliases: vec!["Soul Jar".into()],
            ..TermRule::new("Soul Jars", "영혼 병들", TermOrigin::Manual)
        },
        // A curated reading saved with the job is still the model's.
        TermRule::new("Void Lantern", "공허 랜턴", TermOrigin::Extracted),
    ];
    let texts = [
        "Better Blockz",
        "Iron Lord",
        "Create",
        "Nether Star",
        "Brass Ingot",
        "Ender Pouch",
        "Soul Jar",
        "Void Lantern",
    ];
    let keys: Vec<String> = (0..3).map(|n| format!("tooltip.create.k{n}")).collect();
    let rows: Vec<SourceRow<'_>> = keys
        .iter()
        .flat_map(|key| texts.iter().map(move |text| row(CREATE, key, text)))
        .collect();
    let picks = picked(&ledger, rows, &glossary);
    assert_eq!(
        picks.iter().map(|p| p.source.as_str()).collect::<Vec<_>>(),
        ["Void Lantern"]
    );
}

#[test]
fn a_scoped_decision_counts_only_keys_its_scope_covers() {
    let ledger = ledger(vec![
        entry("Wither", Some("시듦"), &["effect.*"], LedgerOrigin::Answer),
        entry("Wither", Some("위더"), &["entity.*"], LedgerOrigin::Answer),
    ]);
    let rows = vec![
        row(CREATE, "effect.create.wither", "Wither"),
        row(CREATE, "effect.create.wither_long", "Wither"),
        row(CREATE, "effect.create.wither_strong", "Wither"),
        row(CREATE, "entity.create.wither_boss", "Wither"),
        row(CREATE, "gui.create.wither", "Wither"),
    ];
    let picks = picked(&ledger, rows, &[]);
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].target, "시듦");
    assert_eq!(picks[0].key_scope, ["effect.*"]);
    assert_eq!(picks[0].uses, 3);
}

#[test]
fn evidence_keeps_five_short_distinct_keys() {
    let ledger = ledger(vec![entry(
        "Mana Pool",
        Some("마나 웅덩이"),
        &[],
        LedgerOrigin::Curated,
    )]);
    let long = format!("tooltip.create.{}", "x".repeat(200));
    let keys: Vec<String> = (0..8).map(|n| format!("tooltip.create.pool{n}")).collect();
    let mut rows = vec![row(CREATE, &long, "Mana Pool")];
    rows.extend(keys.iter().map(|key| row(CREATE, key, "A Mana Pool")));
    // The same key in another file is one more use, not another key.
    rows.push(row(QUESTS, &keys[0], "Mana Pool"));
    let picks = picked(&ledger, rows, &[]);
    assert_eq!(picks[0].uses, 10);
    assert_eq!(picks[0].files, 2);
    assert_eq!(picks[0].keys, &keys[..5]);
}

#[test]
fn decisions_moru_gg_refuses_are_never_picked() {
    let ledger = ledger(vec![
        entry("Gear %s", Some("기어 %s"), &[], LedgerOrigin::Curated),
        entry(
            "Copper Coil",
            Some("Copper Coil"),
            &[],
            LedgerOrigin::Curated,
        ),
        entry(
            "Iron Plate",
            Some("Iron Plate II"),
            &[],
            LedgerOrigin::Answer,
        ),
        entry(
            "Quest Book",
            Some("퀘스트 책"),
            &["quest:book"],
            LedgerOrigin::Answer,
        ),
    ]);
    let rows: Vec<SourceRow<'_>> = ["a", "b", "c"]
        .iter()
        .flat_map(|key| {
            ["Gear %s", "Copper Coil", "Iron Plate", "Quest Book"]
                .into_iter()
                .map(move |text| row(CREATE, key, text))
        })
        .collect();
    assert!(picked(&ledger, rows, &[]).is_empty());
}

#[test]
fn refusals_mirror_the_server() {
    let ok = |source: &str, target: &str| refusal(source, target, &[], "ko_kr");
    assert_eq!(ok("Sunken Shrine", "가라앉은 성지"), None);
    assert_eq!(ok("  Sunken Shrine\u{feff}", " 가라앉은 성지 "), None);
    assert_eq!(ok("Shrine", "   "), Some(Refusal::Empty));
    // UTF-16 units: 32 astral characters are 64 units, 33 are 66.
    assert_eq!(ok("Gem", &format!("보{}", "😀".repeat(31))), None);
    assert_eq!(ok("Gem", &"😀".repeat(33)), Some(Refusal::TooLong));
    assert_eq!(ok(&"a".repeat(65), "보석"), Some(Refusal::TooLong));
    assert_eq!(ok("Gem", "보\u{200b}석"), Some(Refusal::ControlChars));
    assert_eq!(ok("Gem\n", "보석\t"), None);
    assert_eq!(ok("Gem\nStone", "보석"), Some(Refusal::ControlChars));
    for url in ["https://x", "www.moru", "moru.gg", "보석moru.GG"] {
        assert_eq!(ok("Gem", url), Some(Refusal::Url), "{url}");
    }
    assert_eq!(ok("Gem", "보석 moru.gga"), None);
    assert_eq!(ok("§aGem", "보석"), Some(Refusal::FormatCode));
    for placeholder in [
        "%s 보석",
        "%1$d 보석",
        "%.2f 보석",
        "{0} 보석",
        "{name} 보석",
        "${x} 보석",
    ] {
        assert_eq!(
            ok("Gem", placeholder),
            Some(Refusal::Placeholder),
            "{placeholder}"
        );
    }
    assert_eq!(ok("Gem", "100% 보석"), None);
    assert_eq!(ok("Gem", "{보석}"), None);
    assert_eq!(ok("TNT", "tnt"), Some(Refusal::SameAsSource));
    assert_eq!(ok("Gem", "Gem Stone"), Some(Refusal::WrongScript));
    assert_eq!(ok("Gem", "젬 Stone"), None);
    let scope = |patterns: Vec<String>| refusal("Gem", "보석", &patterns, "ko_kr");
    assert_eq!(scope(vec!["item.*".into(), " ".into()]), None);
    assert_eq!(
        scope(vec!["item..gem".into()]),
        Some(Refusal::InvalidKeyScope)
    );
    assert_eq!(
        scope(vec!["quest:gem".into()]),
        Some(Refusal::InvalidKeyScope)
    );
    assert_eq!(
        scope((0..21).map(|n| format!("item.k{n}")).collect()),
        Some(Refusal::InvalidKeyScope)
    );
}

#[test]
fn the_target_language_decides_the_script() {
    let script = |target: &str, lang: &str| refusal("Gem", target, &[], lang).is_none();
    assert!(script("ジェム", "ja_jp"));
    assert!(script("宝石", "ja_jp"));
    assert!(script("宝石", "zh_cn"));
    assert!(!script("보석", "zh_tw"));
    assert!(script("Edelstein", "de_de"));
    assert!(script("Самоцвет", "ru_ru"));
    assert!(!script("Samotsvet", "ru_ru"));
    // A script subtag decides over the language.
    assert!(script("Kamień", "be_latn"));
    assert!(!script("Камень", "be_latn"));
    assert!(script("Dragulj", "sr_cs"));
    assert!(script("Драгуљ", "sr_sp"));
    // Upside-down English and languages without a known script take any letter.
    assert!(script("ɯǝƃ", "en_ud"));
    assert!(script("ꯃꯅꯤ", "mni_in"));
    assert!(!script("123", "mni_in"));
}

#[test]
fn a_review_fix_goes_unless_refused_vanilla_or_already_shipped() {
    let glossary = [
        TermRule::new("Nether Star", "네더의 별", TermOrigin::Vanilla),
        TermRule::new("Brass Ingot", "황동 주괴", TermOrigin::Community),
    ];
    let fix = |source: &str, target: &str| {
        review_fix(
            source,
            target,
            &[],
            [(CREATE, "item.create.x")],
            &glossary,
            "ko_kr",
        )
    };
    assert_eq!(fix("Gear %s", "기어 %s"), None);
    assert_eq!(fix("nether star", "네더 별"), None);
    assert_eq!(fix("brass ingot", "황동 주괴"), None);
    // Another reading than moru.gg's is the person's vote.
    let contest = fix("Brass Ingot", "황동 괴").unwrap();
    assert_eq!(contest.origin, ProposalOrigin::Review);
    assert_eq!((contest.uses, contest.files), (1, 1));
    assert_eq!(contest.keys, ["item.create.x"]);
    assert_eq!(contest.mod_id.as_deref(), Some("create"));
    // From chat, with no rows and an untidy scope.
    let chat = review_fix(
        " Mana Pool ",
        "마나 웅덩이",
        &["item.*".into(), " block.* ".into(), "item.*".into()],
        [],
        &glossary,
        "ko_kr",
    )
    .unwrap();
    assert_eq!(chat.source, "Mana Pool");
    assert_eq!(chat.key_scope, ["block.*", "item.*"]);
    assert_eq!((chat.uses, chat.files, chat.mod_id), (0, 0, None));
}

#[test]
fn a_batch_puts_fixes_first_one_per_term_and_holds_two_hundred() {
    let proposal = |source: &str, target: &str, origin| Proposal {
        source: source.into(),
        target: target.into(),
        key_scope: Vec::new(),
        origin,
        uses: 0,
        files: 0,
        keys: Vec::new(),
        mod_id: None,
    };
    let fixes = vec![proposal("Brass Ingot", "황동 괴", ProposalOrigin::Review)];
    let mut picks = vec![
        proposal("brass ingot", "황동 주괴", ProposalOrigin::Model),
        proposal("Sunken Shrine", "가라앉은 성지", ProposalOrigin::Model),
    ];
    picks.extend((0..300).map(|n| proposal(&format!("Term {n}"), "용어", ProposalOrigin::Model)));
    let terms = batch(fixes, picks);
    assert_eq!(terms.len(), MAX_BATCH);
    assert_eq!(
        (terms[0].target.as_str(), terms[0].origin),
        ("황동 괴", ProposalOrigin::Review)
    );
    assert_eq!(terms[1].source, "Sunken Shrine");
    assert_eq!(
        terms
            .iter()
            .filter(|p| p.source.eq_ignore_ascii_case("brass ingot"))
            .count(),
        1
    );
}

#[test]
fn namespaces_come_from_asset_and_data_folders() {
    assert_eq!(namespace(CREATE), Some("create"));
    assert_eq!(
        namespace("kubejs/assets/kubejs/lang/en_us.json"),
        Some("kubejs")
    );
    assert_eq!(
        namespace("datapacks/x.zip!/data/mypack/loot/chest.json"),
        Some("mypack")
    );
    assert_eq!(namespace(QUESTS), None);
    assert_eq!(namespace("assets/en_us.json"), None);
    assert_eq!(namespace("assets/Bad Space/lang/en_us.json"), None);
}

#[test]
fn a_stop_interrupts_the_count() {
    let ledger = ledger(vec![entry(
        "Mana Pool",
        Some("마나 웅덩이"),
        &[],
        LedgerOrigin::Curated,
    )]);
    let rows = vec![row(CREATE, "a", "Mana Pool")];
    assert!(pick(&ledger, rows, &[], "ko_kr", || true).is_none());
}
