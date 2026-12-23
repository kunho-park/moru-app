//! A pack with several mods and a loopback model server that echoes lines
//! until it is told otherwise, for tests of whole runs.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use moru_core::archive::{NewMember, write_zip};
use moru_translate::prompt::{self, Asked};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use super::privacy_tests::FixtureShell;
use super::*;
use crate::{Environment, Publication};

impl Workbench {
    /// Share `id` the way its last step does, with the receipt for an answer.
    pub(crate) async fn publish_job(&self, id: String) -> Result<Publication, String> {
        let mut lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        let publication = self.publish_now(&job, &mut lease).await?;
        self.step_done(&job, FinishStep::Share)?;
        Ok(publication)
    }
}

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
#[derive(Clone)]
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
    /// The last patch that went up, and the maps' translations as they were
    /// registered, each with its own.
    patch: Mutex<Vec<u8>>,
    maps: Mutex<Vec<(Value, Vec<u8>)>>,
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

    /// The translations of maps it has, each with its patch.
    pub(crate) fn maps(&self) -> Vec<(Value, Vec<u8>)> {
        lock(&self.state.maps).clone()
    }
}

async fn serve_site(mut stream: TcpStream, state: Arc<SiteState>, origin: Url) -> Option<()> {
    let (first, body) = read_request(&mut stream).await?;
    let refusal = lock(&state.refusal).clone();
    if let Some(Refusal { status, body }) = refusal {
        return respond(&mut stream, status, "application/json", body).await;
    }
    let asked = first.split(' ').nth(1)?;
    let path = asked.split('?').next()?;
    let (status, reply) = match (first.split(' ').next()?, path) {
        ("POST", "/api/upload-url") => {
            let asked: Value = serde_json::from_slice(&body).ok()?;
            let uploads: Vec<Value> = asked["files"]
                .as_array()?
                .iter()
                .map(|file| {
                    let kind = file["kind"].as_str().unwrap_or_default();
                    let name = match kind {
                        "moru_lock" => "moru.lock".to_owned(),
                        "map_patch" => "map_patch.moru-map".to_owned(),
                        _ => format!("{kind}.zip"),
                    };
                    let key = format!("translations/11111111-1111-4111-8111-111111111111/{name}");
                    json!({"kind": kind, "url": format!("{origin}files/{key}"), "object_key": key})
                })
                .collect();
            (200, json!({ "uploads": uploads }))
        }
        ("PUT", path) if path.starts_with("/files/") => {
            if path.ends_with(".moru-map") {
                *lock(&state.patch) = body;
            }
            (200, Value::Null)
        }
        ("POST", "/api/maps") => {
            let map: Value = serde_json::from_slice(&body).ok()?;
            let mut maps = lock(&state.maps);
            let patch = lock(&state.patch).clone();
            let same = |(own, _): &(Value, Vec<u8>)| own["fingerprint"] == map["fingerprint"];
            let at = maps.iter().position(same).unwrap_or(maps.len());
            maps.truncate(at);
            maps.push((map, patch));
            (201, map_listing(&origin, at))
        }
        ("GET", "/api/maps/lookup") => {
            let maps = lock(&state.maps);
            let found = maps.iter().enumerate().map(|(at, (map, _))| {
                let mut listing = map_listing(&origin, at);
                let print = map["fingerprint"].as_str().unwrap();
                let matched = if asked.contains(print) {
                    "fingerprint"
                } else {
                    "name"
                };
                for (key, value) in [
                    ("match", json!(matched)),
                    ("map_name", map["map_name"].clone()),
                    ("fingerprint", map["fingerprint"].clone()),
                    ("source_lang", map["source_lang"].clone()),
                    ("target_lang", map["target_lang"].clone()),
                    ("rows", map["rows"].clone()),
                    ("download_count", json!(7)),
                ] {
                    listing[key] = value;
                }
                listing
            });
            (200, json!({ "candidates": found.collect::<Vec<_>>() }))
        }
        ("GET", path) if path.starts_with("/api/maps/") => {
            let at = path.strip_prefix("/api/maps/map-")?.split('/').next()?;
            let moved = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: {origin}files/{at}.moru-map\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return stream.write_all(moved.as_bytes()).await.ok();
        }
        ("GET", path) if path.ends_with(".moru-map") => {
            let at = path.strip_prefix("/files/")?.strip_suffix(".moru-map")?;
            let patch = lock(&state.maps).get(at.parse::<usize>().ok()?)?.1.clone();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                patch.len()
            );
            stream.write_all(head.as_bytes()).await.ok()?;
            return stream.write_all(&patch).await.ok();
        }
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

fn map_listing(origin: &Url, at: usize) -> Value {
    json!({
        "translation_id": format!("map-{at}"),
        "map_slug": format!("map-{at}"),
        "url": format!("{origin}ko/map/map-{at}"),
    })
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
    let models = match first.split(' ').nth(1)? {
        "/api/tags" => Some(json!({"models": [{"name": "fixture"}]})),
        "/v1/models" => Some(json!({"data": [{"id": "fixture"}]})),
        _ => None,
    };
    if let Some(models) = models {
        return respond(&mut stream, 200, "application/json", &models.to_string()).await;
    }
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
    let rows = prompt::asked(request["messages"][1]["content"].as_str()?);
    let mut content = reply_to(&request, |row| {
        // A line asked again has what was wrong with it.
        if row.now.is_none() {
            lock(&state.lines).push(row.text.clone());
        }
        format!("번역 {}", row.text)
    });
    if content.starts_with("{\"names\"") || content.starts_with("{\"rows\"") {
        content = reviewed(&state, &rows);
    }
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

/// What a model makes of a call: `text` for every row it has to translate. Its
/// reviewers find nothing wrong, and it decides nothing about names.
pub(crate) fn reply_to(request: &Value, mut text: impl FnMut(&Asked) -> String) -> String {
    let user = request["messages"][1]["content"].as_str().unwrap();
    let rows = prompt::asked(user);
    let wanted = user.lines().last().unwrap_or_default();
    if wanted.starts_with("Translate ") || wanted.starts_with("These rows are translated") {
        let rows: Vec<(String, String)> =
            rows.iter().map(|row| (row.id.clone(), text(row))).collect();
        prompt::answer(rows)
    } else if wanted.starts_with("Correct what has to be corrected") {
        json!({"rows": {}, "names": []}).to_string()
    } else {
        // What a brief says, and no name decided.
        json!({"about": "A pack for tests."}).to_string()
    }
}

fn reviewed(state: &ServerState, rows: &[Asked]) -> String {
    let corrects = *lock(&state.corrects);
    let mut lines = Map::new();
    for row in rows {
        if let Some((_, text)) = corrects.filter(|(wrong, _)| *wrong == row.text) {
            let line = json!({"kind": "style", "text": text, "why": "말투"});
            lines.insert(row.id.clone(), line);
        }
        lock(&state.reviewed).push(row.text.clone());
    }
    json!({"rows": lines, "names": []}).to_string()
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
