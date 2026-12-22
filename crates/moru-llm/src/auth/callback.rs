//! The loopback server a browser login redirects to, ported from omp
//! `registry/oauth/callback-server.ts`.
//!
//! `localhost` resolves to both 127.0.0.1 and ::1 and browsers often try ::1
//! first, so a `localhost` callback listens on both; otherwise another
//! program on the IPv6 loopback could receive the authorization code. A
//! callback whose `state` is not this login's is answered with an error page
//! and otherwise ignored: any local process can make such a request, so it
//! must not end the login.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::AuthError;

const MAX_REQUEST_HEAD: usize = 16 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How many random ports to try before giving up on a callback.
const PORT_TRIES: usize = 8;

/// What the browser brought back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallbackResult {
    pub code: String,
    pub state: String,
}

/// A running callback listener. Dropping it stops the listener.
pub struct CallbackServer {
    port: u16,
    results: mpsc::UnboundedReceiver<Result<CallbackResult, AuthError>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for CallbackServer {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct Route {
    path: String,
    expected_state: String,
    results: mpsc::UnboundedSender<Result<CallbackResult, AuthError>>,
}

impl CallbackServer {
    /// Listens on `hostname:port` for `path`. A busy port is
    /// [`AuthError::PortInUse`] unless `allow_fallback`, which takes any free
    /// port instead (port 0 always does).
    pub async fn bind(
        hostname: &str,
        port: u16,
        path: &str,
        expected_state: &str,
        allow_fallback: bool,
    ) -> Result<CallbackServer, AuthError> {
        let (sender, results) = mpsc::unbounded_channel();
        let route = Arc::new(Route {
            path: path.to_owned(),
            expected_state: expected_state.to_owned(),
            results: sender,
        });
        let primary_ip: IpAddr = if hostname == "localhost" {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            hostname
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse()
                .map_err(|_| {
                    AuthError::Invalid(format!(
                        "callback host `{hostname}` is not a loopback address"
                    ))
                })?
        };
        let any_port = port == 0 || allow_fallback;
        let mut tries = 0;
        let listeners = loop {
            let asked = if tries == 0 { port } else { 0 };
            match listen(primary_ip, asked, hostname == "localhost").await {
                Ok(listeners) => break listeners,
                Err(error) if !taken(&error) => return Err(error.into()),
                Err(_) if any_port && tries < PORT_TRIES => tries += 1,
                Err(_) => return Err(AuthError::PortInUse { port }),
            }
        };
        let bound = listeners[0].local_addr()?.port();
        let tasks = listeners
            .into_iter()
            .map(|listener| tokio::spawn(serve(listener, route.clone())))
            .collect();
        Ok(CallbackServer {
            port: bound,
            results,
            tasks,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Waits for the browser, or for a pasted redirect URL / code on
    /// `manual`, whichever comes first.
    pub async fn wait(
        &mut self,
        expected_state: &str,
        manual: Option<&mut mpsc::UnboundedReceiver<String>>,
        timeout: Duration,
    ) -> Result<CallbackResult, AuthError> {
        wait_for_code(Some(&mut self.results), expected_state, manual, timeout).await
    }
}

/// Listens on `ip:port` and, for `both`, on the IPv6 loopback at the same
/// port: whoever else held that would get the code.
async fn listen(ip: IpAddr, port: u16, both: bool) -> io::Result<Vec<TcpListener>> {
    let primary = TcpListener::bind(SocketAddr::new(ip, port)).await?;
    let bound = primary.local_addr()?.port();
    let mut listeners = vec![primary];
    if both {
        match TcpListener::bind(SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), bound)).await {
            Ok(listener) => listeners.push(listener),
            Err(error) if taken(&error) => return Err(error),
            // No IPv6 loopback on this machine: the IPv4 listener serves alone.
            Err(_) => {}
        }
    }
    Ok(listeners)
}

/// Whether the port cannot be had: another program listens on it, or Windows
/// keeps it in a range reserved for Hyper-V and answers "access denied".
fn taken(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
    )
}

/// Waits for a callback result or a pasted code.
pub(crate) async fn wait_for_code(
    mut results: Option<&mut mpsc::UnboundedReceiver<Result<CallbackResult, AuthError>>>,
    expected_state: &str,
    mut manual: Option<&mut mpsc::UnboundedReceiver<String>>,
    timeout: Duration,
) -> Result<CallbackResult, AuthError> {
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            result = async {
                match results.as_deref_mut() {
                    Some(results) => results.recv().await,
                    None => std::future::pending().await,
                }
            } => match result {
                Some(result) => return result,
                None => results = None,
            },
            line = async {
                match manual.as_deref_mut() {
                    Some(manual) => manual.recv().await,
                    None => std::future::pending().await,
                }
            } => match line {
                Some(line) => {
                    let parsed = parse_callback_input(&line);
                    let Some(code) = parsed.code.filter(|code| !code.is_empty()) else {
                        continue;
                    };
                    match parsed.state {
                        Some(state) if !expected_state.is_empty() && state != expected_state => {
                            continue;
                        }
                        state => {
                            return Ok(CallbackResult {
                                code,
                                state: state.unwrap_or_default(),
                            });
                        }
                    }
                }
                None => manual = None,
            },
            () = &mut deadline => {
                return Err(AuthError::Timeout("waiting for the browser sign-in".into()));
            }
        }
    }
}

async fn serve(listener: TcpListener, route: Arc<Route>) {
    loop {
        let socket = match listener.accept().await {
            Ok((socket, _)) => socket,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let route = route.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(READ_TIMEOUT, answer(socket, &route)).await;
        });
    }
}

async fn answer(mut socket: TcpStream, route: &Route) -> io::Result<()> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 2048];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut buffer).await?;
        if read == 0 || head.len() + read > MAX_REQUEST_HEAD {
            return Ok(());
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let line = String::from_utf8_lossy(&head);
    let target = line
        .lines()
        .next()
        .and_then(|request_line| request_line.split_whitespace().nth(1))
        .unwrap_or("/");
    let (status, page) = route.handle(target);
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\nconnection: close\r\n\r\n{page}",
        page.len()
    );
    socket.write_all(response.as_bytes()).await?;
    socket.shutdown().await
}

impl Route {
    fn handle(&self, target: &str) -> (u16, String) {
        let Ok(url) = Url::parse(&format!("http://localhost{target}")) else {
            return (
                400,
                page(
                    false,
                    "요청을 읽지 못했어요.",
                    "The request could not be read.",
                ),
            );
        };
        if url.path() != self.path {
            return (
                404,
                page(false, "찾는 페이지가 없어요.", "There is no such page."),
            );
        }
        let query = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let state = query("state").unwrap_or_default();
        let state_ok = self.expected_state.is_empty() || state == self.expected_state;
        if let Some(error) = query("error").filter(|error| !error.is_empty()) {
            let description = query("error_description")
                .filter(|description| !description.is_empty())
                .unwrap_or(error);
            if state_ok {
                // The redirect carries this login's state, so the refusal is
                // genuine (the user said no): end the login now.
                let _ = self
                    .results
                    .send(Err(AuthError::Denied(description.clone())));
            }
            return (
                400,
                page(
                    false,
                    &format!("로그인이 거절됐어요: {description}"),
                    "Sign-in was refused. Close this window and return to moru.",
                ),
            );
        }
        let Some(code) = query("code").filter(|code| !code.is_empty()) else {
            return (
                400,
                page(false, "인증 코드가 없어요.", "The sign-in code is missing."),
            );
        };
        if !state_ok {
            return (
                400,
                page(
                    false,
                    "이 로그인에서 보낸 요청이 아니에요. moru에서 로그인을 다시 시작해 주세요.",
                    "This request is not from this sign-in. Start again from moru.",
                ),
            );
        }
        let _ = self.results.send(Ok(CallbackResult { code, state }));
        (
            200,
            page(
                true,
                "로그인이 끝났어요. 이 창을 닫고 moru로 돌아가세요.",
                "Signed in. Close this window and return to moru.",
            ),
        )
    }
}

/// The browser does not know which language moru speaks, so both are there.
fn page(ok: bool, message: &str, english: &str) -> String {
    let title = if ok {
        "moru 로그인 완료"
    } else {
        "moru 로그인 실패"
    };
    let message = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body style=\"font-family:system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1rem\">\
         <h1 style=\"font-size:1.25rem\">{title}</h1><p>{message}</p><p lang=\"en\">{english}</p></body></html>"
    )
}

/// A pasted redirect URL, query string or bare code (optionally `code#state`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedInput {
    pub code: Option<String>,
    pub state: Option<String>,
}

pub fn parse_callback_input(input: &str) -> ParsedInput {
    let value = input.trim();
    if value.is_empty() {
        return ParsedInput::default();
    }
    let from_pairs = |pairs: form_urlencoded::Parse<'_>| {
        let mut parsed = ParsedInput::default();
        for (key, value) in pairs {
            match key.as_ref() {
                "code" => parsed.code = Some(value.into_owned()),
                "state" => parsed.state = Some(value.into_owned()),
                _ => {}
            }
        }
        parsed
    };
    if let Ok(url) = Url::parse(value)
        && url.has_host()
    {
        return from_pairs(url.query_pairs());
    }
    if value.contains("code=") {
        let query = value.trim_start_matches(['?', '#']);
        return from_pairs(form_urlencoded::parse(query.as_bytes()));
    }
    match value.split_once('#') {
        Some((code, state)) => ParsedInput {
            code: Some(code.to_owned()),
            state: Some(state.to_owned()),
        },
        None => ParsedInput {
            code: Some(value.to_owned()),
            state: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_port_held_on_the_ipv6_loopback_is_not_shared() {
        // A machine without that loopback has nothing to share.
        let Ok(held) = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await else {
            return;
        };
        let port = held.local_addr().unwrap().port();
        let bind =
            |fallback| CallbackServer::bind("localhost", port, "/callback", "state", fallback);
        assert_ne!(bind(true).await.unwrap().port(), port);
        assert!(
            matches!(bind(false).await, Err(AuthError::PortInUse { port: busy }) if busy == port)
        );
    }

    #[test]
    fn pasted_input_forms() {
        let url = parse_callback_input("http://localhost:1455/auth/callback?code=abc&state=xyz");
        assert_eq!(url.code.as_deref(), Some("abc"));
        assert_eq!(url.state.as_deref(), Some("xyz"));
        let query = parse_callback_input("?code=abc&state=xyz");
        assert_eq!(query.code.as_deref(), Some("abc"));
        let fragment = parse_callback_input("abc#xyz");
        assert_eq!(fragment.state.as_deref(), Some("xyz"));
        let bare = parse_callback_input(" abc ");
        assert_eq!(bare.code.as_deref(), Some("abc"));
        assert_eq!(bare.state, None);
    }
}
