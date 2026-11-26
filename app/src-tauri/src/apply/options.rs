//! `options.txt` is `key:value` lines, and the game reads the last line of a
//! key. Only our lines change: the pack goes last in `resourcePacks`, where it
//! wins over every pack below it, mods' own text included, and `lang` when
//! asked. Every other line keeps its bytes and its place.

use serde::{Deserialize, Serialize};

const PACKS: &str = "resourcePacks";
const INCOMPATIBLE: &str = "incompatibleResourcePacks";
const LANG: &str = "lang";

/// What applying changed in the file, to take it back from a file the game
/// rewrote since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Edit {
    /// Our entry in `resourcePacks`.
    pub(super) pack: Option<String>,
    pub(super) lang: Option<Lang>,
}

/// `lang` before and after; `before` is none when the file had no `lang` line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lang {
    pub(super) before: Option<String>,
    pub(super) after: String,
}

/// The pack's id in the list: `file/<name>`, or the bare name before 1.13.
pub(super) fn pack_id(file: &str, legacy: bool) -> String {
    if legacy {
        file.to_owned()
    } else {
        format!("file/{file}")
    }
}

/// The game's name for a language: `ko_kr`, or `ko_KR` before 1.11.
pub(super) fn game_language(target: &str, uppercase_region: bool) -> String {
    match target.split_once('_') {
        Some((language, region)) if uppercase_region => {
            format!("{language}_{}", region.to_ascii_uppercase())
        }
        _ => target.to_owned(),
    }
}

struct Line<'a> {
    /// Without its line break.
    text: &'a str,
    /// `\r\n`, `\n` or nothing at the end of the file.
    end: &'a str,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    text.split_inclusive('\n')
        .map(|line| {
            let text = line
                .strip_suffix('\n')
                .map_or(line, |text| text.strip_suffix('\r').unwrap_or(text));
            Line {
                text,
                end: &line[text.len()..],
            }
        })
        .collect()
}

fn value<'a>(line: &Line<'a>, key: &str) -> Option<&'a str> {
    line.text
        .split_once(':')
        .filter(|(name, _)| *name == key)
        .map(|(_, value)| value)
}

fn last<'a>(lines: &[Line<'a>], key: &str) -> Option<(usize, &'a str)> {
    lines
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, line)| Some((index, value(line, key)?)))
}

/// A pack list as the game writes it: a JSON list of names.
fn names(value: &str) -> Option<Vec<String>> {
    serde_json::from_str(value.trim()).ok()
}

/// Whether `name` is `pack`, with or without the `file/` the game added in 1.13.
fn same_pack(name: &str, pack: &str) -> bool {
    fn bare(name: &str) -> &str {
        name.strip_prefix("file/").unwrap_or(name)
    }
    bare(name) == bare(pack)
}

/// Whether applying can put a pack in the list: there is none yet, or it reads.
pub(super) fn readable(text: &str) -> bool {
    last(&lines(text), PACKS).is_none_or(|(_, value)| names(value).is_some())
}

/// The language the game is set to.
pub(super) fn language(text: &str) -> Option<String> {
    last(&lines(text), LANG).map(|(_, value)| value.to_owned())
}

/// The file with `pack` last in `resourcePacks` and, given `lang`, the game in
/// that language; also the edit, none when nothing changes. None when the
/// pack list does not read as a list of names: the game ignores such a line,
/// and so does applying.
pub(super) fn edit(
    text: &str,
    pack: Option<&str>,
    lang: Option<&str>,
    legacy: bool,
) -> Option<(String, Option<Edit>)> {
    let lines = lines(text);
    let mut replaced = Vec::new();
    let mut added = Vec::new();
    if let Some(pack) = pack {
        let packs = last(&lines, PACKS);
        let mut list = match packs {
            Some((_, value)) => names(value)?,
            None if legacy => Vec::new(),
            None => vec!["vanilla".to_owned()],
        };
        list.retain(|name| !same_pack(name, pack));
        list.push(pack.to_owned());
        let line = format!("{PACKS}:{}", serde_json::to_string(&list).ok()?);
        match packs {
            Some((index, _)) => replaced.push((index, line)),
            None => added.push(line),
        }
    }
    let current = last(&lines, LANG);
    let lang = lang
        .filter(|target| current.is_none_or(|(_, value)| value != *target))
        .map(|target| Lang {
            before: current.map(|(_, value)| value.to_owned()),
            after: target.to_owned(),
        });
    if let Some(lang) = &lang {
        let line = format!("{LANG}:{}", lang.after);
        match current {
            Some((index, _)) => replaced.push((index, line)),
            None => added.push(line),
        }
    }
    let edit = (pack.is_some() || lang.is_some()).then(|| Edit {
        pack: pack.map(str::to_owned),
        lang,
    });
    Some((rebuild(text, &lines, &replaced, &[], &added), edit))
}

/// Take back `edit` from a file the game has rewritten since: our pack leaves
/// both pack lists, and `lang` goes back while it still says what was set.
pub(super) fn revert(text: &str, edit: &Edit) -> String {
    let lines = lines(text);
    let mut replaced = Vec::new();
    if let Some(pack) = &edit.pack {
        for (index, line) in lines.iter().enumerate() {
            for key in [PACKS, INCOMPATIBLE] {
                let Some(mut list) = value(line, key).and_then(names) else {
                    continue;
                };
                let before = list.len();
                list.retain(|name| !same_pack(name, pack));
                if list.len() != before
                    && let Ok(list) = serde_json::to_string(&list)
                {
                    replaced.push((index, format!("{key}:{list}")));
                }
            }
        }
    }
    let mut removed = Vec::new();
    if let Some(lang) = &edit.lang
        && let Some((index, value)) = last(&lines, LANG)
        && value == lang.after
    {
        match &lang.before {
            Some(before) => replaced.push((index, format!("{LANG}:{before}"))),
            None => removed.push(index),
        }
    }
    rebuild(text, &lines, &replaced, &removed, &[])
}

/// The lines with `replaced` swapped in (each keeping its line break),
/// `removed` left out and `added` at the end in the file's own line breaks.
fn rebuild(
    text: &str,
    lines: &[Line<'_>],
    replaced: &[(usize, String)],
    removed: &[usize],
    added: &[String],
) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + 64);
    for (index, line) in lines.iter().enumerate() {
        if removed.contains(&index) {
            continue;
        }
        match replaced.iter().find(|(at, _)| *at == index) {
            Some((_, new)) => out.push_str(new),
            None => out.push_str(line.text),
        }
        out.push_str(line.end);
    }
    for line in added {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(newline);
        }
        out.push_str(line);
        out.push_str(newline);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACK: &str = "file/All the Mods 한글패치 1.2.zip";

    fn enable(text: &str, lang: Option<&str>) -> (String, Edit) {
        let (out, edit) = edit(text, Some(PACK), lang, false).unwrap();
        (out, edit.unwrap())
    }

    #[test]
    fn enabling_keeps_every_other_line_and_puts_the_pack_on_top() {
        let text = "version:3955\r\nresourcePacks:[\"vanilla\",\"mod_resources\",\"file/Faithful.zip\"]\r\n\
                    someModKey:{\"a\":[1,2]}\r\nlang:en_us\r\n# not an option\r\nsoundCategory_music:0.3";
        let (out, edit) = enable(text, Some("ko_kr"));
        assert_eq!(
            out,
            "version:3955\r\nresourcePacks:[\"vanilla\",\"mod_resources\",\"file/Faithful.zip\",\"file/All the Mods 한글패치 1.2.zip\"]\r\n\
             someModKey:{\"a\":[1,2]}\r\nlang:ko_kr\r\n# not an option\r\nsoundCategory_music:0.3"
        );
        assert_eq!(
            edit,
            Edit {
                pack: Some(PACK.into()),
                lang: Some(Lang {
                    before: Some("en_us".into()),
                    after: "ko_kr".into()
                })
            }
        );
        // Ours already lower in the list moves to the top; a language that
        // already matches stays as it is.
        let text = "resourcePacks:[\"All the Mods 한글패치 1.2.zip\",\"vanilla\",\"file/X.zip\"]\nlang:ko_kr\n";
        let (out, edit) = enable(text, Some("ko_kr"));
        assert_eq!(
            out,
            "resourcePacks:[\"vanilla\",\"file/X.zip\",\"file/All the Mods 한글패치 1.2.zip\"]\nlang:ko_kr\n"
        );
        assert_eq!(edit.lang, None);
        assert_eq!(language(&out).as_deref(), Some("ko_kr"));
    }

    #[test]
    fn the_last_line_of_a_key_counts_and_missing_lines_are_added() {
        let text = "resourcePacks:[\"old\"]\nresourcePacks:[\"vanilla\"]\nfov:0.0";
        let (out, changed) = enable(text, Some("ja_jp"));
        assert_eq!(
            out,
            "resourcePacks:[\"old\"]\nresourcePacks:[\"vanilla\",\"file/All the Mods 한글패치 1.2.zip\"]\nfov:0.0\nlang:ja_jp\n"
        );
        assert_eq!(changed.lang.unwrap().before, None);
        let (out, _) = enable("fov:0.0\r\n", None);
        assert_eq!(
            out,
            "fov:0.0\r\nresourcePacks:[\"vanilla\",\"file/All the Mods 한글패치 1.2.zip\"]\r\n"
        );
        // Before 1.13 the list holds bare file names and no vanilla entry.
        let id = pack_id("Pack.zip", true);
        let language = game_language("ko_kr", true);
        let (out, _) = edit("lang:en_US\n", Some(&id), Some(&language), true).unwrap();
        assert_eq!(out, "lang:ko_KR\nresourcePacks:[\"Pack.zip\"]\n");
        // Overrides alone only switch the language, and nothing to change is no edit.
        let (out, only) = edit("lang:en_us\n", None, Some("ko_kr"), false).unwrap();
        assert_eq!(out, "lang:ko_kr\n");
        assert_eq!(only.unwrap().pack, None);
        assert_eq!(
            edit("lang:ko_kr\n", None, Some("ko_kr"), false),
            Some(("lang:ko_kr\n".into(), None))
        );
    }

    #[test]
    fn a_pack_list_the_game_cannot_read_is_left_alone() {
        assert!(edit("resourcePacks:[\"vanilla\",\n", Some(PACK), None, false).is_none());
        assert!(edit("resourcePacks:5\n", Some(PACK), None, false).is_none());
    }

    #[test]
    fn reverting_takes_back_only_our_entries_from_a_file_the_game_rewrote() {
        let (_, edit) = enable(
            "version:3955\nresourcePacks:[\"vanilla\"]\nlang:en_us\n",
            Some("ko_kr"),
        );
        // The game wrote the file again: other settings changed, the order is its own.
        let rewritten = "version:3955\nfov:0.5\nresourcePacks:[\"vanilla\",\"file/All the Mods 한글패치 1.2.zip\",\"file/New.zip\"]\n\
                         incompatibleResourcePacks:[\"file/All the Mods 한글패치 1.2.zip\"]\nlang:ko_kr\n";
        assert_eq!(
            revert(rewritten, &edit),
            "version:3955\nfov:0.5\nresourcePacks:[\"vanilla\",\"file/New.zip\"]\nincompatibleResourcePacks:[]\nlang:en_us\n"
        );
        // A language the person chose since stays; a lang line applying added goes.
        assert_eq!(revert("lang:ja_jp\n", &edit), "lang:ja_jp\n");
        let (_, added) = enable("fov:0.0\n", Some("ko_kr"));
        assert_eq!(revert("fov:0.0\nlang:ko_kr\n", &added), "fov:0.0\n");
    }
}
