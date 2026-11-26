use moru_core::parsers::Entries;
use moru_llm::Protocol;
use moru_translate::budget::{Attempt, Outcome};
use moru_translate::{JobOptions, JobRecord, JobState, LaneFile, UsageTotals};
use serde_json::json;

use super::*;

fn priced(provider: &str, input: f64, output: f64) -> Model {
    let mut model = Model::unlisted(provider, "fixture", Protocol::OpenAiCompletions, "");
    model.cost.rates.input = input;
    model.cost.rates.output = output;
    model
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

#[test]
fn the_cap_is_the_rest_of_the_estimate_or_the_persons_amount() {
    // 견적만큼: what the job spent plus the conservative rest, in whole cents.
    assert_eq!(cap(None, 0.0, 0.85, false), 0.85);
    assert_eq!(cap(None, 0.84, 0.2, true), 1.04);
    assert_eq!(cap(None, 0.0, 0.851_2, false), 0.86);
    assert_eq!(cap(None, 0.0, 0.0, false), 0.0);
    // 직접: the amount, until the job spent it or the budget stopped it there.
    assert_eq!(cap(Some(5), 0.0, 0.85, false), 5.0);
    // 4.98 + 0.4 is 5.380000000000001 in floats: still 5.38, not 5.39.
    assert_eq!(cap(Some(5), 4.98, 0.4, true), 5.38);
    assert_eq!(cap(Some(5), 5.0, 0.4, false), 5.4);
}

/// `usd` in whole cents, rounded up, as the cap rule rounds it.
fn cents(usd: f64) -> f64 {
    cap(None, 0.0, usd, false)
}

#[test]
fn the_confirm_shows_the_cap_and_what_was_spent() {
    let start = RunBudget {
        work: ScanWork::default(),
        spent: 0.0,
        cap: Some(0.85),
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
        terms: &terms,
        fallbacks: &RunFallbacks::default(),
    };
    // 2 batches of 7,000 bytes: (2×3,200 + 4,000) in and 4,000 out, three
    // times over, at $0.3 / $1.2 per million tokens.
    let (expected, conservative) = alone.cost(&work);
    assert!((conservative - 3.0 * (10_400.0 * 0.3 + 4_000.0 * 1.2) / 1e6).abs() < 1e-12);
    assert_eq!(work.estimate(&cheap), Some((expected, conservative)));
    let chained = RunModels {
        fallbacks: &RunFallbacks {
            translate: vec![dear.clone()],
            terms: Vec::new(),
        },
        ..alone
    };
    assert_eq!(chained.cost(&work), work.cost(&dear.cost.rates));
    assert!(chained.paid());
    let local = priced("ollama", 0.0, 0.0);
    let free = RunModels {
        translate: &local,
        ..alone
    };
    assert!(!free.paid());
}

#[test]
fn a_resume_asks_for_the_rest_after_what_the_journal_spent() {
    let root = tempfile::tempdir().unwrap();
    let job = JobDir::create(
        root.path(),
        JobRecord {
            id: "budget".into(),
            modpack: root.path().display().to_string(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "deepseek/fixture".into(),
            options: JobOptions::default(),
            state: JobState::Paused,
            pause: None,
            usage: UsageTotals::default(),
            created_ms: 1,
            updated_ms: 1,
        },
    )
    .unwrap();
    let scan = scan(&[
        ("item.demo.a", "Alpha"),
        ("item.demo.b", "Beta"),
        ("item.demo.c", "Gamma"),
    ]);
    let model = priced("deepseek", 0.3, 1.2);
    let terms = TermWork::default();
    let models = RunModels {
        translate: &model,
        terms: &terms,
        fallbacks: &RunFallbacks::default(),
    };
    let fresh = run_budget(&job, &scan, &Previous::default(), &models, None);
    assert_eq!((fresh.work.pending, fresh.spent), (3, 0.0));
    assert_eq!(fresh.cap, Some(cents(models.cost(&scan.work).1)));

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
    note_left(&paused, &scan, &Previous::default(), &models).unwrap();
    let kept = paused.budget().unwrap();
    let rest = models.cost(&resumed.work);
    assert!(kept.reached);
    assert_eq!(kept.left_rows, Some(2));
    assert_eq!(kept.left_usd, Some(rest));
    let again = run_budget(&paused, &scan, &Previous::default(), &models, Some(5));
    assert_eq!(again.cap, Some(cents(0.45 + rest.1)));
}
