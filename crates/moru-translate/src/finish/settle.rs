//! What becomes of every row, decided by rules. A correction is taken when
//! the row's file, the agreed terms and the checks have nothing against it
//! that they did not have against the text before; what they refuse is
//! translated again with the reason. A person's rows are not even looked at.
//!
//! All of it follows from the rows and the journal, so it is worked out anew
//! after every step and after every stop, and always comes to the same.

use std::collections::{BTreeMap, HashMap};

use moru_core::glossary::TermRule;
use moru_core::glossary::miner::clean_text;
use moru_core::quality::{FlawKind, says};

use super::agreed::Agreed;
use super::names::{Book, Renamed, Renames, renamed};
use super::pass::{Declined, Found, Pass, seen};
use super::sheet::{Kind, Sheet, Thing, Verdict};
use super::tone::Voices;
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
    /// Nobody but who agreed on it can overrule what stands against it.
    binding: bool,
}

/// A text and what the checks doubt in it.
type Usable = Box<(String, Vec<String>)>;

impl Refused {
    /// The same answer to `before`, which told what the checks doubt in it:
    /// they are mistaken. An agreed name stays what it is.
    fn confirmed(self, before: &Refused) -> Result<Change, Refused> {
        let same = !self.binding && self.tried == before.tried;
        let Some(usable) = self.usable.clone().filter(|_| same) else {
            return Err(self);
        };
        let (text, mut warnings) = *usable;
        warnings.retain(|warning| !before.why.contains(warning));
        Ok(Change {
            text,
            category: self.category,
            reason: self.reason,
            warnings,
        })
    }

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
    /// What reviewers did not get, once everything is settled for good.
    pub declined: Vec<Declined>,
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

    /// What `row` says with its change.
    pub fn text<'t>(&'t self, sheet: &'t Sheet<'_>, row: usize) -> Option<&'t str> {
        match self.changes.get(&row) {
            Some(change) => Some(&change.text),
            None => sheet.rows[row].delivered(),
        }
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
    pub voices: &'d Voices,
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
        self.strays(&mut settled);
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
            if settled.changes.contains_key(&row) {
                // Nothing was wrong with it but its tone.
                continue;
            }
            if let Some(Ok(change)) = self.renaming(row) {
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
        self.evened(&mut settled);
        self.together(&mut settled);
        settled
    }

    /// Lines that say the same as others, or the next number of a row of
    /// them, say it as most do. Names are decided elsewhere.
    fn evened(&self, settled: &mut Settled) {
        let uneven = self.sheet.uneven(|at| settled.text(self.sheet, at));
        for (at, flaw) in uneven {
            let row = &self.sheet.rows[at];
            if !row.open || row.name.is_some() {
                continue;
            }
            let category = FindingCategory::Terminology;
            if let Ok(change) = self.weigh(at, flaw.about, category, None) {
                settled.changes.insert(at, change);
            }
        }
    }

    /// Lines that talk another way than the rest of their voice are asked for
    /// again with nothing but that to say of them.
    fn strays(&self, settled: &mut Settled) {
        let text = |at: usize| settled.text(self.sheet, at);
        let strays = self.voices.strays(&self.sheet.pair.target, text);
        let open = |at: usize| self.sheet.rows[at].open && !settled.refused.contains_key(&at);
        let strays: Vec<(usize, Refused)> = strays
            .into_iter()
            .filter(|(at, _)| open(*at))
            .map(|(at, why)| {
                let refused = Refused {
                    tried: text(at).map(|text| self.sheet.shown(at, text)),
                    why: vec![why],
                    category: FindingCategory::Style,
                    reason: None,
                    usable: None,
                    binding: false,
                };
                (at, refused)
            })
            .collect();
        settled.refused.extend(strays);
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
        let verdict = self.sheet.judge(row, self.agreed, &text);
        let before = self.judged(row);
        let mut why = verdict.refusals(before.as_ref());
        why.extend(self.put_in(row, &text));
        if why.is_empty() {
            return Ok(Change {
                text,
                category,
                reason,
                warnings: verdict.messages(),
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
            binding: verdict.lacks_a_name(before.as_ref()),
        })
    }

    /// The name of another thing that `text` has and neither the row's source
    /// nor its text so far: `the gate` became `the Frost Gate`.
    fn put_in(&self, at: usize, text: &str) -> Option<String> {
        let row = &self.sheet.rows[at];
        let source = row.at.source.to_lowercase();
        let had = row.delivered().unwrap_or_default();
        let mut new = self.agreed.own_names();
        new.retain(|rule| {
            let words = rule.target.trim().contains(' ');
            words && text.contains(&rule.target) && !had.contains(&rule.target)
        });
        let there = |rule: &TermRule| {
            let mut surfaces = rule.surfaces().into_iter();
            surfaces.any(|surface| source.contains(&surface.to_lowercase()))
        };
        let name = new.iter().find(|name| {
            let mut same = new.iter().filter(|other| other.target == name.target);
            !same.any(there)
        })?;
        let (thing, called) = (&name.source, &name.target);
        Some(format!(
            "{called} is {thing}, which the source doesn't have"
        ))
    }

    /// `None` when the correction changes nothing, or is not for its row
    /// alone to decide.
    fn correct(&self, at: usize, found: &Found) -> Option<Result<Change, Refused>> {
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
                    binding: true,
                }));
            }
        };
        if let Some(thing) = &row.name {
            // Another name is everybody's question ([`super::names`]): the
            // row follows what came of it.
            if !self.may_be_called(row.at.key, thing, &clean_text(&text)) {
                return None;
            }
        } else {
            text = self.with_names(at, text);
        }
        if row.text.as_deref() == Some(text.as_str()) {
            return None;
        }
        let result = self.weigh(at, text, category, reason);
        if let Err(refused) = &result
            && category == FindingCategory::Terminology
            && row.delivered().is_some()
            && refused.usable.is_some()
            && refused.binding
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
        for thing in self.renames.in_line(row.at.key, row.at.source) {
            if !self.says(&text, &thing.to)
                && let Some(new) = renamed(&self.sheet.pair.target, row.at.source, &text, thing)
            {
                text = self.sheet.tidied(at, new);
            }
        }
        text
    }

    /// What was found in each row. Read twice, a row has the last answer.
    fn found<'p>(&self, pass: &'p Pass) -> BTreeMap<usize, &'p Found> {
        let found = pass.found.iter().filter_map(|found| {
            let row = self.sheet.find(&found.file, &found.key)?;
            self.sheet.rows[row].open.then_some((row, found))
        });
        found.collect()
    }

    fn corrections(&self, pass: &Pass, settled: &mut Settled) {
        for (row, found) in self.found(pass) {
            if let Some(result) = self.correct(row, found) {
                settled.put(row, result);
            }
        }
    }

    /// The corrections that came to nothing in the rows as they are
    /// `settled`, each with why.
    pub fn declined(&self, pass: &Pass, settled: &Settled) -> Vec<Declined> {
        let left = self.found(pass).into_iter();
        let left = left.filter(|(at, _)| !settled.changes.contains_key(at));
        left.filter_map(|(at, found)| {
            let row = &self.sheet.rows[at];
            let (wanted, why) = match self.sheet.finished(at, self.agreed, &found.text) {
                Ok(text) => {
                    let why = self.against(at, &text);
                    (text, why)
                }
                Err(why) => (found.text.clone(), why),
            };
            // It asked for the text the row has.
            if row.text.as_deref() == Some(wanted.as_str()) {
                return None;
            }
            let refused = settled.refused.get(&at).map(|refused| refused.why.clone());
            Some(Declined {
                file: found.file.clone(),
                key: found.key.clone(),
                name: None,
                wanted,
                reason: found.reason.clone(),
                why: refused.unwrap_or(why),
            })
        })
        .collect()
    }

    /// Why a row does not get `text`.
    fn against(&self, at: usize, text: &str) -> Vec<String> {
        let row = &self.sheet.rows[at];
        if let Some(thing) = &row.name
            && !self.may_be_called(row.at.key, thing, &clean_text(text))
        {
            let mut called = self.agreed.settled(row.at.key, &thing.name);
            if called.is_empty() {
                let most = self.book.get(thing).and_then(|naming| naming.most());
                called.extend(most.map(str::to_owned));
            }
            return vec![format!("it is called {}", called.join(" / "))];
        }
        let verdict = self.sheet.judge(at, self.agreed, text);
        let mut why = verdict.refusals(self.judged(at).as_ref());
        why.extend(self.put_in(at, text));
        why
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
            let words = clean_text(row.at.source).split(' ').count();
            (words >= PLAIN_WORDS).then_some((row.at.source, text))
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
            if let Ok(change) = self.weigh(at, text, category, reason) {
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
                && let Some(result) = self.renaming(at)
            {
                settled.put(at, result);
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
            .in_line(row.at.key, row.at.source)
            .into_iter()
            .filter(|thing| !self.says(text, &thing.to))
            .filter(|thing| !map || row.name.is_some() || clean_text(row.at.source) != thing.name)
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
                tried: Some(self.sheet.shown(at, text)),
                why,
                category: FindingCategory::Terminology,
                reason: None,
                usable: None,
                binding: true,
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
                    binding: true,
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
                        binding: true,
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
                .filter(|refused| refused.asked(self.sheet.rows[at].at.source) == answer.asked)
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
                    let again = self.weigh(at, text, refused.category, refused.reason.clone());
                    again.or_else(|again| again.confirmed(&refused))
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
