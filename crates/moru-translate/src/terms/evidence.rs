//! What tells which thing a name is, beside the lines that mention it: what
//! its mod counts the thing among, the row that explains it, the things
//! named after the same word, what it is made of, and how the game's own
//! translation says its words. Who sees only `Frostcap` takes it for weather.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::PathBuf;

use moru_core::archive::Archive;
use moru_core::glossary::miner::{TermCandidate, clean_text, is_name_key, name_key_prefix};
use moru_core::glossary::vanilla::Game;
use moru_core::glossary::{LangPair, TermOrigin, TermRule};
use moru_core::scanner::declared_mods;
use serde::Deserialize;
use serde_json::Value;

use crate::lane::LaneFile;

const MAX_TAG_BYTES: u64 = 1 << 20;
/// Lists shown of one thing, and other things shown of one word.
const MAX_LISTS: usize = 3;
const MAX_OTHERS: usize = 2;
/// Names of the game shown for one of their words.
const MAX_EXAMPLES: usize = 3;
const MAX_EXPLAINED_CHARS: usize = 110;
/// What is shown of a recipe.
const MAX_PARTS: usize = 4;
/// A word this short ties no names together.
const MIN_WORD_CHARS: usize = 4;
/// Words in names of the game that name nothing.
const SMALL_WORDS: [&str; 5] = ["the", "and", "with", "from", "for"];

/// Tags every mod loader and most mods share.
const COMMON: [&str; 7] = [
    "c",
    "forge",
    "neoforge",
    "fabric",
    "curios",
    "trinkets",
    "accessories",
];
/// The game's own tags that say what a thing is. The others are about how
/// blocks behave.
const GAME: [(&str, &str); 15] = [
    ("acquirable_job_site", "workstations of villagers"),
    ("aquatic", "water mobs"),
    ("arthropod", "arthropods"),
    ("crops", "crops"),
    ("fishes", "fish"),
    ("flowers", "flowers"),
    ("illager", "illagers"),
    ("music_discs", "music discs"),
    ("raiders", "raiders"),
    ("saplings", "saplings"),
    ("skeletons", "skeletons"),
    ("small_flowers", "flowers"),
    ("tall_flowers", "flowers"),
    ("undead", "the undead"),
    ("zombies", "zombies"),
];
/// Words of lists that are about rules, not about what is in them.
const RULES: [&str; 9] = [
    "black",
    "white",
    "immune",
    "support",
    "mineable",
    "replaceable",
    "reloc",
    "target",
    "needs",
];

/// What the mods of a pack say beside their texts.
#[derive(Debug, Default)]
pub(super) struct Mods {
    /// What they count a thing among, by its ID.
    lists: BTreeMap<String, Vec<String>>,
    /// What a thing is made of, by its ID.
    made: HashMap<String, String>,
    /// What the mods that the pack's texts name are called in the target
    /// language, by their names in lower case. `None` when their own files
    /// don't say.
    names: HashMap<String, Option<String>>,
}

#[derive(Deserialize)]
struct Tag {
    values: Vec<Value>,
}

impl Mods {
    /// Read from the data of the mods at `archives`, and the names of those
    /// at `jars`: what is about one of the `wanted` names. One that can't be
    /// read says nothing.
    pub fn read(
        archives: &[PathBuf],
        jars: &[PathBuf],
        wanted: &HashSet<String>,
        pair: &LangPair,
        stop: impl Fn() -> bool,
    ) -> Mods {
        let mut mods = Mods::default();
        let ids: HashSet<String> = wanted.iter().map(|name| id_of(name)).collect();
        for path in archives.iter().take_while(|_| !stop()) {
            if let Ok(mut archive) = Archive::open(path) {
                mods.take(&mut archive, &ids);
            }
        }
        for path in jars.iter().take_while(|_| !stop()) {
            if let Ok(mut archive) = Archive::open(path) {
                mods.name(&mut archive, wanted, pair);
            }
        }
        mods
    }

    fn take<R: Read + Seek>(&mut self, archive: &mut Archive<R>, wanted: &HashSet<String>) {
        let mut bytes = Vec::new();
        for member in archive.members() {
            let list = list_of(&member.name);
            if list.is_none() && !recipe_of(&member.name).is_some_and(|id| wanted.contains(id)) {
                continue;
            }
            let read = archive.read_index_into(member.index, &mut bytes, MAX_TAG_BYTES);
            if read.is_err() {
                continue;
            }
            let Some((space, list)) = list else {
                if let Some((id, made)) = serde_json::from_slice(&bytes).ok().and_then(made) {
                    self.made.entry(id).or_insert(made);
                }
                continue;
            };
            let Ok(tag) = serde_json::from_slice::<Tag>(&bytes) else {
                continue;
            };
            for value in &tag.values {
                let id = value.as_str().or_else(|| value.get("id")?.as_str());
                let Some(id) = id.filter(|id| !id.starts_with('#')) else {
                    continue;
                };
                let lists = self.lists.entry(id.to_owned()).or_default();
                if let Some(shown) = shown(space, list, id)
                    && lists.len() < MAX_LISTS
                    && !lists.contains(&shown)
                {
                    lists.push(shown);
                }
            }
        }
    }

    /// The names a jar goes by, and what its own files call it.
    fn name<R: Read + Seek>(
        &mut self,
        archive: &mut Archive<R>,
        wanted: &HashSet<String>,
        pair: &LangPair,
    ) {
        for name in declared_mods(archive).into_values().flatten() {
            let known = name.to_lowercase();
            if wanted.contains(&known) {
                let own = own_name(archive, &name, pair);
                self.names.entry(known).or_insert(own);
            }
        }
    }

    fn lists(&self, id: &str) -> &[String] {
        self.lists.get(id).map_or(&[], Vec::as_slice)
    }

    /// What `candidate` is called when it is a mod: as its own files say, or
    /// else in its own letters. A thing of the same name needs one of its own,
    /// and `The Something` is as often a place one goes to.
    pub fn called(&self, candidate: &TermCandidate) -> Option<String> {
        if candidate.from_name_key {
            return None;
        }
        match self.names.get(&candidate.term.to_lowercase())? {
            Some(own) => Some(own.clone()),
            None => (!candidate.term.starts_with("The ")).then(|| candidate.term.clone()),
        }
    }
}

/// `natures_compass`, as the ID of `nature's compass` is made.
fn id_of(name: &str) -> String {
    let letters = name.chars().filter(|c| !matches!(c, '\'' | '’'));
    letters.map(|c| if c == ' ' { '_' } else { c }).collect()
}

/// `lamp` of `data/skies/recipes/crafting/lamp.json`.
fn recipe_of(member: &str) -> Option<&str> {
    let (_, rest) = member.strip_prefix("data/")?.split_once('/')?;
    let rest = ["recipes/", "recipe/"]
        .iter()
        .find_map(|folder| rest.strip_prefix(folder))?;
    rest.strip_suffix(".json")?.rsplit('/').next()
}

/// The ID of what a recipe makes, and what of: `crafted from glass, stick`.
fn made(recipe: Value) -> Option<(String, String)> {
    fn id(value: &Value) -> Option<&str> {
        let named = |field: &str| value.get(field)?.as_str();
        value
            .as_str()
            .or_else(|| named("item"))
            .or_else(|| named("id"))
            .or_else(|| named("tag"))
    }
    fn gather(value: &Value, parts: &mut Vec<String>) {
        if let Some(id) = id(value) {
            // `forge:ingots/copper` are copper ingots.
            let path = id.split_once(':').map_or(id, |(_, path)| path);
            let words: Vec<&str> = path.split('/').rev().collect();
            let part = words.join(" ").replace('_', " ");
            if parts.len() < MAX_PARTS && !parts.contains(&part) {
                parts.push(part);
            }
            return;
        }
        match value {
            Value::Array(values) => values.iter().for_each(|value| gather(value, parts)),
            Value::Object(values) => values.values().for_each(|value| gather(value, parts)),
            _ => {}
        }
    }
    let result = recipe.get("result").and_then(id);
    let result = result.or_else(|| id(recipe.get("results")?.get(0)?))?;
    let mut parts = Vec::new();
    for field in ["key", "ingredients", "ingredient", "base", "addition"] {
        if let Some(value) = recipe.get(field) {
            gather(value, &mut parts);
        }
    }
    let kind = recipe.get("type").and_then(Value::as_str)?;
    let kind = kind.rsplit([':', '/']).next()?.replace('_', " ");
    let how = match kind.starts_with("crafting") {
        true => "crafted".to_owned(),
        false => format!("made by {kind}"),
    };
    (!parts.is_empty()).then(|| {
        (
            result.to_owned(),
            format!("{how} from {}", parts.join(", ")),
        )
    })
}

/// What a mod's language files call the mod `name` in the target language of
/// `pair`: its tab in the inventory or its book is named after it.
fn own_name<R: Read + Seek>(
    archive: &mut Archive<R>,
    name: &str,
    pair: &LangPair,
) -> Option<String> {
    let ending = format!("/lang/{}.json", pair.source);
    let files: Vec<String> = archive
        .members()
        .into_iter()
        .filter(|member| member.name.starts_with("assets/") && member.name.ends_with(&ending))
        .map(|member| member.name.clone())
        .collect();
    let mut texts = |path: &str| -> Option<HashMap<String, Value>> {
        serde_json::from_slice(&archive.read(path).ok()??).ok()
    };
    files.iter().find_map(|path| {
        let folder = path.strip_suffix(&format!("{}.json", pair.source))?;
        let target = texts(&format!("{folder}{}.json", pair.target))?;
        let source = texts(path)?;
        let mut called: Vec<(&String, String)> = source
            .iter()
            .filter(|(_, text)| text.as_str().is_some_and(|text| clean_text(text) == name))
            .filter_map(|(key, _)| Some((key, clean_text(target.get(key)?.as_str()?))))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        called.sort();
        called.into_iter().next().map(|(_, text)| text)
    })
}

/// `forge` and `gems/moonstone` of `data/forge/tags/items/gems/moonstone.json`.
fn list_of(member: &str) -> Option<(&str, &str)> {
    let (space, rest) = member.strip_prefix("data/")?.split_once("/tags/")?;
    let rest = rest.strip_suffix(".json")?;
    let list = [
        "items/",
        "item/",
        "blocks/",
        "block/",
        "entity_types/",
        "entity_type/",
        "worldgen/biome/",
        "point_of_interest_type/",
    ];
    let list = list.iter().find_map(|kind| rest.strip_prefix(kind))?;
    Some((space, list))
}

/// A list as whoever settles names reads it; `None` when it says nothing
/// about what `id` is.
fn shown(space: &str, list: &str, id: &str) -> Option<String> {
    let (own, name) = id.split_once(':')?;
    if space == "minecraft" {
        let (_, shown) = GAME.iter().find(|(known, _)| *known == list)?;
        return Some((*shown).to_owned());
    }
    if space != own && !COMMON.contains(&space) || RULES.iter().any(|rule| list.contains(rule)) {
        return None;
    }
    // `gems/moonstone` says of a moonstone that it is a gem.
    let mut parts: Vec<&str> = list.split('/').collect();
    while parts.last().is_some_and(|last| name.contains(last)) {
        parts.pop();
    }
    (!parts.is_empty()).then(|| parts.join(" / ").replace('_', " "))
}

/// The mod and the thing a name key is about: `skies` and `lamp` of
/// `item.skies.lamp` and `attribute.name.skies.lamp`.
fn thing(key: &str) -> Option<(&str, &str)> {
    let kind = |part: &str| name_key_prefix(&format!("{part}.")).is_some();
    let mut parts = key.split('.');
    let first = parts.next()?;
    let mut parts = parts.skip_while(|part| *part == "name");
    let (second, name) = (parts.next()?, parts.next()?);
    if kind(first) {
        Some((second, name))
    } else {
        kind(second).then_some((first, name))
    }
}

/// How the game's translation says the words its names are made of.
#[derive(Default)]
struct Official(HashMap<String, Vec<(String, String)>>);

impl Official {
    fn of(rules: &[TermRule], game: Option<&Game>) -> Self {
        let mut words: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let named = |rule: &&TermRule| {
            rule.origin == TermOrigin::Vanilla && game.is_some_and(|game| game.names(&rule.source))
        };
        let mut rules: Vec<&TermRule> = rules.iter().filter(named).collect();
        // The shortest name shows a word best.
        rules.sort_by_key(|rule| rule.source.split(' ').count());
        for rule in rules {
            let own = rule.source.split(' ').map(str::to_lowercase);
            // `Ore`, `Egg` and `Ice` say what a thing is; `of` does not.
            let own = own.filter(|word| word.chars().count() > 2);
            for word in own.filter(|word| !SMALL_WORDS.contains(&word.as_str())) {
                let examples = words.entry(word).or_default();
                if examples.len() < MAX_EXAMPLES {
                    examples.push((rule.source.clone(), rule.target.clone()));
                }
            }
        }
        Official(words)
    }

    /// The words of `names` in names of the game, a line each and every name
    /// once.
    fn listed<'n>(&self, names: impl Iterator<Item = &'n str>) -> String {
        let mut seen = HashSet::new();
        let mut shown = HashSet::new();
        let mut lines = String::new();
        for word in names.flat_map(|name| name.split(' ')) {
            let word = word.to_lowercase();
            let examples = self
                .0
                .get(&word)
                .or_else(|| self.0.get(word.strip_suffix('s')?));
            let Some(examples) = examples.filter(|_| seen.insert(word.clone())) else {
                continue;
            };
            let new = examples.iter().filter(|name| shown.insert(*name));
            let new = new.map(|(source, target)| format!("{source} → {target}"));
            let new = new.collect::<Vec<_>>();
            if !new.is_empty() {
                lines.push_str(&new.join(", "));
                lines.push('\n');
            }
        }
        lines
    }
}

pub(super) struct Evidence<'a> {
    mods: Mods,
    /// The key that gives a name, by the name in lower case.
    keys: HashMap<String, &'a str>,
    /// The row that explains the thing a key names.
    explained: HashMap<&'a str, String>,
    /// The things named after a word that only one name has and that is not
    /// the game's, by the word.
    others: HashMap<String, Vec<String>>,
    official: Official,
}

impl<'a> Evidence<'a> {
    pub fn new(
        files: &'a [LaneFile],
        candidates: &[TermCandidate],
        mods: Mods,
        rules: &[TermRule],
        game: Option<&Game>,
    ) -> Self {
        let wanted: HashSet<String> = candidates
            .iter()
            .map(|candidate| candidate.term.to_lowercase())
            .collect();
        let rows = || files.iter().flat_map(|file| &file.source);
        let mut keys: HashMap<String, &str> = HashMap::new();
        for (key, text) in rows().filter(|(key, _)| is_name_key(key)) {
            let name = clean_text(text).to_lowercase();
            if wanted.contains(&name) {
                keys.entry(name).or_insert(key);
            }
        }
        let named: HashSet<&str> = keys.values().copied().collect();
        let mut explained: HashMap<&str, String> = HashMap::new();
        for (key, text) in rows().filter(|(key, _)| !is_name_key(key)) {
            let above =
                std::iter::successors(key.rsplit_once('.'), |(key, _)| key.rsplit_once('.'));
            let owner = above.take(3).find_map(|(above, _)| named.get(above));
            if let Some(owner) = owner
                && !explained.contains_key(owner)
            {
                let text = clean_text(text);
                if text.contains(' ') {
                    explained.insert(owner, text.chars().take(MAX_EXPLAINED_CHARS).collect());
                }
            }
        }
        // Names with a word in common are settled side by side and tell of
        // it themselves; a word that only one has needs the mod's IDs.
        let mut had: HashMap<&str, usize> = HashMap::new();
        for word in wanted.iter().flat_map(|name| name.split(' ')) {
            *had.entry(word).or_default() += 1;
        }
        let rare = |word: &str| {
            word.len() >= MIN_WORD_CHARS
                && had.get(word) == Some(&1)
                && !game.is_some_and(|game| game.uses(word))
        };
        let mut others: HashMap<String, Vec<String>> = HashMap::new();
        for id in mods.lists.keys() {
            let name = id.split_once(':').map_or(id.as_str(), |(_, name)| name);
            for word in name.split('_').filter(|word| rare(word)) {
                others.entry(word.to_owned()).or_default().push(id.clone());
            }
        }
        Evidence {
            mods,
            keys,
            explained,
            others,
            official: Official::of(rules, game),
        }
    }

    /// What the thing is, as far as its key and its mod say: `item of aether,
    /// among gems`.
    pub fn what(&self, candidate: &TermCandidate) -> String {
        let key = self.keys.get(&candidate.term.to_lowercase());
        let mut what = candidate.kind.clone().unwrap_or_default();
        if key.is_some_and(|key| key.starts_with("tag.")) {
            return format!("group of {what}s");
        }
        let thing = key.and_then(|key| thing(key));
        if let Some((space, name)) = thing {
            if !what.is_empty() {
                what.push_str(&format!(" of {}", space.replace('_', " ")));
            }
            let id = format!("{space}:{name}");
            let lists = self.mods.lists(&id);
            if !lists.is_empty() {
                what.push_str(&format!(", among {}", lists.join(", ")));
            }
            if let Some(made) = self.mods.made.get(&id) {
                what.push_str(&format!(", {made}"));
            }
        }
        what
    }

    /// `Frostcap Oven — block of skies, in 3 rows: "…" / "…"; explained: "…";
    /// there is also frostcap mushroom (mushrooms)`.
    pub fn line(&self, candidate: &TermCandidate) -> String {
        let (about, lines) = (self.about(candidate), self.lines(candidate));
        format!("{}{about}{lines}", candidate.term)
    }

    /// ` — block of skies, in 3 rows`, as far as anything is known.
    pub fn about(&self, candidate: &TermCandidate) -> String {
        let what = self.what(candidate);
        let rows = match candidate.count {
            0 | 1 => String::new(),
            rows => format!("in {rows} rows"),
        };
        let about = [what, rows].into_iter().filter(|part| !part.is_empty());
        let about = about.collect::<Vec<_>>().join(", ");
        match about.is_empty() {
            true => about,
            false => format!(" — {about}"),
        }
    }

    /// The lines that mention it, what explains it and what is named like
    /// it: `: "…" / "…"; explained: "…"`.
    pub fn lines(&self, candidate: &TermCandidate) -> String {
        let mut line = String::new();
        for (index, context) in candidate.contexts.iter().enumerate() {
            line.push_str(if index == 0 { ": " } else { " / " });
            line.push_str(&format!("\"{context}\""));
        }
        let term = candidate.term.to_lowercase();
        if let Some(text) = self.keys.get(&term).and_then(|key| self.explained.get(key)) {
            line.push_str(&format!("; explained: \"{text}\""));
        }
        let others = self.others(&term);
        if !others.is_empty() {
            line.push_str(&format!("; there is also {}", others.join(", ")));
        }
        line
    }

    /// Things that nobody has a row for but are named after one of the words
    /// of `term`.
    fn others(&self, term: &str) -> Vec<String> {
        let ids = term.split(' ').filter_map(|word| self.others.get(word));
        let mut others: Vec<(bool, String)> = Vec::new();
        for id in ids.flatten() {
            let name = id.split_once(':').map_or(id.as_str(), |(_, name)| name);
            let name = name.replace('_', " ");
            if name == term || self.keys.contains_key(&name) {
                continue;
            }
            let lists = self.mods.lists(id);
            others.push(match lists {
                [] => (true, name),
                lists => (false, format!("{name} ({})", lists.join(", "))),
            });
        }
        // Those that say what they are come first.
        others.sort();
        others.truncate(MAX_OTHERS);
        others.into_iter().map(|(_, other)| other).collect()
    }

    /// The words of `names` as the game's translation has them.
    pub fn official<'n>(&self, names: impl Iterator<Item = &'n str>) -> String {
        self.official.listed(names)
    }
}

#[cfg(test)]
mod tests {
    use moru_core::archive::{NewMember, write_zip};
    use moru_core::glossary::vanilla;

    use super::*;

    fn candidate(term: &str, kind: &str) -> TermCandidate {
        TermCandidate {
            term: term.into(),
            kind: Some(kind.into()),
            count: 2,
            from_name_key: true,
            contexts: vec![format!("Find a {term}.")],
        }
    }

    #[test]
    fn a_name_comes_with_what_its_mod_and_the_game_say_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("skies.jar");
        let tag = |name: &'static str, data: &'static str| NewMember {
            name,
            data: data.as_bytes(),
            deflate: true,
        };
        let jar = write_zip(&[
            tag(
                "data/forge/tags/items/mushrooms.json",
                r#"{"values": ["skies:frostcap_mushroom"]}"#,
            ),
            tag(
                "data/skies/tags/items/gems/sunstone.json",
                r##"{"values": [{"id": "skies:sunstone", "required": false}, "#skies:all"]}"##,
            ),
            tag(
                "data/minecraft/tags/blocks/mineable/axe.json",
                r#"{"values": ["skies:frostcap_oven"]}"#,
            ),
            tag("data/skies/tags/items/broken.json", "{"),
            tag(
                "data/skies/recipes/crafting/frostcap_oven.json",
                r##"{"type": "minecraft:crafting_shaped", "pattern": ["#A"],
                    "key": {"#": {"item": "skies:frostcap"}, "A": {"tag": "forge:ingots/iron"}},
                    "result": {"item": "skies:frostcap_oven"}}"##,
            ),
            tag(
                "fabric.mod.json",
                r#"{"id": "skies", "name": "Wide Skies"}"#,
            ),
            tag(
                "assets/skies/lang/en_us.json",
                r#"{"itemGroup.skies": "Wide Skies", "item.skies.lamp": "Lamp"}"#,
            ),
            tag(
                "assets/skies/lang/ko_kr.json",
                r#"{"itemGroup.skies": "넓은 하늘", "item.skies.lamp": ""}"#,
            ),
        ]);
        std::fs::write(&path, jar.unwrap()).unwrap();
        let missing = dir.path().join("gone.jar");
        let jars = [missing, path];
        let wanted = ["frostcap oven", "wide skies"].map(str::to_owned);
        let pair = LangPair::new("en_us", "ko_kr");
        let read = |pair: &LangPair| {
            Mods::read(&jars, &jars, &HashSet::from(wanted.clone()), pair, || false)
        };
        let mods = read(&pair);
        let in_a_line = |term: &str| TermCandidate {
            from_name_key: false,
            ..candidate(term, "")
        };
        let skies = in_a_line("Wide Skies");
        assert_eq!(mods.called(&skies).as_deref(), Some("넓은 하늘"));
        // Nobody knows another name for it, and a thing is no mod.
        let german = read(&LangPair::new("en_us", "de_de"));
        assert_eq!(german.called(&skies).as_deref(), Some("Wide Skies"));
        assert_eq!(mods.called(&candidate("Wide Skies", "item")), None);
        assert_eq!(mods.called(&in_a_line("Frostcap Oven")), None);
        let rows = [
            ("block.skies.frostcap_oven", "Frostcap Oven"),
            ("item.skies.sunstone", "Sunstone"),
            ("item.skies.sunstone.desc", "It is warm to the touch."),
            ("tag.item.skies.warm", "Warm Things"),
            ("attribute.name.skies.warmth", "Warmth"),
        ];
        let files = [LaneFile {
            path: "mods/skies.jar!/assets/skies/lang/en_us.json".into(),
            handler: "language".into(),
            namespace: "skies".into(),
            source: rows
                .iter()
                .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
                .collect(),
            existing: Default::default(),
        }];
        let candidates = [
            candidate("Frostcap Oven", "block"),
            candidate("Sunstone", "item"),
            candidate("Warm Things", "item"),
            candidate("Warmth", "attribute"),
        ];
        let game = vanilla::game("en_us");
        let rule = |source: &str, target: &str| TermRule::new(source, target, TermOrigin::Vanilla);
        let rules = [
            rule("Iron Nugget", "철 조각"),
            rule("Gold Nugget", "금 조각"),
            rule("Hold", "누르기"),
        ];
        let evidence = Evidence::new(&files, &candidates, mods, &rules, game.as_deref());
        assert_eq!(
            candidates.each_ref().map(|name| evidence.line(name)),
            [
                "Frostcap Oven — block of skies, crafted from frostcap, iron ingots, \
                 in 2 rows: \"Find a Frostcap Oven.\"; \
                 there is also frostcap mushroom (mushrooms)",
                "Sunstone — item of skies, among gems, in 2 rows: \"Find a Sunstone.\"; \
                 explained: \"It is warm to the touch.\"",
                "Warm Things — group of items, in 2 rows: \"Find a Warm Things.\"",
                "Warmth — attribute of skies, in 2 rows: \"Find a Warmth.\"",
            ]
        );
        // Each of the game's names once, whichever word brings it up.
        let words = ["Dark Metal Nuggets", "Hold", "Golden Nugget", "Gold Hammer"];
        assert_eq!(
            evidence.official(words.into_iter()),
            "Iron Nugget → 철 조각, Gold Nugget → 금 조각\n"
        );
    }
}
