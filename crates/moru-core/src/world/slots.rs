//! Where a map keeps words until it shows them: the arguments of a macro,
//! command storage and the data it gives its things. They can be translated
//! when showing them is all the map ever does with them; one command that
//! compares them, or one nobody can follow, and they stay.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use super::command::path_names;
use super::visit::Found;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Slot {
    /// `$(name)` in a function.
    Argument { function: String, name: String },
    /// The names on the way through a storage, without the indexes of lists.
    Stored { storage: String, path: Vec<String> },
    /// The names below the `data` of an entity or the custom data of an item,
    /// whichever one has them.
    Own(Vec<String>),
    /// The ID of an objective without a title, which stands for it.
    Title(String),
}

/// Stands for a name a macro puts in.
const ANY: &str = "*";
/// So many names deep only a copy into itself leads, again and again.
const DEEP: usize = 12;
/// What holds the data of a map's own: of an entity, and of an item before
/// Java 1.20.5 and since.
const HOLDERS: [&str; 5] = ["data", "tag", "custom_data", "minecraft:custom_data", "Tag"];

fn names_of(path: &str) -> Vec<String> {
    let names = path_names(path).into_iter();
    let name = |name: String| {
        if name.contains("$(") {
            ANY.to_owned()
        } else {
            name
        }
    };
    names.map(name).collect()
}

impl Slot {
    pub fn stored(storage: &str, path: &str) -> Self {
        let storage = if storage.contains(':') {
            storage.to_owned()
        } else {
            format!("minecraft:{storage}")
        };
        let path = names_of(path);
        Slot::Stored { storage, path }
    }

    /// What `path` leads to in an entity, a block or an item, when that is the
    /// map's own.
    pub fn own(path: &str) -> Option<Self> {
        let mut names = names_of(path);
        let holder = names
            .iter()
            .rposition(|name| HOLDERS.contains(&name.as_str()))?;
        names.drain(..=holder);
        Some(Slot::Own(names))
    }

    /// The member `name` of what is here.
    pub fn member(&self, name: &str) -> Self {
        let mut slot = self.clone();
        if let Slot::Stored { path, .. } | Slot::Own(path) = &mut slot {
            path.push(name.to_owned());
        }
        slot
    }

    /// Whose it is, and the first name on the way to it.
    fn root(&self) -> (&str, &str) {
        let first = match self {
            Slot::Stored { path, .. } | Slot::Own(path) => path.first(),
            _ => None,
        };
        (self.owner(), first.map_or("", String::as_str))
    }

    fn is_deep(&self) -> bool {
        match self {
            Slot::Stored { path, .. } | Slot::Own(path) => path.len() > DEEP,
            _ => false,
        }
    }

    fn owner(&self) -> &str {
        match self {
            Slot::Argument { function, .. } => function,
            Slot::Stored { storage, .. } => storage,
            Slot::Own(_) => "",
            Slot::Title(objective) => objective,
        }
    }
}

/// What a command or a component does with what is in a slot.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Use {
    /// Prints it as it is.
    Words,
    To(Slot),
    /// A few of its letters go there.
    Piece(Slot),
    /// Asks whether it is this.
    Is(String),
    /// Its members are the arguments of this function.
    Arguments(String),
    /// Gives whoever is called so a score in this objective.
    Holder(String),
    /// Takes it for an ID or a number, or nobody can tell.
    Other,
}

/// What a map does with words it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Goes {
    /// They reach a screen, and nothing else happens to them.
    Shown,
    Nowhere,
    /// A command looks for them.
    Compared,
    /// Somewhere nobody can follow.
    Elsewhere,
}

impl Use {
    /// Where the words `below` what is used go on to.
    fn onward(&self, below: &[String]) -> Option<Slot> {
        match (self, below) {
            (Use::To(next) | Use::Piece(next), below) => Some(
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
    /// By [`Slot::root`], each once: some maps test the same on every line.
    uses: IndexMap<(&'f str, &'f str), IndexSet<(&'f Slot, &'f Use)>>,
    functions: HashSet<&'f str>,
    /// Storages a command mentions that can't be followed.
    lost: HashSet<&'f str>,
    /// What the commands are that can't be.
    unread: &'f str,
    /// What was asked before: a map gives a thousand things the same data.
    known: RefCell<HashMap<(Slot, String), Goes>>,
}

impl<'f> Slots<'f> {
    /// `functions` are the ones the map has.
    pub fn new(
        found: impl Iterator<Item = &'f Found> + Clone,
        functions: HashSet<&'f str>,
        unread: &'f str,
    ) -> Self {
        let mut uses: IndexMap<(&str, &str), IndexSet<_>> = IndexMap::new();
        for (slot, becomes) in found.flat_map(|found| &found.uses) {
            uses.entry(slot.root()).or_default().insert((slot, becomes));
        }
        // A macro that completes a storage's name can mean any of them.
        let owners: HashSet<&str> = uses.keys().map(|(owner, _)| *owner).collect();
        let any = owners.iter().any(|owner| owner.contains("$("));
        let lost = owners
            .into_iter()
            .filter(|owner| any || unread.contains(owner.trim_start_matches("minecraft:")))
            .collect();
        Slots {
            uses,
            functions,
            lost,
            unread,
            known: RefCell::default(),
        }
    }

    /// What is done with `slot` or what it is in, and the names from there.
    fn of<'s>(&'s self, slot: &'s Slot) -> Vec<(&'s [String], &'f Use)> {
        let (owner, first) = slot.root();
        let around: Vec<_> = if first == ANY {
            let own = self.uses.iter().filter(|((own, _), _)| *own == owner);
            own.map(|(_, uses)| uses).collect()
        } else {
            let mut names = vec!["", first, ANY];
            names.dedup();
            let uses = names
                .iter()
                .filter_map(|name| self.uses.get(&(owner, *name)));
            uses.collect()
        };
        let uses = around.into_iter().flatten();
        uses.filter_map(|(used, becomes)| Some((below(used, slot)?, *becomes)))
            .collect()
    }

    /// Where the map takes `words` from `slot`.
    pub fn goes(&self, slot: &Slot, words: &str) -> Goes {
        let asked = (slot.clone(), words.to_owned());
        if let Some(goes) = self.known.borrow().get(&asked) {
            return *goes;
        }
        let goes = match self.follow(slot, words, false, &mut HashSet::new()) {
            Ok(true) => Goes::Shown,
            Ok(false) => Goes::Nowhere,
            Err(goes) => goes,
        };
        self.known.borrow_mut().insert(asked, goes);
        goes
    }

    /// Whether the words at `slot` reach a screen and go nowhere else.
    pub fn shows(&self, slot: &Slot, words: &str) -> bool {
        self.goes(slot, words) == Goes::Shown
    }

    /// Whether the words at `slot` come to be the name of someone with a
    /// score in an objective that is `shown`.
    pub fn holds_score(&self, slot: &Slot, shown: impl Fn(&str) -> bool) -> bool {
        let mut seen = HashSet::new();
        let mut next = vec![slot.clone()];
        while let Some(slot) = next.pop() {
            if seen.len() > 64 {
                break;
            }
            if slot.is_deep() || !seen.insert(slot.clone()) {
                continue;
            }
            for (below, becomes) in self.of(&slot) {
                if matches!(becomes, Use::Holder(objective) if shown(objective)) {
                    return true;
                }
                next.extend(becomes.onward(below));
            }
        }
        false
    }

    /// Whether they are shown, or what else is done with them. Of a `piece`
    /// only some letters are there.
    fn follow(
        &self,
        slot: &Slot,
        words: &str,
        piece: bool,
        seen: &mut HashSet<(Slot, bool)>,
    ) -> Result<bool, Goes> {
        if slot.is_deep() || !seen.insert((slot.clone(), piece)) {
            return Ok(false);
        }
        let owner = slot.owner();
        let lost = match slot {
            Slot::Argument { function, .. } => !self.functions.contains(function.as_str()),
            Slot::Stored { .. } => self.lost.contains(owner),
            Slot::Own(path) => path
                .last()
                .is_some_and(|name| self.unread.contains(name.as_str())),
            Slot::Title(_) => false,
        };
        if lost || seen.len() > 64 {
            return Err(Goes::Elsewhere);
        }
        let (mut shown, mut held) = (false, false);
        for (below, becomes) in self.of(slot) {
            if let Some(next) = becomes.onward(below) {
                let piece = piece || matches!(becomes, Use::Piece(_));
                shown |= self.follow(&next, words, piece, seen)?;
                continue;
            }
            match becomes {
                Use::Words if below.is_empty() => shown = true,
                // A comma may make it wait, but a letter is what it looks up.
                Use::Is(asked) if piece && !asked.contains(char::is_alphabetic) => {}
                Use::Is(asked) if !piece && asked != words => {}
                Use::Is(_) => return Err(Goes::Compared),
                Use::Holder(_) => held = true,
                _ => return Err(Goes::Elsewhere),
            }
        }
        // Whose score it is stays, and who sees that is for the sidebar to say.
        match (held, shown) {
            (false, _) => Ok(shown),
            (true, true) => Err(Goes::Elsewhere),
            (true, false) => Err(Goes::Nowhere),
        }
    }
}

/// The names from `used` down to `slot`, when `used` is `slot` or around it.
fn below<'s>(used: &Slot, slot: &'s Slot) -> Option<&'s [String]> {
    match (used, slot) {
        (Slot::Argument { name: used, .. }, Slot::Argument { name, .. }) => {
            (used == name).then_some(&[])
        }
        (Slot::Stored { path: used, .. }, Slot::Stored { path, .. })
        | (Slot::Own(used), Slot::Own(path)) => {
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
