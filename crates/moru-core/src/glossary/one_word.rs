//! Names of one word, and how far one holds.
//!
//! `Hide` is an item of one mod and a button of ten others. What a mod calls
//! a thing by one word is its name on that mod's own keys. For the rest of a
//! pack it is a hint at most, and not even that once other mods use the word
//! as a word.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::filter::inflected;
use super::{TermRule, is_key_scope_pattern};
use crate::placeholder::plain;

/// Mods that write a word in small letters before it is everybody's.
const EVERYDAY: usize = 3;
/// What is shorter is an initial, and `a` is in every sentence.
const MIN_CHARS: usize = 3;
/// `NBT`, `GUI`: no thing's name, whatever a mod files them under.
const MAX_ABBREVIATION_CHARS: usize = 4;
/// A shorter text may be a name itself, small letters or not.
const MIN_TEXT_WORDS: usize = 4;

/// Whether `rule` is about one word, in a script that has words and capitals
/// to tell a name by, and holds everywhere so far.
pub fn is_one_word(rule: &TermRule) -> bool {
    let name = rule.source.trim();
    rule.key_scope.is_empty()
        && !name.contains(char::is_whitespace)
        && name.contains(|c: char| c.is_uppercase() || c.is_lowercase())
}

/// `names`, each with the mods that call something so, as they hold in the
/// pack that has `texts` (`mod, source`). A name of several words is nobody
/// else's, and one from a file of no mod (an empty one) has no smaller place
/// to hold in: both stay as they are. `None` when stopped.
pub fn confined<'t>(
    names: Vec<(TermRule, BTreeSet<String>)>,
    texts: impl IntoIterator<Item = (&'t str, &'t str)>,
    stop: impl Fn() -> bool,
) -> Option<Vec<TermRule>> {
    let loose =
        |(rule, homes): &(TermRule, BTreeSet<String>)| is_one_word(rule) && !homes.contains("");
    let mut forms: HashMap<String, Vec<usize>> = HashMap::new();
    for (id, name) in names.iter().enumerate().filter(|(_, name)| loose(name)) {
        let word = name.0.source.trim().to_lowercase();
        for form in inflected(&word) {
            forms.entry(form).or_default().push(id);
        }
        forms.entry(word).or_default().push(id);
    }
    if forms.is_empty() {
        return Some(names.into_iter().map(|(rule, _)| rule).collect());
    }
    let mut mods = HashSet::new();
    let mut users: Vec<HashSet<&str>> = vec![HashSet::new(); names.len()];
    for (index, (user, text)) in texts.into_iter().enumerate() {
        if index.is_multiple_of(128) && stop() {
            return None;
        }
        mods.insert(user);
        let text = plain(text);
        if text.split_whitespace().nth(MIN_TEXT_WORDS - 1).is_none() {
            continue;
        }
        for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
            for &id in forms.get(word).into_iter().flatten() {
                if users[id].len() < EVERYDAY && !names[id].1.contains(user) {
                    users[id].insert(user);
                }
            }
        }
    }
    let mut rules = Vec::with_capacity(names.len());
    for (name, users) in names.into_iter().zip(users) {
        if !loose(&name) {
            rules.push(name.0);
            continue;
        }
        let (rule, homes) = name;
        let word = rule.source.trim();
        let length = word.chars().count();
        let abbreviation =
            length <= MAX_ABBREVIATION_CHARS && !word.contains(|c: char| c.is_lowercase());
        if length < MIN_CHARS || abbreviation {
            continue;
        }
        let keys = homes
            .iter()
            .flat_map(|home| [format!("{home}.*"), format!("*.{home}.*")])
            .filter(|keys| is_key_scope_pattern(keys));
        let own = rule.clone().with_scope(keys);
        if !own.key_scope.is_empty() {
            rules.push(own);
        }
        // `Sodium` is a mod before it is an element.
        if users.len() < EVERYDAY && !mods.contains(word.to_lowercase().as_str()) {
            rules.push(TermRule { hint: true, ..rule });
        }
    }
    Some(rules)
}
