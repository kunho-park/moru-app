//! Whole-word and word-boundary literal matching for glossary and graph names.
//!
//! A `\b`-bounded literal must match entire, alternating Unicode word/non-word
//! runs. Intern those runs, not every character. A sparse reversed Aho-Corasick
//! trie then needs at most one edge per input run, with no regex or DFA size
//! limit. Reversing makes the longest match at each *start* available directly,
//! without enumerating all shorter prefixes or retrying rejected boundaries.

use std::collections::HashMap;

use indexmap::IndexMap;

const ROOT: usize = 0;

#[derive(Debug, Clone, Copy)]
struct Hit {
    id: usize,
    bytes: usize,
}

#[derive(Debug, Default)]
struct State {
    failure: usize,
    terminal: Option<Hit>,
    /// Nearest proper suffix with a terminal (ROOT means none).
    output: usize,
}

#[derive(Debug)]
pub struct LiteralMatcher {
    /// Token ID is the insertion index. Word-only surfaces match independently
    /// of any phrase that contains them.
    tokens: IndexMap<Box<str>, Option<usize>>,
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

fn word(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else {
        regex_syntax::is_word_character(c)
    }
}

/// Also poll inside a single long run, not just between words.
fn reverse_runs<F: FnMut() -> bool>(
    text: &str,
    poll: &mut Poll<F>,
    mut visit: impl FnMut(usize, &str, bool, &mut Poll<F>) -> bool,
) -> bool {
    let mut chars = text.char_indices().rev();
    let Some((mut start, last)) = chars.next() else {
        return true;
    };
    let mut end = text.len();
    let mut is_word = word(last);
    for (at, c) in chars {
        if !poll.running() {
            return false;
        }
        let next = word(c);
        if next != is_word {
            if !visit(start, &text[start..end], is_word, poll) {
                return false;
            }
            end = start;
            is_word = next;
        }
        start = at;
    }
    visit(start, &text[start..end], is_word, poll)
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
            let mut state = ROOT;
            let mut depth = 0;
            if !reverse_runs(pattern, &mut poll, |_, run, is_word, _| {
                let token = matcher
                    .tokens
                    .get_index_of(run)
                    .unwrap_or_else(|| matcher.tokens.insert_full(run.into(), None).0);
                if is_word && run.len() == pattern.len() {
                    matcher.tokens[token] = Some(id);
                    return true;
                }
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
                matcher.states[state].terminal = Some(Hit {
                    id,
                    bytes: pattern.len(),
                });
            }
        }
        for level in levels.into_iter().skip(1) {
            for (parent, token, child) in level {
                if !poll.running() {
                    return None;
                }
                let failure = matcher.advance(matcher.states[parent].failure, token, &mut poll)?;
                matcher.states[child].failure = failure;
                matcher.states[child].output = if matcher.states[failure].terminal.is_some() {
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
        if !reverse_runs(text, &mut poll, |at, run, is_word, poll| {
            // Neither edge of the string is a boundary next to a non-word.
            if !is_word && (at == 0 || at + run.len() == text.len()) {
                return true;
            }
            let Some((token, _, single)) = self.tokens.get_full(run) else {
                state = ROOT;
                return true;
            };
            if let Some(id) = single {
                hit(*id);
            }
            let Some(next) = self.advance(state, token, poll) else {
                return false;
            };
            state = next;
            let mut output = if self.states[state].terminal.is_some() {
                state
            } else {
                self.states[state].output
            };
            while let Some(found) = self.states[output].terminal {
                if !all {
                    longest.push((at, found));
                    break;
                }
                if !poll.running() {
                    return false;
                }
                hit(found.id);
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
        assert_eq!(hits, [0, 2]);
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
        // The first `ore+` lacks a boundary after the plus. The second
        // matches and takes precedence over its internal `+`.
        assert_eq!(hits, [0, 1, 2, 3]);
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
