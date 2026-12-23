//! Where the quests of a book stand. From Minecraft 1.21 on, FTB Quests keeps
//! a book's texts apart from its quests, sorted by IDs that say nothing: only
//! the chapters' own files know which of them a player reads together.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use moru_core::lines::numbered;
use moru_core::scene::quest_ids;

use crate::lane::LaneFile;

/// The things of a pack's quest books by their IDs, each with its place.
#[derive(Debug, Default)]
pub struct QuestOrder {
    chapters: Vec<String>,
    places: HashMap<String, Place>,
}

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
    /// The order of the books that `files` have the texts of, from the pack
    /// at `root`. What isn't there any more has none.
    pub fn read<'f>(root: &Path, files: impl IntoIterator<Item = &'f LaneFile>) -> Self {
        let files = files.into_iter();
        let paths = files.map(|file| file.path.replace('\\', "/"));
        let books: BTreeSet<String> = paths
            .filter_map(|path| book(&path).map(str::to_owned))
            .collect();
        let mut order = Self::default();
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

    /// The place of the thing that `key` (`quest.0A1B….title`) is about.
    pub(super) fn place(&self, key: &str) -> Option<&Place> {
        self.places.get(key.split('.').nth(1)?)
    }

    pub(super) fn chapter(&self, number: usize) -> Option<&str> {
        self.chapters.get(number).map(String::as_str)
    }
}
