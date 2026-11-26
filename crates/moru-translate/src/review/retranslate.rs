use indexmap::IndexMap;
use moru_core::batching::{Entries, pack_batches};
use moru_core::entry::{EntryAction, classify_entry};
use moru_core::glossary::store::RunGlossary;
use moru_core::handlers::{Handler, handler_for};
use moru_core::placeholder::{self, ProtectedText};

use crate::job::UsageTotals;
use crate::lane::glossary_section;
use crate::model::TranslationModel;
use crate::prompt::{Prompts, Tier, style_directives};
use crate::rules::LabelRules;
use crate::terms::Ledger;
use crate::terms::ledger::LedgerView;
use crate::translator::{CallError, Translator};

use super::storage::{BaseRow, Snapshot};
use super::{RetranslateFailure, ReviewError, ReviewPreview, RowId, change, matching_row};

struct Candidate<'a> {
    id: &'a RowId,
    base: &'a BaseRow,
    protected: ProtectedText,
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
    let mut candidates: IndexMap<&str, IndexMap<&str, Candidate<'_>>> = IndexMap::new();
    for id in selected {
        let base = matching_row(&files, id)?;
        if classify_entry(&record.target, &id.key, &base.source, None) != EntryAction::Translate {
            preview.failures.push(RetranslateFailure {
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

    let model_id = model.id();
    let prompts = Prompts::new(Tier::of_model(&model_id), &record.source, &record.target);
    let options = &record.options;
    let style = style_directives(&record.target, options.speech_level, options.term_style);
    let on_usage = |_: &UsageTotals| {};
    let translator = Translator {
        model,
        model_id: &model_id,
        prompts: &prompts,
        source_lang: &record.source,
        target_lang: &record.target,
        style: &style,
        max_refine: options.max_refine,
        session: &record.id,
        on_usage: &on_usage,
    };
    let mut stopped: Option<String> = None;
    for (file, rows) in candidates {
        let handler = handler_for(file).unwrap_or(Handler::Language).name();
        // Only the file identity and protected source are inputs to the
        // first call. Existing translations are data shown in the preview,
        // never extra prompt instructions or an agent/tool input.
        let context = format!("file: {}; handler: {handler}", file.escape_debug());
        let entries: Entries = rows
            .iter()
            .map(|(&key, row)| (key.to_owned(), row.protected.protected.clone()))
            .collect();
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
    Ok(preview)
}

fn call_error(error: CallError) -> String {
    match error {
        CallError::Quota(pause) => format!("Model quota exhausted: {}", pause.detail),
        CallError::Transport { message, .. } => format!("Model request unavailable: {message}"),
        CallError::Output(message) => format!("Model response could not be read: {message}"),
        CallError::Aborted => "Model request was cancelled".to_owned(),
    }
}
