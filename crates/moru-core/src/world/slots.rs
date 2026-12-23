//! Where a map keeps words until it shows them: the arguments of a macro and
//! command storage. They can be translated when showing them is all the map
//! ever does with them; one comparison anywhere, or one command nobody can
//! follow, and they stay.

use std::collections::{HashMap, HashSet};

use super::command::path_names;
use super::visit::Found;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Slot {
    /// `$(name)` in a function.
    Argument { function: String, name: String },
    /// The names on the way through a storage, without the indexes of lists.
    Stored { storage: String, path: Vec<String> },
    /// The ID of an objective without a title, which stands for it.
    Title(String),
}

/// Stands for a name a macro puts in.
const ANY: &str = "*";

impl Slot {
    pub fn stored(storage: &str, path: &str) -> Self {
        let storage = if storage.contains(':') {
            storage.to_owned()
        } else {
            format!("minecraft:{storage}")
        };
        let path = path_names(path)
            .into_iter()
            .map(|name| {
                if name.contains("$(") {
                    ANY.to_owned()
                } else {
                    name
                }
            })
            .collect();
        Slot::Stored { storage, path }
    }

    /// The member `name` of what is here.
    pub fn member(&self, name: &str) -> Self {
        let mut slot = self.clone();
        if let Slot::Stored { path, .. } = &mut slot {
            path.push(name.to_owned());
        }
        slot
    }

    fn owner(&self) -> &str {
        match self {
            Slot::Argument { function, .. } => function,
            Slot::Stored { storage, .. } => storage,
            Slot::Title(objective) => objective,
        }
    }
}

/// What a command or a component does with what is in a slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Use {
    /// Prints it as it is.
    Words,
    To(Slot),
    /// Its members are the arguments of this function.
    Arguments(String),
    /// Gives whoever is called so a score in this objective.
    Holder(String),
    /// Compares it, or takes it for an ID or a number.
    Other,
}

impl Use {
    /// Where the words `below` what is used go on to.
    fn onward(&self, below: &[String]) -> Option<Slot> {
        match (self, below) {
            (Use::To(next), below) => Some(
                below
                    .iter()
                    .fold(next.clone(), |slot, name| slot.member(name)),
            ),
            (Use::Arguments(function), [name]) => Some(Slot::Argument {
                function: function.clone(),
                name: name.clone(),
            }),
            _ => None,
        }
    }
}

pub(super) struct Slots<'f> {
    uses: HashMap<&'f str, Vec<(&'f Slot, &'f Use)>>,
    functions: HashSet<&'f str>,
    /// Storages a command mentions that can't be followed.
    lost: HashSet<&'f str>,
}

impl<'f> Slots<'f> {
    /// `functions` are the ones the map has.
    pub fn new(
        found: impl Iterator<Item = &'f Found> + Clone,
        functions: HashSet<&'f str>,
        unread: &str,
    ) -> Self {
        let mut uses: HashMap<&str, Vec<_>> = HashMap::new();
        for (slot, becomes) in found.flat_map(|found| &found.uses) {
            uses.entry(slot.owner()).or_default().push((slot, becomes));
        }
        // A macro that completes a storage's name can mean any of them.
        let any = uses.keys().any(|owner| owner.contains("$("));
        let lost = uses
            .keys()
            .filter(|owner| any || unread.contains(owner.trim_start_matches("minecraft:")))
            .copied()
            .collect();
        Slots {
            uses,
            functions,
            lost,
        }
    }

    /// Whether the words at `slot` reach a screen and go nowhere else.
    pub fn shows(&self, slot: &Slot) -> bool {
        self.follow(slot, &mut HashSet::new()) == Some(true)
    }

    /// Whether the words at `slot` come to be the name of someone with a
    /// score in an objective that is `shown`.
    pub fn holds_score(&self, slot: &Slot, shown: impl Fn(&str) -> bool) -> bool {
        let mut seen = HashSet::new();
        let mut next = vec![slot.clone()];
        while let Some(slot) = next.pop() {
            if seen.len() > 64 || !seen.insert(slot.clone()) {
                continue;
            }
            for (used, becomes) in self.uses.get(slot.owner()).into_iter().flatten() {
                let Some(below) = below(used, &slot) else {
                    continue;
                };
                if matches!(becomes, Use::Holder(objective) if shown(objective)) {
                    return true;
                }
                next.extend(becomes.onward(below));
            }
        }
        false
    }

    /// `None` when something else is done with them.
    fn follow(&self, slot: &Slot, seen: &mut HashSet<Slot>) -> Option<bool> {
        if !seen.insert(slot.clone()) || seen.len() > 64 {
            return (seen.len() <= 64).then_some(false);
        }
        let owner = slot.owner();
        match slot {
            Slot::Argument { function, .. } if !self.functions.contains(function.as_str()) => {
                return None;
            }
            Slot::Stored { .. } if self.lost.contains(owner) => return None,
            _ => {}
        }
        let mut shown = false;
        for (used, becomes) in self.uses.get(owner).into_iter().flatten() {
            let Some(below) = below(used, slot) else {
                continue;
            };
            shown |= match becomes.onward(below) {
                Some(next) => self.follow(&next, seen)?,
                None if **becomes == Use::Words && below.is_empty() => true,
                None => return None,
            };
        }
        Some(shown)
    }
}

/// The names from `used` down to `slot`, when `used` is `slot` or around it.
fn below<'s>(used: &Slot, slot: &'s Slot) -> Option<&'s [String]> {
    match (used, slot) {
        (Slot::Argument { name: used, .. }, Slot::Argument { name, .. }) => {
            (used == name).then_some(&[])
        }
        (Slot::Stored { path: used, .. }, Slot::Stored { path, .. }) => {
            let (own, rest) = path.split_at_checked(used.len())?;
            used.iter()
                .zip(own)
                .all(|(a, b)| a == b || a == ANY || b == ANY)
                .then_some(rest)
        }
        (Slot::Title(used), Slot::Title(objective)) => (used == objective).then_some(&[]),
        _ => None,
    }
}
