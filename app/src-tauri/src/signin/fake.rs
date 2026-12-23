//! A loopback stand-in for OpenAI's servers and the browser that visits them.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use time::OffsetDateTime;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use crate::lock;

/// One request as it arrived.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    /// Where the server is, as the request names it.
    pub(crate) origin: String,
    pub(crate) path: String,
    pub(crate) bearer: Option<String>,
    pub(crate) body: String,
}

impl Seen {
    pub(crate) fn form(&self) -> HashMap<String, String> {
        pairs(self.body.as_bytes())
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

fn pairs(query: &[u8]) -> HashMap<String, String> {
    url::form_urlencoded::parse(query).into_owned().collect()
}

pub(crate) struct Reply {
    status: u16,
    kind: &'static str,
    body: String,
    served: Option<u64>,
    delay: Duration,
}

impl Reply {
    pub(crate) fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            kind: "application/json",
            body: body.to_string(),
            served: None,
            delay: Duration::ZERO,
        }
    }

    /// A model's answer.
    pub(crate) fn events(events: &[Value]) -> Self {
        let body = events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect();
        Self {
            kind: "text/event-stream",
            body,
            ..Self::json(200, Value::Null)
        }
    }

    /// Dated by a server whose clock reads `at` (Unix seconds).
    pub(crate) fn served(mut self, at: u64) -> Self {
        self.served = Some(at);
        self
    }

    pub(crate) fn late(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    fn text(&self) -> String {
        let date = self.served.map_or_else(String::new, |at| {
            let at = OffsetDateTime::from_unix_timestamp(at.cast_signed()).unwrap();
            let (day, month) = (at.weekday().to_string(), at.month().to_string());
            format!(
                "Date: {}, {:02} {} {} {:02}:{:02}:{:02} GMT\r\n",
                &day[..3],
                at.day(),
                &month[..3],
                at.year(),
                at.hour(),
                at.minute(),
                at.second()
            )
        });
        format!(
            "HTTP/1.1 {} Fake\r\nContent-Type: {}\r\nContent-Length: {}\r\n{date}Connection: close\r\n\r\n{}",
            self.status,
            self.kind,
            self.body.len(),
            self.body
        )
    }
}

pub(crate) struct Fake {
    pub(crate) origin: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Fake {
    /// `respond` answers a request by its path.
    pub(crate) async fn start(respond: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::<Mutex<Vec<Seen>>>::default();
        let log = Arc::clone(&seen);
        let respond = Arc::new(respond);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (log, respond) = (Arc::clone(&log), Arc::clone(&respond));
                tokio::spawn(async move {
                    let request = read(&mut socket).await;
                    lock(&log).push(request.clone());
                    let reply = respond(&request);
                    tokio::time::sleep(reply.delay).await;
                    // Whoever asked may be gone.
                    let _ = socket.write_all(reply.text().as_bytes()).await;
                });
            }
        });
        Self { origin, seen }
    }

    /// What came to `path`, oldest first.
    pub(crate) fn seen(&self, path: &str) -> Vec<Seen> {
        lock(&self.seen)
            .iter()
            .filter(|request| request.path == path)
            .cloned()
            .collect()
    }
}

async fn read(socket: &mut TcpStream) -> Seen {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    let target = line.split(' ').nth(1).unwrap_or_default();
    let mut seen = Seen {
        origin: String::new(),
        path: target.split('?').next().unwrap_or_default().to_owned(),
        bearer: None,
        body: String::new(),
    };
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap();
        } else if name.eq_ignore_ascii_case("host") {
            seen.origin = format!("http://{}", value.trim());
        } else if name.eq_ignore_ascii_case("authorization") {
            seen.bearer = value.trim().strip_prefix("Bearer ").map(str::to_owned);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.unwrap();
    seen.body = String::from_utf8(body).unwrap();
    seen
}

/// What the sign-in page's address asks for.
pub(crate) fn query(page: &Url) -> HashMap<String, String> {
    pairs(page.query().unwrap_or_default().as_bytes())
}

/// The browser going back to moru from the sign-in page with `answer`, once
/// the person is done there.
pub(crate) fn come_back(page: &Url, answer: &str) {
    let asked = query(page);
    let back = format!(
        "{}?state={}&{answer}",
        asked["redirect_uri"], asked["state"]
    );
    tokio::spawn(async move {
        let browser = reqwest::Client::builder().no_proxy().build().unwrap();
        let _ = browser.get(back).send().await;
    });
}
