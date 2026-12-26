//! What a whole run takes, worked out before it starts: its calls, their
//! tokens, and with the models' prices and paces the money and the time, part
//! by part. Everything is counted from the rows a run would send and from
//! what a call of each part carries; the shares nobody can count beforehand
//! are what real runs came to.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::LangPair;
use moru_core::scene::Scene;
use moru_llm::catalog::TokenCost;
use serde::{Deserialize, Serialize};

use super::Role;
use crate::context::{self, QuestOrder};
use crate::finish::ReviewDepth;
use crate::finish::plan::{self, Line, Reading};
use crate::graph::is_name_entry;
use crate::job::{JobDir, JobError, JobOptions, source_digest};
use crate::lane::{LaneFile, Stage};
use crate::pictures::{PICTURES_ON_SHEET, SHEET_FROM};
use crate::previous::Previous;
use crate::review::Review;
use crate::sources::TmMemory;
use crate::terms::curate::{self, MAX_MARKED, ROWS_PER_TABLE};
use crate::terms::{CHUNK_SIZE, MAX_CANDIDATES};
use crate::texts::{self, Texts};

/// How thorough a run is: which kind of model does what, and how much of the
/// translation is read over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// The provider's fast model does it all, and only what a check flagged
    /// is read again.
    Quick,
    /// The fast model translates; the strong one settles the vocabulary and
    /// reads everything.
    #[default]
    Balanced,
    /// The strong model does it all.
    Best,
}

/// The two models a provider has for a preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    Fast,
    Strong,
}

impl Preset {
    pub const ALL: [Preset; 3] = [Preset::Quick, Preset::Balanced, Preset::Best];

    pub fn model(self, role: Role) -> Strength {
        match (self, role) {
            (Preset::Quick, _) | (Preset::Balanced, Role::Translate) => Strength::Fast,
            (Preset::Balanced | Preset::Best, _) => Strength::Strong,
        }
    }

    pub fn review(self) -> ReviewDepth {
        match self {
            Preset::Quick => ReviewDepth::Flagged,
            Preset::Balanced | Preset::Best => ReviewDepth::Full,
        }
    }
}

/// What one role's model charges and how it answers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    /// US dollars for a million tokens; nothing for a plan or a local model.
    pub rates: TokenCost,
    /// Tokens of thinking its reasoning level allows each call at most.
    pub thinking: u64,
}

/// One part of a run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Part {
    pub stage: Stage,
    pub role: Role,
    pub calls: usize,
    /// Prompt tokens, those a cache serves included.
    pub input: u64,
    pub output: u64,
    /// US dollars, as expected; `None` without a price.
    pub usd: Option<f64>,
}

/// What a run is expected to take, and the most it may.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Estimate {
    /// US dollars: expected, and the cap that covers it whatever goes wrong
    /// in the usual way. `None` when a model it needs has no price.
    pub usd: Option<(f64, f64)>,
    /// The same in minutes.
    pub minutes: (f64, f64),
    pub calls: usize,
    pub parts: Vec<Part>,
}

/// How much of a pack is left to do, counted without a model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Work {
    /// Pictures nobody looked at for words yet ([`crate::pictures::unread`]).
    pub pictures: usize,
    /// Rows the memory has the translation of.
    pub remembered: usize,
    /// Rows a translator gets, and their text in tokens.
    pub rows: usize,
    tokens: f64,
    batches: usize,
    /// Terms that would be settled before the first row.
    candidates: usize,
    /// The job has no brief yet.
    brief: bool,
    /// Rows a full review reads, in how many calls, and the source text those
    /// show in tokens.
    pub scenes: Reads,
    /// Things with a name of their own.
    names: usize,
    /// Tokens a translation takes for each of its source's.
    growth: f64,
}

/// What a review reads.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reads {
    pub rows: usize,
    calls: usize,
    tokens: f64,
}

/// Tokens of `text` as today's large models count them: about four English
/// letters in one, one and a third for a Korean syllable or a Japanese or
/// Chinese character.
fn tokens(text: &str) -> f64 {
    text.chars()
        .map(|c| match c {
            '\0'..='\x7f' => 0.27,
            '\u{1100}'..='\u{11ff}' | '\u{ac00}'..='\u{d7a3}' => 1.3,
            '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' => 1.2,
            _ => 0.6,
        })
        .sum()
}

/// Tokens a translation into `locale` takes for each of its source's.
fn growth(source: &str, target: &str) -> f64 {
    let weight = |locale: &str| match locale.split('_').next().unwrap_or(locale) {
        "ko" => 2.1,
        "ja" => 2.2,
        "zh" | "lzh" => 1.5,
        "en" => 1.0,
        "ru" | "uk" | "bg" | "el" | "ar" | "he" | "th" | "hi" => 1.9,
        _ => 1.35,
    };
    weight(target) / weight(source)
}

/// How a run finds a row; a text in several is what the last of them is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Found {
    /// Nobody works on it any more.
    Settled,
    /// It is translated, and a review may read it.
    Translated,
    /// A translator gets it, unless the memory has it.
    Open,
}

/// Who asks for the work, and what it can take from elsewhere.
struct Asking<'a> {
    pair: &'a LangPair,
    options: &'a JobOptions,
    memory: Option<&'a TmMemory>,
    /// Reviewers read everything once more.
    again: bool,
}

impl Work {
    /// The work `files` are for a new job, without the rows
    /// `kept(file, key, source)` that an earlier version's translation has
    /// and what `memory` answers. `scenes` are a map's own.
    pub fn of(
        files: &[LaneFile],
        scenes: &[Scene],
        pair: &LangPair,
        memory: Option<&TmMemory>,
        kept: impl Fn(&str, &str, &str) -> bool,
    ) -> Work {
        let asking = Asking {
            pair,
            options: &JobOptions::default(),
            memory,
            again: false,
        };
        let found = |file: &str, key: &str, source: &str| match kept(file, key, source) {
            true => Found::Settled,
            false => Found::Open,
        };
        let order = QuestOrder::default();
        Self::counted(files, (scenes, &order), &asking, found, |_, _, _| false)
    }

    /// The work left in a job: what its earlier runs, an earlier version's
    /// translation, a person and `memory` settled needs no translator, and
    /// what reviewers read needs no reading, unless they read it all `again`.
    pub fn left(
        job: &JobDir,
        files: &[LaneFile],
        scenes: &[Scene],
        memory: Option<&TmMemory>,
        again: bool,
    ) -> Result<Work, JobError> {
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let state = job.checkpoint.load().unwrap_or_default();
        let previous = Previous::load(&job.dir)?;
        let held = Review::new(job).held().unwrap_or_default();
        let finished = crate::result::settled(job, files)?.is_some();
        let pass = state.pass.as_ref().filter(|_| !again);
        let order = QuestOrder::read(Path::new(&job.record.modpack), files);
        let asking = Asking {
            pair: &pair,
            options: &job.record.options,
            memory,
            again,
        };
        let mut work = Self::counted(
            files,
            (scenes, &order),
            &asking,
            |file, key, source| {
                let kept = previous
                    .as_ref()
                    .is_some_and(|previous| previous.get(file, key, source).is_some());
                if kept && !again {
                    Found::Settled
                } else if finished
                    || kept
                    || held.contains(file, key, source)
                    || state.matches(file, key, &source_digest(source)).is_some()
                {
                    Found::Translated
                } else {
                    Found::Open
                }
            },
            // Once a review is through with the job, only new rows are left.
            |file, key, new| {
                pass.is_some_and(|pass| pass.knows(file, key) || !(new || pass.goes_on()))
            },
        );
        if job.dir.join("glossary.json").exists() {
            work.candidates = 0;
        }
        work.brief = crate::brief::Brief::load(job).ok().flatten().is_none();
        Ok(work)
    }

    fn counted(
        files: &[LaneFile],
        (scenes, order): (&[Scene], &QuestOrder),
        asking: &Asking<'_>,
        found: impl Fn(&str, &str, &str) -> Found,
        read: impl Fn(&str, &str, bool) -> bool,
    ) -> Work {
        let Asking { pair, options, .. } = *asking;
        let growth = growth(&pair.source, &pair.target);
        let texts = Texts::of(files, &pair.target, |_, _, _| false);
        let files = &*texts.files;
        let mut work = Work {
            brief: true,
            growth,
            ..Work::default()
        };
        // What a review may read, and what of it no review can have seen.
        let mut open: HashSet<(&str, &str)> = HashSet::new();
        let mut new: HashSet<(&str, &str)> = HashSet::new();
        let mut unsettled: Vec<(&str, &str)> = Vec::new();
        let mut pending: HashSet<(&str, &str)> = HashSet::new();
        for file in files {
            for row in texts.rows_of(file) {
                let (key, source) = (row.key, row.source);
                let existing = file.existing.get(key).map(String::as_str);
                if classify_entry(&pair.target, key, source, existing) != EntryAction::Translate {
                    continue;
                }
                work.names += usize::from(is_name_entry(key, source));
                let lines = row.rows().map(|(key, text)| found(row.file, key, text));
                let mut state = lines.max().unwrap_or(Found::Open);
                if state == Found::Open
                    && let Some(read) = asking.answered(key, source)
                {
                    state = match read && !asking.again {
                        true => Found::Settled,
                        false => Found::Translated,
                    };
                    new.insert((&file.path, key));
                    work.remembered += row.count();
                }
                if state != Found::Settled {
                    open.insert((&file.path, key));
                }
                if state == Found::Open {
                    work.rows += row.count();
                    unsettled.push((key, source));
                    new.insert((&file.path, key));
                    pending.insert((&file.path, key));
                }
            }
        }
        work.candidates = curate::candidates(&pair.source, unsettled, &[], true, || false)
            .map_or(0, |mined| mined.len().min(MAX_CANDIDATES));
        let sources: HashMap<&str, &LaneFile> = files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        let scenes = context::scenes(files, scenes, order);
        work.batch(&scenes, &sources, &pending, options);
        let lines = scenes.iter().map(|scene| {
            let rows: Vec<(&str, &str, &str)> = scene
                .rows
                .iter()
                .filter_map(|row| {
                    let source = sources.get(row.file.as_str())?.source.get(&row.key)?;
                    Some((row.file.as_str(), row.key.as_str(), source.as_str()))
                })
                .collect();
            let asked = |(file, key, _): (&str, &str, &str)| {
                open.contains(&(file, key)) && !read(file, key, new.contains(&(file, key)))
            };
            let sentences = rows
                .iter()
                .any(|row| asked(*row) && !is_name_entry(row.1, row.2));
            rows.into_iter()
                .map(|row| Line {
                    bytes: (row.2.len() as f64 * (1.0 + growth)) as usize,
                    read: if sentences && asked(row) {
                        Reading::Scene
                    } else {
                        Reading::Shown
                    },
                })
                .collect::<Vec<Line>>()
        });
        let calls = plan::calls(lines);
        work.scenes.calls = calls.len();
        for part in calls.iter().flatten() {
            for &(at, asked) in &part.rows {
                let row = scenes[part.scene].rows.get(at);
                if let Some(row) = row.filter(|_| asked) {
                    let lines = texts::keys(texts.lines(&row.file), &row.key);
                    work.scenes.rows += lines.len().max(1);
                }
                let source = row.and_then(|row| {
                    sources
                        .get(row.file.as_str())
                        .and_then(|file| file.source.get(&row.key))
                });
                work.scenes.tokens += source.map_or(0.0, |source| tokens(source));
            }
        }
        work
    }
}

impl Asking<'_> {
    /// Whether the memory has the row `source` of `key`, and then whether a
    /// reviewer has read that.
    fn answered(&self, key: &str, source: &str) -> Option<bool> {
        let memory = self.memory?;
        let text = memory.answer(self.pair, key, source).ok()??;
        Some(memory.is_reviewed(self.pair, source, &text))
    }
}

impl Work {
    /// With the rows its pictures may be expected to have.
    fn with_drawn(&self) -> Work {
        let rows = (looked_at(self.pictures) * DRAWN_ROWS) as usize;
        let tokens = rows as f64 * DRAWN_TOKENS;
        let calls = rows.div_ceil(crate::context::MAX_ROWS);
        let mut work = self.clone();
        work.rows += rows;
        work.tokens += tokens;
        work.batches += calls;
        work.scenes.rows += rows;
        work.scenes.calls += calls;
        work.scenes.tokens += tokens;
        work
    }
}

impl Work {
    /// Count the translators' calls: whole scenes in reading order as long as
    /// they fit, each text once, and the names other rows mention before the
    /// rest.
    fn batch(
        &mut self,
        scenes: &[Scene],
        sources: &HashMap<&str, &LaneFile>,
        pending: &HashSet<(&str, &str)>,
        options: &JobOptions,
    ) {
        let (most, chars) = (options.batch_size.max(1), options.max_batch_chars.max(1));
        let mut said: HashSet<&str> = HashSet::new();
        let (mut calls, mut open) = (0, (0, 0));
        for scene in scenes {
            let mut rows = (0, 0);
            for row in &scene.rows {
                let Some(text) = sources
                    .get(row.file.as_str())
                    .and_then(|file| file.source.get(&row.key))
                    .filter(|_| pending.contains(&(row.file.as_str(), row.key.as_str())))
                    .filter(|text| said.insert(text))
                else {
                    continue;
                };
                rows = (rows.0 + 1, rows.1 + text.chars().count());
                self.tokens += tokens(text);
            }
            if open.0 > 0 && (open.0 + rows.0 > most || open.1 + rows.1 > chars) {
                calls += 1;
                open = (0, 0);
            }
            // A scene too long for one call goes out in several.
            open = (open.0 + rows.0, open.1 + rows.1);
            while open.0 > most || open.1 > chars {
                calls += 1;
                open = (open.0.saturating_sub(most), open.1.saturating_sub(chars));
            }
        }
        calls += usize::from(open.0 > 0);
        // A curation settles most of the names other rows mention before.
        let apart = match options.curate_terms {
            true => 0.0,
            false => self.names as f64 * MENTIONED / most as f64,
        };
        self.batches = calls + apart.ceil() as usize;
    }
}

/// Names that other rows mention, which go out in calls of their own.
const MENTIONED: f64 = 0.4;
/// Of many pictures, the ones that turn out to have words.
const WITH_WORDS: f64 = 0.3;
/// Rows in a picture with words, and the tokens of one.
const DRAWN_ROWS: f64 = 4.0;
const DRAWN_TOKENS: f64 = 9.0;
/// A picture as the models count it with the instructions, and what comes
/// back about it.
const PICTURE_PROMPT: f64 = 2_300.0;
const PICTURE_ANSWER: f64 = 500.0;
/// The same for its words cut out, and for the look at it with their
/// translation in it.
const CUTOUTS_ANSWER: f64 = 120.0;
const PROOF_ANSWER: f64 = 150.0;

/// Pictures that are looked at one by one.
fn looked_at(pictures: usize) -> f64 {
    match pictures > SHEET_FROM {
        true => (pictures as f64 * WITH_WORDS).ceil(),
        false => pictures as f64,
    }
}

// Counted on whole runs of a quest pack and a map with today's models.
/// What a call of each part carries beside its rows, in tokens: its
/// instructions with the brief.
const TRANSLATE_PROMPT: f64 = 2_700.0;
const TERMS_PROMPT: f64 = 1_600.0;
const REVIEW_PROMPT: f64 = 2_400.0;
/// The brief: its instructions and at most this much of the pack in, a page
/// out.
const BRIEF_PROMPT: f64 = 900.0;
const BRIEF_SAMPLE: f64 = 4_500.0;
const BRIEF: f64 = 1_300.0;
/// One candidate of a curation with its samples, and its name with why.
const CANDIDATE: f64 = 95.0;
const TERM_ANSWER: f64 = 36.0;
/// A settled name in the table that is read over, and what comes back of it:
/// what it says, some thought, and for a few in a hundred another name.
const READ_OVER: f64 = 80.0;
const RENAMED: f64 = 60.0;
/// Names that are asked about once more, side by side, in a hundred.
const MARKED: f64 = 0.05;
/// Some models count English far denser than others.
const DENSE: f64 = 1.35;
/// What one row takes beside its text: in an answer, and with the names it
/// mentions and the lines around it for a translator and for a reviewer.
const ROW: f64 = 8.0;
const ASKED: f64 = 80.0;
const READ: f64 = 50.0;
/// What a reviewer thinks in a call when nothing is known of its model.
const PONDERED: f64 = 2_300.0;
/// Rows a check flags after translating, and rows a full review corrects.
const FLAGGED: f64 = 0.06;
const CORRECTED: f64 = 0.12;
/// What comes with a correction: the wrong words and the reason.
const REASON: f64 = 90.0;
/// Rows that are translated again.
const REDONE: f64 = 0.015;
/// Names in a hundred that reviewers or rows call differently.
const DISPUTED: f64 = 0.02;
/// Rows a call of flagged rows, or of a round of redoing, takes.
const LOOSE_ROWS: f64 = 12.0;
/// Of the thinking a level allows, what a call uses.
const THOUGHT: f64 = 0.35;
/// Repairs, second tries and calls that go out half full so that names come
/// first, over the full ones.
const REPAIRS: f64 = 1.15;
/// How much dearer than expected a run may turn out before its cap ends it.
const AT_MOST: f64 = 2.0;

/// Seconds until a call begins to answer, and tokens a second from there.
const LATENCY: f64 = 2.0;
const PACE: f64 = 120.0;
/// How much longer a run may take under a provider's rate limit.
const SLOWEST: f64 = 3.0;

/// What a job with `options` takes for `work`, its models priced by `price`.
/// A part whose model has no price leaves the whole without one.
pub fn estimate(
    work: &Work,
    options: &JobOptions,
    price: impl Fn(Role) -> Option<Price>,
) -> Estimate {
    let mut parts = Vec::new();
    let mut add = |stage, role, calls: f64, input: f64, output: f64| {
        // A small pack may well do without a call that a large one makes.
        let calls = if calls < 1.0 {
            calls.round()
        } else {
            calls.ceil()
        };
        if calls > 0.0 {
            parts.push((stage, role, calls, input, output));
        }
    };
    if work.pictures > 0 {
        let sheets = match work.pictures > SHEET_FROM {
            true => work.pictures.div_ceil(PICTURES_ON_SHEET) as f64,
            false => 0.0,
        };
        let looked = looked_at(work.pictures);
        add(
            Stage::Pictures,
            Role::Pictures,
            sheets + looked * 3.0,
            (sheets + looked * 3.0) * PICTURE_PROMPT,
            looked * (PICTURE_ANSWER + CUTOUTS_ANSWER + PROOF_ANSWER) + sheets * ROW,
        );
    }
    let work = &work.with_drawn();
    let reviews = !options.review.is_off();
    if work.brief && (work.rows > 0 || reviews && work.scenes.rows > 0) {
        let sample = (work.tokens.max(work.scenes.tokens) * DENSE).min(BRIEF_SAMPLE);
        add(Stage::Brief, Role::Terms, 1.0, BRIEF_PROMPT + sample, BRIEF);
    }
    if options.curate_terms && work.candidates > 0 {
        let candidates = work.candidates as f64;
        let marked = (candidates * MARKED).floor().min(MAX_MARKED as f64);
        // The quick preset does without a second look.
        let looked = match options.review {
            ReviewDepth::Flagged => 0.0,
            ReviewDepth::Off | ReviewDepth::Full => 1.0,
        };
        let marked = marked * looked;
        let calls = (candidates / CHUNK_SIZE as f64).ceil()
            + (candidates / ROWS_PER_TABLE as f64).ceil() * looked
            + marked.min(1.0);
        add(
            Stage::Terms,
            Role::Terms,
            calls,
            calls * TERMS_PROMPT
                + candidates * (CANDIDATE + READ_OVER * looked)
                + marked * CANDIDATE,
            candidates * (TERM_ANSWER + RENAMED * looked) + marked * TERM_ANSWER,
        );
    }
    if work.rows > 0 {
        let (calls, rows) = (work.batches as f64, work.rows as f64);
        let input = calls * TRANSLATE_PROMPT + work.tokens * DENSE + rows * ASKED;
        let output = work.tokens * work.growth + rows * ROW;
        add(
            Stage::Translate,
            Role::Translate,
            (calls * REPAIRS).round().max(1.0),
            input * REPAIRS,
            output * REPAIRS,
        );
    }
    let read = work.scenes;
    // Rows a review only flags come from all of them.
    let (rows, average) = match read.rows {
        0 => (0.0, 0.0),
        rows => (rows as f64, read.tokens / rows as f64),
    };
    let answered = average * work.growth + ROW + REASON;
    let shown = average * (DENSE + work.growth) + READ;
    match options.review {
        ReviewDepth::Off => {}
        ReviewDepth::Flagged => {
            let flagged = rows * FLAGGED;
            let calls = (flagged / LOOSE_ROWS).ceil();
            // Each with a few lines around it.
            let input = calls * REVIEW_PROMPT + flagged * 4.0 * shown;
            add(
                Stage::Review,
                Role::Review,
                calls,
                input,
                flagged * answered,
            );
        }
        ReviewDepth::Full => {
            let calls = read.calls as f64;
            let input = calls * REVIEW_PROMPT + rows * shown;
            let output = calls * 2.0 * ROW + rows * CORRECTED * answered;
            add(Stage::Review, Role::Review, calls, input, output);
        }
    }
    if reviews && rows > 0.0 {
        let disputed = work.names as f64 * DISPUTED;
        let calls = (disputed / 40.0).ceil().min(disputed);
        add(
            Stage::Review,
            Role::Merge,
            calls,
            calls * REVIEW_PROMPT + disputed * 150.0,
            disputed * 20.0,
        );
        let redone = rows * REDONE;
        let calls = (redone / LOOSE_ROWS).ceil().min(redone);
        add(
            Stage::Redo,
            Role::Review,
            calls,
            calls * REVIEW_PROMPT + redone * 4.0 * shown,
            redone * answered,
        );
    }

    let at_once = options.max_concurrent.max(1) as f64;
    let mut usd = Some((0.0, 0.0));
    let mut seconds = 0.0;
    let mut total = 0;
    let parts = parts
        .into_iter()
        .map(|(stage, role, calls, input, output)| {
            let price = price(role);
            let thinking = calls * price.map_or(0.0, |price| price.thinking as f64);
            let thought = match (role, price) {
                (Role::Review, None) => calls * PONDERED,
                _ => thinking * THOUGHT,
            };
            let expected = output + thought;
            let cost = |output: f64| {
                let rates = price?.rates;
                Some((input * rates.input + output * rates.output) / 1_000_000.0)
            };
            usd = usd.zip(cost(expected).zip(cost(output + thinking))).map(
                |((some, most), (more, fullest))| (some + more, most + fullest.max(more * AT_MOST)),
            );
            // Names go before the lines that use them, and are given before
            // they are read over.
            let rounds: f64 = match stage {
                Stage::Translate | Stage::Terms => 2.0,
                _ => 1.0,
            };
            let each = LATENCY + expected / calls / PACE;
            seconds += (calls / at_once).ceil().max(rounds.min(calls)) * each;
            total += calls as usize;
            Part {
                stage,
                role,
                calls: calls as usize,
                input: input as u64,
                output: expected as u64,
                usd: cost(expected),
            }
        })
        .collect();
    Estimate {
        usd,
        minutes: (seconds / 60.0, seconds * SLOWEST / 60.0),
        calls: total,
        parts,
    }
}

impl Role {
    /// The largest prompt a call of this role makes, in tokens: what the
    /// next call of a run may hold back of its cap.
    pub fn largest_prompt(self) -> u64 {
        match self {
            // A full batch of 8,000 characters at up to a token each, with
            // its glossary.
            Role::Translate | Role::Pictures => 16_000,
            Role::Terms => 20_000,
            Role::Review | Role::Merge => 24_000,
        }
    }
}
