use std::sync::Mutex;

use moru_core::batching::Entries;

use super::*;
use crate::context;
use crate::job::{JobOptions, JobRecord, JobState, PauseReason};
use crate::model::{Reply, ScriptedModel};

fn job(dir: &std::path::Path) -> JobDir {
    let record = JobRecord {
        id: "brief".into(),
        modpack: dir.to_string_lossy().into_owned(),
        source: "en_us".into(),
        target: "ko_kr".into(),
        model: "test/lead".into(),
        options: JobOptions::default(),
        state: JobState::Running,
        pause: None,
        usage: Default::default(),
        created_ms: 0,
        updated_ms: 0,
    };
    let job = JobDir::create(dir, record).unwrap();
    job.checkpoint.start(serde_json::json!({})).unwrap();
    job
}

fn pack(rows: usize) -> Vec<LaneFile> {
    let rows = (0..rows).map(|n| {
        (
            format!("dialogue.mill.miller.{n}"),
            format!("Bring me lamp number {n}!"),
        )
    });
    vec![LaneFile {
        path: "assets/mill/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "mill".into(),
        source: rows.collect::<Entries>(),
        existing: Entries::new(),
    }]
}

async fn written(
    job: &JobDir,
    files: &[LaneFile],
    model: &ScriptedModel,
) -> Result<Option<Brief>, Pause> {
    let scenes = context::scenes(files, &[], &context::QuestOrder::default());
    let (control, transport) = (JobControl::new(), TransportPolicy::default());
    let run = BriefRun {
        files,
        scenes: &scenes,
        pack: None,
        model,
        control: &control,
        events: &|_| {},
        transport: &transport,
    };
    write(job, run).await
}

#[tokio::test]
async fn a_brief_is_asked_for_twice_at_most_and_kept_with_the_job() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path());
    let answers = Mutex::new(vec![
        r#"{"about": "A haunted mill.", "voices": [{"who": "Miller", "level": "-해라", "how": "Curt", "name": "방앗간 주인",
            "tone": "짧은 반말"}, {"who": "Nobody"}], "rules": [], "told": "유령이 나오는 방앗간 이야기예요."}"#,
        "Let me think.",
    ]);
    let model = ScriptedModel::new("test/lead", move |messages| {
        assert!(messages.user.contains("Bring me lamp number 0!"));
        Reply::text(answers.lock().unwrap().pop().unwrap())
    });
    let brief = written(&job, &pack(30), &model).await.unwrap().unwrap();
    // What is for the person takes no room in a prompt.
    assert_eq!(brief.text(), "A haunted mill.\n- Miller: -해라. Curt");
    assert_eq!(brief.told, "유령이 나오는 방앗간 이야기예요.");
    assert_eq!(brief.voices[0].name, "방앗간 주인");
    assert_eq!(brief.voices[0].tone, "짧은 반말");
    assert_eq!(model.requests().len(), 2);
    assert_eq!(Brief::load(&job).unwrap(), Some(brief));
}

#[tokio::test]
async fn a_few_rows_need_no_brief_and_a_spent_account_ends_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path());
    let broke = ScriptedModel::new("test/lead", |_| {
        Reply::error(
            Some(429),
            "You have hit your usage limit. Try again in 37 minutes.",
        )
    });
    assert_eq!(written(&job, &pack(3), &broke).await, Ok(None));
    assert!(broke.requests().is_empty());
    let pause = written(&job, &pack(30), &broke).await.unwrap_err();
    assert_eq!(pause.reason, PauseReason::Quota);
    assert_eq!(Brief::load(&job).unwrap(), None);
}

#[test]
fn a_brief_from_before_opens() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path());
    let saved =
        r#"{"about": "A mill.", "voices": [{"who": "Miller", "how": "Curt"}], "rules": []}"#;
    fs::write(job.dir.join("brief.json"), saved).unwrap();
    let brief = Brief::load(&job).unwrap().unwrap();
    assert_eq!(brief.text(), "A mill.\n- Miller: Curt");
    assert_eq!(
        (brief.told.as_str(), brief.voices[0].name.as_str()),
        ("", "")
    );
}

#[test]
fn a_brief_stays_small_enough_for_every_prompt() {
    let long = "word ".repeat(400);
    let voices: Vec<Value> = (0..30)
        .map(|n| serde_json::json!({"who": n.to_string(), "how": long}))
        .collect();
    let answer =
        serde_json::json!({"about": long, "voices": voices, "rules": vec![long.clone(); 9]});
    let brief = Brief::read(&answer.to_string()).unwrap();
    assert!(brief.text().chars().count() < 5_600);
    assert!(brief.about.ends_with('…'));
    assert!(Brief::read(r#"{"about": ""}"#).is_err());
}
