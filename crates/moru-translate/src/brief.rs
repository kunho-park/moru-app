//! What everyone who works on a job agrees on before the first row: what the
//! pack or map is about and who speaks how. The lead model writes it once
//! from a sample, and every translator and reviewer gets the same one.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;

use moru_core::entry::{EntryAction, classify_entry};
use moru_core::placeholder;
use moru_core::scene::{SAID_BY, Scene, SceneKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::budget::Role;
use crate::caller::Caller;
use crate::job::{JobControl, JobDir, JobError, Pause};
use crate::lane::{
    EventSink, LaneEvent, LaneFile, RequestSample, Stage, TransportPolicy, WorkerFailure,
    WorkerStage, WorkerStatus,
};
use crate::model::TranslationModel;
use crate::prompt::{self, ParseError};
use crate::run::PackFacts;

const BRIEF_FILE: &str = "brief.json";

/// Fewer rows than this explain each other.
const MIN_ROWS: usize = 20;
const SAMPLE_CHARS: usize = 14_000;
const ROW_CHARS: usize = 300;
const ROWS_PER_SCENE: usize = 8;
const MAX_ABOUT_CHARS: usize = 700;
const MAX_LINE_CHARS: usize = 200;
const MAX_VOICES: usize = 14;
const MAX_RULES: usize = 4;
const TRIES: usize = 2;

/// How someone, or a kind of text, sounds in the target language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    /// For the models: in English, or as the lines call a speaker.
    pub who: String,
    pub how: String,
    /// `who` for the person, in the target language; like `tone`, empty when
    /// nobody said.
    #[serde(default)]
    pub name: String,
    /// `how` for the person, in a few words of the target language.
    #[serde(default)]
    pub tone: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    /// The setting and the story, in a few sentences.
    pub about: String,
    #[serde(default)]
    pub voices: Vec<Voice>,
    /// What holds everywhere, such as how chapter titles are written.
    #[serde(default)]
    pub rules: Vec<String>,
    /// What the pack is, for the person: a sentence in the target language,
    /// empty when nobody wrote one.
    #[serde(default)]
    pub told: String,
}

/// What writing a brief uses besides the job.
pub struct BriefRun<'a> {
    pub files: &'a [LaneFile],
    pub scenes: &'a [Scene],
    /// What the pack says about itself.
    pub pack: Option<&'a PackFacts>,
    /// The lead model.
    pub model: &'a dyn TranslationModel,
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    pub transport: &'a TransportPolicy,
}

impl Brief {
    /// The job's own; `None` before one is written.
    pub fn load(job: &JobDir) -> Result<Option<Brief>, JobError> {
        let path = job.dir.join(BRIEF_FILE);
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(JobError::Io(path, error)),
        };
        serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| JobError::Corrupt(path, error.to_string()))
    }

    pub fn save(&self, job: &JobDir) -> Result<(), JobError> {
        let path = job.dir.join(BRIEF_FILE);
        let text = serde_json::to_vec_pretty(self).expect("a brief serializes");
        crate::job::write_atomic(&path, &text).map_err(|error| JobError::Io(path, error))
    }

    /// The brief as a prompt has it; empty when it says nothing.
    pub fn text(&self) -> String {
        let voices = self
            .voices
            .iter()
            .map(|voice| format!("- {}: {}", voice.who, voice.how));
        let rules = self.rules.iter().map(|rule| format!("- {rule}"));
        std::iter::once(self.about.clone())
            .chain(voices)
            .chain(rules)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// What a model answered, held to a size every prompt can carry.
    fn read(answer: &str) -> Result<Brief, ParseError> {
        let object = prompt::parse_object(answer)?;
        let line = |value: &Value, most: usize| -> Option<String> {
            let line = clean_line(value.as_str()?, most);
            (!line.is_empty()).then_some(line)
        };
        let items = |name: &str| {
            object
                .get(name)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        };
        let brief = Brief {
            about: object
                .get("about")
                .and_then(|about| line(about, MAX_ABOUT_CHARS))
                .unwrap_or_default(),
            voices: items("voices")
                .filter_map(|voice| {
                    let said = |name: &str, most| line(voice.get(name)?, most);
                    Some(Voice {
                        who: said("who", 80)?,
                        how: match (said("level", 80), said("how", MAX_LINE_CHARS)) {
                            (Some(level), Some(how)) => format!("{level}. {how}"),
                            (level, how) => level.or(how)?,
                        },
                        name: said("name", 80).unwrap_or_default(),
                        tone: said("tone", 80).unwrap_or_default(),
                    })
                })
                .take(MAX_VOICES)
                .collect(),
            rules: items("rules")
                .filter_map(|rule| line(rule, MAX_LINE_CHARS))
                .take(MAX_RULES)
                .collect(),
            told: object
                .get("told")
                .and_then(|told| line(told, MAX_LINE_CHARS))
                .unwrap_or_default(),
        };
        if brief.text().is_empty() {
            return Err(ParseError {
                message: "the answer has no brief".to_owned(),
            });
        }
        Ok(brief)
    }
}

/// One line of at most `most` characters, cut behind a word.
fn clean_line(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(most) {
        Some((end, _)) => {
            let cut = line[..end]
                .rsplit_once(' ')
                .map_or(&line[..end], |(cut, _)| cut);
            format!("{cut}…")
        }
        None => line,
    }
}

/// Reads a sample of the job's rows, has the lead model write the brief and
/// keeps it with the job, so a resumed run and a reviewer have the same one.
/// `None` when there is little to know, the model gave none, or the person
/// stopped it: translating goes on without. `Err` when the provider or the
/// budget ended the run.
pub async fn write(job: &JobDir, run: BriefRun<'_>) -> Result<Option<Brief>, Pause> {
    let record = &job.record;
    let Some(sample) = sample(&run, &record.target) else {
        return Ok(None);
    };
    (run.events)(&LaneEvent::Stage {
        stage: Stage::Brief,
        done: 0,
        total: 1,
    });
    let style = prompt::style_directives(
        &record.target,
        record.options.speech_level,
        record.options.term_style,
    );
    let messages = prompt::brief(&record.source, &record.target, &style, &sample.text);
    let caller = Caller::new(
        job,
        run.model,
        Role::Terms,
        run.control,
        run.events,
        run.transport,
        1,
    );
    // No other call runs beside it, so its number needs only to differ.
    let started = LaneEvent::BatchStarted {
        request_id: 0,
        file: String::new(),
        key: String::new(),
        entries: sample.rows,
        stage: WorkerStage::Brief,
        samples: sample.first,
    };
    (run.events)(&started);
    let mut brief = None;
    for _ in 0..TRIES {
        match caller.ask(&messages).await {
            Some(Ok(answer)) => {
                brief = Brief::read(&answer).ok();
                if brief.is_some() {
                    break;
                }
            }
            Some(Err(_)) => {}
            None => break,
        }
    }
    let status = match &brief {
        Some(_) => WorkerStatus::Success,
        None if run.control.is_stopping() => WorkerStatus::Cancelled,
        None => WorkerStatus::Error,
    };
    (run.events)(&LaneEvent::BatchFinished {
        request_id: 0,
        status,
        reason: (status == WorkerStatus::Error).then_some(WorkerFailure::Output),
        samples: Vec::new(),
    });
    if let Some(pause) = caller.pause() {
        return Err(pause);
    }
    let Some(brief) = brief else {
        return Ok(None);
    };
    if let Err(error) = brief.save(job) {
        moru_core::warn!("keeping the brief: {error}");
    }
    (run.events)(&LaneEvent::Stage {
        stage: Stage::Brief,
        done: 1,
        total: 1,
    });
    Ok(Some(brief))
}

struct Sample {
    text: String,
    rows: usize,
    first: Vec<RequestSample>,
}

/// How much of a sample each kind of scene gets: who speaks and what
/// happens is in the first ones, and names tell nothing.
fn share(kind: SceneKind) -> usize {
    match kind {
        SceneKind::Dialogue | SceneKind::World => 6,
        SceneKind::Quest => 5,
        SceneKind::Book => 4,
        SceneKind::Advancement | SceneKind::Tooltip => 2,
        SceneKind::Interface => 1,
        SceneKind::Names => 0,
    }
}

/// Scenes from all over the job, more of those that tell more. `None` when
/// the job has too few rows for it to matter.
fn sample(run: &BriefRun<'_>, target: &str) -> Option<Sample> {
    let files: HashMap<&str, &LaneFile> = run
        .files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let row = |file: &str, key: &str| -> Option<String> {
        let file = files.get(file)?;
        let text = file.source.get(key)?;
        let existing = file.existing.get(key).map(String::as_str);
        (classify_entry(target, key, text, existing) == EntryAction::Translate)
            .then(|| clean_line(&placeholder::outline(text), ROW_CHARS))
    };
    let mut kinds: Vec<(SceneKind, Vec<&Scene>)> = Vec::new();
    let mut rows = 0;
    for scene in run.scenes {
        let pending = scene
            .rows
            .iter()
            .filter(|at| row(&at.file, &at.key).is_some())
            .count();
        rows += pending;
        if pending == 0 || share(scene.kind) == 0 {
            continue;
        }
        match kinds.iter_mut().find(|(kind, _)| *kind == scene.kind) {
            Some((_, scenes)) => scenes.push(scene),
            None => kinds.push((scene.kind, vec![scene])),
        }
    }
    if rows < MIN_ROWS || kinds.is_empty() {
        return None;
    }
    let mut text = String::new();
    if let Some(pack) = run.pack {
        text.push_str(&facts(pack));
    }
    kinds.sort_by_key(|(kind, _)| std::cmp::Reverse(share(*kind)));
    let shares: usize = kinds.iter().map(|(kind, _)| share(*kind)).sum();
    let mut first = Vec::new();
    for (kind, scenes) in kinds {
        let most = SAMPLE_CHARS * share(kind) / shares;
        // Everybody who talks, and the rest evenly over the job, not only its
        // beginning.
        let heard = speakers(&scenes);
        let wanted = (most / 900).clamp(1, scenes.len());
        let spread = (0..wanted).map(|at| (scenes[at * scenes.len() / wanted], ROWS_PER_SCENE * 2));
        let mut used = 0;
        let mut shown: HashSet<&str> = HashSet::new();
        for (scene, rows) in heard.into_iter().map(|scene| (scene, 2)).chain(spread) {
            if used >= most {
                break;
            }
            if !shown.insert(&scene.id) {
                continue;
            }
            let mut part = format!("## {}\n", scene.about);
            for (index, at) in scene.rows.iter().enumerate().take(rows) {
                let Some(line) = row(&at.file, &at.key) else {
                    continue;
                };
                if first.len() < 3 {
                    first.push(RequestSample {
                        key: at.key.clone(),
                        source: line.clone(),
                    });
                }
                match scene.notes.get(index).filter(|note| !note.is_empty()) {
                    Some(note) => part.push_str(&format!("[{note}] {line}\n")),
                    None => part.push_str(&format!("{line}\n")),
                }
                if part.len() > most.max(1200) {
                    break;
                }
            }
            used += part.len();
            text.push_str(&part);
            text.push('\n');
        }
    }
    Some(Sample { text, rows, first })
}

/// The first scene of everyone who has lines of their own in `scenes`.
fn speakers<'s>(scenes: &[&'s Scene]) -> Vec<&'s Scene> {
    let mut seen = HashSet::new();
    let first = scenes.iter().copied().filter(|scene| {
        let who = scene
            .notes
            .first()
            .and_then(|note| note.strip_prefix(SAID_BY));
        who.is_some_and(|who| seen.insert(who.split([',', ';']).next()))
    });
    first.collect()
}

/// What the pack says about itself, in a few lines.
fn facts(pack: &PackFacts) -> String {
    let mut text = format!("# {}\n", clean_line(&pack.name, 120));
    if let Some(summary) = &pack.summary {
        text.push_str(&format!("{}\n", clean_line(summary, 600)));
    }
    if !pack.mods.is_empty() {
        let mods = pack.mods.iter().map(|name| clean_line(name, 60));
        let mods = mods.take(60).collect::<Vec<_>>().join(", ");
        text.push_str(&format!("Mods: {mods}\n"));
    }
    text.push('\n');
    text
}

#[cfg(test)]
mod tests;
