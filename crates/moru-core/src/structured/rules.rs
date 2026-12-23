//! Which translations a file's writer takes. The writer, the check after a
//! model's answer and the review screen all ask here, so a row can't pass one
//! of them and stop another.

use indexmap::IndexMap;

#[cfg(feature = "native")]
use super::kubejs;
use super::{datapack, ftb, menu, narrative};
use crate::handlers::{self, Handler};
use crate::parsers::Entries;

/// What the writer of one source file takes for its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowRule(Option<Handler>);

impl RowRule {
    /// The rule of the file at `path`. A lang file takes any text.
    pub fn of(path: &str) -> Self {
        RowRule(handlers::handler_for(path).filter(|&handler| handler != Handler::Language))
    }

    /// Whether the file may refuse anything at all.
    pub fn applies(self) -> bool {
        self.0.is_some()
    }

    /// Why the writer leaves `target` out of the slot `key`, which holds
    /// `source`: one line per reason, none when it writes it.
    pub fn refusals(self, path: &str, key: &str, source: &str, target: &str) -> Vec<String> {
        self.0.map_or_else(Vec::new, |handler| {
            refusals(handler, path, key, source, target)
        })
    }

    /// Drops the lines of a pack's own translation the writer would refuse,
    /// so they are translated anew. Books are paired page by page, and one
    /// with a page more or less than the source answers to other pages from
    /// some point on: there the refused page takes the ones after it along.
    pub(crate) fn retain_writable(self, path: &str, source: &Entries, existing: &mut Entries) {
        let refused: Vec<usize> = existing
            .iter()
            .enumerate()
            .filter(|(_, (key, text))| {
                source
                    .get(*key)
                    .is_some_and(|source| !self.refusals(path, key, source, text).is_empty())
            })
            .map(|(at, _)| at)
            .collect();
        if refused.is_empty() {
            return;
        }
        let mut shifted: Vec<(String, usize)> = Vec::new();
        for &at in &refused {
            let (key, _) = existing.get_index(at).expect("an index of this map");
            if let Some((list, page)) = page_of(key)
                && pages(source, list) != pages(existing, list)
                && !shifted.iter().any(|(known, _)| known == list)
            {
                shifted.push((list.to_owned(), page));
            }
        }
        let mut at = 0;
        existing.retain(|key, _| {
            let refused = refused.binary_search(&at).is_ok();
            at += 1;
            !refused
                && page_of(key).is_none_or(|(list, page)| {
                    !shifted
                        .iter()
                        .any(|(known, first)| known == list && page >= *first)
                })
        });
    }
}

/// The list a key goes through first and its place there: `pages[2].text`.
fn page_of(key: &str) -> Option<(&str, usize)> {
    let (list, rest) = key.split_once('[')?;
    let (index, _) = rest.split_once(']')?;
    Some((list, index.parse().ok()?))
}

/// The last place in `list` that holds text.
fn pages(entries: &Entries, list: &str) -> Option<usize> {
    entries
        .keys()
        .filter_map(|key| page_of(key))
        .filter(|(name, _)| *name == list)
        .map(|(_, page)| page)
        .max()
}

fn refusals(handler: Handler, path: &str, key: &str, source: &str, target: &str) -> Vec<String> {
    let mut reasons = Reasons::default();
    if target == source {
        return reasons.0;
    }
    if target.trim().is_empty() {
        reasons.0.push("translation is empty".to_owned());
        return reasons.0;
    }
    match handler {
        Handler::Menu => menu::check(path, key, source, target, &mut reasons),
        Handler::Datapack => datapack::check(path, key, source, target, &mut reasons),
        Handler::FtbQuests => ftb::check(path, key, source, target, &mut reasons),
        #[cfg(feature = "native")]
        Handler::KubeJsDisplayName => kubejs::check(source, target, &mut reasons),
        Handler::World => {
            let refusal = crate::world::refusal(path, key, source, target);
            reasons.0.extend(refusal.map(|why| why.to_string()));
        }
        // A page is rebuilt from the tags that came back, whatever they are.
        Handler::Guide | Handler::Language => {}
        _ => narrative::check(handler, key, source, target, &mut reasons),
    }
    reasons.0
}

/// The reasons a row is refused, in the words the review screen translates.
#[derive(Default)]
pub(super) struct Reasons(Vec<String>);

impl Reasons {
    /// Literals the translation lost or made up; their order is free.
    pub(super) fn literals<'a>(
        &mut self,
        before: impl Iterator<Item = &'a str>,
        after: impl Iterator<Item = &'a str>,
    ) {
        for (literal, count) in balance(before, after) {
            if count > 0 {
                self.0.push(format!(
                    "markup {} dropped ({count}x); it must appear exactly as in the source",
                    shown(literal)
                ));
            } else {
                self.surplus(literal, count.unsigned_abs());
            }
        }
    }

    /// Only the literals the translation made up.
    pub(super) fn invented<'a>(
        &mut self,
        before: impl Iterator<Item = &'a str>,
        after: impl Iterator<Item = &'a str>,
    ) {
        for (literal, count) in balance(before, after) {
            if count < 0 {
                self.surplus(literal, count.unsigned_abs());
            }
        }
    }

    fn surplus(&mut self, literal: &str, times: usize) {
        self.0.push(format!(
            "markup {} added or duplicated ({times}x); do not invent markup",
            shown(literal)
        ));
    }

    pub(super) fn too_long(&mut self, length: usize, limit: usize) {
        self.0.push(format!(
            "text is too long here ({length}, at most {limit}); shorten it"
        ));
    }

    pub(super) fn code(&mut self) {
        self.0
            .push("text reads as code here; it must stay plain text".to_owned());
    }

    pub(super) fn line_break(&mut self) {
        self.0
            .push("text breaks the line; it must stay on one line".to_owned());
    }
}

/// How often each literal is missing (positive) or left over (negative).
fn balance<'a>(
    before: impl Iterator<Item = &'a str>,
    after: impl Iterator<Item = &'a str>,
) -> impl Iterator<Item = (&'a str, isize)> {
    let mut counts: IndexMap<&str, isize> = IndexMap::new();
    for literal in before {
        *counts.entry(literal).or_default() += 1;
    }
    for literal in after {
        *counts.entry(literal).or_default() -= 1;
    }
    counts.into_iter().filter(|&(_, count)| count != 0)
}

/// A reason is one line, whatever the literal holds.
fn shown(literal: &str) -> String {
    literal.replace('\r', "\\r").replace('\n', "\\n")
}

/// The translations one file's writer may use, handed out slot by slot.
pub(super) struct Picks<'a> {
    handler: Handler,
    path: &'a str,
    translated: &'a Entries,
    pub(super) taken: usize,
    pub(super) refused: Vec<(String, Vec<String>)>,
}

impl<'a> Picks<'a> {
    pub(super) fn new(handler: Handler, path: &'a str, translated: &'a Entries) -> Self {
        Picks {
            handler,
            path,
            translated,
            taken: 0,
            refused: Vec::new(),
        }
    }

    /// The text to write into `key`, which holds `source`. A refused one is
    /// noted, and the slot keeps its source text.
    pub(super) fn take(&mut self, key: &str, source: &str) -> Option<&'a str> {
        let target = self
            .translated
            .get(key)
            .filter(|target| target.as_str() != source)?;
        let reasons = refusals(self.handler, self.path, key, source, target);
        if reasons.is_empty() {
            self.taken += 1;
            return Some(target);
        }
        self.refused.push((key.to_owned(), reasons));
        None
    }
}

#[cfg(test)]
mod tests;
