//! The rows of files by themselves, without a scan of the pack they are in.
//! The game mod counts with them how much of a pack is translated. Which of
//! a pack's files win over others it knows from the game, and its language
//! files it reads itself.

use std::collections::HashMap;
use std::io::{Read, Seek};

use crate::archive::Archive;
use crate::entry::{EntryAction, classify_entry, in_target_language};
use crate::handlers::{Handler, handler_for, locale_chunks, path_locale, should_read_from_jar};
use crate::lock;
use crate::parsers::Entries;
use crate::structured::{self, guide};

/// More than any page or quest book has.
const LIMIT: u64 = 32 * 1024 * 1024;
const NESTED: [&str; 2] = ["META-INF/jars/", "META-INF/jarjar/"];

/// From which language into which: `en_us`.
#[derive(Debug, Clone, Copy)]
pub struct Way<'l> {
    pub from: &'l str,
    pub to: &'l str,
}

/// How a row stands with the words there are for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stand {
    /// It has no word in it, so it doesn't count.
    Wordless,
    Open,
    There,
}

impl Way<'_> {
    pub fn stand(self, key: &str, source: &str, said: Option<&str>) -> Stand {
        match classify_entry(self.to, key, source, said) {
            EntryAction::Reuse(_) => Stand::There,
            EntryAction::Literal(_) => Stand::Wordless,
            // Somebody translated the file itself.
            EntryAction::Translate
                if said.is_none() && in_target_language(self.from, self.to, source) =>
            {
                Stand::There
            }
            EntryAction::Translate => Stand::Open,
        }
    }
}

/// A file with something to translate in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rows {
    /// From the game folder on, or from the top of its archive.
    pub path: String,
    pub handler: Handler,
    /// The hash of each one's text, and whether its own words are there.
    pub rows: Vec<(u64, bool)>,
}

/// Which language the file at `path` is in, and what it and the same file in
/// other languages have in common.
fn slot(handler: Handler, path: &str, from: &str) -> Option<(String, String)> {
    match handler {
        Handler::Guide => guide::locale_slot(path),
        // `en_us` can be the name of a function.
        Handler::Datapack | Handler::Menu => Some((path.to_lowercase(), from.to_owned())),
        _ => {
            let path = path.to_lowercase();
            let places = match path_locale(&path) {
                Some(range) => vec![(range.start, range.end)],
                None => locale_chunks(&path),
            };
            let mut found = places.iter().map(|&(start, end)| &path[start..end]);
            let locale = found.next().unwrap_or(from).to_owned();
            if found.any(|other| other != locale) {
                return None;
            }
            let mut base = path.clone();
            for (start, end) in places.into_iter().rev() {
                base.replace_range(start..end, "LOCALE");
            }
            Some((base, locale))
        }
    }
}

/// Whoever reads the file at `path` here. Scripts take a parser written in C.
fn reader(path: &str) -> Option<Handler> {
    handler_for(path).filter(|handler| {
        !matches!(
            handler,
            Handler::World | Handler::Language | Handler::KubeJsDisplayName
        )
    })
}

/// Whether [`of_file`] may find something in the file at `path`, from the game
/// folder on.
pub fn may_have(path: &str, way: Way) -> bool {
    let slot = reader(path).and_then(|handler| slot(handler, path, way.from));
    slot.is_some_and(|(_, locale)| locale == way.from)
}

/// The rows of a file that is in no archive.
pub fn of_file(path: &str, bytes: &[u8], way: Way) -> Option<Rows> {
    if !may_have(path, way) {
        return None;
    }
    let handler = reader(path)?;
    let entries = structured::extract(handler, path, bytes).ok()?;
    Rows::of(path, handler, &entries, &Entries::new(), way)
}

/// The rows of everything in a mod or a pack, and in the jars that a mod
/// brings along. None once `interrupted` says so. What nobody can read is
/// left out.
pub fn of_archive<R: Read + Seek>(
    zip: &mut Archive<R>,
    way: Way,
    interrupted: &dyn Fn() -> bool,
) -> Option<Vec<Rows>> {
    let mut found = Vec::new();
    look(zip, way, interrupted, true, &mut found)?;
    Some(found)
}

fn look<R: Read + Seek>(
    zip: &mut Archive<R>,
    way: Way,
    interrupted: &dyn Fn() -> bool,
    is_outer: bool,
    found: &mut Vec<Rows>,
) -> Option<()> {
    let mut sources = Vec::new();
    let mut theirs = HashMap::new();
    let mut nested = Vec::new();
    for index in 0..zip.member_count() {
        let Some(name) = zip.member_name(index) else {
            continue;
        };
        if name.ends_with(".jar") {
            if is_outer && NESTED.iter().any(|folder| name.starts_with(folder)) {
                nested.push(index);
            }
            continue;
        }
        if name.ends_with('/') || !should_read_from_jar(&name) {
            continue;
        }
        let Some(handler) = reader(&name) else {
            continue;
        };
        match slot(handler, &name, way.from) {
            Some((base, locale)) if locale == way.from => {
                sources.push((index, name.into_owned(), handler, base));
            }
            Some((base, locale)) if locale == way.to => {
                theirs.insert(base, index);
            }
            _ => {}
        }
    }
    let mut read = |index: usize| {
        let mut bytes = Vec::new();
        zip.read_index_into(index, &mut bytes, LIMIT).ok()?;
        Some(bytes)
    };
    for (index, path, handler, base) in sources {
        if interrupted() {
            return None;
        }
        let mut rows = |index, path: &str| {
            let bytes = read(index)?;
            structured::extract(handler, path, &bytes).ok()
        };
        let Some(entries) = rows(index, &path) else {
            continue;
        };
        if entries.is_empty() {
            continue;
        }
        let theirs = theirs.get(&base).and_then(|&index| rows(index, &path));
        found.extend(Rows::of(
            &path,
            handler,
            &entries,
            &theirs.unwrap_or_default(),
            way,
        ));
    }
    for index in nested {
        if interrupted() {
            return None;
        }
        if let Some(mut inner) = read(index).and_then(|jar| Archive::from_bytes(jar).ok()) {
            look(&mut inner, way, interrupted, false, found)?;
        }
    }
    Some(())
}

impl Rows {
    fn of(
        path: &str,
        handler: Handler,
        entries: &Entries,
        theirs: &Entries,
        way: Way,
    ) -> Option<Self> {
        let rows = entries.iter().filter_map(|(key, text)| {
            let stand = way.stand(key, text, theirs.get(key).map(String::as_str));
            let is_there = stand == Stand::There;
            (stand != Stand::Wordless).then(|| (lock::hash(text.as_bytes()), is_there))
        });
        let rows: Vec<_> = rows.collect();
        (!rows.is_empty()).then(|| Self {
            path: path.to_owned(),
            handler,
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{NewMember, write_zip};

    const WAY: Way = Way {
        from: "en_us",
        to: "ko_kr",
    };

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let members: Vec<_> = files
            .iter()
            .map(|&(name, data)| NewMember {
                name,
                data,
                deflate: true,
            })
            .collect();
        write_zip(&members).unwrap()
    }

    fn found(jar: Vec<u8>) -> Vec<(String, Handler, Vec<bool>)> {
        let mut jar = Archive::from_bytes(jar).unwrap();
        let files = of_archive(&mut jar, WAY, &|| false).unwrap();
        files
            .into_iter()
            .map(|file| {
                let there = file.rows.iter().map(|&(_, is_there)| is_there);
                (file.path, file.handler, there.collect())
            })
            .collect()
    }

    #[test]
    fn a_jar_has_pages_and_data_and_what_its_own_jars_have() {
        let entry = |text: &str| {
            format!(
                r#"{{"name": "{text}", "category": "a:b", "icon": "a:c", "pages": [{{"type": "patchouli:text", "text": "Dig.$(br)Dig on."}}]}}"#
            )
        };
        let (english, korean) = (entry("First steps"), entry("첫걸음"));
        let inner = zip(&[(
            "assets/in/guides/in/guide/index.md",
            b"# Inside\n\nA page.\n",
        )]);
        let jar = zip(&[
            ("assets/a/patchouli_books/b/en_us/entries/one.json", english.as_bytes()),
            ("assets/a/patchouli_books/b/ko_kr/entries/one.json", korean.as_bytes()),
            ("assets/a/patchouli_books/b/de_de/entries/one.json", english.as_bytes()),
            ("assets/a/lang/en_us.json", br#"{"item.a.b": "Not a file of ours"}"#),
            ("assets/a/textures/en_us/entries/one.png", b"a picture"),
            (
                "data/a/advancements/root.json",
                br#"{"display": {"icon": {"item": "a:b"}, "title": "Stone age", "description": {"text": "Mine a stone"}}}"#,
            ),
            ("data/a/advancements/quiet.json", br#"{"criteria": {}}"#),
            ("data/a/recipes/b.json", br#"{"type": "minecraft:stonecutting", "name": "No text at all"}"#),
            ("META-INF/jars/in.jar", &inner),
        ]);
        assert_eq!(
            found(jar),
            [
                (
                    "assets/a/patchouli_books/b/en_us/entries/one.json".to_owned(),
                    Handler::Patchouli,
                    vec![true, false]
                ),
                (
                    "data/a/advancements/root.json".to_owned(),
                    Handler::Datapack,
                    vec![false, false]
                ),
                (
                    "assets/in/guides/in/guide/index.md".to_owned(),
                    Handler::Guide,
                    vec![false, false]
                ),
            ]
        );
    }

    #[test]
    fn a_file_has_its_rows_by_the_hash_of_their_texts() {
        let path = "kubejs/data/a/advancements/root.json";
        let bytes = r#"{"display": {"title": "Stone age", "description": "돌을 캐요"}}"#;
        let rows = of_file(path, bytes.as_bytes(), WAY).unwrap().rows;
        assert_eq!(
            rows,
            [
                (lock::hash(b"Stone age"), false),
                (lock::hash("돌을 캐요".as_bytes()), true)
            ]
        );
        for path in [
            "kubejs/server_scripts/a.js",
            "kubejs/assets/a/lang/en_us.json",
            "patchouli_books/b/ko_kr/entries/one.json",
            "config/a.toml",
        ] {
            assert!(!may_have(path, WAY), "{path}");
            assert_eq!(of_file(path, b"{}", WAY), None, "{path}");
        }
    }

    #[test]
    fn a_row_counts_when_there_is_a_word_in_it() {
        for (source, said, stand) in [
            ("Okay", Some("OK"), Stand::There),
            ("Settings here", Some("Settings here"), Stand::Open),
            ("Stone axe", Some("돌도끼"), Stand::There),
            ("Stone axe", None, Stand::Open),
            ("%s", None, Stand::Wordless),
            ("돌도끼", None, Stand::There),
        ] {
            assert_eq!(
                WAY.stand("item.a.b", source, said),
                stand,
                "{source}, {said:?}"
            );
        }
    }
}
