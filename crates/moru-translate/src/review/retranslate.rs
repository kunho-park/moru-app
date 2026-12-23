use std::collections::HashMap;
use std::path::Path;

use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::LangPair;
use moru_core::glossary::store::RunGlossary;
use moru_core::handlers::{Handler, handler_for};
use moru_core::lines;
use moru_core::output::RowRule;
use moru_core::scene::Scene;
use moru_llm::{AssistantMessage, StopReason};

use crate::answer::{self, Subject};
use crate::brief::Brief;
use crate::context::{self, QuestOrder};
use crate::job::{JobControl, JobRecord, PauseReason};
use crate::lane::{LaneFile, TransportPolicy, cut, note_of};
use crate::limiter::AdaptiveLimiter;
use crate::model::{BoxFuture, TranslationModel};
use crate::prompt::{self, Ask, Line, Passage, Prompts, Row, Tier, style_directives};
use crate::rules::LabelRules;
use crate::terms::Ledger;
use crate::terms::ledger::LedgerView;
use crate::texts::{self, Lines};
use crate::throttle;
use crate::translator::{CallError, Pace, Translator, Verdict};

use super::storage::{BaseFiles, BaseRow, Snapshot};
use super::{
    PreviewChange, RetranslateFailure, ReviewError, ReviewPreview, RowId, change, matching_row,
};

/// Rows beside one asked for that show how the scene reads now.
const NEIGHBOURS: usize = 3;

/// A file of the result with every text as one row.
type Joined = (LaneFile, Lines);

/// What a retranslation sends, for its approval: the rows with text to
/// translate, the model calls they pack into, file by file, and the bytes
/// of their sources as the calls have them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RetranslateCalls {
    pub rows: usize,
    pub batches: usize,
    pub bytes: usize,
}

/// [`RetranslateCalls`] for `selected`, packed as [`preview`] packs them.
pub(super) fn calls(
    snapshot: &Snapshot,
    selected: &[RowId],
) -> Result<RetranslateCalls, ReviewError> {
    let record = &snapshot.record;
    let files = joined(&snapshot.files, selected)?;
    let candidates = selection(&record.target, &snapshot.files, &files, selected);
    let mut calls = RetranslateCalls::default();
    for rows in candidates.rows.values() {
        calls.rows += rows.values().map(|row| row.row.count()).sum::<usize>();
        calls.bytes += rows
            .values()
            .map(|row| row.text.protected.len())
            .sum::<usize>();
        calls.batches += packed(record, rows.values()).len();
    }
    Ok(calls)
}

/// The files of `selected` as their translators see them.
fn joined<'a>(
    files: &BaseFiles,
    selected: &'a [RowId],
) -> Result<HashMap<&'a str, Joined>, ReviewError> {
    let mut found = HashMap::new();
    for id in selected {
        matching_row(files, id)?;
        found
            .entry(id.file.as_str())
            .or_insert_with(|| joined_file(&id.file, &files[&id.file]));
    }
    Ok(found)
}

fn joined_file(file: &str, rows: &IndexMap<String, BaseRow>) -> Joined {
    let mut source = Entries::with_capacity(rows.len());
    let mut lines = Lines::new();
    for (key, row) in rows {
        let text = match row.text.as_deref() {
            None => row.source.clone(),
            Some(text) if text.lines[0] == *key => {
                lines.insert(key.clone(), text.lines.clone());
                lines::joined(text.lines.iter().map(|key| rows[key].source.as_str()))
            }
            Some(_) => continue,
        };
        source.insert(key.clone(), text);
    }
    let handler = handler_for(file).unwrap_or(Handler::Language);
    let file = LaneFile {
        path: file.to_owned(),
        handler: handler.name().to_owned(),
        namespace: String::new(),
        source,
        existing: Entries::new(),
    };
    (file, lines)
}

/// What of a selection there is to send.
struct Selection<'a> {
    /// By file and key; a text of several rows whole, whichever of its lines
    /// was selected.
    rows: IndexMap<&'a str, IndexMap<&'a str, Subject<'a>>>,
    /// Rows whose source has no text to translate.
    literal: Vec<&'a RowId>,
}

/// `files` holds the file of every row in `selected`.
fn selection<'a>(
    target: &str,
    base: &'a BaseFiles,
    files: &'a HashMap<&'a str, Joined>,
    selected: &'a [RowId],
) -> Selection<'a> {
    let mut found = Selection {
        rows: IndexMap::new(),
        literal: Vec::new(),
    };
    for id in selected {
        let line = &base[&id.file][&id.key];
        let (file, lines) = &files[id.file.as_str()];
        let key = line.text.as_deref().map_or(&id.key, |text| &text.lines[0]);
        let source = &file.source[key];
        if classify_entry(target, key, source, None) != EntryAction::Translate {
            found.literal.push(id);
            continue;
        }
        let rows = found.rows.entry(&id.file).or_default();
        rows.entry(key).or_insert_with(|| {
            Subject::new(texts::Row {
                file: &id.file,
                rule: line.rule,
                key,
                source,
                lines: texts::keys(Some(lines), key),
            })
        });
    }
    found
}

/// Rows of one file in calls of the job's size.
fn packed<'r, 'a>(
    record: &JobRecord,
    rows: impl IntoIterator<Item = &'r Subject<'a>>,
) -> Vec<Vec<&'r Subject<'a>>> {
    let options = &record.options;
    let mut calls: Vec<Vec<&Subject<'a>>> = Vec::new();
    let mut chars = 0;
    for row in rows {
        let length = row.text.protected.chars().count();
        match calls.last_mut() {
            Some(call)
                if call.len() < options.batch_size.max(1)
                    && chars + length <= options.max_batch_chars =>
            {
                call.push(row);
                chars += length;
            }
            _ => {
                calls.push(vec![row]);
                chars = length;
            }
        }
    }
    calls
}

/// The call for `rows`, numbered from one, each scene with what stands next
/// to them now.
fn ask<'r, 'a>(
    pair: &LangPair,
    scenes: &[Scene],
    rows: &[&'r Subject<'a>],
    current: &dyn Fn(&str) -> Option<(String, String)>,
) -> (Ask, IndexMap<String, &'r Subject<'a>>) {
    let wanted: HashMap<&str, &Subject<'a>> = rows.iter().map(|row| (row.row.key, *row)).collect();
    let mut asked = IndexMap::new();
    let mut passages = Vec::new();
    for scene in scenes {
        let positions: Vec<usize> = (0..scene.rows.len())
            .filter(|&at| wanted.contains_key(scene.rows[at].key.as_str()))
            .collect();
        if positions.is_empty() {
            continue;
        }
        let mut lines = Vec::new();
        for (at, place) in scene.rows.iter().enumerate() {
            if let Some(&row) = wanted.get(place.key.as_str()) {
                let id = (asked.len() + 1).to_string();
                lines.push(Line::Row(Row {
                    id: id.clone(),
                    key: place.key.clone(),
                    note: note_of(
                        pair,
                        scene.notes.get(at).map_or("", String::as_str),
                        &row.text,
                    ),
                    text: row.text.protected.trim().to_owned(),
                }));
                asked.insert(id, row);
            } else if positions.iter().any(|&row| row.abs_diff(at) <= NEIGHBOURS)
                && let Some((source, translated)) = current(&place.key)
            {
                lines.push(Line::Settled { source, translated });
            }
        }
        passages.push(Passage {
            heading: scene.about.clone(),
            lines,
        });
    }
    (
        Ask {
            names: String::new(),
            passages,
        },
        asked,
    )
}

/// Calls one after another, at the pace a busy provider asks for. Whoever
/// stops the retranslation drops it, wait and all.
struct InTurn {
    limiter: AdaptiveLimiter,
    policy: TransportPolicy,
    control: JobControl,
}

impl Pace for InTurn {
    fn readmit(&self, retry_after_ms: Option<u64>) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let permit = self.limiter.acquire().await;
            throttle::readmit(
                &self.limiter,
                permit,
                retry_after_ms,
                &self.policy,
                &self.control,
                &|_| {},
            )
            .await
            .is_ok()
        })
    }
}

/// Retranslate the selected rows as the lane would: the job's brief,
/// glossary, label rules and term decisions in every prompt, the scenes the
/// rows stand in, and the label heads put back after.
pub(super) async fn preview(
    snapshot: Snapshot,
    glossary: &RunGlossary,
    labels: &LabelRules,
    ledger: &Ledger,
    brief: Option<&Brief>,
    selected: &[RowId],
    model: &dyn TranslationModel,
) -> Result<ReviewPreview, ReviewError> {
    let ledger = LedgerView::of(ledger);
    let Snapshot {
        record,
        files,
        journal,
    } = snapshot;
    let state = journal.replay()?;
    let mut preview = ReviewPreview::new(&record);
    let joined = joined(&files, selected)?;
    let sources = joined.values().map(|(sources, _)| sources);
    let order = QuestOrder::read(Path::new(&record.modpack), sources);
    let Selection { rows, literal } = selection(&record.target, &files, &joined, selected);
    let literal = literal.into_iter().map(|id| RetranslateFailure {
        id: id.clone(),
        errors: vec!["The source is a literal with no text to translate".to_owned()],
    });
    preview.failures.extend(literal);

    let model_id = model.id();
    let options = &record.options;
    let prompts = Prompts::new(Tier::of_model(&model_id), &record.source, &record.target)
        .with_style(&style_directives(
            &record.target,
            options.speech_level,
            options.term_style,
        ))
        .with_brief(&brief.map(Brief::text).unwrap_or_default());
    let policy = TransportPolicy::default();
    let pace = InTurn {
        limiter: AdaptiveLimiter::new(1, 1, policy.backoff_base, policy.backoff_max),
        policy,
        control: JobControl::new(),
    };
    let on_call = |message: &AssistantMessage| {
        if !matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
            pace.limiter.record_success();
        }
    };
    let pair = &glossary.pair;
    let mut stopped: Option<String> = None;
    for (file, rows) in rows {
        let base = &files[file];
        let (sources, lines) = &joined[file];
        let scenes = context::scenes(std::slice::from_ref(sources), &[], &order);
        let current = |key: &str| {
            let source = sources.source.get(key)?;
            let row = texts::Row {
                file,
                rule: RowRule::of(file),
                key,
                source,
                lines: texts::keys(Some(lines), key),
            };
            let text = row.whole(|key, _| state.current(file, key, &base[key]).translated)?;
            Some((cut(source), cut(&text)))
        };
        for call in packed(&record, rows.values()) {
            let (mut ask, asked) = ask(pair, &scenes, &call, &current);
            let texts: Vec<(&str, &str)> = asked
                .values()
                .map(|row| (row.row.key, row.row.source))
                .collect();
            let mut terms = glossary.terms_for(pair, texts.iter().copied());
            terms.retain(|rule| !ledger.supersedes(rule));
            terms.extend(labels.terms(texts.iter().copied()));
            terms.extend(
                ledger
                    .select(texts.iter().copied(), || false)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|rule| ledger.prompts(rule)),
            );
            ask.names = prompt::names_in(&pair.source, &terms, &texts);
            let check = |id: &str, now: &IndexMap<String, String>| match asked.get(id) {
                Some(row) => answer::judge(pair, labels, &terms, row, &now[id]),
                None => Verdict::default(),
            };
            let translator = Translator {
                model,
                model_id: &model_id,
                prompts: &prompts,
                max_refine: options.max_refine,
                session: &record.id,
                check: &check,
                on_call: &on_call,
                on_kept: &|_| {},
                pace: Some(&pace),
            };
            let mut answer = match &stopped {
                Some(error) => Err(error.clone()),
                None => translator.run(&ask).await.map_err(|error| {
                    let hard_stop = !matches!(&error, CallError::Output(_));
                    let text = call_error(error);
                    if hard_stop {
                        stopped = Some(text.clone());
                    }
                    text
                }),
            };
            for (number, Subject { row, text }) in &asked {
                let translated = match &mut answer {
                    Ok(answer) => {
                        if let Some(errors) = answer.failed.swap_remove(number) {
                            Err(errors)
                        } else if let Some(raw) = answer.translations.swap_remove(number) {
                            answer::finished(pair, labels, *row, text, &raw).map_err(|_| {
                                vec!["The model changed protected placeholders".to_owned()]
                            })
                        } else {
                            Err(vec![
                                "The model did not return a translation for this key".to_owned(),
                            ])
                        }
                    }
                    Err(error) => Err(vec![error.clone()]),
                };
                match translated {
                    Ok(text) => {
                        for (key, _, text) in row.split(&text).into_iter().flatten() {
                            let line = &base[key];
                            let current = state.current(file, key, line);
                            let id = line.id(file, key);
                            let others = row.lines.iter().filter(|other| *other != key);
                            preview.changes.push(PreviewChange {
                                with: others.cloned().collect(),
                                ..change(id, line, &current, text.to_owned())
                            });
                        }
                    }
                    Err(errors) => {
                        let is_row = |id: &&RowId| {
                            id.file == file && row.rows().any(|(key, _)| key == id.key)
                        };
                        let failed = selected.iter().filter(is_row);
                        preview.failures.extend(failed.map(|id| RetranslateFailure {
                            id: id.clone(),
                            errors: errors.clone(),
                        }));
                    }
                }
            }
        }
    }
    preview.stopped = stopped;
    Ok(preview.judged(glossary, &files, &state))
}

fn call_error(error: CallError) -> String {
    match error {
        CallError::Quota(pause) => {
            let what = match pause.reason {
                PauseReason::Credit => "credit exhausted",
                PauseReason::AccountRefused => "account refused",
                _ => "quota exhausted",
            };
            format!("Model {what}: {}", pause.detail)
        }
        CallError::Transport { message, .. } => format!("Model request unavailable: {message}"),
        CallError::Output(message) => format!("Model response could not be read: {message}"),
        CallError::Aborted => "Model request was cancelled".to_owned(),
    }
}
