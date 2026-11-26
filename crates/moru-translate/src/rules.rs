//! Label rules: one rendering per recurring label name in a job.
//!
//! Collapsible groups, tooltips and quest lines often start many entries
//! with the same name (`Better Blockz: Iron Slate`). Batches translate
//! those entries apart and, with no definer entry for the graph to bind,
//! each batch picked its own rendering of the name. The lane settles every
//! such head once, before the first wave: from the translations the job
//! already has when they clearly agree, else in a few small calls of the
//! job's batch size. A batch holding the label is prompted with the rule,
//! and an answer that kept another rendering of the head gets the rule's
//! back.
//!
//! A rule governs the label position only: a head like `Note` must never
//! rewrite `Note Block` inside a sentence.

use std::cmp::Reverse;
use std::collections::HashMap;

use indexmap::IndexMap;
use moru_core::entry::{TranslationFiller, translation_filler};
use moru_core::glossary::filter::IndexedTerms;
use moru_core::glossary::miner::clean_text;
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::placeholder;
use serde::{Deserialize, Serialize};

use crate::sources::ruled_otherwise;

/// Rules one job settles at most, the most frequent heads first. Generic
/// labels (`Energy:`, `Tier 1:`, `Mode:`) are frequent too, so the cap leaves
/// room for every mod name a big pack heads its groups with.
pub const MAX_RULES: usize = 300;
/// Label entries a head needs across the job to get a rule.
pub const MIN_LABELS: usize = 3;
const MAX_HEAD_WORDS: usize = 4;
const MIN_HEAD_CHARS: usize = 2;
const MAX_HEAD_CHARS: usize = 40;
/// Like a graph binding, a rendering may run longer than its name.
const MAX_TARGET_CHARS: usize = 64;
const EXAMPLE_CHARS: usize = 80;

/// What the rules batch tells the model about its entries. Keeping a brand
/// is a valid answer here, so the batch never gets the unchanged retry.
pub const CONTEXT: &str = "recurring labels: each value is a name that starts many entries across the modpack as `Name: ...` (examples below); the one rendering returned for a name is used in every one of them; keeping a mod or brand name in its original form is valid";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelRule {
    /// The head as the pack spells it most often.
    pub source: String,
    pub target: String,
}

/// A head that starts enough entries to deserve a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The most frequent spelling, the first seen breaking a tie.
    pub head: String,
    /// Every spelling, most frequent first.
    pub spellings: Vec<String>,
    /// Label entries across the job, translated or not.
    pub count: usize,
    /// Of those, the entries still to translate.
    pub pending: usize,
    /// The first label entry: its file, key and source text.
    pub file: String,
    pub key: String,
    pub example: String,
}

impl Candidate {
    /// Only the job's own translations bring the head to [`MIN_LABELS`]: it
    /// copies the rendering they agree on, or gets no rule and no call.
    pub fn settled_only(&self) -> bool {
        self.pending < MIN_LABELS
    }
}

/// A label separator: `: ` in a source. A translation may also drop the
/// space before non-ASCII text (`ベター:鉄`); `12:30` and URLs never split.
fn separator(text: &str, translated: bool) -> Option<(usize, usize)> {
    text.char_indices().find_map(|(at, c)| match c {
        '：' => Some((at, c.len_utf8())),
        ':' => text[at + 1..]
            .chars()
            .next()
            .filter(|next| next.is_whitespace() || (translated && !next.is_ascii()))
            .map(|_| (at, 1)),
        _ => None,
    })
}

/// `(head, rest)` of `Head: rest` when the head can name something: one to
/// four words, 2–40 characters starting with an uppercase letter or a
/// digit, with letters and without placeholders or format codes.
pub fn label(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let (at, width) = separator(text, false)?;
    let head = text[..at].trim_end();
    let rest = text[at + width..].trim();
    let first = head.chars().next()?;
    let fits = !rest.is_empty()
        && (MIN_HEAD_CHARS..=MAX_HEAD_CHARS).contains(&head.chars().count())
        && (first.is_uppercase() || first.is_ascii_digit())
        && head.chars().any(char::is_alphabetic)
        && head.split_whitespace().count() <= MAX_HEAD_WORDS
        && !head
            .contains(|c: char| c.is_control() || matches!(c, ':' | '：' | ',' | ';' | '!' | '?'))
        && !head.ends_with('.')
        && !placeholder::has_placeholder(head);
    fits.then_some((head, rest))
}

/// Case, spacing and punctuation aside: `Better Blockz` and `BetterBlockz`
/// are one head.
pub fn normalize(head: &str) -> String {
    head.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The rules batch key of a head, `label.better_blockz`. Distinct heads
/// never share one: without its underscores it is the normalized head.
pub fn batch_key(head: &str) -> String {
    let mut key = String::from("label.");
    let mut gap = false;
    for c in head.chars() {
        if !c.is_alphanumeric() {
            gap = true;
            continue;
        }
        if gap && !key.ends_with('.') {
            key.push('_');
        }
        gap = false;
        key.extend(c.to_lowercase());
    }
    key
}

/// The rules batch's context: what the values are, one example each.
pub fn context<'a>(candidates: impl IntoIterator<Item = &'a Candidate>) -> String {
    let mut context = CONTEXT.to_owned();
    context.push_str("\nexamples:");
    for candidate in candidates {
        let example = clean_text(&candidate.example);
        context.push_str("\n- ");
        match example.char_indices().nth(EXAMPLE_CHARS) {
            Some((end, _)) => {
                context.push_str(&example[..end]);
                context.push('…');
            }
            None => context.push_str(&example),
        }
    }
    context
}

/// A usable rendering of a head: one line of at most 64 characters without
/// a placeholder; a trailing colon is dropped.
pub fn target(answer: &str) -> Option<String> {
    let answer = answer.trim().trim_end_matches([':', '：']).trim_end();
    let fits = !answer.is_empty()
        && answer.chars().count() <= MAX_TARGET_CHARS
        && !answer.contains(|c: char| c.is_control() || matches!(c, ':' | '：'))
        && !placeholder::has_placeholder(answer);
    fits.then(|| answer.to_owned())
}

/// The byte span of `X` in a translated `X: rest`, trimmed, when `X` could
/// be a rendering of a head.
pub(crate) fn translated_head(text: &str) -> Option<(usize, usize)> {
    let start = text.len() - text.trim_start().len();
    let (at, width) = separator(&text[start..], true)?;
    let at = start + at;
    let end = start + text[start..at].trim_end().len();
    let head = &text[start..end];
    (!text[at + width..].trim().is_empty() && target(head).as_deref() == Some(head))
        .then_some((start, end))
}

/// Label heads starting at least [`MIN_LABELS`] of `entries` (file, key,
/// source) and `settled` together, most frequent first, the first seen
/// breaking ties. `settled` are the source texts of rows the job already
/// has a translation of: the pack's own, an earlier version's, the
/// memory's. They count toward a head that still starts one of `entries`,
/// never make one alone; such a head deserves a rule only when they agree
/// on it (see [`Candidate::settled_only`]). `None` when stopped.
pub fn candidates<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    settled: impl IntoIterator<Item = &'a str>,
    mut stop: impl FnMut() -> bool,
) -> Option<Vec<Candidate>> {
    struct Seen<'a> {
        count: usize,
        pending: usize,
        spellings: IndexMap<&'a str, usize>,
        first: (&'a str, &'a str, &'a str),
    }
    let mut heads: IndexMap<String, Seen<'a>> = IndexMap::new();
    for (i, entry) in entries.into_iter().enumerate() {
        if i.is_multiple_of(128) && stop() {
            return None;
        }
        let Some((head, _)) = label(entry.2) else {
            continue;
        };
        let seen = heads.entry(normalize(head)).or_insert_with(|| Seen {
            count: 0,
            pending: 0,
            spellings: IndexMap::new(),
            first: entry,
        });
        seen.count += 1;
        seen.pending += 1;
        *seen.spellings.entry(head).or_default() += 1;
    }
    for (i, source) in settled.into_iter().enumerate() {
        if i.is_multiple_of(128) && stop() {
            return None;
        }
        if let Some((head, _)) = label(source)
            && let Some(seen) = heads.get_mut(&normalize(head))
        {
            seen.count += 1;
            *seen.spellings.entry(head).or_default() += 1;
        }
    }
    let mut found: Vec<Candidate> = heads
        .into_values()
        .filter(|seen| seen.count >= MIN_LABELS)
        .map(|seen| {
            let mut spellings: Vec<_> = seen.spellings.into_iter().collect();
            spellings.sort_by_key(|&(_, count)| Reverse(count));
            let (file, key, example) = seen.first;
            Candidate {
                head: spellings[0].0.to_owned(),
                spellings: spellings.into_iter().map(|(s, _)| s.to_owned()).collect(),
                count: seen.count,
                pending: seen.pending,
                file: file.to_owned(),
                key: key.to_owned(),
                example: example.to_owned(),
            }
        })
        .collect();
    found.sort_by_key(|candidate| Reverse(candidate.count));
    (!stop()).then_some(found)
}

/// Per candidate, the rendering the job's existing translations (`source,
/// translation`) give its head when at least two thirds of them agree.
/// `None` when stopped.
pub fn infer<'a>(
    candidates: &[Candidate],
    translations: impl IntoIterator<Item = (&'a str, &'a str)>,
    mut stop: impl FnMut() -> bool,
) -> Option<Vec<Option<String>>> {
    let index: HashMap<String, usize> = candidates
        .iter()
        .enumerate()
        .map(|(i, candidate)| (normalize(&candidate.head), i))
        .collect();
    let mut votes: Vec<IndexMap<&str, usize>> = vec![IndexMap::new(); candidates.len()];
    for (n, (source, translated)) in translations.into_iter().enumerate() {
        if n.is_multiple_of(128) && stop() {
            return None;
        }
        let Some((head, _)) = label(source) else {
            continue;
        };
        let (Some(&i), Some((start, end))) =
            (index.get(&normalize(head)), translated_head(translated))
        else {
            continue;
        };
        *votes[i].entry(&translated[start..end]).or_default() += 1;
    }
    Some(
        votes
            .into_iter()
            .map(|choices| {
                let total: usize = choices.values().sum();
                let (best, count) = choices.into_iter().max_by_key(|&(_, count)| count)?;
                (count * 3 >= total * 2).then(|| best.to_owned())
            })
            .collect(),
    )
}

/// A job's settled rules, found by normalized head. A row the person's own
/// glossary covers with another rendering of its head keeps that rule.
#[derive(Debug, Clone, Default)]
pub struct LabelRules {
    rules: Vec<LabelRule>,
    by_head: HashMap<String, usize>,
    own: Option<IndexedTerms>,
}

impl LabelRules {
    pub fn new(rules: Vec<LabelRule>) -> Self {
        let mut by_head = HashMap::with_capacity(rules.len());
        for (i, rule) in rules.iter().enumerate() {
            by_head.entry(normalize(&rule.source)).or_insert(i);
        }
        LabelRules {
            rules,
            by_head,
            own: None,
        }
    }

    /// Defer to `glossary`, the job's prompted rules, key by key.
    pub fn with_glossary(mut self, glossary: Option<&IndexedTerms>) -> Self {
        self.own = glossary.cloned();
        self
    }

    pub fn rules(&self) -> &[LabelRule] {
        &self.rules
    }

    fn find<'s>(&self, key: &str, source: &'s str) -> Option<(usize, &'s str)> {
        if self.rules.is_empty() {
            return None;
        }
        let (head, _) = label(source)?;
        let index = *self.by_head.get(&normalize(head))?;
        let ruled = self
            .own
            .as_ref()
            .is_some_and(|own| ruled_otherwise(own, key, head, &self.rules[index].target));
        (!ruled).then_some((index, head))
    }

    /// The rule for the label head of `source` at `key`, with the head as
    /// written there.
    pub fn rule_for<'s>(&self, key: &str, source: &'s str) -> Option<(&LabelRule, &'s str)> {
        self.find(key, source)
            .map(|(index, head)| (&self.rules[index], head))
    }

    /// The rules a batch of `(key, source)` rows is prompted with, as
    /// glossary terms: each rule once, with the batch's spellings of the head.
    pub fn terms<'s>(&self, rows: impl IntoIterator<Item = (&'s str, &'s str)>) -> Vec<TermRule> {
        let mut used: IndexMap<usize, Vec<&str>> = IndexMap::new();
        for (key, source) in rows {
            if let Some((index, head)) = self.find(key, source) {
                let spellings = used.entry(index).or_default();
                if !spellings.contains(&head) {
                    spellings.push(head);
                }
            }
        }
        used.into_iter()
            .map(|(index, spellings)| {
                let rule = &self.rules[index];
                let mut term = TermRule::new(&rule.source, &rule.target, TermOrigin::Extracted);
                term.aliases = spellings
                    .into_iter()
                    .filter(|spelling| *spelling != rule.source)
                    .map(str::to_owned)
                    .collect();
                term
            })
            .collect()
    }

    /// `translated` with the rule's rendering as its head, when the answer
    /// still reads `X: rest` and `X` is another rendering.
    pub fn repair(&self, key: &str, source: &str, translated: &str) -> Option<String> {
        let (rule, _) = self.rule_for(key, source)?;
        let (start, end) = translated_head(translated)?;
        if translated[start..end].contains(rule.target.as_str()) {
            return None;
        }
        Some(format!(
            "{}{}{}",
            &translated[..start],
            rule.target,
            &translated[end..]
        ))
    }

    /// A fresh answer with the rule's head put back. A blank or copied
    /// answer stays as it is, so the unchanged retry still redoes it.
    pub fn apply(
        &self,
        target_locale: &str,
        key: &str,
        source: &str,
        translated: String,
    ) -> String {
        match self.repair(key, source, &translated) {
            Some(fixed)
                if translation_filler(target_locale, source, &translated)
                    != Some(TranslationFiller::BlankOrCopied) =>
            {
                fixed
            }
            _ => translated,
        }
    }

    /// A label entry whose translation lacks the rule's rendering, reported
    /// in the validator's glossary wording, which the review screen reads.
    pub fn mismatch(&self, key: &str, source: &str, translated: &str) -> Option<String> {
        let (rule, head) = self.rule_for(key, source)?;
        (!translated.contains(rule.target.as_str())).then(|| {
            format!(
                "Glossary term mismatch: source has '{head}' but translation doesn't contain '{}'",
                rule.target
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LabelRule, LabelRules, MAX_TARGET_CHARS, batch_key, candidates, context, infer, label,
        normalize, target,
    };

    fn rules(pairs: &[(&str, &str)]) -> LabelRules {
        LabelRules::new(
            pairs
                .iter()
                .map(|(source, target)| LabelRule {
                    source: (*source).to_owned(),
                    target: (*target).to_owned(),
                })
                .collect(),
        )
    }

    #[test]
    fn labels_need_a_name_like_head_and_a_rest() {
        assert_eq!(
            label("Better Blockz: Iron Slate"),
            Some(("Better Blockz", "Iron Slate"))
        );
        assert_eq!(label("  Chisel： Basalt "), Some(("Chisel", "Basalt")));
        assert_eq!(
            label("3D Printers: Tier 2"),
            Some(("3D Printers", "Tier 2"))
        );
        assert_eq!(
            label("Sophisticated Storage In Motion: Barrels"),
            Some(("Sophisticated Storage In Motion", "Barrels"))
        );
        for text in [
            "Elevators",
            "Chisel:",
            "Chisel:Basalt",
            "Time 12:30",
            "see https://example.com",
            "lowercase head: rest",
            "A: single letter",
            "12: no letters",
            "One Two Three Four Five: too many words",
            "§6Energy: %s FE",
            "Hello, world: rest",
            "Is it done?: rest",
            "{player}: hello",
        ] {
            assert_eq!(label(text), None, "{text}");
        }
        assert_eq!(normalize("Better-Blockz"), normalize("better blockz"));
        assert_eq!(batch_key("Better Blockz"), "label.better_blockz");
        assert_eq!(batch_key("Mr. Crayfish's"), "label.mr_crayfish_s");
    }

    #[test]
    fn candidates_count_label_entries_job_wide_most_frequent_first() {
        let rows = [
            ("a.json", "k1", "Chisel: Basalt"),
            ("a.json", "k2", "Better Blockz: Azur"),
            ("a.json", "k3", "Chisel: Andesite"),
            ("b.json", "k1", "BetterBlockz: Bitt"),
            ("b.json", "k2", "Better Blockz: Korp"),
            ("b.json", "k3", "Chisel: Granite"),
            ("b.json", "k4", "Animal Pen: Aviaries"),
            ("b.json", "k5", "Animal Pen: Animal Pens"),
            ("b.json", "k6", "Elevators"),
            ("b.json", "k7", "Better Blockz: Hazard"),
        ];
        let found = candidates(rows, [], || false).unwrap();
        let heads: Vec<_> = found.iter().map(|c| (c.head.as_str(), c.count)).collect();
        assert_eq!(heads, [("Better Blockz", 4), ("Chisel", 3)]);
        assert_eq!(found[0].spellings, ["Better Blockz", "BetterBlockz"]);
        assert_eq!(
            (found[0].file.as_str(), found[0].key.as_str()),
            ("a.json", "k2")
        );
        let mut polls = 0;
        assert!(
            candidates(rows, [], || {
                polls += 1;
                polls > 1
            })
            .is_none()
        );
        let context = context(&found);
        assert!(context.ends_with("examples:\n- Better Blockz: Azur\n- Chisel: Basalt"));
    }

    #[test]
    fn settled_rows_count_toward_a_head_still_to_translate() {
        let rows = [
            ("a.json", "k1", "Better Blockz: Azur"),
            ("a.json", "k2", "Chisel: Basalt"),
            ("a.json", "k3", "Chisel: Granite"),
            ("a.json", "k4", "Powah: Reactor"),
            ("a.json", "k5", "Powah: Cable"),
            ("a.json", "k6", "Powah: Cell"),
        ];
        let settled = [
            "Better Blockz: Bitt",
            "BetterBlockz: Korp",
            "Better Blockz: Hazard",
            "Cabletiers: Elite",
            "Cabletiers: Mega",
            "Cabletiers: Ultra",
        ];
        let found = candidates(rows, settled, || false).unwrap();
        let heads: Vec<_> = found
            .iter()
            .map(|c| (c.head.as_str(), c.count, c.pending, c.settled_only()))
            .collect();
        // Once to translate and three times translated: a head the job's
        // own translations bring in. Twice to translate is still two;
        // translated rows alone make none.
        assert_eq!(
            heads,
            [("Better Blockz", 4, 1, true), ("Powah", 3, 3, false)]
        );
        assert_eq!(found[0].spellings, ["Better Blockz", "BetterBlockz"]);
        assert_eq!(
            (found[0].file.as_str(), found[0].key.as_str()),
            ("a.json", "k1")
        );
    }

    #[test]
    fn inference_takes_a_two_thirds_consensus_of_translated_heads() {
        let found = candidates(
            [
                ("f", "a", "Chisel: Basalt"),
                ("f", "b", "Chisel: Granite"),
                ("f", "c", "Chisel: Andesite"),
                ("f", "d", "Powah: Reactor"),
                ("f", "e", "Powah: Cable"),
                ("f", "f", "Powah: Cell"),
                ("f", "g", "Cabletiers: Elite"),
                ("f", "h", "Cabletiers: Mega"),
                ("f", "i", "Cabletiers: Ultra"),
            ],
            [],
            || false,
        )
        .unwrap();
        let known = [
            ("Chisel: Marble", "치즐: 대리석"),
            ("Chisel: Limestone", "치즐 : 석회암"),
            ("Chisel: Basalt", "끌: 현무암"),
            ("Powah: Battery", "파워: 배터리"),
            ("Powah: Cell", "Powah: 전지"),
            ("Cabletiers: Creative", "크리에이티브 케이블"),
            ("Diamond", "다이아몬드"),
        ];
        let inferred = infer(&found, known, || false).unwrap();
        assert_eq!(inferred, [Some("치즐".to_owned()), None, None]);
    }

    #[test]
    fn repair_replaces_only_a_head_that_kept_the_label_shape() {
        let rules = rules(&[("Better Blockz", "베터 블록즈"), ("Chisel", "Chisel")]);
        let repair = |source, translated| rules.repair("k", source, translated);
        assert_eq!(
            repair("Better Blockz: Iron Slate", "Better Blockz: 금속 구역 철").as_deref(),
            Some("베터 블록즈: 금속 구역 철")
        );
        assert_eq!(
            repair("BetterBlockz: Iron Slate", " 베터블록즈 : 철 슬레이트").as_deref(),
            Some(" 베터 블록즈 : 철 슬레이트")
        );
        assert_eq!(
            repair("Chisel: Basalt", "チゼル：玄武岩").as_deref(),
            Some("Chisel：玄武岩")
        );
        assert_eq!(
            repair("Chisel: Basalt", "치즐:현무암").as_deref(),
            Some("Chisel:현무암")
        );
        for (source, translated) in [
            ("Better Blockz: Iron Slate", "베터 블록즈: 철 슬레이트"),
            (
                "Better Blockz: Iron Slate",
                "철 슬레이트 (베터 블록즈): 장식",
            ),
            ("Better Blockz: Iron Slate", "철 슬레이트 - Better Blockz"),
            ("Better Blockz: Iron Slate", "Better Blockz:"),
            ("Better Blockz: Iron Slate", "§6Better Blockz: 철"),
            ("Better Blockz: Iron Slate", "1:30 철 슬레이트"),
            ("Powah: Reactor", "파워: 반응로"),
            ("Note Block", "소리 블록"),
        ] {
            assert_eq!(repair(source, translated), None, "{translated}");
        }
        assert_eq!(
            rules
                .mismatch(
                    "k",
                    "Better Blockz: Iron Slate",
                    "철 슬레이트 - Better Blockz"
                )
                .as_deref(),
            Some(
                "Glossary term mismatch: source has 'Better Blockz' but translation doesn't contain '베터 블록즈'"
            )
        );
        assert_eq!(
            rules.mismatch("k", "Better Blockz: Iron Slate", "베터 블록즈: 철"),
            None
        );
        assert_eq!(
            rules.mismatch("k", "Use the Better Blockz set", "세트"),
            None
        );
    }

    #[test]
    fn batch_terms_carry_each_rule_once_with_the_batch_spellings() {
        let rules = rules(&[("Better Blockz", "베터 블록즈"), ("Note", "참고")]);
        let terms = rules.terms(
            [
                "BetterBlockz: Azur",
                "Better Blockz: Bitt",
                "Better Blockz: Korp",
                "Note Block",
                "A note: about blocks",
            ]
            .map(|source| ("k", source)),
        );
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].source, "Better Blockz");
        assert_eq!(terms[0].aliases, ["BetterBlockz"]);
        assert_eq!(terms[0].target, "베터 블록즈");
        assert!(rules.terms([("k", "Note: read the guide")])[0].source == "Note");
    }

    /// `Charge:` heads where the person's glossary has `Charge` → 돌진 for
    /// `b.*` keys: those rows keep it; the label rule holds elsewhere.
    #[test]
    fn a_row_under_the_persons_scoped_rule_keeps_its_head() {
        use moru_core::glossary::filter::IndexedTerms;
        use moru_core::glossary::{TermOrigin, TermRule};
        let own = IndexedTerms::new(vec![
            TermRule::new("Charge", "돌진", TermOrigin::Manual).with_scope(["b.*"]),
        ]);
        let rules = rules(&[("Charge", "충전")]).with_glossary(Some(&own));
        let apply = |key, source, translated: &str| {
            rules.apply("ko_kr", key, source, translated.to_owned())
        };
        assert_eq!(apply("b.y", "Charge: Spear", "돌진: 창"), "돌진: 창");
        assert_eq!(
            apply("a.x", "Charge: Battery", "차지: 배터리"),
            "충전: 배터리"
        );
        assert!(rules.terms([("b.y", "Charge: Spear")]).is_empty());
        assert_eq!(rules.terms([("a.x", "Charge: Battery")]).len(), 1);
        assert_eq!(rules.mismatch("b.z", "Charge: Horn", "돌진: 뿔"), None);
        assert!(
            rules
                .mismatch("a.x", "Charge: Battery", "차지: 배터리")
                .is_some()
        );
    }

    #[test]
    fn targets_are_one_short_line_without_placeholders() {
        assert_eq!(target("  베터 블록즈： ").as_deref(), Some("베터 블록즈"));
        assert_eq!(target("Chisel").as_deref(), Some("Chisel"));
        for answer in ["", " : ", "베터\n블록즈", "%s 블록즈", "§6블록즈", "a:b"] {
            assert_eq!(target(answer), None, "{answer:?}");
        }
        assert!(target(&"가".repeat(MAX_TARGET_CHARS)).is_some());
        assert!(target(&"가".repeat(MAX_TARGET_CHARS + 1)).is_none());
    }
}
