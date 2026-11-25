//! Deterministic glossary candidate mining over a whole pack's corpus.
//!
//! Every extracted entry is scanned, so the curating model gets a ranked
//! candidate list instead of an arbitrary slice of strings. Signals, in
//! priority order: name keys (`item.modid.storm_hammer` whose value is a
//! short noun phrase — one occurrence is enough), then Title Case phrases
//! recurring in at least `min_count` entries.

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

/// Lang-key prefixes whose values name game content.
static NAME_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[./:])(item|block|entity|effect|enchantment|biome|material|fluid|spell|structure|dimension|attribute)s?[./:]",
    )
    .expect("name key pattern compiles")
});

/// Formatting codes and placeholders stripped before mining. v1 matched
/// `&x` only before a letter (a lookahead); the letter is kept by
/// re-emitting it, which is equivalent because no letter starts a match.
static NOISE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"§.|&[0-9a-fk-or](?P<next>[A-Za-z])|%(?:\d+\$)?[sdif%]|\{[^{}]*\}")
        .expect("noise pattern compiles")
});

/// Two or more Title Case words, optionally joined by `of`/`and` (+`the`):
/// "Sunken Shrine", "Heart of the Machine". A bare `the` is no joiner, so a
/// sentence-leading verb cannot glue onto the phrase.
static CAP_PHRASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let word = r"[A-Z][A-Za-z'\x{2019}\-]+";
    Regex::new(&format!(r"\b{word}(?:(?: (?:of|and)(?: the)?)? {word})+\b"))
        .expect("phrase pattern compiles")
});

static LETTER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z]").expect("letter pattern"));

const LEAD_STOPWORDS: [&str; 3] = ["the", "a", "an"];
/// v1's defaults for [`mine_candidates`].
pub const DEFAULT_MAX_TERMS: usize = 300;
pub const DEFAULT_MIN_COUNT: usize = 2;

const MAX_NAME_WORDS: usize = 5;
const MAX_NAME_CHARS: usize = 48;
const MAX_CONTEXT_CHARS: usize = 90;
const MAX_CONTEXTS: usize = 2;

/// The name-key prefix word in `key` (`item`, `block`, … as written), or
/// `None` when the key does not name game content.
pub fn name_key_prefix(key: &str) -> Option<&str> {
    NAME_KEY_RE
        .captures(key)
        .and_then(|found| found.get(1))
        .map(|m| m.as_str())
}

/// Strip formatting codes and placeholders, collapse whitespace.
pub fn clean_text(value: &str) -> String {
    let stripped = NOISE_RE.replace_all(value, |found: &regex::Captures<'_>| {
        match found.name("next") {
            Some(next) => format!(" {}", next.as_str()),
            None => " ".to_owned(),
        }
    });
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Short noun-phrase check for a cleaned name-key value.
pub fn is_name_value(value: &str) -> bool {
    if value.is_empty() || value.chars().count() > MAX_NAME_CHARS {
        return false;
    }
    if !LETTER_RE.is_match(value) {
        return false;
    }
    // Tooltips under item.* keys are sentences, not names.
    if value.ends_with(['.', '!', '?']) || value.contains(',') {
        return false;
    }
    value.split_whitespace().count() <= MAX_NAME_WORDS
}

/// One mined candidate with corpus evidence for the curating model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermCandidate {
    pub term: String,
    pub count: usize,
    pub from_name_key: bool,
    pub contexts: Vec<String>,
}

impl TermCandidate {
    /// One prompt line: term, occurrence count, one usage context.
    pub fn as_line(&self) -> String {
        match self.contexts.first() {
            Some(context) => format!("{} (x{}) — e.g. \"{context}\"", self.term, self.count),
            None => format!("{} (x{})", self.term, self.count),
        }
    }
}

/// Ranked candidates from `entry key -> source text`. `existing` (aliases of
/// settled rules) are excluded so settled vocabulary is never re-curated.
/// `max_terms: None` keeps every candidate. Same corpus, same output.
pub fn mine_candidates<'a, K, V>(
    entries: impl IntoIterator<Item = (K, V)>,
    existing: impl IntoIterator<Item = &'a str>,
    max_terms: Option<usize>,
    min_count: usize,
) -> Vec<TermCandidate>
where
    K: AsRef<str>,
    V: AsRef<str>,
{
    mine_candidates_controlled(entries, existing, max_terms, min_count, || false)
        .expect("not stopped")
}

/// [`mine_candidates`] that checks `stop` between entries; `None` when it
/// said stop.
pub fn mine_candidates_controlled<'a, K, V>(
    entries: impl IntoIterator<Item = (K, V)>,
    existing: impl IntoIterator<Item = &'a str>,
    max_terms: Option<usize>,
    min_count: usize,
    mut stop: impl FnMut() -> bool,
) -> Option<Vec<TermCandidate>>
where
    K: AsRef<str>,
    V: AsRef<str>,
{
    let excluded: HashSet<String> = existing.into_iter().map(str::to_lowercase).collect();
    let mut by_term: IndexMap<String, TermCandidate> = IndexMap::new();
    for (index, (key, raw)) in entries.into_iter().enumerate() {
        if index.is_multiple_of(128) && stop() {
            return None;
        }
        let value = clean_text(raw.as_ref());
        if value.is_empty() {
            continue;
        }
        // One bump per term per entry: a name-key value that is also a
        // phrase must not count twice.
        let mut found: IndexMap<String, bool> = IndexMap::new();
        if NAME_KEY_RE.is_match(key.as_ref()) && is_name_value(&value) {
            found.insert(value.clone(), true);
        }
        for phrase in CAP_PHRASE_RE.find_iter(&value) {
            let mut words: Vec<&str> = phrase.as_str().split_whitespace().collect();
            while words
                .first()
                .is_some_and(|word| LEAD_STOPWORDS.contains(&word.to_lowercase().as_str()))
            {
                words.remove(0);
            }
            if words.len() >= 2 {
                found.entry(words.join(" ")).or_insert(false);
            }
        }
        for (term, name_key) in found {
            let lowered = term.to_lowercase();
            if excluded.contains(&lowered) || term.chars().count() < 3 {
                continue;
            }
            let candidate = by_term.entry(lowered).or_insert_with(|| TermCandidate {
                term: term.clone(),
                count: 0,
                from_name_key: false,
                contexts: Vec::new(),
            });
            candidate.count += 1;
            candidate.from_name_key |= name_key;
            let context: String = value.chars().take(MAX_CONTEXT_CHARS).collect();
            if candidate.contexts.len() < MAX_CONTEXTS
                && value != term
                && !candidate.contexts.contains(&value)
            {
                candidate.contexts.push(context);
            }
        }
    }
    if stop() {
        return None;
    }
    let mut kept: Vec<TermCandidate> = by_term
        .into_values()
        .filter(|candidate| candidate.from_name_key || candidate.count >= min_count)
        .collect();
    kept.sort_by(|a, b| {
        (
            !a.from_name_key,
            std::cmp::Reverse(a.count),
            a.term.to_lowercase(),
        )
            .cmp(&(
                !b.from_name_key,
                std::cmp::Reverse(b.count),
                b.term.to_lowercase(),
            ))
    });
    if let Some(max) = max_terms {
        kept.truncate(max);
    }
    Some(kept)
}
