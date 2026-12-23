//! The term desk inside a run: a label two files translated apart becomes a
//! question, the term model's answer a new ledger version, and every row of
//! the name ends with the decided answer.

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::glossary::{LangPair, TermOrigin, TermRule};
use moru_translate::job::{JobDir, JobRecord, JobState};
use moru_translate::prompt::{Messages, answer, asked};
use moru_translate::run::TermsRun;
use moru_translate::terms::{MessageKind, Reason, read_messages};
use moru_translate::{
    JobControl, JobOptions, JobRun, LaneEvent, LaneFile, Reply, ScriptedModel, StaticTerms,
    TermMessage, TransportPolicy, run_job_with_terms,
};
use serde_json::json;

fn file(path: &str, key: &str) -> LaneFile {
    let mut source = Entries::new();
    source.insert(key.into(), "Storm Hammer".into());
    LaneFile {
        path: path.into(),
        handler: "language".into(),
        namespace: "mod".into(),
        source,
        existing: Entries::new(),
    }
}

#[tokio::test]
async fn a_duplicate_is_asked_answered_and_reconciled() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = JobDir::create(
        dir.path(),
        JobRecord {
            id: "desk".into(),
            modpack: dir.path().to_string_lossy().into_owned(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/lane".into(),
            options: JobOptions {
                term_questions: true,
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
    // Each file's lane picks its own rendering of the name.
    let lane = ScriptedModel::new("test/lane", |messages: &Messages| {
        let rows = asked(&messages.user).into_iter().map(|row| {
            let text = if row.id == "1" {
                "폭풍 망치"
            } else {
                "스톰 해머"
            };
            (row.id, text)
        });
        Reply::text(answer(rows))
    });
    let questions = Arc::new(Mutex::new(Vec::new()));
    let seen = questions.clone();
    let terms_model = ScriptedModel::new("test/terms", move |messages: &Messages| {
        seen.lock().unwrap().push(messages.user.clone());
        Reply::text(json!({"1": "폭풍 망치"}).to_string())
    });
    let files = [
        file("a/lang/en_us.json", "gui.mod.hammer"),
        file("b/lang/en_us.json", "gui.other.hammer"),
    ];
    let messages = Mutex::new(Vec::<TermMessage>::new());
    let events = |event: &LaneEvent| {
        if let LaneEvent::TermMessage { message } = event {
            messages.lock().unwrap().push(message.clone());
        }
    };
    let control = JobControl::new();
    let outcome = run_job_with_terms(
        &mut job,
        JobRun {
            files: &files,
            model: &lane,
            terms: &StaticTerms::new(Vec::new()),
            memory: None,
            control: &control,
            events: &events,
            transport: TransportPolicy::default(),
        },
        TermsRun {
            model: Some(&terms_model),
            ..TermsRun::default()
        },
    )
    .await
    .unwrap();

    // One question, then its answer, the ledger one version on.
    let messages = messages.into_inner().unwrap();
    assert_eq!(messages.len(), 2, "{messages:?}");
    let (question, answer) = (&messages[0], &messages[1]);
    assert_eq!(question.kind, MessageKind::Question);
    assert_eq!(question.reason, Some(Reason::Duplicate));
    assert_eq!(question.term, "Storm Hammer");
    assert_eq!(question.rows, 2);
    assert_eq!(answer.kind, MessageKind::Answer);
    assert_eq!(answer.term, question.term);
    assert_eq!(answer.decided, Some(Some("폭풍 망치".to_owned())));
    assert!(question.id < answer.id && question.ledger < answer.ledger);
    assert_eq!(read_messages(&job.dir).unwrap(), messages);
    // The question reached the term model as data, in quotes.
    let questions = questions.lock().unwrap();
    assert_eq!(questions.len(), 1);
    assert!(
        questions[0].contains("1. \"Storm Hammer\" — so far"),
        "{}",
        questions[0]
    );

    // Reconciled: both rows carry the decided answer, journaled as such.
    let texts: Vec<_> = outcome
        .entries
        .iter()
        .map(|entry| entry.translated_text.as_deref().unwrap_or_default())
        .collect();
    assert_eq!(texts, ["폭풍 망치", "폭풍 망치"]);
    let ledger = job.ledger().unwrap();
    assert_eq!(ledger.version(), 1);
    let decided: Vec<&str> = ledger.entries().map(|entry| entry.target()).collect();
    assert_eq!(decided, ["폭풍 망치"]);
    let state = job.checkpoint.load().unwrap();
    assert_eq!(
        state.terms(&LangPair::new("en_us", "ko_kr")).answer_calls,
        1
    );
    assert!(
        state
            .entries
            .values()
            .all(|entry| entry.text == "폭풍 망치")
    );
}

/// `Wither` as two mobs and an effect: the mobs have one answer, which
/// nobody has to ask about, and the effect keeps its own name.
#[tokio::test]
async fn one_name_has_one_answer_for_each_kind_of_thing() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = JobDir::create(
        dir.path(),
        JobRecord {
            id: "wither".into(),
            modpack: dir.path().to_string_lossy().into_owned(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/lane".into(),
            options: JobOptions {
                term_questions: true,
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
    let lane = ScriptedModel::new("test/lane", |messages: &Messages| {
        let scenes = messages.user.split("## ");
        let rows = scenes.flat_map(|scene| {
            let effect = scene.contains("of the kind effect");
            let text = if effect { "시듦" } else { "위더" };
            asked(scene).into_iter().map(move |row| (row.id, text))
        });
        Reply::text(answer(rows))
    });
    let terms_model = ScriptedModel::new("test/terms", |_: &Messages| panic!("nothing to ask"));
    let mut wither = file("a/lang/en_us.json", "entity.minecraft.wither");
    wither.source = [("entity.minecraft.wither".to_owned(), "Wither".to_owned())]
        .into_iter()
        .collect();
    let mut boss = file("b/lang/en_us.json", "entity.mymod.wither_boss");
    boss.source = [("entity.mymod.wither_boss".to_owned(), "Wither".to_owned())]
        .into_iter()
        .collect();
    let mut effect = file("c/lang/en_us.json", "effect.minecraft.wither");
    effect.source = [("effect.minecraft.wither".to_owned(), "Wither".to_owned())]
        .into_iter()
        .collect();
    let files = [wither, boss, effect];
    let messages = Mutex::new(Vec::<TermMessage>::new());
    let events = |event: &LaneEvent| {
        if let LaneEvent::TermMessage { message } = event {
            messages.lock().unwrap().push(message.clone());
        }
    };
    let control = JobControl::new();
    let outcome = run_job_with_terms(
        &mut job,
        JobRun {
            files: &files,
            model: &lane,
            terms: &StaticTerms::new(Vec::new()),
            memory: None,
            control: &control,
            events: &events,
            transport: TransportPolicy::default(),
        },
        TermsRun {
            model: Some(&terms_model),
            ..TermsRun::default()
        },
    )
    .await
    .unwrap();
    let messages = messages.into_inner().unwrap();
    assert!(messages.is_empty(), "{messages:?}");
    let asked: usize = lane
        .requests()
        .iter()
        .map(|request| asked(&moru_translate::model::messages_of(request).user).len())
        .sum();
    assert_eq!(asked, 2);
    let texts: IndexMap<_, _> = outcome
        .entries
        .iter()
        .map(|entry| {
            (
                entry.key.as_str(),
                entry.translated_text.as_deref().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(texts["entity.minecraft.wither"], "위더");
    assert_eq!(texts["entity.mymod.wither_boss"], "위더");
    assert_eq!(texts["effect.minecraft.wither"], "시듦");
    assert!(job.ledger().unwrap().is_empty());
}

/// A run over `Charge` rows with the person's two scoped rules, `item.a.*` →
/// 충전 and `item.b.*` → 돌진; the lane would call every one 차지.
async fn charge_run(
    dir: &std::path::Path,
    keys: &[&str],
) -> (Vec<TermMessage>, IndexMap<String, String>, JobDir) {
    let mut job = JobDir::create(
        dir,
        JobRecord {
            id: "charge".into(),
            modpack: dir.to_string_lossy().into_owned(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/lane".into(),
            options: JobOptions {
                term_questions: true,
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
    let lane = ScriptedModel::new("test/lane", |messages: &Messages| {
        let rows = asked(&messages.user).into_iter();
        Reply::text(answer(rows.map(|row| (row.id, "차지"))))
    });
    let terms_model = ScriptedModel::new("test/terms", |_: &Messages| panic!("nothing to ask"));
    let rules = StaticTerms::new(vec![
        TermRule::new("Charge", "충전", TermOrigin::Manual).with_scope(["item.a.*"]),
        TermRule::new("Charge", "돌진", TermOrigin::Manual).with_scope(["item.b.*"]),
    ]);
    let files: Vec<LaneFile> = keys
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let mut file = file(&format!("{i}/lang/en_us.json"), key);
            file.source = [((*key).to_owned(), "Charge".to_owned())]
                .into_iter()
                .collect();
            file
        })
        .collect();
    let messages = Mutex::new(Vec::<TermMessage>::new());
    let events = |event: &LaneEvent| {
        if let LaneEvent::TermMessage { message } = event {
            messages.lock().unwrap().push(message.clone());
        }
    };
    let control = JobControl::new();
    let outcome = run_job_with_terms(
        &mut job,
        JobRun {
            files: &files,
            model: &lane,
            terms: &rules,
            memory: None,
            control: &control,
            events: &events,
            transport: TransportPolicy::default(),
        },
        TermsRun {
            model: Some(&terms_model),
            ..TermsRun::default()
        },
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
    (messages.into_inner().unwrap(), texts, job)
}

#[tokio::test]
async fn rows_under_the_persons_scoped_rules_keep_them_and_the_others_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let (messages, texts, job) = charge_run(
        dir.path(),
        &["item.a.charge", "item.b.charge", "item.c.charge"],
    )
    .await;
    assert!(messages.is_empty(), "{messages:?}");
    assert!(job.ledger().unwrap().is_empty());
    assert_eq!(texts["item.a.charge"], "충전");
    assert_eq!(texts["item.b.charge"], "돌진");
    assert_eq!(texts["item.c.charge"], "차지");
}
