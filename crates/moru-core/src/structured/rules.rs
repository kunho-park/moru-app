//! Which translations a file's writer takes. The writer, the check after a
//! model's answer and the review screen all ask here, so a row can't pass one
//! of them and stop another.

use std::collections::HashMap;
use std::rc::Rc;

use indexmap::IndexMap;

#[cfg(feature = "native")]
use super::kubejs;
use super::{datapack, ftb, menu, narrative};
use crate::handlers::{self, Handler};
use crate::lines;
use crate::parsers::Entries;
use crate::placeholder;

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

    /// [`RowRule::refusals`] of a line whose text goes on in others: its
    /// colours may be there.
    pub fn refusals_of_line(
        self,
        path: &str,
        key: &str,
        source: &str,
        target: &str,
    ) -> Vec<String> {
        let (source, target) = (lines::unstyled(source), lines::unstyled(target));
        self.refusals(path, key, &source, &target)
    }

    /// [`RowRule::refusals`] of a whole text ([`lines::texts`]) from its
    /// lines (`key, source, target`): each has to do as a line, and all of
    /// them have the colours of the source.
    pub fn refusals_of_text(self, path: &str, text: &[(&str, &str, &str)]) -> Vec<String> {
        if !self.applies()
            || text
                .iter()
                .all(|(key, source, target)| self.refusals(path, key, source, target).is_empty())
        {
            return Vec::new();
        }
        let mut refusals: Vec<String> = Vec::new();
        for (key, source, target) in text {
            for refusal in self.refusals_of_line(path, key, source, target) {
                if !refusals.contains(&refusal) {
                    refusals.push(refusal);
                }
            }
        }
        let sources: Vec<&str> = text.iter().map(|line| line.1).collect();
        let targets: Vec<&str> = text.iter().map(|line| line.2).collect();
        match lines::as_rows(&sources, &targets) {
            Ok((source, target)) => {
                let mut colours = Reasons::default();
                colours.literals(styles(&source), styles(&target));
                refusals.extend(colours.0);
            }
            Err(unlike) => refusals.push(unlike.to_string()),
        }
        refusals
    }

    /// Drops the lines of a pack's own translation the writer would refuse,
    /// so they are translated anew. Books are paired page by page, and one
    /// with a page more or less than the source answers to other pages from
    /// some point on: there the refused page takes the ones after it along.
    pub(crate) fn retain_writable(self, path: &str, source: &Entries, existing: &mut Entries) {
        let mut refused: Vec<usize> = existing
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
        // The lines of a text go or stay together.
        for text in texts_in(path, source, existing) {
            let places = || text.iter().filter_map(|line| existing.get_index_of(line.0));
            if !places().any(|at| refused.contains(&at)) {
                continue;
            }
            refused.retain(|at| !places().any(|line| line == *at));
            if !self.refusals_of_text(path, &text).is_empty() {
                refused.extend(places());
            }
        }
        refused.sort_unstable();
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

/// The texts of `sources` that are several rows and have a translation of
/// every line: `key, source, translation` line by line.
fn texts_in<'t>(
    path: &str,
    sources: &'t Entries,
    translated: &'t Entries,
) -> Vec<Vec<(&'t str, &'t str, &'t str)>> {
    let rows = sources
        .iter()
        .map(|(key, text)| (key.as_str(), text.as_str()));
    let line = |at: &usize| {
        let (key, source) = sources.get_index(*at)?;
        let target = translated.get(key)?;
        Some((key.as_str(), source.as_str(), target.as_str()))
    };
    lines::texts(path, rows)
        .into_iter()
        .filter_map(|text| text.iter().map(line).collect())
        .collect()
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

/// The colours and styles of `text`, in order.
fn styles(text: &str) -> impl Iterator<Item = &str> {
    let codes = placeholder::pieces(text).into_iter();
    codes.filter_map(|piece| match piece {
        placeholder::Piece::Code(code) if code.starts_with(['§', '&']) => Some(code),
        _ => None,
    })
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
    let (source, target) = placeholder::without_letter_colours(source, target);
    let (source, target) = (&*source, &*target);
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
    /// Why none of the lines of a text is written, for each line of one that
    /// is several rows; nothing when all are.
    texts: HashMap<&'a str, Rc<Vec<String>>>,
    pub(super) taken: usize,
    pub(super) refused: Vec<(String, Vec<String>)>,
}

impl<'a> Picks<'a> {
    pub(super) fn new(
        handler: Handler,
        path: &'a str,
        translated: &'a Entries,
        sources: &'a Entries,
    ) -> Self {
        let mut texts = HashMap::new();
        for text in texts_in(path, sources, translated) {
            let refusals = Rc::new(RowRule(Some(handler)).refusals_of_text(path, &text));
            texts.extend(text.iter().map(|(key, _, _)| (*key, Rc::clone(&refusals))));
        }
        Picks {
            handler,
            path,
            translated,
            texts,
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
        let reasons = match self.texts.get(key) {
            Some(refusals) => refusals.to_vec(),
            None => refusals(self.handler, self.path, key, source, target),
        };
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
