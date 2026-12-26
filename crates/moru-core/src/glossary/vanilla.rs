//! Vanilla glossary derived from the game's own lang files.
//!
//! The official 1.21.5 lang files for en_us, ja_jp, ko_kr and zh_cn ship in
//! `assets/vanilla/` (from InventivetalentDev/minecraft-assets); any ordered
//! pair of them yields a glossary. moru.gg publishes the en_us → ko_kr
//! result as the vanilla rows of its snapshot, so the derivation has to stay
//! byte-for-byte what v1's builder produced.
//!
//! That derivation keeps every key whose texts differ, interface strings
//! (`Hold`, `Right`, colours) included. [`Game`] tells the game's content
//! names from them when a run uses the rules.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use indexmap::IndexMap;

use super::{LangPair, TermOrigin, TermRule};

/// The game version the bundled lang files come from.
pub const VANILLA_VERSION: &str = "1.21.5";

const LANG_FILES: [(&str, &str); 4] = [
    (
        "en_us",
        include_str!("../../assets/vanilla/1.21.5/en_us.json"),
    ),
    (
        "ja_jp",
        include_str!("../../assets/vanilla/1.21.5/ja_jp.json"),
    ),
    (
        "ko_kr",
        include_str!("../../assets/vanilla/1.21.5/ko_kr.json"),
    ),
    (
        "zh_cn",
        include_str!("../../assets/vanilla/1.21.5/zh_cn.json"),
    ),
];

/// Key prefix → category, first match wins (`item` also takes `itemGroup`,
/// as v1's did).
const CATEGORIES: [(&str, &str); 12] = [
    ("block", "block"),
    ("item", "item"),
    ("entity", "entity"),
    ("effect", "effect"),
    ("enchantment", "effect"),
    ("biome", "biome"),
    ("gui", "ui"),
    ("menu", "ui"),
    ("advancements", "ui"),
    ("subtitles", "other"),
    ("death", "other"),
    ("commands", "other"),
];

/// Namespaces whose names get referenced from arbitrary other keys (a boss
/// name turns up in advancements, boss bars, mod keys). When one sense of a
/// homograph lives here it stays unscoped as the default reading; the order
/// breaks ties when several senses qualify.
const OPEN_KEY_NAMESPACES: [&str; 3] = ["entity", "block", "item"];

/// One derived rule with the key that defined it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VanillaTerm {
    pub key: String,
    pub source: String,
    pub target: String,
    pub category: &'static str,
    pub key_scope: Vec<String>,
}

impl VanillaTerm {
    pub fn to_rule(&self) -> TermRule {
        TermRule::new(&self.source, &self.target, TermOrigin::Vanilla).with_scope(&self.key_scope)
    }
}

/// Beginnings of the keys of what the game writes on buttons, screens and
/// keys, those a text most likely means first.
const LABELS: [&str; 6] = [
    "gui.",
    "menu.",
    "options.",
    "key.",
    "container.",
    "selectWorld.",
];

type Labels = HashMap<String, String>;
/// By the two locales of a pair.
static ALL_LABELS: LazyLock<Mutex<HashMap<String, Labels>>> = LazyLock::new(Mutex::default);

/// What the game shows its player for the button or key that is `text` in
/// the source language of `pair`: `뒤로` for `Back`.
pub fn label(pair: &LangPair, text: &str) -> Option<String> {
    let of = format!("{} {}", pair.source, pair.target);
    let mut all = ALL_LABELS.lock().unwrap_or_else(|e| e.into_inner());
    let labels = all.entry(of).or_insert_with(|| {
        let (Some(source), Some(target)) = (lang_file(&pair.source), lang_file(&pair.target))
        else {
            return Labels::new();
        };
        let mut labels = Labels::new();
        for begins in LABELS {
            let own = source.iter().filter(|(key, _)| key.starts_with(begins));
            for (key, text) in own.filter(|(_, text)| !text.contains('%')) {
                if let Some(shown) = target.get(key) {
                    let bare = |text: &str| text.trim_end_matches(['.', '…']).to_owned();
                    labels.entry(bare(text)).or_insert_with(|| bare(shown));
                }
            }
        }
        labels
    });
    labels.get(text).cloned()
}

/// Locales with a bundled lang file.
pub fn locales() -> impl Iterator<Item = &'static str> {
    LANG_FILES.iter().map(|(locale, _)| *locale)
}

/// The bundled lang file of `locale`, parsed in file order.
pub fn lang_file(locale: &str) -> Option<IndexMap<String, String>> {
    let (_, text) = LANG_FILES.iter().find(|(name, _)| *name == locale)?;
    Some(serde_json::from_str(text).expect("bundled vanilla lang files are valid JSON"))
}

/// Key kinds whose `<kind>.minecraft.<id>` entries name the game's content,
/// the names a mod's text may borrow, `attribute.name.<id>` what a player has
/// more or less of and `gameMode.<id>` how one plays. Deeper keys under them
/// are interface pieces: firework colours (`Red`), bundle states (`Empty`),
/// pattern blurbs.
const CONTENT_KINDS: [&str; 8] = [
    "block",
    "item",
    "entity",
    "effect",
    "enchantment",
    "biome",
    "attribute",
    "gameMode",
];

/// Kinds whose one-word names are everyday words: `Infested`, `Speed` or
/// `Plains` in a sentence are hardly ever the game's.
const EVERYDAY_KINDS: [&str; 4] = ["effect", "enchantment", "biome", "attribute"];

/// What the game itself calls so is no name anybody uses for it.
const TECHNICAL: [&str; 5] = [
    "entity.minecraft.interaction",
    "entity.minecraft.item",
    "entity.minecraft.marker",
    "entity.minecraft.player",
    "gameMode.changed",
];

/// Other names of the game that a text uses for something else as often: a
/// weight is `Light`, the dead are `Drowned`, and Japanese writes the peony
/// like a button.
const EVERYDAY: [&str; 31] = [
    "block.minecraft.air",
    "block.minecraft.barrier",
    "block.minecraft.chain",
    "block.minecraft.conduit",
    "block.minecraft.crafter",
    "block.minecraft.dropper",
    "block.minecraft.fire",
    "block.minecraft.light",
    "block.minecraft.observer",
    "block.minecraft.peony",
    "block.minecraft.smoker",
    "block.minecraft.target",
    "block.minecraft.vault",
    "entity.minecraft.breeze",
    "entity.minecraft.creaking",
    "entity.minecraft.drowned",
    "entity.minecraft.giant",
    "entity.minecraft.guardian",
    "entity.minecraft.husk",
    "entity.minecraft.painting",
    "entity.minecraft.phantom",
    "entity.minecraft.stray",
    "item.minecraft.bow",
    "item.minecraft.brush",
    "item.minecraft.bundle",
    "item.minecraft.filled_map",
    "item.minecraft.lead",
    "item.minecraft.shield",
    "item.minecraft.sign",
    "item.minecraft.stick",
    "item.minecraft.string",
];

/// The game's own text in one locale, read from its bundled lang file:
/// which texts name the game's content and which keys are the game's.
/// Matching texts rather than derived rules also recognises synced rows,
/// which carry no key, and rules derived from another game version.
#[derive(Debug, Default)]
pub struct Game {
    /// Each with what it names; what is listed first in [`CONTENT_KINDS`]
    /// when it names more than one thing.
    names: HashMap<String, usize>,
    everyday: HashSet<String>,
    /// The words those names are made of, lower case.
    words: HashSet<String>,
    keys: HashSet<String>,
}

impl Game {
    fn read(lang: IndexMap<String, String>) -> Self {
        let mut game = Game::default();
        for (key, text) in lang {
            // `entity.minecraft.villager.mason`: what villagers are by trade.
            let trade = key
                .strip_prefix("entity.minecraft.villager.")
                .is_some_and(|trade| trade != "none");
            let mut parts = key.split('.').take(if trade { 3 } else { usize::MAX });
            let kind = match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some("attribute"), Some("name"), Some(_), _) => Some("attribute"),
                (Some("gameMode"), Some(_), None, _) => Some("gameMode"),
                (Some(kind), Some("minecraft"), Some(_), None) => Some(kind),
                _ => None,
            };
            if let Some(kind) = kind
                && !TECHNICAL.contains(&key.as_str())
                && let Some(kind) = CONTENT_KINDS.iter().position(|known| *known == kind)
            {
                let words = text.split_whitespace().map(str::to_lowercase);
                game.words.extend(words);
                let everyday = trade
                    || EVERYDAY_KINDS.contains(&CONTENT_KINDS[kind])
                    || EVERYDAY.contains(&key.as_str());
                if everyday && !text.contains(' ') {
                    game.everyday.insert(text.clone());
                }
                game.names
                    .entry(text)
                    .and_modify(|first| *first = kind.min(*first))
                    .or_insert(kind);
            }
            game.keys.insert(key);
        }
        game
    }

    /// Whether `text` is the game's name for a block, item, entity, effect,
    /// enchantment, biome or game mode, not an interface string such as `Hold`.
    pub fn names(&self, text: &str) -> bool {
        self.names.contains_key(text)
    }

    /// What `text` names in the game: `block`, `item`, `mob`, `effect`,
    /// `enchantment`, `biome`, `attribute` or `game mode`.
    pub fn kind(&self, text: &str) -> Option<&'static str> {
        Some(match CONTENT_KINDS[*self.names.get(text)?] {
            "entity" => "mob",
            "gameMode" => "game mode",
            kind => kind,
        })
    }

    /// Whether the game's name `text` is a word any sentence may use.
    pub fn is_everyday(&self, text: &str) -> bool {
        self.everyday.contains(text)
    }

    /// Whether some name of the game has `word`, in lower case, in it.
    pub fn uses(&self, word: &str) -> bool {
        self.words.contains(word)
    }

    /// Whether `key` is one of the game's own keys rather than a mod's.
    pub fn defines(&self, key: &str) -> bool {
        self.keys.contains(key)
    }
}

static GAMES: LazyLock<Mutex<HashMap<String, Arc<Game>>>> = LazyLock::new(Mutex::default);

/// The game's own text in `locale`, read once per process; `None` when no
/// lang file of that locale is bundled.
pub fn game(locale: &str) -> Option<Arc<Game>> {
    if let Some(game) = GAMES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(locale)
    {
        return Some(Arc::clone(game));
    }
    let game = Arc::new(Game::read(lang_file(locale)?));
    let mut games = GAMES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Some(Arc::clone(games.entry(locale.to_owned()).or_insert(game)))
}

type Cache = Mutex<HashMap<LangPair, Arc<Vec<TermRule>>>>;
static RULES: LazyLock<Cache> = LazyLock::new(Cache::default);

/// The vanilla rules of `pair`, built once per process; `None` when either
/// locale has no bundled lang file.
pub fn rules(pair: &LangPair) -> Option<Arc<Vec<TermRule>>> {
    rules_controlled(pair, &|| false)
}

pub fn rules_controlled(pair: &LangPair, stop: &dyn Fn() -> bool) -> Option<Arc<Vec<TermRule>>> {
    if stop() || pair.source == pair.target {
        return None;
    }
    if let Some(rules) = RULES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(pair)
    {
        return Some(Arc::clone(rules));
    }
    let rules = Arc::new(build_rules_controlled(
        &lang_file(&pair.source)?,
        &lang_file(&pair.target)?,
        stop,
    )?);
    let mut cache = RULES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Some(Arc::clone(cache.entry(pair.clone()).or_insert(rules)))
}

/// Derive rules from a source and target lang file: every key both share
/// whose texts differ, first occurrence of each target (case-insensitive)
/// only, homographs scoped by key, sorted by category then target.
pub fn build(
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
) -> Vec<VanillaTerm> {
    build_controlled(source, target, &|| false).expect("not stopped")
}

fn build_controlled(
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<VanillaTerm>> {
    let mut entries: Vec<VanillaTerm> = Vec::new();
    let mut claimed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (key, source_text) in source {
        if stop() {
            return None;
        }
        let Some(target_text) = target.get(key) else {
            continue;
        };
        if target_text.is_empty() || source_text == target_text {
            continue;
        }
        let category = CATEGORIES
            .iter()
            .find(|(prefix, _)| key.starts_with(prefix))
            .map_or("other", |(_, category)| category);
        if !claimed.insert(target_text.to_lowercase()) {
            continue;
        }
        entries.push(VanillaTerm {
            key: key.clone(),
            source: source_text.clone(),
            target: target_text.clone(),
            category,
            key_scope: Vec::new(),
        });
    }
    scope_ambiguous(&mut entries, stop)?;
    entries.sort_by(|a, b| (a.category, &a.target).cmp(&(b.category, &b.target)));
    (!stop()).then_some(entries)
}

/// Derive the glossary rules without copying the derived terms' strings.
pub fn build_rules(
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
) -> Vec<TermRule> {
    build_rules_controlled(source, target, &|| false).expect("not stopped")
}

pub fn build_rules_controlled(
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<TermRule>> {
    Some(
        build_controlled(source, target, stop)?
            .into_iter()
            .map(|term| TermRule {
                source: term.source,
                target: term.target,
                aliases: Vec::new(),
                origin: TermOrigin::Vanilla,
                from_mod: false,
                hint: false,
                key_scope: term.key_scope,
                note: None,
            })
            .collect(),
    )
}

/// Scope the members of every homograph group (one source text, several
/// targets): a sense alone in its key namespace gets `namespace.*`, senses
/// sharing one get their exact key, and one sense in an open namespace
/// stays unscoped so keys nobody claims still get it.
fn scope_ambiguous(entries: &mut [VanillaTerm], stop: &dyn Fn() -> bool) -> Option<()> {
    let mut by_source: IndexMap<String, Vec<usize>> = IndexMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if stop() {
            return None;
        }
        by_source
            .entry(entry.source.to_lowercase())
            .or_default()
            .push(index);
    }
    for members in by_source.into_values().filter(|members| members.len() >= 2) {
        if stop() {
            return None;
        }
        let spaces: Vec<String> = members
            .iter()
            .map(|&i| entries[i].key.split('.').next().unwrap_or("").to_owned())
            .collect();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for space in &spaces {
            *counts.entry(space.as_str()).or_default() += 1;
        }
        let default = OPEN_KEY_NAMESPACES
            .iter()
            .find_map(|open| (0..members.len()).find(|&m| spaces[m] == *open && counts[open] == 1));
        for (m, &i) in members.iter().enumerate() {
            if Some(m) == default {
                continue;
            }
            let space = &spaces[m];
            entries[i].key_scope = vec![if counts[space.as_str()] == 1 {
                format!("{space}.*")
            } else {
                entries[i].key.clone()
            }];
        }
    }
    Some(())
}
