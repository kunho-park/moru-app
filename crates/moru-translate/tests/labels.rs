//! Label heads and the person's own glossary: a row a scoped rule covers
//! keeps that rule's rendering, and the job-wide head is decided without it.

use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::glossary::{LangPair, TermOrigin, TermRule};
use moru_translate::job::{JobDir, JobRecord, JobState};
use moru_translate::model::{messages_of, user_fields};
use moru_translate::prompt::{Messages, translations_answer};
use moru_translate::run::TermsRun;
use moru_translate::{
    JobControl, JobOptions, JobRun, LaneEvent, LaneFile, Reply, ScriptedModel, StaticTerms,
    TransportPolicy, run_job_with_terms,
};

const SOURCES: [(&str, &str); 3] = [
    ("a.x", "Charge: Battery"),
    ("b.y", "Charge: Spear"),
    ("b.z", "Charge: Horn"),
];

/// One run over the three rows in `order`, with the person's `Charge` →
/// 돌진 for `b.*`. The rows, the label-rule calls made, and whether a rule
/// was journaled.
async fn run(order: [&str; 3]) -> (IndexMap<String, String>, usize, bool) {
    let dir = tempfile::tempdir().unwrap();
    let mut job = JobDir::create(
        dir.path(),
        JobRecord {
            id: "labels".into(),
            modpack: dir.path().to_string_lossy().into_owned(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/lane".into(),
            options: JobOptions {
                max_concurrent: 1,
                max_refine: 0,
                ..JobOptions::default()
            },
            state: JobState::Running,
            pause: None,
            usage: Default::default(),
            created_ms: 0,
            updated_ms: 0,
        },
    )
    .unwrap();
    // A rules call would name the head 충전; the b rows follow the person.
    let lane = ScriptedModel::new("test/lane", |messages: &Messages| {
        let fields = user_fields(&messages.user);
        let entries: IndexMap<String, String> = serde_json::from_str(&fields["entries"]).unwrap();
        let out = entries
            .keys()
            .map(|key| {
                let text = match key.as_str() {
                    "a.x" => "차지: 배터리",
                    "b.y" => "돌진: 창",
                    "b.z" => "돌진: 뿔",
                    _ => "충전",
                };
                (key.clone(), text.to_owned())
            })
            .collect();
        Reply::text(translations_answer(&out))
    });
    let source: Entries = order
        .iter()
        .map(|key| {
            let (_, text) = SOURCES.iter().find(|(k, _)| k == key).unwrap();
            ((*key).to_owned(), (*text).to_owned())
        })
        .collect();
    let files = [LaneFile {
        path: "assets/mod/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "mod".into(),
        source,
        existing: Entries::new(),
    }];
    let terms = StaticTerms::new(vec![
        TermRule::new("Charge", "돌진", TermOrigin::Manual).with_scope(["b.*"]),
    ]);
    let control = JobControl::new();
    let outcome = run_job_with_terms(
        &mut job,
        JobRun {
            files: &files,
            model: &lane,
            terms: &terms,
            memory: None,
            control: &control,
            events: &|_: &LaneEvent| {},
            transport: TransportPolicy::default(),
        },
        TermsRun::default(),
    )
    .await
    .unwrap();
    let texts = outcome
        .entries
        .iter()
        .map(|entry| {
            (
                entry.key.clone(),
                entry.translated_text.clone().unwrap_or_default(),
            )
        })
        .collect();
    let asked = lane
        .requests()
        .iter()
        .filter(|request| messages_of(request).user.contains("recurring labels"))
        .count();
    let journaled = job
        .checkpoint
        .label_rules(&LangPair::new("en_us", "ko_kr"))
        .unwrap()
        .is_some_and(|rules| !rules.is_empty());
    (texts, asked, journaled)
}

#[tokio::test]
async fn label_heads_leave_rows_under_the_persons_scoped_rule_alone() {
    for order in [["a.x", "b.y", "b.z"], ["b.y", "b.z", "a.x"]] {
        let (texts, asked, journaled) = run(order).await;
        assert_eq!(texts["b.y"], "돌진: 창", "{order:?}");
        assert_eq!(texts["b.z"], "돌진: 뿔", "{order:?}");
        // The b rows don't count: one row is too few for a job-wide head,
        // so the a row keeps its own answer and no rule is asked for.
        assert_eq!(texts["a.x"], "차지: 배터리", "{order:?}");
        assert_eq!(asked, 0, "{order:?}");
        assert!(!journaled, "{order:?}");
    }
}
