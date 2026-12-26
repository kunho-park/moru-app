//! A text that its files have in several rows, a quest's description or an
//! item's tooltip, is one text from the first call to the last edit: asked
//! for once, judged and remembered whole, and written line by line.

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use indexmap::IndexMap;
use moru_core::glossary::LangPair;
use moru_core::lock::Lock;
use moru_core::scanner::Scanner;
use moru_core::tm::Tm;
use moru_translate::job::now_ms;
use moru_translate::previous::{self, Kind, Previous, Source};
use moru_translate::prompt::{self, Messages, answer, asked};
use moru_translate::review::{ManualEdit, Review, ReviewError, ReviewFilter, ReviewRow};
use moru_translate::{
    EntryStatus, JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneFile,
    LaneOutcome, Reply, ScriptedModel, StaticTerms, Stop, TmMemory, TransportPolicy, UsageTotals,
    lane_files, run_job,
};
use serde_json::json;

const QUEST: &str = r##"{
    id: "1A2B3C4D5E6F7081"
    quests: [{
        id: "2A2B3C4D5E6F7082"
        title: "A Dark Place"
        description: [
            "   Bring the &#3AADE4Frost Lamp&f and"
            "   some oil to the &#FF8800Old Mill&f."
            ""
            "It is dark in there."
        ]
    }]
}"##;
const ERRAND: &str = "Bring the {{COLOR1}}Frost Lamp{{COLOR2}} and\n\
                      some oil to the {{COLOR3}}Old Mill{{COLOR2}}.";
/// The mill comes first now, and both colours are in the first line.
const DONE: &str = "{{COLOR3}}오래된 방앗간{{COLOR2}}에 {{COLOR1}}서리 등불{{COLOR2}}과\n\
                    기름을 가져오세요.";
const WICK: &str = "Burns for {{ARG}} hours when the\n{{COLOR}}wick{{RESET}} is fresh.";

/// A pack with a quest and a tooltip that go on from line to line.
fn mill(root: &Path) -> Vec<LaneFile> {
    let quests = root.join("config/ftbquests/quests/chapters/mill.snbt");
    fs::create_dir_all(quests.parent().unwrap()).unwrap();
    fs::write(quests, QUEST).unwrap();
    let lang = root.join("kubejs/assets/mill/lang/en_us.json");
    fs::create_dir_all(lang.parent().unwrap()).unwrap();
    let rows = json!({
        "item.mill.lamp.tooltip1": "Burns for %s hours when the",
        "item.mill.lamp.tooltip2": "§bwick§r is fresh.",
    });
    fs::write(lang, rows.to_string()).unwrap();
    let scan = Scanner::new("en_us", "ko_kr", &[]).scan(root).unwrap();
    lane_files(&scan, None).0
}

fn job(root: &Path, id: &str) -> JobDir {
    JobDir::create(
        &root.join("jobs"),
        JobRecord {
            id: id.into(),
            modpack: root.join("pack").to_string_lossy().into_owned(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/model".into(),
            options: JobOptions {
                max_concurrent: 1,
                max_refine: 1,
                use_graph: false,
                reuse_previous: true,
                ..JobOptions::default()
            },
            state: JobState::Running,
            pause: None,
            usage: UsageTotals::default(),
            created_ms: now_ms(),
            updated_ms: now_ms(),
        },
    )
    .unwrap()
}

/// Answers each text with what `said` has for it the first, second … time.
fn model(said: &'static [(&'static str, &'static [&'static str])]) -> ScriptedModel {
    let times: Mutex<IndexMap<String, usize>> = Mutex::default();
    ScriptedModel::new("test/model", move |messages: &Messages| {
        let mut times = times.lock().unwrap();
        Reply::text(answer(asked(&messages.user).into_iter().map(|row| {
            let time = times.entry(row.text.clone()).or_default();
            let known = said.iter().find(|(text, _)| *text == row.text);
            let text = match known {
                Some((_, answers)) => answers[(*time).min(answers.len() - 1)].to_owned(),
                None => format!("{} 번역", row.text.split(' ').next().unwrap_or_default()),
            };
            *time += 1;
            (row.id, text)
        })))
    })
}

const RIGHT: &[(&str, &[&str])] = &[
    (ERRAND, &[DONE]),
    (
        WICK,
        &["{{ARG}}시간 동안 타오릅니다,\n{{COLOR}}심지{{RESET}}가 새것이라면."],
    ),
];

async fn run(
    job: &mut JobDir,
    files: &[LaneFile],
    model: &ScriptedModel,
    memory: Option<&TmMemory>,
) -> LaneOutcome {
    let outcome = run_job(
        job,
        JobRun {
            files,
            model,
            terms: &StaticTerms::default(),
            memory,
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy {
                backoff_base: Duration::from_millis(2),
                backoff_max: Duration::from_millis(8),
                ..TransportPolicy::default()
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);
    outcome
}

/// The texts `model` was asked for, call by call.
fn requested(model: &ScriptedModel) -> Vec<Vec<String>> {
    let requests = model.requests();
    let users = requests
        .iter()
        .map(|request| moru_translate::model::messages_of(request).user);
    users
        .map(|user| {
            prompt::asked(&user)
                .into_iter()
                .map(|row| row.text)
                .collect()
        })
        .collect()
}

fn text<'o>(outcome: &'o LaneOutcome, key: &str) -> (EntryStatus, Option<&'o str>) {
    let row = outcome.entries.iter().find(|row| row.key.ends_with(key));
    let row = row.unwrap_or_else(|| panic!("no row {key}"));
    (row.status, row.translated_text.as_deref())
}

const FIRST: &str = "   &#FF8800오래된 방앗간&f에 &#3AADE4서리 등불&f과";
const SECOND: &str = "   기름을 가져오세요.";

#[tokio::test]
async fn it_is_asked_for_once_written_line_by_line_and_never_asked_for_again() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("pack");
    let files = mill(&pack);
    let mut first = job(dir.path(), "first");
    let memory = TmMemory::new(Tm::open_in_memory().unwrap(), StaticTerms::default(), "");
    let translator = model(RIGHT);
    let outcome = run(&mut first, &files, &translator, Some(&memory)).await;
    let texts: Vec<String> = requested(&translator).concat();
    assert_eq!(texts.iter().filter(|text| *text == ERRAND).count(), 1);
    assert!(
        texts.iter().all(|text| !text.starts_with("some oil")),
        "{texts:?}"
    );
    assert_eq!(
        text(&outcome, "description[0]"),
        (EntryStatus::Passed, Some(FIRST))
    );
    assert_eq!(
        text(&outcome, "description[1]"),
        (EntryStatus::Passed, Some(SECOND))
    );

    // In the game's files line by line, in the lock as one text.
    let out = dir.path().join("out");
    let made = moru_translate::export(&first, &out.to_string_lossy(), &files).unwrap();
    assert!(made.refused.is_empty(), "{:?}", made.refused);
    let quests = made
        .override_files
        .iter()
        .find(|file| file.ends_with("mill.snbt"));
    let quests = fs::read_to_string(quests.unwrap()).unwrap();
    for line in [FIRST, SECOND, "It 번역"] {
        assert!(quests.contains(line), "{quests}");
    }
    let lock = Lock::parse(&fs::read_to_string(made.lock_path.unwrap()).unwrap()).unwrap();
    let locked: Vec<_> = lock
        .files()
        .values()
        .flat_map(|file| file.entries())
        .filter(|(_, entry)| entry.translation().contains('\n'))
        .map(|(key, entry)| (key.as_str(), entry.translation()))
        .collect();
    assert_eq!(
        locked,
        [
            (
                "quests[0].description[0]",
                format!("{FIRST}\n{SECOND}").as_str()
            ),
            (
                "item.mill.lamp.tooltip1",
                "%s시간 동안 타오릅니다,\n§b심지§r가 새것이라면."
            ),
        ]
    );

    // The memory has it whole, and so has the next version of the pack.
    let nobody = ScriptedModel::new("test/model", |_: &Messages| {
        Reply::error(None, "nobody asks")
    });
    let mut second = job(dir.path(), "second");
    let again = run(&mut second, &files, &nobody, Some(&memory)).await;
    assert_eq!(
        text(&again, "description[1]"),
        (EntryStatus::TmHit, Some(SECOND))
    );
    let naming = previous::naming(
        &pack.to_string_lossy(),
        &LangPair::new("en_us", "ko_kr"),
        None,
    );
    let source = Source {
        kind: Kind::Job,
        version: None,
        lock,
    };
    let kept = Previous::decide(&[source], &files, &naming, || false).unwrap();
    let third = job(dir.path(), "third");
    kept.save(&third.dir).unwrap();
    let mut third = JobDir::open(&dir.path().join("jobs"), "third").unwrap();
    let update = run(&mut third, &files, &nobody, None).await;
    for (key, line) in [("description[0]", FIRST), ("description[1]", SECOND)] {
        assert_eq!(text(&update, key), (EntryStatus::Previous, Some(line)));
    }
    assert!(nobody.requests().is_empty());
}

#[tokio::test]
async fn what_the_game_fills_in_stays_in_its_line_and_missing_breaks_are_put_in() {
    let dir = tempfile::tempdir().unwrap();
    let files = mill(&dir.path().join("pack"));
    let mut job = job(dir.path(), "job");
    let translator = model(&[
        (
            ERRAND,
            &[
                "{{COLOR1}}서리 등불{{COLOR2}}과 기름을 {{COLOR3}}오래된 방앗간{{COLOR2}}으로 가져오세요.",
            ],
        ),
        (
            WICK,
            &[
                "{{COLOR}}심지{{RESET}}가 새것이면\n{{ARG}}시간 동안 타오릅니다.",
                "{{ARG}}시간 동안 타오릅니다,\n{{COLOR}}심지{{RESET}}가 새것이라면.",
            ],
        ),
    ]);
    let outcome = run(&mut job, &files, &translator, None).await;
    assert_eq!(
        text(&outcome, "tooltip1"),
        (EntryStatus::Passed, Some("%s시간 동안 타오릅니다,"))
    );
    assert_eq!(
        text(&outcome, "tooltip2"),
        (EntryStatus::Passed, Some("§b심지§r가 새것이라면."))
    );
    let repairs: Vec<String> = translator
        .requests()
        .iter()
        .flat_map(|request| asked(&moru_translate::model::messages_of(request).user))
        .flat_map(|row| row.wrong)
        .collect();
    assert_eq!(repairs, ["{{ARG}} belongs in line 1 and in no other"]);
    // One line came back for two: cut where the source is about to be.
    let (_, first) = text(&outcome, "description[0]");
    let (_, second) = text(&outcome, "description[1]");
    assert_eq!(first, Some("   &#3AADE4서리 등불&f과 기름을"));
    assert_eq!(second, Some("   &#FF8800오래된 방앗간&f으로 가져오세요."));
}

#[tokio::test]
async fn one_that_never_comes_right_keeps_every_line_of_its_source() {
    let dir = tempfile::tempdir().unwrap();
    let files = mill(&dir.path().join("pack"));
    let mut job = job(dir.path(), "job");
    let memory = TmMemory::new(Tm::open_in_memory().unwrap(), StaticTerms::default(), "");
    let translator = model(&[
        (
            ERRAND,
            &["{{COLOR1}}서리 등불{{COLOR2}}과\n기름을 가져오세요."],
        ),
        (
            WICK,
            &["{{COLOR}}심지{{RESET}}가 새것이면\n{{ARG}}시간 동안 타오릅니다."],
        ),
    ]);
    let outcome = run(&mut job, &files, &translator, Some(&memory)).await;
    for key in ["description[0]", "description[1]", "tooltip1", "tooltip2"] {
        assert_eq!(text(&outcome, key).0, EntryStatus::Failed, "{key}");
    }
    let out = dir.path().join("out");
    let made = moru_translate::export(&job, &out.to_string_lossy(), &files).unwrap();
    let quests = made
        .override_files
        .iter()
        .find(|file| file.ends_with("mill.snbt"));
    let quests = fs::read_to_string(quests.unwrap()).unwrap();
    for line in ["   Bring the &#3AADE4Frost Lamp&f and", "It 번역"] {
        assert!(quests.contains(line), "{quests}");
    }
    let (_, withheld) = Review::new(&job).file_outputs(&files).unwrap();
    assert_eq!(withheld.failed(), 4);
}

fn row(job: &JobDir, key: &str) -> ReviewRow {
    let rows = Review::new(job).list(ReviewFilter::All).unwrap();
    let mut rows = rows.into_iter().filter(|row| row.id.key.ends_with(key));
    rows.next().unwrap_or_else(|| panic!("no row {key}"))
}

#[tokio::test]
async fn a_hand_edit_of_one_line_is_judged_with_the_others_and_all_of_them_stay() {
    let dir = tempfile::tempdir().unwrap();
    let files = mill(&dir.path().join("pack"));
    let mut job = job(dir.path(), "job");
    run(&mut job, &files, &model(RIGHT), None).await;
    let (first, second) = (row(&job, "description[0]"), row(&job, "description[1]"));
    let review = Review::new(&job);
    let edit = |row: &ReviewRow, text: &str| ManualEdit {
        id: row.id.clone(),
        text: text.to_owned(),
    };
    // Both colours of the text are in its first line.
    let one = edit(&second, "   &#FF8800기름&f을 가져오세요.");
    let blocked = review.propose_manual(std::slice::from_ref(&one)).unwrap();
    assert!(blocked.changes[0].issues.iter().any(|issue| issue.blocking));
    assert!(matches!(
        review.commit(&blocked, std::slice::from_ref(&second.id)),
        Err(ReviewError::InvalidEdit { .. })
    ));
    // With the first line without it, it is right.
    let both = [edit(&first, "   방앗간에 &#3AADE4서리 등불&f과"), one];
    let moved = review.propose_manual(&both).unwrap();
    assert!(moved.changes.iter().all(|change| change.issues.is_empty()));
    let batch = review
        .commit(&moved, &[first.id.clone(), second.id.clone()])
        .unwrap();
    review.undo(batch.id).unwrap();

    let own = edit(&second, "   기름을 챙겨 오세요.");
    let preview = review.propose_manual(&[own]).unwrap();
    assert!(preview.changes[0].issues.is_empty());
    review
        .commit(&preview, std::slice::from_ref(&second.id))
        .unwrap();
    assert!(row(&job, "description[1]").reviewed);
    assert!(!row(&job, "description[0]").reviewed);

    // The next run leaves the whole text alone.
    fs::remove_file(job.dir.join("checkpoint.jsonl")).unwrap();
    let translator = model(RIGHT);
    run(&mut job, &files, &translator, None).await;
    let texts = requested(&translator).concat();
    assert!(!texts.is_empty());
    assert!(!texts.contains(&ERRAND.to_owned()), "{texts:?}");
    assert_eq!(
        row(&job, "description[1]").translated_text.as_deref(),
        Some("   기름을 챙겨 오세요.")
    );
    assert_eq!(
        row(&job, "description[0]").translated_text.as_deref(),
        Some(FIRST)
    );
}

#[tokio::test]
async fn translated_anew_from_any_line_it_changes_whole_and_goes_back_whole() {
    const ANEW: &[(&str, &[&str])] = &[(
        ERRAND,
        &[
            "{{COLOR1}}서리 등불{{COLOR2}}과 기름을 챙겨\n{{COLOR3}}낡은 방앗간{{COLOR2}}으로 오세요.",
        ],
    )];
    let dir = tempfile::tempdir().unwrap();
    let files = mill(&dir.path().join("pack"));
    let mut job = job(dir.path(), "job");
    run(&mut job, &files, &model(RIGHT), None).await;
    let second = row(&job, "description[1]");
    let review = Review::new(&job);
    let calls = review
        .retranslate_calls(std::slice::from_ref(&second.id))
        .unwrap();
    assert_eq!((calls.rows, calls.batches), (2, 1));
    let preview = review
        .retranslate(std::slice::from_ref(&second.id), &model(ANEW))
        .await
        .unwrap();
    assert_eq!(preview.changes.len(), 2);
    // Taking one of its lines takes them all.
    let batch = review
        .commit(&preview, std::slice::from_ref(&second.id))
        .unwrap();
    assert_eq!(batch.rows, 2);
    let shown = |key: &str| row(&job, key).translated_text.unwrap();
    assert_eq!(
        shown("description[0]"),
        "   &#3AADE4서리 등불&f과 기름을 챙겨"
    );
    assert_eq!(
        shown("description[1]"),
        "   &#FF8800낡은 방앗간&f으로 오세요."
    );
    review.undo(batch.id).unwrap();
    assert_eq!(shown("description[0]"), FIRST);
    assert_eq!(shown("description[1]"), SECOND);
}
