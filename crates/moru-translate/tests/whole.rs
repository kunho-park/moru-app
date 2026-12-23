//! A job in one run, from its first call to its last: translated, read over
//! by other models and settled without asking anyone, with the same end
//! whatever stops it on the way.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{GlossaryStore, LangPair};
use moru_core::tm::Tm;
use moru_core::world;
use moru_translate::budget::Work;
use moru_translate::job::{ModelUsage, now_ms};
use moru_translate::lane::WorkerStage;
use moru_translate::prompt::{Asked, Messages, answer, asked};
use moru_translate::review::{
    FindingCategory, ManualEdit, Review, ReviewFilter, ReviewRow, ReviewedBy,
};
use moru_translate::{
    Brief, Budget, Crew, EntryStatus, JobControl, JobDir, JobGlossary, JobOptions, JobRecord,
    JobState, LaneEvent, LaneFile, LaneOutcome, PauseReason, Quality, Reply, ReviewDepth, Role,
    ScriptedModel, Stage, Stop, TermMessage, TransportPolicy, UsageTotals, WholeRun, run_whole_job,
};
use serde_json::{Value, json};

const MOD: &str = "kubejs/assets/ember/lang/en_us.json";
const QUESTS: &str = "kubejs/assets/quests/lang/en_us.json";

const WEIGHT: &str = "Light: %s kg";
const ERRAND: &str = "Bring the Ember Core to the Sunken Forge before nightfall.";
const WAKE: &str = "Press %1$s to wake the Ember Core.";
/// Two rows of its file.
const LAMP: &str = "Burns for as long as the\nEmber Core in it glows.";
const HAUL: &str = "Carry %s logs home and rest.";
/// Always loses the number, so the checks refuse it.
const HAULED: &str = "통나무를 집으로 나르고 쉬세요.";

type Answers<K, V> = HashMap<K, V>;

/// What the models of a run say. Each answer follows from its call alone, so
/// a line gets the same one in whatever run it is asked about.
#[derive(Clone, Default)]
struct Script {
    /// The first translation of a source text.
    translated: Answers<&'static str, &'static str>,
    /// A term the curator settles, by its name.
    curated: Answers<&'static str, &'static str>,
    /// What a reviewer makes of a line, by its source and its translation.
    corrected: Answers<(&'static str, &'static str), Fix>,
    /// What a reviewer wants a thing called who reads this line.
    renamed: Answers<&'static str, (&'static str, &'static str)>,
    /// The name the merge model chooses for a thing.
    chosen: Answers<&'static str, &'static str>,
    /// The next translation of a line after a refused one.
    again: Answers<(&'static str, &'static str), &'static str>,
    /// What all of them have to know, as the lead model writes it.
    brief: &'static str,
    /// How long a call takes.
    takes: Duration,
}

#[derive(Clone, Copy)]
struct Fix {
    kind: &'static str,
    text: &'static str,
    why: &'static str,
}

fn fix(kind: &'static str, text: &'static str, why: &'static str) -> Fix {
    Fix { kind, text, why }
}

const MARK: &str = "{{ARG}}";

/// `text` with the game's codes as a model has them.
fn marked(text: &str) -> String {
    text.replace("%1$s", MARK).replace("%s", MARK)
}

fn find<'s, V>(answers: &'s Answers<&'static str, V>, row: &Asked) -> Option<&'s V> {
    let known = answers.iter().find(|(text, _)| marked(text) == row.text);
    known.map(|(_, answer)| answer)
}

/// What is said of a row by its text and the translation it has now.
fn beside<'s, V>(
    answers: &'s Answers<(&'static str, &'static str), V>,
    row: &Asked,
) -> Option<&'s V> {
    let now = row.now.as_deref()?;
    let known = answers
        .iter()
        .find(|((text, was), _)| marked(text) == row.text && marked(was) == now);
    known.map(|(_, answer)| answer)
}

impl Script {
    fn translate(&self, messages: &Messages) -> Reply {
        let rows = asked(&messages.user).into_iter().map(|row| {
            let text = match find(&self.translated, &row) {
                Some(text) => marked(text),
                None => format!("{} 번역", row.text),
            };
            (row.id, text)
        });
        Reply::text(answer(rows))
    }

    /// The candidates stand in numbered lines, each with its name in quotes.
    fn curate(&self, messages: &Messages) -> Reply {
        let decided: serde_json::Map<String, Value> = messages
            .user
            .lines()
            .filter_map(|line| {
                let (number, line) = line.split_once(". ")?;
                number.parse::<usize>().ok()?;
                let known = self
                    .curated
                    .iter()
                    .find(|(name, _)| line.trim_start_matches('"').starts_with(*name));
                Some((number.to_owned(), json!(known.map(|(_, text)| text))))
            })
            .collect();
        Reply::text(Value::Object(decided).to_string())
    }

    fn review(&self, messages: &Messages) -> Reply {
        let (mut rows, mut names) = (serde_json::Map::new(), Vec::new());
        for row in asked(&messages.user) {
            if let Some(Fix { kind, text, why }) = beside(&self.corrected, &row) {
                let fix = json!({"kind": kind, "text": marked(text), "why": why});
                rows.insert(row.id.clone(), fix);
            }
            if let Some((name, called)) = find(&self.renamed, &row) {
                names.push(json!({"name": name, "to": called, "why": "이름이 달라요"}));
            }
        }
        Reply::text(json!({"rows": rows, "names": names}).to_string())
    }

    fn redo(&self, messages: &Messages) -> Reply {
        let rows = asked(&messages.user).into_iter();
        Reply::text(answer(rows.filter_map(|row| {
            let text = marked(beside(&self.again, &row)?);
            Some((row.id, text))
        })))
    }

    fn merge(&self, messages: &Messages) -> Reply {
        let decided: serde_json::Map<String, Value> = messages
            .user
            .lines()
            .filter_map(|line| {
                let (number, line) = line.split_once(". ")?;
                let line = line.strip_prefix('"')?;
                let chosen = self.chosen.iter().find(|(name, _)| line.starts_with(*name));
                Some((number.to_owned(), json!(chosen?.1)))
            })
            .collect();
        Reply::text(Value::Object(decided).to_string())
    }
}

/// The models of a run, and everything they were asked.
struct Cast {
    translator: ScriptedModel,
    terms: ScriptedModel,
    reviewer: ScriptedModel,
    merger: ScriptedModel,
    asked: Arc<Mutex<Vec<String>>>,
    stage: Arc<Mutex<WorkerStage>>,
}

/// What happens to a call instead of its answer, by its number among all of
/// the run's, counted from one.
type Fate = Arc<dyn Fn(usize) -> Option<Reply> + Send + Sync>;

/// One model's part in the script.
type Part = Box<dyn Fn(&Script, &Messages) -> Reply + Send + Sync>;

impl Cast {
    fn new(script: &Script) -> Cast {
        Self::with(script, Arc::new(|_| None))
    }

    fn with(script: &Script, fate: Fate) -> Cast {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let stage = Arc::new(Mutex::new(WorkerStage::Translate));
        let model = |id: &str, answer: Part| {
            let (script, asked, fate) = (script.clone(), asked.clone(), fate.clone());
            ScriptedModel::new(id, move |messages: &Messages| {
                let count = {
                    let mut asked = asked.lock().unwrap();
                    asked.push(messages.user.clone());
                    asked.len()
                };
                let answered = || answer(&script, messages).costing(100, 10, 0.001);
                fate(count).unwrap_or_else(|| answered().after(script.takes))
            })
        };
        let (now, asks) = (stage.clone(), stage.clone());
        Cast {
            translator: model("test/translator", Box::new(Script::translate)),
            terms: model(
                "test/terms",
                Box::new(move |script, messages| match *asks.lock().unwrap() {
                    WorkerStage::Brief => Reply::text(script.brief),
                    _ => script.curate(messages),
                }),
            ),
            reviewer: model(
                "test/reviewer",
                Box::new(move |script, messages| match *now.lock().unwrap() {
                    WorkerStage::Redo => script.redo(messages),
                    _ => script.review(messages),
                }),
            ),
            merger: model("test/merger", Box::new(Script::merge)),
            asked,
            stage,
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// Run `job` with these models, as a fresh process would.
    async fn run(
        &self,
        job: &mut JobDir,
        files: &[LaneFile],
        control: &JobControl,
        hear: &(dyn Fn(&LaneEvent) + Send + Sync),
    ) -> LaneOutcome {
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let glossary = match job.load_glossary(&pair).unwrap() {
            Some(saved) => JobGlossary::Saved(saved),
            None => JobGlossary::Fresh {
                terms: RunGlossary::new(pair, Vec::new()),
                version: None,
            },
        };
        let base = job.dir.parent().unwrap().to_owned();
        let store = GlossaryStore::new(base.join("glossary"));
        let events = |event: &LaneEvent| {
            if let LaneEvent::BatchStarted { stage, .. } = event {
                *self.stage.lock().unwrap() = *stage;
            }
            hear(event);
        };
        run_whole_job(
            job,
            WholeRun {
                files,
                scenes: &[],
                pack: None,
                again: false,
                glossary,
                store: Some(&store),
                memory: Some(Tm::open(base.join("tm.sqlite")).unwrap()),
                control,
                events: &events,
                transport: TransportPolicy {
                    backoff_base: Duration::from_millis(2),
                    backoff_max: Duration::from_millis(8),
                    capacity_give_up: Duration::from_millis(60),
                    throttle_give_up: Duration::from_millis(60),
                    ..TransportPolicy::default()
                },
            },
            Crew {
                translator: &self.translator,
                terms: Some(&self.terms),
                reviewer: Some(&self.reviewer),
                merger: Some(&self.merger),
            },
        )
        .await
        .unwrap()
    }

    async fn finish(&self, job: &mut JobDir, files: &[LaneFile]) -> LaneOutcome {
        let outcome = self.run(job, files, &JobControl::new(), &|_| {}).await;
        assert_eq!(outcome.stop, Stop::Completed);
        outcome
    }
}

fn options() -> JobOptions {
    JobOptions {
        batch_size: 3,
        max_concurrent: 1,
        max_refine: 1,
        curate_terms: true,
        review: ReviewDepth::Full,
        ..JobOptions::default()
    }
}

fn new_job(root: &Path, options: JobOptions) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: "whole".into(),
            modpack: "/packs/ember".into(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "test/translator".into(),
            options,
            state: JobState::Running,
            pause: None,
            usage: UsageTotals::default(),
            created_ms: 1,
            updated_ms: 1,
        },
    )
    .unwrap()
}

fn file(path: &str, rows: &[(&str, &str)]) -> LaneFile {
    LaneFile {
        path: path.into(),
        handler: "language".into(),
        namespace: "ember".into(),
        source: rows
            .iter()
            .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect(),
        existing: IndexMap::new(),
    }
}

/// A small pack whose first translation gets most kinds of things wrong.
fn pack() -> Vec<LaneFile> {
    vec![
        file(
            MOD,
            &[
                ("item.ember.core", "Ember Core"),
                ("block.ember.sunken_forge", "Sunken Forge"),
                ("tooltip.ember.weight", WEIGHT),
                ("tooltip.ember.core", WAKE),
                ("tooltip.ember.lamp.1", "Burns for as long as the"),
                ("tooltip.ember.lamp.2", "Ember Core in it glows."),
            ],
        ),
        file(
            QUESTS,
            &[
                ("quest.1.title", "First Light"),
                ("quest.1.desc", ERRAND),
                ("quest.2.desc", HAUL),
                (
                    "quest.3.desc",
                    "The forge remembers every hand that fed it.",
                ),
            ],
        ),
    ]
}

fn script() -> Script {
    Script {
        translated: HashMap::from([
            ("Ember Core", "불씨 핵"),
            ("Sunken Forge", "가라앉은 대장간"),
            (WEIGHT, "빛: %s kg"),
            (WAKE, "%1$s 키를 눌러 불씨 핵을 깨우세요."),
            (LAMP, "안에 든 불씨 핵이 빛나는\n동안 계속 타오릅니다."),
            ("First Light", "첫 빛"),
            (
                ERRAND,
                "해가 지기 전에 불씨 핵을 가라앉은 대장간으로 가져가세요.",
            ),
            (HAUL, HAULED),
            (
                "The forge remembers every hand that fed it.",
                "대장간은 자신을 먹인 모든 손을 기억합니다.",
            ),
        ]),
        curated: HashMap::from([("Sunken Forge", "가라앉은 대장간")]),
        corrected: HashMap::from([
            (
                (WEIGHT, "빛: %s kg"),
                fix("translation", "무게: %s kg", "무게를 뜻해요"),
            ),
            // Loses its key: the row's own rule refuses it.
            (
                (WAKE, "%1$s 키를 눌러 불씨 핵을 깨우세요."),
                fix("style", "키를 눌러 불씨 핵을 깨워 보세요.", "더 자연스럽게"),
            ),
        ]),
        renamed: HashMap::from([(ERRAND, ("Ember Core", "불씨 심장"))]),
        chosen: HashMap::from([("Ember Core", "불씨 심장")]),
        again: HashMap::from([
            (
                (WAKE, "키를 눌러 불씨 핵을 깨워 보세요."),
                "%1$s 키를 눌러 불씨 핵을 깨워 보세요.",
            ),
            ((HAUL, HAULED), "통나무 %s개를 집으로 나르고 쉬세요."),
        ]),
        ..Script::default()
    }
}

/// What the pack's rows end as with [`script`].
fn settled() -> BTreeMap<String, Option<String>> {
    [
        ("item.ember.core", "불씨 심장"),
        ("block.ember.sunken_forge", "가라앉은 대장간"),
        ("tooltip.ember.weight", "무게: %s kg"),
        (
            "tooltip.ember.core",
            "%1$s 키를 눌러 불씨 심장을 깨워 보세요.",
        ),
        ("tooltip.ember.lamp.1", "안에 든 불씨 심장이 빛나는"),
        ("tooltip.ember.lamp.2", "동안 계속 타오릅니다."),
        ("quest.1.title", "첫 빛"),
        (
            "quest.1.desc",
            "해가 지기 전에 불씨 심장을 가라앉은 대장간으로 가져가세요.",
        ),
        ("quest.2.desc", "통나무 %s개를 집으로 나르고 쉬세요."),
        ("quest.3.desc", "대장간은 자신을 먹인 모든 손을 기억합니다."),
    ]
    .into_iter()
    .map(|(key, text)| (key.to_owned(), Some(text.to_owned())))
    .collect()
}

/// The texts the game would show, by key.
fn shown_rows(job: &JobDir) -> BTreeMap<String, Option<String>> {
    rows(job)
        .into_iter()
        .map(|row| {
            let kept = matches!(row.status, EntryStatus::Failed | EntryStatus::Pending);
            (row.id.key, row.translated_text.filter(|_| !kept))
        })
        .collect()
}

fn rows(job: &JobDir) -> Vec<ReviewRow> {
    Review::new(job).list(ReviewFilter::All).unwrap()
}

fn row(job: &JobDir, key: &str) -> ReviewRow {
    rows(job)
        .into_iter()
        .find(|row| row.id.key == key)
        .unwrap_or_else(|| panic!("no row {key}"))
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

#[tokio::test]
async fn one_start_brings_a_pack_to_a_settled_translation() {
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    let cast = Cast::new(&script());
    let heard = Mutex::new(Vec::new());
    let outcome = cast
        .run(&mut job, &pack(), &JobControl::new(), &|event| {
            heard.lock().unwrap().push(event.clone());
        })
        .await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(shown_rows(&job), settled());
    // What the caller gets is what is delivered.
    let texts: BTreeMap<String, Option<String>> = outcome
        .entries
        .iter()
        .map(|entry| (entry.key.clone(), entry.translated_text.clone()))
        .collect();
    assert_eq!(texts, settled());
    assert_eq!(outcome.stats.failed_entries, 0);

    assert_eq!(
        Quality::load(&job).unwrap().unwrap(),
        // Two of them are only names, and nothing is wrong with those.
        Quality {
            rows: 10,
            read: 8,
            unread: 0,
            corrected: BTreeMap::from([
                (FindingCategory::Terminology, 3),
                (FindingCategory::Style, 1),
                (FindingCategory::Translation, 2),
            ]),
            redone: 2,
            names: 1,
            kept_source: 0,
            open: BTreeMap::new(),
        }
    );

    // The person follows every part, and sees each correction with why.
    let heard = heard.into_inner().unwrap();
    let mut stages: Vec<Stage> = heard
        .iter()
        .filter_map(|event| match event {
            LaneEvent::Stage { stage, .. } => Some(*stage),
            _ => None,
        })
        .collect();
    stages.dedup();
    assert_eq!(
        stages,
        [Stage::Terms, Stage::Translate, Stage::Review, Stage::Redo]
    );
    let corrected: Vec<(&str, &str, Option<&str>)> = heard
        .iter()
        .filter_map(|event| match event {
            LaneEvent::Corrected {
                key, after, reason, ..
            } => Some((key.as_str(), after.as_str(), reason.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        corrected[0],
        ("tooltip.ember.weight", "무게: %s kg", Some("무게를 뜻해요"))
    );
    assert_eq!(corrected.len(), 6, "{corrected:?}");
    let decided: Vec<&TermMessage> = heard
        .iter()
        .filter_map(|event| match event {
            LaneEvent::TermMessage { message } => Some(message),
            _ => None,
        })
        .collect();
    let last = decided.last().unwrap();
    assert_eq!(last.term, "Ember Core");
    assert_eq!(last.decided, Some(Some("불씨 심장".to_owned())));
    assert_eq!(
        named(&heard),
        [
            ("Sunken Forge", "가라앉은 대장간", None),
            ("Ember Core", "불씨 심장", Some("불씨 핵")),
        ]
    );

    // Every request on the screen ends, and no two share a number.
    let mut open = HashSet::new();
    let mut seen = HashSet::new();
    for event in &heard {
        match event {
            LaneEvent::BatchStarted { request_id, .. } => {
                assert!(open.insert(*request_id) && seen.insert(*request_id));
            }
            LaneEvent::BatchFinished { request_id, .. } => assert!(open.remove(request_id)),
            _ => {}
        }
    }
    assert!(open.is_empty());

    // The changes are one batch of the reviewers', and each says whose it is.
    let batches = Review::new(&job).batches().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!((batches[0].by, batches[0].rows), (ReviewedBy::Ai, 6));
    let weight = row(&job, "tooltip.ember.weight");
    assert!(!weight.reviewed);
    let correction = weight.corrected.unwrap();
    assert_eq!(correction.before.as_deref(), Some("빛: %s kg"));
    assert_eq!(correction.model, "test/reviewer");

    // One budget and one meter: every call is counted once, for its role.
    let calls = cast.asked().len() as u64;
    assert_eq!(job.record.usage.calls, calls);
    let spent = job.checkpoint.usage_by_model().unwrap();
    let of = |role| {
        let of = |usage: &&ModelUsage| usage.role == Some(role);
        spent.iter().filter(of).map(|usage| usage.usage.calls).sum()
    };
    let by_role: [u64; 4] = [Role::Translate, Role::Terms, Role::Review, Role::Merge].map(of);
    assert_eq!(by_role.iter().sum::<u64>(), calls);
    // Names are settled, and read over.
    assert_eq!(by_role[1], 2);
    assert_eq!(by_role[3], 1);
    assert!((job.record.usage.cost - calls as f64 * 0.001).abs() < 1e-9);

    // The next job gets the settled texts and names for nothing.
    let store = GlossaryStore::new(root.path().join("glossary"));
    let pair = LangPair::new("en_us", "ko_kr");
    let kept = store.load(&pair);
    assert!(
        kept.iter()
            .any(|rule| rule.source == "Sunken Forge" && rule.target == "가라앉은 대장간")
    );
}

/// Each name as the person hears of it, and what the thing was called until
/// then.
fn named(heard: &[LaneEvent]) -> Vec<(&str, &str, Option<&str>)> {
    let named = heard.iter().filter_map(|event| match event {
        LaneEvent::Named {
            source,
            target,
            before,
            ..
        } => Some((source.as_str(), target.as_str(), before.as_deref())),
        _ => None,
    });
    named.collect()
}

/// While a long call runs, the person still sees what is known: what the
/// brief says, each name, and the finished lines one after another.
#[tokio::test(start_paused = true)]
async fn what_is_known_is_told_while_the_calls_take_their_time() {
    const TAKES: Duration = Duration::from_secs(5);
    let texts: Vec<(String, String)> = (0..27)
        .map(|n| {
            (
                format!("note.{n}"),
                format!("The smith wrote down lesson {n}."),
            )
        })
        .collect();
    let texts: Vec<(&str, &str)> = texts
        .iter()
        .map(|(key, text)| (key.as_str(), text.as_str()))
        .collect();
    let mut files = pack();
    files.push(file("kubejs/assets/notes/lang/en_us.json", &texts));
    let script = Script {
        brief: r#"{"about": "A smithy under the sea.", "voices": [{"who": "The smith",
            "name": "대장장이", "how": "Gruff, -게"}], "rules": [], "told": "바다 밑 대장간 이야기예요."}"#,
        takes: TAKES,
        ..script()
    };
    let options = JobOptions {
        batch_size: 40,
        ..options()
    };
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options);
    let cast = Cast::new(&script);
    let heard = Mutex::new(Vec::new());
    let started = tokio::time::Instant::now();
    let hear = |event: &LaneEvent| {
        let at = started.elapsed();
        heard.lock().unwrap().push((at, event.clone()));
    };
    let outcome = cast.run(&mut job, &files, &JobControl::new(), &hear).await;
    assert_eq!(outcome.stop, Stop::Completed);
    let heard = heard.into_inner().unwrap();

    let briefs = |heard: &[(Duration, LaneEvent)]| -> Vec<Brief> {
        let briefs = heard.iter().filter_map(|(_, event)| match event {
            LaneEvent::Brief { brief } => Some(brief.clone()),
            _ => None,
        });
        briefs.collect()
    };
    let brief = Brief::load(&job).unwrap().unwrap();
    assert_eq!(brief.told, "바다 밑 대장간 이야기예요.");
    assert_eq!(brief.voices[0].name, "대장장이");
    assert_eq!(briefs(&heard), std::slice::from_ref(&brief));

    let lines: Vec<(Duration, &str)> = heard
        .iter()
        .filter_map(|(at, event)| match event {
            LaneEvent::EntryDone { key, .. } => Some((*at, key.as_str())),
            _ => None,
        })
        .collect();
    assert!(lines.len() > 20, "{lines:?}");
    // The first at the moment its call ended.
    assert_eq!(lines[0].0.as_millis() % TAKES.as_millis(), 0, "{lines:?}");
    let mut pace = lines.windows(2).map(|two| two[1].0 - two[0].0);
    assert!(pace.all(|gap| gap >= Duration::from_millis(200)));

    // Going on with the job later, the brief is news again and no name is.
    let heard = Mutex::new(Vec::new());
    let hear = |event: &LaneEvent| {
        heard.lock().unwrap().push((Duration::ZERO, event.clone()));
    };
    cast.run(&mut job, &files, &JobControl::new(), &hear).await;
    assert_eq!(briefs(&heard.into_inner().unwrap()), [brief]);
}

/// What `calls` asked about: each row with the translation it had, and the
/// calls about names, but not the row whose first answer the checks refused.
/// Stopped before that one has a second answer, a run asks for it from the
/// start: it owes a call for it either way.
fn matters(calls: &[String]) -> Vec<(String, Option<String>)> {
    let mut matters: Vec<(String, Option<String>)> = calls
        .iter()
        .flat_map(|call| {
            let rows = asked(call);
            match rows.is_empty() {
                true => vec![(call.clone(), None)],
                false => rows.into_iter().map(|row| (row.text, row.now)).collect(),
            }
        })
        .filter(|(text, now)| *text != marked(HAUL) || now.as_deref() != Some(HAULED))
        .filter(|(text, now)| *text != marked(HAUL) || now.is_some())
        .collect();
    matters.sort();
    matters
}

/// Every moment of a run a person or the machine could end it at: the job's
/// folder as it is then goes on to the same end, and nothing it has an answer
/// for is asked again.
#[tokio::test]
async fn killed_at_any_moment_it_comes_to_the_same_end_and_asks_nothing_twice() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("jobs");
    let mut job = new_job(&home, options());
    let cast = Cast::new(&script());
    let moments: Mutex<Vec<(PathBuf, usize, String)>> = Mutex::new(Vec::new());
    let outcome = cast
        .run(&mut job, &pack(), &JobControl::new(), &|event| {
            // Between a call's count and its answer nothing is kept yet.
            if matches!(
                event,
                LaneEvent::Usage { .. } | LaneEvent::BatchFinished { .. }
            ) {
                return;
            }
            let mut moments = moments.lock().unwrap();
            let at = root.path().join(format!("moment-{}", moments.len()));
            copy(&home, &at);
            moments.push((at, cast.asked().len(), format!("{event:?}")));
        })
        .await;
    assert_eq!(outcome.stop, Stop::Completed);
    let quality = Quality::load(&job).unwrap();
    let all = cast.asked();

    let mut moments = moments.into_inner().unwrap();
    assert!(moments.len() > 20);
    // And right after the end was written, before the record says so.
    let last = root.path().join("moment-last");
    copy(&home, &last);
    let mut record: Value =
        serde_json::from_slice(&fs::read(last.join("whole/job.json")).unwrap()).unwrap();
    record["state"] = json!("running");
    fs::write(last.join("whole/job.json"), record.to_string()).unwrap();
    moments.push((last, all.len(), "the end".to_owned()));

    for (at, answered, moment) in moments {
        let mut job = JobDir::open(&at, "whole").unwrap();
        let again = Cast::new(&script());
        again.finish(&mut job, &pack()).await;
        assert_eq!(shown_rows(&job), settled(), "{moment}");
        assert_eq!(Quality::load(&job).unwrap(), quality, "{moment}");
        let (asked, left) = (again.asked(), &all[answered..]);
        assert_eq!(matters(&asked), matters(left), "{moment}");
        let calls = job.record.usage.calls as usize;
        assert_eq!(calls, answered + asked.len(), "{moment}");
        assert_eq!(Review::new(&job).batches().unwrap().len(), 1, "{moment}");
    }
}

#[tokio::test]
async fn a_spent_plan_at_any_call_waits_and_goes_on() {
    let all = {
        let root = tempfile::tempdir().unwrap();
        let mut job = new_job(root.path(), options());
        let cast = Cast::new(&script());
        cast.finish(&mut job, &pack()).await;
        cast.asked()
    };
    for spent in 1..=all.len() {
        let root = tempfile::tempdir().unwrap();
        let mut job = new_job(root.path(), options());
        let limit = "You have hit your usage limit. Try again in 3 hours.";
        let cast = Cast::with(
            &script(),
            Arc::new(move |call| (call >= spent).then(|| Reply::error(Some(429), limit))),
        );
        let outcome = cast
            .run(&mut job, &pack(), &JobControl::new(), &|_| {})
            .await;
        let Stop::Paused(pause) = &outcome.stop else {
            panic!("call {spent}: {:?}", outcome.stop);
        };
        assert_eq!(pause.reason, PauseReason::Quota, "call {spent}");
        assert!(pause.resume_at_ms.is_some_and(|at| at > now_ms()));
        assert_eq!(cast.asked().len(), spent, "call {spent}");
        let mut job = JobDir::open(root.path(), "whole").unwrap();
        assert_eq!(job.record.state, JobState::Paused);

        // Later it tries by itself: refused again it stays as it was.
        let cast = Cast::with(
            &script(),
            Arc::new(move |_| Some(Reply::error(Some(429), limit))),
        );
        let trying = JobControl::unattended();
        let outcome = cast.run(&mut job, &pack(), &trying, &|_| {}).await;
        assert!(matches!(outcome.stop, Stop::Paused(_)), "call {spent}");
        assert_eq!(cast.asked().len(), 1, "call {spent}");
        let mut job = JobDir::open(root.path(), "whole").unwrap();
        assert_eq!(job.record.state, JobState::Paused);

        let cast = Cast::new(&script());
        let trying = JobControl::unattended();
        let outcome = cast.run(&mut job, &pack(), &trying, &|_| {}).await;
        assert_eq!(outcome.stop, Stop::Completed, "call {spent}");
        let (asked, left) = (cast.asked(), &all[spent - 1..]);
        assert_eq!(matters(&asked), matters(left), "call {spent}");
        assert_eq!(shown_rows(&job), settled(), "call {spent}");
        assert_eq!(job.record.state, JobState::Completed);
    }
}

#[tokio::test]
async fn a_lost_connection_pauses_the_review_and_loses_no_line() {
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    // The review starts with the fourth call; from there nothing gets out.
    let cast = Cast::with(
        &script(),
        Arc::new(|call| (call >= 5).then(|| Reply::error(None, "connection refused"))),
    );
    let outcome = cast
        .run(&mut job, &pack(), &JobControl::new(), &|_| {})
        .await;
    let Stop::Paused(pause) = &outcome.stop else {
        panic!("{:?}", outcome.stop);
    };
    assert_eq!(pause.reason, PauseReason::Unreachable);
    let cast = Cast::new(&script());
    cast.finish(&mut job, &pack()).await;
    assert_eq!(shown_rows(&job), settled());
}

/// Two reviewers read different scenes and want the same thing called
/// differently: the merge model has the last word, for every line.
#[tokio::test]
async fn a_name_reviewers_disagree_on_is_settled_once_for_every_line() {
    let mut script = script();
    script.renamed = HashMap::from([
        (ERRAND, ("Ember Core", "불씨 심장")),
        (WAKE, ("Ember Core", "잉걸불 중심")),
    ]);
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    let cast = Cast::new(&script);
    cast.finish(&mut job, &pack()).await;
    let question = cast
        .merger
        .requests()
        .into_iter()
        .map(|request| moru_translate::model::messages_of(&request).user)
        .collect::<Vec<_>>();
    assert_eq!(question.len(), 1);
    for option in ["불씨 핵", "불씨 심장", "잉걸불 중심"] {
        assert!(question[0].contains(option), "{question:?}");
    }
    assert_eq!(shown_rows(&job), settled());
    let entry = job.ledger().unwrap();
    assert_eq!(entry.get("Ember Core", &[]).unwrap().target(), "불씨 심장");
    // Reviewed again, nobody asks about it any more.
    let again = Cast::new(&script);
    again.finish(&mut job, &pack()).await;
    assert_eq!(shown_rows(&job), settled());
}

#[tokio::test]
async fn a_correction_a_rule_refuses_is_translated_again_with_the_reason() {
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    let cast = Cast::new(&script());
    cast.finish(&mut job, &pack()).await;
    let refused = cast
        .asked()
        .iter()
        .flat_map(|user| asked(user))
        .find(|row| {
            row.text == marked(WAKE)
                && row.now.as_deref() == Some("키를 눌러 불씨 핵을 깨워 보세요.")
        })
        .expect("the refused text goes back");
    assert!(refused.wrong[0].contains(MARK), "{refused:?}");
    let row = row(&job, "tooltip.ember.core");
    assert_eq!(
        row.translated_text.as_deref(),
        Some("%1$s 키를 눌러 불씨 심장을 깨워 보세요.")
    );
    assert_eq!(
        row.corrected.unwrap().reason.as_deref(),
        Some("더 자연스럽게")
    );
}

#[tokio::test]
async fn a_line_refused_twice_keeps_its_source_and_the_rest_is_done() {
    let mut script = script();
    script.again.extend([
        ((HAUL, HAULED), "통나무를 집에 옮기고 쉬세요."),
        (
            (HAUL, "통나무를 집에 옮기고 쉬세요."),
            "나무를 집에 옮기고 쉬세요.",
        ),
        (
            (HAUL, "나무를 집에 옮기고 쉬세요."),
            "통나무 %s개를 나르고 쉬세요.",
        ),
    ]);
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    let outcome = Cast::new(&script).finish(&mut job, &pack()).await;
    assert_eq!(outcome.stats.failed_entries, 1);
    let mut expected = settled();
    expected.insert("quest.2.desc".into(), None);
    assert_eq!(shown_rows(&job), expected);
    let quality = Quality::load(&job).unwrap().unwrap();
    assert_eq!(quality.kept_source, 1);
    assert_eq!(quality.redone, 2);
    assert_eq!(job.record.state, JobState::Completed);
}

fn say(job: &JobDir, key: &str, text: &str) {
    let review = Review::new(job);
    let preview = review
        .propose_manual(&[ManualEdit {
            id: row(job, key).id,
            text: text.into(),
        }])
        .unwrap();
    let selected: Vec<_> = preview
        .changes
        .iter()
        .map(|change| change.id.clone())
        .collect();
    review.commit(&preview, &selected).unwrap();
}

#[tokio::test]
async fn what_a_person_wrote_is_neither_asked_about_nor_changed() {
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(
        root.path(),
        JobOptions {
            review: ReviewDepth::Off,
            ..options()
        },
    );
    let files = pack();
    Cast::new(&script()).finish(&mut job, &files).await;
    // One line the reviewers would correct, one that uses the name they
    // settle anew.
    say(&job, "tooltip.ember.weight", "빛의 무게: %s kg");
    say(
        &job,
        "quest.1.desc",
        "밤이 오기 전에 불씨 핵을 가라앉은 대장간에 전하세요.",
    );
    job.record.options.review = ReviewDepth::Full;
    let mut script = script();
    script.corrected.insert(
        (WEIGHT, "빛의 무게: %s kg"),
        fix("translation", "무게: %s kg", "무게를 뜻해요"),
    );
    script.renamed.insert(WAKE, ("Ember Core", "불씨 심장"));
    let cast = Cast::new(&script);
    cast.finish(&mut job, &files).await;
    for row in cast.asked().iter().flat_map(|user| asked(user)) {
        assert!(row.text != marked(WEIGHT) && row.text != ERRAND, "{row:?}");
    }
    let shown = shown_rows(&job);
    assert_eq!(
        shown["tooltip.ember.weight"].as_deref(),
        Some("빛의 무게: %s kg")
    );
    assert_eq!(
        shown["quest.1.desc"].as_deref(),
        Some("밤이 오기 전에 불씨 핵을 가라앉은 대장간에 전하세요.")
    );
    // The rest is settled all the same.
    assert_eq!(shown["item.ember.core"].as_deref(), Some("불씨 심장"));
    assert!(row(&job, "tooltip.ember.weight").reviewed);
}

/// The cap a person agreed to is reached while reviewers read: the job still
/// comes to its end, says what nobody read, and later reads only that.
#[tokio::test]
async fn with_the_cap_reached_the_job_ends_with_what_was_read() {
    let mut files = pack();
    // Enough lines for several reviewing calls.
    let long: Vec<(String, String)> = (0..150)
        .map(|n| {
            (
                format!("quest.{n}.story"),
                format!("Chapter {n} tells of the old forge."),
            )
        })
        .collect();
    files.push(file(
        "kubejs/assets/story/lang/en_us.json",
        &long
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()))
            .collect::<Vec<_>>(),
    ));
    let options = JobOptions {
        batch_size: 40,
        ..options()
    };
    let calls = {
        let root = tempfile::tempdir().unwrap();
        let mut job = new_job(root.path(), options.clone());
        let cast = Cast::new(&script());
        cast.finish(&mut job, &files).await;
        cast.reviewer.requests().len()
    };
    assert!(calls >= 4, "{calls}");

    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options);
    let mut cast = Cast::new(&script());
    // Room for all but the reviewers' last calls.
    cast.reviewer = std::mem::replace(
        &mut cast.reviewer,
        ScriptedModel::new("none", |_| Reply::error(None, "nobody")),
    )
    .with_ceiling(0.001);
    let spent_before_review = cast_calls_before_review(&files, &job.record.options).await;
    let cap = (spent_before_review + 2) as f64 * 0.001 + 0.0005;
    let control = JobControl::new();
    control.set_budget(Budget::new(Some(cap), 0.0));
    let outcome = cast.run(&mut job, &files, &control, &|_| {}).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(job.record.state, JobState::Completed);
    assert!(job.record.usage.cost <= cap);
    let quality = Quality::load(&job).unwrap().unwrap();
    assert_eq!(cast.reviewer.requests().len(), 2);
    assert!(quality.unread > 0 && quality.read > 0);
    let (sentences, read) = (quality.unread + quality.read, quality.read);
    assert_eq!(sentences, quality.rows - 2);
    let left = |job: &JobDir, files: &[LaneFile], again| {
        let work = Work::left(job, files, &[], again).unwrap();
        (work.rows, work.scenes.rows)
    };
    assert_eq!(left(&job, &files, false), (0, quality.unread));

    // More money, and only the rest is read.
    let cast = Cast::new(&script());
    let outcome = cast.finish(&mut job, &files).await;
    assert_eq!(outcome.stats.failed_entries, 0);
    let quality = Quality::load(&job).unwrap().unwrap();
    assert_eq!((quality.unread, quality.read), (0, sentences));
    let again = cast.asked().iter().flat_map(|user| asked(user)).count();
    // And the one that had no usable translation is put right at last.
    assert_eq!(again, sentences - read + 1);

    // From here on only what the pack gets is new, until all of it is to be
    // read once more.
    assert_eq!(left(&job, &files, false), (0, 0));
    assert_eq!(left(&job, &files, true), (0, sentences));
    let mut more = files.clone();
    let line = "The tide never comes back twice.";
    more[0].source.insert("quest.late".into(), line.into());
    assert_eq!(left(&job, &more, false), (1, 1));
}

async fn cast_calls_before_review(files: &[LaneFile], options: &JobOptions) -> usize {
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(
        root.path(),
        JobOptions {
            review: ReviewDepth::Off,
            ..options.clone()
        },
    );
    let cast = Cast::new(&script());
    cast.finish(&mut job, files).await;
    cast.asked().len()
}

/// A job of an older version is done and was never read. Its review keeps
/// what it had, as one batch that can be taken back.
#[tokio::test]
async fn a_finished_job_is_reviewed_in_one_go_and_the_review_can_be_undone() {
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(
        root.path(),
        JobOptions {
            review: ReviewDepth::Off,
            ..options()
        },
    );
    let files = pack();
    Cast::new(&script()).finish(&mut job, &files).await;
    let before = shown_rows(&job);
    assert_eq!(before["tooltip.ember.weight"].as_deref(), Some("빛: %s kg"));

    let mut job = JobDir::open(root.path(), "whole").unwrap();
    job.record.options.review = ReviewDepth::Full;
    // Called off on the way, the translation is as finished as it was.
    let control = JobControl::new();
    let cast = Cast::new(&script());
    let outcome = cast
        .run(&mut job, &files, &control, &|event| {
            if matches!(event, LaneEvent::Corrected { .. }) {
                control.cancel();
            }
        })
        .await;
    assert_eq!(outcome.stop, Stop::Cancelled);
    assert_eq!(job.record.state, JobState::Completed);
    assert_eq!(shown_rows(&job), before);

    let cast = Cast::new(&script());
    cast.finish(&mut job, &files).await;
    assert!(cast.translator.requests().is_empty() && cast.terms.requests().is_empty());
    assert_eq!(shown_rows(&job), settled());

    let review = Review::new(&job);
    let batches = review.batches().unwrap();
    assert_eq!(batches.len(), 1);
    review.undo(batches[0].id).unwrap();
    assert_eq!(shown_rows(&job), before);
}

/// Whatever a reviewer answers, a line never ends worse than it was by the
/// checks, and one that had a usable text always keeps one.
#[tokio::test]
async fn no_correction_makes_a_line_worse_by_the_checks() {
    const BAD: [(&str, &str, &str); 7] = [
        (WAKE, "translation", "불씨 핵을 깨우려면 누르세요."),
        (WAKE, "format", "%2$s 키를 눌러 불씨 핵을 깨우세요."),
        (WEIGHT, "translation", "Light: %s kg"),
        (WEIGHT, "translation", "무게: %s %s kg"),
        (ERRAND, "translation", "가져가세요."),
        (ERRAND, "style", "Bring 불씨 핵 to 대장간."),
        (
            "First Light",
            "terminology",
            "처음의 빛줄기가 비추는 그 순간의 이야기를 여기에 적어 둡니다 정말로 길게",
        ),
    ];
    let first = script().translated;
    for (source, kind, text) in BAD {
        let mut script = script();
        script.corrected = HashMap::from([((source, first[source]), fix(kind, text, "이유"))]);
        script.renamed.clear();
        // Asked again the model insists.
        script.again = HashMap::from([
            ((source, text), text),
            ((HAUL, HAULED), "통나무 %s개를 집으로 나르고 쉬세요."),
        ]);
        let root = tempfile::tempdir().unwrap();
        let mut job = new_job(root.path(), options());
        Cast::new(&script).finish(&mut job, &pack()).await;
        let rows = rows(&job);
        let row = rows.iter().find(|row| row.source_text == source).unwrap();
        assert_eq!(
            row.translated_text.as_deref(),
            Some(first[source]),
            "{text}"
        );
        assert_eq!(row.status, EntryStatus::Passed, "{text}");
        let quality = Quality::load(&job).unwrap().unwrap();
        assert_eq!(quality.open, BTreeMap::new(), "{text}");
    }
}

/// On a map a name its commands look for has to stay different from the
/// others, however well a reviewer means it. What it may become, the lines
/// that tell of it follow.
#[tokio::test]
async fn a_maps_names_stay_apart() {
    const DOOR: &str = "The Vault Key opens the last door.";
    const CAVE: &str = "item.cave_key.compared";
    const VAULT: &str = "item.vault_key.compared";
    let files = [
        file(world::NAMES, &[(CAVE, "Cave Key"), (VAULT, "Vault Key")]),
        // The same words on a sign are the name of a room.
        file(
            "region/r.0.0.mca!/signs",
            &[("1", DOOR), ("2", "Vault Key")],
        ),
    ];
    let options = JobOptions {
        map: true,
        ..options()
    };
    let script = |called: &'static str| Script {
        translated: HashMap::from([
            ("Cave Key", "동굴 열쇠"),
            ("Vault Key", "금고 열쇠"),
            (DOOR, "금고 열쇠는 마지막 문을 엽니다."),
        ]),
        renamed: HashMap::from([(DOOR, ("Vault Key", called))]),
        chosen: HashMap::from([("Vault Key", called)]),
        ..Script::default()
    };
    let run = async |script: Script| {
        let root = tempfile::tempdir().unwrap();
        let mut job = new_job(root.path(), options.clone());
        let cast = Cast::new(&script);
        cast.finish(&mut job, &files).await;
        (shown_rows(&job), cast.merger.requests().len())
    };
    let (shown, asked) = run(script("보물고 열쇠")).await;
    assert_eq!(shown[VAULT].as_deref(), Some("보물고 열쇠"));
    assert_eq!(shown[CAVE].as_deref(), Some("동굴 열쇠"));
    assert_eq!(
        shown["1"].as_deref(),
        Some("보물고 열쇠는 마지막 문을 엽니다.")
    );
    assert_eq!(shown["2"].as_deref(), Some("금고 열쇠"));
    assert_eq!(asked, 1);

    // Nobody is even asked about the other key's name.
    let (shown, asked) = run(script("동굴 열쇠")).await;
    assert_eq!(shown[VAULT].as_deref(), Some("금고 열쇠"));
    assert_eq!(
        shown["1"].as_deref(),
        Some("금고 열쇠는 마지막 문을 엽니다.")
    );
    assert_eq!(asked, 0);
}

/// A quest text its file cuts into two lines. Another language says the
/// thing on the other one.
#[tokio::test]
async fn a_text_in_two_lines_is_read_and_corrected_as_one() {
    const TEXT: &str =
        "Before the tide comes in, bring the Ember Core\nto Mira and wait for the bell.";
    const WAS: &str = "밀물이 들어오기 전에 미라에게\n불씨 핵을 가져다주고 종이 울리길 기다리세요.";
    let (first, second) = TEXT.split_once('\n').unwrap();
    let files = [
        file(MOD, &[("item.ember.core", "Ember Core")]),
        file(
            "config/ftbquests/quests/chapters/harbor.snbt",
            &[
                ("quests[0].description[0]", first),
                ("quests[0].description[1]", second),
            ],
        ),
    ];
    let mut script = Script {
        curated: HashMap::from([("Ember Core", "불씨 핵")]),
        translated: HashMap::from([("Ember Core", "불씨 핵"), (TEXT, WAS)]),
        ..Script::default()
    };
    let run = async |script: &Script| {
        let dir = tempfile::tempdir().unwrap();
        let mut job = new_job(dir.path(), options());
        let cast = Cast::new(script);
        cast.finish(&mut job, &files).await;
        let quality = Quality::load(&job).unwrap().unwrap();
        let line = |at: usize| row(&job, &format!("quests[0].description[{at}]"));
        (cast.asked(), quality, [0, 1].map(line))
    };

    // The name is in the text, whichever line the source had it in.
    let (asked, quality, _) = run(&script).await;
    let again = |call: &String| call.contains("did not use a decided name");
    assert!(!asked.iter().any(again), "{asked:#?}");
    let read = asked.iter().find(|call| call.contains("Correct what"));
    let read = read.expect("a review reads it");
    assert!(!read.contains("wrong: "), "{read}");
    assert_eq!((quality.rows, quality.read), (3, 2));
    assert!(quality.open.is_empty(), "{quality:?}");

    let turned = "밀물이 들어오기 전에 불씨 핵을\n미라에게 가져다주고 종이 울리길 기다리세요.";
    let corrected = fix("style", turned, "말의 순서");
    script.corrected.insert((TEXT, WAS), corrected);
    let (_, quality, lines) = run(&script).await;
    let texts = lines.map(|line| line.translated_text.unwrap());
    assert_eq!(texts.join("\n"), turned);
    assert_eq!(quality.corrected[&FindingCategory::Style], 2);

    // Of a line that stays as it was nobody says it was corrected.
    let ended = "밀물이 들어오기 전에 미라에게\n불씨 핵을 전하고 종소리를 기다리세요.";
    let corrected = fix("style", ended, "더 자연스럽게");
    script.corrected.insert((TEXT, WAS), corrected);
    let (_, quality, lines) = run(&script).await;
    assert_eq!(quality.corrected[&FindingCategory::Style], 1);
    assert_eq!(lines.map(|line| line.corrected.is_some()), [false, true]);
}
