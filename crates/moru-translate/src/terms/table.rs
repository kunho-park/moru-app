//! The settled names as one table, read once more before anything is
//! translated with them. It shows what a few names at a time do not: a word
//! said two ways within a family, and two things with one name, which is
//! found here without asking anyone.

use std::collections::HashMap;
use std::fmt::Write as _;

use indexmap::IndexMap;
use moru_core::glossary::LangPair;
use moru_core::quality;

use super::LedgerEntry;
use super::curate::rendering;
use crate::prompt::Rendering;

/// Another thing that has the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Twin {
    /// Its row in the table.
    Row(usize),
    /// Something named before the table was: by the game, a mod or a person.
    Fixed(String),
}

/// `text` as somebody hears it.
fn heard(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `name` without what does not tell two things apart: an article, a plural.
fn thing(name: &str) -> String {
    let lowered = name.to_lowercase();
    let bare = lowered.strip_prefix("the ").unwrap_or(&lowered);
    let one = match bare.strip_suffix("ies") {
        Some(stem) => format!("{stem}y"),
        None => match bare.strip_suffix('s').filter(|one| !one.ends_with('s')) {
            Some(one) => one.strip_suffix('e').unwrap_or(one).to_owned(),
            None => bare.strip_suffix('e').unwrap_or(bare).to_owned(),
        },
    };
    heard(&one)
}

/// For each of `entries` the other things of the same name. A word that is
/// only `part` of names is no thing. `fixed` are the names settled before,
/// `(source, target)`.
pub(super) fn twins<'f>(
    entries: &[LedgerEntry],
    part: impl Fn(&str) -> bool,
    fixed: impl Iterator<Item = (&'f str, &'f str)>,
) -> Vec<Vec<Twin>> {
    let mut rows: HashMap<String, Vec<usize>> = HashMap::new();
    for (row, entry) in entries.iter().enumerate() {
        if !part(&entry.source) {
            rows.entry(heard(entry.target())).or_default().push(row);
        }
    }
    let mut twins = vec![Vec::new(); entries.len()];
    for rows in rows.values().filter(|rows| rows.len() > 1) {
        for &row in rows {
            let own = thing(&entries[row].source);
            let others = rows.iter().filter(|&&other| other != row);
            let others = others.filter(|&&other| thing(&entries[other].source) != own);
            twins[row].extend(others.map(|&other| Twin::Row(other)));
        }
    }
    for (source, target) in fixed {
        for &row in rows.get(&heard(target)).into_iter().flatten() {
            let known = Twin::Fixed(source.to_owned());
            if thing(&entries[row].source) != thing(source) && !twins[row].contains(&known) {
                twins[row].push(known);
            }
        }
    }
    twins
}

/// Row `row` of the table, numbered from one: `12. Ember Core (item) → 불씨
/// 핵 [like 7]`. `about` is what the thing is.
pub(super) fn line(row: usize, entry: &LedgerEntry, about: &str, twins: &[Twin]) -> String {
    let mut line = format!("{}. {}", row + 1, entry.source);
    let meaning = entry.note.as_deref().unwrap_or_default();
    let about = [about, meaning].into_iter().filter(|part| !part.is_empty());
    let about = about.collect::<Vec<_>>().join(": ");
    if !about.is_empty() {
        let _ = write!(line, " ({about})");
    }
    let _ = write!(line, " → {}", entry.target());
    for twin in twins.iter().take(2) {
        let _ = match twin {
            Twin::Row(other) => write!(line, " [like {}]", other + 1),
            Twin::Fixed(source) => write!(line, " [like the known {source}]"),
        };
    }
    line
}

/// A row that has another name now.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Renamed {
    pub row: usize,
    pub before: String,
    pub why: Option<String>,
}

/// Give the rows an answer names their new names, where a line can carry
/// them.
pub(super) fn renamed(
    pair: &LangPair,
    entries: &mut [LedgerEntry],
    names: &IndexMap<String, Rendering>,
) -> Vec<Renamed> {
    let mut changed = Vec::new();
    for (number, answer) in names {
        let row = number
            .parse::<usize>()
            .ok()
            .and_then(|at| at.checked_sub(1));
        let Some((row, entry)) = row.and_then(|row| Some((row, entries.get_mut(row)?))) else {
            continue;
        };
        let name = quality::tidied(pair, &entry.source, answer.to.trim().to_owned());
        let Some(name) = rendering(&name).filter(|name| name != entry.target()) else {
            continue;
        };
        let keeps = name.to_lowercase() == entry.source.to_lowercase();
        let before = entry.target().to_owned();
        entry.rendering = (!keeps).then_some(name);
        changed.push(Renamed {
            row,
            before,
            why: answer.why.clone(),
        });
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terms::LedgerOrigin;

    fn entry(source: &str, target: &str) -> LedgerEntry {
        LedgerEntry {
            source: source.into(),
            rendering: (source != target).then(|| target.into()),
            key_scope: Vec::new(),
            note: None,
            origin: LedgerOrigin::Curated,
            version: 1,
        }
    }

    #[test]
    fn two_things_with_one_name_are_found_and_one_thing_said_twice_is_not() {
        let entries = [
            entry("Frost Shard", "서리 조각"),
            entry("Piece of Frost", "서리조각"),
            entry("Frost Shards", "서리 조각"),
            entry("Shard", "조각"),
            entry("Fragment", "조각"),
            entry("Smelter", "화로"),
            entry("Create", "Create"),
        ];
        let part = |source: &str| ["Shard", "Fragment"].contains(&source);
        let fixed = [
            ("Furnace", "화로"),
            ("Furnaces", "화로"),
            ("Create", "Create"),
        ];
        let found = twins(&entries, part, fixed.into_iter());
        assert_eq!(found[0], [Twin::Row(1)]);
        assert_eq!(found[1], [Twin::Row(0), Twin::Row(2)]);
        assert_eq!(found[3], []);
        assert_eq!(found[5][0], Twin::Fixed("Furnace".into()));
        assert_eq!(found[6], []);
        assert_eq!(
            line(0, &entries[0], "item, among gems", &found[0]),
            "1. Frost Shard (item, among gems) → 서리 조각 [like 2]"
        );
    }

    #[test]
    fn an_answer_renames_only_the_rows_it_names_with_what_a_line_can_carry() {
        let pair = LangPair::new("en_us", "ko_kr");
        let mut entries = [
            entry("Frost Shard", "서리 조각"),
            entry("Piece of Frost", "서리 조각"),
            entry("Ember", "잉걸불"),
            entry("Mira", "미라"),
        ];
        let answer = r#"{"2": {"why": "조각과 다른 물건", "to": "서리 덩이"}, "3": "{{ARG}}",
            "1": "서리 조각", "4": "Mira", "9": "무"}"#;
        let names = crate::prompt::parse_changes(answer).unwrap();
        let renamed = renamed(&pair, &mut entries, &names);
        assert_eq!(renamed.len(), 2);
        let shard = Renamed {
            row: 1,
            before: "서리 조각".into(),
            why: Some("조각과 다른 물건".into()),
        };
        assert_eq!(renamed[0], shard);
        let targets = entries.each_ref().map(LedgerEntry::target);
        assert_eq!(targets, ["서리 조각", "서리 덩이", "잉걸불", "Mira"]);
        assert_eq!(entries[3].rendering, None);
        // Nothing to change is an answer too.
        assert!(crate::prompt::parse_changes("{}").unwrap().is_empty());
    }
}
