use std::net::Ipv4Addr;
use std::time::Duration;

use reqwest::Url;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, timeout, timeout_at};

use crate::{
    CancellationToken, DesktopToken, Operation, Profile, WebClient, WebError, io_failure, protocol,
    run,
};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_HEADER_BYTES: usize = 8 * 1024;

const SUCCESS_PAGE: &str = concat!(
    "<!doctype html><html lang=ko><meta charset=utf-8><title>모루</title>",
    "<script>history.replaceState(null,\"\",\"/complete\");</script>",
    "<h1>로그인했어요</h1><p>모루 앱으로 돌아가세요. 이 창은 닫아도 돼요.</p></html>",
);
// The only allowed script is the constant above. It removes the token query
// from the browser's current history entry, with no external fetches.
const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; base-uri 'none'; frame-ancestors 'none'; script-src 'sha256-LFrl9zwha0QKvm9SkkbQI1OQWI0jnNNUhaHDRmu2g8c='";

/// A bound, one-shot listener. Open [`Self::url`] in the user's browser and
/// immediately await [`Self::wait`]. Dropping either closes the listener.
pub struct DesktopLogin {
    client: WebClient,
    listener: TcpListener,
    url: Url,
    host: String,
    deadline: Instant,
}

pub struct DesktopAccount {
    pub token: DesktopToken,
    /// Read from the service using the received token, not the callback's
    /// display-name query parameter.
    pub profile: Profile,
}

impl WebClient {
    /// Binds IPv4 loopback on an ephemeral port, as required by the web login
    /// contract. This does not open the browser or persist any credential.
    pub async fn start_login(&self) -> Result<DesktopLogin, WebError> {
        let error = |err| io_failure(Operation::DesktopLogin, &err);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(error)?;
        let address = listener.local_addr().map_err(error)?;
        if address.port() < 1024 {
            return Err(protocol(
                Operation::DesktopLogin,
                "unexpected privileged callback port",
            ));
        }
        let mut url = self.endpoint("/auth/desktop-login");
        url.query_pairs_mut()
            .append_pair("port", &address.port().to_string());
        Ok(DesktopLogin {
            client: self.clone().with_token(None),
            listener,
            url,
            host: address.to_string(),
            deadline: Instant::now() + LOGIN_TIMEOUT,
        })
    }
}

impl DesktopLogin {
    pub fn url(&self) -> &Url {
        &self.url
    }

    pub async fn wait(self, cancel: &CancellationToken) -> Result<DesktopAccount, WebError> {
        let deadline = self.deadline;
        self.wait_until(deadline, cancel).await
    }

    /// Optionally shorten the wait; the listener never waits more than five
    /// minutes from start, even if the caller delays opening the browser.
    pub async fn wait_for(
        self,
        duration: Duration,
        cancel: &CancellationToken,
    ) -> Result<DesktopAccount, WebError> {
        let deadline = self
            .deadline
            .min(Instant::now() + duration.min(LOGIN_TIMEOUT));
        self.wait_until(deadline, cancel).await
    }

    async fn wait_until(
        self,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<DesktopAccount, WebError> {
        run(cancel, async {
            timeout_at(deadline, self.receive())
                .await
                .map_err(|_| WebError::Timeout(Operation::DesktopLogin))?
        })
        .await
    }

    async fn receive(self) -> Result<DesktopAccount, WebError> {
        loop {
            let (mut stream, peer) = self
                .listener
                .accept()
                .await
                .map_err(|err| io_failure(Operation::DesktopLogin, &err))?;
            if !peer.ip().is_loopback() {
                continue;
            }
            let result = timeout(CONNECTION_TIMEOUT, read_callback(&mut stream, &self.host)).await;
            let token = match result {
                Ok(Ok(token)) => token,
                Ok(Err(status)) => {
                    respond(&mut stream, status, "").await;
                    continue;
                }
                Err(_) => continue,
            };
            // v8 only carries an ephemeral port (no state parameter); at
            // least establish that the bearer belongs to this moru service.
            // Ignore callbacks with invalid tokens instead of ending login.
            match self.client.read_profile(Some(&token)).await {
                Ok(profile) => {
                    respond(&mut stream, "200 OK", SUCCESS_PAGE).await;
                    return Ok(DesktopAccount { token, profile });
                }
                Err(WebError::Http {
                    status: 401 | 403 | 404,
                    ..
                }) => {
                    respond(&mut stream, "403 Forbidden", "").await;
                }
                Err(err) => {
                    respond(&mut stream, "503 Service Unavailable", "").await;
                    return Err(err);
                }
            }
        }
    }
}

async fn read_callback(stream: &mut TcpStream, host: &str) -> Result<DesktopToken, &'static str> {
    let mut bytes = [0; MAX_HEADER_BYTES];
    let mut used = 0;
    loop {
        if used == bytes.len() {
            return Err("431 Request Header Fields Too Large");
        }
        let read = stream
            .read(&mut bytes[used..])
            .await
            .map_err(|_| "400 Bad Request")?;
        if read == 0 {
            return Err("400 Bad Request");
        }
        used += read;
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut request = httparse::Request::new(&mut headers);
        match request
            .parse(&bytes[..used])
            .map_err(|_| "400 Bad Request")?
        {
            httparse::Status::Partial => continue,
            httparse::Status::Complete(_) => {}
        }
        let hosts = request
            .headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case("host"));
        let mut hosts = hosts.map(|header| header.value);
        if hosts.next() != Some(host.as_bytes()) || hosts.next().is_some() {
            return Err("400 Bad Request");
        }
        if request.method != Some("GET") {
            return Err("405 Method Not Allowed");
        }
        if request.headers.iter().any(|header| {
            (header.name.eq_ignore_ascii_case("sec-fetch-mode") && header.value != b"navigate")
                || (header.name.eq_ignore_ascii_case("sec-fetch-dest")
                    && header.value != b"document")
        }) {
            return Err("403 Forbidden");
        }
        let target = request.path.unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != "/callback" {
            return Err("404 Not Found");
        }
        let mut tokens = form_urlencoded::parse(query.as_bytes())
            .filter_map(|(key, value)| (key == "token").then_some(value));
        let value = tokens.next().ok_or("400 Bad Request")?;
        if tokens.next().is_some() {
            return Err("400 Bad Request");
        }
        return DesktopToken::new(&value).map_err(|_| "400 Bad Request");
    }
}

async fn respond(stream: &mut TcpStream, status: &str, page: &str) {
    // All fields and the rendered page are constants. Never echo the URL,
    // token, or name, and do not persist the page in a browser cache.
    let headers = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: {CONTENT_SECURITY_POLICY}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        page.len(),
    );
    let _ = timeout(CONNECTION_TIMEOUT, async {
        stream.write_all(headers.as_bytes()).await?;
        stream.write_all(page.as_bytes()).await?;
        stream.shutdown().await
    })
    .await;
}
