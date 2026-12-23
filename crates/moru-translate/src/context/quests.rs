//! Where the quests of a book stand. From Minecraft 1.21 on, FTB Quests keeps
//! a book's texts apart from its quests, sorted by IDs that say nothing: only
//! the chapters' own files know which of them a player reads together.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use moru_core::lines::numbered;
use moru_core::scene::quest_ids;

use crate::lane::LaneFile;

/// The things of a pack's quest books by their IDs, each with its place.
#[derive(Debug, Default)]
pub struct QuestOrder {
    chapters: Vec<String>,
    places: HashMap<String, Place>,
    /// What a quest shows and asks for, by its ID, or by its file and its
    /// place there when it has its texts itself.
    about: HashMap<String, String>,
}

/// Things shown of what one quest asks for.
const MAX_THINGS: usize = 3;
/// Mods whose items stand for others, or for nothing.
const NO_THINGS: [&str; 3] = ["ftbquests", "itemfilters", "ftbfiltersystem"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub chapter: usize,
    /// The quest whose task or reward it is.
    pub quest: Option<String>,
    /// Counted through the chapter.
    pub at: usize,
}

/// `config/ftbquests/quests` when the file at `path` has a book's texts.
fn book(path: &str) -> Option<&str> {
    let (book, _) = path.split_once("/quests/lang/")?;
    book.contains("ftbquests")
        .then(|| &path[..book.len() + "/quests".len()])
}

/// Whether the file at `path` has the texts of a book apart from its quests.
pub(super) fn has_texts_apart(path: &str) -> bool {
    book(path).is_some()
}

impl QuestOrder {
    /// The order of the books that `files` have the texts of, and what is
    /// known of their quests, from the pack at `root`. What isn't there any
    /// more has none.
    pub fn read<'f>(root: &Path, files: impl IntoIterator<Item = &'f LaneFile>) -> Self {
        let mut order = Self::default();
        let mut books = BTreeSet::new();
        for file in files {
            let path = file.path.replace('\\', "/");
            if let Some(book) = book(&path) {
                books.insert(book.to_owned());
            } else if path.contains("ftbquests/")
                && let Ok(bytes) = fs::read(root.join(&file.path))
            {
                order.note(&quest_ids(&path, &bytes), |quest| {
                    Some(format!("{}\n{quest}", file.path))
                });
            }
        }
        for book in books {
            let Ok(chapters) = fs::read_dir(root.join(book).join("chapters")) else {
                continue;
            };
            let mut chapters: Vec<PathBuf> = chapters
                .filter_map(|chapter| Some(chapter.ok()?.path()))
                .collect();
            chapters.sort();
            for path in chapters {
                if let Ok(bytes) = fs::read(&path) {
                    order.take(&quest_ids(&path.to_string_lossy(), &bytes));
                }
            }
        }
        order
    }

    /// Note where a chapter's file has its IDs.
    fn take(&mut self, ids: &[(String, String)]) {
        let Some((_, chapter)) = ids.iter().find(|(at, _)| at == "id") else {
            return;
        };
        let number = self.chapters.len();
        self.chapters.push(chapter.clone());
        let quests: HashMap<&str, &String> = ids
            .iter()
            .filter_map(|(at, id)| Some((at.strip_suffix(".id")?, id)))
            .filter(|(at, _)| !at.contains('.'))
            .collect();
        self.note(ids, |quest| quests.get(quest).map(|id| (*id).clone()));
        for (at, (path, id)) in ids.iter().enumerate() {
            let mut parts = path.split('.');
            let quest = match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some("id"), None, ..) | (Some(_), Some("id"), None, _) => None,
                (Some(quest), Some(part), Some("id"), None)
                    if matches!(numbered(part).0, "tasks" | "rewards") =>
                {
                    quests.get(quest).map(|quest| (*quest).clone())
                }
                // An item's.
                _ => continue,
            };
            let place = Place {
                chapter: number,
                quest,
                at,
            };
            self.places.entry(id.clone()).or_insert(place);
        }
    }

    /// Note what the quests of a chapter show and ask for under the name
    /// `known` has for each.
    fn note(&mut self, ids: &[(String, String)], known: impl Fn(&str) -> Option<String>) {
        let mut quests: IndexMap<&str, (Option<String>, Vec<String>)> = IndexMap::new();
        for (path, id) in ids {
            let path = path.strip_suffix(".id").unwrap_or(path);
            let mut parts = path.split('.');
            let (Some(quest), Some(part)) = (parts.next(), parts.next()) else {
                continue;
            };
            let Some(thing) = thing(id).filter(|_| quest.starts_with("quests[")) else {
                continue;
            };
            let (icon, asked) = quests.entry(quest).or_default();
            if part == "icon" {
                *icon = Some(thing);
            } else if numbered(part).0 == "tasks"
                && parts.next().is_some()
                && asked.len() < MAX_THINGS
                && !asked.contains(&thing)
            {
                asked.push(thing);
            }
        }
        for (quest, (icon, asked)) in quests {
            let icon = icon.filter(|icon| !asked.contains(icon));
            let icon = icon.map(|icon| format!("its icon: {icon}"));
            let asked = (!asked.is_empty()).then(|| format!("asks for: {}", asked.join(", ")));
            let about: Vec<String> = [icon, asked].into_iter().flatten().collect();
            if let Some(known) = known(quest).filter(|_| !about.is_empty()) {
                self.about.insert(known, about.join("; "));
            }
        }
    }

    /// What the quest `stem` (`quests[3]` of the file at `path`, or
    /// `quest.0A1B…`) shows and asks for.
    pub(super) fn about(&self, path: &str, stem: &str) -> Option<&str> {
        let known = match stem.strip_prefix("quest.") {
            Some(id) => self.about.get(id),
            None => self.about.get(&format!("{path}\n{stem}")),
        };
        known.map(String::as_str)
    }

    /// The place of the thing that `key` (`quest.0A1B….title`) is about.
    pub(super) fn place(&self, key: &str) -> Option<&Place> {
        self.places.get(key.split('.').nth(1)?)
    }

    pub(super) fn chapter(&self, number: usize) -> Option<&str> {
        self.chapters.get(number).map(String::as_str)
    }
}

/// `iron pickaxe` of `minecraft:iron_pickaxe`; the ID of a part of the book
/// has no mod in front.
fn thing(id: &str) -> Option<String> {
    let (space, name) = id.split_once(':')?;
    let name = name.rsplit('/').next().unwrap_or(name);
    (!NO_THINGS.contains(&space)).then(|| name.replace('_', " "))
}
