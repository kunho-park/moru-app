use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

use moru_core::glossary::{GlossaryStore, LangPair, TermOrigin, TermRule};
use moru_translate::{JobDir, JobOptions, JobRecord, JobState};
use serde_json::json;

use crate::{Environment, FolderPurpose, Shell};

use super::*;

fn map(input: Value) -> Map<String, Value> {
    let Value::Object(input) = input else {
        panic!("tool form must be an object");
    };
    input
}

#[test]
fn validates_form_structure_before_building_any_arguments() {
    let state = ToolboxState::default();
    let list = tool("glossary add").unwrap();
    let terms =
        || json!({"source_term": "--reset", "target_term": "모루", "scope": ["item.*", "block.*"]});
    let input = Input::new(&state, list, map(terms()), None).unwrap();
    assert_eq!(input.text("source_term"), Some("--reset"));
    assert!(
        Input::new(
            &state,
            list,
            map(json!({"source_term": ["one", "two"]})),
            None
        )
        .is_err()
    );
    assert!(Input::new(&state, list, map(json!({"scope": ["item.*", true]})), None).is_err());
    assert!(
        Input::new(
            &state,
            list,
            map(json!({"scope": vec!["*"; MAX_LIST_ITEMS + 1]})),
            None
        )
        .is_err()
    );
    assert!(Input::new(&state, list, map(json!({"unknown": "one"})), None).is_err());

    let batch = tool("batch").unwrap();
    let input = Input::new(
        &state,
        batch,
        map(json!({"batch_size": "20"})),
        Some("{}".into()),
    )
    .unwrap();
    assert_eq!(input.values["batch_size"].as_u64(), Some(20));
    assert!(
        Input::new(
            &state,
            batch,
            map(json!({"batch_size": "0"})),
            Some("{}".into())
        )
        .is_err()
    );
    assert!(
        Input::new(
            &state,
            batch,
            map(json!({"batch_size": [20, 50]})),
            Some("{}".into())
        )
        .is_err()
    );
    assert!(
        Input::new(
            &state,
            batch,
            map(json!({"no_dedup": "true"})),
            Some("{}".into())
        )
        .is_err()
    );
    assert!(Input::new(&state, batch, Map::new(), Some("{} false".into())).is_err());
    assert!(Input::new(&state, list, map(terms()), Some("{}".into())).is_err());
}

#[test]
fn grants_are_scoped_to_the_command_field_and_picker_type() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let first = root.join("one.lock");
    let second = root.join("two.lock");
    fs::write(&first, "one").unwrap();
    fs::write(&second, "two").unwrap();
    let state = ToolboxState::default();
    let tool = tool("lock merge").unwrap();
    let pick = state.grant(
        "lock merge",
        "base",
        PickedPath::new(&first, ToolPickKind::File, false).unwrap(),
    );
    let form = |key: &str, value: &str| {
        let mut fields = Map::new();
        fields.insert(key.to_owned(), Value::String(value.to_owned()));
        fields
    };
    let input = Input::new(&state, tool, form("base", &pick.handle), None).unwrap();
    assert_eq!(input.path("base"), Some(first.as_path()));
    assert!(Input::new(&state, tool, form("other", &pick.handle), None).is_err());
    assert!(Input::new(&state, tool, form("base", first.to_str().unwrap()), None).is_err());
    assert!(
        state
            .get(&pick.handle, "lock plan", &tool.fields[0])
            .is_err()
    );

    let next = state.grant(
        "lock merge",
        "base",
        PickedPath::new(&second, ToolPickKind::File, false).unwrap(),
    );
    assert!(Input::new(&state, tool, form("base", &pick.handle), None).is_err());
    let input = Input::new(&state, tool, form("base", &next.handle), None).unwrap();
    assert_eq!(input.path("base"), Some(second.as_path()));
    let wrong = state.grant(
        "lock merge",
        "base",
        PickedPath::new(&root, ToolPickKind::OutputFolder, false).unwrap(),
    );
    assert!(Input::new(&state, tool, form("base", &wrong.handle), None).is_err());
}

#[cfg(windows)]
#[test]
fn a_replacement_with_the_same_creation_time_loses_its_grant() {
    use std::os::windows::fs::FileTimesExt;

    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let path = root.join("selected.lock");
    fs::write(&path, "original").unwrap();
    let original = fs::metadata(&path).unwrap();
    let picked = PickedPath::new(&path, ToolPickKind::File, false).unwrap();
    fs::rename(&path, root.join("original.lock")).unwrap();
    let replacement = fs::File::create(&path).unwrap();
    replacement
        .set_times(
            fs::FileTimes::new()
                .set_created(original.created().unwrap())
                .set_modified(original.modified().unwrap()),
        )
        .unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().created().unwrap(),
        original.created().unwrap()
    );
    assert!(picked.recheck().is_err());
}

#[test]
fn writable_tool_inputs_cannot_alias_another_file() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let original = root.join("original.jsonl");
    let alias = root.join("session.jsonl");
    fs::write(&original, "original").unwrap();
    fs::hard_link(&original, &alias).unwrap();
    assert!(PickedPath::new(&alias, ToolPickKind::SaveFile, true).is_err());
    assert!(PickedPath::new(&alias, ToolPickKind::File, false).is_ok());
    let data = root.join("data");
    fs::create_dir(&data).unwrap();
    fs::hard_link(&original, data.join("memory.sqlite3")).unwrap();
    assert!(paths::validate_data(&data).is_err());
    fs::remove_file(data.join("memory.sqlite3")).unwrap();
    fs::create_dir(data.join("glossaries")).unwrap();
    fs::hard_link(&original, data.join("glossaries/terms.json")).unwrap();
    assert!(paths::validate_data(&data).is_err());
    fs::hard_link(&original, data.join("memory.sqlite3-wal")).unwrap();
    assert!(paths::memory_sidecars(&data.join("memory.sqlite3")).is_err());
    assert_eq!(fs::read_to_string(original).unwrap(), "original");
}

#[cfg(unix)]
#[test]
fn refuses_relocated_or_linked_inputs_and_output_parents() {
    use std::os::unix::fs::symlink;

    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let pack = root.join("pack");
    let elsewhere = root.join("other");
    fs::create_dir(&pack).unwrap();
    let picked = PickedPath::new(&pack, ToolPickKind::Folder, false).unwrap();
    let out = PickedPath::new(&pack.join("new.zip"), ToolPickKind::SaveFile, false).unwrap();
    fs::rename(&pack, &elsewhere).unwrap();
    fs::create_dir(&pack).unwrap();
    assert!(picked.recheck().is_err());
    assert!(out.recheck().is_err());
    symlink(&elsewhere, pack.join("nested")).unwrap();
    fs::create_dir(elsewhere.join("deeper")).unwrap();
    fs::write(elsewhere.join("deeper/source.txt"), "fixture").unwrap();
    assert!(paths::read_tree(&pack).is_err());
    assert!(PickedPath::new(&pack.join("nested"), ToolPickKind::Folder, false).is_err());
    assert!(
        PickedPath::new(
            &pack.join("nested/deeper/source.txt"),
            ToolPickKind::File,
            false
        )
        .is_err()
    );
    assert!(
        PickedPath::new(
            &pack.join("nested/deeper/result"),
            ToolPickKind::SaveFile,
            false
        )
        .is_err()
    );
    assert!(!elsewhere.join("deeper/result").exists());
}

#[test]
fn staging_keeps_source_and_existing_destination_intact() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let scratch = root.join("scratch");
    fs::create_dir(&scratch).unwrap();
    let destination = root.join("merged.lock");
    let picked = PickedPath::new(&destination, ToolPickKind::SaveFile, false).unwrap();
    let (args, writes) = Destinations::prepare(
        "lock merge",
        Map::new(),
        vec![("out".into(), picked)],
        &scratch,
    )
    .unwrap();
    fs::write(args["out"].as_str().unwrap(), "merged fixture").unwrap();
    fs::write(&destination, "first arrival").unwrap();
    assert!(
        writes
            .commit("lock merge", 1, |_| panic!("existing target overwritten"))
            .is_err()
    );
    assert_eq!(fs::read_to_string(&destination).unwrap(), "first arrival");

    let session = root.join("scripted.jsonl");
    fs::write(&session, "first\n").unwrap();
    let picked = PickedPath::new(&session, ToolPickKind::SaveFile, true).unwrap();
    let scratch = root.join("session-work");
    fs::create_dir(&scratch).unwrap();
    let (args, writes) = Destinations::prepare(
        "agent run",
        Map::new(),
        vec![("session".into(), picked)],
        &scratch,
    )
    .unwrap();
    fs::write(args["session"].as_str().unwrap(), "first\nlast\n").unwrap();
    assert_eq!(fs::read_to_string(&session).unwrap(), "first\n");
    writes.commit("agent run", 0, |_| {}).unwrap();
    assert_eq!(fs::read_to_string(&session).unwrap(), "first\nlast\n");
}

#[test]
fn scan_cache_is_reused_without_pruning_unrelated_data() {
    let sandbox = tempfile::tempdir().unwrap();
    let base = sandbox.path().canonicalize().unwrap();
    let prepare = || {
        let folder = PickedPath::new(&base, ToolPickKind::OutputFolder, false).unwrap();
        Destinations::prepare(
            "scan",
            Map::new(),
            vec![("cache_dir".into(), folder)],
            &base,
        )
    };
    let (first, _) = prepare().unwrap();
    let (second, _) = prepare().unwrap();
    assert_eq!(first["cache_dir"], second["cache_dir"]);
    let cache = Path::new(first["cache_dir"].as_str().unwrap());
    assert_eq!(cache, paths::scan_cache_path(&base).as_path());
    let scan = cache.join("scan-0000000000000001");
    fs::create_dir(&scan).unwrap();
    let unrelated = scan.join("keep.txt");
    fs::write(&unrelated, "unrelated fixture").unwrap();
    assert!(prepare().is_err());
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "unrelated fixture");
}

struct NoShell;
impl Shell for NoShell {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        panic!("fixture did not invoke a picker");
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        panic!("fixture did not invoke a picker");
    }

    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        panic!("fixture did not invoke an approval");
    }

    fn open_browser(&self, _: &Url) -> Result<(), String> {
        panic!("fixture did not open a browser");
    }
}

#[test]
fn a_saved_job_record_cannot_attach_a_different_modpack() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let approved = root.join("approved");
    let recorded = root.join("recorded");
    fs::create_dir(&approved).unwrap();
    fs::create_dir(&recorded).unwrap();
    let wb = Workbench::new(
        root.join("data"),
        Environment::Native {
            example: approved.clone(),
        },
        Arc::new(NoShell),
    )
    .unwrap();
    let data = &wb.0.data;
    let id = "fixture-job";
    let job = JobDir::create(
        &data.join("jobs"),
        JobRecord {
            id: id.into(),
            modpack: recorded.to_str().unwrap().into(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: "fixture/scripted".into(),
            options: JobOptions::default(),
            state: JobState::Completed,
            pause: None,
            usage: Default::default(),
            created_ms: 0,
            updated_ms: 0,
        },
    )
    .unwrap();
    let _lease = paths::job_scope(&wb, data, id).unwrap();
    assert!(paths::job_scope(&wb, data, id).is_err());
    assert!(paths::job_source(&wb, data, &job, None).is_err());
    wb.select(approved.clone(), false).unwrap();
    assert!(paths::job_source(&wb, data, &job, None).is_err());
    assert!(paths::job_source(&wb, data, &job, Some(&approved)).is_err());
    assert_eq!(
        paths::job_source(&wb, data, &job, Some(&recorded)).unwrap(),
        recorded
    );
}

#[test]
fn portable_glossary_sync_never_selects_an_ambient_origin() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let origin = Url::parse("http://127.0.0.1:4519").unwrap();
    let wb = Workbench::new(
        root.join("data"),
        Environment::Portable {
            fixture: root,
            model_origin: None,
            web_origin: Some(origin),
        },
        Arc::new(NoShell),
    )
    .unwrap();
    assert_eq!(sync_origin(&wb, None).unwrap(), "http://127.0.0.1:4519");
    for origin in [
        "https://moru.gg",
        "http://localhost:4519",
        "http://127.0.0.1:4518",
        "http://127.0.0.1:4519/path",
    ] {
        assert!(sync_origin(&wb, Some(origin)).is_err());
    }
}

/// Gives the set answer to every approval and keeps what it was asked.
struct Answer(AtomicBool, Mutex<Vec<String>>);

impl Shell for Answer {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        panic!("fixture did not invoke a picker");
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        panic!("fixture did not invoke a picker");
    }

    fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
        lock(&self.1).push(format!("{title}\n{message}"));
        Ok(self.0.load(Ordering::SeqCst))
    }

    fn open_browser(&self, _: &Url) -> Result<(), String> {
        panic!("fixture did not open a browser");
    }
}

async fn approve(wb: &Workbench, id: &str, form: Value) -> Result<bool, String> {
    let input = Input::new(&ToolboxState::default(), tool(id).unwrap(), map(form), None)?;
    wb.approve_deletion(id, &input, &wb.0.data).await
}

#[tokio::test]
async fn deleting_saved_data_asks_with_the_count_and_never_for_nothing() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().canonicalize().unwrap();
    let shell = Arc::new(Answer(AtomicBool::new(false), Mutex::default()));
    let wb = Workbench::new(
        root.join("data"),
        Environment::Portable {
            fixture: root.clone(),
            model_origin: None,
            web_origin: None,
        },
        shell.clone(),
    )
    .unwrap();
    let data = wb.0.data.clone();
    let pair = LangPair::new("en_us", "ko_kr");

    // Nothing to delete: no question, and the procedure does not run.
    assert!(!approve(&wb, "tm purge", json!({})).await.unwrap());
    assert!(
        !data.join("memory.sqlite3").exists(),
        "counting made a memory"
    );
    let memory = moru_runtime::open_memory(&data).unwrap();
    assert!(memory.remember(&pair, "Iron Ingot", "철 주괴", "g"));
    assert!(!approve(&wb, "tm purge", json!({})).await.unwrap());
    assert!(!approve(&wb, "glossary reset", json!({})).await.unwrap());
    let store = GlossaryStore::new(data.join("glossaries"));
    store
        .upsert(&pair, TermRule::new("Wither", "위더", TermOrigin::Manual))
        .unwrap();
    store.merge_extracted(&pair, [("Gear", "기어")]).unwrap();
    let mut rows = store.load(&pair);
    rows.push(TermRule::new("Stone", "돌", TermOrigin::Community));
    store.save(&pair, &rows).unwrap();
    let creeper = json!({"source_term": "Creeper"});
    assert!(!approve(&wb, "glossary remove", creeper).await.unwrap());
    assert!(lock(&shell.1).is_empty());

    // Declined: nothing is deleted.
    let declined = approve(&wb, "glossary reset", json!({})).await;
    assert_eq!(declined.unwrap_err(), "Cancelled by the user.");
    assert_eq!(
        *lock(&shell.1),
        ["용어 지우기\n용어 2개를 지울까요?\nen_us → ko_kr"]
    );
    assert_eq!(store.load(&pair).len(), 3);

    // Accepted: the procedure runs and deletes what was counted.
    shell.0.store(true, Ordering::SeqCst);
    let wither = json!({"source_term": "Wither", "source": "en_us"});
    assert!(approve(&wb, "glossary remove", wither).await.unwrap());
    assert_eq!(
        lock(&shell.1)[1],
        "용어 지우기\n용어 1개를 지울까요?\n‘Wither’ · en_us → ko_kr"
    );
    assert!(store.remove(&pair, "Wither", &[]).unwrap());
    assert!(approve(&wb, "glossary reset", json!({})).await.unwrap());
    assert_eq!(
        lock(&shell.1)[2],
        "용어 지우기\n용어 1개를 지울까요?\nen_us → ko_kr"
    );
    assert_eq!(store.reset(&pair).unwrap(), 1);

    // Other procedures never ask.
    assert!(approve(&wb, "tm stats", json!({})).await.unwrap());
    assert_eq!(lock(&shell.1).len(), 3);
}
