//! One press and nothing after it: the app is killed in the middle of each
//! part of a job, started again and left alone. What it began has to end the
//! way it would have, without paying for a line twice.

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use moru_translate::model::user_fields;
use serde_json::{Map, Value, json};

/// The request the app is killed at: it never gets an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Translate,
    Review,
    Upload,
    /// moru.gg took the translation, and its answer is lost.
    Register,
}

#[derive(Default)]
struct World {
    /// Which request of a part goes unanswered.
    stall: Option<(Part, usize)>,
    stalled: bool,
    translated: Vec<String>,
    reviews: usize,
    registered: Vec<Value>,
}

/// The model and moru.gg, on one loopback address.
struct Stub {
    origin: String,
    world: Arc<(Mutex<World>, Condvar)>,
}

impl Stub {
    fn start() -> Self {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let world = Arc::new((Mutex::new(World::default()), Condvar::new()));
        let (shared, home) = (world.clone(), origin.clone());
        thread::spawn(move || {
            for stream in socket.incoming().flatten() {
                let (world, home) = (shared.clone(), home.clone());
                thread::spawn(move || serve(stream, &world, &home));
            }
        });
        Self { origin, world }
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.world.0.lock().unwrap()
    }

    /// Wait until the app hangs at the request `stall` names.
    fn wait_for_stall(&self) {
        let world = self.world();
        let (world, waited) = self
            .world
            .1
            .wait_timeout_while(world, Duration::from_secs(60), |world| !world.stalled)
            .unwrap();
        assert!(!waited.timed_out(), "never got to {:?}", world.stall);
    }
}

fn serve(mut stream: TcpStream, world: &(Mutex<World>, Condvar), origin: &str) -> Option<()> {
    let (method, path, body) = read_request(&stream)?;
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let messages = body["messages"].as_array();
    let system = said(messages.and_then(|all| all.first()));
    let user = said(messages.and_then(|all| all.last()));
    let part = match (method.as_str(), path.as_str()) {
        ("PUT", _) => Some(Part::Upload),
        ("POST", "/api/translations") => Some(Part::Register),
        _ if system.starts_with("You check a finished translation") => Some(Part::Review),
        _ if user.contains("[[ ## entries ## ]]") => Some(Part::Translate),
        _ => None,
    };
    let stalls = {
        let mut now = world.0.lock().unwrap();
        if part == Some(Part::Register) {
            now.registered.push(body.clone());
        }
        match &mut now.stall {
            Some((at, 0)) if Some(*at) == part => {
                now.stalled = true;
                now.stall = None;
                world.1.notify_all();
                true
            }
            Some((at, left)) if Some(*at) == part => {
                *left -= 1;
                false
            }
            _ => false,
        }
    };
    if stalls {
        // Longer than any test: the app is gone before this ends.
        thread::sleep(Duration::from_secs(600));
        return None;
    }
    let reply = match (method.as_str(), path.as_str()) {
        ("POST", "/api/chat") => {
            let content = answer(system, user, &mut world.0.lock().unwrap())?;
            let done = json!({"model": "fixture", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"});
            return respond(&mut stream, 200, &format!("{done}\n"));
        }
        ("POST", "/api/upload-url") => {
            let uploads: Vec<Value> = body["files"]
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
                    json!({"kind": kind, "url": format!("{origin}/files/{key}"), "object_key": key})
                })
                .collect();
            json!({ "uploads": uploads })
        }
        ("PUT", _) => Value::Null,
        ("POST", "/api/translations") => {
            let page =
                json!({"pack_id": "fixture-pack", "url": format!("{origin}/ko/pack/fixture-pack")});
            return respond(&mut stream, 201, &page.to_string());
        }
        _ if path.contains("compatible") => json!({"candidates": []}),
        _ => return respond(&mut stream, 404, r#"{"error":"Not found"}"#),
    };
    respond(&mut stream, 200, &reply.to_string())
}

fn said(message: Option<&Value>) -> &str {
    message
        .and_then(|message| message["content"].as_str())
        .unwrap_or_default()
}

fn answer(system: &str, user: &str, world: &mut World) -> Option<String> {
    let reply = if system.starts_with("You check a finished translation") {
        world.reviews += 1;
        json!({"lines": [], "names": []})
    } else if let Some((_, entries)) = user.split_once("[[ ## entries ## ]]\n") {
        let entries: Map<String, Value> = serde_json::from_str(entries.lines().next()?).ok()?;
        let translations: Map<String, Value> = entries
            .into_iter()
            .map(|(key, source)| {
                let source = source.as_str().unwrap_or_default().to_owned();
                let translated = format!("번역 {source}");
                world.translated.push(source);
                (key, translated.into())
            })
            .collect();
        json!({ "translations": translations })
    } else if user.contains("[[ ## candidates ## ]]") {
        json!({"term_rules": []})
    } else if user.contains("[[ ## questions ## ]]") {
        json!({"answers": {}})
    } else {
        let source = user_fields(user).swap_remove("source")?;
        json!({ "fixed_translation": format!("번역 {source}") })
    };
    Some(reply.to_string())
}

fn read_request(stream: &TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut request = BufReader::new(stream);
    let mut line = String::new();
    request.read_line(&mut line).ok()?;
    let mut first = line.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?);
    let path = path.split('?').next()?.to_owned();
    let mut length = 0;
    loop {
        let mut header = String::new();
        if request.read_line(&mut header).ok()? == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    request.read_exact(&mut body).ok()?;
    Some((method, path, body))
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) -> Option<()> {
    let head = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all((head + body).as_bytes()).ok()
}

/// The app without its window. Dropping it kills it, as a crash would.
struct App {
    process: Child,
    input: ChildStdin,
    output: Receiver<Value>,
    asked: u64,
}

impl App {
    fn open(pack: &Path, data: &Path, stub: &Stub) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_moru-workbench-host"))
            .arg(pack)
            .arg("--keep")
            .arg(data)
            .args(["--model-origin", &stub.origin, "--web-origin", &stub.origin])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (send, output) = channel();
        let lines = BufReader::new(process.stdout.take().unwrap()).lines();
        thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                let _ = send.send(serde_json::from_str(&line).unwrap());
            }
        });
        let input = process.stdin.take().unwrap();
        Self {
            process,
            input,
            output,
            asked: 0,
        }
    }

    fn call(&mut self, command: &str, args: Value) -> Value {
        self.asked += 1;
        let request = json!({"request_id": self.asked, "command": command, "args": args});
        writeln!(self.input, "{request}").unwrap();
        loop {
            let reply = self
                .output
                .recv_timeout(Duration::from_secs(60))
                .expect(command);
            if reply["request_id"] != self.asked {
                continue;
            }
            if let Some(error) = reply.get("error") {
                panic!("{command}: {error}");
            }
            if let Some(result) = reply.get("result") {
                return result.clone();
            }
        }
    }

    /// The only job, once every step of it is through.
    fn finished(&mut self) -> Value {
        let started = Instant::now();
        loop {
            let job = self.call("workspace_state", json!({}))["jobs"][0].clone();
            let steps =
                ["files", "place", "share"].map(|step| job["after"][step]["state"] == "done");
            if job["now"]["state"] == "done" && steps == [true; 3] {
                return job;
            }
            assert!(
                started.elapsed() < Duration::from_secs(90),
                "stuck at {job:#}"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

const LINES: usize = 20 * 20;

fn write_pack(pack: &Path) {
    let kinds = [
        "Amber", "Ashen", "Birch", "Bronze", "Cobalt", "Copper", "Coral", "Crimson", "Dusky",
        "Ember", "Frost", "Gilded", "Hollow", "Ivory", "Jade", "Misty", "Onyx", "Rusty", "Silent",
        "Verdant",
    ];
    let things = [
        "anvil", "arrow", "banner", "barrel", "basket", "bellows", "bucket", "chisel", "compass",
        "crate", "furnace", "goblet", "hammer", "kettle", "lantern", "mirror", "pickaxe",
        "satchel", "shovel", "throne",
    ];
    let table: Map<String, Value> = kinds
        .iter()
        .flat_map(|kind| things.iter().map(move |thing| (kind, thing)))
        .map(|(kind, thing)| {
            (
                format!("trail.{kind}.{thing}"),
                format!("Carry the {kind} {thing} home").into(),
            )
        })
        .collect();
    let lang = pack.join("kubejs/assets/trail/lang");
    fs::create_dir_all(&lang).unwrap();
    fs::write(lang.join("en_us.json"), Value::Object(table).to_string()).unwrap();
    fs::write(
        pack.join("manifest.json"),
        r#"{"manifestType":"minecraftModpack","name":"Trail","version":"1.2","minecraft":{"version":"1.20.1"}}"#,
    )
    .unwrap();
    fs::write(
        pack.join("options.txt"),
        "version:3465\nresourcePacks:[\"vanilla\"]\nlang:en_us\n",
    )
    .unwrap();
    fs::create_dir_all(pack.join("logs")).unwrap();
    fs::write(pack.join("logs/latest.log"), "[main/INFO]: Stopping!\n").unwrap();
}

fn killed_at(part: Part, nth: usize) {
    let root = tempfile::tempdir().unwrap();
    let (pack, data) = (root.path().join("Trail"), root.path().join("app"));
    write_pack(&pack);
    let stub = Stub::start();
    stub.world().stall = Some((part, nth));

    let mut app = App::open(&pack, &data, &stub);
    let mut settings = app.call("workspace_state", json!({}))["settings"].clone();
    settings["translate_model"] = "ollama/fixture".into();
    app.call("save_settings", json!({ "settings": settings }));
    app.call("choose_folder", json!({}));
    let order = json!({"preset": "best", "apply": true, "share": true, "capUsd": null});
    let job = app.call(
        "start_job",
        json!({"source": "en_us", "target": "ko_kr", "order": order}),
    );
    stub.wait_for_stall();
    // What came back meanwhile is written down.
    thread::sleep(Duration::from_millis(400));
    drop(app);
    let before: BTreeSet<String> = std::mem::take(&mut stub.world().translated)
        .into_iter()
        .collect();

    // Opened again, and nobody touches it.
    let done = App::open(&pack, &data, &stub).finished();
    assert_eq!(done["id"], job["id"], "{part:?}: it is the same job");
    assert_eq!(done["state"], "completed", "{part:?}");
    assert_eq!(done["quality"]["rows"], LINES, "{part:?}");
    assert_eq!(
        done["quality"]["unread"], 0,
        "{part:?}: a reviewer read all of it"
    );
    assert_eq!(done["publication"]["pack_id"], "fixture-pack", "{part:?}");

    let world = stub.world();
    let again: BTreeSet<String> = world.translated.iter().cloned().collect();
    assert_eq!(
        again.len(),
        world.translated.len(),
        "{part:?}: a line was sent twice in one run"
    );
    assert!(
        before.is_disjoint(&again),
        "{part:?}: a line that was translated went out again"
    );
    assert_eq!(before.len() + again.len(), LINES, "{part:?}");
    // A lost answer cannot be told from a lost request: the site knows the second one by its files.
    let sent = if part == Part::Register { 2 } else { 1 };
    assert!(
        world.registered.len() <= sent,
        "{part:?}: shared {} times",
        world.registered.len()
    );

    let game = data.join("fixture/Trail");
    let options = fs::read_to_string(game.join("options.txt")).unwrap();
    assert!(options.contains("lang:ko_kr"), "{part:?}: {options}");
    let table = fs::read(game.join("kubejs/assets/trail/lang/ko_kr.json")).unwrap();
    let table: Map<String, Value> = serde_json::from_slice(&table).unwrap();
    assert_eq!(table.len(), LINES, "{part:?}");
    assert_eq!(
        table["trail.Amber.anvil"],
        "번역 Carry the Amber anvil home"
    );
}

#[test]
fn killed_while_it_translates() {
    killed_at(Part::Translate, 3);
}

#[test]
fn killed_while_it_reviews() {
    killed_at(Part::Review, 1);
}

#[test]
fn killed_while_it_uploads() {
    killed_at(Part::Upload, 0);
}

#[test]
fn killed_before_the_site_answers() {
    killed_at(Part::Register, 0);
}
