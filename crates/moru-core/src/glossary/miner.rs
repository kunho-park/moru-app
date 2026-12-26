//! What a pack gives names to, found without a model.
//!
//! A name has to be the same word wherever it stands, so it is settled once,
//! before anything that mentions it is translated. That only matters for a
//! name somebody mentions: one that stands in its own row alone cannot differ
//! from itself. What looks like a name, surest first:
//!
//! 1. the value of a name key (`item.modid.storm_hammer`),
//! 2. a run of capitalised words, `Heart of the Machine`,
//! 3. words that a colour, a book's macro or quotes set apart, and who
//!    speaks in front of a line,
//! 4. a capitalised word in the middle of a sentence,
//! 5. a word that several names of one mod share, `Dread Hound` and `Dread
//!    Knight`: it is one rendering or the family falls apart.
//!
//! Whether it is one is for whoever settles them to say.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use super::filter::{forms_of, inflected};
use crate::literal::LiteralMatcher;
use crate::placeholder::plain;

/// Lang-key prefixes whose values name game content.
static NAME_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[./:])(item|block|entity|effect|enchantment|biome|material|fluid|spell|structure|dimension|attribute)s?[./:]",
    )
    .expect("name key pattern compiles")
});

/// First segments of keys that name nothing, whatever they are about:
/// `gui.modid.item.uses`, `advancements.modid.biome.found`.
static OTHER_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:gui|screen|tooltip|message|msg|chat|container|info|jei|rei|emi|toast|death|subtitle|command|config|configuration|key|keybind|advancement|sound|stat|argument)s?[._/:]",
    )
    .expect("other key pattern compiles")
});

/// Last segments of keys that explain content under a name key:
/// `item.modid.storm_hammer.tooltip`, `effect.modid.chill.desc_2`.
static DETAIL_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)[._](?:desc|descr|description|tooltip|tip|lore|info|flavou?r|flavor_text|hint|usage|message|msg|text|summary|line|details?|condition\d*|behaviou?r\d*)s?[._]?\d*(?:\[\d+\])*$",
    )
    .expect("detail key pattern compiles")
});

/// Two or more capitalised words, joined by `of` or `of the` at most: "Sunken
/// Shrine", "Heart of the Machine". A bare `the` is no joiner, so a
/// sentence-leading verb cannot glue onto the phrase, and `and` more often
/// joins two names than it is in one.
static CAP_PHRASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let word = r"\p{Lu}[\p{L}\p{M}\p{N}'\x{2019}\-]+";
    Regex::new(&format!(r"\b{word}(?:(?: of(?: the)?)? {word})+")).expect("phrase pattern compiles")
});

/// What a colour, or a macro of a guide book, sets apart, up to the next.
static HIGHLIGHT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:(?:[§&](?:#[0-9A-Fa-f]{6}|[0-9A-Fa-fk-oK-O]))+|\$\((?:item|thing|mob|block|l:[^)]*|#?[0-9a-f]+)\))([^§&$\n]{2,48})(?:[§&$]|$)",
    )
    .expect("highlight pattern compiles")
});

/// Who says a line, in front of it: `[Guide]: Come in!`.
static SPEAKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[^\p{L}\p{N}\[]*\[([^\[\]]{2,32})\]:?\s+\S").expect("speaker pattern compiles")
});

/// Quotes that set a name apart where there are no capitals to.
static QUOTED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[「『【《〈“]([^「」『』【】《》〈〉“”\n]{2,24})[」』】》〉”]")
        .expect("quote pattern compiles")
});

const LEAD_STOPWORDS: [&str; 3] = ["the", "a", "an"];
pub const DEFAULT_MAX_TERMS: usize = 300;
pub const DEFAULT_MIN_COUNT: usize = 2;

const MAX_NAME_WORDS: usize = 5;
const MAX_NAME_CHARS: usize = 48;
/// The same for a script without spaces, where a word is two letters.
const MAX_UNSPACED_CHARS: usize = 20;
const MIN_TERM_CHARS: usize = 3;
const MIN_UNSPACED_CHARS: usize = 2;
const MAX_CONTEXT_CHARS: usize = 120;
const MAX_CONTEXTS: usize = 2;
/// Names that have to share a word before the word is settled on its own.
const MIN_FAMILY: usize = 3;
/// What a [`TermCandidate`] is that is only a word of several names.
pub const PART_OF_NAMES: &str = "part of names";

/// The name-key prefix word in `key` (`item`, `block`, … as written), or
/// `None` when the key does not name game content.
pub fn name_key_prefix(key: &str) -> Option<&str> {
    if is_interface_key(key) {
        return None;
    }
    NAME_KEY_RE
        .captures(key)
        .and_then(|found| found.get(1))
        .map(|m| m.as_str())
}

/// Whether `key` is one of a screen, an option or a message.
pub fn is_interface_key(key: &str) -> bool {
    OTHER_KEY_RE.is_match(key)
}

/// Whether `key` holds what a thing is called, not what is said about it.
pub fn is_name_key(key: &str) -> bool {
    name_key_prefix(key).is_some() && !DETAIL_KEY_RE.is_match(key)
}

/// `value` as its reader sees it, whitespace collapsed.
pub fn clean_text(value: &str) -> String {
    let seen = plain(value);
    let mut out = String::with_capacity(seen.len());
    for word in seen.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Han, kana, or another script that puts no spaces between words.
fn is_unspaced(c: char) -> bool {
    matches!(c,
        '\u{0E01}'..='\u{0EFF}' | '\u{3005}'..='\u{3007}' | '\u{3041}'..='\u{30FF}'
        | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3134F}')
}

/// Short noun-phrase check for a cleaned name-key value.
pub fn is_name_value(value: &str) -> bool {
    let chars = value.chars().count();
    let most = if value.chars().any(is_unspaced) {
        MAX_UNSPACED_CHARS
    } else {
        MAX_NAME_CHARS
    };
    // Tooltips under item.* keys are sentences, not names.
    chars <= most
        && value.chars().any(char::is_alphabetic)
        && !value.ends_with(['.', '!', '?', '。', '！', '？', '…'])
        // Nor is a text the game fills in.
        && !value.contains([',', '、', '，', '；', ';', '%', '{'])
        && value.split_whitespace().count() <= MAX_NAME_WORDS
}

/// One mined candidate with corpus evidence for whoever settles it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermCandidate {
    pub term: String,
    /// What it names, as its key says it: `item`, `mob`, `part of names`.
    pub kind: Option<String>,
    /// Rows it is in.
    pub count: usize,
    pub from_name_key: bool,
    /// Lines that mention it. For a word names share, those names.
    pub contexts: Vec<String>,
}

impl TermCandidate {
    /// `Storm Hammer — item, in 12 rows: "…" / "…"`.
    pub fn as_line(&self) -> String {
        let mut line = self.term.clone();
        let kind = self.kind.as_deref().map(|kind| format!("{kind}, "));
        line.push_str(&format!(
            " — {}in {} rows",
            kind.unwrap_or_default(),
            self.count
        ));
        for (index, context) in self.contexts.iter().enumerate() {
            line.push_str(if index == 0 { ": " } else { " / " });
            line.push_str(&format!("\"{context}\""));
        }
        line
    }
}

/// Ranked candidates from `entry key -> source text`. `existing` (surfaces
/// of settled rules) are excluded so settled vocabulary is never settled
/// again. `max_terms: None` keeps every candidate. Same corpus, same output.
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
    mine_candidates_controlled(entries, existing, max_terms, min_count, false, || false)
        .expect("not stopped")
}

/// [`mine_candidates`] that checks `stop` between entries; `None` when it
/// said stop. `alone` keeps the names nobody mentions too, last.
pub fn mine_candidates_controlled<'a, K, V>(
    entries: impl IntoIterator<Item = (K, V)>,
    existing: impl IntoIterator<Item = &'a str>,
    max_terms: Option<usize>,
    min_count: usize,
    alone: bool,
    mut stop: impl FnMut() -> bool,
) -> Option<Vec<TermCandidate>>
where
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut found = Found {
        settled: existing.into_iter().map(str::to_lowercase).collect(),
        ..Found::default()
    };
    let mut rows = Vec::new();
    for (index, (key, raw)) in entries.into_iter().enumerate() {
        if index.is_multiple_of(128) && stop() {
            return None;
        }
        let row = clean_text(raw.as_ref());
        if !row.is_empty() {
            found.read(key.as_ref(), raw.as_ref(), &row);
            rows.push(row);
        }
    }
    found.families();
    found.join_plurals();
    found.rank(&rows, max_terms, min_count, alone, stop)
}

/// What a pass over the rows finds, by its lower-case form.
#[derive(Default)]
struct Found {
    settled: HashSet<String>,
    terms: IndexMap<String, Seen>,
    /// The names each namespace has with a word in them.
    shared: IndexMap<(String, String), (String, Vec<String>)>,
}

struct Seen {
    term: String,
    kind: Option<String>,
    name: bool,
    /// A colour or quotes set it apart somewhere.
    marked: bool,
    /// The names of a family, whose word this is.
    names: Vec<String>,
}

impl Seen {
    fn new(term: &str) -> Self {
        Seen {
            term: term.to_owned(),
            kind: None,
            name: false,
            marked: false,
            names: Vec::new(),
        }
    }

    /// Whether only its capitals tell it from a word: `the Past`, and the
    /// title `Removing Gems`.
    fn needs_capitals(&self) -> bool {
        !self.name && self.names.is_empty() && !(self.marked && self.term.contains(' '))
    }
}

impl Found {
    fn add(&mut self, term: &str, kind: Option<&str>) -> Option<&mut Seen> {
        let lowered = term.to_lowercase();
        let least = if term.chars().any(is_unspaced) || !term.is_ascii() {
            MIN_UNSPACED_CHARS
        } else {
            MIN_TERM_CHARS
        };
        if self.settled.contains(&lowered) || term.chars().count() < least {
            return None;
        }
        let entry = self.terms.entry(lowered);
        let seen = entry.or_insert_with(|| Seen::new(term));
        if let Some(kind) = kind {
            if !seen.name {
                term.clone_into(&mut seen.term);
            }
            seen.name = true;
            seen.kind.get_or_insert_with(|| kind.to_owned());
        }
        Some(seen)
    }

    fn mark(&mut self, term: &str) {
        if let Some(seen) = self.add(term, None) {
            seen.marked = true;
        }
    }

    fn read(&mut self, key: &str, raw: &str, row: &str) {
        if is_name_key(key) && is_name_value(row) {
            let kind = name_key_prefix(key).map(str::to_lowercase);
            let kind = kind.as_deref().map(|kind| match kind {
                "entity" => "mob",
                kind => kind,
            });
            self.add(row, kind);
            self.share(key, row);
        }
        let mut phrases: Vec<Range<usize>> = Vec::new();
        for phrase in CAP_PHRASE_RE.find_iter(row) {
            phrases.push(phrase.range());
            let mut words: Vec<&str> = phrase.as_str().split(' ').collect();
            while words
                .first()
                .is_some_and(|word| LEAD_STOPWORDS.contains(&word.to_lowercase().as_str()))
            {
                words.remove(0);
            }
            if (2..=MAX_NAME_WORDS + 1).contains(&words.len()) {
                let phrase = words.join(" ");
                let phrase = phrase.trim_end_matches("'s").trim_end_matches("’s");
                self.add(phrase, None);
                if let Some(thing) = owned(phrase) {
                    self.add(thing, None);
                }
            }
        }
        for found in HIGHLIGHT_RE.captures_iter(raw) {
            let marked = found[1].trim_end_matches(|c: char| {
                c.is_whitespace() || matches!(c, ':' | ',' | '.' | '/' | '-' | '=' | '(' | '[')
            });
            let marked = marked.trim_start();
            // A coloured sentence, or a word coloured for effect, is no name.
            if is_name_value(marked) && marked.chars().next().is_some_and(names_begin_with) {
                self.mark(marked);
            }
        }
        if let Some(found) = SPEAKER_RE.captures(row)
            && is_name_value(found[1].trim())
            && let Some(speaker) = self.add(found[1].trim(), None)
        {
            speaker.marked = true;
            speaker.kind.get_or_insert_with(|| "speaker".to_owned());
        }
        for found in QUOTED_RE.captures_iter(row) {
            let quoted = found[1].trim();
            if is_name_value(quoted) && !quoted.is_ascii() {
                self.mark(quoted);
            }
        }
        for (at, word) in capitalised_inside(row) {
            if !phrases.iter().any(|phrase| phrase.contains(&at)) {
                self.add(word, None);
            }
        }
    }

    /// Notes the words of the name `row`, for [`Found::families`].
    fn share(&mut self, key: &str, row: &str) {
        let words: Vec<&str> = row.split(' ').collect();
        if words.len() < 2 {
            return;
        }
        let mut parts = key.split(['.', ':', '/']);
        let space = parts.nth(1).unwrap_or_default();
        for word in words {
            let lowered = word.to_lowercase();
            if word.chars().count() < MIN_TERM_CHARS
                || !word.chars().all(char::is_alphabetic)
                || !word.chars().next().is_some_and(names_begin_with)
            {
                continue;
            }
            let (_, names) = self
                .shared
                .entry((space.to_owned(), lowered))
                .or_insert_with(|| (word.to_owned(), Vec::new()));
            if !names.iter().any(|name| name == row) {
                names.push(row.to_owned());
            }
        }
    }

    fn families(&mut self) {
        let mut shared = std::mem::take(&mut self.shared);
        shared.sort_by(|a, _, b, _| a.cmp(b));
        for ((_, lowered), (word, names)) in shared {
            if names.len() >= MIN_FAMILY && !self.settled.contains(&lowered) {
                let family = self.terms.entry(lowered).or_insert_with(|| Seen {
                    kind: Some(PART_OF_NAMES.to_owned()),
                    ..Seen::new(&word)
                });
                if !family.name {
                    family.names.extend(names);
                }
            }
        }
    }

    /// `Gems` is `Gem` once more, and nobody settles the plural of what is
    /// settled.
    fn join_plurals(&mut self) {
        let plurals: Vec<(String, Option<String>)> = self
            .terms
            .keys()
            .filter_map(|term| {
                let forms = inflected(term);
                let mut singular = forms.into_iter().filter(|form| form.len() < term.len());
                let known = singular.find(|form| {
                    self.settled.contains(form) || self.terms.contains_key(form.as_str())
                })?;
                let own = self.terms.contains_key(&known).then_some(known);
                Some((term.clone(), own))
            })
            .collect();
        for (plural, singular) in plurals {
            let Some(seen) = self.terms.shift_remove(&plural) else {
                continue;
            };
            if let Some(one) = singular.and_then(|one| self.terms.get_mut(&one)) {
                one.marked |= seen.marked;
                one.names.extend(seen.names);
            }
        }
    }

    /// The candidates somebody mentions, with where, and names that stand
    /// `alone` if they are wanted.
    fn rank(
        self,
        rows: &[String],
        max_terms: Option<usize>,
        min_count: usize,
        alone: bool,
        mut stop: impl FnMut() -> bool,
    ) -> Option<Vec<TermCandidate>> {
        // Each term, and its plural where that is not another one.
        let mut forms: IndexMap<String, usize> = IndexMap::new();
        for (id, term) in self.terms.keys().enumerate() {
            forms.insert(term.clone(), id);
        }
        for (id, term) in self.terms.keys().enumerate() {
            for form in forms_of(term) {
                forms.entry(form).or_insert(id);
            }
        }
        let matcher = LiteralMatcher::build(forms.keys().map(String::as_str), &mut stop)?;
        let mut places: HashMap<usize, Places> = HashMap::new();
        let mut hits = HashSet::new();
        for (index, row) in rows.iter().enumerate() {
            hits.clear();
            let lowered = row.to_lowercase();
            if !matcher.visit_all(
                &lowered,
                |form| {
                    hits.insert(form);
                },
                &mut stop,
            ) {
                return None;
            }
            let mut found: HashMap<usize, bool> = HashMap::new();
            for &form in &hits {
                let (text, &id) = forms.get_index(form)?;
                let (_, seen) = self.terms.get_index(id)?;
                if seen.needs_capitals() && !is_named(row, &lowered, text, &seen.term) {
                    continue;
                }
                // `Moth` in `Spider Moth` is that name's.
                let own = !inside_longer(&lowered, text, &hits, &forms);
                *found.entry(id).or_default() |= own;
            }
            for (id, own) in found {
                let (term, _) = self.terms.get_index(id)?;
                let place = places.entry(id).or_default();
                place.add(index, rows, lowered == *term);
                place.begins |= begins_sentence(&lowered, term);
                place.own += usize::from(own);
            }
        }
        let mut kept: Vec<(Places, TermCandidate)> = Vec::new();
        // Phrases of one row, which are settled beside a name they share.
        let mut once: Vec<(Places, TermCandidate)> = Vec::new();
        for (id, (lowered, seen)) in self.terms.into_iter().enumerate() {
            let Some(place) = places.remove(&id) else {
                continue;
            };
            let family = !seen.name && !seen.names.is_empty();
            let one_word = !seen.name && !family && !lowered.contains(' ');
            let count = if one_word { place.own } else { place.count };
            let mentioned = place.mentions > 0 && count >= min_count.max(1);
            let phrase = alone && !family && !one_word;
            if !mentioned && !phrase {
                continue;
            }
            let is_name = seen.name;
            let contexts = if family {
                let shown = seen.names.iter().take(4).cloned().collect::<Vec<_>>();
                vec![shown.join(", ")]
            } else {
                place
                    .lines
                    .iter()
                    .map(|&row| around(&rows[row], &lowered))
                    .collect()
            };
            let candidate = TermCandidate {
                term: seen.term,
                kind: seen.kind,
                count: place.count,
                from_name_key: seen.name,
                contexts,
            };
            if mentioned || is_name {
                kept.push((place, candidate));
            } else {
                once.push((place, candidate));
            }
        }
        if !once.is_empty() {
            let known: HashSet<String> = kept
                .iter()
                .filter(|(_, name)| name.term.chars().count() > MIN_TERM_CHARS)
                .map(|(_, name)| name.term.to_lowercase())
                .collect();
            let parts: HashSet<&str> = known.iter().flat_map(|name| phrases_in(name)).collect();
            once.retain(|(place, name)| {
                let name = name.term.to_lowercase();
                // `Forge Dark Iron at home.`
                let rest = name.split_once(' ').map_or("", |(_, rest)| rest);
                let known_rest = [rest, rest.trim_end_matches('s')]
                    .iter()
                    .any(|rest| known.contains(*rest));
                !(place.begins && known_rest)
                    && owned(&name).is_none()
                    && (parts.contains(name.as_str())
                        || phrases_in(&name).any(|part| known.contains(part)))
            });
            kept.append(&mut once);
        }
        kept.sort_by(|(a, left), (b, right)| {
            (b.count, right.from_name_key, &left.term).cmp(&(
                a.count,
                left.from_name_key,
                &right.term,
            ))
        });
        kept.truncate(max_terms.unwrap_or(usize::MAX));
        Some(kept.into_iter().map(|(_, candidate)| candidate).collect())
    }
}

/// Where a term stands.
#[derive(Default)]
struct Places {
    count: usize,
    /// Rows that have it outside of a longer name.
    own: usize,
    /// Rows that say more than the term.
    mentions: usize,
    /// A sentence begins with it, so its first word may be no part of it.
    begins: bool,
    /// The rows to show, best first.
    lines: Vec<usize>,
}

impl Places {
    fn add(&mut self, index: usize, rows: &[String], alone: bool) {
        self.count += 1;
        if alone {
            return;
        }
        self.mentions += 1;
        // A sentence tells more than another name does, and a short one as
        // much as a long one.
        let worth = |row: usize| {
            let text = &rows[row];
            let sentence = text.split(' ').count() > MAX_NAME_WORDS
                || text.ends_with(['.', '!', '?', '。', '！', '？']);
            (!sentence, text.len().max(MAX_CONTEXT_CHARS))
        };
        if self.lines.iter().any(|&row| rows[row] == rows[index]) {
            return;
        }
        let at = self
            .lines
            .partition_point(|&row| worth(row) <= worth(index));
        self.lines.insert(at, index);
        self.lines.truncate(MAX_CONTEXTS);
    }
}

/// The name in a phrase that says whose the thing is, `Sunken Library` in
/// `Hollow's Sunken Library`. One word more is a name as a whole.
fn owned(phrase: &str) -> Option<&str> {
    let (_, thing) = phrase
        .split_once("'s ")
        .or_else(|| phrase.split_once("’s "))?;
    thing.contains(' ').then_some(thing)
}

/// Whether `row` has `phrase` where a sentence begins.
fn begins_sentence(row: &str, phrase: &str) -> bool {
    row.match_indices(phrase).any(|(at, _)| {
        let before = row[..at].trim_end();
        !before
            .ends_with(|c: char| c.is_alphanumeric() || matches!(c, ',' | ')' | '"' | '\'' | '’'))
    })
}

/// The parts of `name` that are whole words but not all of them.
fn phrases_in(name: &str) -> impl Iterator<Item = &str> {
    let starts = std::iter::once(0).chain(name.match_indices(' ').map(|(at, _)| at + 1));
    starts.flat_map(move |from| {
        let rest = &name[from..];
        let ends = rest.match_indices(' ').map(|(at, _)| at);
        let ends = ends.chain(std::iter::once(rest.len()));
        ends.map(move |to| &rest[..to])
            .filter(move |part| part.len() < name.len())
    })
}

/// Whether a name may begin with `c`: a capital, or a letter of a script
/// that has none.
fn names_begin_with(c: char) -> bool {
    c.is_uppercase() || (c.is_alphabetic() && !c.is_lowercase())
}

/// Whether `row` has `form` with the capitals `term` has. `lowered` is the
/// row in lower case, which is where `form`, the term or its plural, is.
fn is_named(row: &str, lowered: &str, form: &str, term: &str) -> bool {
    let begins = |word: &str| word.chars().next().is_some_and(char::is_lowercase);
    // Letters that change their length have no place to compare.
    lowered.len() != row.len()
        || lowered.match_indices(form).any(|(at, _)| {
            row.get(at..at + form.len()).is_some_and(|shown| {
                let mut words = shown.split(' ').zip(term.split(' '));
                words.all(|(word, own)| !begins(word) || begins(own))
            })
        })
}

/// Whether every place `lowered` has `form` in is part of a longer one of
/// `hits`.
fn inside_longer(
    lowered: &str,
    form: &str,
    hits: &HashSet<usize>,
    forms: &IndexMap<String, usize>,
) -> bool {
    let longer: Vec<Range<usize>> = hits
        .iter()
        .filter_map(|&hit| forms.get_index(hit))
        .filter(|(other, _)| other.len() > form.len() && other.contains(form))
        .flat_map(|(other, _)| lowered.match_indices(other.as_str()))
        .map(|(at, other)| at..at + other.len())
        .collect();
    !longer.is_empty()
        && lowered.match_indices(form).all(|(at, _)| {
            longer
                .iter()
                .any(|name| name.start <= at && at + form.len() <= name.end)
        })
}

/// Single capitalised words a sentence has after its first, where nothing
/// but being a name puts a capital, with where they stand.
fn capitalised_inside(row: &str) -> Vec<(usize, &str)> {
    let mut at = 0;
    let (places, words): (Vec<usize>, Vec<&str>) = row
        .split(' ')
        .map(|word| {
            let place = at;
            at += word.len() + 1;
            (place, word)
        })
        .unzip();
    let capital = |word: &str| {
        let mut chars = word
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .chars();
        chars.next().is_some_and(char::is_uppercase) && chars.next().is_some_and(char::is_lowercase)
    };
    let small = words
        .iter()
        .filter(|word| word.chars().next().is_some_and(char::is_lowercase))
        .count();
    // A title has capitals for other reasons.
    if small * 2 < words.len() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for at in 1..words.len() {
        let after = words[at - 1];
        let inside = after.ends_with(|c: char| c.is_lowercase() || c == ',');
        let joined = capital(after) || words.get(at + 1).is_some_and(|next| capital(next));
        if inside && capital(words[at]) && !joined {
            let word = words[at].trim_matches(|c: char| !c.is_alphanumeric());
            let word = word.trim_end_matches("'s").trim_end_matches("’s");
            if word.chars().all(char::is_alphabetic) {
                found.push((places[at], word));
            }
        }
    }
    found
}

/// The part of `row` around `term` (lower case), cut at words.
fn around(row: &str, term: &str) -> String {
    let length = row.chars().count();
    if length <= MAX_CONTEXT_CHARS {
        return row.to_owned();
    }
    let lowered: Vec<char> = row.chars().flat_map(|c| c.to_lowercase().next()).collect();
    let term: Vec<char> = term.chars().collect();
    let at = lowered
        .windows(term.len().max(1))
        .position(|window| window == term)
        .unwrap_or(0);
    let spare = MAX_CONTEXT_CHARS.saturating_sub(term.len());
    let from = at.saturating_sub(spare / 2).min(length - MAX_CONTEXT_CHARS);
    let cut: String = row.chars().skip(from).take(MAX_CONTEXT_CHARS).collect();
    let mut cut = cut.as_str();
    if from > 0 {
        cut = cut.split_once(' ').map_or(cut, |(_, rest)| rest);
    }
    if from + MAX_CONTEXT_CHARS < length {
        cut = cut.rsplit_once(' ').map_or(cut, |(rest, _)| rest);
    }
    let (before, after) = (
        if from > 0 { "…" } else { "" },
        if from + MAX_CONTEXT_CHARS < length {
            "…"
        } else {
            ""
        },
    );
    format!("{before}{cut}{after}")
}
