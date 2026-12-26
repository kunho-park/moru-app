use moru_translate::review::Correction;

use super::super::fixtures::{ModelServer, Site, Told, now, open_told, run, unpriced, write_pack};
use super::*;

fn pair() -> ModelPair {
    ModelPair {
        fast: "openai-codex/gpt-6-luna".into(),
        strong: "openai-codex/gpt-6.1-terra".into(),
        pictures: Some("openai-codex/gpt-6.2-sol".into()),
    }
}

fn crew(settings: &Settings, preset: Preset) -> [String; 4] {
    let pair = pair();
    let RunCrew {
        translate,
        terms,
        review,
        merge,
        ..
    } = RunCrew::of(settings, Some(&pair), preset).unwrap();
    [translate, terms, review, merge]
}

#[test]
fn a_preset_puts_the_two_models_of_the_ai_to_work_and_keeps_the_persons_own() {
    let ModelPair { fast, strong, .. } = pair();
    let mut settings = Settings::default();
    let all = |model: &String| [(); 4].map(|()| model.clone());
    let fast_first = |translate: &str, rest: &String| {
        [
            translate.to_owned(),
            rest.clone(),
            rest.clone(),
            rest.clone(),
        ]
    };
    assert_eq!(crew(&settings, Preset::Quick), all(&fast));
    assert_eq!(
        crew(&settings, Preset::Balanced),
        fast_first(&fast, &strong)
    );
    assert_eq!(crew(&settings, Preset::Best), all(&strong));

    // A fast model of another maker leaves the reading to the strong one.
    settings.translate_model = "anthropic/claude-haiku-4-5".into();
    assert_eq!(
        crew(&settings, Preset::Balanced),
        fast_first("anthropic/claude-haiku-4-5", &strong)
    );
    // A stronger one of their own is not put behind a weaker one.
    settings.translate_model = "openai-codex/gpt-6.2-sol".into();
    assert_eq!(
        crew(&settings, Preset::Best),
        all(&settings.translate_model)
    );
    // Everything they named for themselves holds.
    settings.review_model = "deepseek/deepseek-v4-pro".into();
    settings.terms_model = "google/gemini-3.8-flash".into();
    assert_eq!(
        crew(&settings, Preset::Balanced),
        [
            "openai-codex/gpt-6.2-sol",
            "google/gemini-3.8-flash",
            "deepseek/deepseek-v4-pro",
            "deepseek/deepseek-v4-pro",
        ]
    );
    // Nothing named and nothing connected.
    assert_eq!(
        RunCrew::of(&Settings::default(), None, Preset::Balanced),
        None
    );
}

#[test]
fn pictures_are_read_by_the_preset_or_by_whom_the_person_named() {
    let pair = pair();
    let read = |settings: &Settings, preset| {
        let crew = RunCrew::of(settings, Some(&pair), preset).unwrap();
        (crew.options(settings, None).pictures_model, crew.pictures)
    };
    let mut settings = Settings::default();
    assert_eq!(read(&settings, Preset::Quick), (None, pair.fast.clone()));
    assert_eq!(
        read(&settings, Preset::Balanced),
        (None, pair.strong.clone())
    );
    let sol = "openai-codex/gpt-6.2-sol".to_owned();
    settings.pictures_model = sol.clone();
    for preset in Preset::ALL {
        assert_eq!(read(&settings, preset), (Some(sol.clone()), sol.clone()));
    }
}

/// The job as 2.0 leaves one it finished: none of the files and options that
/// came after it.
fn as_2_0_left_it(wb: &Workbench, id: &str) {
    let mut job = wb.open_job(id).unwrap();
    for file in ["approved.json", "after.json", "auto.json", "quality.json"] {
        let _ = fs::remove_file(job.dir.join(file));
    }
    job.record.options = JobOptions {
        minecraft_version: job.record.options.minecraft_version.take(),
        curate_terms: true,
        ..JobOptions::default()
    };
    job.save().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_2_0_translation_is_read_over_whole_with_one_action() {
    let root = tempfile::tempdir().unwrap();
    let pack = root.path().join("pack");
    write_pack(&pack);
    let (server, site) = (ModelServer::start().await, Site::start().await);
    let wb = open_told(
        root.path(),
        &server,
        "ollama/fixture",
        Told::default(),
        Some(&site),
    )
    .await;
    let order = Order {
        review: Some(ReviewDepth::Off),
        scope: Some(Scope::default()),
        ..Order::default()
    };
    let id = run(&wb, order).await.id;
    as_2_0_left_it(&wb, &id);
    // The person never chose a depth of their own.
    let mut settings = wb.settings();
    settings.review = None;
    wb.save_settings(settings).await.unwrap();

    let job = now(&wb, &id);
    assert_eq!((job.state, job.quality), (JobState::Completed, None));
    assert!(job.after.unwrap().place.state == "off");
    let quote = wb.job_quote(id.clone(), None, true).await.unwrap();
    assert_eq!(quote.lines, 0);
    assert!(quote.minutes.unwrap().0 > 0.0);

    server.take_lines();
    server.corrects("Punch a tree", "나무를 주먹으로 쳐요");
    let order = Order {
        apply: Some(true),
        ..Order::default()
    };
    wb.review_job(id.clone(), order).await.unwrap();
    assert!(wb.run_due(now_ms()).await);
    // Every sentence was read, and none translated again.
    assert!(server.take_lines().is_empty());
    let read = server.take_reviewed();
    assert!(
        read.contains("Punch a tree") && read.contains("Turn the gear"),
        "{read:?}"
    );
    let job = now(&wb, &id);
    assert_eq!(job.state, JobState::Completed);
    let quality = job.quality.unwrap();
    assert_eq!(quality.corrected.values().sum::<usize>(), 1);
    wb.finish_due(now_ms()).await;
    let quests = fs::read_to_string(pack.join("config/ftbquests/quests/chapters/one.snbt"));
    assert!(quests.unwrap().contains("나무를 주먹으로 쳐요"));

    // It is not read a second time by a run that only goes on.
    let rows = wb.review_rows(id.clone(), ReviewFilter::All).await.unwrap();
    let corrected = rows.iter().find_map(|row| row.corrected.as_ref()).unwrap();
    assert_eq!(
        corrected,
        &Correction {
            before: Some("번역 Punch a tree".into()),
            category: moru_translate::review::FindingCategory::Style,
            reason: Some("말투".into()),
            model: "ollama/fixture".into(),
        }
    );
    assert!(!rows.iter().any(|row| row.reviewed));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_that_was_called_off_leaves_the_translation_finished() {
    let root = tempfile::tempdir().unwrap();
    write_pack(&root.path().join("pack"));
    let server = ModelServer::start().await;
    let wb = open_told(
        root.path(),
        &server,
        "ollama/fixture",
        Told::default(),
        None,
    )
    .await;
    let id = run(&wb, unpriced()).await.id;
    wb.finish_due(now_ms()).await;
    let after = now(&wb, &id).after;
    // While it waits for its turn, and while it runs.
    wb.review_job(id.clone(), Order::default()).await.unwrap();
    wb.cancel_job(&id).unwrap();
    assert_eq!(now(&wb, &id).state, JobState::Completed);

    let controls = wb.clone();
    let _heard = super::super::fixtures::react(&wb, move |event| {
        if event["message"]["event"] == "batch_started" {
            controls.cancel_job(event["id"].as_str().unwrap()).unwrap();
        }
    });
    wb.review_job(id.clone(), Order::default()).await.unwrap();
    assert!(wb.run_due(now_ms()).await);
    let job = now(&wb, &id);
    assert_eq!(job.state, JobState::Completed);
    // Nothing about it is new: it is neither delivered nor told again.
    assert_eq!(job.after, after);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setting_saved_after_a_start_leaves_what_the_start_was_told() {
    let root = tempfile::tempdir().unwrap();
    write_pack(&root.path().join("pack"));
    let (server, site) = (ModelServer::start().await, Site::start().await);
    let told = Told::default();
    let wb = open_told(root.path(), &server, "ollama/fixture", told, Some(&site)).await;
    assert!(wb.settings().auto_upload);
    let private = Order {
        share: Some(false),
        slow: Some(true),
        ..Order::default()
    };
    run(&wb, private).await;
    let patch = |patch: serde_json::Value| wb.patch_settings(patch.as_object().unwrap().clone());
    let saved = patch(serde_json::json!({"target": "ja_jp", "translation": {"max_refine": 1}}));
    let saved = saved.await.unwrap();
    assert_eq!(
        (saved.target.as_str(), saved.translation.max_refine),
        ("ja_jp", 1)
    );
    assert!(!saved.auto_upload && saved.translation.slow);
}
