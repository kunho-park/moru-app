//! Which rules reach one batch's prompt.
//!
//! A rule is relevant when one of its surfaces occurs in the batch text: a
//! single-word surface as a whole word, a multi-word one between word
//! boundaries. On top of that:
//!
//! 1. Origins: when several rules give the same source term (same key
//!    scope) different readings, only the highest [`TermOrigin::precedence`]
//!    survives — vanilla, then community, then manual, then extracted; list
//!    order breaks ties.
//! 2. Key scope, per key: a rule on a surface some scoped rule also claims
//!    must win the precedence contest of [`TermRule::scope_rank`] for at
//!    least one batch key whose text holds that surface. A scoped rule
//!    covering the key beats an unscoped one, the more specific scope beats
//!    the broader one, and on a full tie the rule listed first wins.
//!
//! [`TermOrigin::precedence`]: super::TermOrigin::precedence

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use super::TermRule;

static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w+").expect("word pattern"));
static SINGLE_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A\w+\z").expect("single word pattern"));

/// The rules the batch `texts` (`key -> source text`) is prompted with, in
/// their input order.
pub fn select_terms<K, V>(
    rules: &[TermRule],
    texts: impl IntoIterator<Item = (K, V)>,
) -> Vec<TermRule>
where
    K: AsRef<str>,
    V: AsRef<str>,
{
    let texts: Vec<(String, String)> = texts
        .into_iter()
        .map(|(key, text)| (key.as_ref().to_owned(), text.as_ref().to_lowercase()))
        .collect();
    select_indices(rules, &texts)
        .into_iter()
        .map(|index| rules[index].clone())
        .collect()
}

fn select_indices(rules: &[TermRule], texts: &[(String, String)]) -> Vec<usize> {
    if rules.is_empty() || texts.is_empty() {
        return Vec::new();
    }
    let candidates = resolve_origins(rules);
    let combined = texts
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let matched = match_surfaces(rules, &candidates, &combined);
    resolve_key_scopes(rules, &matched, texts)
}

/// Indices of the rules left after the origin contest: per (source term,
/// key scope), the highest-precedence origin's rules. Same-origin rows with
/// different targets all stay, as two hand rows always did.
fn resolve_origins(rules: &[TermRule]) -> Vec<usize> {
    let mut best: HashMap<(String, &[String]), u8> = HashMap::new();
    for rule in rules {
        let identity = (rule.source.to_lowercase(), rule.key_scope.as_slice());
        let rank = rule.origin.precedence();
        best.entry(identity)
            .and_modify(|seen| *seen = (*seen).max(rank))
            .or_insert(rank);
    }
    let mut seen_targets: HashSet<(String, &[String], &str)> = HashSet::new();
    (0..rules.len())
        .filter(|&index| {
            let rule = &rules[index];
            let source = rule.source.to_lowercase();
            let wins =
                best[&(source.clone(), rule.key_scope.as_slice())] == rule.origin.precedence();
            // An identical reading listed twice reaches the prompt once.
            wins && seen_targets.insert((source, rule.key_scope.as_slice(), rule.target.as_str()))
        })
        .collect()
}

/// Matched rule index -> the lowercased surfaces it matched on.
fn match_surfaces(
    rules: &[TermRule],
    candidates: &[usize],
    combined: &str,
) -> BTreeMap<usize, Vec<String>> {
    let words: HashSet<&str> = WORD_RE.find_iter(combined).map(|m| m.as_str()).collect();
    let mut matched: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut multi_word: HashMap<String, Vec<usize>> = HashMap::new();
    for &index in candidates {
        for surface in rules[index].surfaces() {
            let lowered = surface.to_lowercase();
            if SINGLE_WORD_RE.is_match(&lowered) {
                if words.contains(lowered.as_str()) {
                    push_unique(matched.entry(index).or_default(), lowered);
                }
            } else if combined.contains(&lowered) {
                multi_word.entry(lowered).or_default().push(index);
            }
        }
    }
    if !multi_word.is_empty() {
        let mut surfaces: Vec<&String> = multi_word.keys().collect();
        surfaces.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        let alternation = surfaces
            .iter()
            .map(|surface| regex::escape(surface))
            .collect::<Vec<_>>()
            .join("|");
        let pattern =
            Regex::new(&format!(r"\b(?:{alternation})\b")).expect("escaped surfaces compile");
        for hit in pattern.find_iter(combined) {
            if let Some(indices) = multi_word.get(hit.as_str()) {
                for &index in indices {
                    push_unique(matched.entry(index).or_default(), hit.as_str().to_owned());
                }
            }
        }
    }
    matched
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

/// Apply per-key scope precedence to the text-matched rules. Rules on no
/// scoped surface pass untouched, so an unscoped glossary gets exactly the
/// text match.
fn resolve_key_scopes(
    rules: &[TermRule],
    matched: &BTreeMap<usize, Vec<String>>,
    texts: &[(String, String)],
) -> Vec<usize> {
    // Surface -> rules matched on it, ascending.
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (&index, surfaces) in matched {
        for surface in surfaces {
            groups.entry(surface.as_str()).or_default().push(index);
        }
    }
    let scoped: BTreeSet<&str> = groups
        .iter()
        .filter(|(_, members)| members.iter().any(|&i| !rules[i].key_scope.is_empty()))
        .map(|(surface, _)| *surface)
        .collect();
    if scoped.is_empty() {
        return matched.keys().copied().collect();
    }
    // A rule that matched on an uncontested surface keeps matching on text.
    let mut survivors: BTreeSet<usize> = matched
        .iter()
        .filter(|(_, surfaces)| surfaces.iter().any(|s| !scoped.contains(s.as_str())))
        .map(|(&index, _)| index)
        .collect();
    for surface in scoped {
        let members = &groups[surface];
        let surface_re = Regex::new(&format!(r"\b{}\b", regex::escape(surface)))
            .expect("escaped surface compiles");
        for (key, text) in texts {
            if !surface_re.is_match(text) {
                continue;
            }
            let mut best: Option<((usize, usize), usize)> = None;
            for &index in members {
                if let Some(rank) = rules[index].scope_rank(key) {
                    // Strict >: the earlier rule wins a tie.
                    if best.is_none_or(|(best_rank, _)| rank > best_rank) {
                        best = Some((rank, index));
                    }
                }
            }
            if let Some((_, index)) = best {
                survivors.insert(index);
            }
        }
    }
    survivors.into_iter().collect()
}

/// The rules as the prompt's glossary section, in v1's wording, each line
/// noted `user glossary ({origin})` as v1 noted store-loaded rules.
pub fn render_terms(rules: &[TermRule]) -> String {
    render_terms_with(rules, |rule| format!("user glossary ({})", rule.origin))
}

/// [`render_terms`] with a caller-chosen note per rule (v1 noted harvested
/// mod terms `existing mod translation`); an empty note drops the suffix.
/// Scoped rules carry their key space and the header gains a one-line
/// instruction; a glossary without scopes renders as it always did.
pub fn render_terms_with(rules: &[TermRule], note: impl Fn(&TermRule) -> String) -> String {
    if rules.is_empty() {
        return String::new();
    }
    let mut lines = Vec::with_capacity(rules.len() + 1);
    let mut header = "## Term Rules (MUST follow these translations)".to_owned();
    if rules.iter().any(|rule| !rule.key_scope.is_empty()) {
        header.push_str(
            "\n(적용 키가 붙은 규칙은 그 키에만 적용하고, 나머지 키에는 적용 키 없는 규칙을 적용하세요)",
        );
    }
    lines.push(header);
    for rule in rules {
        // v1 kept aliases as a sorted set; its store rules were [source].
        let mut aliases: Vec<&str> = std::iter::once(rule.source.as_str())
            .chain(rule.aliases.iter().map(String::as_str))
            .collect();
        aliases.sort_unstable();
        aliases.dedup();
        let mut line = format!("- **{}** → **{}**", aliases.join(", "), rule.target);
        if !rule.key_scope.is_empty() {
            line.push_str(&format!(" (적용 키: {})", rule.key_scope.join(", ")));
        }
        line.push_str(" (스타일: 용어 고정)");
        let note = note(rule);
        if !note.is_empty() {
            line.push_str(&format!(" — {note}"));
        }
        lines.push(line);
    }
    lines.join("\n")
}
