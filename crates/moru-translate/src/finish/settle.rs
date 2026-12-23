//! What becomes of every row, decided by rules. A correction is taken when
//! the row's file, the agreed terms and the checks have nothing against it
//! that they did not have against the text before; what they refuse is
//! translated again with the reason. A person's rows are not even looked at.
//!
//! All of it follows from the rows and the journal, so it is worked out anew
//! after every step and after every stop, and always comes to the same.

use std::collections::{BTreeMap, HashMap};

use moru_core::glossary::miner::clean_text;
use moru_core::quality::{FlawKind, says};

use super::agreed::Agreed;
use super::names::{Book, Renamed, Renames, renamed};
use super::pass::{Found, Pass, seen};
use super::sheet::{Kind, Sheet, Thing, Verdict};
use crate::review::together::Names;
use crate::review::{FindingCategory, RowId};

/// How often a refused row is translated again.
pub(super) const ROUNDS: u8 = 2;
/// A text of this many words means the same wherever it stands.
const PLAIN_WORDS: usize = 4;

/// A row's new text.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Change {
    pub text: String,
    pub category: FindingCategory,
    pub reason: Option<String>,
    /// What the checks still doubt in it.
    pub warnings: Vec<String>,
}

/// A row whose text can't stay and has no other yet.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Refused {
    /// The text that was refused, as a model sees it; the row may have none
    /// at all.
    pub tried: Option<String>,
    pub why: Vec<String>,
    category: FindingCategory,
    reason: Option<String>,
    /// The best text so far that breaks nothing, for a row that otherwise
    /// has none to show, with what the checks doubt in it.
    usable: Option<Usable>,
}

/// A text and what the checks doubt in it.
type Usable = Box<(String, Vec<String>)>;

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

impl Settled {
    fn put(&mut self, row: usize, result: Result<Change, Refused>) {
        match result {
            Ok(change) => {
                self.refused.remove(&row);
                self.changes.insert(row, change);
            }
            Err(refused) => {
                self.refused.insert(row, refused);
            }
        }
    }

    fn has(&self, row: usize) -> bool {
        self.changes.contains_key(&row) || self.refused.contains_key(&row)
    }
}

/// What the other lines of a text say when one of them changes.
#[derive(Default)]
struct Beside<'s> {
    /// What was accepted for them already.
    settled: Option<&'s Settled>,
    /// What they become together with it.
    texts: Option<&'s HashMap<usize, String>>,
}

impl<'s> Beside<'s> {
    fn of(settled: &'s Settled) -> Self {
        Beside {
            settled: Some(settled),
            texts: None,
        }
    }

    fn now(&self, line: usize) -> Option<&'s str> {
        let change = self.settled?.changes.get(&line)?;
        Some(change.text.as_str())
    }

    fn then(&self, line: usize) -> Option<&'s str> {
        let text = self.texts.and_then(|texts| texts.get(&line));
        text.map(String::as_str).or_else(|| self.now(line))
    }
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
        self.twins(&mut settled);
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
            if let Some(Ok(change)) = self.renaming(row, &Beside::of(&settled)) {
                settled.changes.insert(row, change);
                continue;
            }
            if self.sheet.rows[row].delivered().is_none()
                && let Some(usable) = refused.usable.clone()
            {
                let (text, warnings) = *usable;
                settled.changes.insert(
                    row,
                    Change {
                        text,
                        category: refused.category,
                        reason: refused.reason,
                        warnings,
                    },
                );
                continue;
            }
            settled.refused.insert(row, refused);
        }
        self.twins(&mut settled);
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
        match self.correct(row, found, &Beside::default())? {
            Ok(change) => Some((row, change)),
            Err(_) => None,
        }
    }

    fn judged(&self, row: usize) -> Option<Verdict> {
        let text = self.sheet.rows[row].delivered()?;
        Some(self.sheet.judge(row, self.agreed, text))
    }

    /// Judge `text` for a row beside the `others` of its text. `Err` holds
    /// why it is refused.
    fn weigh(
        &self,
        row: usize,
        text: String,
        category: FindingCategory,
        reason: Option<String>,
        others: &Beside<'_>,
    ) -> Result<Change, Refused> {
        let (sheet, agreed) = (self.sheet, self.agreed);
        let now = sheet.rows[row].delivered();
        let before =
            now.map(|text| sheet.judge_beside(row, agreed, text, &|line| others.now(line), true));
        let then = |line: usize| others.then(line);
        let verdict = sheet.judge_beside(row, agreed, &text, &then, true);
        let why = verdict.refusals(before.as_ref());
        if why.is_empty() {
            let warnings = sheet.judge_beside(row, agreed, &text, &then, false);
            let warnings = warnings.messages();
            return Ok(Change {
                text,
                category,
                reason,
                warnings,
            });
        }
        Err(Refused {
            tried: Some(self.sheet.shown(row, &text)),
            why,
            category,
            reason,
            usable: verdict
                .broken
                .is_empty()
                .then(|| Box::new((text, verdict.messages()))),
        })
    }

    /// `None` when the correction changes nothing, or is not for its row
    /// alone to decide.
    fn correct(
        &self,
        at: usize,
        found: &Found,
        others: &Beside<'_>,
    ) -> Option<Result<Change, Refused>> {
        let row = &self.sheet.rows[at];
        let (category, reason) = (found.category, found.reason.clone());
        let mut text = match self.sheet.finished(at, self.agreed, &found.text) {
            Ok(text) => text,
            Err(why) => {
                return Some(Err(Refused {
                    tried: Some(found.text.clone()),
                    why,
                    category,
                    reason,
                    usable: None,
                }));
            }
        };
        if let Some(thing) = &row.name {
            // Another name is everybody's question ([`super::names`]): the
            // row follows what came of it.
            if !self.may_be_called(row.key, thing, &clean_text(&text)) {
                return None;
            }
        } else {
            text = self.with_names(at, text);
        }
        if row.text.as_deref() == Some(text.as_str()) {
            return None;
        }
        let result = self.weigh(at, text, category, reason, others);
        if let Err(refused) = &result
            && category == FindingCategory::Terminology
            && row.delivered().is_some()
            && refused.usable.is_some()
        {
            // It only wanted another word than the agreed one.
            return None;
        }
        Some(result)
    }

    fn may_be_called(&self, key: &str, thing: &Thing, called: &str) -> bool {
        let settled = self.agreed.settled(key, &thing.name);
        if !settled.is_empty() {
            return settled.iter().any(|name| clean_text(name) == called);
        }
        self.book
            .get(thing)
            .and_then(|naming| naming.most())
            .is_none_or(|most| most == called)
    }

    fn says(&self, text: &str, name: &str) -> bool {
        says(&self.sheet.pair.target, text, name)
    }

    /// `text` with the things it mentions called as they were decided.
    fn with_names(&self, at: usize, mut text: String) -> String {
        let row = &self.sheet.rows[at];
        for thing in self.renames.in_line(row.key, row.source()) {
            if !self.says(&text, &thing.to)
                && let Some(new) = renamed(&self.sheet.pair.target, row.source(), &text, thing)
            {
                text = self.sheet.tidied(at, new);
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
        // Lines of one text can only be right together: a word may have moved
        // from one to the next.
        let texts: HashMap<usize, String> = last
            .iter()
            .filter(|(row, _)| {
                let lines = self.sheet.beside(**row);
                lines.iter().filter(|line| last.contains_key(line)).count() > 1
            })
            .filter_map(|(&row, found)| {
                let text = self.sheet.finished(row, self.agreed, &found.text).ok()?;
                Some((row, self.with_names(row, text)))
            })
            .collect();
        for (&row, found) in &last {
            if settled.has(row) || !texts.contains_key(&row) {
                continue;
            }
            let others = Beside {
                settled: None,
                texts: Some(&texts),
            };
            let lines = self.sheet.beside(row).iter().filter(|&line| *line != row);
            let lines = lines.filter_map(|line| Some((*line, *last.get(line)?)));
            let together: Vec<_> = std::iter::once((row, *found))
                .chain(lines)
                .map(|(line, found)| (line, self.correct(line, found, &others)))
                .collect();
            if together
                .iter()
                .all(|(_, result)| !matches!(result, Some(Err(_))))
            {
                for (line, result) in together {
                    if let Some(result) = result {
                        settled.put(line, result);
                    }
                }
            }
        }
        for (row, found) in last {
            if settled.has(row) {
                continue;
            }
            let result = self.correct(row, found, &Beside::of(settled));
            if let Some(result) = result {
                settled.put(row, result);
            }
        }
    }

    /// The same text elsewhere, translated the same way, takes a line's
    /// correction too. On a map it may be about something else.
    fn twins(&self, settled: &mut Settled) {
        if self.sheet.map {
            return;
        }
        let line = |at: usize| {
            let row = &self.sheet.rows[at];
            let text = row.delivered().filter(|_| row.open && row.name.is_none())?;
            let words = clean_text(row.source()).split(' ').count();
            (words >= PLAIN_WORDS).then_some((row.source(), text))
        };
        let mut corrected: HashMap<(&str, &str), Change> = HashMap::new();
        for (&at, change) in &settled.changes {
            if let Some(line) = line(at) {
                corrected.entry(line).or_insert_with(|| change.clone());
            }
        }
        if corrected.is_empty() {
            return;
        }
        for at in 0..self.sheet.rows.len() {
            if settled.has(at) {
                continue;
            }
            let Some(change) = line(at).and_then(|line| corrected.get(&line)) else {
                continue;
            };
            let Change {
                text,
                category,
                reason,
                ..
            } = change.clone();
            let result = self.weigh(at, text, category, reason, &Beside::of(settled));
            if let Ok(change) = result {
                settled.changes.insert(at, change);
            }
        }
    }

    /// Lines that call a thing what it is not called any more.
    fn renamings(&self, settled: &mut Settled) {
        if self.renames.is_empty() {
            return;
        }
        for at in 0..self.sheet.rows.len() {
            if !settled.has(at)
                && let Some(result) = self.renaming(at, &Beside::of(settled))
            {
                settled.put(at, result);
            }
        }
    }

    /// The row's text with its things called as they are now; `None` when
    /// that changes nothing.
    fn renaming(&self, at: usize, others: &Beside<'_>) -> Option<Result<Change, Refused>> {
        let row = &self.sheet.rows[at];
        let map = self.sheet.map;
        let text = row.delivered().filter(|_| row.open)?;
        // On a map only what stands beside the names follows them: an equal
        // text elsewhere may be about something else.
        let things: Vec<&Renamed> = self
            .renames
            .in_line(row.key, row.source())
            .into_iter()
            .filter(|thing| !self.says(text, &thing.to))
            .filter(|thing| !map || row.name.is_some() || clean_text(row.source()) != thing.name)
            .collect();
        if things.is_empty() {
            return None;
        }
        let new = self.with_names(at, text.to_owned());
        if new != text {
            let result = self.weigh(at, new, FindingCategory::Terminology, None, others);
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
                tried: Some(self.sheet.shown(at, text)),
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
            if !row.open || row.delivered().is_some() || settled.has(at) {
                continue;
            }
            let tried = row.text.as_deref().filter(|text| !text.is_empty());
            // What went wrong with the calls is no reason a translator could
            // do anything about; today's checks say what is with the text.
            let why = tried.map_or_else(Vec::new, |text| {
                match self.sheet.finished(at, self.agreed, text) {
                    Ok(text) => match self.sheet.judge(at, self.agreed, &text).messages() {
                        said if said.is_empty() => row.errors.to_vec(),
                        said => said,
                    },
                    Err(why) => why,
                }
            });
            settled.refused.insert(
                at,
                Refused {
                    tried: tried.map(|text| self.sheet.shown(at, text)),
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
                        tried: Some(self.sheet.shown(row, &change.text)),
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
                .cloned()
            else {
                continue;
            };
            let Some(answered) = &answer.text else {
                continue;
            };
            let result = match self.sheet.finished(at, self.agreed, answered) {
                Ok(text) => {
                    let text = self.with_names(at, text);
                    if self.sheet.rows[at].delivered() == Some(text.as_str()) {
                        // Asked again, the model stands by the text the row
                        // has.
                        settled.refused.remove(&at);
                        continue;
                    }
                    let others = Beside::of(settled);
                    self.weigh(at, text, refused.category, refused.reason.clone(), &others)
                }
                Err(why) => Err(Refused {
                    tried: Some(answered.clone()),
                    why,
                    ..refused.clone()
                }),
            };
            settled.put(
                at,
                result.map_err(|again| Refused {
                    usable: better(again.usable, refused.usable),
                    ..again
                }),
            );
        }
    }
}

/// The one of two usable texts with fewer doubts, the later of equals.
fn better(new: Option<Usable>, old: Option<Usable>) -> Option<Usable> {
    match (new, old) {
        (Some(new), Some(old)) if old.1.len() < new.1.len() => Some(old),
        (new, old) => new.or(old),
    }
}
