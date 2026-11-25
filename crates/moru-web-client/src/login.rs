use std::net::Ipv4Addr;
use std::time::Duration;

use reqwest::Url;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use crate::{
    CancellationToken, DesktopToken, Operation, Profile, WebClient, WebError, io_failure, protocol,
};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_HEADER_BYTES: usize = 8 * 1024;

macro_rules! callback_page {
    ($body:literal) => {
        concat!(
            "<!doctype html><html lang=ko><meta charset=utf-8>",
            "<meta name=viewport content=\"width=device-width,initial-scale=1\"><title>모루</title>",
            "<main>",
            $body,
            "</main>",
            r#"<script>history.replaceState(null,"","/complete");if(document.getElementById("verified"))window.close();</script></html>"#,
        )
    };
}

const VERIFIED_PAGE: &str = callback_page!(
    "<h1 id=verified>계정을 확인했어요</h1><p>모루 앱으로 돌아가 로그인을 마쳐 주세요. 이 창은 닫아도 돼요.</p>"
);
const CANCELLED_PAGE: &str =
    callback_page!("<h1>로그인을 취소했어요</h1><p>이 창은 닫아도 돼요.</p>");
const TIMEOUT_PAGE: &str = callback_page!(
    "<h1>로그인 시간이 지났어요</h1><p>이 창을 닫고 모루 앱에서 다시 시도해 주세요.</p>"
);
const INVALID_PAGE: &str = callback_page!(
    "<h1>계정을 확인하지 못했어요</h1><p>이 창을 닫고 모루 앱에서 다시 시도해 주세요.</p>"
);
// This constant script scrubs the credential from the current history entry.
// Only a verified callback attempts to close its own tab, and the page remains
// readable if the browser does not permit it.
const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; base-uri 'none'; frame-ancestors 'none'; script-src 'sha256-2V2l5uKVwyqbz7iUpUovqCNpRDWbEaObDjMsS0i5kPM='";

/// A bound, one-shot listener. Open [`Self::url`] in the user's browser and
/// immediately await [`Self::wait`]. Dropping either closes the listener.
pub struct DesktopLogin {
    client: WebClient,
    listener: TcpListener,
    url: Url,
    host: String,
    port: u16,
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
            port: address.port(),
            deadline: Instant::now() + LOGIN_TIMEOUT,
        })
    }
}

impl DesktopLogin {
    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn callback_port(&self) -> u16 {
        self.port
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
        let expired = || WebError::Timeout(Operation::DesktopLogin);
        loop {
            let (mut stream, peer) = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(WebError::Cancelled),
                () = sleep_until(deadline) => return Err(expired()),
                accepted = self.listener.accept() => {
                    accepted.map_err(|err| io_failure(Operation::DesktopLogin, &err))?
                }
            };
            if !peer.ip().is_loopback() {
                continue;
            }
            let result = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(WebError::Cancelled),
                result = timeout_at(
                    deadline.min(Instant::now() + CONNECTION_TIMEOUT),
                    read_callback(&mut stream, &self.host),
                ) => result,
            };
            let token = match result {
                Ok(Ok(token)) => token,
                Ok(Err((status, page))) => {
                    respond(&mut stream, status, page).await;
                    continue;
                }
                Err(_) => continue,
            };
            // v8 only carries an ephemeral port (no state parameter); at
            // least establish that the bearer belongs to this moru service.
            // Ignore callbacks with invalid tokens instead of ending login.
            let verified = tokio::select! {
                biased;
                () = cancel.cancelled() => Err(WebError::Cancelled),
                () = sleep_until(deadline) => Err(expired()),
                result = self.client.read_profile(Some(&token)) => result,
            };
            match verified {
                Ok(profile) => {
                    respond(&mut stream, "200 OK", VERIFIED_PAGE).await;
                    if cancel.is_cancelled() {
                        return Err(WebError::Cancelled);
                    }
                    return Ok(DesktopAccount { token, profile });
                }
                Err(WebError::Cancelled) => {
                    respond(&mut stream, "410 Gone", CANCELLED_PAGE).await;
                    return Err(WebError::Cancelled);
                }
                Err(err @ WebError::Timeout(_)) => {
                    respond(&mut stream, "408 Request Timeout", TIMEOUT_PAGE).await;
                    return Err(err);
                }
                Err(WebError::Http {
                    status: 401 | 403 | 404,
                    ..
                }) => {
                    respond(&mut stream, "403 Forbidden", INVALID_PAGE).await;
                }
                Err(err) => {
                    respond(&mut stream, "503 Service Unavailable", INVALID_PAGE).await;
                    return Err(err);
                }
            }
        }
    }
}

async fn read_callback(
    stream: &mut TcpStream,
    host: &str,
) -> Result<DesktopToken, (&'static str, &'static str)> {
    let bad_request = ("400 Bad Request", "");
    let mut bytes = [0; MAX_HEADER_BYTES];
    let mut used = 0;
    loop {
        if used == bytes.len() {
            return Err(("431 Request Header Fields Too Large", ""));
        }
        let read = stream
            .read(&mut bytes[used..])
            .await
            .map_err(|_| bad_request)?;
        if read == 0 {
            return Err(bad_request);
        }
        used += read;
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&bytes[..used]).map_err(|_| bad_request)? {
            httparse::Status::Partial => continue,
            httparse::Status::Complete(_) => {}
        }
        let hosts = request
            .headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case("host"));
        let mut hosts = hosts.map(|header| header.value);
        if hosts.next() != Some(host.as_bytes()) || hosts.next().is_some() {
            return Err(bad_request);
        }
        if request.method != Some("GET") {
            return Err(("405 Method Not Allowed", ""));
        }
        if request.headers.iter().any(|header| {
            (header.name.eq_ignore_ascii_case("sec-fetch-mode") && header.value != b"navigate")
                || (header.name.eq_ignore_ascii_case("sec-fetch-dest")
                    && header.value != b"document")
        }) {
            return Err(("403 Forbidden", ""));
        }
        let target = request.path.unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != "/callback" {
            return Err(("404 Not Found", ""));
        }
        let mut tokens = form_urlencoded::parse(query.as_bytes())
            .filter_map(|(key, value)| (key == "token").then_some(value));
        let invalid_callback = ("400 Bad Request", INVALID_PAGE);
        let value = tokens.next().ok_or(invalid_callback)?;
        if tokens.next().is_some() {
            return Err(invalid_callback);
        }
        return DesktopToken::new(&value).map_err(|_| invalid_callback);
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
