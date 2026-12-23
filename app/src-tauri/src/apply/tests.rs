use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moru_core::archive::{NewMember, write_zip};
use moru_translate::{JobDir, JobRecord, JobState};
use serde_json::json;

use super::*;
use crate::{Environment, FolderPurpose, Shell, ToolPickKind};

const OPTIONS_TEXT: &str = "version:3955\r\nresourcePacks:[\"vanilla\",\"mod_resources\",\"file/Faithful.zip\"]\r\n\
    lang:en_us\r\nkey_key.jump:key.keyboard.space\r\nmodded:[1,2]\r\n";
const CHAPTER: &str = "config/ftbquests/quests/chapters/workbench.snbt";

/// Applying never asks a native question or picks a folder; only deleting a
/// job asks, and it is answered yes.
#[derive(Default)]
struct NoPrompts {
    asked: std::sync::atomic::AtomicUsize,
}

impl Shell for NoPrompts {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        panic!("applying never picks a folder")
    }
    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        panic!("applying never picks a file")
    }
    fn confirm(&self, title: &str, _: &str) -> Result<bool, String> {
        assert_eq!(title, "작업 삭제", "applying never asks a native question");
        self.asked
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(true)
    }
    fn open_browser(&self, _: &url::Url) -> Result<(), String> {
        panic!("applying never opens a browser")
    }
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    pack: PathBuf,
    wb: Workbench,
    shell: Arc<NoPrompts>,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let pack = root.join("pack");
        fs::create_dir_all(pack.join("mods")).unwrap();
        let jar = write_zip(&[NewMember {
            name: "assets/example/lang/en_us.json",
            data: br#"{"item.example.gem":"Gem"}"#,
            deflate: true,
        }])
        .unwrap();
        fs::write(pack.join("mods/example.jar"), jar).unwrap();
        let lang = pack.join("kubejs/assets/pack/lang");
        fs::create_dir_all(&lang).unwrap();
        fs::write(
            lang.join("en_us.json"),
            r#"{"gui.book":"Read the book","gui.map":"Open the map"}"#,
        )
        .unwrap();
        fs::write(lang.join("ko_kr.json"), "{\"gui.map\":\"지도 열기\"}").unwrap();
        // A chapter whose text is rewritten in place.
        fs::create_dir_all(pack.join(CHAPTER).parent().unwrap()).unwrap();
        fs::write(
            pack.join(CHAPTER),
            "{\n id: \"1000000000000001\"\n quests: [{id:\"1000000000000002\", subtitle:\"Check the bench\"}]\n}",
        )
        .unwrap();
        fs::write(pack.join("options.txt"), OPTIONS_TEXT).unwrap();
        fs::create_dir_all(pack.join("logs")).unwrap();
        fs::write(pack.join("logs/latest.log"), "[main/INFO]: Stopping!\n").unwrap();
        let shell = Arc::new(NoPrompts::default());
        let wb = Workbench::new(
            root.join("data"),
            Environment::Portable {
                fixture: pack.clone(),
                model_origin: None,
                web_origin: None,
            },
            shell.clone(),
        )
        .unwrap();
        wb.select(pack.clone(), false).unwrap();
        Self {
            _tmp: tmp,
            root,
            pack,
            wb,
            shell,
        }
    }

    fn job(&self, id: &str) -> JobDir {
        self.job_in(id, JobState::Completed)
    }

    fn job_in(&self, id: &str, state: JobState) -> JobDir {
        self.job_with(id, state, "en_us", "ko_kr")
    }

    fn job_with(&self, id: &str, state: JobState, source: &str, target: &str) -> JobDir {
        let job = JobDir::create(
            &self.wb.jobs_dir(),
            JobRecord {
                id: id.into(),
                modpack: self.pack.to_str().unwrap().into(),
                source: source.into(),
                target: target.into(),
                model: "ollama/translator".into(),
                options: Default::default(),
                state,
                pause: None,
                usage: Default::default(),
                created_ms: 10,
                updated_ms: 20,
            },
        )
        .unwrap();
        job.write_result(&json!({
            "job": id,
            "entries": [
                {"file": "mods/example.jar!/assets/example/lang/en_us.json", "key": "item.example.gem",
                 "source_text": "Gem", "translated_text": "보석", "errors": [], "status": "passed"},
                {"file": "kubejs/assets/pack/lang/en_us.json", "key": "gui.book",
                 "source_text": "Read the book", "translated_text": "책 읽기", "errors": [], "status": "passed"},
                {"file": CHAPTER, "key": "quests[0].subtitle",
                 "source_text": "Check the bench", "translated_text": "작업대 확인", "errors": [], "status": "passed"},
            ],
            "stats": moru_translate::Stats { total_entries: 3, ..Default::default() }
        }))
        .unwrap();
        self.wb
            .bind_job_instance(&job, &self.wb.selection().unwrap())
            .unwrap();
        job
    }

    fn snapshot(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        snapshot(&self.pack)
    }

    async fn apply(&self, id: &str) -> Result<ApplyOutcome, String> {
        self.wb.apply_to_instance(id.into(), false, true).await
    }

    async fn applied(&self, id: &str) -> Applied {
        let (applied, withheld) = self.applied_without(id).await;
        assert!(withheld.is_empty(), "{withheld:?}");
        applied
    }

    /// Applied, and what the instance goes without.
    async fn applied_without(&self, id: &str) -> (Applied, Withheld) {
        match self.apply(id).await.unwrap() {
            ApplyOutcome::Applied { applied, withheld } => (applied, withheld),
            other => panic!("not applied: {other:?}"),
        }
    }

    async fn undo(&self, id: &str) -> Result<UndoOutcome, String> {
        self.wb.undo_apply(id.into(), false).await
    }

    async fn state(&self, id: &str) -> ApplyState {
        self.wb.apply_state(id.into()).await.unwrap()
    }
}

/// Every file and folder below `root` with its bytes; a link by its target.
fn snapshot(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let kind = entry.file_type().unwrap();
            if kind.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                out.insert(name, Some(target.to_string_lossy().as_bytes().to_vec()));
            } else if kind.is_dir() {
                out.insert(name, None);
                stack.push(path);
            } else {
                out.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    out
}

/// Nothing of an apply is left in the job's app data.
fn no_record(job: &JobDir) {
    assert!(!job.dir.join(STORE).exists());
    let leftovers: Vec<_> = fs::read_dir(&job.dir)
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
        .filter(|name| name.starts_with(".apply-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[tokio::test]
async fn applying_then_undoing_puts_every_byte_back() {
    let f = Fixture::new();
    let job = f.job("one");
    let before = f.snapshot();
    let state = f.state("one").await;
    assert_eq!(state.blocked, None);
    assert_eq!(state.instance.as_deref(), Some("pack"));
    assert_eq!(state.game, GameState::Closed);
    assert_eq!(state.language.as_deref(), Some("en_us"));
    assert!(state.can_enable && state.applied.is_none() && !state.other_job);

    let applied = f.applied("one").await;
    let name = applied.resource_pack.clone().unwrap();
    assert!(name.ends_with(".zip"), "{name}");
    assert!(applied.enabled);
    assert_eq!(applied.language.as_deref(), Some("ko_kr"));
    // The pack is new; the kubejs language file and the chapter were replaced.
    assert_eq!(
        (applied.created, applied.replaced, applied.datapack.clone()),
        (1, 2, None)
    );
    assert!(!applied.behind);
    let pack = f.pack.join("resourcepacks").join(&name);
    let names = zip::ZipArchive::new(File::open(&pack).unwrap())
        .unwrap()
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect::<Vec<_>>();
    assert!(
        names.contains(&"assets/example/lang/ko_kr.json".to_owned()),
        "{names:?}"
    );
    let override_text = text(&f.pack.join("kubejs/assets/pack/lang/ko_kr.json"));
    assert!(override_text.contains("책 읽기") && override_text.contains("지도 열기"));
    // Only our entry and the language changed; the rest kept its bytes and place.
    assert_eq!(
        text(&f.pack.join("options.txt")),
        format!(
            "version:3955\r\nresourcePacks:[\"vanilla\",\"mod_resources\",\"file/Faithful.zip\",\"file/{name}\"]\r\n\
             lang:ko_kr\r\nkey_key.jump:key.keyboard.space\r\nmodded:[1,2]\r\n"
        )
    );
    let state = f.state("one").await;
    assert_eq!(state.applied, Some(applied));
    assert_eq!(state.language.as_deref(), Some("ko_kr"));

    assert!(matches!(
        f.undo("one").await.unwrap(),
        UndoOutcome::Undone { kept: 0 }
    ));
    assert_eq!(f.snapshot(), before);
    no_record(&job);
    assert!(f.state("one").await.applied.is_none());
    assert!(f.undo("one").await.is_err());
}

#[tokio::test]
async fn a_running_game_stops_both_apply_and_undo() {
    let f = Fixture::new();
    let job = f.job("one");
    let before = f.snapshot();
    // The game holds its log open while it runs.
    let game = File::open(f.pack.join("logs/latest.log")).unwrap();
    assert_eq!(f.state("one").await.game, GameState::Running);
    assert!(matches!(
        f.apply("one").await.unwrap(),
        ApplyOutcome::Running
    ));
    // The person saying it is closed does not outweigh a game seen running.
    assert!(matches!(
        f.wb.apply_to_instance("one".into(), true, true)
            .await
            .unwrap(),
        ApplyOutcome::Running
    ));
    assert_eq!(f.snapshot(), before);
    no_record(&job);
    drop(game);

    f.applied("one").await;
    let applied = f.snapshot();
    let game = File::open(f.pack.join("logs/latest.log")).unwrap();
    assert!(matches!(f.undo("one").await.unwrap(), UndoOutcome::Running));
    assert_eq!(f.snapshot(), applied);
    drop(game);
    assert!(matches!(
        f.undo("one").await.unwrap(),
        UndoOutcome::Undone { kept: 0 }
    ));
    assert_eq!(f.snapshot(), before);
}

#[tokio::test]
async fn a_game_that_cannot_be_checked_waits_for_the_person() {
    let f = Fixture::new();
    let job = f.job("one");
    // Something else stands where the log would be.
    let log = f.pack.join("logs/latest.log");
    fs::remove_file(&log).unwrap();
    fs::create_dir(&log).unwrap();
    let before = f.snapshot();
    assert_eq!(f.state("one").await.game, GameState::Unknown);
    assert!(matches!(
        f.apply("one").await.unwrap(),
        ApplyOutcome::Unknown
    ));
    assert_eq!(f.snapshot(), before);
    no_record(&job);
    let outcome =
        f.wb.apply_to_instance("one".into(), true, true)
            .await
            .unwrap();
    assert!(matches!(outcome, ApplyOutcome::Applied { .. }));
    assert!(matches!(f.undo("one").await.unwrap(), UndoOutcome::Unknown));
    let outcome = f.wb.undo_apply("one".into(), true).await.unwrap();
    assert!(matches!(outcome, UndoOutcome::Undone { kept: 0 }));
    assert_eq!(f.snapshot(), before);
}

/// The files an apply went without, as `(path, reason, rows)`.
#[cfg(unix)]
fn files(withheld: &Withheld) -> Vec<(&str, &str, usize)> {
    assert!(withheld.rows.is_empty(), "{:?}", withheld.rows);
    withheld
        .files
        .iter()
        .map(|file| (file.file.as_str(), file.reason.as_str(), file.rows))
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn links_in_the_instance_are_never_followed() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let job = f.job("one");
    let name = f.applied("one").await.resource_pack.unwrap();
    f.undo("one").await.unwrap();
    let outside = f.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("options.txt"), "lang:en_us\n").unwrap();
    let away = snapshot(&outside);
    let pack_path = format!("resourcepacks/{name}");

    // A resourcepacks folder that leads elsewhere: everything but the pack.
    symlink(&outside, f.pack.join("resourcepacks")).unwrap();
    let before = f.snapshot();
    let (applied, withheld) = f.applied_without("one").await;
    assert_eq!(
        files(&withheld),
        [(
            pack_path.as_str(),
            "resourcepacks is a link or not a plain folder or file",
            1
        )]
    );
    assert_eq!((applied.resource_pack, applied.enabled), (None, false));
    assert_eq!((applied.created, applied.replaced), (0, 2));
    let options = text(&f.pack.join("options.txt"));
    assert!(options.contains("lang:ko_kr") && !options.contains(&name));
    f.undo("one").await.unwrap();
    assert_eq!((f.snapshot(), snapshot(&outside)), (before, away.clone()));
    fs::remove_file(f.pack.join("resourcepacks")).unwrap();

    // An options.txt that is a link to someone else's file is not touched.
    fs::remove_file(f.pack.join("options.txt")).unwrap();
    symlink(outside.join("options.txt"), f.pack.join("options.txt")).unwrap();
    let before = f.snapshot();
    assert!(!f.state("one").await.can_enable);
    let applied = f.applied("one").await;
    assert!(applied.resource_pack.is_some() && !applied.enabled);
    f.undo("one").await.unwrap();
    assert_eq!((f.snapshot(), snapshot(&outside)), (before, away.clone()));
    fs::remove_file(f.pack.join("options.txt")).unwrap();
    fs::write(f.pack.join("options.txt"), OPTIONS_TEXT).unwrap();

    // A link already sitting where the pack goes.
    fs::create_dir(f.pack.join("resourcepacks")).unwrap();
    symlink(outside.join("options.txt"), f.pack.join(&pack_path)).unwrap();
    let before = f.snapshot();
    let (_, withheld) = f.applied_without("one").await;
    assert_eq!(
        files(&withheld),
        [(pack_path.as_str(), "not a plain file", 1)]
    );
    f.undo("one").await.unwrap();
    assert_eq!((f.snapshot(), snapshot(&outside)), (before, away));
    no_record(&job);
}

/// Folders and files the person may not write or read; none when permissions
/// do not stop this user (root).
#[cfg(unix)]
struct Shut(Vec<PathBuf>);

#[cfg(unix)]
impl Shut {
    fn new(paths: &[(PathBuf, u32)]) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        let shut = Self(paths.iter().map(|(path, _)| path.clone()).collect());
        for (path, mode) in paths {
            fs::set_permissions(path, fs::Permissions::from_mode(*mode)).unwrap();
        }
        let open = paths.iter().any(|(path, _)| {
            if path.is_dir() {
                fs::write(path.join("probe"), b"").is_ok()
            } else {
                fs::read(path).is_ok()
            }
        });
        if open {
            eprintln!("skipped: permissions do not apply to this user");
        }
        (!open).then_some(shut)
    }
}

#[cfg(unix)]
impl Drop for Shut {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for path in &self.0 {
            let mode = if path.is_dir() { 0o755 } else { 0o644 };
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_that_cannot_be_read_or_written_is_left_out_and_undo_still_works() {
    let f = Fixture::new();
    f.job("one");
    let before = f.snapshot();
    // Someone else's chapter, and a language folder nothing may be added to.
    let Some(shut) = Shut::new(&[
        (f.pack.join(CHAPTER), 0o200),
        (f.pack.join("kubejs/assets/pack/lang"), 0o555),
    ]) else {
        return;
    };
    // A chapter nobody can read can't be exported either; the export says so.
    let (applied, withheld) = f.applied_without("one").await;
    assert_eq!(
        files(&withheld),
        [
            (CHAPTER, "access denied", 1),
            ("kubejs/assets/pack/lang/ko_kr.json", "access denied", 1),
        ]
    );
    assert!(applied.resource_pack.is_some() && applied.enabled);
    assert_eq!((applied.created, applied.replaced), (1, 0));
    // The record says the same after a restart, and undoes the rest.
    assert_eq!(f.state("one").await.applied, Some(applied));
    assert!(matches!(
        f.undo("one").await.unwrap(),
        UndoOutcome::Undone { kept: 0 }
    ));
    drop(shut);
    assert_eq!(f.snapshot(), before);
}

#[cfg(unix)]
#[tokio::test]
async fn an_instance_nothing_can_be_written_to_stays_as_it_was() {
    let f = Fixture::new();
    let job = f.job("one");
    let packs = f.pack.join("resourcepacks");
    fs::create_dir(&packs).unwrap();
    let before = f.snapshot();
    let Some(shut) = Shut::new(&[
        (packs, 0o555),
        (f.pack.join("kubejs/assets/pack/lang"), 0o555),
        (f.pack.join("config/ftbquests/quests/chapters"), 0o555),
    ]) else {
        return;
    };
    let error = f.apply("one").await.unwrap_err();
    drop(shut);
    assert!(
        error.starts_with(&format!(
            "no installable translations in this job: {CHAPTER}: access denied; "
        )),
        "{error}"
    );
    assert_eq!(f.snapshot(), before);
    no_record(&job);
    assert!(f.state("one").await.applied.is_none());
    // Nothing is held back: the next apply goes through.
    f.applied("one").await;
}

/// A row that would break its page's markup stays behind alone, and the
/// person learns which one it is.
#[tokio::test]
async fn a_row_the_writer_refuses_does_not_stop_the_apply() {
    let f = Fixture::new();
    let member = "assets/guide/patchouli_books/book/en_us/entries/moon.json";
    let page = json!({"pages": [{"text": "The Moon is grey."}, {"text": "The Moon has no air."}]});
    let jar = write_zip(&[NewMember {
        name: member,
        data: page.to_string().as_bytes(),
        deflate: true,
    }])
    .unwrap();
    fs::write(f.pack.join("mods/guide.jar"), jar).unwrap();
    let job = f.job("one");
    let file = format!("mods/guide.jar!/{member}");
    let row = |at: usize, source: &str, text: &str, status: &str| {
        json!({"file": file, "key": format!("pages[{at}].text"), "source_text": source,
            "translated_text": text, "errors": [], "status": status})
    };
    job.write_result(&json!({
        "job": "one",
        "entries": [
            row(0, "The Moon is grey.", "달은 회색이에요.", "passed"),
            row(1, "The Moon has no air.", "$(k:jump)로 높이 뛰어요.", "skipped"),
        ],
        "stats": moru_translate::Stats { total_entries: 2, ..Default::default() }
    }))
    .unwrap();
    let (applied, withheld) = f.applied_without("one").await;
    assert_eq!(withheld.count(), 1);
    assert_eq!(
        (
            withheld.rows[0].id.file.as_str(),
            withheld.rows[0].id.key.as_str()
        ),
        (file.as_str(), "pages[1].text")
    );
    assert_eq!(
        withheld.rows[0].reasons,
        ["markup $(k:jump) added or duplicated (1x); do not invent markup"]
    );
    let pack = f
        .pack
        .join("resourcepacks")
        .join(applied.resource_pack.unwrap());
    let bytes = moru_core::archive::Archive::open(&pack)
        .unwrap()
        .read("assets/guide/patchouli_books/book/ko_kr/entries/moon.json")
        .unwrap()
        .unwrap();
    let page: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(page["pages"][0]["text"], "달은 회색이에요.");
    assert_eq!(page["pages"][1]["text"], "The Moon has no air.");
}

#[tokio::test]
async fn undo_leaves_what_changed_after_applying() {
    let f = Fixture::new();
    f.job("one");
    let applied = f.applied("one").await;
    let name = applied.resource_pack.unwrap();
    // The person edits a file applying wrote, and the game rewrites its
    // options with a setting changed.
    let edited = f.pack.join("kubejs/assets/pack/lang/ko_kr.json");
    fs::write(&edited, "{\"gui.book\":\"내가 고친 책\"}").unwrap();
    let options = f.pack.join("options.txt");
    fs::write(&options, text(&options) + "fov:0.5\r\n").unwrap();

    assert!(matches!(
        f.undo("one").await.unwrap(),
        UndoOutcome::Undone { kept: 1 }
    ));
    assert_eq!(text(&edited), "{\"gui.book\":\"내가 고친 책\"}");
    assert!(!f.pack.join("resourcepacks").exists(), "{name}");
    assert_eq!(text(&options), format!("{OPTIONS_TEXT}fov:0.5\r\n"));
}

#[tokio::test]
async fn applying_again_starts_from_the_originals() {
    let f = Fixture::new();
    f.job("one");
    let before = f.snapshot();
    f.applied("one").await;
    let once = f.snapshot();
    f.applied("one").await;
    assert_eq!(f.snapshot(), once);
    assert!(matches!(
        f.undo("one").await.unwrap(),
        UndoOutcome::Undone { kept: 0 }
    ));
    assert_eq!(f.snapshot(), before);
}

#[tokio::test]
async fn one_job_at_a_time_and_a_copied_record_undoes_nothing() {
    let f = Fixture::new();
    let first = f.job("one");
    let second = f.job("two");
    f.applied("one").await;
    let applied = f.snapshot();
    assert!(matches!(
        f.apply("two").await.unwrap(),
        ApplyOutcome::OtherJob
    ));
    assert!(f.state("two").await.other_job);
    assert_eq!(f.snapshot(), applied);

    // Copying the first job's record into the second grants no undo.
    let from = first.dir.join(STORE);
    let to = second.dir.join(STORE);
    fs::create_dir_all(to.join(BACKUPS)).unwrap();
    fs::copy(from.join(RECEIPT), to.join(RECEIPT)).unwrap();
    for entry in fs::read_dir(from.join(BACKUPS)).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), to.join(BACKUPS).join(entry.file_name())).unwrap();
    }
    assert!(f.undo("two").await.is_err());
    assert_eq!(f.snapshot(), applied);
    fs::remove_dir_all(&to).unwrap();

    f.undo("one").await.unwrap();
    assert!(matches!(
        f.apply("two").await.unwrap(),
        ApplyOutcome::Applied { .. }
    ));
}

#[tokio::test]
async fn unfinished_and_tutorial_jobs_are_not_applied() {
    let f = Fixture::new();
    let before = f.snapshot();
    let paused = f.job_in("paused", JobState::Paused);
    assert_eq!(f.state("paused").await.blocked, Some(Blocked::NotCompleted));
    assert!(f.apply("paused").await.is_err());
    no_record(&paused);
    let example = f.job("example");
    fs::write(example.dir.join("example"), b"").unwrap();
    assert_eq!(f.state("example").await.blocked, Some(Blocked::Example));
    assert!(f.apply("example").await.is_err());
    no_record(&example);
    assert_eq!(f.snapshot(), before);
}

/// Each exported archive's members by kind: names and bytes, not timestamps.
fn archives(export: &crate::ExportResult) -> BTreeMap<String, BTreeMap<String, Vec<u8>>> {
    use std::io::Read;
    let mut out = BTreeMap::new();
    for path in &export.files {
        let kind = format!("{:?}", export.kinds[path]);
        let mut members = BTreeMap::new();
        if let Ok(mut zip) = zip::ZipArchive::new(File::open(path).unwrap()) {
            for index in 0..zip.len() {
                let mut member = zip.by_index(index).unwrap();
                let mut bytes = Vec::new();
                member.read_to_end(&mut bytes).unwrap();
                members.insert(member.name().unwrap().into_owned(), bytes);
            }
        } else {
            members.insert(String::new(), fs::read(path).unwrap());
        }
        out.insert(kind, members);
    }
    out
}

#[tokio::test]
async fn exports_read_the_instance_as_it_was_while_applied() {
    let f = Fixture::new();
    let job = f.job("one");
    let exports = job.dir.join("exports");
    let before = archives(&f.wb.export_into(&job, &exports).unwrap());
    f.applied("one").await;
    // The chapter now holds the translation itself.
    assert!(text(&f.pack.join(CHAPTER)).contains("작업대 확인"));
    let applied = archives(&f.wb.export_into(&job, &exports).unwrap());
    assert_eq!(applied, before);
    // A file the person changed after applying is the instance's own again.
    fs::write(
        f.pack.join(CHAPTER),
        "{\n id: \"1000000000000001\"\n quests: [{id:\"1000000000000002\", subtitle:\"Check the new bench\"}]\n}",
    )
    .unwrap();
    let export = f.wb.export_into(&job, &exports).unwrap();
    let withheld = export.withheld.as_ref().unwrap();
    assert_eq!(withheld.rows.len(), 1);
    assert_eq!(withheld.rows[0].id.file, CHAPTER);
    assert_eq!(
        withheld.rows[0].reasons,
        ["the source text changed after the translation"]
    );
    let members = archives(&export);
    assert!(!members["Overrides"].contains_key(CHAPTER));
    assert_eq!(members["ResourcePack"], before["ResourcePack"]);
}

/// A plan of an overrides archive holding a world datapack and its note.
fn datapack_plan<'a>(f: &Fixture, root: &'a Dir) -> Plan<'a> {
    let archive = f.root.join("overrides.zip");
    let zip = write_zip(&[
        NewMember {
            name: "moru-world-datapacks/INSTALL.txt",
            data: b"copy it",
            deflate: false,
        },
        NewMember {
            name: "moru-world-datapacks/moru-translation/pack.mcmeta",
            data: b"{}",
            deflate: false,
        },
        NewMember {
            name: "moru-world-datapacks/moru-translation/data/ex/loot_table/chest.json",
            data: b"{\"pools\":[]}",
            deflate: true,
        },
    ])
    .unwrap();
    fs::write(&archive, zip).unwrap();
    let mut plan = Plan::new(root, "");
    plan.overrides(&archive, &Rows(Lock::new("en_us", "ko_kr")))
        .unwrap();
    plan
}

fn paths<'a>(plan: &'a Plan<'_>) -> Vec<&'a str> {
    plan.steps.iter().map(|step| step.path.as_str()).collect()
}

#[test]
fn a_world_datapack_goes_to_a_global_loader_when_there_is_one() {
    let f = Fixture::new();
    fs::create_dir_all(f.pack.join("config/openloader/data")).unwrap();
    fs::create_dir_all(f.pack.join("saves/World/datapacks")).unwrap();
    fs::write(f.pack.join("saves/World/level.dat"), b"level").unwrap();
    let root = Dir::open(&f.pack).unwrap();
    let plan = datapack_plan(&f, &root);
    assert_eq!(
        plan.datapack,
        Some(Datapack::Loader {
            folder: "config/openloader/data".into()
        })
    );
    assert_eq!(
        paths(&plan),
        [
            "config/openloader/data/moru-translation/data/ex/loot_table/chest.json",
            "config/openloader/data/moru-translation/pack.mcmeta",
        ]
    );
}

#[test]
fn a_world_datapack_goes_into_each_world_and_undo_takes_it_out() {
    let f = Fixture::new();
    let job = f.job("one");
    for world in ["Alpha", "Beta"] {
        fs::create_dir_all(f.pack.join("saves").join(world)).unwrap();
        fs::write(f.pack.join("saves").join(world).join("level.dat"), b"level").unwrap();
    }
    // Not a world: no level.dat.
    fs::create_dir_all(f.pack.join("saves/backups")).unwrap();
    let before = f.snapshot();
    let root = Dir::open(&f.pack).unwrap();
    let mut plan = datapack_plan(&f, &root);
    assert_eq!(plan.datapack, Some(Datapack::Worlds { worlds: 2 }));
    assert_eq!(paths(&plan).len(), 4);
    assert!(paths(&plan).iter().all(|path| {
        path.starts_with("saves/Alpha/datapacks/moru-translation/")
            || path.starts_with("saves/Beta/datapacks/moru-translation/")
    }));
    let store = Store::fresh(&job).unwrap();
    let receipt = plan.backup(&store, (None, 0)).unwrap();
    let wrote = std::cell::RefCell::new(Vec::new());
    plan.install(|file| wrote.borrow_mut().push(file.to_owned()))
        .unwrap();
    assert_eq!(
        fs::read(
            f.pack
                .join("saves/Beta/datapacks/moru-translation/pack.mcmeta")
        )
        .unwrap(),
        b"{}"
    );
    assert!(!f.pack.join("moru-world-datapacks").exists());
    assert_eq!(revert(&root, &store, &receipt).unwrap(), 0);
    assert_eq!(f.snapshot(), before);
}

#[test]
fn without_a_loader_or_a_world_the_datapack_waits_for_the_person() {
    let f = Fixture::new();
    let root = Dir::open(&f.pack).unwrap();
    let plan = datapack_plan(&f, &root);
    assert_eq!(plan.datapack, Some(Datapack::Manual));
    assert!(plan.steps.is_empty());
}

/// What a scan of the pack hands a new job: each file's source and existing
/// text, and the start row's counts.
type Scanned = (Vec<(String, String, String)>, (usize, usize, usize, usize));

async fn scanned(f: &Fixture, target: &str) -> Scanned {
    scanned_from(f, "en_us", target).await
}

async fn scanned_from(f: &Fixture, source: &str, target: &str) -> Scanned {
    let (wb, pack) = (f.wb.clone(), f.pack.clone());
    let pair = moru_core::glossary::LangPair::new(source, target);
    let scan =
        tokio::task::spawn_blocking(move || wb.scan_current(&pack, &pair, None, None, &|_| {}))
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    let mut files: Vec<_> = scan
        .files
        .iter()
        .map(|file| {
            let (source, existing) = (&file.source, &file.existing);
            (
                file.path.clone(),
                format!("{source:?}"),
                format!("{existing:?}"),
            )
        })
        .collect();
    files.sort();
    (files, scan.counts())
}

fn chapter_source(scanned: &Scanned) -> &str {
    &scanned
        .0
        .iter()
        .find(|(path, ..)| path == CHAPTER)
        .unwrap()
        .1
}

#[tokio::test]
async fn a_new_job_on_an_applied_instance_reads_it_as_it_was() {
    let f = Fixture::new();
    f.job("one");
    let before = scanned(&f, "ko_kr").await;
    let before_ja = scanned(&f, "ja_jp").await;
    assert!(chapter_source(&before).contains("Check the bench"));
    f.applied("one").await;
    // The chapter on disk now holds Korean, yet a new job sees the English it had.
    assert!(text(&f.pack.join(CHAPTER)).contains("작업대 확인"));
    assert_eq!(scanned(&f, "ko_kr").await, before);
    // Whatever the new job translates into, the source is the one before applying.
    assert_eq!(scanned(&f, "ja_jp").await, before_ja);
    // A file the person changed after applying is read as it is now.
    fs::write(
        f.pack.join(CHAPTER),
        "{\n id: \"1000000000000001\"\n quests: [{id:\"1000000000000002\", subtitle:\"Check the new bench\"}]\n}",
    )
    .unwrap();
    assert!(chapter_source(&scanned(&f, "ko_kr").await).contains("Check the new bench"));
}

#[tokio::test]
async fn after_undo_a_scan_is_what_it_was_before_applying() {
    let f = Fixture::new();
    f.job("one");
    let before = scanned(&f, "ko_kr").await;
    f.applied("one").await;
    f.undo("one").await.unwrap();
    assert_eq!(scanned(&f, "ko_kr").await, before);
}

#[tokio::test]
async fn an_applied_job_is_kept_until_it_is_undone() {
    let f = Fixture::new();
    let job = f.job("one");
    let before = scanned(&f, "ko_kr").await;
    f.applied("one").await;
    let delete = || async {
        serde_json::to_value(f.wb.delete_jobs(vec!["one".into()]).await.unwrap()).unwrap()
    };
    // Nothing else could go, so nothing was asked.
    assert_eq!(
        delete().await,
        json!({"deleted": [], "refused": [{"id": "one", "reason": "applied"}]})
    );
    assert_eq!(f.shell.asked.load(std::sync::atomic::Ordering::Relaxed), 0);
    // The job, its backup and its note stay, so a new job still reads the originals.
    assert!(job.dir.join(STORE).join(RECEIPT).is_file());
    assert!(f.wb.has_apply(&job));
    assert_eq!(scanned(&f, "ko_kr").await, before);
    f.undo("one").await.unwrap();
    assert_eq!(delete().await, json!({"deleted": ["one"], "refused": []}));
    assert_eq!(f.shell.asked.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(!job.dir.exists());
    // The instance is as it was, and a scan reads it as it is.
    assert!(!f.pack.join("resourcepacks").exists());
    assert_eq!(scanned(&f, "ko_kr").await, before);
}

#[tokio::test]
async fn a_translation_from_the_applied_language_reads_the_applied_text() {
    let f = Fixture::new();
    f.job("one");
    let korean = f.job_with("two", JobState::Completed, "ko_kr", "ja_jp");
    let english = (scanned(&f, "ko_kr").await, scanned(&f, "ja_jp").await);
    let ko_ja_before = scanned_from(&f, "ko_kr", "ja_jp").await;
    let pack = f.applied("one").await.resource_pack.unwrap();
    // From Korean, the chapter rewritten in place and our pack's ko_kr are the
    // source: the job works from the Korean that is there.
    let ko_ja = scanned_from(&f, "ko_kr", "ja_jp").await;
    assert!(chapter_source(&ko_ja).contains("작업대 확인"));
    let ours = format!("resourcepacks/{pack}!/");
    assert!(
        ko_ja
            .0
            .iter()
            .any(|(path, source, _)| path.starts_with(&ours) && source.contains("보석")),
        "{:?}",
        ko_ja.0
    );
    assert!(
        ko_ja.1.3 > ko_ja_before.1.3,
        "{:?} vs {:?}",
        ko_ja.1,
        ko_ja_before.1
    );
    // From English, the instance still reads as it was before applying.
    assert_eq!(
        (scanned(&f, "ko_kr").await, scanned(&f, "ja_jp").await),
        english
    );
    // Exports and publications follow the same rule.
    assert!(f.wb.lend_originals(&korean).unwrap().is_none());
    let english_job = f.wb.open_job("one").unwrap();
    assert!(f.wb.lend_originals(&english_job).unwrap().is_some());
}
