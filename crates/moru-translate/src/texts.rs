//! A job's rows as its translators and reviewers work on them. The lines of
//! a text that its file has in several rows ([`moru_core::lines`]) are one
//! row there, under the key of the first. The job's files, its journal and
//! its result have every line as a row; what a provider, the memory and a
//! lock get is the text.

use std::borrow::Cow;
use std::collections::HashMap;

use moru_core::batching::Entries;
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::{LangPair, TermRule};
use moru_core::lines;
use moru_core::output::RowRule;
use moru_core::placeholder::{self, ProtectedText};
use moru_core::quality::{self, Flaw};

use crate::job::source_digest;
use crate::lane::{EntryResult, EntryStatus, LaneFile};

/// The keys of a text's lines, by the key of the first.
pub(crate) type Lines = HashMap<String, Vec<String>>;

/// The keys of the lines of the row at `key`; none for a row of one line.
pub(crate) fn keys<'l>(lines: Option<&'l Lines>, key: &str) -> &'l [String] {
    lines
        .and_then(|lines| lines.get(key))
        .map_or(&[], Vec::as_slice)
}

/// What a translation is asked for: a row of a file, or a text of several.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row<'a> {
    pub file: &'a str,
    /// What the writer of the file takes.
    pub rule: RowRule,
    pub key: &'a str,
    pub source: &'a str,
    /// The keys of its lines when it has several.
    pub lines: &'a [String],
}

impl<'a> Row<'a> {
    /// How many rows of its file it is.
    pub fn count(self) -> usize {
        self.lines.len().max(1)
    }

    /// Those rows: `key, source`.
    pub fn rows(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let own = self.lines.is_empty().then_some((self.key, self.source));
        let keys = self.lines.iter().map(String::as_str);
        own.into_iter().chain(keys.zip(self.source.split('\n')))
    }

    /// What `said(key, source)` has for its rows as one text. `None` when it
    /// has nothing for one of them.
    pub fn whole<T: AsRef<str>>(
        self,
        mut said: impl FnMut(&'a str, &'a str) -> Option<T>,
    ) -> Option<String> {
        let mut whole = String::new();
        for (at, (key, source)) in self.rows().enumerate() {
            if at > 0 {
                whole.push('\n');
            }
            whole.push_str(said(key, source)?.as_ref());
        }
        Some(whole)
    }

    /// `text` as its file gets it, `key, source, text` for each of its rows.
    /// `None` when it has other lines than the source.
    pub fn split<'t>(self, text: &'t str) -> Option<Vec<(&'a str, &'a str, &'t str)>> {
        let text = match self.lines.len() {
            0 => vec![text],
            lines => lines::split(text, lines)?,
        };
        let rows = self.rows().zip(text);
        Some(
            rows.map(|((key, source), text)| (key, source, text))
                .collect(),
        )
    }

    /// The row as a job's journal has it once `text` translates it: the key,
    /// the digest of the source and the text of each of its rows.
    pub fn journaled(self, text: &str) -> Vec<(String, String, String)> {
        let rows = self.split(text).into_iter().flatten();
        rows.map(|(key, source, text)| (key.to_owned(), source_digest(source), text.to_owned()))
            .collect()
    }

    /// The source as a model sees it.
    pub fn shield(self) -> ProtectedText {
        match self.lines {
            [] => placeholder::shield(self.source),
            _ => lines::shield(&self.source.split('\n').collect::<Vec<_>>()),
        }
    }

    /// The source and `text`, the lines of each side by side, for checks that
    /// compare what they have. `Err` says what a line of `text` lacks.
    pub fn beside<'t>(self, text: &'t str) -> Result<(Cow<'t, str>, Cow<'t, str>), String>
    where
        'a: 't,
    {
        if self.lines.is_empty() {
            return Ok((Cow::Borrowed(self.source), Cow::Borrowed(text)));
        }
        let had: Vec<&str> = self.source.split('\n').collect();
        let has: Vec<&str> = text.split('\n').collect();
        let (source, text) = match lines::as_rows(&had, &has) {
            Ok((source, text)) => (source.replace('\n', " "), text.replace('\n', " ")),
            // Translated line by line, each has what is its own.
            Err(_) if had.len() == has.len() && had.iter().zip(&has).all(has_codes_of) => {
                (had.join(" "), has.join(" "))
            }
            Err(unlike) => return Err(unlike.to_string()),
        };
        Ok((Cow::Owned(source), Cow::Owned(text)))
    }

    /// What is wrong with `text` as far as rules can tell
    /// ([`quality::flaws`]).
    pub fn flaws(self, pair: &LangPair, text: &str, terms: &[TermRule]) -> Vec<Flaw> {
        if self.lines.is_empty() {
            return quality::flaws(pair, self.source, text, terms);
        }
        let source = lines::flowing(&pair.source, self.source);
        quality::flaws(pair, &source, &lines::flowing(&pair.target, text), terms)
    }

    /// Why its file can't have `text` there.
    pub fn refusals(self, text: &str) -> Vec<String> {
        if self.lines.is_empty() {
            return self.rule.refusals(self.file, self.key, self.source, text);
        }
        let rows = self.split(text).unwrap_or_default();
        let mut refusals = self.rule.refusals_of_text(self.file, &rows);
        if let Err(unlike) = self.beside(text)
            && !refusals.contains(&unlike)
        {
            refusals.push(unlike);
        }
        refusals
    }
}

/// Whether a line has the codes of the one it translates, and words.
fn has_codes_of((source, text): (&&str, &&str)) -> bool {
    let codes = |text: &str| -> Vec<String> {
        let codes = placeholder::protect(text).placeholders.into_iter();
        let mut codes: Vec<String> = codes.map(|code| code.original).collect();
        codes.sort_unstable();
        codes
    };
    !text.trim().is_empty() && codes(source) == codes(text)
}

pub(crate) struct Texts<'f> {
    /// The job's files with every text as one row.
    pub files: Cow<'f, [LaneFile]>,
    /// The same with every line as its own.
    pub rows: &'f [LaneFile],
    /// By file, where it has any.
    lines: HashMap<String, Lines>,
}

impl<'f> Texts<'f> {
    /// A text of which only some lines have a translation already, the
    /// pack's own in `target` or one that `settled(file, key, source)` tells
    /// of, stays in rows: nobody writes over those.
    pub fn of(
        rows: &'f [LaneFile],
        target: &str,
        settled: impl Fn(&str, &str, &str) -> bool,
    ) -> Texts<'f> {
        let mut files = Cow::Borrowed(rows);
        let mut lines = HashMap::new();
        for (index, file) in rows.iter().enumerate() {
            let entries = file.source.iter();
            let entries = entries.map(|(key, text)| (key.as_str(), text.as_str()));
            let mut texts = lines::texts(&file.path, entries);
            texts.retain(|text| {
                let line = |at: &usize| file.source.get_index(*at).expect("a row of the file");
                let own = |at: &&usize| {
                    let (key, source) = line(at);
                    let own = file.existing.get(key).map(String::as_str);
                    matches!(
                        classify_entry(target, key, source, own),
                        EntryAction::Reuse(_)
                    )
                };
                let held = |at: &&usize| {
                    let (key, source) = line(at);
                    settled(&file.path, key, source)
                };
                [
                    text.iter().filter(own).count(),
                    text.iter().filter(held).count(),
                ]
                .iter()
                .all(|some| [0, text.len()].contains(some))
            });
            if texts.is_empty() {
                continue;
            }
            let (source, own) = as_texts(&file.source, &texts);
            let mut existing = file.existing.clone();
            for (first, keys) in &own {
                let lines = keys.iter().map(|key| file.existing.get(key));
                match lines
                    .map(|line| line.map(String::as_str))
                    .collect::<Option<Vec<_>>>()
                {
                    Some(lines) => existing.insert(first.clone(), lines::joined(lines)),
                    None => existing.shift_remove(first),
                };
            }
            files.to_mut()[index] = LaneFile {
                path: file.path.clone(),
                handler: file.handler.clone(),
                namespace: file.namespace.clone(),
                source,
                existing,
            };
            lines.insert(file.path.clone(), own);
        }
        Texts { files, rows, lines }
    }

    pub fn lines(&self, file: &str) -> Option<&Lines> {
        self.lines.get(file)
    }

    /// The rows of `file`, one of [`Texts::files`].
    pub fn rows_of<'t>(&'t self, file: &'t LaneFile) -> impl Iterator<Item = Row<'t>> {
        let (rule, lines) = (RowRule::of(&file.path), self.lines(&file.path));
        file.source.iter().map(move |(key, source)| Row {
            file: &file.path,
            rule,
            key,
            source,
            lines: keys(lines, key),
        })
    }
}

/// The rows of the file at `path` with every text as one.
pub(crate) fn joined(path: &str, rows: &Entries) -> (Entries, Lines) {
    let entries = rows.iter().map(|(key, text)| (key.as_str(), text.as_str()));
    as_texts(rows, &lines::texts(path, entries))
}

/// `rows` with each of `texts`, the places of its lines, as one row.
fn as_texts(rows: &Entries, texts: &[Vec<usize>]) -> (Entries, Lines) {
    let mut firsts: HashMap<usize, &[usize]> = HashMap::with_capacity(texts.len());
    let mut others = vec![false; rows.len()];
    for text in texts {
        firsts.insert(text[0], text);
        for &line in &text[1..] {
            others[line] = true;
        }
    }
    let mut source = Entries::with_capacity(rows.len());
    let mut lines = Lines::with_capacity(texts.len());
    for (at, (key, text)) in rows.iter().enumerate() {
        if others[at] {
            continue;
        }
        let text = match firsts.get(&at) {
            None => text.clone(),
            Some(text) => {
                let rows = || text.iter().filter_map(|&line| rows.get_index(line));
                lines.insert(key.clone(), rows().map(|(key, _)| key.clone()).collect());
                lines::joined(rows().map(|(_, text)| text.as_str()))
            }
        };
        source.insert(key.clone(), text);
    }
    (source, lines)
}

/// `entry` as the rows its file has: itself, or each of its lines `keys`. An
/// answer nobody can cut into them is no text of theirs.
pub(crate) fn into_rows(entry: EntryResult, keys: &[String]) -> Vec<EntryResult> {
    if keys.is_empty() {
        return vec![entry];
    }
    let text = entry.translated_text.as_deref();
    let text = text.and_then(|text| lines::split(text, keys.len()));
    debug_assert!(
        text.is_some() || matches!(entry.status, EntryStatus::Failed | EntryStatus::Pending)
    );
    let rows = keys.iter().zip(entry.source_text.split('\n')).enumerate();
    rows.map(|(at, (key, source))| EntryResult {
        file: entry.file.clone(),
        key: key.clone(),
        source_text: source.to_owned(),
        translated_text: text.as_ref().map(|text| text[at].to_owned()),
        status: entry.status,
        errors: entry.errors.clone(),
    })
    .collect()
}

#[cfg(test)]
mod tests;
