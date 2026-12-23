//! A modpack in one file: a launcher's export, or a game folder someone zipped.
//! Jars and resource packs are read where they are; a pack is laid out in a
//! folder, with what a scan reads and nothing else. Its worlds, logs and
//! libraries stay in the file.

use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::Path;

use serde_json::Value;
use zip::ZipArchive;

use crate::archive::{is_safe_name, portable_component};
use crate::scanner;

const MAX_BYTES: u64 = 32 << 30;
const MAX_FILES: usize = 200_000;
const MAX_INDEX: u64 = 64 << 20;
/// How many folders may be around the game's own.
const DEEPEST: usize = 3;

/// What launchers keep beside or in the game folder: the pack's name and
/// version, and its picture.
const LAUNCHER_FILES: [&str; 7] = [
    "minecraftinstance.json",
    "manifest.json",
    "modrinth.index.json",
    "instance.cfg",
    "mmc-pack.json",
    "icon.png",
    "pack.png",
];

pub struct PackZip {
    zip: ZipArchive<BufReader<File>>,
    /// Members by where they go. A later one takes an earlier one's place.
    files: Vec<(usize, String)>,
    /// Mods it only names: a launcher downloads them when it installs the pack.
    pub missing_mods: usize,
}

/// Where the game folder's files begin, a later folder's going over an
/// earlier one's, and how many mods are not among them.
struct Layout {
    folders: Vec<String>,
    missing_mods: usize,
}

impl PackZip {
    /// `None` when `path` holds no modpack, or is no ZIP at all.
    pub fn open(path: &Path) -> io::Result<Option<Self>> {
        let Ok(mut zip) = ZipArchive::new(BufReader::new(File::open(path)?)) else {
            return Ok(None);
        };
        let names: Vec<(usize, String)> = (0..zip.len())
            .filter_map(|index| {
                let name = zip.name_for_index(index)?.ok()?;
                // Some tools of Windows write its own separator.
                is_safe_name(&name).then(|| (index, name.replace('\\', "/")))
            })
            .collect();
        let read = |index| {
            let member = zip.by_index(index).ok()?;
            let mut json = Vec::new();
            member.take(MAX_INDEX).read_to_end(&mut json).ok()?;
            serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&json)).ok()
        };
        let Some(layout) = layout(&names, read) else {
            return Ok(None);
        };
        Ok(Some(Self {
            files: files(&names, &layout.folders),
            missing_mods: layout.missing_mods,
            zip,
        }))
    }

    /// Lay the pack out in `folder`, an empty one.
    pub fn unpack(&mut self, folder: &Path) -> io::Result<()> {
        if self.files.len() > MAX_FILES {
            return Err(io::Error::other("it holds too many files"));
        }
        let mut left = MAX_BYTES;
        for (index, name) in &self.files {
            let mut member = self.zip.by_index(*index)?;
            if member.is_symlink() {
                continue;
            }
            let size = member.size();
            left = left
                .checked_sub(size)
                .ok_or_else(|| io::Error::other("it is too large"))?;
            let path = folder.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            // No more than it said, whatever comes out of it.
            let written = io::copy(&mut (&mut member).take(size + 1), &mut File::create(path)?)?;
            if written != size {
                return Err(io::Error::other(format!("{name} is damaged")));
            }
        }
        Ok(())
    }
}

/// The members a scan reads, by their place in the game folder.
fn files(names: &[(usize, String)], folders: &[String]) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for folder in folders {
        let within = |(index, name): &(usize, String)| {
            let below = name.strip_prefix(folder.as_str())?;
            let wanted = scanner::reads(below) && below.split('/').all(portable_component);
            wanted.then(|| (*index, below.to_owned()))
        };
        found.extend(names.iter().filter_map(within));
    }
    let Some(game) = folders.first() else {
        return found;
    };
    let around = game.trim_end_matches('/').rsplit_once('/');
    let around = around.map_or(String::new(), |(above, _)| format!("{above}/"));
    for folder in [&around, game] {
        found.extend(names.iter().filter_map(|(index, name)| {
            let file = name.strip_prefix(folder.as_str())?;
            LAUNCHER_FILES
                .contains(&file)
                .then(|| (*index, file.to_owned()))
        }));
    }
    found
}

fn layout(
    names: &[(usize, String)],
    mut read: impl FnMut(usize) -> Option<Value>,
) -> Option<Layout> {
    let game = game_folder(names);
    let export = names.iter().find_map(|(index, name)| {
        let (above, file) = match name.rsplit_once('/') {
            Some((above, file)) => (format!("{above}/"), file),
            None => (String::new(), name.as_str()),
        };
        if above.matches('/').count() > 1 {
            return None;
        }
        match file {
            "manifest.json" => curseforge(&above, &read(*index)?),
            "modrinth.index.json" => Some(modrinth(&above, &read(*index)?)),
            _ => None,
        }
    });
    match (game, export) {
        // An instance with its mods in it, export or not.
        (Some((game, true)), Some(export)) if !export.folders.contains(&game) => {
            Some(Layout::whole(game))
        }
        (_, Some(export)) => Some(export),
        (Some((game, _)), None) => Some(Layout::whole(game)),
        (None, None) => None,
    }
}

impl Layout {
    fn whole(folder: String) -> Self {
        Self {
            folders: vec![folder],
            missing_mods: 0,
        }
    }
}

fn curseforge(above: &str, index: &Value) -> Option<Layout> {
    if index["manifestType"] != "minecraftModpack" {
        return None;
    }
    let folder = index["overrides"].as_str().unwrap_or("overrides");
    Some(Layout {
        folders: vec![format!("{above}{}/", folder.trim_matches('/'))],
        missing_mods: index["files"].as_array().map_or(0, Vec::len),
    })
}

fn modrinth(above: &str, index: &Value) -> Layout {
    let files = index["files"].as_array().into_iter().flatten();
    let mods = files.filter(|file| {
        let path = file["path"].as_str();
        path.is_some_and(|path| path.starts_with("mods/"))
    });
    Layout {
        folders: ["overrides/", "client-overrides/"]
            .map(|folder| format!("{above}{folder}"))
            .into(),
        missing_mods: mods.count(),
    }
}

/// The folder that has the mods, the outermost if there are several, and
/// whether there are any: a pack can be its quests and scripts alone.
fn game_folder(names: &[(usize, String)]) -> Option<(String, bool)> {
    let found = names.iter().filter_map(|(_, name)| {
        let mut above = 0;
        for part in name.split('/') {
            let rest = &name[above + part.len()..];
            let mods = part == "mods" && rest.ends_with(".jar") && rest.matches('/').count() == 1;
            let own = matches!(part, "config" | "kubejs") && rest.len() > 1;
            if mods || own {
                let depth = name[..above].matches('/').count();
                return (depth <= DEEPEST).then_some((!mods, depth, &name[..above]));
            }
            above += part.len() + 1;
        }
        None
    });
    let (no_mods, _, folder) = found.min()?;
    Some((folder.to_owned(), !no_mods))
}

#[cfg(test)]
mod tests;
