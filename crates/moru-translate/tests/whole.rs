//! A job in one run, from its first call to its last: translated, read over
//! by other models and settled without asking anyone, with the same end
//! whatever stops it on the way.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use moru_core::glossary::{GlossaryStore, LangPair, TermOrigin, TermRule};
use moru_core::tm::Tm;
use moru_core::world::{self, PICTURES};
use moru_picture::Image;
use moru_translate::budget::{Work, estimate};
use moru_translate::job::{ModelUsage, now_ms};
use moru_translate::lane::WorkerStage;
use moru_translate::pictures::{Drawn, Readings, Redraw};
use moru_translate::prompt::{Asked, Messages, SpeechLevel, answer, asked};
use moru_translate::review::{
    FindingCategory, ManualEdit, Review, ReviewFilter, ReviewRow, ReviewedBy,
};
use moru_translate::{
    Brief, Budget, Crew, EntryStatus, JobControl, JobDir, JobGlossary, JobOptions, JobRecord,
    JobState, LaneEvent, LaneFile, LaneOutcome, PauseReason, Pictures, Quality, Reply, ReviewDepth,
    Role, ScriptedModel, Stage, Stop, TermMessage, TmMemory, TransportPolicy, UsageTotals,
    WholeRun, run_whole_job,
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
    /// What the lead model reads in a picture, in its words cut out, and in
    /// the picture with their translation.
    drawn: &'static str,
    cut_out: &'static str,
    redrawn: &'static str,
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

/// Draws a translation as a black bar.
struct Blackened(Vec<Drawn>);

impl Redraw for Blackened {
    fn redrawn(&mut self, id: &str, texts: &HashMap<&str, &str>) -> Option<(Image, Vec<String>)> {
        texts.keys().find(|key| key.starts_with(id))?;
        let mut image = (self.0.iter().find(|drawn| drawn.id == id)?.image)();
        image.pixels[..200].fill([0, 0, 0, 255]);
        Some((image, Vec::new()))
    }
}

/// The models of a run, and everything they were asked.
struct Cast {
    translator: ScriptedModel,
    terms: ScriptedModel,
    reviewer: ScriptedModel,
    merger: ScriptedModel,
    pictures: Vec<Drawn>,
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
                    _ if messages.user.contains("Replaced: ") => Reply::text(script.redrawn),
                    _ if messages.user.ends_with(" cut-outs.") => Reply::text(script.cut_out),
                    WorkerStage::Brief => Reply::text(script.brief),
                    WorkerStage::Pictures => Reply::text(script.drawn),
                    _ => script.curate(messages),
                }),
            )
            .seeing(),
            reviewer: model(
                "test/reviewer",
                Box::new(move |script, messages| match *now.lock().unwrap() {
                    WorkerStage::Redo => script.redo(messages),
                    _ => script.review(messages),
                }),
            ),
            merger: model("test/merger", Box::new(Script::merge)),
            pictures: Vec::new(),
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
                terms: store(job).run_glossary(&pair, false),
                version: None,
            },
        };
        let base = job.dir.parent().unwrap().to_owned();
        let store = store(job);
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
                pictures: Pictures {
                    drawn: &self.pictures,
                    store: None,
                    redraw: Some(&|_, _| Ok(Box::new(Blackened(self.pictures.clone())))),
                },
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
                pictures: None,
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

/// The person's glossary, which all jobs of a test share.
fn store(job: &JobDir) -> GlossaryStore {
    GlossaryStore::new(job.dir.parent().unwrap().join("glossary"))
}

fn new_job(root: &Path, options: JobOptions) -> JobDir {
    named_job(root, "whole", options)
}

fn named_job(root: &Path, id: &str, options: JobOptions) -> JobDir {
    JobDir::create(
        root,
        JobRecord {
            id: id.into(),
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
            declined: Vec::new(),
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
        let work = Work::left(job, files, &[], None, again).unwrap();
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

/// The lines of a text belong together: what a person makes of one of them
/// goes with the reviewers' others, not with the ones before.
#[tokio::test]
async fn a_text_a_person_went_on_from_stays_when_the_review_is_undone() {
    const WAS: &str = "안에 든 불씨 핵이 빛나는\n동안 계속 타오릅니다.";
    let mut script = script();
    script.renamed.clear();
    let turned = "불씨 핵이 빛나는 한\n꺼지지 않고 타오릅니다.";
    script
        .corrected
        .insert((LAMP, WAS), fix("style", turned, "더 짧게"));
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    Cast::new(&script).finish(&mut job, &pack()).await;
    say(&job, "tooltip.ember.lamp.1", "불씨 핵이 빛을 잃기 전까지");

    let review = Review::new(&job);
    let batch = review.batches().unwrap().remove(0);
    review.undo(batch.id).unwrap();
    let shown = shown_rows(&job);
    let line = |key: &str| shown[key].clone().unwrap();
    assert_eq!(line("tooltip.ember.lamp.1"), "불씨 핵이 빛을 잃기 전까지");
    assert_eq!(line("tooltip.ember.lamp.2"), "꺼지지 않고 타오릅니다.");
    assert_eq!(line("tooltip.ember.weight"), "빛: %s kg");
}

/// Asked again, a reviewer who answers the same knows better than a check,
/// but not than the game, which could not show the line, nor than a name that
/// was agreed on. What it does not get is on record with why, and nobody
/// takes the line for read over.
#[tokio::test]
async fn a_correction_is_taken_or_on_record_with_why_not() {
    const FIRST: &str = "First Light";
    let first = script().translated;
    for (source, kind, text, taken) in [
        (WAKE, "translation", "불씨 핵을 깨우려면 누르세요.", false),
        (WAKE, "format", "%2$s 키를 눌러 불씨 핵을 깨우세요.", false),
        (WEIGHT, "translation", "무게: %s %s kg", false),
        (ERRAND, "translation", "가져가세요.", false),
        (ERRAND, "style", "불씨 핵을 대장간에 가져가세요.", false),
        (WEIGHT, "translation", "Light: %s kg", true),
        (FIRST, "terminology", FIRST, true),
        (FIRST, "terminology", "태초의 빛", true),
    ] {
        let mut script = script();
        script.corrected = HashMap::from([((source, first[source]), fix(kind, text, "이유"))]);
        script.renamed.clear();
        script.again = HashMap::from([
            ((source, text), text),
            ((HAUL, HAULED), "통나무 %s개를 집으로 나르고 쉬세요."),
        ]);
        let root = tempfile::tempdir().unwrap();
        let mut job = new_job(root.path(), options());
        Cast::new(&script).finish(&mut job, &pack()).await;
        let rows = rows(&job);
        let row = rows.iter().find(|row| row.source_text == source).unwrap();
        let ends = if taken { text } else { first[source] };
        assert_eq!(row.translated_text.as_deref(), Some(ends), "{text}");
        assert_eq!(row.status, EntryStatus::Passed, "{text}");
        let quality = Quality::load(&job).unwrap().unwrap();
        // A check that was overruled may still have its say.
        assert!(taken || quality.open.is_empty(), "{quality:?}");
        assert_eq!(quality.declined.is_empty(), taken, "{quality:?}");
        if let [declined] = &quality.declined[..] {
            assert_eq!(declined.key, row.id.key);
            assert!([text, &marked(text)].contains(&&*declined.wanted));
            assert_eq!(declined.reason.as_deref(), Some("이유"));
            assert!(!declined.why.is_empty());
        }
        // The next job has its lines from memory and reads those again that
        // somebody objected to.
        let next = Cast::new(&script);
        let record = JobRecord {
            id: "next".into(),
            state: JobState::Running,
            ..job.record.clone()
        };
        let mut job = JobDir::create(root.path(), record).unwrap();
        next.finish(&mut job, &pack()).await;
        let read = next.asked().iter().any(|call| {
            let mut rows = asked(call).into_iter();
            rows.any(|row| row.text == marked(source) && row.now.is_some())
        });
        assert!(taken || read, "{text}");
    }
}

/// A name may begin or end with a mark, and may have no row of its own.
#[tokio::test]
async fn a_name_reviewers_want_changed_is_changed_wherever_it_stands() {
    const NAMES: [(&str, &str, &str); 5] = [
        ("Backpack (Large)", "배낭 (큰)", "배낭 (대형)"),
        ("Machine Casing [LV]", "기계 상자 [LV]", "기계 케이싱 [LV]"),
        ("Ember Sword+", "불씨 칼+", "불씨 검+"),
        ("★ Excalibur ★", "★ 엑칼 ★", "★ 엑스칼리버 ★"),
        ("Moonwell", "월정", "달의 샘"),
    ];
    let line =
        |name: &str| -> &'static str { format!("Bring the {name} to Mira, then go.").leak() };
    let said =
        |name: &str| -> &'static str { format!("미라에게 {name} 전하고 가세요.").leak() };
    let mut script = Script::default();
    let (mut items, mut quests) = (Vec::new(), Vec::new());
    for (at, (name, was, wanted)) in NAMES.into_iter().enumerate() {
        script
            .translated
            .extend([(name, was), (line(name), said(was))]);
        script.renamed.insert(line(name), (name, wanted));
        script.chosen.insert(name, wanted);
        // What a rule cannot find in a line is translated again.
        script.again.insert((line(name), said(was)), said(wanted));
        let (item, quest): (&str, &str) = (
            format!("item.ember.i{at}").leak(),
            format!("quest.{at}.desc").leak(),
        );
        if name != "Moonwell" {
            items.push((item, name));
        }
        quests.push((quest, line(name)));
    }
    let files = [file(MOD, &items), file(QUESTS, &quests)];
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    Cast::new(&script).finish(&mut job, &files).await;
    let shown = shown_rows(&job);
    for (at, (name, _, wanted)) in NAMES.into_iter().enumerate() {
        let quest = &shown[&format!("quest.{at}.desc")];
        assert_eq!(quest.as_deref(), Some(said(wanted)));
        if name != "Moonwell" {
            let item = &shown[&format!("item.ember.i{at}")];
            assert_eq!(item.as_deref(), Some(wanted));
        }
    }
    let quality = Quality::load(&job).unwrap().unwrap();
    assert_eq!(
        (quality.names, quality.declined.len()),
        (5, 0),
        "{quality:?}"
    );

    // The merge model may see it another way, and nobody can change what is
    // not there.
    script.chosen.insert("Ember Sword+", "불씨 칼+");
    script
        .renamed
        .insert(line("★ Excalibur ★"), ("Durandal", "듀랑달"));
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    Cast::new(&script).finish(&mut job, &files).await;
    let quality = Quality::load(&job).unwrap().unwrap();
    let mut declined: Vec<(&str, &str, &str)> = quality
        .declined
        .iter()
        .map(|declined| {
            let name = declined.name.as_deref().unwrap();
            (name, &*declined.wanted, &*declined.why[0])
        })
        .collect();
    declined.sort_unstable();
    assert_eq!(
        declined,
        [
            ("Durandal", "듀랑달", "no line surely means it"),
            ("Ember Sword+", "불씨 검+", "it is called 불씨 칼+"),
        ]
    );
}

/// `The forge` is not the `Sunken Forge` for certain. Told so, the reviewer
/// takes it back.
#[tokio::test]
async fn a_name_the_source_does_not_have_is_not_put_in() {
    const FORGE: &str = "The forge remembers every hand that fed it.";
    let was = script().translated[FORGE];
    let named = "가라앉은 대장간은 자신을 먹인 모든 손을 기억합니다.";
    let mut script = script();
    script
        .corrected
        .insert((FORGE, was), fix("terminology", named, "이름이 달라요"));
    script.again.insert((FORGE, named), was);
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    Cast::new(&script).finish(&mut job, &pack()).await;
    assert_eq!(shown_rows(&job), settled());
    let quality = Quality::load(&job).unwrap().unwrap();
    let [declined] = &quality.declined[..] else {
        panic!("{quality:?}");
    };
    assert!(declined.why[0].contains("Sunken Forge"), "{declined:?}");
}

#[tokio::test]
async fn rows_of_a_series_end_alike() {
    let rows = [
        ("1", "Row 1"),
        ("2", "Row 2"),
        ("3", "Row 3"),
        ("4", "Row 4"),
    ];
    let files = [file("region/r.0.0.mca!/signs", &rows)];
    let script = Script {
        translated: HashMap::from([
            ("Row 1", "1열"),
            ("Row 2", "2번째 줄"),
            ("Row 3", "3번째 줄"),
            ("Row 4", "4번째 줄"),
        ]),
        ..Script::default()
    };
    let root = tempfile::tempdir().unwrap();
    let options = JobOptions {
        map: true,
        ..options()
    };
    let mut job = new_job(root.path(), options);
    Cast::new(&script).finish(&mut job, &files).await;
    assert_eq!(shown_rows(&job)["1"].as_deref(), Some("1번째 줄"));
    let quality = Quality::load(&job).unwrap().unwrap();
    assert_eq!(quality.open, BTreeMap::new());
}

/// A guide that is polite on most of its pages is so on all of them, also
/// where a reviewer sees nothing wrong with a page.
#[tokio::test]
async fn a_guide_talks_one_way_on_all_its_pages() {
    let rows = [
        ("1", "The mill turns.", "방앗간이 돕니다."),
        ("2", "The dam holds.", "둑이 버팁니다."),
        ("3", "The weir leaks.", "보가 샙니다."),
        ("4", "The wheel creaks.", "바퀴가 삐걱거립니다."),
        ("5", "The grain is dry.", "곡식이 말랐다."),
        ("6", "The flour is fine.", "밀가루가 곱습니다."),
    ];
    let keys: Vec<String> = rows
        .iter()
        .map(|(at, ..)| format!("mill.guide.page.text.{at}"))
        .collect();
    let sources: Vec<(&str, &str)> = keys
        .iter()
        .zip(rows)
        .map(|(key, (_, source, _))| (key.as_str(), source))
        .collect();
    let files = [file("mods/mill.jar!/assets/mill/lang/en_us.json", &sources)];
    let mut script = Script {
        translated: rows
            .iter()
            .map(|(_, source, text)| (*source, *text))
            .collect(),
        ..Script::default()
    };
    let (dry, stray) = (rows[4].1, rows[4].2);
    script.again.insert((dry, stray), "곡식이 말랐습니다.");
    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    Cast::new(&script).finish(&mut job, &files).await;
    let shown = shown_rows(&job);
    assert_eq!(shown[&keys[4]].as_deref(), Some("곡식이 말랐습니다."));
    let quality = Quality::load(&job).unwrap().unwrap();
    assert_eq!(quality.open, BTreeMap::new());
    assert_eq!(quality.redone, 1);
}

/// Reviewers who ask for this and that, right and wrong, and a merge model
/// that sides with some of them: what they want is done, or on record with
/// why not.
#[tokio::test]
async fn nothing_a_reviewer_asks_for_disappears() {
    const FIRST: [(&str, &str); 5] = [
        ("Ember", "불씨"),
        ("Frost", "서리"),
        ("Storm", "폭풍"),
        ("Hollow", "공허"),
        ("Gilded", "금빛"),
    ];
    const LAST: [(&str, &str); 4] = [
        ("Lamp", "등불"),
        ("Bell (Large)", "종 (대형)"),
        ("Crown+", "왕관+"),
        ("Mill", "방앗간"),
    ];
    let mut script = Script::default();
    let mut rows: Vec<(&str, &str)> = Vec::new();
    let mut names: Vec<(&str, &str)> = Vec::new();
    for (at, (first, last)) in FIRST
        .iter()
        .flat_map(|first| LAST.iter().map(move |last| (first, last)))
        .enumerate()
    {
        let name: &str = format!("{} {}", first.0, last.0).leak();
        let called: &str = format!("{} {}", first.1, last.1).leak();
        let line: &str = format!("Bring %s of the {name} to Mira today.").leak();
        let said: &str = format!("오늘 미라에게 {called} %s개를 가져가세요.").leak();
        script.translated.extend([(name, called), (line, said)]);
        names.push((name, called));
        rows.push((format!("item.ember.i{at}").leak(), name));
        rows.push((format!("item.ember.i{at}.tooltip").leak(), line));
    }
    let dice = |text: &str, sides: usize| {
        text.bytes()
            .fold(7, |sum: usize, byte| sum * 31 % 9973 + usize::from(byte))
            % sides
    };
    let wishes: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let mut cast = Cast::new(&script);
    let (stage, asks, known) = (cast.stage.clone(), wishes.clone(), names.clone());
    cast.reviewer = ScriptedModel::new("test/reviewer", move |messages: &Messages| {
        let redo = *stage.lock().unwrap() == WorkerStage::Redo;
        let (mut texts, mut renamed) = (serde_json::Map::new(), Vec::new());
        for row in asked(&messages.user) {
            let now = row.now.clone().unwrap_or_default();
            if redo {
                let text = match dice(&now, 3) {
                    0 => now,
                    1 => now.replace("오늘", "이제"),
                    _ => continue,
                };
                texts.insert(row.id, text.into());
                continue;
            }
            let name = known.iter().find(|(name, _)| row.text.contains(name));
            let (name, called) = *name.expect("every row is about one of them");
            let is_name = row.text == name;
            let text = match dice(&row.text, 6) {
                0 if is_name => format!("낡은 {called}"),
                0 => now.replace("오늘", "지금"),
                1 => now.replace(MARK, ""),
                2 => row.text.clone(),
                3 => now,
                4 => {
                    let wanted = format!("새 {called}");
                    asks.lock().unwrap().push((name.to_owned(), wanted.clone()));
                    renamed.push(json!({"name": name, "to": wanted}));
                    continue;
                }
                _ => continue,
            };
            asks.lock().unwrap().push((row.text, text.clone()));
            texts.insert(
                row.id,
                json!({"kind": "style", "why": "이유", "text": text}),
            );
        }
        Reply::text(match redo {
            true => Value::Object(texts).to_string(),
            false => json!({"rows": texts, "names": renamed}).to_string(),
        })
    });
    cast.merger = ScriptedModel::new("test/merger", move |messages: &Messages| {
        let questions = messages.user.lines().filter_map(|line| {
            let (number, line) = line.split_once(". \"")?;
            let (name, called) = names.iter().find(|(name, _)| line.starts_with(name))?;
            let wanted = match dice(name, 2) {
                0 => (*called).to_owned(),
                _ => format!("새 {called}"),
            };
            Some((number.to_owned(), wanted.into()))
        });
        Reply::text(Value::Object(questions.collect()).to_string())
    });

    let root = tempfile::tempdir().unwrap();
    let mut job = new_job(root.path(), options());
    cast.finish(&mut job, &[file(MOD, &rows)]).await;
    let quality = Quality::load(&job).unwrap().unwrap();
    let shown = shown_rows(&job);
    let wishes = wishes.lock().unwrap().clone();
    assert!(wishes.len() > 20, "{wishes:?}");
    let mut done = 0;
    for (about, wanted) in &wishes {
        // A row, or a name wherever it stands.
        let lines = rows
            .iter()
            .filter(|(_, text)| marked(text).contains(about.as_str()));
        let row = rows
            .iter()
            .find(|(_, text)| marked(text) == *about)
            .unwrap()
            .0;
        let says = |key: &str, text: &str| marked(shown[key].as_deref().unwrap()).contains(text);
        let first = marked(script.translated[rows.iter().find(|(key, _)| *key == row).unwrap().1]);
        let granted = *wanted == first || lines.clone().all(|(key, _)| says(key, wanted));
        // Refused and put right in other words.
        let another = about.contains(MARK) && !says(row, &first);
        let declined = quality
            .declined
            .iter()
            .find(|declined| declined.name.as_deref() == Some(about) || declined.key == row);
        assert!(
            granted || another || declined.is_some_and(|declined| !declined.why.is_empty()),
            "{about}: {wanted} in {shown:#?} {:#?}",
            quality.declined
        );
        done += usize::from(granted || another);
    }
    assert!(done > 5 && quality.declined.len() > 5, "{done} {quality:?}");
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

/// A picture's words are rows like any other: read first, translated by what
/// is said beside them, read over, and never asked about again.
#[tokio::test]
async fn what_is_drawn_into_a_picture_is_translated_with_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = new_job(dir.path(), options());
    let mut script = script();
    script.drawn = r##"{"about": "a poster", "pieces": [
        {"text": "THE SUNKEN FORGE", "box": [100, 200, 900, 400], "role": "title", "color": "#000000"},
        {"text": "Open all night", "box": [100, 600, 900, 800], "role": "words", "color": "#000000"}]}"##;
    script.cut_out = r#"{"1": "Open all night"}"#;
    script.redrawn = r#"{"reads": ["밤새 영업"], "left": [], "lost": []}"#;
    script.translated.insert("Open all night", "밤새 열어요");
    script.corrected.insert(
        ("Open all night", "밤새 열어요"),
        fix("style", "밤새 영업", "포스터 문구예요"),
    );
    // Two bars of black where the words are.
    let pixels = (0..100 * 100).map(|at| match at / 100 {
        20..40 | 60..80 if (10..90).contains(&(at % 100)) && at % 100 % 20 < 16 => [0, 0, 0, 255],
        _ => [255; 4],
    });
    let image = Image {
        width: 100,
        height: 100,
        pixels: pixels.collect(),
    };
    let mut cast = Cast::new(&script);
    cast.pictures.push(Drawn {
        id: "poster".into(),
        file: PICTURES.into(),
        key: "poster".into(),
        also: Vec::new(),
        width: 100,
        height: 100,
        image: Arc::new(move || image.clone()),
        coarse: true,
        place: "on the walls of the map \"Ember\"".into(),
        shown: Vec::new(),
    });
    let stages = Mutex::new(Vec::new());
    let outcome = cast
        .run(&mut job, &pack(), &JobControl::new(), &|event| {
            if let LaneEvent::Stage { stage, .. } = event {
                stages.lock().unwrap().push(*stage);
            }
        })
        .await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(stages.lock().unwrap()[0], Stage::Pictures);
    let mut expected = settled();
    expected.insert("poster.1_text".into(), Some("밤새 영업".into()));
    assert_eq!(shown_rows(&job), expected);
    let told = cast.asked();
    let told = told.iter().find(|asked| asked.contains("Open all night"));
    let told = told.expect("a translator got it");
    assert!(
        told.contains("Lettering in one picture (a poster) on the walls"),
        "{told}"
    );
    assert!(told.contains("[room for "), "{told}");
    // The last call looks at the new picture, as the job delivers it.
    let last = cast.asked().pop().unwrap();
    assert!(last.ends_with("Replaced: \"Open all night\"."), "{last}");
    assert_eq!(Readings::load(&job).unwrap().spoiled().count(), 0);

    // The next run finds all of it done.
    let asked = cast.asked().len();
    cast.finish(&mut job, &pack()).await;
    assert_eq!(cast.asked().len(), asked);

    // A job from before pictures were read gets their words, and only those.
    let mut earlier = new_job(&dir.path().join("earlier"), options());
    let blind = Cast::new(&script);
    blind.finish(&mut earlier, &pack()).await;
    let asked = cast.asked().len();
    cast.finish(&mut earlier, &pack()).await;
    assert_eq!(shown_rows(&earlier), expected);
    let new = &cast.asked()[asked..];
    assert!(
        new.iter()
            .filter(|asked| asked.contains("The forge remembers"))
            .count()
            <= 1,
        "{new:#?}"
    );
}

/// Translate `files` as another job and say which texts it asked about.
async fn another(
    root: &Path,
    id: &str,
    options: JobOptions,
    files: &[LaneFile],
) -> (JobDir, Vec<String>) {
    let cast = Cast::new(&script());
    let mut job = named_job(root, id, options);
    cast.finish(&mut job, files).await;
    let calls = cast.asked();
    let mut texts: Vec<String> = calls
        .iter()
        .flat_map(|call| asked(call))
        .map(|row| row.text)
        .collect();
    texts.sort_unstable();
    texts.dedup();
    (job, texts)
}

/// Its reviewers settled at the very end what the core is called, after
/// every line had been translated and remembered.
#[tokio::test]
async fn a_pack_translated_again_asks_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = new_job(dir.path(), options());
    Cast::new(&script()).finish(&mut first, &pack()).await;
    assert_eq!(shown_rows(&first), settled());

    // The person is told so before, and that one more line costs something.
    let mut again = named_job(dir.path(), "again", options());
    let pair = LangPair::new("en_us", "ko_kr");
    let terms = store(&again).run_glossary(&pair, false).index().clone();
    let memory = TmMemory::new(Tm::open(dir.path().join("tm.sqlite")).unwrap(), terms, "");
    let quoted = |files: &[LaneFile]| {
        let work = Work::left(&again, files, &[], Some(&memory), false).unwrap();
        let calls = estimate(&work, &options(), |_| None).calls;
        (work.remembered, work.rows, calls > 0)
    };
    assert_eq!(quoted(&pack()), (settled().len(), 0, false));
    let mut more = pack();
    let line = "The tide never comes back twice.";
    more[0].source.insert("quest.late".into(), line.into());
    assert_eq!(quoted(&more), (settled().len(), 1, true));

    let cast = Cast::new(&script());
    let outcome = cast.finish(&mut again, &pack()).await;
    assert_eq!(cast.asked(), Vec::<String>::new());
    assert_eq!(shown_rows(&again), settled());
    assert_eq!(outcome.stats.tm_hits, settled().len());
}

#[tokio::test]
async fn only_lines_with_another_name_in_them_are_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = new_job(dir.path(), options());
    Cast::new(&script()).finish(&mut first, &pack()).await;
    let (pair, store) = (LangPair::new("en_us", "ko_kr"), store(&first));

    // One more name than before, which one line has.
    store
        .merge_extracted(&pair, [("First Light", "여명")])
        .unwrap();
    let (_, asked) = another(dir.path(), "new", options(), &pack()).await;
    assert_eq!(asked, ["First Light"]);

    // The person calls the core something else.
    let mut terms = store.load(&pair);
    terms.retain(|term| term.source != "Ember Core");
    let own = TermRule::new("Ember Core", "잉걸불 핵", TermOrigin::Manual);
    terms.push(own.clone());
    store.save(&pair, &terms).unwrap();
    // It is what the item is called now, and the lines about it are asked.
    let mut about_it = [ERRAND.to_owned(), LAMP.to_owned(), marked(WAKE)];
    about_it.sort_unstable();
    let (job, asked) = another(dir.path(), "changed", options(), &pack()).await;
    assert_eq!(asked, about_it);
    let item = row(&job, "item.ember.core").translated_text;
    assert_eq!(item.as_deref(), Some("잉걸불 핵"));

    // And takes it back: what was made for it is no good any more.
    terms.retain(|term| *term != own);
    store.save(&pair, &terms).unwrap();
    let (job, _) = another(dir.path(), "back", options(), &pack()).await;
    for (key, text) in shown_rows(&job) {
        assert!(!text.unwrap().contains("잉걸불"), "{key}");
    }
}

#[tokio::test]
async fn packs_share_the_lines_of_a_mod_they_both_have() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = new_job(dir.path(), options());
    Cast::new(&script()).finish(&mut first, &pack()).await;

    // Another pack with the mod, other quests, and names of its own.
    let store = store(&first);
    let pair = LangPair::new("en_us", "ko_kr");
    store
        .merge_extracted(&pair, [("Copper Rod", "구리 막대")])
        .unwrap();
    let other = [
        pack().swap_remove(0),
        file(
            "kubejs/assets/other/lang/en_us.json",
            &[("quest.9.desc", "Take the Copper Rod apart.")],
        ),
    ];
    let (_, asked) = another(dir.path(), "other", options(), &other).await;
    assert_eq!(asked, ["Take the Copper Rod apart."]);
}

#[tokio::test]
async fn a_line_is_not_given_in_another_speech_level() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = new_job(dir.path(), options());
    Cast::new(&script()).finish(&mut first, &pack()).await;
    let casual = JobOptions {
        speech_level: SpeechLevel::Banmal,
        ..options()
    };
    let (_, asked) = another(dir.path(), "casual", casual, &pack()).await;
    assert!(asked.iter().any(|text| text == ERRAND), "{asked:?}");
    // Both are there from now on.
    let (_, asked) = another(dir.path(), "usual", options(), &pack()).await;
    assert_eq!(asked, Vec::<String>::new());
}
