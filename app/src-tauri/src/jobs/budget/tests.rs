use moru_core::glossary::LangPair;
use moru_llm::Protocol;
use moru_translate::budget::{Attempt, Outcome};
use moru_translate::job::source_digest;
use moru_translate::{JobRecord, JobState, LaneFile, ReviewDepth, UsageTotals};
use serde_json::json;

use super::*;

fn catalog(provider: &str, id: &str) -> Model {
    moru_llm::catalog().model(provider, id).unwrap().clone()
}

fn unlisted(provider: &str, id: &str) -> Model {
    Model::unlisted(provider, id, Protocol::OpenAiCompletions, "")
}

fn chains(translate: &[Model], terms: &[Model]) -> Chains {
    let members = |models: &[Model]| models.iter().map(|m| (m.clone(), None)).collect::<Vec<_>>();
    Chains {
        translate: members(translate),
        terms: members(terms),
        review: Vec::new(),
        merge: Vec::new(),
        pictures: members(terms),
        slow: false,
    }
}

fn files(rows: usize) -> Vec<LaneFile> {
    vec![LaneFile {
        path: "assets/demo/lang/en_us.json".into(),
        handler: "json".into(),
        namespace: "demo".into(),
        source: (0..rows)
            .map(|n| {
                (
                    format!("quest.demo.{n}.text"),
                    format!("Bring the {n}th lantern back to the harbor before the storm comes."),
                )
            })
            .collect(),
        existing: Default::default(),
    }]
}

fn work(rows: usize) -> Work {
    let pair = LangPair::new("en_us", "ko_kr");
    Work::of(&files(rows), &[], &pair, None, |_, _, _| false)
}

fn quote(chains: &Chains, work: &Work, options: &JobOptions) -> Quote {
    chains.quote(work, options, None, &Before::default())
}

#[test]
fn a_cap_covers_the_dearest_model_that_may_take_the_calls() {
    let cheap = catalog("anthropic", "claude-haiku-4-5");
    let dear = catalog("anthropic", "claude-opus-4-8");
    let (work, options) = (work(400), JobOptions::default());
    let alone = quote(
        &chains(std::slice::from_ref(&cheap), std::slice::from_ref(&cheap)),
        &work,
        &options,
    );
    let backed = quote(
        &chains(&[cheap.clone(), dear.clone()], std::slice::from_ref(&cheap)),
        &work,
        &options,
    );
    // The figure is the model's that is asked first.
    assert_eq!(alone.expected_usd, backed.expected_usd);
    assert!(backed.cap_usd > alone.cap_usd);
    // A plan's own calls are free; the paid one behind it still needs a cap.
    let plan = unlisted("chatgpt", "gpt-6-luna");
    let backed = quote(
        &chains(&[plan.clone(), dear.clone()], std::slice::from_ref(&plan)),
        &work,
        &options,
    );
    assert_eq!((backed.pays, backed.expected_usd), (Pays::Money, Some(0.0)));
    assert!(backed.cap_usd.unwrap() > 0.0);
    let free = quote(
        &chains(std::slice::from_ref(&plan), std::slice::from_ref(&plan)),
        &work,
        &options,
    );
    assert_eq!(
        (free.pays, free.expected_usd, free.cap_usd, free.asks_first),
        (Pays::Plan, None, None, false)
    );
}

#[test]
fn a_model_without_a_price_leaves_the_total_open_and_asks_first() {
    let known = catalog("anthropic", "claude-haiku-4-5");
    let unknown = unlisted("dashscope", "qwen-plus");
    let (work, options) = (work(50), JobOptions::default());
    for chains in [
        chains(std::slice::from_ref(&unknown), std::slice::from_ref(&known)),
        chains(
            &[known.clone(), unknown.clone()],
            std::slice::from_ref(&known),
        ),
        chains(std::slice::from_ref(&known), std::slice::from_ref(&unknown)),
    ] {
        let quote = quote(&chains, &work, &options);
        assert_eq!(quote.unpriced.as_deref(), Some("dashscope/qwen-plus"));
        assert_eq!(quote.expected_usd, None);
        // The calls that have a price stay under a cap all the same.
        assert!(quote.cap_usd.is_some());
        assert!(quote.asks_first);
    }
    for (provider, id) in [
        ("ollama", "local"),
        ("openai-codex", "plan"),
        ("openrouter", "example/model:free"),
        ("openrouter", "openrouter/free"),
    ] {
        let model = unlisted(provider, id);
        let quote = quote(
            &chains(std::slice::from_ref(&model), std::slice::from_ref(&model)),
            &work,
            &options,
        );
        assert_eq!(
            (quote.unpriced, quote.cap_usd),
            (None, None),
            "{provider}/{id}"
        );
    }
}

#[test]
fn a_review_and_its_level_are_in_the_price() {
    let fast = catalog("anthropic", "claude-haiku-4-5");
    let strong = catalog("anthropic", "claude-sonnet-4-6");
    let work = work(400);
    let mut run = chains(std::slice::from_ref(&fast), std::slice::from_ref(&fast));
    let plain = quote(&run, &work, &JobOptions::default());
    run.review = vec![(strong.clone(), None)];
    run.merge = vec![(strong.clone(), None)];
    let options = JobOptions {
        review: ReviewDepth::Full,
        ..JobOptions::default()
    };
    let reviewed = quote(&run, &work, &options);
    assert!(reviewed.cap_usd > plain.cap_usd);
    assert!(reviewed.minutes.unwrap().0 > plain.minutes.unwrap().0);
    run.review = vec![(strong, Some(Effort::High))];
    assert!(quote(&run, &work, &options).cap_usd > reviewed.cap_usd);
}

#[test]
fn lines_in_batches_cost_half_and_name_no_time() {
    let model = catalog("anthropic", "claude-haiku-4-5");
    let (work, options) = (work(4_000), JobOptions::default());
    let mut run = chains(std::slice::from_ref(&model), std::slice::from_ref(&model));
    let streamed = quote(&run, &work, &options);
    run.slow = true;
    let slow = quote(&run, &work, &options);
    assert!(slow.expected_usd.unwrap() < 0.7 * streamed.expected_usd.unwrap());
    assert_eq!(slow.minutes, None);
}

#[test]
fn a_cap_is_the_persons_own_number_until_it_was_reached() {
    // Nothing set: what was spent and the rest, in whole cents.
    assert_eq!(cap(None, 0.0, 1.231, false, 0.1), 1.24);
    assert_eq!(cap(None, 0.45, 0.1, false, 0.1), 0.55);
    // Room for the next call, or the run could not go on at all.
    assert_eq!(cap(None, 0.45, 0.01, false, 0.2), 0.65);
    // Their own number, above and below what the run may take.
    assert_eq!(cap(Some(5), 0.45, 0.1, false, 0.1), 5.0);
    assert_eq!(cap(Some(5), 0.45, 80.0, false, 0.1), 5.0);
    // Once it was reached, only a number that covers the rest holds.
    assert_eq!(cap(Some(5), 4.9, 2.0, true, 0.1), 6.9);
    assert_eq!(cap(Some(5), 5.2, 2.0, false, 0.1), 7.2);
}

#[test]
fn going_on_asks_for_the_rest_on_top_of_what_the_job_spent() {
    let root = tempfile::tempdir().unwrap();
    let job = JobDir::create(
        root.path(),
        JobRecord {
            id: "demo".into(),
            modpack: root.path().to_string_lossy().into_owned(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "anthropic/claude-haiku-4-5".into(),
            options: JobOptions::default(),
            state: JobState::Running,
            pause: None,
            usage: Default::default(),
            created_ms: 1,
            updated_ms: 1,
        },
    )
    .unwrap();
    assert_eq!(Before::of(&job), Before::default());
    let files = files(3);
    let path = files[0].path.clone();
    let (key, text) = files[0].source.first().unwrap();
    job.checkpoint.start(json!({"identity": "x"})).unwrap();
    job.checkpoint
        .record_batch(
            &path,
            &[(key.clone(), source_digest(text), "번역".into())],
            false,
        )
        .unwrap();
    // A billed failure counts like any other attempt.
    for (cost, outcome) in [(0.4, Outcome::Failed), (0.05, Outcome::Answered)] {
        job.checkpoint
            .record_attempt(&Attempt {
                model: job.record.model.clone(),
                usage: UsageTotals {
                    calls: 1,
                    cost,
                    ..UsageTotals::default()
                },
                outcome,
            })
            .unwrap();
    }
    let model = catalog("anthropic", "claude-haiku-4-5");
    let run = chains(std::slice::from_ref(&model), std::slice::from_ref(&model));
    let left = Work::left(&job, &files, &[], None, false).unwrap();
    let rest = run.quote(&left, &job.record.options, None, &Before::of(&job));
    assert_eq!(rest.lines, 2);
    assert!((rest.spent_usd - 0.45).abs() < 1e-9);
    assert!(rest.cap_usd.unwrap() > 0.45);
    // A call the last cap refused fits under the next one.
    job.save_budget(Some(&JobBudget {
        cap_usd: 0.5,
        reached: true,
        refused_usd: Some(3.0),
        ..JobBudget::default()
    }))
    .unwrap();
    let covered = run.quote(&left, &job.record.options, None, &Before::of(&job));
    assert!(covered.cap_usd.unwrap() >= 3.45);
}

#[test]
fn a_run_whose_models_cannot_see_says_so_and_asks_nothing_for_pictures() {
    let sees = catalog("anthropic", "claude-haiku-4-5");
    let blind = unlisted("custom", "text-only");
    let options = JobOptions::default();
    let (plain, drawn) = (work(40), {
        let mut work = work(40);
        work.pictures = 20;
        work
    });
    let priced = |models: &Chains, work: &Work| quote(models, work, &options);
    let one = std::slice::from_ref;
    let seeing = chains(one(&sees), one(&sees));
    assert!(priced(&seeing, &drawn).sees);
    assert!(priced(&seeing, &drawn).expected_usd > priced(&seeing, &plain).expected_usd);
    // Whoever settles terms may do the seeing; a stand-in that can't gets
    // the same request, so its chain doesn't count.
    assert!(priced(&chains(one(&blind), one(&sees)), &drawn).sees);
    assert!(!priced(&chains(one(&blind), &[sees, blind.clone()]), &drawn).sees);
    let blind = chains(one(&blind), one(&blind));
    assert_eq!(priced(&blind, &drawn), priced(&blind, &plain));
}
