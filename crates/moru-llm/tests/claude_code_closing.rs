//! Closing moru ends every Claude Code it runs. In a file of its own: nothing
//! can run in the process afterwards.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use moru_llm::claude_code::{ClaudeCode, Pick, model, stop_all};
use moru_llm::{Message, Request, UserContent};
use nix::sys::signal::kill;
use nix::unistd::Pid;

fn ask(case: &str) -> Request {
    Request {
        messages: vec![Message::User(UserContent::Text(format!(
            "Compass [[{case}]]"
        )))],
        ..Request::default()
    }
}

/// The program's own number and that of what it started.
async fn hanging(dir: &Path) -> Vec<Pid> {
    for _ in 0..500 {
        let ids = std::fs::read_to_string(dir.join("hanging")).unwrap_or_default();
        if ids.ends_with('\n') {
            return ids
                .split_whitespace()
                .map(|id| Pid::from_raw(id.parse().unwrap()))
                .collect();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it never started");
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_ends_every_run_and_starts_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("claude");
    std::fs::write(&program, include_str!("../src/claude_code/fake.sh")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("version"), "2.1.353 (Claude Code)\n").unwrap();
    std::fs::write(
        dir.path().join("status.json"),
        r#"{ "loggedIn": true, "authMethod": "claude.ai", "subscriptionType": "pro" }"#,
    )
    .unwrap();
    let code = ClaudeCode::with_environment(
        dir.path().join("work"),
        Pick::Program(program),
        vec![("PATH".into(), std::env::var_os("PATH").unwrap())],
        None,
    );
    let account = code.status().await.account.unwrap();
    let client = code.client(model("haiku").unwrap(), account);
    let _stream = client.stream(&ask("hang"));
    let ids = hanging(dir.path()).await;
    assert_eq!(ids.len(), 2);

    let asked = Instant::now();
    tokio::task::spawn_blocking(stop_all).await.unwrap();
    assert!(asked.elapsed() < Duration::from_secs(2));
    // The one it started belongs to init now, which may take a moment.
    while ids.iter().any(|id| kill(*id, None).is_ok()) {
        assert!(
            asked.elapsed() < Duration::from_secs(5),
            "{ids:?} still run"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let late = client.complete(&ask("ok")).await;
    assert!(late.error_message.unwrap().contains("moru is closing"));
}
