use moru_core::parsers::Entries;
use moru_llm::Protocol;
use moru_translate::budget::{Attempt, Outcome};
use moru_translate::job::LedgerCall;
use moru_translate::terms::LedgerEntry;
use moru_translate::{JobOptions, JobRecord, JobState, LaneFile, UsageTotals};
use serde_json::json;

use super::*;

fn priced(provider: &str, input: f64, output: f64) -> Model {
    let mut model = Model::unlisted(provider, "fixture", Protocol::OpenAiCompletions, "");
    model.cost.rates.input = input;
    model.cost.rates.output = output;
    model
}

fn catalog(provider: &str, id: &str) -> Model {
    moru_llm::catalog().model(provider, id).unwrap().clone()
}

fn scan(rows: &[(&str, &str)]) -> Scan {
    let files = vec![LaneFile {
        path: "assets/demo/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "demo".into(),
        source: rows
            .iter()
            .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect::<Entries>(),
        existing: Entries::new(),
    }];
    let work = ScanWork::of(&files, "ko_kr", &|| false).unwrap();
    Scan {
        files,
        unsupported: Vec::new(),
        manual_review: Vec::new(),
        version: None,
        hardcoded: Vec::new(),
        work,
    }
}

fn job(root: &std::path::Path, options: JobOptions) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: "budget".into(),
            modpack: root.display().to_string(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "deepseek/fixture".into(),
            options,
            state: JobState::Paused,
            pause: None,
            usage: UsageTotals::default(),
            created_ms: 1,
            updated_ms: 1,
        },
    )
    .unwrap()
}

/// The review's big job: 1,300 batches of about 1,692 bytes, ko.
fn big_job() -> ScanWork {
    ScanWork {
        batches: 1_300,
        bytes: 1_300 * 1_692,
        pending: 26_000,
        ..ScanWork::default()
    }
}

#[track_caller]
fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn the_cap_is_the_rest_of_the_estimate_or_the_persons_amount() {
    // 견적만큼: what the job spent plus the conservative rest, in whole cents.
    assert_eq!(cap(None, 0.0, 0.85, false, 0.1), 0.85);
    assert_eq!(cap(None, 0.84, 0.2, true, 0.1), 1.04);
    assert_eq!(cap(None, 0.0, 0.851_2, false, 0.1), 0.86);
    assert_eq!(cap(None, 0.0, 0.0, false, 0.0), 0.0);
    // 직접: the amount, until the job spent it or the budget stopped it there.
    assert_eq!(cap(Some(5), 0.0, 0.85, false, 0.1), 5.0);
    // 4.98 + 0.4 is 5.380000000000001 in floats: still 5.38, not 5.39.
    assert_eq!(cap(Some(5), 4.98, 0.4, true, 0.1), 5.38);
    assert_eq!(cap(Some(5), 5.0, 0.4, false, 0.1), 5.4);
    // After a budget pause a 직접 amount that covers the rest still holds.
    assert_eq!(cap(Some(9), 4.98, 0.4, true, 0.1), 9.0);
    // Never below what was spent plus one call's hold.
    assert_eq!(cap(None, 0.033, 0.007, true, 0.1), 0.14);
    assert_eq!(cap(Some(1), 0.95, 0.0, false, 0.1), 1.05);
}

/// `usd` in whole cents, rounded up, as the cap rule rounds it.
fn cents(usd: f64) -> f64 {
    cap(None, 0.0, usd, false, 0.0)
}

#[test]
fn the_confirm_shows_the_cap_and_what_was_spent() {
    let start = RunBudget {
        work: ScanWork::default(),
        estimate: None,
        spent: 0.0,
        cap: Some(0.85),
        unpriced_model: None,
    };
    assert_eq!(start.words(Lang::Ko).as_deref(), Some("상한 $0.85"));
    assert_eq!(start.words(Lang::En).as_deref(), Some("Cap $0.85"));
    assert_eq!(start.words(Lang::Ja).as_deref(), Some("上限 $0.85"));
    assert_eq!(start.words(Lang::Zh).as_deref(), Some("上限 $0.85"));
    let resume = RunBudget {
        spent: 0.84,
        cap: Some(1.04),
        ..start
    };
    assert_eq!(
        resume.words(Lang::Ko).as_deref(),
        Some("지출 $0.84 · 상한 $1.04")
    );
    assert_eq!(
        resume.words(Lang::En).as_deref(),
        Some("Spent $0.84 · Cap $1.04")
    );
    assert_eq!(
        resume.words(Lang::Ja).as_deref(),
        Some("支出 $0.84 · 上限 $1.04")
    );
    assert_eq!(
        resume.words(Lang::Zh).as_deref(),
        Some("已花费 $0.84 · 上限 $1.04")
    );
    let free = RunBudget {
        cap: None,
        ..resume
    };
    assert_eq!(free.words(Lang::Ko), None);
}

#[test]
fn a_small_job_paused_by_its_budget_can_always_send_its_next_call() {
    // The review's case: 3 batches, no term questions, Claude Haiku 4.5, ko.
    let model = catalog("anthropic", "claude-haiku-4-5");
    let terms = TermWork::default();
    let models = RunModels {
        translate: &model,
        effort: None,
        terms: &terms,
        fallbacks: &RunFallbacks::default(),
        slow: None,
    };
    let call = models.largest_call();
    let work = ScanWork {
        batches: 3,
        bytes: 3 * 2_000,
        pending: 60,
        ..ScanWork::default()
    };
    let mut spent = 0.0;
    let mut reached = false;
    // Every resume asks for a cap one more call fits under, so the loop of
    // refusals the review found cannot happen.
    for _ in 0..3 {
        let cap = cap(None, spent, models.cost(&work).1, reached, call);
        assert!(
            cap - spent >= call - 1e-9,
            "cap {cap} spent {spent} call {call}"
        );
        spent = cap - call / 2.0;
        reached = true;
    }
}

#[test]
fn a_chain_is_priced_at_its_dearest_model_and_free_routes_have_no_cap() {
    let work = ScanWork {
        batches: 2,
        bytes: 7_000,
        pending: 40,
        ..ScanWork::default()
    };
    let cheap = priced("deepseek", 0.3, 1.2);
    let dear = priced("anthropic", 2.0, 10.0);
    let terms = TermWork::default();
    let alone = RunModels {
        translate: &cheap,
        effort: None,
        terms: &terms,
        fallbacks: &RunFallbacks::default(),
        slow: None,
    };
    // 2 batches of 7,000 bytes: (2×3,200 + 4,000) in and 4,000 out, three
    // times over, at $0.3 / $1.2 per million tokens.
    let (expected, conservative) = alone.cost(&work);
    assert!((conservative - 3.0 * (10_400.0 * 0.3 + 4_000.0 * 1.2) / 1e6).abs() < 1e-12);
    assert_eq!(work.estimate(&cheap), Some((expected, conservative)));
    let chained = RunModels {
        fallbacks: &RunFallbacks {
            translate: vec![(dear.clone(), None)],
            terms: Vec::new(),
        },
        ..alone
    };
    let rates = dear.cost.rates;
    assert_eq!(chained.cost(&work), work.priced(&rates, rates.input, 0, 0));
    assert!(chained.active_models().any(priced_api));
    let local = priced("ollama", 0.0, 0.0);
    let free = RunModels {
        translate: &local,
        ..alone
    };
    assert!(!free.active_models().any(priced_api));
    // A paid term model the run never calls bills nothing.
    let unasked = TermWork {
        model: Some(dear.clone()),
        ..TermWork::default()
    };
    assert!(
        !RunModels {
            terms: &unasked,
            ..free
        }
        .active_models()
        .any(priced_api)
    );
}

#[test]
fn only_reachable_unpriced_api_routes_make_the_total_unknown() {
    let lane = catalog("anthropic", "claude-haiku-4-5");
    let unknown = priced("dashscope", 0.0, 0.0);
    let stand = RunFallbacks {
        translate: vec![(unknown.clone(), None)],
        terms: Vec::new(),
    };
    let without_terms = TermWork::default();
    let streamed = RunModels {
        translate: &lane,
        effort: None,
        terms: &without_terms,
        fallbacks: &stand,
        slow: None,
    };
    assert_eq!(streamed.unpriced_api().unwrap().provider, "dashscope");
    assert!(streamed.estimate(&big_job()).is_none());
    let slow = RunModels {
        slow: Some(Slow { instructions: 200 }),
        ..streamed
    };
    assert!(slow.unpriced_api().is_none());
    assert!(slow.estimate(&big_job()).is_some());
    // The batch never switches, but active term calls can switch even on a slow job.
    let shared = TermWork {
        answers: 1,
        ..TermWork::default()
    };
    assert!(
        RunModels {
            terms: &shared,
            ..slow
        }
        .unpriced_api()
        .is_some()
    );
    let unused = TermWork {
        model: Some(unknown.clone()),
        ..TermWork::default()
    };
    let separate = RunModels {
        terms: &unused,
        ..slow
    };
    assert!(separate.unpriced_api().is_none());
    let active = TermWork {
        chunks: 1,
        ..unused
    };
    assert!(
        RunModels {
            terms: &active,
            ..slow
        }
        .unpriced_api()
        .is_some()
    );

    let no_fallbacks = RunFallbacks::default();
    for (provider, id) in [
        ("ollama", "local"),
        ("chatgpt", "plan"),
        ("openai-codex", "plan"),
        ("openrouter", "example/model:free"),
        ("openrouter", "openrouter/free"),
    ] {
        let included = Model::unlisted(provider, id, Protocol::OpenAiCompletions, "");
        let run = RunModels {
            translate: &included,
            fallbacks: &no_fallbacks,
            ..streamed
        };
        assert!(run.unpriced_api().is_none(), "{provider}/{id}");
        assert!(!run.active_models().any(priced_api));
    }
}

#[tokio::test]
async fn a_fixed_limit_blocks_an_unpriced_primary_or_fallback_before_approval() {
    use crate::{Environment, FolderPurpose, Settings, Shell, ToolPickKind, Workbench};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    struct Decline(Mutex<Vec<String>>);
    impl Shell for Decline {
        fn confirm(&self, _: &str, message: &str) -> Result<bool, String> {
            self.0.lock().unwrap().push(message.into());
            Ok(false)
        }
        fn pick_folder(&self, _: FolderPurpose) -> Result<Option<PathBuf>, String> {
            unreachable!()
        }
        fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
            unreachable!()
        }
        fn open_browser(&self, _: &url::Url) -> Result<(), String> {
            unreachable!()
        }
    }
    let root = tempfile::tempdir().unwrap();
    let shell = Arc::new(Decline(Mutex::new(Vec::new())));
    let wb = Workbench::new(
        root.path().join("data"),
        Environment::Native {
            example: root.path().join("example"),
        },
        shell.clone(),
    )
    .unwrap();
    let job = job(root.path(), JobOptions::default());
    let scan = scan(&[("ui.test", "Check the book")]);
    let pair = LangPair::new("en_us", "ko_kr");
    let qwen = wb.resolve_model("dashscope/qwen-plus").unwrap();
    let priced = catalog("anthropic", "claude-haiku-4-5");
    let terms = TermWork::default();
    for mixed in [false, true] {
        let primary = if mixed { &priced } else { &qwen };
        let mut fallbacks = RunFallbacks::default();
        if mixed {
            fallbacks.translate.push((qwen.clone(), None));
        }
        let models = RunModels {
            translate: primary,
            effort: None,
            terms: &terms,
            fallbacks: &fallbacks,
            slow: None,
        };
        for (setting, resume) in [
            (Some(5), false),
            (Some(5), true),
            (None, false),
            (None, true),
        ] {
            let mut settings = Settings::default();
            settings.translation.budget_usd = setting;
            let budget = run_budget(&job, &scan, &Previous::default(), &models, setting);
            assert!(budget.estimate.is_none());
            assert_eq!(budget.cap.is_some(), mixed);
            let error = wb
                .approve_run(
                    &pair, "Pack", primary, &scan, false, &settings, resume, &terms, &fallbacks,
                    &budget, None, false,
                )
                .await
                .unwrap_err();
            let mut asked = shell.0.lock().unwrap();
            if setting.is_some() {
                assert!(asked.is_empty());
                assert!(
                    error.contains("dashscope/qwen-plus")
                        && error.contains("$5")
                        && error.contains("상한을 적용할 수 없어요")
                );
            } else {
                assert_eq!(error, "Cancelled by the user.");
                let prompt = asked
                    .pop()
                    .expect("unpriced API use needs a native question");
                assert!(prompt.lines().next().unwrap().contains("총비용 상한 없이"));
                assert!(prompt.contains("단가 미확인: dashscope/qwen-plus"));
                assert_eq!(prompt.contains("단가 확인 모델만 상한"), mixed);
            }
        }
    }
}

#[test]
fn a_resume_asks_for_the_rest_after_what_the_journal_spent() {
    let root = tempfile::tempdir().unwrap();
    let job = job(root.path(), JobOptions::default());
    let scan = scan(&[
        ("item.demo.a", "Alpha"),
        ("item.demo.b", "Beta"),
        ("item.demo.c", "Gamma"),
    ]);
    let model = priced("deepseek", 0.3, 1.2);
    let terms = TermWork::default();
    let models = RunModels {
        translate: &model,
        effort: None,
        terms: &terms,
        fallbacks: &RunFallbacks::default(),
        slow: None,
    };
    let fresh = run_budget(&job, &scan, &Previous::default(), &models, None);
    assert_eq!((fresh.work.pending, fresh.spent), (3, 0.0));
    // The largest prompt and the whole 8,192-token answer.
    let call = models.largest_call();
    assert_eq!(
        call,
        moru_llm::cost::ceiling_usd(&model.cost, 80_000, 8_192, false, None)
    );
    // The estimate and one unchanged-copy retry at the job's per-batch
    // figure, its one batch; no reconcile without term work; never below
    // one call.
    let rest = 2.0 * models.cost(&scan.work).1;
    assert_eq!(fresh.cap, Some(cents(rest).max(cents(call))));

    // One row paid for; a billed failure counts like any other attempt.
    job.checkpoint.start(json!({"identity": "x"})).unwrap();
    job.checkpoint
        .record_batch(
            "assets/demo/lang/en_us.json",
            &[(
                "item.demo.a".into(),
                moru_translate::job::source_digest("Alpha"),
                "알파".into(),
            )],
            false,
        )
        .unwrap();
    for (cost, outcome) in [(0.4, Outcome::Failed), (0.05, Outcome::Answered)] {
        job.checkpoint
            .record_attempt(&Attempt {
                model: "deepseek/fixture".into(),
                usage: UsageTotals {
                    calls: 1,
                    cost,
                    ..UsageTotals::default()
                },
                outcome,
            })
            .unwrap();
    }
    keep(&job, &fresh).unwrap();
    let resumed = run_budget(&job, &scan, &Previous::default(), &models, Some(5));
    assert_eq!(resumed.work.pending, 2);
    assert!((resumed.spent - 0.45).abs() < 1e-12);
    // 직접 $5 not reached: the person's amount.
    assert_eq!(resumed.cap, Some(5.0));

    // The budget paused the job: what is left is kept, and the next
    // approval asks for spent + the rest.
    let mut paused = job;
    paused.record.pause = Some(moru_translate::Pause {
        reason: PauseReason::Budget,
        resume_at_ms: None,
        detail: String::new(),
    });
    note_left(
        &paused,
        &scan,
        &Previous::default(),
        &models,
        &JobControl::new(),
    )
    .unwrap();
    let kept = paused.budget().unwrap();
    assert!(kept.reached);
    assert_eq!(kept.left_rows, Some(2));
    // The pause card shows what the resume's question will.
    let again = run_budget(&paused, &scan, &Previous::default(), &models, Some(5));
    assert_eq!(kept.left_usd, again.estimate);
    assert_eq!(kept.left_usd, models.estimate(&resumed.work));
    assert_eq!(kept.refused_usd, None);
    // 직접 $5 still covers spent + the rest: it holds.
    assert_eq!(again.cap, Some(5.0));

    // A refused call larger than the largest call the estimate knows still
    // fits under the next cap.
    paused
        .save_budget(Some(&JobBudget {
            refused_usd: Some(3.0),
            ..kept
        }))
        .unwrap();
    let covered = run_budget(&paused, &scan, &Previous::default(), &models, None);
    assert!(covered.cap.unwrap() >= covered.spent + 3.0);
}

#[test]
fn a_slow_run_is_shown_capped_and_floored_at_the_batch_card() {
    // The review's case: Claude Haiku 4.5, ko, 1,300 batches of ~20 rows.
    let model = catalog("anthropic", "claude-haiku-4-5");
    let (terms, fallbacks) = (TermWork::default(), RunFallbacks::default());
    let streamed = RunModels {
        translate: &model,
        effort: None,
        terms: &terms,
        fallbacks: &fallbacks,
        slow: None,
    };
    let slow = RunModels {
        slow: Slow::of(&model, &LangPair::new("en_us", "ko_kr")),
        ..streamed
    };
    assert!(slow.slow.is_some());
    let work = ScanWork {
        batches: 1_300,
        bytes: 1_300 * 2_000,
        pending: 26_000,
        ..ScanWork::default()
    };
    // The first admission holds one batch request at the batch card, as the
    // slow driver's hold (`BatchClient::ceiling_usd`) prices the largest one.
    let batch = moru_llm::batch::batch_cost(&model);
    let request = moru_llm::cost::ceiling_usd(&batch, 80_000, 8_192, false, None);
    assert_eq!(slow.largest_call(), request);
    assert!(request < streamed.largest_call());
    // The confirm's figure and the cap's rest come from the same card.
    let shown = slow.estimate(&work).unwrap();
    assert_eq!(slow.cost(&work), shown);
    // Each request pays its whole prompt: not half the streamed figure.
    assert!(shown.0 > streamed.estimate(&work).unwrap().0 / 2.0);
    // A resume holds its open batches again; the cap leaves room for them
    // and for the first request.
    let open = 40.0;
    assert!(cap(None, 10.0, shown.1, true, open + request) >= 10.0 + open + request);
}

#[test]
fn a_level_thinks_on_top_of_the_answer_where_its_protocol_bills_it_so() {
    // Anthropic: the level's budget on top of the 8,192-token answer.
    let haiku = catalog("anthropic", "claude-haiku-4-5");
    assert_eq!(thinking(&haiku, Some(Effort::Low)), 4_096);
    assert_eq!(thinking(&haiku, Some(Effort::XHigh)), 32_768);
    assert_eq!(call_output(&haiku, Some(Effort::XHigh)), 40_960);
    assert_eq!(thinking(&haiku, None), 0);
    // Google: the level's budget.
    let flash = catalog("google", "gemini-2.5-flash");
    assert_eq!(thinking(&flash, Some(Effort::High)), 24_576);
    // OpenAI: reasoning stays inside the answer's cap; the figure and the
    // floor are the ones without a level.
    let mini = catalog("openai", "gpt-5-mini");
    assert_eq!(thinking(&mini, Some(Effort::High)), 0);
    let terms = TermWork::default();
    let plain = RunModels {
        translate: &mini,
        effort: None,
        terms: &terms,
        fallbacks: &RunFallbacks::default(),
        slow: None,
    };
    let high = RunModels {
        effort: Some(Effort::High),
        ..plain
    };
    assert_eq!(high.estimate(&big_job()), plain.estimate(&big_job()));
    assert_eq!(high.largest_call(), plain.largest_call());
}

#[test]
fn a_level_is_shown_and_capped_at_its_own_budget() {
    // The review's case: 1,300 batches with Claude Haiku 4.5 and a level.
    // Its cap was $290.77 — every batch thinking 32,768 tokens and 140
    // worst-case calls more — beside a $35.10 figure the confirm did not
    // even show.
    let model = catalog("anthropic", "claude-haiku-4-5");
    let (terms, fallbacks) = (TermWork::default(), RunFallbacks::default());
    let plain = RunModels {
        translate: &model,
        effort: None,
        terms: &terms,
        fallbacks: &fallbacks,
        slow: None,
    };
    let medium = RunModels {
        effort: Some(Effort::Medium),
        ..plain
    };
    let work = big_job();
    let (expected, conservative) = plain.estimate(&work).unwrap();
    assert!((conservative - 35.10).abs() < 0.01);
    // The confirm shows a figure with the level: each call it counts thinks
    // the level's 8,192 tokens at Haiku's $5 output — one call a batch
    // expected, three conservative.
    let shown = medium.estimate(&work).unwrap();
    let thinking = 1_300.0 * 8_192.0 * 5.0 / 1e6;
    close(shown.0, expected + thinking);
    close(shown.1, conservative + 3.0 * thinking);
    // 견적만큼 is that figure and the unchanged-copy retries, a tenth of the
    // batches at the per-batch figure: no reconcile without a ledger.
    let rest = medium.rest_usd(&work, &work, 30, false);
    close(rest, 1.1 * shown.1);
    // The floor: the largest prompt and the whole answer with its thinking.
    let call = medium.largest_call();
    assert_eq!(
        call,
        moru_llm::cost::ceiling_usd(&model.cost, 80_000, 16_384, false, None)
    );
    assert_eq!(cap(None, 0.0, rest, false, call), 214.34);
}

#[test]
fn a_level_on_the_term_model_thinks_on_term_calls_alone() {
    // The review's case: a Claude Haiku 5.5 lane and Claude Sonnet 5.5
    // terms with a level. Its cap was $437.61 — every lane batch thinking
    // 32,768 tokens at Sonnet's output rate — beside a $7.36 figure.
    let haiku = catalog("anthropic", "claude-haiku-5-5");
    let sonnet = catalog("anthropic", "claude-sonnet-5-5");
    let fallbacks = RunFallbacks::default();
    let plain_terms = TermWork {
        model: Some(sonnet.clone()),
        effort: None,
        chunks: 38,
        answers: 30,
    };
    let leveled_terms = TermWork {
        effort: Some(Effort::Medium),
        ..plain_terms.clone()
    };
    let plain = RunModels {
        translate: &haiku,
        effort: None,
        terms: &plain_terms,
        fallbacks: &fallbacks,
        slow: None,
    };
    let leveled = RunModels {
        terms: &leveled_terms,
        ..plain
    };
    let work = big_job();
    // The confirm shows the same figure the cap's rest counts.
    let before = plain.cost(&work);
    assert_eq!(plain.estimate(&work), Some(before));
    assert!((before.1 - 7.36).abs() < 0.02);
    // The lane's batches think nothing; each term call the figure counts
    // thinks the level's 8,192 tokens at Sonnet's $10.
    assert_eq!(leveled.lane_cost(&work), plain.lane_cost(&work));
    let call = 8_192.0 * 10.0 / 1e6;
    let shown = leveled.cost(&work);
    close(shown.0, before.0 + 38.0 * call);
    close(shown.1, before.1 + (3.0 * 38.0 + 30.0) * call);
    // With questions it may reconcile: 300 rows in 10 batches beside the
    // 130 retries, at the lane's per-batch figure.
    let rest = leveled.rest_usd(&work, &work, 30, true);
    close(rest, shown.1 + 140.0 * plain.lane_cost(&work).1 / 1_300.0);
    // The floor is Sonnet's call with its thinking, the largest of the run.
    let floor = leveled.largest_call();
    assert_eq!(
        floor,
        moru_llm::cost::ceiling_usd(&sonnet.cost, 80_000, 16_384, false, None)
    );
    assert_eq!(cap(None, 0.0, rest, false, floor), 19.55);
}

#[test]
fn a_card_with_a_long_context_tier_is_shown_below_it() {
    // Claude Haiku 5.5 bills more past a long prompt; a run's calls stay
    // far below that, so the start row, the confirm and the cap all price
    // them at its base card.
    let haiku = catalog("anthropic", "claude-haiku-5-5");
    assert!(haiku.cost.long_context.is_some());
    let terms = TermWork {
        chunks: 12,
        answers: 30,
        ..TermWork::default()
    };
    let fallbacks = RunFallbacks::default();
    let streamed = RunModels {
        translate: &haiku,
        effort: Some(Effort::Medium),
        terms: &terms,
        fallbacks: &fallbacks,
        slow: None,
    };
    let slow = RunModels {
        slow: Slow::of(&haiku, &LangPair::new("en_us", "ko_kr")),
        ..streamed
    };
    let work = big_job();
    for models in [streamed, slow] {
        let shown = models.estimate(&work).unwrap();
        assert_eq!(models.cost(&work), shown);
    }
    let lane = work.priced(&haiku.cost.rates, haiku.cost.rates.input, 0, 8_192);
    assert_eq!(streamed.lane_cost(&work), lane);
    // A tier the largest call reaches: no figure, and the cap prices every
    // call at the tier.
    let mut reached = haiku.clone();
    let tier = reached.cost.long_context.as_mut().unwrap();
    tier.input_threshold = 50_000.0;
    let rates = tier.rates;
    let tiered = RunModels {
        translate: &reached,
        effort: None,
        ..streamed
    };
    assert_eq!(tiered.estimate(&work), None);
    assert_eq!(work.estimate(&reached), None);
    assert_eq!(
        tiered.lane_cost(&work),
        work.priced(&rates, rates.input, 0, 0)
    );
}

#[test]
fn a_tiny_job_is_capped_near_its_estimate() {
    // The review's case: 3 batches with Claude Haiku 4.5, no level, no term
    // questions. Its cap was $1.84 — ten worst-case reconcile calls on top
    // of a $0.29 figure.
    let model = catalog("anthropic", "claude-haiku-4-5");
    let terms = TermWork::default();
    let models = RunModels {
        translate: &model,
        effort: None,
        terms: &terms,
        fallbacks: &RunFallbacks::default(),
        slow: None,
    };
    let work = ScanWork {
        batches: 3,
        bytes: 25_400,
        pending: 60,
        ..ScanWork::default()
    };
    let (_, conservative) = models.estimate(&work).unwrap();
    assert!((conservative - 0.29).abs() < 0.005);
    // No ledger, no reconcile: one unchanged-copy retry at the per-batch
    // figure.
    let rest = models.rest_usd(&work, &work, 30, false);
    close(rest, conservative * 4.0 / 3.0);
    assert_eq!(cap(None, 0.0, rest, false, models.largest_call()), 0.39);
    // With one, its rows are the job's 60 at most: two batches more.
    close(models.rest_usd(&work, &work, 30, true), 2.0 * conservative);
}

#[test]
fn only_term_work_or_its_decisions_bring_the_reconcile_wave() {
    let root = tempfile::tempdir().unwrap();
    let plain = job(&root.path().join("plain"), JobOptions::default());
    let none = TermWork::default();
    assert!(!may_reconcile(&plain, &none, None));
    // Curation decides terms before the first wave.
    let curating = TermWork {
        chunks: 2,
        ..TermWork::default()
    };
    assert!(may_reconcile(&plain, &curating, None));
    // Questions decide them while it runs.
    let asking = job(
        &root.path().join("asking"),
        JobOptions {
            term_questions: true,
            ..JobOptions::default()
        },
    );
    assert!(may_reconcile(&asking, &none, None));
    // A resume keeps what its journal decided.
    plain.checkpoint.start(json!({"identity": "x"})).unwrap();
    assert!(!may_reconcile(
        &plain,
        &none,
        plain.checkpoint.load().as_ref()
    ));
    plain
        .checkpoint
        .record_ledger(
            &LangPair::new("en_us", "ko_kr"),
            LedgerCall::Curation,
            &[LedgerEntry {
                source: "Mana".into(),
                rendering: Some("마나".into()),
                key_scope: Vec::new(),
                origin: LedgerOrigin::Curated,
                version: 1,
            }],
        )
        .unwrap();
    assert!(may_reconcile(
        &plain,
        &none,
        plain.checkpoint.load().as_ref()
    ));
}
