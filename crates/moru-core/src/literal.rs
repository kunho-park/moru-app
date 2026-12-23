//! Finding names in running text, for the glossary and the names a pack
//! defines.
//!
//! A name must match entire runs of a text, never a part of a word. What a
//! run is depends on the script: a word where words are spaced, a stretch of
//! katakana, and a single letter where a script writes no spaces (Chinese,
//! hiragana, Thai). Korean writes particles onto its nouns (`구리를`), so its
//! syllables are runs of their own and a name only has to begin where a word
//! does.
//!
//! Runs are interned, not characters. A sparse reversed Aho-Corasick trie
//! then needs at most one edge per input run, with no regex or DFA size
//! limit. Reversing makes the longest match at each *start* available
//! directly, without enumerating all shorter prefixes or retrying rejected
//! boundaries.

use std::collections::HashMap;

use indexmap::IndexMap;

const ROOT: usize = 0;

/// A surface that ends here: its words, and the marks around them, as in
/// `Casing [LV]` and `★ Excalibur ★`. In a text a mark runs into whatever
/// stands beside it, so only words are runs to match.
#[derive(Debug)]
struct Hit {
    id: usize,
    bytes: usize,
    before: Box<str>,
    after: Box<str>,
}

impl Hit {
    /// Whether its marks stand around its words at `at` of `text`.
    fn fits(&self, text: &str, at: usize) -> bool {
        text[..at].ends_with(&*self.before) && text[at + self.bytes..].starts_with(&*self.after)
    }
}

#[derive(Debug, Default)]
struct State {
    failure: usize,
    terminal: Vec<Hit>,
    /// Nearest proper suffix with a terminal (ROOT means none).
    output: usize,
}

#[derive(Debug)]
pub struct LiteralMatcher {
    /// Token ID is twice the insertion index, one more for the syllable a
    /// word begins with. A surface of one run matches independently of any
    /// phrase that contains it.
    tokens: IndexMap<Box<str>, Vec<Hit>>,
    edges: HashMap<(usize, usize), usize>,
    states: Vec<State>,
}

struct Poll<F> {
    stop: F,
    ticks: usize,
}

impl<F: FnMut() -> bool> Poll<F> {
    fn running(&mut self) -> bool {
        self.ticks = self.ticks.wrapping_add(1);
        !self.ticks.is_multiple_of(256) || !(self.stop)()
    }
}

/// How the letters of a script make runs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Between words.
    Gap,
    /// A run is as long as the word.
    Word,
    /// Like a word, though what is next to it needs no space.
    Katakana,
    /// Each syllable is a run.
    Hangul,
    /// Each letter is a run.
    Letter,
}

pub(crate) fn class(c: char) -> Class {
    match c {
        _ if c.is_ascii() => {
            if c.is_ascii_alphanumeric() || c == '_' {
                Class::Word
            } else {
                Class::Gap
            }
        }
        '\u{30A1}'..='\u{30FA}' | '\u{30FC}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' => {
            Class::Katakana
        }
        '\u{AC00}'..='\u{D7A3}' => Class::Hangul,
        '\u{3041}'..='\u{3096}'
        | '\u{3005}'..='\u{3007}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{3134F}'
        | '\u{0E01}'..='\u{0E7F}' => Class::Letter,
        _ if regex_syntax::is_word_character(c) => Class::Word,
        _ => Class::Gap,
    }
}

struct Run<'t> {
    at: usize,
    text: &'t str,
    class: Class,
    /// Nothing of its class is in front of it.
    first: bool,
    /// Nor behind it.
    alone: bool,
}

impl Run<'_> {
    fn token(&self, index: usize) -> usize {
        index * 2 + usize::from(self.class == Class::Hangul && self.first)
    }

    /// Whether a surface of just this run is found here: one Korean syllable
    /// or Chinese character is a part of too many words to be a name inside
    /// one.
    fn stands_alone(&self) -> bool {
        self.alone || !matches!(self.class, Class::Hangul | Class::Letter)
    }
}

/// Also poll inside a single long run, not just between words.
fn reverse_runs<F: FnMut() -> bool>(
    text: &str,
    poll: &mut Poll<F>,
    mut visit: impl FnMut(Run<'_>, &mut Poll<F>) -> bool,
) -> bool {
    let mut chars = text.char_indices().rev();
    let Some((mut start, last)) = chars.next() else {
        return true;
    };
    let mut end = text.len();
    let mut current = class(last);
    // Whether what follows the run is of its class.
    let mut followed = false;
    loop {
        let next = chars.next().map(|(at, c)| (at, class(c)));
        let same = next.is_some_and(|(_, class)| class == current);
        if !same || matches!(current, Class::Hangul | Class::Letter) {
            let run = Run {
                at: start,
                text: &text[start..end],
                class: current,
                first: !same,
                alone: !same && !followed,
            };
            if !visit(run, poll) {
                return false;
            }
            end = start;
            followed = same;
        }
        let Some((at, class)) = next else {
            return true;
        };
        if !poll.running() {
            return false;
        }
        current = class;
        start = at;
    }
}

impl LiteralMatcher {
    /// Input surfaces are distinct and already case-normalized by the caller;
    /// callbacks receive their enumeration indices. Empty surfaces match nothing.
    pub fn build<'a>(
        patterns: impl IntoIterator<Item = &'a str>,
        mut should_stop: impl FnMut() -> bool,
    ) -> Option<Self> {
        if should_stop() {
            return None;
        }
        let mut poll = Poll {
            stop: should_stop,
            ticks: 0,
        };
        let mut matcher = Self {
            tokens: IndexMap::new(),
            edges: HashMap::new(),
            states: vec![State::default()],
        };
        // Process new trie edges by depth so every failure target has already
        // been computed. No dense state-by-alphabet transition table.
        let mut levels: Vec<Vec<(usize, usize, usize)>> = Vec::new();
        for (id, pattern) in patterns.into_iter().enumerate() {
            if !poll.running() {
                return None;
            }
            let is_mark = |c| class(c) == Class::Gap;
            let from = pattern.len() - pattern.trim_start_matches(is_mark).len();
            let to = pattern.trim_end_matches(is_mark).len();
            // A surface of nothing but marks is one run of them.
            let (from, to) = if from < to {
                (from, to)
            } else {
                (0, pattern.len())
            };
            let words = &pattern[from..to];
            let hit = || Hit {
                id,
                bytes: words.len(),
                before: pattern[..from].into(),
                after: pattern[to..].into(),
            };
            let mut state = ROOT;
            let mut depth = 0;
            if !reverse_runs(words, &mut poll, |run, _| {
                let index = matcher
                    .tokens
                    .get_index_of(run.text)
                    .unwrap_or_else(|| matcher.tokens.insert_full(run.text.into(), Vec::new()).0);
                if run.class != Class::Gap && run.text.len() == words.len() {
                    matcher.tokens[index].push(hit());
                    return true;
                }
                let token = run.token(index);
                let edge = (state, token);
                state = *matcher.edges.entry(edge).or_insert_with(|| {
                    let child = matcher.states.len();
                    matcher.states.push(State::default());
                    if levels.len() == depth {
                        levels.push(Vec::new());
                    }
                    levels[depth].push((edge.0, token, child));
                    child
                });
                depth += 1;
                true
            }) {
                return None;
            }
            if state != ROOT {
                matcher.states[state].terminal.push(hit());
            }
        }
        for level in levels.into_iter().skip(1) {
            for (parent, token, child) in level {
                if !poll.running() {
                    return None;
                }
                let failure = matcher.advance(matcher.states[parent].failure, token, &mut poll)?;
                matcher.states[child].failure = failure;
                matcher.states[child].output = if !matcher.states[failure].terminal.is_empty() {
                    failure
                } else {
                    matcher.states[failure].output
                };
            }
        }
        Some(matcher)
    }

    fn advance<F: FnMut() -> bool>(
        &self,
        mut state: usize,
        token: usize,
        poll: &mut Poll<F>,
    ) -> Option<usize> {
        loop {
            if let Some(&next) = self.edges.get(&(state, token)) {
                return Some(next);
            }
            if state == ROOT {
                return Some(ROOT);
            }
            if !poll.running() {
                return None;
            }
            state = self.states[state].failure;
        }
    }

    /// Visit independent single-word hits and leftmost-longest non-overlapping
    /// phrase hits in case-normalized text. Visit order is unspecified.
    pub fn visit(&self, text: &str, hit: impl FnMut(usize), stop: impl FnMut() -> bool) -> bool {
        self.scan(text, false, hit, stop)
    }

    /// Visit every bounded occurrence, including overlapping phrases, e.g.
    /// when deciding whether an already-matched rule applies to a specific key.
    pub fn visit_all(
        &self,
        text: &str,
        hit: impl FnMut(usize),
        stop: impl FnMut() -> bool,
    ) -> bool {
        self.scan(text, true, hit, stop)
    }

    fn scan(
        &self,
        text: &str,
        all: bool,
        mut hit: impl FnMut(usize),
        mut stop: impl FnMut() -> bool,
    ) -> bool {
        if stop() {
            return false;
        }
        if self.tokens.is_empty() {
            return true;
        }
        let mut poll = Poll { stop, ticks: 0 };
        let mut state = ROOT;
        let mut longest = Vec::new();
        if !reverse_runs(text, &mut poll, |run, poll| {
            // Neither edge of the string is a boundary next to a non-word.
            if run.class == Class::Gap && (run.at == 0 || run.at + run.text.len() == text.len()) {
                return true;
            }
            let Some((index, _, single)) = self.tokens.get_full(run.text) else {
                state = ROOT;
                return true;
            };
            if run.stands_alone() {
                let found = single.iter().filter(|found| found.fits(text, run.at));
                found.for_each(|found| hit(found.id));
            }
            let token = run.token(index);
            let Some(next) = self.advance(state, token, poll) else {
                return false;
            };
            state = next;
            let mut output = if self.states[state].terminal.is_empty() {
                self.states[state].output
            } else {
                state
            };
            while !self.states[output].terminal.is_empty() {
                let found = self.states[output].terminal.iter();
                let mut found = found.filter(|found| found.fits(text, run.at));
                if !all {
                    // Of `Casing` and `Casing [LV]` the longer one.
                    let marks = |found: &&Hit| found.before.len() + found.after.len();
                    if let Some(found) = found.max_by_key(marks) {
                        longest.push((run.at, found));
                        break;
                    }
                } else {
                    if !poll.running() {
                        return false;
                    }
                    found.by_ref().for_each(|found| hit(found.id));
                }
                output = self.states[output].output;
            }
            true
        }) {
            return false;
        }
        let mut end = 0;
        for (at, found) in longest.into_iter().rev() {
            if !poll.running() {
                return false;
            }
            if at >= end {
                hit(found.id);
                end = at + found.bytes;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::LiteralMatcher;

    #[test]
    fn scoped_scan_keeps_overlaps_while_prompt_scan_prefers_leftmost_longest() {
        let matcher = LiteralMatcher::build(
            ["red", "red bell", "red bell tower", "bell tower", "tower!"],
            || false,
        )
        .unwrap();
        let text = "red bell tower!ring";
        let mut hits = Vec::new();
        assert!(matcher.visit(text, |id| hits.push(id), || false));
        hits.sort_unstable();
        assert_eq!(hits, [0, 2, 4]);
        hits.clear();
        assert!(matcher.visit_all(text, |id| hits.push(id), || false));
        hits.sort_unstable();
        assert_eq!(hits, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn unicode_run_boundaries_include_combining_marks_joiners_and_connector_punctuation() {
        let matcher =
            LiteralMatcher::build(["a", "ore+", "+", "élan bleu", "ore dust"], || false).unwrap();
        let text = "a\u{301} a\u{200d} a\u{203f}2 한a a; ore+ ore+5; x+y; +; élan bleus élan bleu; ore dusts";
        let mut hits = Vec::new();
        assert!(matcher.visit(text, |id| hits.push(id), || false));
        hits.sort_unstable();
        // The `a` next to `한` is a word of its own; a combining mark or a
        // joiner makes it another one.
        assert_eq!(hits, [0, 0, 1, 1, 2, 2, 3]);
    }

    #[test]
    fn a_name_with_a_mark_at_its_edge_is_found_with_it_and_only_with_it() {
        let names = [
            "backpack (large)",
            "casing [lv]",
            "casing",
            "sword+",
            "★ excalibur ★",
            "[merchant]",
        ];
        for (at, name) in names.iter().enumerate() {
            assert!(hits(&names, name).contains(&at), "{name}");
            let line = format!("take the {name}, then go");
            assert!(hits(&names, &line).contains(&at), "{line}");
        }
        assert_eq!(hits(&names, "a backpack (small) and a sword"), [0usize; 0]);
        assert_eq!(hits(&names, "merchant of excalibur"), [0usize; 0]);
        assert_eq!(hits(&names, "one casing"), [2]);
    }

    fn hits(names: &[&str], text: &str) -> Vec<usize> {
        let matcher = LiteralMatcher::build(names.iter().copied(), || false).unwrap();
        let mut hits = Vec::new();
        assert!(matcher.visit(text, |id| hits.push(id), || false));
        hits.sort_unstable();
        hits.dedup();
        hits
    }

    #[test]
    fn korean_names_are_found_with_a_particle_on_and_never_inside_a_word() {
        let names = ["잉걸불 핵", "구리", "핵", "철"];
        assert_eq!(hits(&names, "잿불 화로에 잉걸불 핵을 넣어요"), [0]);
        assert_eq!(hits(&names, "구리로 만들어요"), [1]);
        assert_eq!(hits(&names, "너구리가 핵심만 철저히 말해요"), [0usize; 0]);
        assert_eq!(hits(&names, "재료: 핵, 철"), [2, 3]);
        assert_eq!(hits(&["jei"], "jei에서 찾아요"), [0]);
    }

    #[test]
    fn japanese_and_chinese_names_are_found_without_spaces() {
        let names = ["コア", "エンダーパール", "灯籠の鍵"];
        assert_eq!(hits(&names, "エンダーパールを灯籠の鍵と交換する"), [1, 2]);
        assert_eq!(hits(&names, "スコアボードを見る"), [0usize; 0]);
        assert_eq!(hits(&names, "古いコアが光る"), [0]);
        let names = ["末影珍珠", "珍珠", "弓"];
        assert_eq!(hits(&names, "使用末影珍珠传送"), [0]);
        assert_eq!(hits(&names, "弓箭手用弓射击"), [0usize; 0]);
        assert_eq!(hits(&names, "弓"), [2]);
    }

    #[test]
    fn build_and_scan_interrupt_inside_one_unbroken_surface() {
        let long = "x".repeat(128 * 1024);
        let mut polls = 0;
        assert!(
            LiteralMatcher::build([long.as_str()], || {
                polls += 1;
                polls == 3
            })
            .is_none()
        );
        let matcher = LiteralMatcher::build(["ore dust"], || false).unwrap();
        let mut polls = 0;
        assert!(!matcher.visit(
            &long,
            |_| unreachable!(),
            || {
                polls += 1;
                polls == 3
            }
        ));
        assert_eq!(polls, 3);
    }
}
