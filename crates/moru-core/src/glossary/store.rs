//! The user glossary: one JSON document per language pair,
//! `{dir}/{source}_{target}.json` = `{"source_lang", "target_lang",
//! "terms": [{"source", "target", "origin", "key_scope"}]}` — the document
//! v1's glossary screen kept, readable as is.
//!
//! Vanilla and community rows belong to the community sync and are
//! replaced wholesale by it; manual and extracted rows are the user's. A
//! row's identity is its source plus its key scope: one source term may
//! carry several readings, one per key space.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use super::{
    LangPair, TermOrigin, TermRule, csv, filter, is_key_scope_pattern, normalize_key_scope,
    one_word, vanilla,
};
pub use crate::handlers::is_locale;

#[derive(Debug)]
pub enum StoreError {
    /// Not a Minecraft locale code (`[a-z0-9_]+`).
    InvalidLocale(String),
    /// Patterns that could never match a key, refused before they are
    /// stored as a rule that silently never fires.
    InvalidKeyScope(Vec<String>),
    Io {
        path: PathBuf,
        error: io::Error,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::InvalidLocale(locale) => {
                write!(f, "not a Minecraft locale code: {locale:?}")
            }
            StoreError::InvalidKeyScope(patterns) => {
                let quoted: Vec<String> = patterns.iter().map(|p| format!("{p:?}")).collect();
                write!(f, "invalid key_scope pattern(s): {}", quoted.join(", "))
            }
            StoreError::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for StoreError {}

fn check_pair(pair: &LangPair) -> Result<(), StoreError> {
    for locale in [&pair.source, &pair.target] {
        if !is_locale(locale) {
            return Err(StoreError::InvalidLocale(locale.clone()));
        }
    }
    Ok(())
}

fn same_identity(a: &TermRule, b: &TermRule) -> bool {
    a.source == b.source && a.key_scope == b.key_scope
}

/// Parse one stored row; `None` for rows a past build wrote malformed.
fn row(value: &Value) -> Option<TermRule> {
    let source = value.get("source")?.as_str()?;
    let target = value.get("target")?.as_str()?;
    let origin = match value.get("origin") {
        None | Some(Value::Null) => TermOrigin::Manual,
        Some(origin) => serde_json::from_value(origin.clone()).ok()?,
    };
    let scope: Vec<String> = match value.get("key_scope") {
        None | Some(Value::Null) => Vec::new(),
        Some(scope) => serde_json::from_value(scope.clone()).ok()?,
    };
    Some(TermRule::new(source, target, origin).with_scope(scope))
}

/// Check between buffered reads, including inside a single large array.
pub fn read_document<T: serde::de::DeserializeOwned>(
    file: fs::File,
    stop: &dyn Fn() -> bool,
) -> serde_json::Result<T> {
    struct Reader<'a>(fs::File, &'a dyn Fn() -> bool);
    impl io::Read for Reader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if (self.1)() {
                return Err(io::Error::other("glossary preparation stopped"));
            }
            io::Read::read(&mut self.0, buf)
        }
    }
    serde_json::from_reader(io::BufReader::new(Reader(file, stop)))
}

#[derive(Debug, Clone)]
pub struct GlossaryStore {
    dir: PathBuf,
}

impl GlossaryStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        GlossaryStore { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, pair: &LangPair) -> Result<PathBuf, StoreError> {
        check_pair(pair)?;
        Ok(self
            .dir
            .join(format!("{}_{}.json", pair.source, pair.target)))
    }

    /// The stored rows of `pair`; empty when the document is absent or
    /// unreadable. Malformed rows are dropped, the rest still served.
    pub fn load(&self, pair: &LangPair) -> Vec<TermRule> {
        self.load_controlled(pair, &|| false).expect("not stopped")
    }

    fn load_controlled(&self, pair: &LangPair, stop: &dyn Fn() -> bool) -> Option<Vec<TermRule>> {
        if stop() {
            return None;
        }
        let Ok(path) = self.path(pair) else {
            return Some(Vec::new());
        };
        let Ok(file) = fs::File::open(path) else {
            return Some(Vec::new());
        };
        let Ok(doc) = read_document::<Value>(file, stop) else {
            return (!stop()).then(Vec::new);
        };
        // Before the wrapper existed the document was a bare list.
        let rows = match &doc {
            Value::Array(rows) => rows.as_slice(),
            Value::Object(map) => map
                .get("terms")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice),
            _ => &[],
        };
        let mut rules = Vec::with_capacity(rows.len());
        for value in rows {
            if stop() {
                return None;
            }
            rules.extend(row(value));
        }
        Some(rules)
    }

    /// Replace the document of `pair` atomically.
    pub fn save(&self, pair: &LangPair, terms: &[TermRule]) -> Result<(), StoreError> {
        let mut bad: Vec<String> = terms
            .iter()
            .flat_map(|term| &term.key_scope)
            .filter(|pattern| !is_key_scope_pattern(pattern))
            .cloned()
            .collect();
        if !bad.is_empty() {
            bad.sort();
            bad.dedup();
            return Err(StoreError::InvalidKeyScope(bad));
        }
        let path = self.path(pair)?;
        let rows: Vec<Value> = terms
            .iter()
            .map(|term| {
                json!({
                    "source": term.source,
                    "target": term.target,
                    "origin": term.origin,
                    "key_scope": term.key_scope,
                })
            })
            .collect();
        let doc = json!({ "source_lang": pair.source, "target_lang": pair.target, "terms": rows });
        let text = serde_json::to_string_pretty(&doc).expect("glossary document serializes");
        let io_error = |error| StoreError::Io {
            path: path.clone(),
            error,
        };
        fs::create_dir_all(&self.dir).map_err(io_error)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text).map_err(io_error)?;
        fs::rename(&tmp, &path).map_err(io_error)
    }

    /// Every pair with a document, sorted.
    pub fn pairs(&self) -> Vec<LangPair> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut pairs: Vec<LangPair> = entries
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().into_string().ok()?;
                let stem = name.strip_suffix(".json")?;
                pair_from_stem(stem)
            })
            .collect();
        pairs.sort();
        pairs
    }

    /// Insert `rule`, or replace the row with the same identity in place.
    /// Returns whether a row was replaced.
    pub fn upsert(&self, pair: &LangPair, rule: TermRule) -> Result<bool, StoreError> {
        let mut terms = self.load(pair);
        let replaced = match terms.iter_mut().find(|term| same_identity(term, &rule)) {
            Some(existing) => {
                *existing = rule;
                true
            }
            None => {
                terms.push(rule);
                false
            }
        };
        self.save(pair, &terms)?;
        Ok(replaced)
    }

    /// Remove the row with this identity; whether one existed.
    pub fn remove(
        &self,
        pair: &LangPair,
        source: &str,
        key_scope: &[String],
    ) -> Result<bool, StoreError> {
        let mut terms = self.load(pair);
        let scope = normalize_key_scope(key_scope);
        let before = terms.len();
        terms.retain(|term| !(term.source == source && term.key_scope == scope));
        if terms.len() == before {
            return Ok(false);
        }
        self.save(pair, &terms)?;
        Ok(true)
    }

    /// Rows [`Self::remove`] would drop, counted first so a caller can ask
    /// before any of them is gone.
    pub fn remove_count(&self, pair: &LangPair, source: &str, key_scope: &[String]) -> usize {
        let scope = normalize_key_scope(key_scope);
        self.load(pair)
            .iter()
            .filter(|term| term.source == source && term.key_scope == scope)
            .count()
    }

    /// Drop the user's rows (manual and extracted), keeping what the sync
    /// owns; the number removed.
    pub fn reset(&self, pair: &LangPair) -> Result<usize, StoreError> {
        let mut terms = self.load(pair);
        let before = terms.len();
        terms.retain(|term| term.origin.is_server_owned());
        let removed = before - terms.len();
        if removed > 0 {
            self.save(pair, &terms)?;
        }
        Ok(removed)
    }

    /// Rows [`Self::reset`] would drop, counted first so a caller can ask
    /// before any of them is gone.
    pub fn reset_count(&self, pair: &LangPair) -> usize {
        self.load(pair)
            .iter()
            .filter(|term| !term.origin.is_server_owned())
            .count()
    }

    /// Append pipeline-extracted `(source, target)` pairs as `extracted`
    /// rows. An existing row for the same source (any origin) wins, so
    /// extraction never shadows a settled reading. Returns rows added.
    pub fn merge_extracted<S, T>(
        &self,
        pair: &LangPair,
        pairs: impl IntoIterator<Item = (S, T)>,
    ) -> Result<usize, StoreError>
    where
        S: AsRef<str>,
        T: AsRef<str>,
    {
        let mut terms = self.load(pair);
        let mut seen: HashSet<String> = terms
            .iter()
            .map(|term| term.source.trim().to_lowercase())
            .collect();
        let mut added = 0;
        for (source, target) in pairs {
            let (source, target) = (source.as_ref().trim(), target.as_ref().trim());
            if source.is_empty() || target.is_empty() || !seen.insert(source.to_lowercase()) {
                continue;
            }
            terms.push(TermRule::new(source, target, TermOrigin::Extracted));
            added += 1;
        }
        if added > 0 {
            self.save(pair, &terms)?;
        }
        Ok(added)
    }

    /// Keep the renderings a finished job settled on: an extracted row for
    /// the same source takes the new one, and a row of any other origin wins
    /// as in [`Self::merge_extracted`]. Returns rows added or changed.
    pub fn settle_extracted<S, T>(
        &self,
        pair: &LangPair,
        pairs: impl IntoIterator<Item = (S, T)>,
    ) -> Result<usize, StoreError>
    where
        S: AsRef<str>,
        T: AsRef<str>,
    {
        let mut terms = self.load(pair);
        let mut changed = 0;
        for (source, target) in pairs {
            let (source, target) = (source.as_ref().trim(), target.as_ref().trim());
            if source.is_empty() || target.is_empty() {
                continue;
            }
            let lowered = source.to_lowercase();
            let mut known = terms
                .iter_mut()
                .filter(|term| term.source.trim().to_lowercase() == lowered)
                .peekable();
            if known.peek().is_none() {
                terms.push(TermRule::new(source, target, TermOrigin::Extracted));
                changed += 1;
                continue;
            }
            for term in known.filter(|term| {
                term.origin == TermOrigin::Extracted
                    && term.key_scope.is_empty()
                    && term.target != target
            }) {
                term.target = target.to_owned();
                changed += 1;
            }
        }
        if changed > 0 {
            self.save(pair, &terms)?;
        }
        Ok(changed)
    }

    /// Swap every server-owned row of `pair` for `synced`, keeping the
    /// user's rows first.
    pub fn replace_server_rows(
        &self,
        pair: &LangPair,
        synced: Vec<TermRule>,
    ) -> Result<(), StoreError> {
        let mut terms: Vec<TermRule> = self
            .load(pair)
            .into_iter()
            .filter(|term| !term.origin.is_server_owned())
            .collect();
        terms.extend(synced);
        self.save(pair, &terms)
    }

    /// Upsert every CSV row (identity = source + key scope); rows imported.
    pub fn import_csv(&self, pair: &LangPair, text: &str) -> Result<usize, StoreError> {
        let imported = csv::terms(&csv::parse(text));
        let mut terms = self.load(pair);
        for rule in &imported {
            match terms.iter_mut().find(|term| same_identity(term, rule)) {
                Some(existing) => *existing = rule.clone(),
                None => terms.push(rule.clone()),
            }
        }
        if !imported.is_empty() {
            self.save(pair, &terms)?;
        }
        Ok(imported.len())
    }

    pub fn export_csv(&self, pair: &LangPair) -> String {
        csv::build(&self.load(pair))
    }

    /// The rules one run of `pair` starts from: the stored rows, then the
    /// bundled vanilla rules when no sync has delivered vanilla rows for
    /// this pair yet. `with_vanilla: false` leaves vanilla out entirely.
    pub fn run_glossary(&self, pair: &LangPair, with_vanilla: bool) -> RunGlossary {
        let mut rules = self
            .run_rules(pair, with_vanilla, &|| false)
            .expect("not stopped");
        if with_vanilla && !rules.iter().any(|rule| rule.origin == TermOrigin::Vanilla) {
            rules.extend(
                vanilla::rules(pair)
                    .iter()
                    .flat_map(|bundled| bundled.iter().cloned()),
            );
        }
        RunGlossary::new(pair.clone(), rules)
    }

    /// Use the resolved game's vanilla terms, not the unversioned vanilla
    /// rows a community snapshot may have stored. Selection still applies
    /// the same precedence to manual, vanilla, community and extracted rows.
    pub fn run_with_resolved(
        &self,
        pair: &LangPair,
        vanilla: Option<Arc<Vec<TermRule>>>,
        stop: &dyn Fn() -> bool,
    ) -> Option<RunGlossary> {
        let mut rules = self.run_rules(pair, false, stop)?;
        if let Some(vanilla) = vanilla {
            if rules.is_empty() {
                return Some(RunGlossary::from_shared(pair.clone(), vanilla));
            }
            match Arc::try_unwrap(vanilla) {
                Ok(vanilla) => rules.extend(vanilla),
                Err(vanilla) => {
                    rules.reserve(vanilla.len());
                    for chunk in vanilla.chunks(128) {
                        if stop() {
                            return None;
                        }
                        rules.extend_from_slice(chunk);
                    }
                }
            }
        }
        Some(RunGlossary::new(pair.clone(), rules))
    }

    fn run_rules(
        &self,
        pair: &LangPair,
        with_stored_vanilla: bool,
        stop: &dyn Fn() -> bool,
    ) -> Option<Vec<TermRule>> {
        let mut rules = self.load_controlled(pair, stop)?;
        rules.retain(|rule| {
            (with_stored_vanilla || rule.origin != TermOrigin::Vanilla)
                && !rule.source.trim().is_empty()
                && !rule.target.trim().is_empty()
        });
        (!stop()).then_some(rules)
    }
}

fn pair_from_stem(stem: &str) -> Option<LangPair> {
    // Locales hold underscores themselves (`en_us_ko_kr`, `lzh_ko_kr`), so
    // try every split and keep the one where both halves are locales with
    // the usual `xx_yy` shape where possible.
    let splits: Vec<LangPair> = stem
        .match_indices('_')
        .map(|(at, _)| LangPair::new(&stem[..at], &stem[at + 1..]))
        .filter(|pair| is_locale(&pair.source) && is_locale(&pair.target))
        .collect();
    splits
        .iter()
        .find(|pair| pair.source.contains('_') && pair.target.contains('_'))
        .or_else(|| splits.iter().find(|pair| pair.target.contains('_')))
        .or_else(|| splits.first())
        .cloned()
}

/// One pair's glossary for a run, loaded once and shared across batches.
#[derive(Debug, Clone)]
pub struct RunGlossary {
    pub pair: LangPair,
    /// Every rule, as a job saves it and its memory version counts it.
    all: filter::IndexedTerms,
    /// What batches are prompted and checked with: the same rules without
    /// the game's interface strings.
    index: filter::IndexedTerms,
}

impl RunGlossary {
    pub fn new(pair: LangPair, rules: Vec<TermRule>) -> Self {
        Self::from_shared(pair, Arc::new(rules))
    }

    fn from_shared(pair: LangPair, rules: Arc<Vec<TermRule>>) -> Self {
        let prompted = prompt_rules(&pair, &rules);
        let all = filter::IndexedTerms::from_shared(rules);
        // Nothing left out: one index, compiled once, serves both.
        let index = prompted.map_or_else(
            || all.clone(),
            |rules| filter::IndexedTerms::from_shared(Arc::new(rules)),
        );
        RunGlossary { pair, all, index }
    }

    pub fn rules(&self) -> &[TermRule] {
        self.all.rules()
    }

    pub fn index(&self) -> &filter::IndexedTerms {
        &self.index
    }

    /// Every rule, prompted or not. A run's own names never bind a surface
    /// one of them covers: a mod item called `Upgrade` stays a name, not a
    /// reading every sentence with the word must use.
    pub fn known(&self) -> &filter::IndexedTerms {
        &self.all
    }

    /// Takes out what the person's earlier jobs called by one word. It was
    /// settled for another pack, and [`one_word::confined`] tells what of it
    /// may hold in this one.
    pub fn take_one_word(&mut self) -> Vec<TermRule> {
        let theirs =
            |rule: &TermRule| rule.origin == TermOrigin::Extracted && one_word::is_one_word(rule);
        if !self.rules().iter().any(theirs) {
            return Vec::new();
        }
        let (taken, rest) = self.rules().iter().cloned().partition(theirs);
        *self = RunGlossary::new(self.pair.clone(), rest);
        taken
    }

    /// Name harvesting changes the vocabulary. A clone retained by another
    /// consumer still refers to its original rules and matching index.
    pub fn append_harvested(&mut self, rules: Vec<TermRule>) {
        self.all.append(rules.clone());
        self.index.append(rules);
    }

    /// The rules the batch `texts` (`key -> source text`) is prompted with;
    /// nothing for another pair.
    pub fn terms_for<K, V>(
        &self,
        pair: &LangPair,
        texts: impl IntoIterator<Item = (K, V)>,
    ) -> Vec<TermRule>
    where
        K: AsRef<str>,
        V: AsRef<str>,
    {
        if *pair != self.pair {
            return Vec::new();
        }
        self.index.select(texts)
    }
}

/// The rules a run prompts with: a vanilla row only when it is the game's
/// name for content. Its interface strings (`Hold` → `홀드`, `Right` →
/// `오른손`) are words mod text uses in other senses, so binding them
/// misled the model and flagged good lines. They still keep a mined name off
/// the game's own word. `None` when nothing is left out, or when no bundled
/// lang file of the source locale can tell.
fn prompt_rules(pair: &LangPair, rules: &[TermRule]) -> Option<Vec<TermRule>> {
    let game = vanilla::game(&pair.source)?;
    let games = rules.iter().filter(|r| r.origin == TermOrigin::Vanilla);
    let words: HashSet<String> = games.map(|rule| rule.source.to_lowercase()).collect();
    let keep = |rule: &TermRule| match rule.origin {
        TermOrigin::Vanilla => game.names(&rule.source),
        TermOrigin::Extracted if rule.key_scope.is_empty() => {
            !words.contains(&rule.source.to_lowercase())
        }
        _ => true,
    };
    if rules.iter().all(keep) {
        return None;
    }
    Some(rules.iter().filter(|rule| keep(rule)).cloned().collect())
}
