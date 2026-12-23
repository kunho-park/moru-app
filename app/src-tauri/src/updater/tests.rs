use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use url::Url;

use super::*;
use crate::jobs::lock::JobLock;
use crate::{Environment, FolderPurpose, Shell, ToolPickKind};

struct NoShell;

impl Shell for NoShell {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!()
    }
    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!()
    }
    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        unreachable!()
    }
    fn open_browser(&self, _: &Url) -> Result<(), String> {
        unreachable!()
    }
}

fn workbench(root: &Path) -> Workbench {
    Workbench::new(
        root.join("data"),
        Environment::Native {
            example: root.join("example"),
        },
        Arc::new(NoShell),
    )
    .unwrap()
}

fn run() -> Option<(Uuid, JobControl)> {
    Some((Uuid::new_v4(), JobControl::new()))
}

#[test]
fn people_waiting_never_block_a_restart() {
    assert_eq!(blocker([], false, false), None);
    assert_eq!(
        blocker([("$chat:0f", false), ("$account", false)], false, false),
        None
    );
}

#[test]
fn work_blocks_with_its_most_specific_name() {
    assert_eq!(
        blocker([("job-a", false), ("$account", false)], false, false),
        Some(Blocker::Working)
    );
    assert_eq!(
        blocker([("tool-cache:/x", false)], false, false),
        Some(Blocker::Working)
    );
    assert_eq!(
        blocker([("job-a", false), ("job-b", true)], false, false),
        Some(Blocker::Translating)
    );
    // An upload at the end of a run is named, not the run.
    assert_eq!(
        blocker([("job-b", true)], true, false),
        Some(Blocker::Publishing)
    );
    assert_eq!(
        blocker([("job-a", false)], false, true),
        Some(Blocker::Applying)
    );
}

#[test]
fn a_restart_waits_for_runs_publications_and_applies() {
    let temp = tempfile::tempdir().unwrap();
    let wb = workbench(temp.path());
    assert_eq!(wb.restart_blocker(), None);

    let translating = wb.lease("translating", run()).unwrap();
    assert_eq!(wb.restart_blocker(), Some(Blocker::Translating));
    assert!(matches!(
        wb.begin_restart(),
        Err(NotNow::Busy(Blocker::Translating))
    ));
    // A refused restart leaves the gate open.
    drop(wb.lease("export", None).unwrap());
    drop(translating);

    let publishing = wb.lease("published", None).unwrap();
    let upload = wb.busy(Activity::Publishing);
    assert!(matches!(
        wb.begin_restart(),
        Err(NotNow::Busy(Blocker::Publishing))
    ));
    drop(upload);
    assert_eq!(wb.restart_blocker(), Some(Blocker::Working));
    drop(publishing);

    let applying = wb.lease("applied", None).unwrap();
    let apply = wb.busy(Activity::Applying);
    assert_eq!(wb.restart_blocker(), Some(Blocker::Applying));
    drop((apply, applying));

    let chat = wb.lease("$chat:0f", None).unwrap();
    assert_eq!(wb.restart_blocker(), None);
    let restart = wb.begin_restart().unwrap();
    drop((restart, chat));
}

#[test]
fn nothing_starts_once_a_restart_begins() {
    let temp = tempfile::tempdir().unwrap();
    let wb = workbench(temp.path());
    let restart = wb.begin_restart().unwrap();
    for (key, control) in [("job", run()), ("export", None), ("$chat:0f", None)] {
        let refused = wb.lease(key, control).err().unwrap();
        assert!(refused.contains("restarting"), "{refused}");
    }
    assert!(wb.0.operations.lock().unwrap().is_empty());
    // Installing failed: work may start again.
    drop(restart);
    drop(wb.lease("job", run()).unwrap());
}

#[test]
fn a_second_install_leaves_the_gate_closed() {
    let temp = tempfile::tempdir().unwrap();
    let wb = workbench(temp.path());
    let first = wb.begin_restart().unwrap();
    assert!(matches!(wb.begin_restart(), Err(NotNow::Installing)));
    // The refused try has no guard to drop: the first install still holds it.
    assert!(wb.lease("job", None).is_err());
    drop(first);
    drop(wb.lease("job", None).unwrap());
}

/// File locks conflict between handles even in one process, so a lock taken
/// outside the workbench's leases stands in for another app on the same data.
#[test]
fn a_restart_waits_for_another_app_on_the_same_data() {
    let temp = tempfile::tempdir().unwrap();
    let wb = workbench(temp.path());
    let jobs = wb.jobs_dir();
    // A finished job's lock file guards nothing.
    drop(JobLock::try_take(&jobs, "finished").unwrap().unwrap());
    assert_eq!(wb.restart_blocker(), None);

    let working = JobLock::try_take(&jobs, "elsewhere").unwrap().unwrap();
    assert_eq!(wb.restart_blocker(), Some(Blocker::Working));
    assert!(matches!(
        wb.begin_restart(),
        Err(NotNow::Busy(Blocker::Working))
    ));
    drop(working);

    let applying = JobLock::try_take(&jobs, crate::apply::GATE)
        .unwrap()
        .unwrap();
    assert!(matches!(
        wb.begin_restart(),
        Err(NotNow::Busy(Blocker::Applying))
    ));
    drop(applying);

    drop(wb.begin_restart().unwrap());
}

/// `--config` merges like JSON Merge Patch, as the Tauri CLI does.
fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(base), Value::Object(patch)) => {
            for (key, value) in patch {
                if value.is_null() {
                    base.remove(key);
                } else {
                    merge(base.entry(key).or_insert(Value::Null), value);
                }
            }
        }
        (base, patch) => *base = patch.clone(),
    }
}

fn config(files: &[&str]) -> Value {
    let mut config = json!({});
    for file in files {
        merge(&mut config, &serde_json::from_str(file).unwrap());
    }
    config
}

fn plugins(config: &Value) -> HashMap<String, Value> {
    serde_json::from_value(config.get("plugins").cloned().unwrap_or(json!({}))).unwrap()
}

const BASE: &str = include_str!("../../tauri.conf.json");
const PREVIEW: &str = include_str!("../../tauri.preview.conf.json");
const RELEASE: &str = include_str!("../../tauri.release.conf.json");

#[test]
fn only_a_release_with_a_key_updates_itself() {
    assert!(!updates_configured(&plugins(&config(&[BASE]))));
    assert!(!updates_configured(&plugins(&config(&[BASE, PREVIEW]))));
    assert_eq!(
        config(&[BASE, PREVIEW])["identifier"],
        crate::PREVIEW_APP_ID
    );
    // As committed the key is empty: the release workflow writes it.
    assert!(!updates_configured(&plugins(&config(&[BASE, RELEASE]))));

    let mut release = config(&[BASE, RELEASE]);
    release["plugins"]["updater"]["pubkey"] = json!("dW50cnVzdGVkIGNvbW1lbnQ=");
    assert!(updates_configured(&plugins(&release)));
    // Tauri fills in the installed version, so a beta is also offered betas.
    assert_eq!(
        release["plugins"]["updater"]["endpoints"],
        json!(["https://moru.gg/api/app/latest.json?current={{current_version}}"])
    );
    // 1.4.0 is `moru`, gg.moru.desktop and moru.exe. A name, id and process of
    // our own keep either installer from taking the other's shortcuts or
    // closing the other app.
    assert_eq!(release["identifier"], crate::APP_ID);
    assert_eq!(release["productName"], "moru 2");
    assert_eq!(release["mainBinaryName"], "moru2");
    assert_eq!(release["bundle"]["createUpdaterArtifacts"], true);
    assert_eq!(release["build"]["features"], json!(["native"]));

    release["plugins"]["updater"]["endpoints"] = json!([]);
    assert!(!updates_configured(&plugins(&release)));
}
