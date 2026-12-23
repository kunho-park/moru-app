use std::sync::{Arc, Mutex};

use moru_runtime::ExportKind;
use moru_translate::{JobControl, JobDir, JobOptions, JobRecord};

use super::*;
use crate::locations::DirectoryGrant;
use crate::{Environment, FolderPurpose, Shell, ToolPickKind, lock};

/// Gives one answer to every question and keeps what it was asked.
struct Prompts {
    answer: bool,
    asked: Mutex<Vec<(String, String)>>,
}

impl Shell for Prompts {
    fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
        lock(&self.asked).push((title.to_owned(), message.to_owned()));
        Ok(self.answer)
    }
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!()
    }
    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!()
    }
    fn open_browser(&self, _: &Url) -> Result<(), String> {
        unreachable!()
    }
    fn open_directory(&self, _: &Path) -> Result<(), String> {
        Ok(())
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    shell: Arc<Prompts>,
    wb: Workbench,
}

impl Fixture {
    /// The installed app's host, whose receipts point at moru.gg.
    fn new(answer: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("pack")).unwrap();
        let shell = prompts(answer);
        let wb = native(&root, shell.clone());
        Self {
            _temp: temp,
            root,
            shell,
            wb,
        }
    }

    fn job(&self, id: &str, state: JobState) -> JobDir {
        JobDir::create(&self.wb.jobs_dir(), record(id, &self.root, state)).unwrap()
    }

    async fn listed(&self) -> Vec<String> {
        let state = self.wb.workspace_state().await.unwrap();
        state.jobs.into_iter().map(|job| job.id).collect()
    }

    fn asked(&self) -> Vec<(String, String)> {
        lock(&self.shell.asked).clone()
    }

    /// Location notes of every job.
    fn notes(&self) -> usize {
        fs::read_dir(self.wb.0.data.join("locations")).map_or(0, Iterator::count)
    }
}

fn prompts(answer: bool) -> Arc<Prompts> {
    Arc::new(Prompts {
        answer,
        asked: Mutex::default(),
    })
}

fn native(root: &Path, shell: Arc<Prompts>) -> Workbench {
    Workbench::new(
        root.join("data"),
        Environment::Native {
            example: root.join("example"),
        },
        shell,
    )
    .unwrap()
}

fn record(id: &str, root: &Path, state: JobState) -> JobRecord {
    JobRecord {
        id: id.into(),
        modpack: root.join("pack").to_string_lossy().into_owned(),
        source: "en_us".into(),
        target: "ko_kr".into(),
        model: "ollama/translator".into(),
        options: JobOptions::default(),
        state,
        pause: None,
        usage: Default::default(),
        created_ms: 1,
        updated_ms: 2,
    }
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn refusals(deletion: &JobDeletion) -> Vec<(&str, Reason)> {
    let refused = deletion.refused.iter();
    refused
        .map(|item| (item.id.as_str(), item.reason))
        .collect()
}

#[tokio::test]
async fn paused_and_completed_jobs_go_with_their_notes_and_leave_the_list() {
    let f = Fixture::new(true);
    let paused = f.job("paused", JobState::Paused);
    let done = f.job("done", JobState::Completed);
    // The app closed during this run: it is listed, and counted, as paused.
    let interrupted = f.job("interrupted", JobState::Running);
    f.job("kept", JobState::Completed);
    for id in ["paused", "done", "kept"] {
        f.wb.rename_job(id.into(), format!("Pack {id}"))
            .await
            .unwrap();
    }
    fs::create_dir(done.dir.join("exports")).unwrap();
    fs::write(done.dir.join("exports/pack.zip"), b"zip").unwrap();
    fs::write(
        done.dir.join("publication.json"),
        r#"{"url":"https://moru.gg/ko/pack/abc","pack_id":"abc"}"#,
    )
    .unwrap();
    assert_eq!(f.notes(), 3);

    let deletion =
        f.wb.delete_jobs(ids(&["paused", "done", "interrupted", "paused"]))
            .await
            .unwrap();
    assert_eq!(deletion.deleted, ["paused", "done", "interrupted"]);
    assert!(deletion.refused.is_empty());
    let asked = f.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "작업 삭제");
    let message = &asked[0].1;
    assert!(
        message.starts_with("작업 3개를 지울까요?\n일시정지 2 · 완료 1\nmoru.gg에 올림 1\n용량 "),
        "{message}"
    );
    for job in [&paused, &done, &interrupted] {
        assert!(!job.dir.exists());
    }
    assert_eq!(f.notes(), 1);
    assert_eq!(f.listed().await, ["kept"]);
    // Nothing hidden is left behind: no folder on its way out and no lock of
    // a deleted job. The modpack is untouched.
    let mut left: Vec<String> = fs::read_dir(f.wb.jobs_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, [".locks", "kept"]);
    let locks = fs::read_dir(f.wb.jobs_dir().join(".locks")).unwrap();
    assert_eq!(locks.count(), 0);
    assert!(f.root.join("pack").is_dir());
}

#[tokio::test]
async fn running_and_busy_jobs_stay_while_the_rest_go() {
    let f = Fixture::new(true);
    let running = f.job("running", JobState::Running);
    let busy = f.job("busy", JobState::Completed);
    let paused = f.job("paused", JobState::Paused);
    // What a live run and an export hold.
    let _run =
        f.wb.lease("running", Some((Uuid::new_v4(), JobControl::new())))
            .unwrap();
    let _export = f.wb.lease("busy", None).unwrap();

    let deletion =
        f.wb.delete_jobs(ids(&["running", "busy", "paused"]))
            .await
            .unwrap();
    assert_eq!(deletion.deleted, ["paused"]);
    assert_eq!(
        refusals(&deletion),
        [("running", Reason::Running), ("busy", Reason::Busy)]
    );
    assert!(running.dir.join("job.json").is_file() && busy.dir.join("job.json").is_file());
    assert!(!paused.dir.exists());
    assert!(
        f.asked()[0]
            .1
            .starts_with("작업 1개를 지울까요?\n일시정지 1\n")
    );
    // Nothing left that may go: no question at all.
    let deletion = f.wb.delete_jobs(ids(&["running"])).await.unwrap();
    assert!(deletion.deleted.is_empty());
    assert_eq!(f.asked().len(), 1);
}

#[tokio::test]
async fn unsafe_and_missing_ids_are_refused_without_a_question() {
    let f = Fixture::new(true);
    let outside = f.wb.0.data.join("escape");
    fs::create_dir(&outside).unwrap();
    fs::write(f.wb.jobs_dir().join("file"), b"not a job").unwrap();

    let deletion =
        f.wb.delete_jobs(ids(&[
            "../escape",
            "",
            ".deleting-x",
            "a/b",
            "-x",
            "file",
            "gone",
        ]))
        .await
        .unwrap();
    assert!(deletion.deleted.is_empty());
    assert_eq!(
        refusals(&deletion),
        [
            ("../escape", Reason::Invalid),
            ("", Reason::Invalid),
            (".deleting-x", Reason::Invalid),
            ("a/b", Reason::Invalid),
            ("-x", Reason::Invalid),
            ("file", Reason::Invalid),
            ("gone", Reason::Missing),
        ]
    );
    assert!(f.asked().is_empty());
    assert!(outside.is_dir() && f.wb.jobs_dir().join("file").is_file());
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_job_folder_is_refused_without_following_it() {
    let f = Fixture::new(true);
    let elsewhere = f.root.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let target = JobDir::create(&elsewhere, record("linked", &f.root, JobState::Paused)).unwrap();
    let link = f.wb.jobs_dir().join("linked");
    std::os::unix::fs::symlink(&target.dir, &link).unwrap();

    let deletion = f.wb.delete_jobs(ids(&["linked"])).await.unwrap();
    assert_eq!(refusals(&deletion), [("linked", Reason::Invalid)]);
    assert!(f.asked().is_empty());
    assert!(target.dir.join("job.json").is_file());
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
}

#[tokio::test]
async fn an_export_saved_outside_the_job_stays() {
    let f = Fixture::new(true);
    let job = f.job("exported", JobState::Completed);
    let exports = f.root.join("exports");
    let folder = exports.join("Pack 한글패치");
    fs::create_dir_all(&folder).unwrap();
    let zip = folder.join("Pack 한글패치.zip");
    fs::write(&zip, b"zip").unwrap();
    f.wb.finish_export(
        &job,
        &DirectoryGrant::capture(&exports).unwrap(),
        vec![(ExportKind::ResourcePack, zip.clone())],
        true,
    )
    .unwrap();
    assert_eq!(f.notes(), 1);

    let deletion = f.wb.delete_jobs(ids(&["exported"])).await.unwrap();
    assert_eq!(deletion.deleted, ["exported"]);
    assert!(!job.dir.exists());
    assert_eq!(f.notes(), 0);
    assert_eq!(fs::read(&zip).unwrap(), b"zip");
}

#[tokio::test]
async fn folders_a_deletion_left_behind_go_at_the_next_start() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let jobs = root.join("data/jobs");
    let left = jobs.join(format!("{TOMBSTONE}old-0123"));
    fs::create_dir_all(left.join("exports")).unwrap();
    fs::write(left.join("exports/pack.zip"), b"zip").unwrap();
    fs::create_dir(jobs.join("kept")).unwrap();
    // The job locks beside the folders are never swept.
    fs::create_dir(jobs.join(".locks")).unwrap();
    fs::write(jobs.join(".locks/kept.lock"), b"").unwrap();
    #[cfg(unix)]
    {
        // A link under that name is never followed.
        fs::create_dir(root.join("outside")).unwrap();
        fs::write(root.join("outside/file"), b"kept").unwrap();
        let link = jobs.join(format!("{TOMBSTONE}link"));
        std::os::unix::fs::symlink(root.join("outside"), link).unwrap();
    }
    let shell = prompts(false);

    native(&root, shell.clone());
    assert!(!left.exists());
    assert!(jobs.join("kept").is_dir());
    assert!(jobs.join(".locks/kept.lock").is_file());
    #[cfg(unix)]
    assert!(root.join("outside/file").is_file());
    assert!(lock(&shell.asked).is_empty());
}

#[tokio::test]
async fn declining_the_question_deletes_nothing() {
    let f = Fixture::new(false);
    let paused = f.job("paused", JobState::Paused);
    let cancelled = f.job("cancelled", JobState::Cancelled);
    f.wb.rename_job("paused".into(), "Pack".into())
        .await
        .unwrap();

    let error =
        f.wb.delete_jobs(ids(&["paused", "cancelled"]))
            .await
            .unwrap_err();
    assert_eq!(error, "Cancelled by the user.");
    let asked = f.asked();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0]
            .1
            .starts_with("작업 2개를 지울까요?\n일시정지 1 · 중지 1\n용량 "),
        "{}",
        asked[0].1
    );
    assert!(paused.dir.join("job.json").is_file());
    assert!(cancelled.dir.join("job.json").is_file());
    assert_eq!(f.notes(), 1);
    assert_eq!(f.listed().await, ["cancelled", "paused"]);
    // The question let go of the jobs: other work may take them again, in
    // this app and in another on the same data.
    drop(f.wb.lease("paused", None).unwrap());
    let other = native(&f.root, prompts(false));
    drop(other.lease("cancelled", None).unwrap());
}

#[tokio::test]
async fn a_job_another_app_works_on_stays_until_that_app_lets_go() {
    let f = Fixture::new(true);
    let shared = f.job("shared", JobState::Running);
    // A second app on the same data, translating the job.
    let other = native(&f.root, prompts(true));
    let run = other
        .lease("shared", Some((Uuid::new_v4(), JobControl::new())))
        .unwrap();
    // A new run takes its lease first and locks the folder once it exists.
    let mut fresh = other
        .lease("fresh", Some((Uuid::new_v4(), JobControl::new())))
        .unwrap();
    let created = JobDir::create(
        &other.jobs_dir(),
        record("fresh", &f.root, JobState::Running),
    )
    .unwrap();
    assert!(fresh.hold(&other.jobs_dir(), false).is_ok());

    // Nothing here takes those jobs meanwhile, deletion included.
    assert!(f.wb.lease("shared", None).is_err());
    let deletion = f.wb.delete_jobs(ids(&["shared", "fresh"])).await.unwrap();
    assert!(deletion.deleted.is_empty());
    assert_eq!(
        refusals(&deletion),
        [("shared", Reason::Running), ("fresh", Reason::Running)]
    );
    assert!(f.asked().is_empty());
    assert!(created.dir.join("job.json").is_file());
    // The record stays as the app running it keeps it.
    let record = f.wb.open_job("shared").unwrap().record;
    assert_eq!(record.state, JobState::Running);

    drop((run, fresh));
    let deletion = f.wb.delete_jobs(ids(&["shared", "fresh"])).await.unwrap();
    assert_eq!(deletion.deleted, ["shared", "fresh"]);
    assert!(!shared.dir.exists() && !created.dir.exists());
}

#[tokio::test]
async fn a_job_whose_lock_cannot_be_opened_is_never_deleted() {
    let f = Fixture::new(true);
    let job = f.job("stuck", JobState::Paused);
    let locks = f.wb.jobs_dir().join(".locks");
    fs::create_dir_all(locks.join("stuck.lock")).unwrap();
    // Other work still goes, guarded by this app's lease alone.
    drop(f.wb.lease("stuck", None).unwrap());
    #[cfg(unix)]
    {
        // A lock that is a link is never followed.
        f.job("linked", JobState::Paused);
        fs::write(f.root.join("outside"), b"kept").unwrap();
        std::os::unix::fs::symlink(f.root.join("outside"), locks.join("linked.lock")).unwrap();
    }
    let wanted: &[&str] = if cfg!(unix) {
        &["stuck", "linked"]
    } else {
        &["stuck"]
    };

    let deletion = f.wb.delete_jobs(ids(wanted)).await.unwrap();
    assert!(deletion.deleted.is_empty());
    assert!(
        deletion
            .refused
            .iter()
            .all(|item| item.reason == Reason::Failed && item.detail.is_some())
    );
    assert_eq!(deletion.refused.len(), wanted.len());
    assert!(f.asked().is_empty());
    assert!(job.dir.join("job.json").is_file());
    #[cfg(unix)]
    assert_eq!(fs::read(f.root.join("outside")).unwrap(), b"kept");
}

/// Answers yes, after noting what `check` finds while the question is open.
#[derive(Default)]
struct Probe {
    check: Mutex<Option<Box<dyn Fn() -> bool + Send>>>,
    seen: Mutex<Vec<bool>>,
}

impl Shell for Probe {
    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        let seen = lock(&self.check).as_ref().is_some_and(|check| check());
        lock(&self.seen).push(seen);
        Ok(true)
    }
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!()
    }
    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!()
    }
    fn open_browser(&self, _: &Url) -> Result<(), String> {
        unreachable!()
    }
}

#[tokio::test]
async fn the_lock_beside_the_folder_is_held_until_the_job_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let probe = Arc::new(Probe::default());
    let wb = Workbench::new(
        root.join("data"),
        Environment::Native {
            example: root.join("example"),
        },
        probe.clone(),
    )
    .unwrap();
    let job = JobDir::create(&wb.jobs_dir(), record("held", &root, JobState::Paused)).unwrap();
    let lock_file = wb.jobs_dir().join(".locks/held.lock");
    // Outside the folder, so nothing open inside it stops the rename.
    assert!(!lock_file.starts_with(&job.dir));
    let other = native(&root, prompts(false));
    let held = lock_file.clone();
    *lock(&probe.check) = Some(Box::new(move || {
        // Another app on the same data cannot take the job meanwhile.
        held.is_file() && other.lease("held", None).is_err()
    }));

    let deletion = wb.delete_jobs(ids(&["held"])).await.unwrap();
    assert_eq!(deletion.deleted, ["held"]);
    assert_eq!(*lock(&probe.seen), [true]);
    assert!(!job.dir.exists());
    assert!(!lock_file.exists());
}

#[tokio::test]
async fn deleting_a_slow_job_counts_its_batches_and_goes_even_when_they_cannot_be_cancelled() {
    let f = Fixture::new(true);
    let job = f.job("slow", JobState::Paused);
    job.checkpoint.start(serde_json::json!({})).unwrap();
    let out = |id: &str| RemoteRecord {
        intent: format!("intent-{id}"),
        id: Some(id.into()),
        found: false,
        rejected: Vec::new(),
        provider: "ollama".into(),
        model: "ollama/translator".into(),
        custom_ids: vec!["a".into(), "b".into()],
        reserved_usd: 0.1,
        input_tokens: 0,
        submitted_ms: 1,
        after: None,
        listed_ms: None,
        namespaced: true,
    };
    for id in ["msgbatch_1", "msgbatch_2"] {
        job.checkpoint.record_remote(&out(id)).unwrap();
    }
    // A collected batch is not counted.
    job.checkpoint
        .record_remote_end(
            "intent-msgbatch_2",
            moru_translate::job::RemoteEnd::Collected,
            None,
        )
        .unwrap();
    job.checkpoint
        .record_remote(&RemoteRecord {
            id: None,
            ..out("pending")
        })
        .unwrap();

    let deletion = f.wb.delete_jobs(ids(&["slow"])).await.unwrap();
    let asked = f.asked();
    assert!(asked[0].1.contains("제출된 배치 1개 취소"));
    assert!(
        asked[0]
            .1
            .contains("제출 응답 없음 1건 · 내 배치로 확인되면 취소")
    );
    // A local route has no batch endpoint to cancel through: the job goes
    // anyway, and the result says what may still run.
    assert_eq!(deletion.deleted, ["slow"]);
    assert!(!job.dir.exists());
    let [left] = deletion.remote_left.as_slice() else {
        panic!("{:?}", deletion.remote_left);
    };
    assert_eq!((left.id.as_str(), left.batches), ("slow", 2));
    assert!(!left.detail.is_empty());
}

#[tokio::test]
async fn deleting_a_job_never_cancels_a_batch_it_has_not_verified() {
    let f = Fixture::new(true);
    let job = f.job("unverified", JobState::Paused);
    job.checkpoint.start(serde_json::json!({})).unwrap();
    // A lookup adopted it by its size and time; no result has shown whose
    // it is.
    job.checkpoint
        .record_remote(&RemoteRecord {
            intent: "a1".into(),
            id: None,
            found: false,
            rejected: Vec::new(),
            provider: "ollama".into(),
            model: "ollama/translator".into(),
            custom_ids: vec!["a".into()],
            reserved_usd: 0.1,
            input_tokens: 0,
            submitted_ms: 1,
            after: None,
            listed_ms: None,
            namespaced: true,
        })
        .unwrap();
    job.checkpoint
        .record_remote_found("a1", "msgbatch_theirs")
        .unwrap();

    let deletion = f.wb.delete_jobs(ids(&["unverified"])).await.unwrap();
    let asked = f.asked();
    assert!(asked[0].1.contains("주인 미확인 배치 1 · 취소 안 함"));
    assert!(!asked[0].1.contains("제출된 배치 1개 취소"));
    assert_eq!(deletion.deleted, ["unverified"]);
    let [left] = deletion.remote_left.as_slice() else {
        panic!("{:?}", deletion.remote_left);
    };
    // Never asked to cancel: not even the model was loaded, so no failure
    // is reported, only the batch left running.
    assert_eq!(
        (left.id.as_str(), left.batches, left.unverified),
        ("unverified", 0, 1)
    );
    assert!(left.detail.is_empty());
}
