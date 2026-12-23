use indexmap::IndexMap;
use moru_core::batching::{Entries, pack_batches};
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::store::RunGlossary;
use moru_core::handlers::{Handler, handler_for};
use moru_core::output::RowRule;
use moru_core::placeholder::{self, ProtectedText};
use moru_llm::{AssistantMessage, StopReason};

use crate::job::{JobControl, PauseReason};
use crate::lane::{TransportPolicy, answer_refusals, glossary_section};
use crate::limiter::AdaptiveLimiter;
use crate::model::{BoxFuture, TranslationModel};
use crate::prompt::{Prompts, Tier, style_directives};
use crate::rules::LabelRules;
use crate::terms::Ledger;
use crate::terms::ledger::LedgerView;
use crate::throttle;
use crate::translator::{CallError, Pace, Translator};

use super::storage::{BaseFiles, BaseRow, Snapshot};
use super::{RetranslateFailure, ReviewError, ReviewPreview, RowId, change, matching_row};

struct Candidate<'a> {
    id: &'a RowId,
    base: &'a BaseRow,
    protected: ProtectedText,
}

/// What a retranslation sends, for its approval: the rows with text to
/// translate, the model batches they pack into, file by file, and the bytes
/// of their keys and protected sources.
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
        let entries = batch_entries(rows);
        calls.rows += entries.len();
        calls.bytes += entries
            .iter()
            .map(|(key, text)| key.len() + text.len())
            .sum::<usize>();
        calls.batches += pack_batches(
            &entries,
            record.options.batch_size,
            record.options.max_batch_chars,
        )
        .len();
    }
    Ok(calls)
}

/// The selected rows a retranslation sends, by file, each with its
/// protected source. A row whose source has no text to translate fails
/// into `failures` instead.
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
        let protected = placeholder::protect(&base.source);
        candidates.entry(&id.file).or_default().insert(
            &id.key,
            Candidate {
                id,
                base,
                protected,
            },
        );
    }
    Ok(candidates)
}

/// A file's rows as its model batches carry them: key → protected source.
fn batch_entries(rows: &IndexMap<&str, Candidate<'_>>) -> Entries {
    rows.iter()
        .map(|(&key, row)| (key.to_owned(), row.protected.protected.clone()))
        .collect()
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

/// Retranslate the selected rows as the lane would: the job's glossary,
/// label rules and term decisions in every prompt, and the label heads put
/// back after.
pub(super) async fn preview(
    snapshot: Snapshot,
    glossary: &RunGlossary,
    labels: &LabelRules,
    ledger: &Ledger,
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
    state.check_bases(&files)?;
    let mut preview = ReviewPreview::new(&record);
    let candidates = selection(&record.target, &files, selected, &mut preview.failures)?;

    let model_id = model.id();
    let prompts = Prompts::new(Tier::of_model(&model_id), &record.source, &record.target);
    let options = &record.options;
    let style = style_directives(&record.target, options.speech_level, options.term_style);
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
    let mut stopped: Option<String> = None;
    for (file, rows) in candidates {
        let rule = RowRule::of(file);
        let refusals = |key: &str, answer: &str| {
            answer_refusals(rule, file, key, &rows[key].base.source, answer)
        };
        let translator = Translator {
            model,
            model_id: &model_id,
            prompts: &prompts,
            source_lang: &record.source,
            target_lang: &record.target,
            style: &style,
            max_refine: options.max_refine,
            session: &record.id,
            refusals: &refusals,
            on_call: &on_call,
            pace: Some(&pace),
            together: false,
        };
        let handler = handler_for(file).unwrap_or(Handler::Language).name();
        // Only the file identity and protected source are inputs to the
        // first call. Existing translations are data shown in the preview,
        // never extra prompt instructions or an agent/tool input.
        let context = format!("file: {}; handler: {handler}", file.escape_debug());
        let entries = batch_entries(&rows);
        for batch in pack_batches(&entries, options.batch_size, options.max_batch_chars) {
            let mut answer = if let Some(error) = &stopped {
                Err(error.clone())
            } else {
                let sources = || {
                    batch
                        .keys()
                        .map(|key| rows[key.as_str()].base.source.as_str())
                };
                let mut saved = glossary.terms_for(
                    &glossary.pair,
                    batch.keys().map(String::as_str).zip(sources()),
                );
                saved.retain(|rule| !ledger.supersedes(rule));
                let mut own = labels.terms(batch.keys().map(String::as_str).zip(sources()));
                own.extend(
                    ledger
                        .select(batch.keys().map(String::as_str).zip(sources()), || false)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|rule| ledger.prompts(rule)),
                );
                let section = glossary_section(saved, own);
                translator
                    .run(&context, &section, &batch)
                    .await
                    .map_err(|error| {
                        let hard_stop = !matches!(&error, CallError::Output(_));
                        let text = call_error(error);
                        if hard_stop {
                            stopped = Some(text.clone());
                        }
                        text
                    })
            };

            for key in batch.keys() {
                let Candidate {
                    id,
                    base,
                    protected,
                } = &rows[key.as_str()];
                let text = match &mut answer {
                    Ok((translations, failures)) => {
                        if let Some(errors) = failures.swap_remove(key) {
                            Err(errors)
                        } else if let Some(raw) = translations.swap_remove(key) {
                            protected
                                .restore(&raw)
                                .map(|text| labels.apply(&record.target, key, &base.source, text))
                                .map_err(|_| {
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
                        let current = state.current(file, key, base);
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
