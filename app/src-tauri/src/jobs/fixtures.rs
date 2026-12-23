//! A pack with several mods and a loopback model server that echoes lines
//! until it is told otherwise, for tests of whole runs.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use moru_core::archive::{NewMember, write_zip};
use moru_translate::model::user_fields;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use super::privacy_tests::FixtureShell;
use super::*;
use crate::Environment;

/// How the server answers its next requests.
#[derive(Clone, Default)]
pub(crate) enum Answer {
    #[default]
    Echo,
    Refuse(Refusal),
    /// It takes the request and never answers.
    Silence,
    /// It closes the connection.
    HangUp,
}

#[derive(Clone)]
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) body: &'static str,
}

/// An OpenAI-compatible server: `custom/…` models are paid ones to the app,
/// at a price nobody knows; `ollama/…` ones are local.
pub(crate) struct ModelServer {
    pub(crate) origin: Url,
    state: Arc<ServerState>,
}

#[derive(Default)]
struct ServerState {
    answer: Mutex<Answer>,
    /// Source lines translated, in order.
    lines: Mutex<Vec<String>>,
    /// Source lines a reviewer was asked about, in order.
    reviewed: Mutex<Vec<String>>,
    /// What a reviewer makes of a source line; it leaves every other alone.
    corrects: Mutex<Option<(&'static str, &'static str)>>,
    requests: AtomicUsize,
}

impl ModelServer {
    pub(crate) async fn start() -> Self {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = Url::parse(&format!("http://{}", socket.local_addr().unwrap())).unwrap();
        let state = Arc::new(ServerState::default());
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = socket.accept().await {
                tokio::spawn(answer(stream, shared.clone()));
            }
        });
        Self { origin, state }
    }

    pub(crate) fn answers(&self, answer: Answer) {
        *lock(&self.state.answer) = answer;
    }

    /// The source lines it translated since the last call.
    pub(crate) fn take_lines(&self) -> BTreeSet<String> {
        std::mem::take(&mut *lock(&self.state.lines))
            .into_iter()
            .collect()
    }

    /// The source lines its reviewers read since the last call.
    pub(crate) fn take_reviewed(&self) -> BTreeSet<String> {
        std::mem::take(&mut *lock(&self.state.reviewed))
            .into_iter()
            .collect()
    }

    /// From now on its reviewers turn `source`'s translation into `text`.
    pub(crate) fn corrects(&self, source: &'static str, text: &'static str) {
        *lock(&self.state.corrects) = Some((source, text));
    }

    /// Requests it got, refused ones included.
    pub(crate) fn requests(&self) -> usize {
        self.state.requests.load(Ordering::SeqCst)
    }
}

/// moru.gg as an upload meets it. It keeps what was registered.
pub(crate) struct Site {
    pub(crate) origin: Url,
    state: Arc<SiteState>,
}

#[derive(Default)]
struct SiteState {
    /// What it answers everything with.
    refusal: Mutex<Option<Refusal>>,
    registered: Mutex<Vec<Value>>,
    /// The record of the one translation it offers for downloading.
    offered: Mutex<Option<Vec<u8>>>,
}

impl Site {
    pub(crate) async fn start() -> Self {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = Url::parse(&format!("http://{}", socket.local_addr().unwrap())).unwrap();
        let state = Arc::new(SiteState::default());
        let (shared, home) = (state.clone(), origin.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = socket.accept().await {
                tokio::spawn(serve_site(stream, shared.clone(), home.clone()));
            }
        });
        Self { origin, state }
    }

    pub(crate) fn refuses(&self, refusal: Option<Refusal>) {
        *lock(&self.state.refusal) = refusal;
    }

    /// It has a translation of the pack's very version, with this record.
    pub(crate) fn offers(&self, record: Vec<u8>) {
        *lock(&self.state.offered) = Some(record);
    }

    /// What was registered so far, in order.
    pub(crate) fn registered(&self) -> Vec<Value> {
        lock(&self.state.registered).clone()
    }
}

async fn serve_site(mut stream: TcpStream, state: Arc<SiteState>, origin: Url) -> Option<()> {
    let (first, body) = read_request(&mut stream).await?;
    let refusal = lock(&state.refusal).clone();
    if let Some(Refusal { status, body }) = refusal {
        return respond(&mut stream, status, "application/json", body).await;
    }
    let path = first.split(' ').nth(1)?.split('?').next()?;
    let (status, reply) = match (first.split(' ').next()?, path) {
        ("POST", "/api/upload-url") => {
            let asked: Value = serde_json::from_slice(&body).ok()?;
            let uploads: Vec<Value> = asked["files"]
                .as_array()?
                .iter()
                .map(|file| {
                    let kind = file["kind"].as_str().unwrap_or_default();
                    let name = if kind == "moru_lock" {
                        "moru.lock".to_owned()
                    } else {
                        format!("{kind}.zip")
                    };
                    let key = format!("translations/11111111-1111-4111-8111-111111111111/{name}");
                    json!({"kind": kind, "url": format!("{origin}files/{key}"), "object_key": key})
                })
                .collect();
            (200, json!({ "uploads": uploads }))
        }
        ("PUT", path) if path.starts_with("/files/") => (200, Value::Null),
        ("GET", "/api/packs/fixture-pack/lock") => {
            let moved = format!(
                "HTTP/1.1 302 Found\r\nLocation: {origin}files/moru.lock\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return stream.write_all(moved.as_bytes()).await.ok();
        }
        ("GET", "/files/moru.lock") => {
            let record = lock(&state.offered).clone()?;
            let record = String::from_utf8(record).ok()?;
            return respond(&mut stream, 200, "text/plain", &record).await;
        }
        ("GET", path) if path.contains("compatible") => {
            let found = lock(&state.offered).is_some().then(|| {
                json!({"pack_id": "fixture-pack", "modpack_version": "1.2", "has_lock": true,
                    "url": format!("{origin}ko/pack/fixture-pack"),
                    "download_url": format!("{origin}api/packs/fixture-pack/download")})
            });
            (
                200,
                json!({ "candidates": found.into_iter().collect::<Vec<_>>() }),
            )
        }
        ("POST", "/api/translations") => {
            lock(&state.registered).push(serde_json::from_slice(&body).ok()?);
            let url = format!("{origin}ko/pack/fixture-pack");
            (201, json!({"pack_id": "fixture-pack", "url": url}))
        }
        _ => (404, json!({"error": "Not found"})),
    };
    respond(&mut stream, status, "application/json", &reply.to_string()).await
}

/// A request's first line and its body.
async fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut request = BufReader::new(stream);
    let mut first = String::new();
    request.read_line(&mut first).await.ok()?;
    let mut length = 0;
    loop {
        let mut header = String::new();
        if request.read_line(&mut header).await.ok()? == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    request.read_exact(&mut body).await.ok()?;
    Some((first, body))
}

async fn answer(mut stream: TcpStream, state: Arc<ServerState>) -> Option<()> {
    let (first, body) = read_request(&mut stream).await?;
    let ollama = first.starts_with("POST /api/chat ");
    if !ollama && !first.starts_with("POST /v1/chat/completions ") {
        return respond(&mut stream, 404, "application/json", "{}").await;
    }
    state.requests.fetch_add(1, Ordering::SeqCst);
    let mode = lock(&state.answer).clone();
    match mode {
        Answer::Echo => {}
        Answer::Refuse(Refusal { status, body }) => {
            return respond(&mut stream, status, "application/json", body).await;
        }
        Answer::Silence => std::future::pending().await,
        Answer::HangUp => return None,
    }
    let request: Value = serde_json::from_slice(&body).ok()?;
    let messages = request["messages"].as_array()?;
    let system = messages.first()?["content"].as_str()?;
    let user = messages.last()?["content"].as_str()?;
    let content = if system.starts_with("You check a finished translation") {
        reviewed(&state, user)
    } else if system.starts_with("You translate single lines") {
        let lines =
            asked(user).map(|(id, source)| json!({"id": id, "text": format!("번역 {source}")}));
        json!({ "lines": lines.collect::<Vec<_>>() })
    } else if user.contains("[[ ## candidates ## ]]") {
        json!({"term_rules": []})
    } else if user.contains("[[ ## questions ## ]]") {
        json!({"answers": {}})
    } else if let Some((_, entries)) = user.split_once("[[ ## entries ## ]]\n") {
        let entries: Map<String, Value> = serde_json::from_str(entries.lines().next()?).ok()?;
        let translations: Map<String, Value> = entries
            .into_iter()
            .map(|(key, source)| {
                let source = source.as_str().unwrap_or_default().to_owned();
                let translated = format!("번역 {source}");
                lock(&state.lines).push(source);
                (key, translated.into())
            })
            .collect();
        json!({ "translations": translations })
    } else {
        // A line asked again alone, with what was wrong.
        let source = user_fields(user).swap_remove("source")?;
        json!({ "fixed_translation": format!("번역 {source}") })
    }
    .to_string();
    if ollama {
        let reply = json!({"model": "fixture", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"});
        return respond(
            &mut stream,
            200,
            "application/x-ndjson",
            &format!("{reply}\n"),
        )
        .await;
    }
    let chunk = |choice: Value| {
        format!(
            "data: {}\n\n",
            json!({"id": "1", "object": "chat.completion.chunk", "model": "fixture", "choices": [choice]})
        )
    };
    let reply = [
        chunk(json!({"index": 0, "delta": {"role": "assistant", "content": content}, "finish_reason": null})),
        chunk(json!({"index": 0, "delta": {}, "finish_reason": "stop"})),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    respond(&mut stream, 200, "text/event-stream", &reply).await
}

/// The lines a review call wants an answer for: their number and source.
fn asked(user: &str) -> impl Iterator<Item = (u64, String)> {
    user.lines().filter_map(|line| {
        let line: Vec<Value> = serde_json::from_str(line).ok()?;
        Some((line.first()?.as_u64()?, line.get(1)?.as_str()?.to_owned()))
    })
}

fn reviewed(state: &ServerState, user: &str) -> Value {
    let corrects = *lock(&state.corrects);
    let lines: Vec<Value> = asked(user)
        .filter_map(|(id, source)| {
            let (_, text) = corrects.filter(|(wrong, _)| *wrong == source).unzip();
            lock(&state.reviewed).push(source);
            text.map(|text| json!({"id": id, "kind": "style", "text": text, "why": "말투"}))
        })
        .collect();
    json!({"lines": lines, "names": []})
}

async fn respond(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &str,
) -> Option<()> {
    let response = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.ok()
}

pub(crate) fn jar(path: &Path, members: &[(&str, &str)]) {
    let members: Vec<NewMember<'_>> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data: data.as_bytes(),
            deflate: false,
        })
        .collect();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, write_zip(&members).unwrap()).unwrap();
}

/// A mod jar declaring `id`, its language table `source` and, when it ships
/// one, its translation.
pub(crate) fn mod_jar(pack: &Path, id: &str, name: &str, source: &str, translated: Option<&str>) {
    let metadata = format!("[[mods]]\nmodId=\"{id}\"\ndisplayName=\"{name}\"\n");
    let (en, ko) = (
        format!("assets/{id}/lang/en_us.json"),
        format!("assets/{id}/lang/ko_kr.json"),
    );
    let mut members = vec![
        ("META-INF/mods.toml", metadata.as_str()),
        (en.as_str(), source),
    ];
    if let Some(translated) = translated {
        members.push((&ko, translated));
    }
    jar(&pack.join(format!("mods/{id}-1.0.jar")), &members);
}

/// Three mods, one of them half translated, and a quest chapter: six lines,
/// five of them for a model.
pub(crate) fn write_pack(pack: &Path) {
    mod_jar(
        pack,
        "twilightforest",
        "The Twilight Forest",
        r#"{"boss.naga":"Forest Snake","boss.hydra":"Many Heads"}"#,
        Some(r#"{"boss.naga":"숲뱀"}"#),
    );
    mod_jar(
        pack,
        "create",
        "Create",
        r#"{"gui.create.gear":"Turn the gear","gui.create.shaft":"Place the shaft"}"#,
        None,
    );
    mod_jar(
        pack,
        "jade",
        "Jade",
        r#"{"gui.jade.tip":"Show the tooltip"}"#,
        None,
    );
    let quests = pack.join("config/ftbquests/quests/chapters");
    fs::create_dir_all(&quests).unwrap();
    fs::write(quests.join("one.snbt"), "{\n\ttitle: \"Punch a tree\"\n}\n").unwrap();
}

/// Notifications: title and body.
pub(crate) type Told = Arc<Mutex<Vec<(String, String)>>>;

/// The workbench on `root`'s data, `pack` chosen and `model` translating.
/// Nothing it does asks a native question.
pub(crate) async fn open(root: &Path, server: &ModelServer, model: &str) -> Workbench {
    open_told(root, server, model, Told::default(), None).await
}

/// [`open`], with what a person who looks elsewhere is told in `told`, and
/// moru.gg at `site`.
pub(crate) async fn open_told(
    root: &Path,
    server: &ModelServer,
    model: &str,
    told: Told,
    site: Option<&Site>,
) -> Workbench {
    let pack = root.canonicalize().unwrap().join("pack");
    let wb = Workbench::new(
        root.join("data"),
        Environment::Portable {
            fixture: pack.clone(),
            model_origin: Some(server.origin.clone()),
            web_origin: site.map(|site| site.origin.clone()),
        },
        Arc::new(FixtureShell { folder: pack, told }),
    )
    .unwrap();
    // These runs are about something else: their pair counts as just synced.
    super::preparation::community::mark_synced(&wb, &LangPair::new("en_us", "ko_kr"));
    wb.choose_folder().await.unwrap().unwrap();
    wb.set_custom_server(server.origin.join("v1").unwrap().to_string(), None)
        .await
        .unwrap();
    let mut settings = wb.settings();
    settings.translate_model = model.into();
    wb.save_settings(settings).await.unwrap();
    wb
}

/// What a start of the paid `custom/…` model comes with: nobody knows its
/// price, and the person saw that.
pub(crate) fn unpriced() -> Order {
    Order {
        price: SeenPrice {
            cap_usd: None,
            unpriced: true,
        },
        ..Order::default()
    }
}

/// Start the chosen pack and see its run through.
pub(crate) async fn run(wb: &Workbench, order: Order) -> Job {
    let job = wb
        .start_job("en_us".into(), "ko_kr".into(), order)
        .await
        .unwrap();
    assert!(wb.run_due(now_ms()).await, "the run was next");
    now(wb, &job.id)
}

/// Go on with a job and see that run through.
pub(crate) async fn go_on(wb: &Workbench, id: &str, order: Order) -> Job {
    wb.resume_job(id.into(), order).await.unwrap();
    assert!(wb.run_due(now_ms()).await, "the run was next");
    now(wb, id)
}

pub(crate) fn now(wb: &Workbench, id: &str) -> Job {
    wb.view(&wb.open_job(id).unwrap(), true).unwrap()
}

/// What the window hears about the jobs, as it gets it.
pub(crate) type Heard = Arc<Mutex<Vec<Value>>>;

pub(crate) fn listen(wb: &Workbench) -> Heard {
    react(wb, |_| {})
}

/// [`listen`], and do something about each message as it comes.
pub(crate) fn react(wb: &Workbench, act: impl Fn(&Value) + Send + Sync + 'static) -> Heard {
    let heard = Heard::default();
    let sink = heard.clone();
    wb.0.keeper.hear(move |event: JobsEvent<'_>| {
        let event = serde_json::to_value(event).unwrap();
        act(&event);
        lock(&sink).push(event);
    });
    heard
}

/// The kinds of messages heard since the last call, each run of one once.
pub(crate) fn events(heard: &Heard) -> Vec<String> {
    let mut events: Vec<String> = std::mem::take(&mut *lock(heard))
        .iter()
        .map(|event| event["event"].as_str().unwrap().to_owned())
        .collect();
    events.dedup();
    events
}

/// The last run's numbers, as the window heard them.
pub(crate) fn stats(heard: &Heard) -> Value {
    let heard = lock(heard);
    let done = heard.iter().rev().find(|event| event["event"] == "done");
    done.expect("the run ended")["result"]["stats"].clone()
}
