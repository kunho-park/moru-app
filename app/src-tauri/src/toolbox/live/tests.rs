use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moru_core::archive::{NewMember, write_zip};
use moru_translate::{JobDir, JobState};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use super::*;
use crate::{Environment, FolderPurpose, Shell, ToolPickKind};

struct TestShell;

impl Shell for TestShell {
    fn pick_folder(&self, _: FolderPurpose) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        Ok(true)
    }
    fn open_browser(&self, _: &Url) -> Result<(), String> {
        Err("Unexpected test browser call.".into())
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    data: PathBuf,
    pack: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let pack = root.join("fixture");
        fs::create_dir_all(pack.join("mods")).unwrap();
        Self {
            data: root.join("data"),
            pack,
            _temp: temp,
        }
    }

    fn workbench(&self, model_origin: Option<Url>) -> Workbench {
        Workbench::new(
            self.data.clone(),
            Environment::Portable {
                fixture: self.pack.clone(),
                model_origin,
                web_origin: Some(Url::parse("http://127.0.0.1:9").unwrap()),
            },
            Arc::new(TestShell),
        )
        .unwrap()
    }

    fn add_jar(&self, namespace: &str, item: &str) -> (PathBuf, Vec<u8>) {
        let path = self.pack.join("mods").join(format!("{namespace}.jar"));
        let lang = format!("assets/{namespace}/lang/en_us.json");
        let text = format!("{{\"item.{namespace}.tool\":\"{item}\"}}");
        let original = write_zip(&[NewMember {
            name: &lang,
            data: text.as_bytes(),
            deflate: false,
        }])
        .unwrap();
        fs::write(&path, &original).unwrap();
        (path, original)
    }
}

fn json_output(log: &Mutex<String>, event: &str) -> Value {
    log.lock()
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["event"] == event)
        .unwrap()
}

#[tokio::test]
async fn mock_job_pauses_and_resumes_in_the_selected_store_without_overwriting_files() {
    let fixture = Fixture::new();
    let (alpha, alpha_before) = fixture.add_jar("alpha", "Copper Wand");
    let (beta, beta_before) = fixture.add_jar("beta", "Sapphire Trident");
    let wb = fixture.workbench(None);
    let independent = fixture.data.join("independent");
    fs::create_dir(&independent).unwrap();
    let output = fixture.data.join("exports");
    fs::create_dir_all(output.join("resourcepack")).unwrap();
    let sentinel = output.join("resourcepack/keep.txt");
    fs::write(&sentinel, "untouched").unwrap();
    let script = independent.join("fixture-script.json");
    fs::write(&script, r#"{"then":"echo"}"#).unwrap();
    let values = json!({
        "modpack":fixture.pack, "source":"EN_US", "target":"ko_kr", "model":"mock/fixture",
        "data_dir":independent, "out":output, "mock":script, "minecraft_version":"1.21.1",
        "speech_level":"polite", "term_style":"transliterate", "max_concurrent":"1", "offline":true, "json":true,
    });
    let cancel = CancellationToken::new();
    let log = Mutex::new(String::new());
    let paused = run(
        &wb,
        "translate",
        values.as_object().unwrap(),
        None,
        cancel.clone(),
        &|stream, text| {
            if stream == ToolStream::Stdout {
                log.lock().unwrap().push_str(text);
                if text.contains("\"event\":\"entry_done\"") {
                    cancel.cancel();
                }
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(paused, CANCELLED);
    let pause = json_output(&log, "result");
    assert_eq!(pause["state"], "paused");
    assert_eq!(pause["pause"]["reason"], "user");
    assert!(pause["usage"]["calls"].as_u64().unwrap() > 0);
    assert!(pause["export"].is_null());
    let id = pause["job"].as_str().unwrap();
    assert!(!fixture.data.join("jobs").join(id).exists());
    let jobs = independent.join("jobs");
    let saved = JobDir::open(&jobs, id).unwrap();
    assert!(wb.is_mock(&saved));
    assert_eq!(saved.record.state, JobState::Paused);
    assert_eq!(saved.record.options.max_concurrent, 1);
    assert_eq!(
        saved.record.options.minecraft_version.as_deref(),
        Some("1.21.1")
    );

    let bad_script = independent.join("other-script.json");
    fs::write(&bad_script, r#"{"then":"fail"}"#).unwrap();
    for wrong in [Some(bad_script.as_path()), None] {
        let values =
            json!({"data_dir":independent,"modpack":fixture.pack,"resume":id,"mock":wrong});
        assert!(
            run(
                &wb,
                "translate",
                values.as_object().unwrap(),
                None,
                CancellationToken::new(),
                &|_, _| {}
            )
            .await
            .is_err()
        );
    }

    let values = json!({"data_dir":independent,"modpack":fixture.pack,"resume":id,"mock":script,"out":output,"no_tm":true,"json":true});
    let log = Mutex::new(String::new());
    let finished = run(
        &wb,
        "translate",
        values.as_object().unwrap(),
        None,
        CancellationToken::new(),
        &|stream, text| {
            if stream == ToolStream::Stdout {
                log.lock().unwrap().push_str(text);
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(finished, 0, "{}", log.lock().unwrap());
    let result = json_output(&log, "result");
    assert_eq!(result["job"], id);
    assert_eq!(result["model"], "mock/fixture");
    assert_eq!(result["state"], "completed");
    assert_eq!(result["stats"]["failed_entries"], 0);
    assert!(json_output(&log, "plan")["settled"].as_u64().unwrap() > 0);
    let lock = Path::new(result["export"]["lock"].as_str().unwrap());
    assert!(lock.starts_with(&output) && lock.is_file());
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "untouched");
    assert_eq!(fs::read(alpha).unwrap(), alpha_before);
    assert_eq!(fs::read(beta).unwrap(), beta_before);
    assert!(!independent.join("memory.sqlite3").exists());
    assert!(JobDir::open(&jobs, id).unwrap().record.options.no_tm);

    let values =
        json!({"data_dir":independent,"modpack_root":fixture.pack,"job":id,"name":"Fixture"});
    let refusal = run(
        &wb,
        "publish",
        values.as_object().unwrap(),
        None,
        CancellationToken::new(),
        &|_, _| {},
    )
    .await
    .unwrap_err();
    assert!(refusal.contains("스크립트"));
}

/// Read the one POST without keeping a listener alive beyond the fixture.
async fn read_request(socket: &mut TcpStream) -> (String, Value) {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    let (body, size) = loop {
        let length = socket.read(&mut chunk).await.unwrap();
        assert!(length != 0 && bytes.len() < 64 * 1024);
        bytes.extend_from_slice(&chunk[..length]);
        if let Some(offset) = bytes.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&bytes[..offset]).unwrap();
            let size = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            break (offset + 4, size);
        }
    };
    while bytes.len() < body + size {
        let length = socket.read(&mut chunk).await.unwrap();
        assert_ne!(length, 0);
        bytes.extend_from_slice(&chunk[..length]);
    }
    (
        std::str::from_utf8(&bytes[..body]).unwrap().to_owned(),
        serde_json::from_slice(&bytes[body..body + size]).unwrap(),
    )
}

async fn show_ollama(server: &TcpListener, values: Value) {
    let (mut socket, _) = server.accept().await.unwrap();
    let (headers, body) = read_request(&mut socket).await;
    assert!(headers.starts_with("POST /api/show "));
    assert!(!headers.to_ascii_lowercase().contains("authorization:"));
    assert_eq!(body, json!({"model": "fixture"}));
    let body = json!({"thinking": {"values": values}}).to_string();
    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
}

#[tokio::test]
async fn chat_streams_one_loopback_call_and_keeps_rate_limit_details() {
    let fixture = Fixture::new();
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
    let wb = fixture.workbench(Some(endpoint));
    let serve = tokio::spawn(async move {
        show_ollama(&server, json!(["low", "medium"])).await; // settings save
        for error in [false, true] {
            show_ollama(&server, json!(["low", "medium"])).await; // live connection
            let (mut socket, _) = server.accept().await.unwrap();
            let (headers, body) = read_request(&mut socket).await;
            assert!(headers.starts_with("POST /api/chat "));
            assert!(!headers.to_ascii_lowercase().contains("authorization:"));
            assert_eq!(body["model"], "fixture");
            assert_eq!(body["messages"][0]["content"], "fixture instructions");
            assert_eq!(body["messages"][1]["content"], "fixture prompt");
            assert_eq!(body["options"]["num_predict"], 72);
            assert_eq!(body["think"], if error { "medium" } else { "low" });
            let (status, retry, response) = if error {
                (
                    "429 Too Many Requests",
                    "Retry-After: 2\r\n",
                    r#"{"error":"Too many requests"}"#,
                )
            } else {
                (
                    "200 OK",
                    "",
                    concat!(
                        "{\"model\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":\"fixture \"},\"done\":false}\n",
                        "{\"model\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":\"answer\"},\"done\":false}\n",
                        "{\"model\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"done_reason\":\"stop\",\"prompt_eval_count\":7,\"eval_count\":2}\n",
                    ),
                )
            };
            let headers = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\n{retry}Connection: close\r\n\r\n",
                response.len()
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(response.as_bytes()).await.unwrap();
        }
        // After the server changes to a boolean-only control, a frozen choice
        // fails on metadata alone, without an inference call or model switch.
        show_ollama(&server, json!([false, true])).await;
    });
    let mut settings = wb.settings();
    settings
        .model_efforts
        .insert("ollama/fixture".into(), moru_llm::Effort::Low);
    let mut settings = wb.save_settings(settings).await.unwrap();
    settings.compact_short_batches = !settings.compact_short_batches;
    wb.save_settings(settings).await.unwrap(); // unrelated: no capability request
    for error in [false, true] {
        let mut args = json!({"provider":"ollama","model":"fixture","prompt":"fixture prompt","system":"fixture instructions","max_tokens":72});
        if error {
            args["reasoning"] = json!("medium");
        }
        let out = Mutex::new(String::new());
        let err = Mutex::new(String::new());
        let exit = tokio::time::timeout(
            Duration::from_secs(10),
            run(
                &wb,
                "llm chat",
                args.as_object().unwrap(),
                None,
                CancellationToken::new(),
                &|stream, text| {
                    match stream {
                        ToolStream::Stdout => &out,
                        ToolStream::Stderr => &err,
                    }
                    .lock()
                    .unwrap()
                    .push_str(text);
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        if error {
            let result = json_output(&err, "error");
            assert_eq!(exit, 1);
            assert_eq!(result["status"], 429);
            assert_eq!(result["retry_after_ms"], 2000);
        } else {
            let usage = json_output(&err, "usage");
            assert_eq!(exit, 0);
            assert_eq!(out.into_inner().unwrap(), "fixture answer\n");
            assert_eq!(usage["input"], 7);
            assert_eq!(usage["output"], 2);
            assert!(usage["cost_usd"].is_null());
        }
    }
    let facts = wb.resolve_model("ollama/fixture").unwrap();
    assert!(
        wb.connect_model_with_effort(facts, Some(moru_llm::Effort::Low))
            .await
            .is_err()
    );
    serve.await.unwrap();
}
