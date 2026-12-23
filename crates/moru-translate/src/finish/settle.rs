//! What becomes of every row, decided by rules. A correction is taken when
//! the row's file, the agreed terms and the checks have nothing against it
//! that they did not have against the text before; what they refuse is
//! translated again with the reason. A person's rows are not even looked at.
//!
//! All of it follows from the rows and the journal, so it is worked out anew
//! after every step and after every stop, and always comes to the same.

use std::collections::BTreeMap;

use moru_core::glossary::miner::clean_text;

use super::agreed::Agreed;
use super::names::{Book, Renamed, Renames, renamed};
use super::pass::{Found, Pass, seen};
use super::sheet::{Kind, Sheet, Verdict};
use crate::review::together::Names;
use crate::review::{FindingCategory, RowId};
use moru_core::quality::FlawKind;

/// How often a refused row is translated again.
pub(super) const ROUNDS: u8 = 2;

/// A row's new text.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Change {
    pub text: String,
    pub category: FindingCategory,
    pub reason: Option<String>,
    /// Translated again rather than corrected.
    pub redone: bool,
    /// What the checks still doubt in it.
    pub warnings: Vec<String>,
}

/// A row whose text can't stay and has no other yet.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Refused {
    /// The text that was refused; the row may have none at all.
    pub tried: Option<String>,
    pub why: Vec<String>,
    category: FindingCategory,
    reason: Option<String>,
    /// The best text so far that breaks nothing, for a row that otherwise
    /// has none to show, with what the checks doubt in it.
    usable: Option<(String, Vec<String>)>,
}

impl Refused {
    /// What a round of redoing asks for it, as its answer names it.
    pub fn asked(&self, source: &str) -> String {
        let tried = self.tried.as_deref().unwrap_or_default();
        seen(source, &format!("{tried}\u{1f}{}", self.why.join("\u{1f}")))
    }
}

#[derive(Debug, Default)]
pub(super) struct Settled {
    pub changes: BTreeMap<usize, Change>,
    pub refused: BTreeMap<usize, Refused>,
}

/// What a review has to decide with.
pub(super) struct Desk<'d, 'a> {
    pub sheet: &'d Sheet<'a>,
    pub agreed: &'d Agreed<'a>,
    pub book: &'d Book,
    pub renames: &'d Renames,
    /// A map's names, which are only right together.
    pub together: &'d Names,
}

impl Desk<'_, '_> {
    /// Every row's end after `rounds` of redoing.
    pub fn settle(&self, pass: &Pass, rounds: u8) -> Settled {
        let mut settled = Settled::default();
        self.corrections(pass, &mut settled);
        self.renamings(&mut settled);
        self.unusable(&mut settled);
        self.together(&mut settled);
        for round in 1..=rounds {
            self.redone(pass, round, &mut settled);
            self.together(&mut settled);
        }
        settled
    }

    /// Settle for good: a row nothing was accepted for keeps the text it had,
    /// its things called as they are now, or takes the best that breaks
    /// nothing. One with neither keeps its source.
    pub fn close(&self, pass: &Pass) -> Settled {
        let mut settled = self.settle(pass, ROUNDS);
        for (row, refused) in std::mem::take(&mut settled.refused) {
            if let Some(Ok(change)) = self.renaming(row) {
                settled.changes.insert(row, change);
                continue;
            }
            if self.sheet.rows[row].delivered().is_none()
                && let Some((text, warnings)) = refused.usable.clone()
            {
                settled.changes.insert(
                    row,
                    Change {
                        text,
                        category: refused.category,
                        reason: refused.reason,
                        redone: true,
                        warnings,
                    },
                );
                continue;
            }
            settled.refused.insert(row, refused);
        }
        self.together(&mut settled);
        settled
    }

    /// Whether `found` can be taken as it is, before anything else about the
    /// review is known: what a person sees while it goes on.
    pub fn at_once(&self, found: &Found) -> Option<(usize, Change)> {
        let row = self
            .sheet
            .find(&found.file, &found.key)
            .filter(|&row| self.sheet.rows[row].open)?;
        match self.correct(row, found)? {
            Ok(change) => Some((row, change)),
            Err(_) => None,
        }
    }

    fn judged(&self, row: usize) -> Option<Verdict> {
        let text = self.sheet.rows[row].delivered()?;
        Some(self.sheet.judge(row, self.agreed, text))
    }

    /// Judge `text` for a row. `Err` holds why it is refused.
    fn weigh(
        &self,
        row: usize,
        text: String,
        category: FindingCategory,
        reason: Option<String>,
    ) -> Result<Change, Refused> {
        let before = self.judged(row);
        let verdict = self.sheet.judge(row, self.agreed, &text);
        let why = verdict.refusals(before.as_ref());
        if why.is_empty() {
            return Ok(Change {
                text,
                category,
                reason,
                redone: false,
                warnings: verdict.messages(),
            });
        }
        let usable = verdict
            .broken
            .is_empty()
            .then(|| (text.clone(), verdict.messages()));
        Err(Refused {
            tried: Some(text),
            why,
            category,
            reason,
            usable,
        })
    }

    /// `None` when the correction changes nothing, or is not for its row
    /// alone to decide.
    fn correct(&self, at: usize, found: &Found) -> Option<Result<Change, Refused>> {
        let row = &self.sheet.rows[at];
        let mut text = self.sheet.tidied(at, self.agreed, found.text.clone());
        if let Some(name) = &row.name {
            // Another name is everybody's question ([`super::names`]): the
            // row follows what came of it.
            let called = clean_text(&text);
            if !self.sheet.map && !self.may_be_called(row.key, name, &called) {
                return None;
            }
        } else {
            text = self.with_names(at, text);
        }
        if row.text.as_deref() == Some(text.as_str()) {
            return None;
        }
        let result = self.weigh(at, text, found.category, found.reason.clone());
        if let Err(refused) = &result
            && found.category == FindingCategory::Terminology
            && row.delivered().is_some()
            && refused.usable.is_some()
        {
            // It only wanted another word than the agreed one.
            return None;
        }
        Some(result)
    }

    fn may_be_called(&self, key: &str, name: &str, called: &str) -> bool {
        if let Some(settled) = self.agreed.settled(key, name) {
            return clean_text(&settled) == called;
        }
        self.book
            .get(name)
            .and_then(|naming| naming.most())
            .is_none_or(|most| most == called)
    }

    /// `text` with the things it mentions called as they were decided.
    fn with_names(&self, at: usize, mut text: String) -> String {
        let row = &self.sheet.rows[at];
        for thing in self.renames.in_line(row.key, row.source()) {
            if !text.contains(thing.to.as_str())
                && let Some(new) = renamed(row.source(), &text, thing)
            {
                text = self.sheet.tidied(at, self.agreed, new);
            }
        }
        text
    }

    fn corrections(&self, pass: &Pass, settled: &mut Settled) {
        // Read twice, a row has the last answer.
        let mut last: BTreeMap<usize, &Found> = BTreeMap::new();
        for found in &pass.found {
            if let Some(row) = self.sheet.find(&found.file, &found.key)
                && self.sheet.rows[row].open
            {
                last.insert(row, found);
            }
        }
        for (row, found) in last {
            match self.correct(row, found) {
                Some(Ok(change)) => {
                    settled.changes.insert(row, change);
                }
                Some(Err(refused)) => {
                    settled.refused.insert(row, refused);
                }
                None => {}
            }
        }
    }

    /// Lines that call a thing what it is not called any more.
    fn renamings(&self, settled: &mut Settled) {
        if self.renames.is_empty() {
            return;
        }
        for at in 0..self.sheet.rows.len() {
            if settled.changes.contains_key(&at) || settled.refused.contains_key(&at) {
                continue;
            }
            match self.renaming(at) {
                Some(Ok(change)) => {
                    settled.changes.insert(at, change);
                }
                Some(Err(refused)) => {
                    settled.refused.insert(at, refused);
                }
                None => {}
            }
        }
    }

    /// The row's text with its things called as they are now; `None` when
    /// that changes nothing.
    fn renaming(&self, at: usize) -> Option<Result<Change, Refused>> {
        let row = &self.sheet.rows[at];
        let map = self.sheet.map;
        let text = row.delivered().filter(|_| row.open)?;
        // On a map only what stands beside the names follows them: an equal
        // text elsewhere may be about something else.
        let things: Vec<&Renamed> = self
            .renames
            .in_line(row.key, row.source())
            .into_iter()
            .filter(|thing| !text.contains(thing.to.as_str()))
            .filter(|thing| !map || row.name.is_some() || clean_text(row.source()) != thing.name)
            .collect();
        if things.is_empty() {
            return None;
        }
        let new = self.with_names(at, text.to_owned());
        if new != text {
            let result = self.weigh(at, new, FindingCategory::Terminology, None);
            return Some(result).filter(|result| result.is_ok() || !map);
        }
        if map {
            return None;
        }
        // Nothing in it is surely the old name. The checks know whether the
        // line surely means the thing at all.
        let why: Vec<String> = self
            .judged(at)?
            .doubts
            .into_iter()
            .filter(|doubt| match &doubt.kind {
                Kind::Flaw(flaw) => {
                    flaw.kind == FlawKind::Term
                        && things.iter().any(|thing| flaw.about.contains(&thing.to))
                }
                Kind::Check(_) => false,
            })
            .map(|doubt| doubt.message)
            .collect();
        (!why.is_empty()).then(|| {
            Err(Refused {
                tried: Some(text.to_owned()),
                why,
                category: FindingCategory::Terminology,
                reason: None,
                usable: None,
            })
        })
    }

    /// Rows with no text the game could show, which nobody corrected.
    fn unusable(&self, settled: &mut Settled) {
        for (at, row) in self.sheet.rows.iter().enumerate() {
            if !row.open
                || row.delivered().is_some()
                || settled.changes.contains_key(&at)
                || settled.refused.contains_key(&at)
            {
                continue;
            }
            let tried = row
                .text
                .as_deref()
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            // What went wrong with the calls is no reason a translator could
            // do anything about; today's checks say what is with the text.
            let verdict = tried
                .as_deref()
                .map(|text| self.sheet.judge(at, self.agreed, text));
            let mut why = verdict
                .map(|verdict| verdict.messages())
                .unwrap_or_default();
            if why.is_empty() {
                why.push("It has no translation yet".to_owned());
            }
            settled.refused.insert(
                at,
                Refused {
                    tried,
                    why,
                    category: FindingCategory::Translation,
                    reason: None,
                    usable: None,
                },
            );
        }
    }

    /// Refuse the names of a map that its commands could not tell apart.
    fn together(&self, settled: &mut Settled) {
        let ids: Vec<(usize, RowId)> = settled
            .changes
            .keys()
            .filter(|&&row| self.sheet.map && self.sheet.rows[row].name.is_some())
            .map(|&row| (row, self.sheet.rows[row].id()))
            .collect();
        if ids.is_empty() {
            return;
        }
        let refused: Vec<(usize, String)> = {
            let changes = ids
                .iter()
                .map(|(row, id)| (id, settled.changes[row].text.as_str()));
            let conflicts = self.together.conflicts(changes);
            ids.iter()
                .filter_map(|(row, id)| Some((*row, conflicts.get(id)?.message.clone())))
                .collect()
        };
        for (row, why) in refused {
            if let Some(change) = settled.changes.remove(&row) {
                settled.refused.insert(
                    row,
                    Refused {
                        tried: Some(change.text),
                        why: vec![why],
                        category: change.category,
                        reason: change.reason,
                        usable: None,
                    },
                );
            }
        }
    }

    fn redone(&self, pass: &Pass, round: u8, settled: &mut Settled) {
        for (_, answer) in pass.redone.iter().filter(|(asked, _)| *asked == round) {
            let Some(at) = self.sheet.find(&answer.file, &answer.key) else {
                continue;
            };
            // An answer to another question than the one that is open now
            // does not count.
            let Some(refused) = settled
                .refused
                .get(&at)
                .filter(|refused| refused.asked(self.sheet.rows[at].source()) == answer.asked)
            else {
                continue;
            };
            let Some(text) = &answer.text else {
                continue;
            };
            let text = self.sheet.tidied(at, self.agreed, text.clone());
            let text = self.with_names(at, text);
            if self.sheet.rows[at].delivered() == Some(text.as_str()) {
                // Asked again, the model stands by the text the row has.
                settled.refused.remove(&at);
                continue;
            }
            match self.weigh(at, text, refused.category, refused.reason.clone()) {
                Ok(change) => {
                    settled.refused.remove(&at);
                    settled.changes.insert(
                        at,
                        Change {
                            redone: true,
                            ..change
                        },
                    );
                }
                Err(again) => {
                    let earlier = refused.usable.clone();
                    let usable = match (again.usable, earlier) {
                        (Some(new), Some(old)) if old.1.len() < new.1.len() => Some(old),
                        (new, old) => new.or(old),
                    };
                    settled.refused.insert(at, Refused { usable, ..again });
                }
            }
        }
    }
}
