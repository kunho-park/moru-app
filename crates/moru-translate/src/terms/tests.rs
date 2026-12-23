use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use moru_core::batching::Entries;
use moru_core::glossary::miner::TermCandidate;
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{GlossaryStore, LangPair, TermOrigin, TermRule};
use moru_core::scene::{RowRef, Scene, SceneKind};
use serde_json::json;

use super::curate::{CurateRun, accept, curate_job, mine};
use super::desk::{Desk, Raised, Row};
use super::ledger::{Ledger, LedgerView};
use super::{
    LedgerEntry, LedgerOrigin, MAX_ANSWER_CALLS, MAX_MESSAGES, MessageKind, QUESTIONS_PER_CALL,
    Reason, Recipient, Sender, TermLog, TermMessage, read_messages,
};
use crate::brief::Brief;
use crate::finish::ReviewDepth;
use crate::job::{JobDir, JobOptions, JobRecord, JobState, LedgerCall};
use crate::lane::{LaneEvent, LaneFile, Stage, TransportPolicy};
use crate::model::{Reply, ScriptedModel};
use crate::prompt::{self, Messages};

fn pair() -> LangPair {
    LangPair::new("en_us", "ko_kr")
}

fn job(dir: &std::path::Path) -> JobDir {
    JobDir::create(
        dir,
        JobRecord {
            id: "terms".into(),
            modpack: dir.to_string_lossy().into_owned(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/curator".into(),
            options: JobOptions {
                curate_terms: true,
                max_concurrent: 2,
                ..JobOptions::default()
            },
            state: JobState::Running,
            pause: None,
            usage: Default::default(),
            created_ms: 0,
            updated_ms: 0,
        },
    )
    .unwrap()
}

fn file() -> LaneFile {
    let mut source = Entries::new();
    source.insert("item.mod.storm_hammer".into(), "Storm Hammer".into());
    source.insert("item.mod.void_lantern".into(), "Void Lantern".into());
    source.insert(
        "tip.hammer".into(),
        "Strike twice with the Storm Hammer to call lightning".into(),
    );
    source.insert("tip.reactor".into(), "The Ender Reactor needs fuel".into());
    source.insert("tip.reactor2".into(), "Feed the Ender Reactor".into());
    LaneFile {
        path: "assets/mod/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "mod".into(),
        source,
        existing: Entries::new(),
    }
}

fn candidates(rows: &[(&str, usize)]) -> Vec<TermCandidate> {
    rows.iter()
        .map(|(term, count)| TermCandidate {
            term: (*term).into(),
            kind: None,
            count: *count,
            from_name_key: true,
            contexts: Vec::new(),
        })
        .collect()
}

#[test]
fn mining_skips_what_the_glossary_has() {
    let file = file();
    let known = [TermRule::new(
        "Void Lantern",
        "공허 랜턴",
        TermOrigin::Manual,
    )];
    let mined = mine(
        "en_us",
        file.source.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        &known,
        || false,
    )
    .unwrap();
    let terms: Vec<&str> = mined.iter().map(|c| c.term.as_str()).collect();
    assert!(terms.contains(&"Storm Hammer"));
    assert!(terms.contains(&"Ender Reactor"));
    assert!(!terms.contains(&"Void Lantern"));
}

#[test]
fn an_answer_settles_its_own_candidates_and_only_what_a_line_can_carry() {
    let sent = candidates(&[
        ("Storm Hammer", 3),
        ("Ender Reactor", 2),
        ("Charge", 4),
        ("Welcome Home", 2),
        ("Pale Lamp", 2),
    ]);
    let chunk: Vec<&TermCandidate> = sent.iter().collect();
    let answer = json!({
        "1": " 폭풍 망치 ",
        // A rendering equal to the term keeps it as it is.
        "2": "Ender Reactor",
        "3": [
            {"to": "충전량", "when": "what a battery holds"},
            {"to": "돌진", "when": "a bull's attack"},
            {"to": "돌진", "when": "the same again"}
        ],
        "4": null,
        "5": "{{ARG}} 등불",
        "9": "유령"
    });
    let decisions = prompt::parse_decisions(&answer.to_string()).unwrap();
    let accepted = accept(&pair(), &chunk, &decisions);
    let entries: Vec<(&str, Option<&str>, Option<&str>)> = accepted
        .iter()
        .map(|entry| {
            let rendering = entry.rendering.as_deref();
            (entry.source.as_str(), rendering, entry.note.as_deref())
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("Storm Hammer", Some("폭풍 망치"), None),
            ("Ender Reactor", None, None),
            ("Charge", Some("충전량"), Some("what a battery holds")),
            ("Charge", Some("돌진"), Some("a bull's attack")),
        ]
    );
}

/// A curator that answers its calls with `answers`, one after another, and
/// what it was asked.
fn curator(answers: Vec<String>) -> (Arc<ScriptedModel>, Arc<Mutex<Vec<Messages>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let asked = seen.clone();
    let turns = Mutex::new(answers.into_iter());
    let model = ScriptedModel::new("test/curator", move |messages: &Messages| {
        asked.lock().unwrap().push(messages.clone());
        match turns.lock().unwrap().next() {
            Some(text) => Reply::text(text).costing(100, 20, 0.01),
            None => Reply::error(Some(400), "no turn left"),
        }
    });
    (Arc::new(model), seen)
}

#[tokio::test]
async fn curation_asks_again_for_an_unreadable_answer_and_becomes_ledger_version_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = job(dir.path());
    let store = GlossaryStore::new(dir.path().join("glossaries"));
    let base = RunGlossary::new(pair(), Vec::new());
    let (model, asked) = curator(vec![
        "I cannot tell.".into(),
        json!({"1": "폭풍 해머", "2": null, "3": "공허의 등불"}).to_string(),
        json!({"1": {"fault": "sound", "to": "폭풍 망치"}, "2": "lantern / void lamp"}).to_string(),
    ]);
    let events = Mutex::new(Vec::new());
    let sink = |event: &LaneEvent| events.lock().unwrap().push(event.clone());
    let files = [file()];
    let scenes = [Scene {
        id: "talk".into(),
        kind: SceneKind::Dialogue,
        rows: vec![RowRef {
            file: files[0].path.clone(),
            key: "tip.hammer".into(),
        }],
        about: "At the forge".into(),
        notes: vec!["said by Bram".into()],
        shown: Vec::new(),
    }];
    let brief = Brief {
        about: "A pack about storms.".into(),
        ..Brief::default()
    };
    let control = crate::JobControl::new();
    let run = || CurateRun {
        files: &files,
        scenes: &scenes,
        brief: Some(&brief),
        model: model.as_ref(),
        control: &control,
        events: &sink,
        store: Some(&store),
        transport: TransportPolicy::default(),
    };
    let curated = curate_job(&mut job, &base, run()).await.unwrap().unwrap();
    // Each candidate comes with a line that mentions it and who says it.
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 3);
    assert!(asked[0].system.contains("A pack about storms."));
    let line = "1. Storm Hammer — item of mod, in 2 rows: \
        \"Strike twice with the Storm Hammer to call lightning\" (said by Bram)";
    assert!(asked[0].user.contains(line), "{}", asked[0].user);
    assert!(asked[0].user.contains("2. Ender Reactor — in 2 rows:"));
    // A name nobody mentions is settled with the others.
    assert!(asked[0].user.contains("3. Void Lantern — item of mod"));
    // Then all of them are read over as one table, with what tells the
    // things apart.
    let table = "## Names\n1. Storm Hammer — item of mod, in 2 rows → 폭풍 해머: \
        \"Strike twice with the Storm Hammer to call lightning\" (said by Bram)\n\
        2. Void Lantern — item of mod → 공허의 등불";
    assert!(asked[2].user.ends_with(table), "{}", asked[2].user);
    assert_eq!(curated.usage.calls, 3);
    assert_eq!(job.record.usage.calls, 3);
    let settled = curated.entries.iter().map(|entry| entry.target());
    assert_eq!(settled.collect::<Vec<_>>(), ["폭풍 망치", "공허의 등불"]);
    // Journaled as the ledger's version 1, kept as the person's rows.
    let state = job.checkpoint.terms(&pair()).unwrap();
    assert!(state.curated);
    assert_eq!(state.ledger.version(), 1);
    assert_eq!(
        store
            .load(&pair())
            .iter()
            .map(|rule| (rule.source.as_str(), rule.origin))
            .collect::<Vec<_>>(),
        [
            ("Storm Hammer", TermOrigin::Extracted),
            ("Void Lantern", TermOrigin::Extracted)
        ]
    );
    let finished = LaneEvent::Stage {
        stage: Stage::Terms,
        done: 3,
        total: 3,
    };
    assert!(events.lock().unwrap().contains(&finished));
    let summary = read_messages(&job.dir).unwrap();
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].kind, MessageKind::Curated);
    assert_eq!((summary[0].rows, summary[0].ledger), (2, 1));
    // Resumed: the journal's result, no call.
    let calls = model.requests().len();
    let again = curate_job(&mut job, &base, run()).await.unwrap().unwrap();
    assert_eq!(again.entries, curated.entries);
    assert_eq!(model.requests().len(), calls);
}

#[tokio::test]
async fn two_things_of_one_name_are_asked_about_side_by_side() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = job(dir.path());
    let (model, asked) = curator(vec![
        json!({"1": "서리 랜턴", "2": {"why": "랜턴", "to": "서리 랜턴"}}).to_string(),
        "{}".into(),
        json!({"1": {"why": "얼음꽃이라 서리와 구별", "to": "상고대 랜턴"}}).to_string(),
    ]);
    let mut lamps = file();
    lamps.source = [
        ("block.mod.frost_lantern", "Frost Lantern"),
        ("block.mod.rime_lantern", "Rime Lantern"),
        ("tip.rime", "The Rime Lantern never melts in the sun."),
    ]
    .into_iter()
    .map(|(key, text)| (key.to_owned(), text.to_owned()))
    .collect();
    let files = [lamps];
    let control = crate::JobControl::new();
    let events = Mutex::new(Vec::new());
    let sink = |event: &LaneEvent| {
        if let LaneEvent::Named { .. } = event {
            events.lock().unwrap().push(event.clone());
        }
    };
    let base = RunGlossary::new(pair(), Vec::new());
    let run = CurateRun {
        files: &files,
        scenes: &[],
        brief: None,
        model: model.as_ref(),
        control: &control,
        events: &sink,
        store: None,
        transport: TransportPolicy::default(),
    };
    let curated = curate_job(&mut job, &base, run).await.unwrap().unwrap();
    let targets = curated.entries.iter().map(LedgerEntry::target);
    assert_eq!(targets.collect::<Vec<_>>(), ["상고대 랜턴", "서리 랜턴"]);
    let asked = asked.lock().unwrap().clone();
    let last = "Put it right, unless it has to be so.\n\
        1. Rime Lantern — block of mod, in 2 rows → 서리 랜턴 [like 2]: \
        \"The Rime Lantern never melts in the sun.\"\n\
        2. Frost Lantern — block of mod → 서리 랜턴 [like 1]";
    assert!(asked[2].user.ends_with(last), "{}", asked[2].user);
    // Each name was told when it was settled, and the one again that changed.
    let named = |source: &str, target: &str, before: Option<&str>, why: Option<&str>, rows| {
        LaneEvent::Named {
            source: source.into(),
            target: target.into(),
            before: before.map(str::to_owned),
            why: why.map(str::to_owned),
            rows,
        }
    };
    let told = [
        named("Frost Lantern", "서리 랜턴", None, Some("랜턴"), 1),
        named("Rime Lantern", "서리 랜턴", None, None, 2),
        named(
            "Rime Lantern",
            "상고대 랜턴",
            Some("서리 랜턴"),
            Some("얼음꽃이라 서리와 구별"),
            2,
        ),
    ];
    let events = events.into_inner().unwrap();
    assert!(
        told.iter().all(|event| events.contains(event)),
        "{events:?}"
    );
    assert_eq!(events.len(), 3);
}

#[tokio::test]
async fn a_chunk_nobody_can_read_an_answer_to_is_skipped_after_two_retries() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = job(dir.path());
    let (model, _) = curator(vec![
        "nonsense".into(),
        "nonsense".into(),
        "nonsense".into(),
    ]);
    let files = [file()];
    let control = crate::JobControl::new();
    let curated = curate_job(
        &mut job,
        &RunGlossary::new(pair(), Vec::new()),
        CurateRun {
            files: &files,
            scenes: &[],
            brief: None,
            model: model.as_ref(),
            control: &control,
            events: &|_| {},
            store: None,
            transport: TransportPolicy::default(),
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert!(curated.entries.is_empty());
    assert_eq!(model.requests().len(), 3);
}

/// The quick preset does without a second look, and one that nobody can read
/// an answer to leaves the names as they are.
#[tokio::test]
async fn names_stay_without_a_second_look() {
    let named = json!({"1": "폭풍 해머", "2": null, "3": "공허의 등불"}).to_string();
    let unread = || "I cannot tell.".to_owned();
    for (review, answers) in [
        (ReviewDepth::Flagged, vec![named.clone()]),
        (
            ReviewDepth::Full,
            vec![named.clone(), unread(), unread(), unread()],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path());
        job.record.options.review = review;
        let calls = answers.len();
        let (model, _) = curator(answers);
        let files = [file()];
        let control = crate::JobControl::new();
        let run = CurateRun {
            files: &files,
            scenes: &[],
            brief: None,
            model: model.as_ref(),
            control: &control,
            events: &|_| {},
            store: None,
            transport: TransportPolicy::default(),
        };
        let base = RunGlossary::new(pair(), Vec::new());
        let curated = curate_job(&mut job, &base, run).await.unwrap().unwrap();
        let targets = curated.entries.iter().map(LedgerEntry::target);
        assert_eq!(targets.collect::<Vec<_>>(), ["폭풍 해머", "공허의 등불"]);
        assert_eq!(model.requests().len(), calls);
    }
}

#[test]
fn ledger_records_replay_and_old_journals_have_none() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path());
    job.checkpoint.start(json!({})).unwrap();
    assert_eq!(job.ledger().unwrap(), Ledger::default());
    let mut ledger = Ledger::default();
    let curated = ledger.decide(
        "Storm Hammer",
        Some("폭풍 망치".into()),
        &[],
        LedgerOrigin::Curated,
    );
    job.checkpoint
        .record_ledger(&pair(), LedgerCall::Curation, &[curated])
        .unwrap();
    let answer = ledger.decide(
        "Storm Hammer",
        Some("천둥 망치".into()),
        &[],
        LedgerOrigin::Answer,
    );
    job.checkpoint
        .record_ledger(&pair(), LedgerCall::Answer, &[answer])
        .unwrap();
    job.checkpoint
        .record_ledger(&pair(), LedgerCall::Answer, &[])
        .unwrap();
    let state = job.checkpoint.load().unwrap().terms(&pair());
    assert_eq!(state.ledger, ledger);
    assert_eq!(state.answer_calls, 2);
    assert_eq!(
        state.ledger.get("storm hammer", &[]).unwrap().target(),
        "천둥 망치"
    );
    assert!(
        job.checkpoint
            .terms(&LangPair::new("en_us", "ja_jp"))
            .unwrap()
            .ledger
            .is_empty()
    );
}

/// A journal that takes every ledger change.
fn recorded(_: LedgerCall, _: &[LedgerEntry]) -> std::io::Result<()> {
    Ok(())
}

/// A journal that can't be written.
fn full(_: LedgerCall, _: &[LedgerEntry]) -> std::io::Result<()> {
    Err(std::io::Error::other("no space left"))
}

fn row<'r>(file: &'r str, key: &'r str, source: &'r str, output: &'r str) -> Row<'r> {
    Row {
        file,
        key,
        source,
        protected: source,
        raw: output,
        output,
    }
}

fn observe(desk: &Desk, rows: &[Row<'_>], batch: u64, seen: u64) -> Vec<Raised> {
    desk.observe(
        rows,
        &Sender::Lane {
            request_id: batch,
            file: "f".into(),
        },
        batch,
        seen,
        &pair(),
        &|_, _| None,
        true,
        &recorded,
    )
    .unwrap()
}

fn opened(raised: &[Raised]) -> Vec<(Reason, String)> {
    raised
        .iter()
        .filter_map(|raised| match raised {
            Raised::Opened(question) => Some((question.reason, question.term.clone())),
            Raised::Settled(..) => None,
        })
        .collect()
}

#[test]
fn a_name_translated_two_ways_is_a_duplicate() {
    let desk = Desk::default();
    assert!(
        observe(
            &desk,
            &[row("a", "item.x.hammer", "Storm Hammer", "폭풍 망치")],
            1,
            0
        )
        .is_empty()
    );
    // The same answer again asks nothing.
    assert!(
        observe(
            &desk,
            &[row("b", "item.y.hammer", "Storm Hammer", "폭풍 망치")],
            2,
            0
        )
        .is_empty()
    );
    let raised = observe(
        &desk,
        &[row("c", "block.z.hammer", "Storm Hammer", "스톰 해머")],
        3,
        0,
    );
    assert_eq!(
        opened(&raised),
        [(Reason::Duplicate, "Storm Hammer".to_owned())]
    );
    let Raised::Opened(question) = &raised[0] else {
        unreachable!()
    };
    assert_eq!(question.ranked(), ["폭풍 망치", "스톰 해머"]);
    assert_eq!(question.rows.len(), 3);
}

/// Two entity renderings and the effect's own: one question for the
/// entities, decided for their keys only.
#[test]
fn a_duplicate_is_asked_and_decided_per_kind_of_key() {
    let desk = Desk::default();
    observe(
        &desk,
        &[row("a", "entity.minecraft.wither", "Wither", "위더")],
        1,
        0,
    );
    observe(
        &desk,
        &[row("b", "effect.minecraft.wither", "Wither", "시듦")],
        2,
        0,
    );
    let raised = observe(
        &desk,
        &[row("c", "entity.mymod.wither_boss", "Wither", "위더 보스")],
        3,
        0,
    );
    let [Raised::Opened(question)] = raised.as_slice() else {
        panic!("one question: {}", raised.len())
    };
    assert_eq!(question.reason, Reason::Duplicate);
    assert_eq!(question.scope, ["entity.*"]);
    assert_eq!(question.ranked(), ["위더", "위더 보스"]);
    assert_eq!(question.rows.len(), 2);
    let asked = desk.take().unwrap();
    let answers = IndexMap::from([("1".to_owned(), Some("위더".to_owned()))]);
    let [done] = desk
        .answered(asked, Some(&answers), &recorded)
        .unwrap()
        .try_into()
        .ok()
        .unwrap();
    assert_eq!(done.entry.key_scope, ["entity.*"]);
    assert_eq!(
        desk.duplicates(),
        [("Wither".to_owned(), "entity".to_owned(), "위더".to_owned())]
    );
    // The decision holds for entity keys, never for the effect.
    let view = LedgerView::of(&{
        let mut ledger = Ledger::default();
        ledger.apply([done.entry.clone()]);
        ledger
    });
    assert_eq!(
        view.select([("entity.mymod.wither_boss", "Wither")], || false)
            .unwrap()
            .len(),
        1
    );
    assert!(
        view.select([("effect.minecraft.wither", "Wither")], || false)
            .unwrap()
            .is_empty()
    );
    assert!(desk.sweep(&recorded).unwrap().is_empty());
}

#[test]
fn homographs_under_different_kinds_of_keys_are_no_duplicate() {
    let desk = Desk::default();
    observe(
        &desk,
        &[row("a", "entity.minecraft.wither", "Wither", "위더")],
        1,
        0,
    );
    let raised = observe(
        &desk,
        &[row("a", "effect.minecraft.wither", "Wither", "시듦")],
        2,
        0,
    );
    assert!(raised.is_empty());
}

#[test]
fn an_undecided_candidate_read_two_ways_across_batches_is_unresolved() {
    let desk = Desk::default();
    desk.watch(&candidates(&[("Ender Reactor", 4)]));
    let first = observe(
        &desk,
        &[row(
            "a",
            "tip.a",
            "Ender Reactor: Fuel",
            "엔더 원자로: 연료",
        )],
        1,
        0,
    );
    assert!(first.is_empty());
    // Two renderings inside one batch are no evidence yet.
    let same = observe(
        &desk,
        &[row("a", "tip.b", "Ender Reactor: Heat", "엔더 반응로: 열")],
        1,
        0,
    );
    assert!(same.is_empty());
    let raised = observe(
        &desk,
        &[row(
            "a",
            "tip.c",
            "Ender Reactor: Core",
            "엔더 반응로: 코어",
        )],
        2,
        0,
    );
    assert_eq!(
        opened(&raised),
        [(Reason::Unresolved, "Ender Reactor".to_owned())]
    );
    // A sentence that only mentions the term is never read for a rendering.
    let other = Desk::default();
    other.watch(&candidates(&[("Ender Reactor", 4)]));
    observe(
        &other,
        &[row(
            "a",
            "tip.d",
            "Feed the Ender Reactor",
            "엔더 원자로에 넣어요",
        )],
        1,
        0,
    );
    let none = observe(
        &other,
        &[row(
            "a",
            "tip.e",
            "Cool the Ender Reactor",
            "반응로를 식혀요",
        )],
        2,
        0,
    );
    assert!(none.is_empty());
}

#[test]
fn a_row_that_ignores_a_decision_its_batch_saw_is_a_violation() {
    let desk = Desk::default();
    let mut ledger = Ledger::default();
    ledger.decide(
        "Storm Hammer",
        Some("폭풍 망치".into()),
        &[],
        LedgerOrigin::Answer,
    );
    desk.restore(ledger, 0);
    let ok = observe(
        &desk,
        &[row(
            "a",
            "tip.a",
            "Strike once with the Storm Hammer, then wait.",
            "폭풍 망치로 한 번 쳐요.",
        )],
        1,
        1,
    );
    assert!(ok.is_empty());
    // Decided after the batch was sent: reconcile fixes it, nobody asks.
    let late = observe(
        &desk,
        &[row(
            "a",
            "tip.b",
            "The Storm Hammer calls lightning, sometimes.",
            "스톰 해머가 번개를 불러요.",
        )],
        2,
        0,
    );
    assert!(late.is_empty());
    let raised = observe(
        &desk,
        &[row(
            "a",
            "tip.c",
            "Swing the Storm Hammer at a mob, carefully.",
            "스톰 해머를 휘둘러요.",
        )],
        3,
        1,
    );
    assert_eq!(
        opened(&raised),
        [(Reason::Violation, "Storm Hammer".to_owned())]
    );
}

#[test]
fn a_row_ignoring_the_persons_rule_is_settled_for_that_rule_only() {
    let desk = Desk::default();
    let base = |_: &str, term: &str| {
        (term == "Storm Hammer").then(|| ("폭풍 망치".to_owned(), Vec::new()))
    };
    let lane = Sender::Lane {
        request_id: 1,
        file: "f".into(),
    };
    let followed = desk
        .observe(
            &[row("a", "item.a", "Storm Hammer", "폭풍 망치")],
            &lane,
            1,
            0,
            &pair(),
            &base,
            true,
            &recorded,
        )
        .unwrap();
    assert!(followed.is_empty());
    let raised = desk
        .observe(
            &[row("a", "item.b", "Storm Hammer", "스톰 해머")],
            &lane,
            2,
            0,
            &pair(),
            &base,
            true,
            &recorded,
        )
        .unwrap();
    let [Raised::Settled(question, entry)] = raised.as_slice() else {
        panic!("not settled")
    };
    assert_eq!(question.reason, Reason::Violation);
    assert_eq!(question.rows.len(), 1);
    assert_eq!(entry.origin, LedgerOrigin::User);
    assert_eq!(entry.key_scope, Vec::<String>::new());
    assert!(desk.duplicates().is_empty());
    assert_eq!(desk.open_count(), 0);
}

/// `Charge` under two scoped rules of the person's: `item.a.*` → 충전 and
/// `item.b.*` → 돌진.
fn charge_rules(key: &str, term: &str) -> Option<(String, Vec<String>)> {
    if term != "Charge" {
        return None;
    }
    if key.starts_with("item.a.") {
        Some(("충전".to_owned(), vec!["item.a.*".to_owned()]))
    } else if key.starts_with("item.b.") {
        Some(("돌진".to_owned(), vec!["item.b.*".to_owned()]))
    } else {
        None
    }
}

fn observe_charge(desk: &Desk, key: &str, output: &str, batch: u64) -> Vec<Raised> {
    desk.observe(
        &[row("f", key, "Charge", output)],
        &Sender::Lane {
            request_id: batch,
            file: "f".into(),
        },
        batch,
        0,
        &pair(),
        &charge_rules,
        true,
        &recorded,
    )
    .unwrap()
}

#[test]
fn rows_following_their_own_scoped_rules_are_no_duplicate() {
    let desk = Desk::default();
    assert!(observe_charge(&desk, "item.a.charge", "충전", 1).is_empty());
    assert!(observe_charge(&desk, "item.b.charge", "돌진", 2).is_empty());
    assert!(desk.sweep(&recorded).unwrap().is_empty());
    assert_eq!(desk.open_count(), 0);
    assert!(desk.duplicates().is_empty());
    assert!(desk.leftovers().is_empty());
}

#[test]
fn an_unruled_row_is_asked_about_alone() {
    let desk = Desk::default();
    observe_charge(&desk, "item.a.charge", "충전", 1);
    observe_charge(&desk, "item.b.charge", "돌진", 2);
    let raised = observe_charge(&desk, "item.c.charge", "차지", 3);
    let [Raised::Opened(question)] = raised.as_slice() else {
        panic!("one question: {}", raised.len())
    };
    assert_eq!(question.reason, Reason::Duplicate);
    assert_eq!(
        question.rows.iter().cloned().collect::<Vec<_>>(),
        [("f".to_owned(), "item.c.charge".to_owned())]
    );
    assert_eq!(question.scope, ["item.c.charge"]);
    assert_eq!(question.renderings.len(), 3);
    let asked = desk.take().unwrap();
    let answers = IndexMap::from([("1".to_owned(), Some("충전".to_owned()))]);
    let [done] = desk
        .answered(asked, Some(&answers), &recorded)
        .unwrap()
        .try_into()
        .ok()
        .unwrap();
    assert_eq!(done.entry.key_scope, ["item.c.charge"]);
    let view = LedgerView::of(&{
        let mut ledger = Ledger::default();
        ledger.apply([done.entry.clone()]);
        ledger
    });
    assert!(
        view.select([("item.b.charge", "Charge")], || false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        view.select([("item.c.charge", "Charge")], || false)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn twenty_questions_a_call_and_the_cap_leaves_the_rest_for_review() {
    let desk = Desk::default();
    for i in 0..25 {
        let term = format!("Item Number{i}");
        let a = format!("물건 {i}");
        let b = format!("아이템 {i}");
        observe(&desk, &[row("a", &format!("item.a.{i}"), &term, &a)], 1, 0);
        observe(&desk, &[row("a", &format!("block.b.{i}"), &term, &b)], 2, 0);
    }
    assert_eq!(desk.open_count(), 25);
    let asked = desk.take().unwrap();
    assert_eq!(asked.len(), QUESTIONS_PER_CALL);
    let mut answers = IndexMap::new();
    for (index, question) in asked.iter().enumerate() {
        let first = question.ranked()[0].clone();
        // One answer outside the renderings is refused and asked again.
        let choice = if index == 0 {
            Some("엉뚱한 답".to_owned())
        } else {
            Some(first)
        };
        answers.insert((index + 1).to_string(), choice);
    }
    let settled = desk.answered(asked, Some(&answers), &recorded).unwrap();
    assert_eq!(settled.len(), QUESTIONS_PER_CALL - 1);
    let versions: Vec<u64> = settled.iter().map(|done| done.entry.version).collect();
    assert!(versions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(desk.open_count(), 6);
    // The cap counts every call, answered or not.
    desk.restore(Ledger::default(), MAX_ANSWER_CALLS);
    assert!(desk.take().is_none());
    let notes = desk.leftovers();
    assert_eq!(notes.values().flatten().count(), 12);
    assert!(
        notes
            .values()
            .flatten()
            .all(|note| note.starts_with("Inconsistent term"))
    );
}

#[test]
fn the_view_selects_answers_for_prompts_and_supersedes_saved_curation() {
    let mut ledger = Ledger::default();
    ledger.apply([LedgerEntry {
        source: "Storm Hammer".into(),
        rendering: Some("폭풍 망치".into()),
        key_scope: Vec::new(),
        note: None,
        origin: LedgerOrigin::Curated,
        version: 1,
    }]);
    let view = LedgerView::of(&ledger);
    let saved = TermRule::new("Storm Hammer", "폭풍 망치", TermOrigin::Extracted);
    assert!(!view.supersedes(&saved));
    ledger.decide("Storm Hammer", None, &[], LedgerOrigin::Answer);
    let view = LedgerView::of(&ledger);
    assert!(view.supersedes(&saved));
    let selected = view
        .select([("tip", "Swing the Storm Hammer")], || false)
        .unwrap();
    assert_eq!(selected.len(), 1);
    assert!(view.prompts(&selected[0]));
    // Keeping the term: the rule's target is the term itself.
    assert_eq!(selected[0].target, "Storm Hammer");
}

#[test]
fn the_log_keeps_ids_across_reopens_and_bounds_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let message = |id| TermMessage {
        id,
        at_ms: 0,
        from: Sender::Checker,
        to: Recipient::Terms,
        kind: MessageKind::Question,
        reason: Some(Reason::Duplicate),
        term: "Storm Hammer".into(),
        renderings: Some(vec!["a".into(), "b".into()]),
        decided: None,
        rows: 2,
        ledger: 0,
    };
    let log = TermLog::start(dir.path()).unwrap();
    for id in 1..=(MAX_MESSAGES as u64 + 700) {
        log.append(&message(id)).unwrap();
    }
    // A torn last line is skipped.
    std::fs::OpenOptions::new()
        .append(true)
        .open(log.path())
        .and_then(|mut file| std::io::Write::write_all(&mut file, b"{\"id\":9"))
        .unwrap();
    let kept = read_messages(dir.path()).unwrap();
    assert_eq!(kept.len(), MAX_MESSAGES);
    assert_eq!(kept.last().unwrap().id, MAX_MESSAGES as u64 + 700);
    assert_eq!(
        TermLog::open(dir.path()).next_id(),
        MAX_MESSAGES as u64 + 701
    );
    assert!(read_messages(&dir.path().join("none")).unwrap().is_empty());
}

#[test]
fn answers_keep_a_null_decision_apart_from_none() {
    let mut answer = TermMessage {
        id: 1,
        at_ms: 0,
        from: Sender::Terms,
        to: Recipient::Lane { request_id: 7 },
        kind: MessageKind::Answer,
        reason: Some(Reason::Unresolved),
        term: "Better Blockz".into(),
        renderings: None,
        decided: Some(None),
        rows: 3,
        ledger: 2,
    };
    let text = serde_json::to_value(&answer).unwrap();
    assert_eq!(text["decided"], serde_json::Value::Null);
    assert_eq!(text["to"], json!({"kind": "lane", "request_id": 7}));
    assert!(text.get("renderings").is_none());
    assert_eq!(serde_json::from_value::<TermMessage>(text).unwrap(), answer);
    answer.decided = None;
    let question = serde_json::to_value(&answer).unwrap();
    assert!(question.get("decided").is_none());
}

#[test]
fn old_job_records_have_the_desk_off() {
    let old: JobOptions = serde_json::from_value(json!({
        "batch_size": 30, "max_batch_chars": 8000, "max_concurrent": 15,
        "max_refine": 2, "use_graph": true
    }))
    .unwrap();
    assert!(!old.curate_terms && !old.term_questions && old.terms_model.is_none());
}

mod ceiling {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use moru_llm::{AssistantMessage, Block, Protocol, Request};
    use tokio::sync::Semaphore;

    use super::*;
    use crate::model::{BoxFuture, TranslationModel};

    /// A curator whose calls wait until the test lets them answer.
    struct Gated {
        inflight: AtomicUsize,
        /// The most calls in flight at once since the test last reset it.
        peak: AtomicUsize,
        gate: Semaphore,
    }

    impl TranslationModel for Gated {
        fn id(&self) -> String {
            "test/curator".into()
        }

        fn complete<'a>(&'a self, _: &'a Request) -> BoxFuture<'a, AssistantMessage> {
            Box::pin(async move {
                let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                self.gate.acquire().await.unwrap().forget();
                self.inflight.fetch_sub(1, Ordering::SeqCst);
                let mut message =
                    AssistantMessage::new(Protocol::OpenAiCompletions, "test", "curator");
                message.content.push(Block::Text {
                    text: r#"{"1": null}"#.into(),
                    signature: None,
                });
                message
            })
        }
    }

    async fn reach(model: &Gated, calls: usize) {
        for _ in 0..1000 {
            if model.inflight.load(Ordering::SeqCst) == calls {
                return;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!(
            "{} calls in flight, not {calls}",
            model.inflight.load(Ordering::SeqCst)
        );
    }

    /// Lets the curation see what changed before the test goes on.
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    #[tokio::test]
    async fn curation_follows_a_ceiling_moved_while_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path());
        job.record.options.max_concurrent = 6;
        let mut source = Entries::new();
        for i in 0..1000 {
            source.insert(format!("item.mod.n{i}"), format!("Widget Mark{i}"));
            source.insert(format!("tip.n{i}"), format!("Turn Widget Mark{i} twice."));
        }
        let files = [LaneFile {
            path: "assets/mod/lang/en_us.json".into(),
            handler: "language".into(),
            namespace: "mod".into(),
            source,
            existing: Entries::new(),
        }];
        let model = Gated {
            inflight: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            gate: Semaphore::new(0),
        };
        let control = crate::JobControl::new();
        let base = RunGlossary::new(pair(), Vec::new());
        let driver = async {
            reach(&model, 6).await;
            assert_eq!(model.peak.load(Ordering::SeqCst), 6);
            // Lowered under six calls: they finish, then one at a time.
            control.set_concurrency(1);
            settle().await;
            model.peak.store(0, Ordering::SeqCst);
            model.gate.add_permits(6);
            reach(&model, 1).await;
            for _ in 0..3 {
                model.gate.add_permits(1);
                settle().await;
                assert_eq!(model.inflight.load(Ordering::SeqCst), 1);
            }
            assert_eq!(model.peak.load(Ordering::SeqCst), 1);
            // Raised: up to four at once again.
            control.set_concurrency(4);
            reach(&model, 4).await;
            settle().await;
            assert_eq!(model.peak.load(Ordering::SeqCst), 4);
            assert_eq!(model.inflight.load(Ordering::SeqCst), 4);
            model.gate.add_permits(1_000);
        };
        let (curated, ()) = tokio::join!(
            curate_job(
                &mut job,
                &base,
                CurateRun {
                    files: &files,
                    scenes: &[],
                    brief: None,
                    model: &model,
                    control: &control,
                    events: &|_| {},
                    store: None,
                    transport: TransportPolicy::default(),
                },
            ),
            driver
        );
        let curated = curated.unwrap().unwrap();
        // The names, and the word they share.
        assert_eq!(curated.usage.calls, 21);
        assert!(curated.entries.is_empty());
        // Kept for resume, as a lane keeps it.
        assert_eq!(job.record.options.max_concurrent, 4);
        let saved = JobDir::open(dir.path(), "terms").unwrap();
        assert_eq!(saved.record.options.max_concurrent, 4);
    }
}

mod journal {
    use moru_core::glossary::LangPair;

    use super::*;
    use crate::job::{Pause, PauseReason};
    use crate::prompt::{answer, asked};
    use crate::run::{TermsRun, run_job_with_terms};
    use crate::{JobControl, JobRun, StaticTerms, Stop};

    fn two_names(desk: &Desk) {
        for (term, a, b) in [
            ("Storm Hammer", "폭풍 망치", "스톰 해머"),
            ("Void Lantern", "공허 등불", "보이드 랜턴"),
        ] {
            observe(desk, &[row("a", "item.x.one", term, a)], 1, 0);
            observe(desk, &[row("b", "item.y.two", term, b)], 2, 0);
        }
    }

    #[test]
    fn a_failed_ledger_write_shows_nothing_and_reopens_the_questions() {
        let desk = Desk::default();
        two_names(&desk);
        let asked = desk.take().unwrap();
        let answers = IndexMap::from([
            ("1".to_owned(), Some(asked[0].ranked()[0].clone())),
            ("2".to_owned(), Some(asked[1].ranked()[0].clone())),
        ]);
        assert!(desk.answered(asked, Some(&answers), &full).is_err());
        assert_eq!(desk.view().version, 0);
        assert_eq!(desk.open_count(), 2);
        assert!(desk.duplicates().is_empty());
        // Asked again, the decisions are recorded once, together.
        let writes = Mutex::new(Vec::new());
        let journal = |call: LedgerCall, entries: &[LedgerEntry]| {
            writes.lock().unwrap().push((call, entries.len()));
            Ok(())
        };
        let asked = desk.take().unwrap();
        let settled = desk.answered(asked, Some(&answers), &journal).unwrap();
        assert_eq!(settled.len(), 2);
        assert_eq!(*writes.lock().unwrap(), [(LedgerCall::Answer, 2)]);
        assert_eq!(desk.view().version, 2);
        assert_eq!(desk.open_count(), 0);
    }

    #[test]
    fn a_failed_settle_write_leaves_the_persons_rule_unannounced() {
        let desk = Desk::default();
        let base = |_: &str, term: &str| {
            (term == "Storm Hammer").then(|| ("폭풍 망치".to_owned(), Vec::new()))
        };
        let lane = Sender::Checker;
        let rows = [row("a", "item.b", "Storm Hammer", "스톰 해머")];
        let failed = desk.observe(&rows, &lane, 1, 0, &pair(), &base, true, &full);
        assert!(failed.is_err());
        assert_eq!(desk.view().version, 0);
        let settled = desk
            .observe(&rows, &lane, 2, 0, &pair(), &base, true, &recorded)
            .unwrap();
        assert!(matches!(settled.as_slice(), [Raised::Settled(..)]));
        assert_eq!(desk.view().version, 1);
    }

    fn labels() -> Vec<LaneFile> {
        let file = |label: &str| LaneFile {
            path: format!("{label}/lang/en_us.json"),
            handler: "language".into(),
            namespace: "mod".into(),
            source: [(format!("tip.{label}"), format!("Ender Reactor: {label}"))].into(),
            existing: Entries::new(),
        };
        ["Fuel", "Heat", "Core"].map(file).into()
    }

    /// Runs `job` with a translator that calls the reactor something else
    /// for each row until it is decided.
    async fn run(job: &mut JobDir, files: &[LaneFile]) -> (crate::LaneOutcome, Vec<TermMessage>) {
        let lane = ScriptedModel::new("test/lane", |messages: &Messages| {
            let decided = messages.user.contains("Ender Reactor → 엔더 반응로");
            let rows = asked(&messages.user).into_iter().map(|row| {
                let (name, label) = match row.text.rsplit(' ').next().unwrap() {
                    "Fuel" => ("엔더 원자로", "연료"),
                    "Heat" => ("엔더 반응로", "열"),
                    _ => ("엔더 리액터", "코어"),
                };
                let name = if decided { "엔더 반응로" } else { name };
                (row.id, format!("{name}: {label}"))
            });
            Reply::text(answer(rows))
        });
        let terms = ScriptedModel::new("test/terms", |_: &Messages| {
            Reply::text(json!({"1": "엔더 반응로"}).to_string())
        });
        let messages = Mutex::new(Vec::new());
        let events = |event: &LaneEvent| {
            if let LaneEvent::TermMessage { message } = event {
                messages.lock().unwrap().push(message.clone());
            }
        };
        let control = JobControl::new();
        let outcome = run_job_with_terms(
            job,
            JobRun {
                files,
                model: &lane,
                terms: &StaticTerms::new(Vec::new()),
                memory: None,
                control: &control,
                events: &events,
                transport: TransportPolicy::default(),
            },
            TermsRun {
                model: Some(&terms),
            },
        )
        .await
        .unwrap();
        (outcome, messages.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_ledger_the_journal_refused_is_asked_again_on_resume() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path());
        job.record.model = "test/lane".into();
        job.record.options = JobOptions {
            term_questions: true,
            max_concurrent: 1,
            batch_size: 1,
            max_refine: 0,
            ..JobOptions::default()
        };
        let files = labels();
        job.checkpoint.fail("ledger", true);
        let (outcome, messages) = run(&mut job, &files).await;
        assert!(matches!(
            outcome.stop,
            Stop::Paused(Pause {
                reason: PauseReason::Journal,
                ..
            })
        ));
        assert!(messages.iter().all(|m| m.kind == MessageKind::Question));
        assert_eq!(messages.len(), 1);
        assert!(job.ledger().unwrap().is_empty());
        assert_eq!(job.record.state, JobState::Paused);

        job.checkpoint.fail("ledger", false);
        let (outcome, messages) = run(&mut job, &files).await;
        assert_eq!(outcome.stop, Stop::Completed);
        let kinds: Vec<_> = messages.iter().map(|m| m.kind).collect();
        assert_eq!(kinds, [MessageKind::Question, MessageKind::Answer]);
        let state = job
            .checkpoint
            .terms(&LangPair::new("en_us", "ko_kr"))
            .unwrap();
        assert_eq!(state.answer_calls, 1);
        assert_eq!(state.ledger.version(), 1);
        assert!(outcome.entries.iter().all(|entry| {
            entry
                .translated_text
                .as_ref()
                .unwrap()
                .starts_with("엔더 반응로")
        }));
    }
}
