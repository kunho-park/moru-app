//! The language a pack or a map is written in, told by its language files.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::archive::Archive;
use crate::handlers::lang_filename_locale;

/// Where a pack keeps what players read. A map has its resource pack beside
/// its world.
const PLACES: [&str; 7] = [
    "mods",
    "resourcepacks",
    "kubejs",
    "config",
    "datapacks",
    "resources",
    "resources.zip",
];
const DEPTH: usize = 12;
const ENGLISH: &str = "en_us";

/// The language most of the pack or map in `root` comes in, by its locale.
/// Mods from everywhere bring English along, so it takes much more of another
/// language to be written in that one. `None` without any language file.
pub fn main_language(root: &Path) -> Option<String> {
    let mut files = BTreeMap::new();
    if root.is_file() {
        count(root, 0, &mut files);
    } else {
        for place in PLACES {
            count(&root.join(place), DEPTH, &mut files);
        }
    }
    let english = files.get(ENGLISH).copied().unwrap_or(0);
    let (locale, most) = files.into_iter().max_by_key(|(_, files)| *files)?;
    Some(if english * 2 >= most {
        ENGLISH.to_owned()
    } else {
        locale
    })
}

fn count(path: &Path, depth: usize, files: &mut BTreeMap<String, usize>) {
    if path.is_dir() {
        let entries = fs::read_dir(path).into_iter().flatten().flatten();
        for entry in entries.filter(|_| depth > 0) {
            count(&entry.path(), depth - 1, files);
        }
        return;
    }
    let mut note = |name: &str| {
        if let Some(locale) = lang_filename_locale(name) {
            *files.entry(name[locale].to_ascii_lowercase()).or_default() += 1;
        }
    };
    let packed = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("jar") || extension.eq_ignore_ascii_case("zip")
    });
    if !packed {
        note(&path.to_string_lossy());
    } else if let Ok(archive) = Archive::open(path) {
        archive.names().iter().for_each(|name| note(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{NewMember, write_zip};

    #[test]
    fn a_pack_is_in_the_language_most_of_it_comes_in() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert_eq!(main_language(root), None);

        let mods = root.join("mods");
        fs::create_dir_all(&mods).unwrap();
        let jar = |name: &str, locales: &[&str]| {
            let paths: Vec<String> = locales
                .iter()
                .map(|locale| format!("assets/{name}/lang/{locale}.json"))
                .collect();
            let members: Vec<NewMember> = paths
                .iter()
                .map(|name| NewMember {
                    name,
                    data: b"{}",
                    deflate: false,
                })
                .collect();
            fs::write(
                mods.join(format!("{name}.jar")),
                write_zip(&members).unwrap(),
            )
            .unwrap();
        };
        // What everybody brings along says nothing about the pack.
        jar("one", &["zh_cn", "en_us", "ko_kr"]);
        jar("two", &["zh_cn"]);
        assert_eq!(main_language(root).as_deref(), Some("en_us"));
        let lang = root.join("kubejs/assets/pack/lang");
        fs::create_dir_all(&lang).unwrap();
        fs::write(lang.join("zh_cn.json"), "{}").unwrap();
        assert_eq!(main_language(root).as_deref(), Some("zh_cn"));
    }
}
