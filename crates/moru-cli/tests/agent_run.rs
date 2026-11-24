//! `moru agent run` plays a script through the agent loop: a rate-limited
//! primary hands over to its fallback, tools run, and the session file can
//! be resumed by the next run.

use std::fs;
use std::process::Command;

use serde_json::{Value, json};

#[test]
fn a_scripted_run_falls_back_runs_tools_and_resumes_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script.json");
    let session = dir.path().join("session.jsonl");
    fs::write(
        &script,
        json!({
            "prompt": "Echo hi, then note it.",
            "model": { "provider": "primary", "id": "p1", "contextWindow": 100_000 },
            "turns": [{ "error": { "status": 429, "message": "Rate limit exceeded" } }],
            "fallbacks": [{
                "model": {
                    "provider": "backup", "id": "b1", "contextWindow": 100_000,
                    "cost": { "input": 1.0, "output": 2.0 }
                },
                "turns": [
                    {
                        "toolCalls": [
                            { "name": "echo", "arguments": { "text": "hi" } },
                            { "name": "note", "arguments": { "text": "hi" } }
                        ],
                        "usage": { "input": 900, "output": 40 }
                    },
                    { "text": "Echoed and noted.", "usage": { "input": 1000, "output": 12 } }
                ]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_moru"))
            .args(["agent", "run", "--script"])
            .arg(&script)
            .arg("--session")
            .arg(&session)
            .output()
            .unwrap()
    };

    let first = run();
    let stderr = String::from_utf8_lossy(&first.stderr);
    assert!(first.status.success(), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&first.stdout),
        "Echoed and noted.\n"
    );
    assert!(
        stderr.contains("[retry] primary/p1 → backup/b1"),
        "{stderr}"
    );
    assert!(stderr.contains("[tool] note done: 1 notes"), "{stderr}");
    assert!(
        stderr.contains("[cost] default: 3 calls, 1900 in + 0 cached, 52 out, $0.002004"),
        "{stderr}"
    );

    let lines: Vec<Value> = fs::read_to_string(&session)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let types: Vec<&str> = lines
        .iter()
        .map(|line| line["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "session",
            "message",
            "model_change",
            "message",
            "message",
            "message",
            "message"
        ]
    );

    // A second run resumes the file: its prompt follows the first run's turns.
    let second = run();
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let resumed = fs::read_to_string(&session).unwrap();
    assert_eq!(resumed.lines().count(), 13);
    let last: Value = serde_json::from_str(resumed.lines().last().unwrap()).unwrap();
    assert_eq!(last["message"]["content"][0]["text"], "Echoed and noted.");
}
