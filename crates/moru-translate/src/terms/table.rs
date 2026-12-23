//! The settled names as one table, read once more before anything is
//! translated with them. It shows what a few names at a time do not: a word
//! said two ways within a family, and two things with one name. Both are found
//! here without asking anyone.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use indexmap::IndexMap;
use moru_core::glossary::LangPair;
use moru_core::quality::says;

use super::LedgerEntry;
use super::curate::name_in;
use crate::prompt::Rendering;

/// What the names around it say against a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Mark {
    /// The thing in this row has the same name.
    Like(usize),
    /// So has something named before the table was: by the game, a mod or a
    /// person.
    LikeKnown(String),
    /// The name in this row is a part of it, and it says that another way.
    Unlike(usize),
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

/// What stands against each of `entries`. A word that is only `part` of names
/// is no thing. `fixed` are the names settled before, `(source, target)`.
pub(super) fn marks<'f>(
    locale: &str,
    entries: &[LedgerEntry],
    part: impl Fn(&str) -> bool,
    fixed: impl Iterator<Item = (&'f str, &'f str)>,
) -> Vec<Vec<Mark>> {
    let mut rows: HashMap<String, Vec<usize>> = HashMap::new();
    for (row, entry) in entries.iter().enumerate() {
        if !part(&entry.source) {
            rows.entry(heard(entry.target())).or_default().push(row);
        }
    }
    let mut marks = vec![Vec::new(); entries.len()];
    for rows in rows.values().filter(|rows| rows.len() > 1) {
        for &row in rows {
            let own = thing(&entries[row].source);
            let others = rows.iter().filter(|&&other| other != row);
            let others = others.filter(|&&other| thing(&entries[other].source) != own);
            marks[row].extend(others.map(|&other| Mark::Like(other)));
        }
    }
    for (source, target) in fixed {
        for &row in rows.get(&heard(target)).into_iter().flatten() {
            let known = Mark::LikeKnown(source.to_owned());
            if thing(&entries[row].source) != thing(source) && !marks[row].contains(&known) {
                marks[row].push(known);
            }
        }
    }
    for (row, part) in unlike(locale, entries) {
        marks[row].push(Mark::Unlike(part));
    }
    marks
}

/// The rows with the name of another row in theirs, `Ember` in `Ember Jar`
/// or `Emberlink`, that don't say it as that row does.
fn unlike(locale: &str, entries: &[LedgerEntry]) -> Vec<(usize, usize)> {
    /// A shorter word is in others by chance.
    const MIN_CHARS: usize = 4;
    let mut names: HashMap<String, usize> = HashMap::new();
    for (row, entry) in entries.iter().enumerate() {
        let long = entry.source.chars().count() >= MIN_CHARS;
        // One word with two meanings is said in two ways.
        if long && entry.note.is_none() {
            names.insert(entry.source.to_lowercase(), row);
        }
    }
    let mut found = Vec::new();
    for (row, entry) in entries.iter().enumerate() {
        let name = entry.source.to_lowercase();
        let words: Vec<&str> = name.split(' ').collect();
        let parts = (1..words.len()).flat_map(|length| words.windows(length));
        let parts = parts.map(|part| part.join(" "));
        let begins = words.iter().flat_map(|word| {
            // `Warped` is no `Warp`.
            let cuts = word.char_indices().skip(MIN_CHARS).map(|(at, _)| at);
            let cuts = cuts.filter(|&at| word[at..].chars().count() >= MIN_CHARS);
            cuts.map(|at| word[..at].to_owned())
        });
        for part in parts.chain(begins) {
            if let Some(&part) = names.get(&part)
                && part != row
                && !found.contains(&(row, part))
                && !says(locale, entry.target(), entries[part].target())
            {
                found.push((row, part));
            }
        }
    }
    found
}

/// Row `row` of the table, numbered from one: `12. Ember Core — item → 불씨
/// 핵 [like 7]: "Light the Ember Core."`. `about` and `lines` are what is
/// known of the thing, as [`Evidence`](super::evidence::Evidence) has them.
pub(super) fn line(
    row: usize,
    entries: &[LedgerEntry],
    about: &str,
    marks: &[Mark],
    lines: &str,
) -> String {
    let entry = &entries[row];
    let mut line = format!("{}. {}{about}", row + 1, entry.source);
    if let Some(meaning) = &entry.note {
        let before = if about.is_empty() { " — " } else { ": " };
        let _ = write!(line, "{before}{meaning}");
    }
    let _ = write!(line, " → {}", entry.target());
    for mark in marks.iter().take(2) {
        let _ = match mark {
            Mark::Like(other) => write!(line, " [like {}]", other + 1),
            Mark::LikeKnown(source) => write!(line, " [like the known {source}]"),
            Mark::Unlike(part) => {
                let part = &entries[*part];
                write!(line, " [but {} is {}]", part.source, part.target())
            }
        };
    }
    line.push_str(lines);
    line
}

/// A row that has another name now.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Renamed {
    pub row: usize,
    pub before: String,
    pub why: Option<String>,
}

/// Whether the `fault` found with row `row` can be there: nothing has the
/// same name unless a mark says so, and a family has a word in common. A mod
/// or a person that keeps its letters is of no family.
fn is_there(fault: &str, row: usize, entries: &[LedgerEntry], marks: &[Mark]) -> bool {
    let unlike = |mark: &Mark| matches!(mark, Mark::Unlike(_));
    let words = |row: usize| -> HashSet<String> {
        let words = entries[row].source.split(' ').map(thing);
        words.filter(|word| word.chars().count() > 2).collect()
    };
    match fault {
        "same" => marks.iter().any(|mark| !unlike(mark)),
        "family" => {
            let own = words(row);
            let mut others = (0..entries.len()).filter(|&other| other != row);
            entries[row].rendering.is_some()
                && (marks.iter().any(unlike) || others.any(|other| !own.is_disjoint(&words(other))))
        }
        _ => true,
    }
}

/// Give the rows an answer names their new names, where a line can carry
/// them, nothing else is called so and what the answer says against the old
/// one can be seen. `fixed` as for [`marks`].
pub(super) fn renamed<'f>(
    pair: &LangPair,
    entries: &mut [LedgerEntry],
    marks: &[Vec<Mark>],
    fixed: impl Iterator<Item = (&'f str, &'f str)>,
    names: &IndexMap<String, Rendering>,
) -> Vec<Renamed> {
    let mut called: HashMap<String, Vec<String>> = HashMap::new();
    let mut call = |source: &str, target: &str| {
        called.entry(heard(target)).or_default().push(thing(source));
    };
    for entry in entries.iter() {
        call(&entry.source, entry.target());
    }
    for (source, target) in fixed {
        call(source, target);
    }
    let mut changed = Vec::new();
    for (number, answer) in names {
        let row = number
            .parse::<usize>()
            .ok()
            .and_then(|at| at.checked_sub(1));
        let Some(row) = row.filter(|&row| row < entries.len()) else {
            continue;
        };
        let fault = answer.fault.as_deref();
        if fault.is_some_and(|fault| !is_there(fault, row, entries, &marks[row])) {
            continue;
        }
        let entry = &mut entries[row];
        let own = thing(&entry.source);
        let is_free = |name: &str| {
            let others = called.get(&heard(name)).into_iter().flatten();
            others.into_iter().all(|other| *other == own)
        };
        let name = name_in(pair, &entry.source, &answer.to);
        let Some(name) = name.filter(|name| name != entry.target() && is_free(name)) else {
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
        let found = marks("ko_kr", &entries, part, fixed.into_iter());
        assert_eq!(found[0], [Mark::Like(1)]);
        assert_eq!(found[1], [Mark::Like(0), Mark::Like(2)]);
        assert_eq!(found[3], []);
        assert_eq!(found[5][0], Mark::LikeKnown("Furnace".into()));
        assert_eq!(found[6], []);
        assert_eq!(
            line(
                0,
                &entries,
                " — item, among gems",
                &found[0],
                ": \"A Frost Shard.\""
            ),
            "1. Frost Shard — item, among gems → 서리 조각 [like 2]: \"A Frost Shard.\""
        );
    }

    #[test]
    fn a_name_that_says_another_one_in_it_differently_is_found() {
        let entries = [
            entry("Ember", "잉걸불"),
            entry("Ember Jar", "잉걸불 단지"),
            entry("Emberlink", "불씨 연결기"),
            entry("Jar of Ember Dust", "불씨 가루 단지"),
            entry("Warp", "워프"),
            entry("Warped Oak", "뒤틀린 참나무"),
        ];
        let found = marks("ko_kr", &entries, |_| false, std::iter::empty());
        let unlike: Vec<usize> = (0..found.len())
            .filter(|&row| !found[row].is_empty())
            .collect();
        assert_eq!(unlike, [2, 3]);
        assert_eq!(
            line(2, &entries, " — block", &found[2], ""),
            "3. Emberlink — block → 불씨 연결기 [but Ember is 잉걸불]"
        );
    }

    #[test]
    fn a_name_in_its_own_letters_follows_no_family() {
        let pair = LangPair::new("en_us", "ko_kr");
        let mut entries = [
            entry("Ember", "잉걸불"),
            entry("Ember Works", "Ember Works"),
        ];
        let marks = marks("ko_kr", &entries, |_| false, std::iter::empty());
        let answer = r#"{"2": {"fault": "family", "to": "잉걸불 Works"}}"#;
        let names = crate::prompt::parse_changes(answer).unwrap();
        let renamed = renamed(&pair, &mut entries, &marks, std::iter::empty(), &names);
        assert_eq!(renamed, []);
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
        let answer = r#"{"2": {"why": "조각과 다른 물건", "to": "서리 덩이"},
            "3": {"to": "{{ARG}}"}, "1": {"to": "서リ 조각"}, "4": {"to": "Mira"},
            "9": {"to": "무"}}"#;
        let names = crate::prompt::parse_changes(answer).unwrap();
        let none = vec![Vec::new(); entries.len()];
        let fixed = [("Furnace", "화로")];
        let renamed = renamed(&pair, &mut entries, &none, fixed.into_iter(), &names);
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
        // `Mira` is nobody else, and shares no word with the others.
        // What the furnace is called is no name for an ember, and a name that
        // is only read back stays.
        let answer = r#"{"4": {"fault": "same", "to": "미라 2세"}, "2": "lump / a piece",
            "3": {"fault": "sense", "to": "화로"}, "1": {"fault": "family", "to": "서릿발 조각"}}"#;
        let names = crate::prompt::parse_changes(answer).unwrap();
        super::renamed(&pair, &mut entries, &none, fixed.into_iter(), &names);
        let targets = entries.each_ref().map(LedgerEntry::target);
        assert_eq!(targets, ["서릿발 조각", "서리 덩이", "잉걸불", "Mira"]);
        // Nothing to change is an answer too.
        assert!(crate::prompt::parse_changes("{}").unwrap().is_empty());
    }
}
