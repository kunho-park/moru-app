//! Reading a published pack's `moru.lock` from a local stand-in for moru.gg
//! and its object storage.

use std::time::Duration;

use moru_web_client::{CancellationToken, DesktopToken, Operation, WebClient, WebError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const LOCK: &str =
    r#"{"lockfileVersion":1,"moru":"0.1.8","source":"en_us","target":"ko_kr","files":{}}"#;

struct Server(TcpListener);

impl Server {
    async fn bind() -> Self {
        Self(
            TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap(),
        )
    }

    fn origin(&self) -> String {
        format!("http://{}", self.0.local_addr().unwrap())
    }

    /// The next request's head, lowercased header names, and its socket.
    async fn request(&self) -> (String, String, TcpStream) {
        timeout(Duration::from_secs(3), async {
            let (mut socket, _) = self.0.accept().await.unwrap();
            let mut bytes = Vec::new();
            while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                assert_ne!(socket.read_buf(&mut bytes).await.unwrap(), 0);
            }
            let head = String::from_utf8(bytes).unwrap();
            let line = head.lines().next().unwrap().to_owned();
            (line, head.to_ascii_lowercase(), socket)
        })
        .await
        .expect("no request arrived")
    }

    async fn assert_idle(&self) {
        assert!(
            timeout(Duration::from_millis(150), self.0.accept())
                .await
                .is_err(),
            "unexpected request"
        );
    }
}

async fn reply(mut socket: TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    socket.write_all(head.as_bytes()).await.unwrap();
    socket.write_all(body).await.unwrap();
    socket.shutdown().await.unwrap();
}

fn signed_in(server: &Server) -> WebClient {
    WebClient::new(
        &server.origin(),
        "0.1.8",
        Some(DesktopToken::new("fixture-moru-web-token").unwrap()),
    )
    .unwrap()
}

#[tokio::test]
async fn the_lock_follows_the_redirect_and_sends_nothing_of_ours() {
    let site = Server::bind().await;
    let storage = Server::bind().await;
    let client = signed_in(&site);
    let cancel = CancellationToken::new();
    let read = tokio::spawn(async move { client.pack_lock("pack_42-a", &cancel).await });

    let (line, head, socket) = site.request().await;
    assert_eq!(line, "GET /api/packs/pack_42-a/lock HTTP/1.1");
    assert!(!head.contains("authorization:"), "{head}");
    assert!(!head.contains("x-moru-client:"), "{head}");
    let object = format!(
        "{}/fake-r2/translations/abc/moru.lock?X-Amz-Signature=fixture",
        storage.origin()
    );
    reply(
        socket,
        "307 Temporary Redirect",
        &[("Location", &object)],
        b"",
    )
    .await;

    let (line, head, socket) = storage.request().await;
    assert_eq!(
        line,
        "GET /fake-r2/translations/abc/moru.lock?X-Amz-Signature=fixture HTTP/1.1"
    );
    assert!(!head.contains("authorization:"), "{head}");
    assert!(!head.contains("x-moru-client:"), "{head}");
    reply(socket, "200 OK", &[], LOCK.as_bytes()).await;

    assert_eq!(read.await.unwrap().unwrap().as_deref(), Some(LOCK));
    site.assert_idle().await;
}

#[tokio::test]
async fn a_pack_without_a_lock_has_none() {
    let site = Server::bind().await;
    let client = signed_in(&site);
    let cancel = CancellationToken::new();
    let read = tokio::spawn(async move { client.pack_lock("old-pack", &cancel).await });
    let (_, _, socket) = site.request().await;
    reply(
        socket,
        "404 Not Found",
        &[],
        br#"{"error":"no moru.lock for this pack"}"#,
    )
    .await;
    assert_eq!(read.await.unwrap().unwrap(), None);
}

#[tokio::test]
async fn a_redirect_off_the_local_network_or_an_error_is_refused() {
    let site = Server::bind().await;
    let client = signed_in(&site);
    let cancel = CancellationToken::new();
    let remote = client.clone();
    let token = cancel.clone();
    let read = tokio::spawn(async move { remote.pack_lock("pack", &token).await });
    let (_, _, socket) = site.request().await;
    reply(
        socket,
        "307 Temporary Redirect",
        &[("Location", "https://storage.example/moru.lock")],
        b"",
    )
    .await;
    assert!(matches!(
        read.await.unwrap(),
        Err(WebError::Protocol {
            operation: Operation::ReadLock,
            ..
        })
    ));

    let remote = client.clone();
    let token = cancel.clone();
    let read = tokio::spawn(async move { remote.pack_lock("pack", &token).await });
    let (_, _, socket) = site.request().await;
    reply(socket, "500 Internal Server Error", &[], b"{}").await;
    assert!(matches!(
        read.await.unwrap(),
        Err(WebError::Http {
            operation: Operation::ReadLock,
            status: 500,
            ..
        })
    ));

    for id in ["", "../me", "pack id", &"x".repeat(65)] {
        assert_eq!(
            client.pack_lock(id, &cancel).await,
            Err(WebError::InvalidInput("invalid pack id"))
        );
    }
    site.assert_idle().await;
}
