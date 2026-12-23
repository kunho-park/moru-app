//! The job's rows as a review finds them, and what the checks say of a text.

use std::borrow::Cow;
use std::collections::HashMap;

use moru_core::entry::{TranslationFiller, translation_filler};
use moru_core::glossary::LangPair;
use moru_core::glossary::miner::clean_text;
use moru_core::placeholder;
use moru_core::quality::{self, Flaw, FlawKind};
use moru_core::validator::Validator;
use moru_core::world;

use super::agreed::Agreed;
use crate::graph::is_name_entry;
use crate::lane::{EntryStatus, LaneFile};
use crate::review::storage::{BaseFiles, BaseRow, State};
use crate::review::{RowId, validate};

pub(super) struct Row<'a> {
    pub file: &'a str,
    pub key: &'a str,
    pub base: &'a BaseRow,
    /// Its translation as it stands, usable or not.
    pub text: Option<Cow<'a, str>>,
    pub status: EntryStatus,
    pub errors: Cow<'a, [String]>,
    /// The review may change it. The pack's own rows, a person's, and, unless
    /// a finished job is read again, the ones kept from elsewhere stay.
    pub open: bool,
    /// Reviewers corrected it before.
    pub corrected: bool,
    /// What it names, if it only names something.
    pub name: Option<String>,
}

impl Row<'_> {
    pub fn source(&self) -> &str {
        &self.base.source
    }

    /// The text the game would show, if it has one.
    pub fn delivered(&self) -> Option<&str> {
        self.text
            .as_deref()
            .filter(|text| !text.is_empty())
            .filter(|_| !matches!(self.status, EntryStatus::Failed | EntryStatus::Pending))
    }

    pub fn id(&self) -> RowId {
        self.base.id(self.file, self.key)
    }
}

pub(super) struct Sheet<'a> {
    pub pair: &'a LangPair,
    pub rows: Vec<Row<'a>>,
    /// The job is a map, whose equal names are often different things.
    pub map: bool,
    at: HashMap<&'a str, HashMap<&'a str, usize>>,
}

impl<'a> Sheet<'a> {
    /// The rows of `files`. `kept(source, text)` tells which of the memory's
    /// were reviewed before; `whole` opens every row nobody else settled.
    pub fn new(
        pair: &'a LangPair,
        files: &'a [LaneFile],
        base: &'a BaseFiles,
        state: &'a State<'a>,
        map: bool,
        whole: bool,
        kept: impl Fn(&str, &str) -> bool,
    ) -> Self {
        let mut rows = Vec::with_capacity(files.iter().map(|file| file.source.len()).sum());
        let mut at: HashMap<&str, HashMap<&str, usize>> = HashMap::with_capacity(files.len());
        for file in files {
            let Some(found) = base.get(&file.path) else {
                continue;
            };
            let keys = at.entry(&file.path).or_default();
            for key in file.source.keys() {
                let Some(row) = found.get(key) else {
                    continue;
                };
                let current = state.current(&file.path, key, row);
                let open = !current.reviewed()
                    && match row.status {
                        EntryStatus::Passed | EntryStatus::Warning | EntryStatus::Failed => true,
                        EntryStatus::Previous => whole,
                        EntryStatus::TmHit => {
                            whole || !kept(&row.source, current.translated.as_deref().unwrap_or(""))
                        }
                        EntryStatus::Skipped | EntryStatus::Pending => false,
                    };
                let names = if map {
                    file.path == world::NAMES
                } else {
                    is_name_entry(key, &row.source)
                };
                keys.insert(key, rows.len());
                rows.push(Row {
                    file: &file.path,
                    key,
                    base: row,
                    status: current.status,
                    open,
                    corrected: current.corrected().is_some(),
                    name: names.then(|| clean_text(&row.source)),
                    text: current.translated,
                    errors: current.errors,
                });
            }
        }
        Sheet {
            pair,
            rows,
            map,
            at,
        }
    }

    pub fn find(&self, file: &str, key: &str) -> Option<usize> {
        self.at.get(file)?.get(key).copied()
    }

    /// `text` as the row takes it: codes in the source's own form, what has
    /// only one right form put right, and a label's head as agreed.
    pub fn tidied(&self, row: usize, agreed: &Agreed<'_>, text: String) -> String {
        let row = &self.rows[row];
        let source = row.source();
        let text = agreed
            .labels()
            .apply(&self.pair.target, row.key, source, text);
        quality::tidied(self.pair, source, placeholder::repaired(source, text))
    }

    /// What the checks say of `text` in this row.
    pub fn judge(&self, row: usize, agreed: &Agreed<'_>, text: &str) -> Verdict {
        let row = &self.rows[row];
        let source = row.source();
        let issues = validate::check(
            &Validator::default(),
            row.base.rule,
            row.file,
            row.key,
            source,
            text,
        );
        let mut verdict = Verdict::default();
        for issue in issues {
            if issue.blocking {
                verdict.broken.push(issue.message);
            } else {
                verdict.doubts.push(Doubt {
                    kind: Kind::Check(issue.code),
                    message: issue.message,
                });
            }
        }
        if let Some(filler) = translation_filler(&self.pair.target, source, text) {
            let message = match filler {
                TranslationFiller::BlankOrCopied => "It is the source text, not a translation",
                TranslationFiller::EnglishProse => "It is still in English",
            };
            verdict.doubts.push(Doubt {
                kind: Kind::Check("untranslated".to_owned()),
                message: message.to_owned(),
            });
        }
        let rules = agreed.rules(row.key, source);
        verdict.doubts.extend(
            quality::flaws(self.pair, source, text, &rules)
                .into_iter()
                .map(Doubt::of),
        );
        verdict
    }
}

/// What the checks say of a text.
#[derive(Debug, Clone, Default)]
pub(super) struct Verdict {
    /// The game can't show it: its file refuses it, or a code is lost.
    pub broken: Vec<String>,
    pub doubts: Vec<Doubt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Doubt {
    pub kind: Kind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    Flaw(Flaw),
    /// One of the validator's, by its code.
    Check(String),
}

impl Doubt {
    fn of(flaw: Flaw) -> Self {
        Doubt {
            message: message(&flaw),
            kind: Kind::Flaw(flaw),
        }
    }

    /// Whether the two are about the same thing. A name or a number is; of
    /// the others there may only be more or fewer.
    fn is_same(&self, other: &Doubt) -> bool {
        match (&self.kind, &other.kind) {
            (Kind::Flaw(a), Kind::Flaw(b)) if a.kind == b.kind => {
                !matches!(a.kind, FlawKind::Term | FlawKind::Value) || a.about == b.about
            }
            (Kind::Check(a), Kind::Check(b)) => a == b,
            _ => false,
        }
    }
}

fn message(flaw: &Flaw) -> String {
    let about = &flaw.about;
    match flaw.kind {
        FlawKind::Term => format!("The agreed term is missing: {about}"),
        FlawKind::Uneven => format!("Translated another way elsewhere: {about}"),
        FlawKind::Untranslated => format!("Left untranslated: {about}"),
        FlawKind::Script => format!("Written in another language: {about}"),
        FlawKind::Value => format!("A value is missing or changed: {about}"),
        FlawKind::Short => "Much shorter than the source: something is left out".to_owned(),
        FlawKind::Long => "Much longer than the source: something is added".to_owned(),
        FlawKind::Register => format!("Changes its way of addressing the reader: {about}"),
        FlawKind::Grammar => format!("Wrong particle or spacing: {about}"),
    }
}

impl Verdict {
    /// Why a text judged so can't replace one judged `before`: it breaks
    /// something, or a check that had nothing to say, or less, now does.
    /// Empty when it can. Without a text before, every doubt counts.
    pub fn refusals(&self, before: Option<&Verdict>) -> Vec<String> {
        if !self.broken.is_empty() {
            return self.broken.clone();
        }
        let had = before.map_or(&[][..], |before| &before.doubts);
        self.doubts
            .iter()
            .enumerate()
            .filter(|(index, doubt)| {
                let now = self.doubts[..=*index]
                    .iter()
                    .filter(|other| other.is_same(doubt))
                    .count();
                let then = had.iter().filter(|other| other.is_same(doubt)).count();
                now > then
            })
            .map(|(_, doubt)| doubt.message.clone())
            .collect()
    }

    pub fn messages(&self) -> Vec<String> {
        self.broken
            .iter()
            .chain(self.doubts.iter().map(|doubt| &doubt.message))
            .cloned()
            .collect()
    }
}
