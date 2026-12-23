//! How new jobs translate: the [`JobOptions`] a person may change in
//! settings, and the ranges the app accepts for them.

use moru_translate::JobOptions;
use moru_translate::prompt::{SpeechLevel, TermStyle};
use serde::{Deserialize, Serialize};

/// Libraries, optimisation mods and author tooling, whose text only the
/// pack's author reads (v1's list), by the id each one's jar declares.
const SKIP_MODS: [&str; 10] = [
    "jade",
    "modernfix",
    "craftpresence",
    "kiwi",
    "clumps",
    "sodium",
    "entityculling",
    "fancymenu",
    "chunky",
    "bookshelf",
];
const MAX_SKIP_MODS: usize = 500;

/// Provider calls at once a person may ask for, before a job and while it runs.
pub(crate) const MAX_CONCURRENT: usize = 32;
const MIN_BATCH_CHARS: usize = 1_000;
/// The largest 직접 budget, in US dollars.
pub(crate) const MAX_BUDGET_USD: u32 = 1_000;

/// Missing in settings saved by earlier versions; every field falls back to
/// what jobs used before, so nothing changes until a person moves one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TranslationDefaults {
    /// `None`: a local runtime starts low and the limiter grows to the
    /// app's default; a number is the ceiling for any model.
    pub max_concurrent: Option<usize>,
    pub batch_size: usize,
    pub max_batch_chars: usize,
    pub max_refine: usize,
    pub use_graph: bool,
    pub no_tm: bool,
    pub speech_level: SpeechLevel,
    pub term_style: TermStyle,
    /// 번역 전 용어 정하기: curate mined terms before the first wave.
    pub curate_terms: bool,
    /// 번역 중 용어 질문: lanes ask the term model while translating.
    pub term_questions: bool,
    /// 이전 번역 재사용: keep an earlier version's translation of unchanged lines.
    pub reuse_previous: bool,
    /// 예산 상한 for a paid job, every run together: `None` (견적만큼) is the
    /// conservative estimate its start confirm shows, a number (직접) that
    /// many US dollars.
    pub budget_usd: Option<u32>,
    /// 느긋하게 · 배치 API: a new job sends its lane calls to the provider's
    /// batch endpoint at the batch price, where the translation model's
    /// route has one. The start row can change it for one job.
    pub slow: bool,
    /// 번역하지 않을 모드: a new job leaves these out until the person puts
    /// one back for the pack.
    pub skip_mods: Vec<String>,
    /// 한도가 풀리면 이어서 번역: a job its provider's limit paused goes on by
    /// itself. A job's own switch overrides it.
    pub auto_resume: bool,
}

impl Default for TranslationDefaults {
    fn default() -> Self {
        let job = JobOptions::default();
        Self {
            max_concurrent: None,
            batch_size: job.batch_size,
            max_batch_chars: job.max_batch_chars,
            max_refine: job.max_refine,
            use_graph: job.use_graph,
            no_tm: job.no_tm,
            speech_level: job.speech_level,
            term_style: job.term_style,
            // On for every new job (owner, 2026-11-26); old jobs never had them.
            curate_terms: true,
            term_questions: true,
            reuse_previous: true,
            budget_usd: None,
            slow: false,
            skip_mods: SKIP_MODS.map(str::to_owned).to_vec(),
            auto_resume: true,
        }
    }
}

impl TranslationDefaults {
    /// Batches and repair passes only go down from the defaults: the
    /// prompts and output budget are sized for them, and the toolbox
    /// refuses to resume a job above them.
    pub(crate) fn validate(&self) -> Result<(), String> {
        let job = JobOptions::default();
        if self
            .max_concurrent
            .is_some_and(|limit| !(1..=MAX_CONCURRENT).contains(&limit))
            || !(1..=job.batch_size).contains(&self.batch_size)
            || !(MIN_BATCH_CHARS..=job.max_batch_chars).contains(&self.max_batch_chars)
            || self.max_refine > job.max_refine
            || self
                .budget_usd
                .is_some_and(|usd| !(1..=MAX_BUDGET_USD).contains(&usd))
            || self.skip_mods.len() > MAX_SKIP_MODS
            || self
                .skip_mods
                .iter()
                .any(|id| id.trim().is_empty() || id.len() > 128)
        {
            return Err("Translation settings are out of range.".into());
        }
        Ok(())
    }

    /// The options a new job starts from; the start adds what depends on
    /// its model. A paused job keeps its own.
    pub(crate) fn job_options(&self) -> JobOptions {
        let defaults = JobOptions::default();
        JobOptions {
            speech_level: self.speech_level,
            term_style: self.term_style,
            no_tm: self.no_tm,
            batch_size: self.batch_size,
            max_batch_chars: self.max_batch_chars,
            max_concurrent: self.max_concurrent.unwrap_or(defaults.max_concurrent),
            max_refine: self.max_refine,
            use_graph: self.use_graph,
            curate_terms: self.curate_terms,
            term_questions: self.term_questions,
            reuse_previous: self.reuse_previous,
            slow: self.slow,
            ..defaults
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Settings;

    #[test]
    fn settings_saved_before_the_group_start_jobs_as_before() {
        let older: Settings = serde_json::from_value(json!({
            "lead_model": "", "translate_model": "ollama/fixture", "review_model": "",
            "terms_model": "", "summarize_model": "", "review_merge_model": "",
            "model_efforts": {}, "approved_chat_models": [],
            "compact_short_batches": true, "auto_upload": true, "report_errors": true,
            "report_untranslatable": true, "ui_locale": "ko"
        }))
        .unwrap();
        assert_eq!(older.translation, TranslationDefaults::default());
        assert_eq!(
            older.translation.job_options(),
            JobOptions {
                curate_terms: true,
                term_questions: true,
                reuse_previous: true,
                ..JobOptions::default()
            }
        );
        // The renderer's 기본값으로 sends this shape.
        assert_eq!(
            serde_json::to_value(&older.translation).unwrap(),
            json!({
                "max_concurrent": null, "batch_size": 30, "max_batch_chars": 8000, "max_refine": 2,
                "use_graph": true, "no_tm": false, "speech_level": "auto", "term_style": "auto",
                "curate_terms": true, "term_questions": true, "reuse_previous": true,
                "budget_usd": null, "slow": false,
                "skip_mods": ["jade", "modernfix", "craftpresence", "kiwi", "clumps", "sodium",
                    "entityculling", "fancymenu", "chunky", "bookshelf"],
                "auto_resume": true
            })
        );
    }

    #[test]
    fn chosen_values_reach_the_job_and_a_partial_group_keeps_the_rest() {
        let settings: Settings = serde_json::from_value(json!({
            "translation": {"max_concurrent": 6, "speech_level": "polite", "no_tm": true, "budget_usd": 7, "slow": true}
        }))
        .unwrap();
        let options = settings.translation.job_options();
        assert_eq!(
            (options.max_concurrent, options.speech_level, options.no_tm),
            (6, SpeechLevel::Polite, true)
        );
        assert_eq!(
            (options.batch_size, options.max_refine, options.use_graph),
            (30, 2, true)
        );
        assert_eq!(settings.translation.budget_usd, Some(7));
        assert!(options.slow);
        assert!(serde_json::from_value::<Settings>(json!({"translation": {"lanes": 3}})).is_err());
    }

    #[test]
    fn values_outside_the_ranges_are_refused() {
        let valid = TranslationDefaults {
            max_concurrent: Some(MAX_CONCURRENT),
            batch_size: 1,
            max_batch_chars: MIN_BATCH_CHARS,
            max_refine: 0,
            budget_usd: Some(MAX_BUDGET_USD),
            ..TranslationDefaults::default()
        };
        assert!(valid.validate().is_ok());
        for invalid in [
            TranslationDefaults {
                max_concurrent: Some(0),
                ..valid.clone()
            },
            TranslationDefaults {
                max_concurrent: Some(MAX_CONCURRENT + 1),
                ..valid.clone()
            },
            TranslationDefaults {
                batch_size: 31,
                ..valid.clone()
            },
            TranslationDefaults {
                max_batch_chars: 999,
                ..valid.clone()
            },
            TranslationDefaults {
                max_batch_chars: 8001,
                ..valid.clone()
            },
            TranslationDefaults {
                max_refine: 3,
                ..valid.clone()
            },
            TranslationDefaults {
                budget_usd: Some(0),
                ..valid.clone()
            },
            TranslationDefaults {
                budget_usd: Some(MAX_BUDGET_USD + 1),
                ..valid.clone()
            },
            TranslationDefaults {
                skip_mods: vec![" ".into()],
                ..valid.clone()
            },
        ] {
            assert!(invalid.validate().is_err(), "{invalid:?}");
        }
    }
}
