//! The lane's waves over the whole job: which rows go together in a call,
//! what the call shows of their scenes, and what becomes of its answers.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex};

use futures_util::stream::{FuturesUnordered, StreamExt};
use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::entry::translation_filler;
use moru_core::glossary::miner::clean_text;
use moru_core::glossary::{LangPair, TermOrigin, TermRule};
use moru_core::placeholder::{self, ProtectedText};
use moru_core::quality;
use moru_core::scene::{Scene, SceneKind};
use regex::Regex;

use super::{
    Bindings, ENTRY_TICKER_INTERVAL, Lane, LaneEvent, PREP_CHUNK, Prepared, TICKER_TEXT_LIMIT,
    Wave, WorkerStage,
};
use crate::answer::{self, Subject, finished};
use crate::context::goes_on;
use crate::graph::{TranslationGraph, is_name_entry};
use crate::job::source_digest;
use crate::prompt::{self, Ask, Line, Passage, Row};
use crate::rules::LabelRules;
use crate::terms::ledger::LedgerView;
use crate::translator::Verdict;

/// Batches to send, and for each text's first row the others that say it too.
type Cut = (Vec<Batch>, HashMap<At, Vec<At>>);

/// Characters of a call that may hold twice as many rows when all of them
/// are short.
const COMPACT_CHARS: usize = 2400;
/// Rows of a scene shown beside the ones asked for.
const MAX_SETTLED: usize = 12;
/// How far from a row asked for a settled one still helps.
const NEAR: usize = 6;
const SHOWN_CHARS: usize = 160;
/// A text of this many words means the same wherever it stands.
const PLAIN_WORDS: usize = 4;

/// A row by its file's place in the run and its own in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct At {
    pub file: usize,
    pub row: usize,
}

/// The job's scenes with their rows by place.
pub(super) struct Layout<'s> {
    scenes: Vec<Placed<'s>>,
}

struct Placed<'s> {
    scene: &'s Scene,
    /// Each with its note.
    rows: Vec<(At, &'s str)>,
    /// Whether a row's text goes on in the next one.
    goes_on: Vec<bool>,
}

impl Placed<'_> {
    /// Whether the text of the row at `position` goes on at `next`.
    fn joins(&self, position: usize, next: usize) -> bool {
        next == position + 1 && self.goes_on[position]
    }
}

impl<'s> Layout<'s> {
    pub fn of(prepared: &[Prepared<'_>], scenes: &'s [Scene]) -> Self {
        let files: HashMap<&str, usize> = prepared
            .iter()
            .enumerate()
            .map(|(index, file)| (file.rel, index))
            .collect();
        let placed = scenes.iter().map(|scene| {
            let rows = scene.rows.iter().enumerate().filter_map(|(index, row)| {
                let file = *files.get(row.file.as_str())?;
                let row = prepared[file].source.get_index_of(&row.key)?;
                let note = scene.notes.get(index).map_or("", String::as_str);
                Some((At { file, row }, note))
            });
            let rows: Vec<(At, &str)> = rows.collect();
            // What is said is said one line at a time, and a map's scan
            // joined what belongs together.
            let goes_on = match scene.kind {
                SceneKind::Dialogue | SceneKind::World => vec![false; rows.len()],
                _ => {
                    let texts: Vec<(&str, &str)> = rows
                        .iter()
                        .map(|(at, _)| row_of(prepared[at.file].source, at.row))
                        .collect();
                    let mut on = goes_on(&texts);
                    for (index, pair) in rows.windows(2).enumerate() {
                        on[index] &= pair[0].0.file == pair[1].0.file;
                    }
                    on
                }
            };
            Placed {
                scene,
                rows,
                goes_on,
            }
        });
        Layout {
            scenes: placed.collect(),
        }
    }

    /// The texts of more than one line, file by file: for each of their rows
    /// all of them in order.
    pub fn texts(&self) -> HashMap<usize, HashMap<usize, Vec<usize>>> {
        let mut texts: HashMap<usize, HashMap<usize, Vec<usize>>> = HashMap::new();
        for placed in &self.scenes {
            let mut start = 0;
            for end in 0..placed.rows.len() {
                if placed.goes_on[end] {
                    continue;
                }
                let lines = &placed.rows[start..=end];
                if lines.len() > 1 {
                    let rows: Vec<usize> = lines.iter().map(|(at, _)| at.row).collect();
                    let file = texts.entry(lines[0].0.file).or_default();
                    file.extend(rows.iter().map(|row| (*row, rows.clone())));
                }
                start = end + 1;
            }
        }
        texts
    }
}

/// The rows of one call, by their positions in their scenes.
#[derive(Debug, Default)]
struct Batch {
    parts: Vec<(usize, Vec<usize>)>,
    rows: usize,
    chars: usize,
}

/// Rows that get one answer: the same text where it means the same.
#[derive(PartialEq, Eq, Hash)]
struct Same<'t> {
    text: &'t str,
    place: Place,
}

#[derive(PartialEq, Eq, Hash)]
enum Place {
    /// What a name of this kind of thing is called.
    Name(String),
    Anywhere,
    /// A line somebody says, or a map shows.
    Scene(usize),
    /// A label: `Close` closes a window here and is near there.
    Field(usize, SceneKind, String),
}

/// A row under way.
#[derive(Debug, Clone)]
pub(super) struct Under<'f> {
    pub at: At,
    pub row: Subject<'f>,
    /// The rows that get its answer.
    others: Vec<(At, Subject<'f>)>,
}

impl<'f> Under<'f> {
    /// The row and those that get its answer.
    fn all(&self) -> impl Iterator<Item = (At, &Subject<'f>)> {
        let others = self.others.iter().map(|(at, row)| (*at, row));
        std::iter::once((self.at, &self.row)).chain(others)
    }
}

/// What one call translates.
#[derive(Debug, Clone)]
pub(super) struct BatchJob<'f> {
    pub ask: Ask,
    /// What each number stands for; nothing in a call whose answers are no
    /// rows.
    pub rows: IndexMap<String, Under<'f>>,
    pub wave: Option<Wave>,
    pub stage: WorkerStage,
    /// The file the call shows under.
    pub file: String,
    /// What its rows are held to.
    pub terms: Vec<TermRule>,
}

impl<'f> BatchJob<'f> {
    pub fn new(wave: Option<Wave>, stage: WorkerStage) -> Self {
        BatchJob {
            ask: Ask::default(),
            rows: IndexMap::new(),
            wave,
            stage,
            file: String::new(),
            terms: Vec::new(),
        }
    }

    pub fn ids(&self) -> impl Iterator<Item = String> + '_ {
        self.ask.rows().map(|row| row.id.clone())
    }

    /// A call for a part of the rows and nothing beside them: what the
    /// provider refused may be a line around them.
    pub fn part(&self, ids: &[String]) -> BatchJob<'f> {
        let keep = |id: &str| ids.iter().any(|wanted| wanted == id);
        self.with(self.ask.bare(keep), keep)
    }

    /// The same call without the rows that have an answer in `kept`.
    pub fn rest(&self, kept: &BatchResult) -> BatchJob<'f> {
        let open = |id: &str| !kept.translations.contains_key(id);
        self.with(self.ask.only(open, &kept.translations), open)
    }

    fn with(&self, ask: Ask, keep: impl Fn(&str) -> bool) -> BatchJob<'f> {
        BatchJob {
            ask,
            rows: self
                .rows
                .iter()
                .filter(|(id, _)| keep(id))
                .map(|(id, row)| (id.clone(), row.clone()))
                .collect(),
            wave: self.wave,
            stage: self.stage,
            file: self.file.clone(),
            terms: self.terms.clone(),
        }
    }

    /// What is wrong with the answer `now` has for a row, read with the
    /// other lines of its text.
    pub fn judge(
        &self,
        pair: &LangPair,
        labels: &LabelRules,
        id: &str,
        now: &IndexMap<String, String>,
    ) -> Verdict {
        let text = |id: &str| id.split_once('.').map(|(text, _)| text.to_owned());
        let whole = text(id);
        let lines: Vec<(&str, &Subject<'_>, &str)> = self
            .rows
            .iter()
            .filter(|(other, _)| *other == id || whole.is_some() && text(other) == whole)
            .filter_map(|(other, under)| {
                Some((other.as_str(), &under.row, now.get(other)?.as_str()))
            })
            .collect();
        match lines.iter().position(|(other, _, _)| *other == id) {
            Some(at) => {
                let lines: Vec<_> = lines.iter().map(|&(_, row, text)| (row, text)).collect();
                answer::judge(pair, labels, &self.terms, &lines, at)
            }
            None => Verdict::default(),
        }
    }

    pub fn texts(&self) -> impl Iterator<Item = (&'f str, &'f str)> + '_ {
        self.rows
            .values()
            .map(|under| (under.row.key, under.row.source))
    }
}

/// What a call came back with. `unsent` rows never got an answer because the
/// job stopped first; they stay pending.
#[derive(Default)]
pub(super) struct BatchResult {
    pub translations: IndexMap<String, String>,
    pub failed: IndexMap<String, Vec<String>>,
    pub unsent: Vec<String>,
    pub retried: HashSet<String>,
    /// Rows whose answers the journal has already.
    pub journaled: HashSet<String>,
    /// The call's first model request.
    pub request: Option<u64>,
}

impl BatchResult {
    pub fn unsent(job: &BatchJob<'_>) -> BatchResult {
        BatchResult {
            unsent: job.ids().collect(),
            ..BatchResult::default()
        }
    }

    /// Every row of `job` failed for `reason`.
    pub fn refused(job: &BatchJob<'_>, reason: &str) -> BatchResult {
        BatchResult {
            failed: job.ids().map(|id| (id, vec![reason.to_owned()])).collect(),
            ..BatchResult::default()
        }
    }

    pub fn merge(mut self, other: BatchResult) -> BatchResult {
        self.translations.extend(other.translations);
        self.failed.extend(other.failed);
        self.unsent.extend(other.unsent);
        self.retried.extend(other.retried);
        self.journaled.extend(other.journaled);
        self.request = self.request.or(other.request);
        self
    }
}

impl<'a> Lane<'a> {
    // --- which rows go together -----------------------------------------------

    /// The rows `wanted` in calls of whole scenes, in reading order, and the
    /// rows that get the answer of another one. `None` when stopped.
    fn plan(
        &self,
        prepared: &[Prepared<'_>],
        layout: &Layout<'_>,
        wanted: impl Fn(At) -> bool,
    ) -> Option<Cut> {
        let options = &self.config.options;
        let size = options.batch_size.max(1);
        let fits = |rows: usize, chars: usize| {
            chars <= options.max_batch_chars
                && (rows <= size
                    || options.compact_short_batches && rows <= size * 2 && chars <= COMPACT_CHARS)
        };
        let stop = self.probe("batches");
        let mut batches: Vec<Batch> = Vec::new();
        let mut open = Batch::default();
        let mut first: HashMap<Same<'_>, At> = HashMap::new();
        let mut aliases: HashMap<At, Vec<At>> = HashMap::new();
        for (index, placed) in layout.scenes.iter().enumerate() {
            let Placed { scene, rows, .. } = placed;
            let mut asked: Vec<usize> = Vec::new();
            for (position, &(at, _)) in rows.iter().enumerate() {
                if stop() {
                    return None;
                }
                if !wanted(at) {
                    continue;
                }
                let file = &prepared[at.file];
                let (key, source) = row_of(file.source, at.row);
                let same = Same {
                    text: file.to_translate[key].as_str(),
                    place: place(index, scene.kind, at.file, key, source),
                };
                match first.entry(same) {
                    std::collections::hash_map::Entry::Occupied(other) => {
                        aliases.entry(*other.get()).or_default().push(at);
                    }
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(at);
                        asked.push(position);
                    }
                }
            }
            for piece in self.pieces(prepared, placed, asked, &fits) {
                let chars = piece
                    .iter()
                    .map(|&position| self.length(prepared, rows[position].0))
                    .sum::<usize>();
                if open.rows > 0 && !fits(open.rows + piece.len(), open.chars + chars) {
                    batches.push(std::mem::take(&mut open));
                }
                open.rows += piece.len();
                open.chars += chars;
                match open.parts.last_mut() {
                    Some((scene, rows)) if *scene == index => rows.extend(piece),
                    _ => open.parts.push((index, piece)),
                }
            }
        }
        if open.rows > 0 {
            batches.push(open);
        }
        Some((batches, aliases))
    }

    fn length(&self, prepared: &[Prepared<'_>], at: At) -> usize {
        let file = &prepared[at.file];
        let (key, _) = row_of(file.source, at.row);
        file.to_translate
            .get(key)
            .map_or(0, |text| text.chars().count())
    }

    /// The rows of one scene as they are, or, when they are too many for a
    /// call, cut where no text goes on.
    fn pieces(
        &self,
        prepared: &[Prepared<'_>],
        placed: &Placed<'_>,
        asked: Vec<usize>,
        fits: &impl Fn(usize, usize) -> bool,
    ) -> Vec<Vec<usize>> {
        if asked.is_empty() {
            return Vec::new();
        }
        let mut pieces: Vec<Vec<usize>> = Vec::new();
        let mut piece: Vec<usize> = Vec::new();
        let mut chars = 0;
        for position in asked {
            let length = self.length(prepared, placed.rows[position].0);
            let goes_on = piece
                .last()
                .is_some_and(|&last| placed.joins(last, position));
            if !piece.is_empty() && !goes_on && !fits(piece.len() + 1, chars + length) {
                pieces.push(std::mem::take(&mut piece));
                chars = 0;
            }
            piece.push(position);
            chars += length;
        }
        pieces.push(piece);
        pieces
    }

    // --- what a call shows ----------------------------------------------------

    fn job_for<'f>(
        &self,
        prepared: &[Prepared<'f>],
        layout: &Layout<'_>,
        batch: &Batch,
        aliases: &HashMap<At, Vec<At>>,
        wave: Wave,
    ) -> BatchJob<'f> {
        let stage = match wave {
            Wave::Unchanged => WorkerStage::Unchanged,
            _ => WorkerStage::Translate,
        };
        let mut job = BatchJob::new(Some(wave), stage);
        let subject = |at: At| {
            let file = &prepared[at.file];
            let source: &'f Entries = file.source;
            let (key, source) = row_of(source, at.row);
            Subject {
                file: file.rel,
                key,
                source,
                text: file.protected[key].clone(),
            }
        };
        let mut number = 0;
        for (scene, asked) in &batch.parts {
            let placed = &layout.scenes[*scene];
            let Placed { scene, rows, .. } = placed;
            let ids = numbers(placed, asked, &mut number);
            let heading = match wave {
                Wave::Unchanged => format!(
                    "{}. A first try left these rows as they were: translate all but names that stay so",
                    scene.about
                ),
                Wave::Reconcile => format!(
                    "{}. A first try did not use a decided name in these rows",
                    scene.about
                ),
                Wave::Names | Wave::Main => scene.about.clone(),
            };
            let mut lines = Vec::new();
            for shown in self.shown(prepared, scene.kind, rows, asked, wave) {
                let (at, note) = rows[shown.position];
                let file = &prepared[at.file];
                let source: &'f Entries = file.source;
                let (key, text) = row_of(source, at.row);
                lines.push(match shown.how {
                    How::Asked(index) => {
                        let id = ids[index].clone();
                        let sent = &file.protected[key];
                        if job.file.is_empty() {
                            file.rel.clone_into(&mut job.file);
                        }
                        let others = aliases.get(&at).into_iter().flatten();
                        job.rows.insert(
                            id.clone(),
                            Under {
                                at,
                                row: subject(at),
                                others: others.map(|&at| (at, subject(at))).collect(),
                            },
                        );
                        Line::Row(Row {
                            id,
                            key: key.to_owned(),
                            note: note_of(note, sent),
                            text: sent.protected.trim().to_owned(),
                        })
                    }
                    How::Settled(translated) => Line::Settled {
                        source: cut(text),
                        translated: cut(translated),
                    },
                    How::Elsewhere => Line::Elsewhere { source: cut(text) },
                });
            }
            // The rest of a long scene goes on under the same heading.
            match job.ask.passages.last_mut() {
                Some(last) if last.heading == heading => last.lines.extend(lines),
                _ => job.ask.passages.push(Passage { heading, lines }),
            }
        }
        job
    }

    /// The lines of a scene a call shows: the rows asked for, the settled
    /// ones near them, and what a cut left on the other side of it.
    fn shown<'p>(
        &self,
        prepared: &'p [Prepared<'_>],
        kind: SceneKind,
        rows: &[(At, &str)],
        asked: &[usize],
        wave: Wave,
    ) -> Vec<Shown<'p>> {
        let (Some(&start), Some(&end)) = (asked.first(), asked.last()) else {
            return Vec::new();
        };
        let near = if kind == SceneKind::Names { 2 } else { NEAR };
        let mut settled = 0;
        let mut shown = Vec::new();
        for position in start.saturating_sub(near)..(end + near + 1).min(rows.len()) {
            if let Ok(index) = asked.binary_search(&position) {
                shown.push(Shown {
                    position,
                    how: How::Asked(index),
                });
                continue;
            }
            let at = rows[position].0;
            let file = &prepared[at.file];
            let (key, source) = row_of(file.source, at.row);
            let close = |far: usize| {
                let after = asked.partition_point(|&other| other < position);
                asked.get(after).is_some_and(|&next| next - position <= far)
                    || after > 0 && position - asked[after - 1] <= far
            };
            if let Some(translated) = file.translated.get(key).or_else(|| file.finals.get(key)) {
                let locale = &self.pair().target;
                let real = translation_filler(locale, source, translated).is_none();
                if settled < MAX_SETTLED && close(near) && real {
                    settled += 1;
                    shown.push(Shown {
                        position,
                        how: How::Settled(translated),
                    });
                }
                continue;
            }
            // A name's own explanation, or the lines at a cut.
            let explains = wave == Wave::Names
                && kind != SceneKind::Names
                && position > 0
                && asked.binary_search(&(position - 1)).is_ok();
            let at_cut = wave != Wave::Names && close(2);
            // One that gets the answer of a row asked for says nothing new.
            let again = || {
                let text = |position: usize| {
                    let at = rows[position].0;
                    row_of(prepared[at.file].source, at.row).1
                };
                asked.iter().any(|&other| text(other) == source)
            };
            if (explains || at_cut) && !again() {
                shown.push(Shown {
                    position,
                    how: How::Elsewhere,
                });
            }
        }
        shown
    }

    /// The rules the rows of `texts` mention: the saved ones, then the run's
    /// own, as of `ledger`. `None` when stopped.
    pub(super) fn rules_for(
        &self,
        texts: &[(&str, &str)],
        bindings: &Bindings,
        ledger: &LedgerView,
        stop: impl Fn() -> bool,
    ) -> Option<Vec<TermRule>> {
        let rows = || texts.iter().copied();
        let mut rules = match self.terms.index(self.pair()) {
            Some(index) => index.select_controlled(rows(), &stop)?,
            None => Vec::new(),
        };
        rules.retain(|rule| !ledger.supersedes(rule));
        rules.extend(bindings.names.select_controlled(rows(), &stop)?);
        rules.extend(bindings.labels.terms(rows()));
        rules.extend(
            ledger
                .select(rows(), &stop)?
                .into_iter()
                .filter(|rule| ledger.prompts(rule)),
        );
        Some(rules)
    }

    /// [`Lane::rules_for`], and how a prompt lists them.
    pub(super) fn names_for(
        &self,
        texts: &[(&str, &str)],
        bindings: &Bindings,
        ledger: &LedgerView,
    ) -> Option<(String, Vec<TermRule>)> {
        let rules = self.rules_for(texts, bindings, ledger, || self.stopping())?;
        let listed = prompt::names_in(&self.pair().source, &rules, texts);
        Some((listed, rules))
    }

    // --- the waves ------------------------------------------------------------

    /// Send the rows of `wave`, all of them or `only` these, in calls over
    /// the whole job. Every row a finished call had leaves `to_translate`
    /// with a terminal outcome, so a later wave never sends it again.
    pub(super) async fn wave(
        &self,
        prepared: &mut [Prepared<'_>],
        wave: Wave,
        only: Option<&HashSet<At>>,
        layout: &Layout<'_>,
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
    ) {
        if self.stopping() {
            return;
        }
        if matches!(wave, Wave::Names | Wave::Main) {
            self.preparing("batches", None, None);
        }
        // In slow mode a wave counts as working before its first call, and
        // one round renders at one ledger version.
        let mut held = self.slow_task();
        if self.slow.is_some() {
            *self.wave_ledger.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.desk.view());
        }
        let planned = {
            let wanted = |at: At| {
                let file = &prepared[at.file];
                let (key, source) = row_of(file.source, at.row);
                file.to_translate.contains_key(key)
                    && only.is_none_or(|only| only.contains(&at))
                    && (wave != Wave::Names
                        || is_name_entry(key, source)
                            && graph.is_some_and(|graph| {
                                graph
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .is_mentioned(source)
                            }))
            };
            self.plan(prepared, layout, wanted)
        };
        let Some((mut batches, aliases)) = planned else {
            return;
        };
        // The cache warm-up's lone first call should answer soon: send the
        // smallest batch first.
        if self.warmup.is_cold()
            && let Some(smallest) = (0..batches.len()).min_by_key(|&index| batches[index].chars)
        {
            batches[..=smallest].rotate_right(1);
        }
        let mut batches = batches.into_iter();
        let mut running = FuturesUnordered::new();
        loop {
            while !self.stopping() && running.len() < self.admission() {
                let Some(batch) = batches.next() else {
                    break;
                };
                let task = self.slow_task();
                let mut job = self.job_for(prepared, layout, &batch, &aliases, wave);
                running.push(async move {
                    let permit = match &task {
                        // A round has no slots.
                        Some(_) => None,
                        None => Some(tokio::select! {
                            permit = self.limiter.acquire() => permit,
                            () = self.control.stopped() => return None,
                        }),
                    };
                    if self.stopping() {
                        return None;
                    }
                    let ledger = self.wave_ledger();
                    let texts: Vec<_> = job.texts().collect();
                    (job.ask.names, job.terms) = self.names_for(&texts, bindings, &ledger)?;
                    let answer = self.translate_batch(&job, bindings, permit, task).await;
                    Some((job, answer, ledger.version))
                });
            }
            // Its calls count for themselves now.
            drop(held.take());
            let Some(next) = running.next().await else {
                break;
            };
            if let Some((job, result, seen)) = next {
                self.settle(prepared, wave, &job, &result, seen, graph, bindings);
            }
            tokio::task::yield_now().await;
        }
        *self.wave_ledger.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// The answers of a call that stand while others of it are asked for
    /// again, journaled at once so that they outlast the run.
    pub(super) fn keep(
        &self,
        job: &BatchJob<'_>,
        labels: &LabelRules,
        answers: &[(&str, &str)],
    ) -> BatchResult {
        let mut kept = BatchResult::default();
        let owned = answers
            .iter()
            .map(|(id, text)| ((*id).to_owned(), (*text).to_owned()));
        kept.translations.extend(owned);
        // What a decided name changed is only settled with all of its rows.
        let last = job.wave.is_none_or(|wave| wave == Wave::Reconcile);
        let Some(checkpoint) = self.checkpoint.filter(|_| !last) else {
            return kept;
        };
        let mut files: IndexMap<&str, Vec<(String, String, String)>> = IndexMap::new();
        for (id, answer) in answers {
            let Some(under) = job.rows.get(*id) else {
                continue;
            };
            for (_, row) in under.all() {
                let place = (row.key, row.source);
                if let Ok(text) = finished(self.pair(), labels, place, &row.text, answer) {
                    let row = (row.key.to_owned(), source_digest(row.source), text);
                    files.entry(under.row.file).or_default().push(row);
                }
            }
        }
        let spent = job.wave == Some(Wave::Unchanged);
        let mut journaled = files
            .iter()
            .map(|(file, rows)| checkpoint.record_batch(file, rows, spent).is_ok());
        if journaled.all(|journaled| journaled) {
            kept.journaled.extend(kept.translations.keys().cloned());
        }
        kept
    }

    #[allow(clippy::too_many_arguments)]
    fn settle(
        &self,
        prepared: &mut [Prepared<'_>],
        wave: Wave,
        job: &BatchJob<'_>,
        result: &BatchResult,
        seen: u64,
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
    ) {
        /// What a call did to one file.
        #[derive(Default)]
        struct Settled {
            /// `(key, digest of its source, translation)`, first those that
            /// have a second try left if they came back as they were.
            rows: [Vec<(String, String, String)>; 2],
            /// `(key, the model's protected answer)`.
            answered: Vec<(String, String)>,
            /// Told once the rows are safe.
            done: Vec<LaneEvent>,
        }
        let reconcile = wave == Wave::Reconcile;
        let mut files: IndexMap<usize, Settled> = IndexMap::new();
        for (id, row) in &job.rows {
            if result.unsent.contains(id) {
                continue;
            }
            let spent = wave == Wave::Unchanged || result.retried.contains(id);
            let errors = result.failed.get(id);
            let answer = result.translations.get(id);
            let journaled = result.journaled.contains(id);
            for (at, _) in row.all() {
                let settled = files.entry(at.file).or_default();
                let file = &mut prepared[at.file];
                let source: &Entries = file.source;
                let (key, source) = row_of(source, at.row);
                file.to_translate.swap_remove(key);
                let Some(answer) = answer else {
                    // A failed reconcile row keeps its first answer.
                    if !reconcile {
                        let errors = errors
                            .cloned()
                            .unwrap_or_else(|| vec!["no translation returned".to_owned()]);
                        self.fail(file, key, source, None, errors);
                    }
                    continue;
                };
                let text = &file.protected[key];
                match finished(self.pair(), &bindings.labels, (key, source), text, answer) {
                    _ if reconcile && errors.is_some() => {}
                    Err(_) if reconcile => {}
                    Err(error) => {
                        let mut errors = errors.cloned().unwrap_or_default();
                        errors.push(error.to_string());
                        self.fail(file, key, source, Some(answer.clone()), errors);
                    }
                    Ok(text) => {
                        if let Some(graph) = graph
                            && translation_filler(&self.pair().target, source, &text).is_none()
                        {
                            graph
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .record_translation(file.rel, key, &text);
                        }
                        if spent {
                            file.retried.insert(key.to_owned());
                        }
                        file.translated.insert(key.to_owned(), text.clone());
                        settled.answered.push((key.to_owned(), answer.clone()));
                        let count = self.fresh.fetch_add(1, Ordering::SeqCst) + 1;
                        if count % ENTRY_TICKER_INTERVAL == 1 {
                            settled.done.push(LaneEvent::EntryDone {
                                file: file.rel.to_owned(),
                                key: key.to_owned(),
                                source: source.chars().take(TICKER_TEXT_LIMIT).collect(),
                                translated: text.chars().take(TICKER_TEXT_LIMIT).collect(),
                            });
                        }
                        if !journaled {
                            let row = (key.to_owned(), source_digest(source), text);
                            settled.rows[usize::from(spent)].push(row);
                        }
                    }
                }
            }
        }
        for (file, settled) in files {
            let file = &prepared[file];
            // Durable before it is reported: progress the user saw is
            // progress a resumed run keeps.
            if let Some(checkpoint) = self.checkpoint {
                for (spent, rows) in settled.rows.iter().enumerate() {
                    if rows.is_empty() {
                        continue;
                    }
                    let journaled = checkpoint.record_batch(file.rel, rows, spent == 1);
                    // A reconcile answer the journal lacks must not be the
                    // one a resumed run settles from: stop and redo it then.
                    if let Err(error) = journaled
                        && reconcile
                    {
                        self.journal_failed(&error);
                    }
                }
            }
            for event in settled.done {
                self.emit(event);
            }
            if !reconcile {
                self.observe(file, &settled.answered, result.request, seen);
            }
            if matches!(wave, Wave::Names | Wave::Main) {
                self.emit(LaneEvent::Progress {
                    file: file.rel.to_owned(),
                    done: file.work_total - file.to_translate.len(),
                    total: file.work_total,
                });
            }
        }
    }

    /// Rows that are nothing but a name somebody decided need no call. The
    /// game's names are left to the model: a mod's `Stone` may be a button.
    /// `false` when stopped.
    pub(super) async fn fill_decided(
        &self,
        prepared: &mut [Prepared<'_>],
        graph: Option<&Mutex<TranslationGraph>>,
        bindings: &Bindings,
    ) -> bool {
        let ledger = self.desk.view();
        let Some(index) = self.terms.index(self.pair()) else {
            return true;
        };
        let mut seen = 0;
        for file in prepared.iter_mut() {
            let mut filled = Vec::new();
            for key in file.to_translate.keys() {
                seen += 1;
                if seen % PREP_CHUNK == 0 {
                    tokio::task::yield_now().await;
                    if self.stopping() {
                        return false;
                    }
                }
                let source = file.source[key].as_str();
                let text = &file.protected[key];
                if !is_name_entry(key, source) || !text.placeholders.is_empty() {
                    continue;
                }
                let name = clean_text(source);
                let mut rules = index.select([(key.as_str(), name.as_str())]);
                rules.retain(|rule| {
                    rule.origin != TermOrigin::Vanilla
                        && !ledger.supersedes(rule)
                        && rule
                            .surfaces()
                            .iter()
                            .any(|surface| surface.to_lowercase() == name.to_lowercase())
                });
                if let [rule] = &rules[..]
                    && rule.note.is_none()
                    && let Ok(text) = finished(
                        self.pair(),
                        &bindings.labels,
                        (key, source),
                        text,
                        &rule.target,
                    )
                {
                    filled.push((key.clone(), source_digest(source), text));
                }
            }
            if filled.is_empty() {
                continue;
            }
            if let Some(checkpoint) = self.checkpoint {
                let _ = checkpoint.record_batch(file.rel, &filled, true);
            }
            for (key, _, text) in filled {
                file.to_translate.swap_remove(&key);
                if let Some(graph) = graph {
                    graph
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .record_translation(file.rel, &key, &text);
                }
                file.retried.insert(key.clone());
                file.translated.insert(key, text);
                self.fresh.fetch_add(1, Ordering::SeqCst);
            }
        }
        true
    }
}

/// A line of a scene in a call.
struct Shown<'p> {
    position: usize,
    how: How<'p>,
}

enum How<'p> {
    /// By its place among the rows asked for.
    Asked(usize),
    Settled(&'p str),
    Elsewhere,
}

fn row_of(source: &Entries, row: usize) -> (&str, &str) {
    let (key, text) = source.get_index(row).expect("a row of the layout");
    (key, text)
}

/// A number for each row asked for, `3.1` and `3.2` for lines of one text.
fn numbers(placed: &Placed<'_>, asked: &[usize], number: &mut usize) -> Vec<String> {
    let mut texts: Vec<Vec<usize>> = Vec::new();
    for &position in asked {
        match texts.last_mut() {
            Some(text)
                if text
                    .last()
                    .is_some_and(|&last| placed.joins(last, position)) =>
            {
                text.push(position);
            }
            _ => texts.push(vec![position]),
        }
    }
    let mut ids = Vec::with_capacity(asked.len());
    for text in texts {
        *number += 1;
        if text.len() == 1 {
            ids.push(number.to_string());
        } else {
            ids.extend((1..=text.len()).map(|line| format!("{number}.{line}")));
        }
    }
    ids
}

/// Where `source` at `key` means the same as the same text elsewhere.
fn place(scene: usize, kind: SceneKind, file: usize, key: &str, source: &str) -> Place {
    if is_name_entry(key, source)
        && let Some(sense) = quality::sense(key)
    {
        return Place::Name(sense);
    }
    if matches!(kind, SceneKind::World | SceneKind::Dialogue) {
        return Place::Scene(scene);
    }
    if clean_text(source).split(' ').count() >= PLAIN_WORDS {
        return Place::Anywhere;
    }
    let field = key.rsplit(['.', '/']).next().unwrap_or(key);
    let field = field.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '[' | ']'));
    Place::Field(file, kind, field.to_owned())
}

/// A label in front of a value with its unit, which says what the label
/// means: `Light: {{ARG}} kg` is no lamp.
static MEASURE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)^[^{}\d]{1,40}(?:\{\{ARG\d*\}\}|\d[\d.,]*)\ ?
        ((?:kg|g|t|lb|[ckm]?m|k?[Jj]|k?W|k?Pa|[mk]?V|N|A|[km]?Hz|[mM]?[lL]|mB|K|°[CF]|ms|s|sec|min|h|rpm|RPM|hp|FE|RF|EU)
        (?:/(?:t|s|h|min|tick))?)$",
    )
    .expect("measure pattern compiles")
});

/// The scene's note, and what a token of the row stands for where that can
/// be told: `{{VAR}}` is `{player}`.
pub(crate) fn note_of(note: &str, text: &ProtectedText) -> String {
    let mut note = note.to_owned();
    let mut told: Vec<&str> = Vec::new();
    for value in text.placeholders.iter().rev() {
        let stands_for = match value.kind {
            placeholder::Kind::Var => value.original.as_str(),
            placeholder::Kind::Arg if value.original.ends_with(['d', 'f']) => "a number",
            _ => continue,
        };
        if told.contains(&value.token.as_str()) {
            continue;
        }
        told.push(&value.token);
        if !note.is_empty() {
            note.push_str(", ");
        }
        note.push_str(&format!("{} is {stands_for}", value.token));
    }
    if let Some(label) = MEASURE_RE.captures(&text.protected) {
        if !note.is_empty() {
            note.push_str(", ");
        }
        note.push_str(&format!("a value in {}", &label[1]));
    }
    // The note ends at the bracket.
    note.replace(['[', ']', '\n'], " ")
}

/// A line beside the rows, as its reader sees it, cut to size.
pub(crate) fn cut(text: &str) -> String {
    let seen = placeholder::outline(text);
    match seen.char_indices().nth(SHOWN_CHARS) {
        Some((end, _)) => format!("{}…", &seen[..end]),
        None => seen,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_says_what_its_value_is_measured_in() {
        let note = |note: &str, text: &str| note_of(note, &placeholder::shield(text));
        assert_eq!(
            note("gui.light", "Light: %s kg"),
            "gui.light, a value in kg"
        );
        assert_eq!(note("", "Range: 12 m"), "a value in m");
        assert_eq!(note("gui.left", "Left: %s"), "gui.left");
        assert_eq!(note("", "Wait %d more"), "{{ARG}} is a number");
        assert_eq!(note("", "Hello {player}"), "{{VAR}} is {player}");
    }
}
