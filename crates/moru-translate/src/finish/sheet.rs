//! The job's rows as a review finds them, and what the checks say of a text.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use moru_core::entry::{TranslationFiller, translation_filler};
use moru_core::glossary::LangPair;
use moru_core::glossary::miner::clean_text;
use moru_core::placeholder::{self, Placeholder, ProtectedText};
use moru_core::quality::{self, Flaw, FlawKind};
use moru_core::validator::{Validator, check_protected};
use moru_core::world;

use super::agreed::Agreed;
use crate::answer;
use crate::graph::is_name_entry;
use crate::lane::{EntryStatus, LaneFile};
use crate::review::storage::{BaseFiles, BaseRow, State};
use crate::review::{RowId, validate};
use crate::terms::desk::kind_of;

pub(super) struct Row<'a> {
    pub file: &'a str,
    pub key: &'a str,
    pub base: &'a BaseRow,
    /// Its translation as it stands, usable or not. One the run gave up on
    /// is as its model answered it.
    pub text: Option<Cow<'a, str>>,
    pub status: EntryStatus,
    pub errors: Cow<'a, [String]>,
    /// The review may change it. The pack's own rows, a person's, and, unless
    /// a finished job is read again, the ones kept from elsewhere stay.
    pub open: bool,
    /// Reviewers corrected it before.
    pub corrected: bool,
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

    /// Its source as a model sees it.
    pub fn shielded(&self) -> ProtectedText {
        placeholder::shield(self.source())
    }
}

pub(super) struct Sheet<'a> {
    pub pair: &'a LangPair,
    pub rows: Vec<Row<'a>>,
    /// The job is a map, whose equal names are often different things.
    pub map: bool,
    /// The lines of each text that its file cuts into rows, by every line.
    texts: HashMap<usize, Arc<[usize]>>,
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
                    name: names.then(|| Thing {
                        name: clean_text(&row.source),
                        kind: if map { String::new() } else { kind_of(key) },
                    }),
                    text: current.translated,
                    errors: current.errors,
                });
            }
        }
        Sheet {
            pair,
            rows,
            map,
            texts: HashMap::new(),
            at,
        }
    }

    /// `lines` are one text: what the checks look for may be on any of them.
    pub fn join(&mut self, lines: Vec<usize>) {
        let lines: Arc<[usize]> = lines.into();
        for &line in lines.iter() {
            self.texts.insert(line, Arc::clone(&lines));
        }
    }

    /// The other lines of the row's text.
    pub fn beside(&self, row: usize) -> &[usize] {
        self.texts.get(&row).map_or(&[], |lines| lines)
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
        let row = &self.rows[row];
        let (source, text) = (row.source(), row.shielded());
        let labels = agreed.labels();
        if let Ok(done) = answer::finished(self.pair, labels, (row.key, source), &text, answer) {
            return Ok(done);
        }
        // Some models write the codes themselves.
        if placeholder::tokens(answer).next().is_none()
            && validate::preserves_literals(
                &placeholder::protect(source),
                &placeholder::protect(answer),
            )
        {
            return Ok(answer.trim().to_owned());
        }
        let mut errors = check_protected(&text.protected, Some(answer));
        if errors.is_empty() {
            errors.push("its codes are not those of the source".to_owned());
        }
        Err(errors)
    }

    /// `text`, as the row's file has it, with what has only one right form
    /// put right.
    pub fn tidied(&self, row: usize, text: String) -> String {
        quality::tidied(self.pair, self.rows[row].source(), text)
    }

    /// `text` of the row as a model sees it: the codes it shares with its
    /// source as the source's tokens.
    pub fn shown(&self, row: usize, text: &str) -> String {
        tokenized(&self.rows[row].shielded(), text)
    }

    /// What the checks say of `text`, as the row's file would have it.
    pub fn judge(&self, row: usize, agreed: &Agreed<'_>, text: &str) -> Verdict {
        self.judge_beside(row, agreed, text, &|_| None, false)
    }

    /// What the quality checks find in `text` as line `at` of its text.
    pub fn flaws<'t>(
        &'t self,
        at: usize,
        agreed: &Agreed<'_>,
        text: &'t str,
        others: &dyn Fn(usize) -> Option<&'t str>,
        whole: bool,
    ) -> Vec<Flaw> {
        let alone = [at];
        let lines = Some(self.beside(at)).filter(|lines| !lines.is_empty());
        let lines = lines.unwrap_or(&alone);
        let source_of = |line: &usize| (self.rows[*line].key, self.rows[*line].source());
        let sources: Vec<(&str, &str)> = lines.iter().map(source_of).collect();
        let texts: Vec<(&str, &str)> = lines
            .iter()
            .map(|&line| {
                let said = match line == at {
                    true => Some(text),
                    false => others(line).or_else(|| self.rows[line].delivered()),
                };
                (self.rows[line].source(), said.unwrap_or_default())
            })
            .collect();
        quality::flaws_by_line(self.pair, &texts, &agreed.rules(&sources))
            .into_iter()
            .filter(|(line, _)| whole || lines[*line] == at)
            .map(|(_, flaw)| flaw)
            .collect()
    }

    /// [`Sheet::judge`] beside what other lines of the row's text become,
    /// for the text as a `whole` or for this line of it.
    pub fn judge_beside<'t>(
        &'t self,
        at: usize,
        agreed: &Agreed<'_>,
        text: &'t str,
        others: &dyn Fn(usize) -> Option<&'t str>,
        whole: bool,
    ) -> Verdict {
        let row = &self.rows[at];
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
        let flaws = self.flaws(at, agreed, text, others, whole);
        verdict.doubts.extend(flaws.into_iter().map(|flaw| Doubt {
            message: flaw.to_string(),
            kind: Kind::Flaw(flaw),
        }));
        if translation_filler(&self.pair.target, source, text)
            == Some(TranslationFiller::BlankOrCopied)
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
