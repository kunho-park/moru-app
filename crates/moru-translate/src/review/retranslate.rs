use std::collections::HashMap;

use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::store::RunGlossary;
use moru_core::handlers::{Handler, handler_for};
use moru_core::scene::Scene;
use moru_llm::{AssistantMessage, StopReason};

use crate::answer::{self, Subject};
use crate::brief::Brief;
use crate::context;
use crate::job::{JobControl, JobRecord, PauseReason};
use crate::lane::{LaneFile, TransportPolicy};
use crate::limiter::AdaptiveLimiter;
use crate::model::{BoxFuture, TranslationModel};
use crate::prompt::{self, Ask, Line, Passage, Prompts, Row, Tier, style_directives};
use crate::rules::LabelRules;
use crate::terms::Ledger;
use crate::terms::ledger::LedgerView;
use crate::throttle;
use crate::translator::{CallError, Pace, Translator, Verdict};

use super::storage::{BaseFiles, BaseRow, Snapshot};
use super::{RetranslateFailure, ReviewError, ReviewPreview, RowId, change, matching_row};

/// Rows beside one asked for that show how the scene reads now.
const NEIGHBOURS: usize = 3;

struct Candidate<'a> {
    id: &'a RowId,
    base: &'a BaseRow,
    row: Subject<'a>,
}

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
    let candidates = selection(&record.target, &snapshot.files, selected, &mut Vec::new())?;
    let mut calls = RetranslateCalls::default();
    for rows in candidates.values() {
        calls.rows += rows.len();
        calls.bytes += rows
            .values()
            .map(|row| row.row.text.protected.len())
            .sum::<usize>();
        calls.batches += packed(record, rows.values()).len();
    }
    Ok(calls)
}

/// The selected rows a retranslation sends, by file. A row whose source has
/// no text to translate fails into `failures` instead.
fn selection<'a>(
    target: &str,
    files: &'a BaseFiles,
    selected: &'a [RowId],
    failures: &mut Vec<RetranslateFailure>,
) -> Result<IndexMap<&'a str, IndexMap<&'a str, Candidate<'a>>>, ReviewError> {
    let mut candidates: IndexMap<&str, IndexMap<&str, Candidate<'_>>> = IndexMap::new();
    for id in selected {
        let base = matching_row(files, id)?;
        if classify_entry(target, &id.key, &base.source, None) != EntryAction::Translate {
            failures.push(RetranslateFailure {
                id: id.clone(),
                errors: vec!["The source is a literal with no text to translate".to_owned()],
            });
            continue;
        }
        let row = Subject::new(&id.file, &id.key, &base.source);
        candidates
            .entry(&id.file)
            .or_default()
            .insert(&id.key, Candidate { id, base, row });
    }
    Ok(candidates)
}

/// Rows of one file in calls of the job's size.
fn packed<'r, 'a>(
    record: &JobRecord,
    rows: impl IntoIterator<Item = &'r Candidate<'a>>,
) -> Vec<Vec<&'r Candidate<'a>>> {
    let options = &record.options;
    let mut calls: Vec<Vec<&Candidate<'a>>> = Vec::new();
    let mut chars = 0;
    for row in rows {
        let length = row.row.text.protected.chars().count();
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

/// One file's rows as scenes, for what its keys tell of them.
fn scenes_of(file: &str, rows: &IndexMap<String, BaseRow>) -> Vec<Scene> {
    let source: Entries = rows
        .iter()
        .map(|(key, row)| (key.clone(), row.source.clone()))
        .collect();
    let file = LaneFile {
        path: file.to_owned(),
        handler: handler_for(file)
            .unwrap_or(Handler::Language)
            .name()
            .to_owned(),
        namespace: String::new(),
        source,
        existing: Entries::new(),
    };
    context::scenes(&[file], &[])
}

/// The call for `rows`, numbered from one, each scene with what stands next
/// to them now.
fn ask<'r, 'a>(
    scenes: &[Scene],
    rows: &[&'r Candidate<'a>],
    current: &dyn Fn(&str) -> Option<(String, String)>,
) -> (Ask, IndexMap<String, &'r Candidate<'a>>) {
    let wanted: HashMap<&str, &Candidate<'a>> =
        rows.iter().map(|row| (row.row.key, *row)).collect();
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
                    note: scene.notes.get(at).cloned().unwrap_or_default(),
                    text: row.row.text.protected.trim().to_owned(),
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
    let candidates = selection(&record.target, &files, selected, &mut preview.failures)?;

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
    for (file, rows) in candidates {
        let base = &files[file];
        let scenes = scenes_of(file, base);
        let current = |key: &str| {
            let row = base.get(key)?;
            let text = state.current(file, key, row).translated?.into_owned();
            Some((row.source.clone(), text))
        };
        for call in packed(&record, rows.values()) {
            let (mut ask, asked) = ask(&scenes, &call, &current);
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
                Some(row) => answer::judge(pair, labels, &terms, &[(&row.row, &now[id])], 0),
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
            for (number, candidate) in &asked {
                let Candidate { id, base, row } = candidate;
                let text = match &mut answer {
                    Ok(answer) => {
                        if let Some(errors) = answer.failed.swap_remove(number) {
                            Err(errors)
                        } else if let Some(raw) = answer.translations.swap_remove(number) {
                            let place = (row.key, row.source);
                            answer::finished(pair, labels, place, &row.text, &raw).map_err(|_| {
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
                match text {
                    Ok(text) => {
                        let current = state.current(file, row.key, base);
                        preview
                            .changes
                            .push(change((*id).clone(), base, &current, text, glossary));
                    }
                    Err(errors) => preview.failures.push(RetranslateFailure {
                        id: (*id).clone(),
                        errors,
                    }),
                }
            }
        }
    }
    preview.stopped = stopped;
    Ok(preview.judged(&files, &state))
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
