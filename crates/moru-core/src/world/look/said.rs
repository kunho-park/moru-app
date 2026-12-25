//! The words behind a `translate`: the lines the map brings in the language
//! files of its resource pack, and the game's own.

use crate::handlers::{extract_language_text, lang_filename_locale};
use crate::parsers::Entries;
use crate::world::scan::drop_games_lines;

/// What the game speaks when it has no line in the player's language.
const ENGLISH: &str = "en_us";

/// A line of a language file: its file, and its place in that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct LineAt {
    file: usize,
    line: usize,
}

struct File {
    path: String,
    locale: String,
    lines: Entries,
}

/// What there is to say in the language of the map and in the one it is
/// translated into.
pub(super) struct Languages {
    pub source: String,
    pub target: String,
    files: Vec<File>,
    games: Vec<(String, Entries)>,
}

impl Languages {
    /// `files` by their path, with what is in them. One the game can't read
    /// says nothing.
    pub fn of<'f>(
        files: impl Iterator<Item = &'f (String, Vec<u8>)>,
        source: &str,
        target: &str,
    ) -> Self {
        let read = |(path, bytes): &(String, Vec<u8>)| {
            Some(File {
                path: path.clone(),
                locale: path[lang_filename_locale(path)?].to_ascii_lowercase(),
                lines: extract_language_text(path, &crate::text::decode(bytes)).ok()?,
            })
        };
        let [source, target] = [source, target].map(str::to_ascii_lowercase);
        let mut spoken = vec![source.clone(), target.clone(), ENGLISH.to_owned()];
        spoken.sort_unstable();
        spoken.dedup();
        #[cfg(feature = "native")]
        let games = |locale: String| {
            let lines = crate::glossary::vanilla::lang_file(&locale)?;
            Some((locale, lines))
        };
        // Whoever has no bundled languages sees the keys.
        #[cfg(not(feature = "native"))]
        let games = |_: String| None;
        Languages {
            source,
            target,
            files: files.filter_map(read).collect(),
            games: spoken.into_iter().filter_map(games).collect(),
        }
    }

    /// The map's own line `key` in `locale`.
    pub fn find(&self, locale: &str, key: &str) -> Option<LineAt> {
        let mut files = self.files.iter().enumerate();
        files.find_map(|(file, of)| {
            let line = of.lines.get_index_of(key).filter(|_| of.locale == locale)?;
            Some(LineAt { file, line })
        })
    }

    /// The line `key` of the file at `path`.
    pub fn at(&self, path: &str, key: &str) -> Option<LineAt> {
        let file = self.files.iter().position(|file| file.path == path)?;
        let line = self.files[file].lines.get_index_of(key)?;
        Some(LineAt { file, line })
    }

    /// The file, the key and the text of a line.
    pub fn line(&self, at: LineAt) -> (&str, &str, &str) {
        let file = &self.files[at.file];
        let (key, text) = file.lines.get_index(at.line).expect("a line of the file");
        (&file.path, key, text)
    }

    pub fn locale(&self, at: LineAt) -> &str {
        &self.files[at.file].locale
    }

    /// What the game says for `key` by itself.
    pub fn games(&self, locale: &str, key: &str) -> Option<&str> {
        let of = |locale: &str| {
            let (_, lines) = self.games.iter().find(|(own, _)| own == locale)?;
            lines.get(key).map(String::as_str)
        };
        of(locale).or_else(|| of(ENGLISH))
    }

    /// The lines of the map's language files a scan lists: path, key and text.
    pub fn lines(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let files = self.files.iter().filter(|file| file.locale == self.source);
        files.flat_map(|file| {
            let games = |locale: &str| {
                let mut spoken = self.games.iter();
                let (_, lines) = spoken.find(|(own, _)| own == locale)?;
                Some(lines.clone())
            };
            let mut own = file.lines.clone();
            drop_games_lines(&file.path, &self.source, &mut own, &games);
            let lines = file.lines.iter();
            lines
                .filter(move |(key, _)| own.contains_key(*key))
                .map(|(key, text)| (file.path.as_str(), key.as_str(), text.as_str()))
        })
    }
}
