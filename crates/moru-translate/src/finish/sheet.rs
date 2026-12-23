//! The job's rows as a review finds them, and what the checks say of a text.

use std::borrow::Cow;
use std::collections::HashMap;

use moru_core::entry::{TranslationFiller, translation_filler};
use moru_core::glossary::LangPair;
use moru_core::glossary::miner::clean_text;
use moru_core::lines;
use moru_core::placeholder::{self, Placeholder, ProtectedText};
use moru_core::quality::{self, Flaw, FlawKind, Line};
use moru_core::validator::{IssueType, Validator, check_protected};
use moru_core::world;

use super::agreed::Agreed;
use super::settle::Change;
use crate::answer;
use crate::graph::is_name_entry;
use crate::lane::EntryStatus;
use crate::review::storage::{BaseFiles, BaseRow, Baseline, Current, Edit, State};
use crate::review::{FindingCategory, RowId, validate};
use crate::terms::desk::kind_of;
use crate::texts::{self, Texts};

pub(super) struct Row<'a> {
    pub at: texts::Row<'a>,
    /// What the run left of each row of its file that it is.
    base: Vec<&'a BaseRow>,
    /// Its translation as it stands, usable or not. One the run gave up on
    /// is as its model answered it.
    pub text: Option<Cow<'a, str>>,
    pub status: EntryStatus,
    pub errors: Cow<'a, [String]>,
    /// The review may change it. The pack's own rows, a person's, and, unless
    /// a finished job is read again, the ones kept from elsewhere stay.
    pub open: bool,
    /// A person settled it.
    pub settled: bool,
    /// Why reviewers corrected it before, for each row of its file they did.
    pub corrected: Vec<FindingCategory>,
    /// What it names, if it only names something.
    pub name: Option<Thing>,
}

/// Something with a name: an item and a mob called alike are two.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Thing {
    /// As the pack spells it.
    pub name: String,
    /// What its key names ([`kind_of`]).
    pub kind: String,
}

impl Row<'_> {
    /// The text the game would show, if it has one.
    pub fn delivered(&self) -> Option<&str> {
        self.text
            .as_deref()
            .filter(|text| !text.is_empty())
            .filter(|_| !is_unusable(self.status))
    }

    /// Whether the job had it to translate.
    pub fn is_work(&self) -> bool {
        self.base
            .iter()
            .any(|row| row.status != EntryStatus::Skipped)
    }

    pub fn id(&self) -> RowId {
        self.base[0].id(self.at.file, self.at.key)
    }

    /// The edits that give it `change`: one for each row of its file that is
    /// another then.
    pub fn edits(&self, change: &Change) -> Vec<Edit> {
        let sound = self.status != EntryStatus::Warning && change.warnings.is_empty();
        let now = self.delivered().filter(|_| sound);
        let now: Vec<&str> = now.map_or(Vec::new(), |text| text.split('\n').collect());
        let rows = self.at.split(&change.text).into_iter().flatten();
        rows.zip(&self.base)
            .enumerate()
            .filter(|(at, ((_, _, text), _))| self.base.len() == 1 || now.get(*at) != Some(text))
            .map(|(_, ((key, _, text), base))| Edit {
                id: base.id(self.at.file, key),
                baseline: Baseline::of(base),
                text: text.to_owned(),
                warnings: change.warnings.clone(),
                category: Some(change.category),
                reason: change.reason.clone(),
            })
            .collect()
    }
}

fn is_unusable(status: EntryStatus) -> bool {
    matches!(status, EntryStatus::Failed | EntryStatus::Pending)
}

pub(super) struct Sheet<'a> {
    pub pair: &'a LangPair,
    pub rows: Vec<Row<'a>>,
    /// The job is a map, whose equal names are often different things.
    pub map: bool,
    at: HashMap<&'a str, HashMap<&'a str, usize>>,
}

impl<'a> Sheet<'a> {
    /// The rows of `texts`. `kept(source, text)` tells which of the memory's
    /// were reviewed before; `whole` opens every row nobody else settled.
    pub fn new(
        pair: &'a LangPair,
        texts: &'a Texts<'a>,
        base: &'a BaseFiles,
        state: &'a State<'a>,
        map: bool,
        whole: bool,
        kept: impl Fn(&str, &str) -> bool,
    ) -> Self {
        let files = &texts.files;
        let mut rows = Vec::with_capacity(files.iter().map(|file| file.source.len()).sum());
        let mut at: HashMap<&str, HashMap<&str, usize>> = HashMap::with_capacity(files.len());
        for file in files.iter() {
            let Some(found) = base.get(&file.path) else {
                continue;
            };
            let keys = at.entry(&file.path).or_default();
            for row in texts.rows_of(file) {
                let (key, source) = (row.key, row.source);
                let base: Option<Vec<&BaseRow>> =
                    row.rows().map(|(key, _)| found.get(key)).collect();
                let Some(base) = base else {
                    continue;
                };
                let now: Vec<Current<'_>> = row
                    .rows()
                    .zip(&base)
                    .map(|((key, _), base)| state.current(&file.path, key, base))
                    .collect();
                let mut row = Row {
                    at: row,
                    open: false,
                    settled: now.iter().any(Current::reviewed),
                    corrected: now.iter().filter_map(Current::category).collect(),
                    name: None,
                    status: worst(now.iter().map(|line| line.status)),
                    errors: Cow::default(),
                    text: None,
                    base,
                };
                (row.text, row.errors) = joined(now);
                let left = worst(row.base.iter().map(|line| line.status));
                row.open = !row.settled
                    && match left {
                        EntryStatus::Passed | EntryStatus::Warning | EntryStatus::Failed => true,
                        EntryStatus::Previous => whole,
                        EntryStatus::TmHit => {
                            whole || !kept(source, row.text.as_deref().unwrap_or_default())
                        }
                        EntryStatus::Skipped | EntryStatus::Pending => false,
                    };
                let names = match map {
                    true => file.path == world::NAMES,
                    false => row.at.lines.is_empty() && is_name_entry(key, source),
                };
                row.name = names.then(|| Thing {
                    name: clean_text(source),
                    kind: if map { String::new() } else { kind_of(key) },
                });
                keys.insert(key, rows.len());
                rows.push(row);
            }
        }
        Sheet {
            pair,
            rows,
            map,
            at,
        }
    }

    /// The rows that say what others do in another way.
    pub fn uneven(&self) -> Vec<(usize, Flaw)> {
        let shown = self.rows.iter().enumerate();
        let shown = shown.filter_map(|(at, row)| Some((at, row.at, row.delivered()?)));
        let (places, lines): (Vec<usize>, Vec<Line<'_>>) = shown
            .map(|(at, row, translated)| {
                let line = Line {
                    key: row.key,
                    source: row.source,
                    translated,
                };
                (at, line)
            })
            .unzip();
        let mut uneven = quality::uneven(&self.pair.target, self.map, lines);
        for (at, _) in &mut uneven {
            *at = places[*at];
        }
        uneven
    }

    pub fn find(&self, file: &str, key: &str) -> Option<usize> {
        self.at.get(file)?.get(key).copied()
    }

    /// `answer`, what a model said of the row, as its file gets it. `Err`
    /// says which of its codes are lost.
    pub fn finished(
        &self,
        row: usize,
        agreed: &Agreed<'_>,
        answer: &str,
    ) -> Result<String, Vec<String>> {
        let row = self.rows[row].at;
        let text = row.shield();
        let why = match answer::finished(self.pair, agreed.labels(), row, &text, answer) {
            Ok(done) => return Ok(done),
            Err(why) => why,
        };
        // Some models write the codes themselves.
        if row.lines.is_empty()
            && placeholder::tokens(answer).next().is_none()
            && validate::preserves_literals(
                &placeholder::protect(row.source),
                &placeholder::protect(answer),
            )
        {
            return Ok(answer.trim().to_owned());
        }
        let mut errors = check_protected(&text.protected, Some(answer));
        if errors.is_empty() {
            errors.push(why);
        }
        Err(errors)
    }

    /// `text`, as the row's file has it, with what has only one right form
    /// put right.
    pub fn tidied(&self, row: usize, text: String) -> String {
        quality::tidied(self.pair, self.rows[row].at.source, text)
    }

    /// `text` of the row as a model sees it: the codes it shares with its
    /// source as the source's tokens.
    pub fn shown(&self, row: usize, text: &str) -> String {
        let shielded = self.rows[row].at.shield();
        tokenized(&shielded, &lines::unframed(&shielded, text))
    }

    /// What the quality checks find in `text`.
    pub fn flaws(&self, row: usize, agreed: &Agreed<'_>, text: &str) -> Vec<Flaw> {
        let row = self.rows[row].at;
        row.flaws(self.pair, text, &agreed.rules(&[(row.key, row.source)]))
    }

    /// What `text` may lack of its source ([`quality::left_out`]).
    pub fn left_out(&self, row: usize, agreed: &Agreed<'_>, text: &str) -> Vec<String> {
        let row = self.rows[row].at;
        let terms = agreed.rules(&[(row.key, row.source)]);
        let left = quality::left_out(self.pair, row.source, text, &terms);
        let said = left
            .into_iter()
            .map(|what| format!("maybe left out: {what}"));
        said.collect()
    }

    /// What the checks say of `text`, as the row's file would have it.
    pub fn judge(&self, at: usize, agreed: &Agreed<'_>, text: &str) -> Verdict {
        let row = self.rows[at].at;
        // The rules below know the languages.
        let blind = [IssueType::Untranslated, IssueType::LengthRatio].map(IssueType::as_str);
        let mut issues = validate::check(&Validator::default(), row, text);
        issues.retain(|issue| !blind.contains(&issue.code.as_str()));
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
        let terms = agreed.rules(&[(row.key, row.source)]);
        let flaws = row.flaws(self.pair, text, &terms);
        verdict.doubts.extend(flaws.into_iter().map(|flaw| Doubt {
            message: flaw.to_string(),
            kind: Kind::Flaw(flaw),
        }));
        if translation_filler(&self.pair.target, row.source, text)
            == Some(TranslationFiller::BlankOrCopied)
            && !quality::stays(row.source, &terms)
        {
            verdict.doubts.push(Doubt {
                kind: Kind::Check("untranslated".to_owned()),
                message:
                    "still as it is in the source: translate it, unless it is a name that stays so"
                        .to_owned(),
            });
        }
        verdict
    }
}

/// The one of its lines' `statuses` that a text of several has.
fn worst(statuses: impl Iterator<Item = EntryStatus>) -> EntryStatus {
    let rank = |status: &EntryStatus| match status {
        EntryStatus::Skipped => 0,
        EntryStatus::TmHit | EntryStatus::Previous => 1,
        EntryStatus::Passed => 2,
        EntryStatus::Warning => 3,
        EntryStatus::Pending => 4,
        EntryStatus::Failed => 5,
    };
    statuses.max_by_key(rank).unwrap_or(EntryStatus::Pending)
}

/// What a row says and what was found in it, from its lines as they stand.
fn joined(now: Vec<Current<'_>>) -> (Option<Cow<'_, str>>, Cow<'_, [String]>) {
    if now.len() == 1 {
        let line = now.into_iter().next().expect("one of them");
        return (line.translated, line.errors);
    }
    let text: Option<Vec<&str>> = now.iter().map(|line| line.translated.as_deref()).collect();
    let mut errors: Vec<String> = Vec::new();
    for error in now.iter().flat_map(|line| line.errors.iter()) {
        if !errors.contains(error) {
            errors.push(error.clone());
        }
    }
    (
        text.map(|text| Cow::Owned(lines::joined(text))),
        Cow::Owned(errors),
    )
}

/// `text` with the codes it shares with `source` as that one's tokens. A
/// code the source does not have stays as it is.
fn tokenized(source: &ProtectedText, text: &str) -> String {
    if placeholder::tokens(text).next().is_some() {
        return text.to_owned();
    }
    let mut own = placeholder::shield(text);
    if own.placeholders.is_empty() && !source.placeholders.is_empty() {
        // Coloured letter by letter, unlike its source.
        own = placeholder::protect(text);
    }
    let collapsed = source.collapsed_positional_arg();
    let numbered = |code: &str| {
        let collapsed = collapsed.as_ref()?;
        let (place, conversion) = code.strip_prefix('%')?.split_once('$')?;
        let place: usize = place.parse().ok()?;
        (collapsed.literal[1..] == *conversion && place <= collapsed.occurrences)
            .then(|| format!("{{{{ARG{place}}}}}"))
    };
    let mut left: Vec<&Placeholder> = source.placeholders.iter().rev().collect();
    let mut out = String::with_capacity(own.protected.len());
    let mut rest = own.protected.as_str();
    for code in own.placeholders.iter().rev() {
        let Some((before, after)) = rest.split_once(code.token.as_str()) else {
            break;
        };
        out.push_str(before);
        match left
            .iter()
            .position(|known| known.original == code.original)
        {
            Some(at) => out.push_str(&left.remove(at).token),
            None => out.push_str(&numbered(&code.original).unwrap_or(code.original.clone())),
        }
        rest = after;
    }
    out.push_str(rest);
    out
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

impl Verdict {
    /// The doubts a text judged `before` did not raise, or less often.
    fn new_doubts(&self, before: Option<&Verdict>) -> impl Iterator<Item = &Doubt> {
        let had = before.map_or(&[][..], |before| &before.doubts);
        let doubts = self.doubts.iter().enumerate();
        doubts
            .filter(|(index, doubt)| {
                let now = self.doubts[..=*index]
                    .iter()
                    .filter(|other| other.is_same(doubt))
                    .count();
                let then = had.iter().filter(|other| other.is_same(doubt)).count();
                now > then
            })
            .map(|(_, doubt)| doubt)
    }

    /// Why a text judged so can't replace one judged `before`: it breaks
    /// something, or a check that had nothing to say, or less, now does.
    /// Empty when it can. Without a text before, every doubt counts.
    pub fn refusals(&self, before: Option<&Verdict>) -> Vec<String> {
        if !self.broken.is_empty() {
            return self.broken.clone();
        }
        let doubts = self.new_doubts(before);
        doubts.map(|doubt| doubt.message.clone()).collect()
    }

    /// Whether an agreed name is among what stands against it.
    pub fn lacks_a_name(&self, before: Option<&Verdict>) -> bool {
        self.new_doubts(before)
            .any(|doubt| matches!(&doubt.kind, Kind::Flaw(flaw) if flaw.kind == FlawKind::Term))
    }

    pub fn messages(&self) -> Vec<String> {
        self.broken
            .iter()
            .chain(self.doubts.iter().map(|doubt| &doubt.message))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_sees_a_translation_with_the_tokens_of_its_source() {
        let shown = |source: &str, text: &str| tokenized(&placeholder::shield(source), text);
        assert_eq!(
            shown("Bring an §6Ember Core§r, %s!", "§6불씨 코어§r, %s!"),
            "{{COLOR}}불씨 코어{{RESET}}, {{ARG}}!"
        );
        // In another order, and with a colour of its own.
        assert_eq!(
            shown("§6Core§r of §cEmber", "§c불씨§r의 §6핵§l"),
            "{{COLOR2}}불씨{{RESET}}의 {{COLOR1}}핵§l"
        );
        assert_eq!(
            shown("Added %s to %s", "%2$s에 %1$s 추가"),
            "{{ARG2}}에 {{ARG1}} 추가"
        );
        // An answer nobody could use has them already.
        assert_eq!(shown("%s logs", "{{ARG}} {{ARG}}"), "{{ARG}} {{ARG}}");
        assert_eq!(shown("plain", "그냥"), "그냥");
    }
}
