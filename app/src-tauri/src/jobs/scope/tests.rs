use std::collections::BTreeSet;

use moru_translate::TextKind;

use super::*;
use crate::jobs::fixtures::{ModelServer, open, write_pack};

const LOCAL: &str = "ollama/fixture";

fn leaving_out(mods: &[&str]) -> Scope {
    Scope {
        mods: mods.iter().map(|id| (*id).to_owned()).collect(),
        ..Scope::default()
    }
}

fn lines(expected: &[&str]) -> BTreeSet<String> {
    expected.iter().map(|line| (*line).to_owned()).collect()
}

async fn scan(wb: &Workbench) -> ScanSummary {
    wb.scan_selected("en_us".into(), "ko_kr".into())
        .await
        .unwrap()
}

async fn preview(wb: &Workbench, scope: Scope) -> ScopePreview {
    wb.scope_preview("en_us".into(), "ko_kr".into(), scope)
        .await
        .unwrap()
}

async fn start(wb: &Workbench, scope: Option<Scope>) -> Result<JobResult, String> {
    wb.start_job("en_us".into(), "ko_kr".into(), false, None, scope, |_| {})
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_start_page_follows_the_settings_then_the_persons_choice_for_the_pack() {
    let temp = tempfile::tempdir().unwrap();
    write_pack(&temp.path().join("pack"));
    let server = ModelServer::start().await;
    let wb = open(temp.path(), &server, LOCAL, || true).await;

    // The settings leave out a tooltip mod this pack has, and nothing else.
    let first = scan(&wb).await;
    assert_eq!(first.scope, leaving_out(&["jade"]));
    assert_eq!((first.pending, first.existing), (4, 1));
    assert_eq!((first.left_out.files, first.left_out.lines), (1, 1));
    let jade = first
        .units
        .iter()
        .find(|unit| unit.ids == ["jade"])
        .unwrap();
    assert_eq!(jade.name.as_deref(), Some("Jade"));

    // The person puts it back and leaves the forest and the quests out.
    let choice = Scope {
        kinds: BTreeSet::from([TextKind::Quests]),
        ..leaving_out(&["Twilight Forest"])
    };
    let shown = preview(&wb, choice.clone()).await;
    assert_eq!(shown.scope.mods, leaving_out(&["twilightforest"]).mods);
    assert_eq!((shown.pending, shown.existing), (3, 0));
    assert_eq!((shown.left_out.files, shown.left_out.lines), (2, 2));

    let done = start(&wb, Some(choice.clone())).await.unwrap();
    assert_eq!(done.job.state, JobState::Completed);
    assert_eq!(
        server.take_lines(),
        lines(&["Turn the gear", "Place the shaft", "Show the tooltip"])
    );
    assert_eq!(done.stats.left_out_entries, 2);
    assert!((done.stats.coverage_percent - 60.0).abs() < 0.01);
    assert_eq!((done.job.left_out.files, done.job.left_out.lines), (2, 2));

    // The next scan of the pack starts from that choice, not the settings'.
    let next = scan(&wb).await;
    assert_eq!(Some(next.scope), done.job.scope);
    assert_eq!(next.pending, 3);

    // The page still shows the pack once a run took its scan's place.
    start(&wb, Some(choice)).await.unwrap();
    assert_eq!(preview(&wb, Scope::default()).await.pending, 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_without_a_choice_leaves_out_what_the_start_page_would() {
    let temp = tempfile::tempdir().unwrap();
    write_pack(&temp.path().join("pack"));
    let server = ModelServer::start().await;
    let wb = open(temp.path(), &server, LOCAL, || true).await;
    let done = start(&wb, None).await.unwrap();
    assert!(!server.take_lines().contains("Show the tooltip"));
    assert_eq!(done.job.scope, Some(leaving_out(&["jade"])));

    // An empty list in the settings leaves nothing out of another pack.
    let mut settings = wb.settings();
    settings.translation.skip_mods.clear();
    wb.save_settings(settings).await.unwrap();
    wb.delete_jobs(vec![done.job.id]).await.unwrap();
    assert_eq!(scan(&wb).await.scope, Scope::default());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_job_widened_after_a_restart_sends_only_what_was_added() {
    let temp = tempfile::tempdir().unwrap();
    write_pack(&temp.path().join("pack"));
    let server = ModelServer::start().await;
    let wb = open(temp.path(), &server, LOCAL, || true).await;
    let done = start(&wb, Some(leaving_out(&["create", "jade"])))
        .await
        .unwrap();
    assert_eq!(server.take_lines(), lines(&["Many Heads", "Punch a tree"]));
    let id = done.job.id;
    drop(wb);

    let wb = open(temp.path(), &server, LOCAL, || true).await;
    let shown = wb.job_scope(id.clone()).await.unwrap();
    assert_eq!(shown.scope, leaving_out(&["create", "jade"]));
    assert_eq!((shown.pending, shown.left_out.lines), (0, 3));
    assert_eq!(shown.units.len(), 4);

    let job = wb
        .set_job_scope(id.clone(), leaving_out(&["jade"]))
        .await
        .unwrap();
    assert_eq!(job.state, JobState::Paused);
    assert_eq!((job.left_out.files, job.left_out.lines), (1, 1));
    assert_eq!(wb.job_scope(id.clone()).await.unwrap().pending, 2);

    let done = wb.resume_job(id.clone(), false, |_| {}).await.unwrap();
    assert_eq!(done.job.state, JobState::Completed);
    assert_eq!(
        server.take_lines(),
        lines(&["Turn the gear", "Place the shaft"])
    );
    assert_eq!(done.stats.translated_entries, 4);

    // Narrowed, nothing is sent and the rows it leaves out are gone.
    wb.set_job_scope(id.clone(), leaving_out(&["create", "jade"]))
        .await
        .unwrap();
    let done = wb.resume_job(id.clone(), false, |_| {}).await.unwrap();
    assert!(server.take_lines().is_empty());
    assert_eq!(done.stats.translated_entries, 2);
    let rows = wb.review_rows(id, ReviewFilter::All).await.unwrap();
    assert!(rows.iter().all(|row| !row.id.file.contains("create")));
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_everything_out_starts_nothing() {
    let temp = tempfile::tempdir().unwrap();
    write_pack(&temp.path().join("pack"));
    let server = ModelServer::start().await;
    let wb = open(temp.path(), &server, LOCAL, || true).await;
    let everything = Scope {
        files: BTreeSet::from(["mods/twilightforest-1.0.jar!/".to_owned()]),
        kinds: BTreeSet::from([TextKind::Quests, TextKind::Language]),
        ..Scope::default()
    };
    let error = start(&wb, Some(everything.clone())).await.err().unwrap();
    assert!(error.contains("left out"), "{error}");
    assert_eq!(server.requests(), 0);

    let done = start(&wb, Some(Scope::default())).await.unwrap();
    let error = wb
        .set_job_scope(done.job.id.clone(), everything)
        .await
        .err()
        .unwrap();
    assert!(error.contains("left out"), "{error}");
    let job = &wb.workspace_state().await.unwrap().jobs[0];
    assert_eq!(job.scope, Some(Scope::default()));
}
