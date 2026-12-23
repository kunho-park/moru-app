// Each test file uses its own part of this.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use moru_core::archive::{NewMember, write_zip};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

pub const FIRST: &str = "11111111-1111-4111-8111-111111111111";
pub const SECOND: &str = "22222222-2222-4222-8222-222222222222";
pub const TOKEN: &str = "fixture-moru-web-token";

pub struct Server(TcpListener);

impl Server {
    pub async fn bind() -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        Self(listener)
    }

    pub fn origin(&self) -> String {
        format!("http://{}", self.0.local_addr().unwrap())
    }

    pub async fn request(&self) -> Connection {
        timeout(Duration::from_secs(3), async {
            let (socket, _) = self.0.accept().await.unwrap();
            Connection::read(socket).await
        })
        .await
        .expect("mock request timed out")
    }

    pub async fn assert_idle(&self) {
        assert!(
            timeout(Duration::from_millis(150), self.0.accept())
                .await
                .is_err(),
            "unexpected extra request"
        );
    }
}

pub struct Connection {
    socket: TcpStream,
    pub method: String,
    pub target: String,
    headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Connection {
    async fn read(mut socket: TcpStream) -> Self {
        let mut bytes = Vec::new();
        let head = loop {
            assert_ne!(socket.read_buf(&mut bytes).await.unwrap(), 0);
            if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                break end + 4;
            }
        };
        let mut lines = str::from_utf8(&bytes[..head]).unwrap().split("\r\n");
        let mut first = lines.next().unwrap().split_whitespace();
        let method = first.next().unwrap().to_owned();
        let target = first.next().unwrap().to_owned();
        let headers: BTreeMap<_, _> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        let length = headers
            .get("content-length")
            .map_or(0, |value| value.parse().unwrap());
        while bytes.len() < head + length {
            assert_ne!(socket.read_buf(&mut bytes).await.unwrap(), 0);
        }
        let body = bytes.split_off(head);
        assert_eq!(body.len(), length);
        Self {
            socket,
            method,
            target,
            headers,
            body,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn content(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }

    pub async fn reply(self, status: &str, body: Value) {
        self.reply_raw(status, &[], &serde_json::to_vec(&body).unwrap())
            .await;
    }

    pub async fn reply_raw(mut self, status: &str, headers: &[(&str, &str)], body: &[u8]) {
        let mut head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            use std::fmt::Write;
            write!(&mut head, "{name}: {value}\r\n").unwrap();
        }
        head.push_str("\r\n");
        self.socket.write_all(head.as_bytes()).await.unwrap();
        self.socket.write_all(body).await.unwrap();
        self.socket.shutdown().await.unwrap();
    }

    pub async fn await_disconnect(mut self) {
        let mut byte = [0];
        let read = timeout(Duration::from_secs(3), self.socket.read(&mut byte))
            .await
            .unwrap();
        assert_eq!(read.unwrap_or(0), 0);
    }
}

pub fn make_zip(path: &Path, content: &[u8]) -> Vec<u8> {
    let zip = write_zip(&[NewMember {
        name: "assets/test/lang/ko_kr.json",
        data: content,
        deflate: false,
    }])
    .unwrap();
    std::fs::write(path, &zip).unwrap();
    zip
}

pub fn slot(object_origin: &str, prefix: &str, kind: &str, group: Option<&str>) -> Value {
    let file = match kind {
        "moru_lock" => "moru.lock".to_owned(),
        "map_patch" => "map_patch.moru-map".to_owned(),
        _ => format!("{kind}.zip"),
    };
    let object_key = format!("translations/{prefix}/{file}");
    let mut grant = json!({
        "kind": kind,
        "url": format!("{object_origin}/fake-r2/{object_key}?X-Amz-Signature=not-a-real-signature"),
        "object_key": object_key,
    });
    if let Some(group) = group {
        grant["group"] = json!(group);
    }
    grant
}

pub fn check_token(request: &Connection, token: &str) {
    assert!(
        request
            .header("authorization")
            .is_some_and(|header| header.strip_prefix("Bearer ") == Some(token))
    );
    assert!(request.header("x-moru-client").is_none());
}

pub fn check_anonymous(request: &Connection) {
    assert!(request.header("authorization").is_none());
    assert_eq!(request.header("x-moru-client"), Some("moru-engine/0.2.3"));
}

pub fn profile() -> Value {
    json!({
        "id": "fixture-user", "name": "Verified name", "bio": null, "avatar": null,
        "isAdmin": false, "contributionScore": 3, "discordDmOptIn": false,
    })
}
