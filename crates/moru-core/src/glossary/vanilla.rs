//! Vanilla glossary derived from the game's own lang files.
//!
//! The official 1.21.5 lang files for en_us, ja_jp, ko_kr and zh_cn ship in
//! `assets/vanilla/` (from InventivetalentDev/minecraft-assets); any ordered
//! pair of them yields a glossary. moru.gg publishes the en_us → ko_kr
//! result as the vanilla rows of its snapshot, so the derivation has to stay
//! byte-for-byte what v1's builder produced.

use std::collections::HashMap;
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

/// Locales with a bundled lang file.
pub fn locales() -> impl Iterator<Item = &'static str> {
    LANG_FILES.iter().map(|(locale, _)| *locale)
}

/// The bundled lang file of `locale`, parsed in file order.
pub fn lang_file(locale: &str) -> Option<IndexMap<String, String>> {
    let (_, text) = LANG_FILES.iter().find(|(name, _)| *name == locale)?;
    Some(serde_json::from_str(text).expect("bundled vanilla lang files are valid JSON"))
}

type Cache = Mutex<HashMap<LangPair, Arc<Vec<TermRule>>>>;
static RULES: LazyLock<Cache> = LazyLock::new(Cache::default);

/// The vanilla rules of `pair`, built once per process; `None` when either
/// locale has no bundled lang file.
pub fn rules(pair: &LangPair) -> Option<Arc<Vec<TermRule>>> {
    if pair.source == pair.target {
        return None;
    }
    let mut cache = RULES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(rules) = cache.get(pair) {
        return Some(Arc::clone(rules));
    }
    let rules = Arc::new(build_rules(
        &lang_file(&pair.source)?,
        &lang_file(&pair.target)?,
    ));
    cache.insert(pair.clone(), Arc::clone(&rules));
    Some(rules)
}

/// Derive rules from a source and target lang file: every key both share
/// whose texts differ, first occurrence of each target (case-insensitive)
/// only, homographs scoped by key, sorted by category then target.
pub fn build(
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
) -> Vec<VanillaTerm> {
    let mut entries: Vec<VanillaTerm> = Vec::new();
    let mut claimed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (key, source_text) in source {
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
    scope_ambiguous(&mut entries);
    entries.sort_by(|a, b| (a.category, &a.target).cmp(&(b.category, &b.target)));
    entries
}

/// Derive the glossary rules without copying the derived terms' strings.
pub fn build_rules(
    source: &IndexMap<String, String>,
    target: &IndexMap<String, String>,
) -> Vec<TermRule> {
    build(source, target)
        .into_iter()
        .map(|term| TermRule {
            source: term.source,
            target: term.target,
            aliases: Vec::new(),
            origin: TermOrigin::Vanilla,
            from_mod: false,
            key_scope: term.key_scope,
        })
        .collect()
}

/// Scope the members of every homograph group (one source text, several
/// targets): a sense alone in its key namespace gets `namespace.*`, senses
/// sharing one get their exact key, and one sense in an open namespace
/// stays unscoped so keys nobody claims still get it.
fn scope_ambiguous(entries: &mut [VanillaTerm]) {
    let mut by_source: IndexMap<String, Vec<usize>> = IndexMap::new();
    for (index, entry) in entries.iter().enumerate() {
        by_source
            .entry(entry.source.to_lowercase())
            .or_default()
            .push(index);
    }
    for members in by_source.into_values().filter(|members| members.len() >= 2) {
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
}
