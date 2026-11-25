use super::*;
use crate::placeholder::protect;

const TIP: &str = "item.simplyswords.activedefencesworditem.tooltip";
const LINE2: &str = "Regularly fires arrows at nearby";
const LINE3: &str = "enemies (Requires Arrows).";

fn tip(n: usize) -> String {
    format!("{TIP}{n}")
}

fn entries(pairs: &[(&str, &str)]) -> Entries {
    pairs
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn groups(keys: &[&str]) -> Vec<Vec<String>> {
    continuation_groups(keys.iter().copied())
}

fn keys(batch: &Entries) -> Vec<&str> {
    batch.keys().map(String::as_str).collect()
}

fn pack(entries: &Entries, batch_size: usize, max_chars: usize) -> Vec<Entries> {
    pack_batches(entries, batch_size, max_chars)
}

// --- grouping ------------------------------------------------------------------

#[test]
fn numbered_tooltip_siblings_form_one_ordered_group() {
    assert_eq!(groups(&[&tip(3), &tip(2)]), [[tip(2), tip(3)]]);
}

#[test]
fn multi_digit_ordinals_sort_numerically() {
    assert_eq!(
        groups(&[&tip(2), &tip(10), &tip(9)]),
        [[tip(2), tip(9), tip(10)]]
    );
}

#[test]
fn bracketed_ordinals_group_too() {
    assert_eq!(
        groups(&["quests[0].description[1]", "quests[0].description[0]"]),
        [["quests[0].description[0]", "quests[0].description[1]"]]
    );
}

#[test]
fn lone_and_unnumbered_keys_belong_to_no_group() {
    assert!(groups(&["item.mod.sword", &tip(1)]).is_empty());
}

#[test]
fn separator_variants_stay_in_separate_groups() {
    assert_eq!(
        groups(&["a.desc1", "a.desc2", "a.desc.1", "a.desc.2"]),
        [["a.desc1", "a.desc2"], ["a.desc.1", "a.desc.2"]]
    );
}

#[test]
fn different_stems_do_not_merge() {
    assert_eq!(
        groups(&[
            &tip(2),
            &tip(3),
            "item.mod.other.tooltip2",
            "item.mod.other.tooltip3"
        ]),
        [
            [tip(2), tip(3)],
            [
                "item.mod.other.tooltip2".into(),
                "item.mod.other.tooltip3".into()
            ]
        ]
    );
}

#[test]
fn ordinals_compare_by_value() {
    // Digits of any script, leading zeros (ties fall back to the key) and
    // ordinals beyond u64 all order by value.
    assert_eq!(
        groups(&["tip\u{664}", "tip3", "tip\u{663}"]),
        [["tip3", "tip\u{663}", "tip\u{664}"]]
    );
    assert_eq!(groups(&["a01", "a1", "a001"]), [["a001", "a01", "a1"]]);
    assert_eq!(
        groups(&["a99999999999999999999999", "a1", "a100000000000000000000"]),
        [["a1", "a100000000000000000000", "a99999999999999999999999"]]
    );
}

// --- packing -------------------------------------------------------------------

#[test]
fn entry_limit_no_longer_splits_a_run() {
    let input = entries(&[
        ("gui.mod.title", "Active Defence"),
        (&tip(2), LINE2),
        (&tip(3), LINE3),
    ]);
    assert_eq!(
        pack(&input, 2, DEFAULT_MAX_BATCH_CHARS),
        [
            entries(&[("gui.mod.title", "Active Defence")]),
            entries(&[(&tip(2), LINE2), (&tip(3), LINE3)]),
        ]
    );
}

#[test]
fn char_limit_no_longer_splits_a_run() {
    let (x, y, z) = ("x".repeat(40), "y".repeat(30), "z".repeat(30));
    let input = entries(&[("gui.mod.title", &x), (&tip(2), &y), (&tip(3), &z)]);
    assert_eq!(
        pack(&input, DEFAULT_BATCH_SIZE, 80),
        [
            entries(&[("gui.mod.title", &x)]),
            entries(&[(&tip(2), &y), (&tip(3), &z)]),
        ]
    );
}

#[test]
fn run_reaches_its_batch_in_ordinal_order() {
    let input = entries(&[(&tip(3), LINE3), (&tip(2), LINE2)]);
    let batches = pack(&input, DEFAULT_BATCH_SIZE, DEFAULT_MAX_BATCH_CHARS);
    assert_eq!(batches.len(), 1);
    assert_eq!(keys(&batches[0]), [tip(2), tip(3)]);
}

#[test]
fn scattered_run_members_are_pulled_together() {
    let input = entries(&[
        ("item.mod.a", "A"),
        (&tip(2), LINE2),
        ("item.mod.b", "B"),
        (&tip(3), LINE3),
    ]);
    let batches = pack(&input, 3, DEFAULT_MAX_BATCH_CHARS);
    assert_eq!(keys(&batches[0]), ["item.mod.a", &tip(2), &tip(3)]);
    assert_eq!(batches[1], entries(&[("item.mod.b", "B")]));
}

#[test]
fn key_set_and_values_survive_packing_exactly() {
    let input = entries(&[
        ("item.mod.a", "A"),
        (&tip(2), LINE2),
        ("item.mod.b", "B"),
        (&tip(3), LINE3),
        (&tip(4), "Cooldown applies."),
    ]);
    let batches = pack(&input, 2, DEFAULT_MAX_BATCH_CHARS);
    let mut packed: Vec<&str> = batches.iter().flat_map(keys).collect();
    assert_eq!(packed.len(), input.len());
    packed.sort();
    let mut expected: Vec<&str> = keys(&input);
    expected.sort();
    assert_eq!(packed, expected);
    assert!(batches.iter().flatten().all(|(k, v)| input[k] == *v));
}

#[test]
fn run_too_large_for_one_batch_is_chunked_in_order() {
    let input: Entries = (1..6).map(|i| (tip(i), format!("line {i}"))).collect();
    let batches = pack(&input, 2, DEFAULT_MAX_BATCH_CHARS);
    let shape: Vec<Vec<&str>> = batches.iter().map(keys).collect();
    assert_eq!(
        shape,
        [
            vec![&tip(1), &tip(2)],
            vec![&tip(3), &tip(4)],
            vec![&tip(5)]
        ]
    );
}

#[test]
fn plain_entries_keep_the_original_greedy_packing() {
    let x = "x".repeat(10);
    let input = entries(&[("alpha", &x), ("beta", &x), ("gamma", &x), ("delta", &x)]);
    let expected = [
        entries(&[("alpha", &x), ("beta", &x)]),
        entries(&[("gamma", &x), ("delta", &x)]),
    ];
    assert_eq!(pack(&input, 2, DEFAULT_MAX_BATCH_CHARS), expected);
    assert_eq!(pack(&input, DEFAULT_BATCH_SIZE, 25), expected);
}

#[test]
fn char_limit_counts_scalar_values_not_bytes() {
    // 4 Hangul syllables are 4 characters (12 UTF-8 bytes).
    let input = entries(&[("a", "가나다라"), ("b", "마바사아")]);
    assert_eq!(pack(&input, DEFAULT_BATCH_SIZE, 8).len(), 1);
}

#[test]
fn single_oversized_entry_still_forms_its_own_batch() {
    let input = entries(&[("alpha", &"x".repeat(100)), ("beta", "y")]);
    let batches = pack(&input, DEFAULT_BATCH_SIZE, 10);
    assert_eq!(batches.len(), 2);
    assert_eq!(keys(&batches[0]), ["alpha"]);
    assert_eq!(keys(&batches[1]), ["beta"]);
}

#[test]
fn empty_input_packs_to_nothing() {
    assert!(pack(&Entries::new(), DEFAULT_BATCH_SIZE, DEFAULT_MAX_BATCH_CHARS).is_empty());
}

fn labels(n: usize) -> Entries {
    (0..n)
        .map(|i| (format!("tab.{i}.label"), format!("Item {i}")))
        .collect()
}

fn sizes(batches: &[Entries]) -> Vec<usize> {
    batches.iter().map(Entries::len).collect()
}

#[test]
fn compact_labels_double_only_the_count_and_keep_aliases() {
    let mut input = labels(121);
    input.insert("alias".into(), "Item 0".into());
    let plan = |compact| {
        plan_wave(
            &input,
            DEFAULT_BATCH_SIZE,
            DEFAULT_MAX_BATCH_CHARS,
            compact,
            || false,
        )
        .unwrap()
    };
    let (normal, aliases) = plan(None);
    let (compact, compact_aliases) = plan(Some(&input));
    assert_eq!(sizes(&normal), [30, 30, 30, 30, 1]);
    assert_eq!(sizes(&compact), [60, 60, 1]);
    assert_eq!(compact_aliases, aliases);
    assert_eq!(compact_aliases["alias"], "tab.0.label");
    assert!(compact.iter().flatten().eq(normal.iter().flatten()));
}

#[test]
fn long_keys_or_text_never_join_a_widened_batch_even_when_protected() {
    for (key, raw, protected) in [
        ("giant".repeat(1000), "Code".into(), "Code".into()),
        ("escaped".into(), "\u{1}".repeat(12), "\u{1}".repeat(12)),
        ("\\\"".repeat(25), "Hint".into(), "Hint".into()),
        (
            "chapter".into(),
            "Long text ".repeat(20),
            "Long text ".repeat(20),
        ),
        ("protected".into(), "Command ".repeat(100), "{{CMD}}".into()),
    ] {
        for index in [0, 29, 30] {
            let mut entries = labels(30);
            entries.shift_insert(index, key.clone(), protected.clone());
            let mut originals = entries.clone();
            originals[&key] = raw.clone();
            let (batches, _) = plan_wave(&entries, 30, 8000, Some(&originals), || false).unwrap();
            assert_eq!(sizes(&batches), [30, 1], "{key} at {index}");
        }
    }
}

#[test]
fn compact_budget_counts_json_escapes_and_multibyte_text_and_respects_max_chars() {
    let input: Entries = (0..90)
        .map(|i| {
            (
                format!("tab.\\{i:02}.label"),
                format!("雪雪雪雪雪雪\0{i:02}"),
            )
        })
        .collect();
    let (k, v) = input.first().unwrap();
    let json_bytes = |s: &str| serde_json::to_string(s).unwrap().len() - 2;
    let per_row = 8 + json_bytes(k) + 3 * json_bytes(v);
    let per_batch = COMPACT_BATCH_BYTES / per_row;
    assert!((31..60).contains(&per_batch));
    let (batches, _) = plan_wave(&input, 30, 8000, Some(&input), || false).unwrap();
    assert_eq!(sizes(&batches), [per_batch, per_batch, 90 - 2 * per_batch]);
    let (small, _) = plan_wave(&input, 30, v.chars().count() * 4, Some(&input), || false).unwrap();
    assert_eq!(small[0].len(), 4);
    assert!(small.iter().all(|b| b.len() <= 4));
}

#[test]
fn compact_boundaries_keep_continuations_whole_and_in_ordinal_order() {
    let mut input = labels(58);
    for n in [3, 1, 2] {
        input.insert(tip(n), format!("Line {n}"));
    }
    let (batches, _) = plan_wave(&input, 30, 8000, Some(&input), || false).unwrap();
    assert_eq!(sizes(&batches), [58, 3]);
    assert_eq!(keys(&batches[1]), [tip(1), tip(2), tip(3)]);
}

// --- dedup ---------------------------------------------------------------------

#[test]
fn repeated_text_collapses_onto_the_first_key() {
    let (unique, aliases) = dedup_entries(&entries(&[
        ("attribute.mod.health", "Health"),
        ("gui.mod.health", "Health"),
        ("attribute.mod.speed", "Speed"),
        ("tooltip.mod.health", "Health"),
    ]));
    assert_eq!(
        unique,
        entries(&[
            ("attribute.mod.health", "Health"),
            ("attribute.mod.speed", "Speed")
        ])
    );
    assert_eq!(
        aliases,
        entries(&[
            ("gui.mod.health", "attribute.mod.health"),
            ("tooltip.mod.health", "attribute.mod.health"),
        ])
    );
}

#[test]
fn unique_keeps_input_order_so_packing_is_unchanged() {
    let (unique, _) = dedup_entries(&entries(&[("c", "3"), ("a", "1"), ("b", "2"), ("d", "1")]));
    assert_eq!(keys(&unique), ["c", "a", "b"]);
}

#[test]
fn distinct_texts_are_left_alone() {
    let input = entries(&[("a", "Health"), ("b", "Speed")]);
    assert_eq!(dedup_entries(&input), (input, IndexMap::new()));
}

#[test]
fn empty_input_collapses_to_nothing() {
    assert_eq!(
        dedup_entries(&Entries::new()),
        (Entries::new(), IndexMap::new())
    );
}

#[test]
fn every_key_survives_as_unique_or_alias() {
    let input: Entries = (0..9)
        .map(|i| (format!("k{i}"), format!("text {}", i % 3)))
        .collect();
    let (unique, aliases) = dedup_entries(&input);
    assert_eq!(unique.len() + aliases.len(), input.len());
    assert!(
        input
            .keys()
            .all(|k| unique.contains_key(k) != aliases.contains_key(k))
    );
    assert!(aliases.iter().all(|(dup, rep)| unique[rep] == input[dup]));
}

#[test]
fn protection_makes_differently_coded_texts_share_one_call() {
    let gold = protect("§6Gold");
    let green = protect("§aGold");
    assert_eq!(gold.protected, "{{COLOR}}Gold");
    assert_eq!(green.protected, gold.protected);

    let (unique, aliases) = dedup_entries(&entries(&[
        ("item.a.name", &gold.protected),
        ("item.b.name", &green.protected),
    ]));
    assert_eq!(keys(&unique), ["item.a.name"]);
    assert_eq!(aliases, entries(&[("item.b.name", "item.a.name")]));

    let translated = expand_aliases(&entries(&[("item.a.name", "{{COLOR}}금")]), &aliases);
    assert_eq!(gold.restore(&translated["item.a.name"]).unwrap(), "§6금");
    assert_eq!(green.restore(&translated["item.b.name"]).unwrap(), "§a금");
}

#[test]
fn a_continuation_run_member_is_never_merged_away() {
    let input = entries(&[("gui.mod.hint", LINE2), (&tip(2), LINE2), (&tip(3), LINE3)]);
    assert_eq!(dedup_entries(&input), (input, IndexMap::new()));
}

#[test]
fn a_run_member_never_becomes_a_representative() {
    let input = entries(&[
        (&tip(2), "Deals bonus damage"),
        (&tip(3), "to undead enemies."),
        ("gui.mod.hint", "Deals bonus damage"),
    ]);
    assert_eq!(dedup_entries(&input), (input, IndexMap::new()));
}

#[test]
fn two_runs_sharing_a_line_stay_separate() {
    let input = entries(&[
        (&tip(2), "Grants a shield when"),
        (&tip(3), "you block an attack."),
        ("item.mod.other.tooltip2", "Grants a shield when"),
        ("item.mod.other.tooltip3", "you are struck by lightning."),
    ]);
    assert_eq!(dedup_entries(&input), (input, IndexMap::new()));
}

#[test]
fn dedup_leaves_continuation_groups_packable() {
    let input = entries(&[
        ("gui.mod.a", "Health"),
        ("gui.mod.b", "Health"),
        (&tip(2), LINE2),
        (&tip(3), LINE3),
    ]);
    let (unique, _) = dedup_entries(&input);
    assert_eq!(
        continuation_groups(unique.keys().map(String::as_str)),
        [[tip(2), tip(3)]]
    );
    assert_eq!(
        pack(&unique, 2, DEFAULT_MAX_BATCH_CHARS),
        [
            entries(&[("gui.mod.a", "Health")]),
            entries(&[(&tip(2), LINE2), (&tip(3), LINE3)]),
        ]
    );
}

// --- expand_aliases ------------------------------------------------------------

#[test]
fn expand_aliases_gives_each_occurrence_the_translation() {
    let aliases = entries(&[("gui.mod.health", "attribute.mod.health")]);
    let results = entries(&[
        ("attribute.mod.health", "체력"),
        ("attribute.mod.speed", "속도"),
    ]);
    assert_eq!(
        expand_aliases(&results, &aliases),
        entries(&[
            ("attribute.mod.health", "체력"),
            ("attribute.mod.speed", "속도"),
            ("gui.mod.health", "체력"),
        ])
    );
}

#[test]
fn expand_aliases_carries_failure_reasons_too() {
    let aliases = entries(&[("gui.mod.health", "attribute.mod.health")]);
    let failed: IndexMap<String, Vec<&str>> = [(
        "attribute.mod.health".to_owned(),
        vec!["placeholder mismatch"],
    )]
    .into_iter()
    .collect();
    let expanded = expand_aliases(&failed, &aliases);
    assert_eq!(expanded["gui.mod.health"], ["placeholder mismatch"]);
    assert_eq!(expanded.len(), 2);
}

#[test]
fn an_alias_of_a_missing_representative_stays_missing() {
    let aliases = entries(&[("gui.mod.health", "attribute.mod.health")]);
    let results = entries(&[("other", "값")]);
    assert_eq!(expand_aliases(&results, &aliases), results);
}

#[test]
fn expand_aliases_does_not_mutate_its_input() {
    let results = entries(&[("a", "가")]);
    let _ = expand_aliases(&results, &entries(&[("b", "a")]));
    assert_eq!(results, entries(&[("a", "가")]));
}

#[test]
fn dedup_removes_whole_batches_from_the_dispatch() {
    let input: Entries = (0..60)
        .map(|i| (format!("quest.{i}.title"), format!("Objective {}", i % 3)))
        .collect();
    let before = pack(&input, DEFAULT_BATCH_SIZE, DEFAULT_MAX_BATCH_CHARS);
    let (unique, aliases) = dedup_entries(&input);
    let after = pack(&unique, DEFAULT_BATCH_SIZE, DEFAULT_MAX_BATCH_CHARS);
    assert_eq!(before.len(), 2);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].len(), 3);
    assert_eq!(aliases.len(), 57);
    let dispatched: IndexMap<String, &str> = after
        .iter()
        .flat_map(|b| b.keys())
        .map(|k| (k.clone(), "번역"))
        .collect();
    let expanded = expand_aliases(&dispatched, &aliases);
    assert!(input.keys().all(|k| expanded.contains_key(k)));
    assert_eq!(expanded.len(), input.len());
}
