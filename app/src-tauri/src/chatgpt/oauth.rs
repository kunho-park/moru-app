//! OpenAI's public desktop SIWC protocol: dynamic registration, PKCE, OIDC
//! verification, refresh and revocation. No third-party identity is borrowed.

use std::borrow::Cow;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moru_llm::retry::server_time_ms;
use reqwest::{Client, Response, StatusCode};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::{Deserialize, de::DeserializeOwned};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};
use url::Url;
use uuid::Uuid;

use crate::signin::{Cause, Problem};

pub(super) const DIRECT: &str = "chatgpt.tokens.use.direct";
pub(super) const INVOKE: &str = "resource.invoke";
const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const API: &str = "https://api.openai.com";
// Paths on the issuer.
const DISCOVERY: &str = "/.well-known/openid-configuration";
const JWKS: &str = "/.well-known/jwks.json";
const AUTHORIZE: &str = "/api/accounts/authorize";
const TOKEN: &str = "/api/accounts/oauth/token";
const REVOCATION: &str = "/api/accounts/oauth/revoke";
const DYNAMIC: &str = "dynamic_agent_client";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const CALLBACK: &str = "/auth/callback";
const IO_TIME: Duration = Duration::from_secs(12);
const CALLBACK_TIME: Duration = Duration::from_secs(5 * 60);
const LOCAL_IO_TIME: Duration = Duration::from_secs(2);
const MAX_REQUEST: usize = 8192;
const MAX_BODY: usize = 256 * 1024;
const MAX_TOKEN: usize = 16 * 1024;

const LOGIN_FAILED: Problem = Problem::new(
    Cause::Failed,
    "ChatGPT 로그인을 마치지 못했어요. 다시 시도해 주세요.",
);
pub(super) const LOGIN_TIMED_OUT: Problem = Problem::new(
    Cause::TimedOut,
    "ChatGPT 로그인 시간이 지났어요. 모루에서 다시 시도해 주세요.",
);
pub(super) const INVALID_IDENTITY: Problem = Problem::new(
    Cause::Unverified,
    "ChatGPT 계정 정보를 확인하지 못했어요. 다시 로그인해 주세요.",
);
pub(super) const WRONG_CLOCK: Problem = Problem::new(
    Cause::Clock,
    "컴퓨터의 날짜와 시간이 맞지 않아 ChatGPT 로그인을 확인하지 못했어요. 시계를 맞추고 다시 로그인해 주세요.",
);
pub(super) const REVOCATION_UNCONFIRMED: Problem = Problem::new(
    Cause::Unrevoked,
    "이 기기에서는 로그아웃했어요. ChatGPT에서도 세션이 해제됐는지는 확인하지 못했어요. ChatGPT 설정에서 모루 연결을 확인해 주세요.",
);

/// OpenAI's two hosts and the client that reaches them.
pub(super) struct Remote {
    pub(super) http: Client,
    issuer: Cow<'static, str>,
    api: Cow<'static, str>,
    /// How long the browser may take.
    wait: Duration,
}

impl Remote {
    pub(super) fn new(http: Client) -> Self {
        Self {
            http,
            issuer: Cow::Borrowed(ISSUER),
            api: Cow::Borrowed(API),
            wait: CALLBACK_TIME,
        }
    }

    /// Both hosts on one loopback server.
    #[cfg(test)]
    pub(super) fn at(http: Client, origin: &str, wait: Duration) -> Self {
        Self {
            http,
            issuer: Cow::Owned(origin.to_owned()),
            api: Cow::Owned(origin.to_owned()),
            wait,
        }
    }

    fn issuer(&self, path: &str) -> String {
        format!("{}{path}", self.issuer)
    }

    pub(super) fn api(&self, path: &str) -> String {
        format!("{}{path}", self.api)
    }
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn random_nonce() -> Result<String, Problem> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| LOGIN_FAILED)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) struct Authorization {
    pub url: Url,
    pub callback: Callback,
    pub redirect_uri: String,
    pub verifier: String,
    pub nonce: String,
}

impl Authorization {
    pub(super) async fn start(
        remote: &Remote,
        host: Uuid,
        client: Option<&str>,
        id_hint: Option<&str>,
        consent: bool,
    ) -> Result<Self, Problem> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| LOGIN_FAILED)?;
        let port = listener.local_addr().map_err(|_| LOGIN_FAILED)?.port();
        let state = random_nonce()?;
        let verifier = random_nonce()?;
        let nonce = random_nonce()?;
        let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK}");
        let mut url = Url::parse(&remote.issuer(AUTHORIZE)).map_err(|_| LOGIN_FAILED)?;
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
        let host_id = format!("urn:uuid:{host}");
        {
            let mut query = url.query_pairs_mut();
            query.extend_pairs([
                ("client_id", client.unwrap_or(DYNAMIC)),
                ("ext_agent_host_id", &host_id),
                ("response_type", "code"),
                ("redirect_uri", &redirect_uri),
                ("scope", SCOPE),
                ("resource", RESOURCE),
                ("state", &state),
                ("nonce", &nonce),
                ("code_challenge_method", "S256"),
                ("code_challenge", &challenge),
            ]);
            if client.is_none() {
                query.append_pair("agent_name_hint", "moru");
            } else if let Some(hint) = id_hint {
                query.append_pair("id_token_hint", hint);
            }
            if consent {
                query.append_pair("prompt", "consent");
            }
        }
        let callback = Callback {
            listener,
            host: format!("127.0.0.1:{port}"),
            state,
            client: client.map(str::to_owned),
            wait: remote.wait,
        };
        Ok(Self {
            url,
            callback,
            redirect_uri,
            verifier,
            nonce,
        })
    }
}

pub(super) struct Callback {
    listener: TcpListener,
    host: String,
    state: String,
    client: Option<String>,
    wait: Duration,
}

pub(super) enum CallbackResult {
    Code { code: String, client: String },
    Denied,
}

impl Callback {
    pub(super) async fn wait(self) -> Result<CallbackResult, Problem> {
        timeout(self.wait, self.receive())
            .await
            .map_err(|_| LOGIN_TIMED_OUT)?
    }

    async fn receive(self) -> Result<CallbackResult, Problem> {
        loop {
            let (mut stream, _) = self.listener.accept().await.map_err(|_| LOGIN_FAILED)?;
            let result = timeout(
                LOCAL_IO_TIME,
                read_callback(&mut stream, &self.host, &self.state, self.client.as_deref()),
            )
            .await
            .ok()
            .flatten();
            let response = callback_response(result.as_ref());
            let _ = timeout(LOCAL_IO_TIME, stream.write_all(response.as_bytes())).await;
            if let Some(result) = result {
                return Ok(result);
            }
        }
    }
}

fn callback_response(result: Option<&CallbackResult>) -> String {
    const TOP: &str = "<!doctype html><html lang=\"ko\"><meta charset=\"utf-8\"><title>ChatGPT · moru</title><main>";
    const END: &str = "</main></html>";
    const CLOSE: &str =
        "<script>history.replaceState(null,'',location.pathname);window.close();</script>";
    const CLOSE_POLICY: &str = "; script-src 'sha256-WN8TYvVdvOGetyFnBS/jnw6YgOQ2J6QzjkCM0qrsfTI='";
    let (status, message, script, policy) = match result {
        Some(CallbackResult::Code { .. }) => (
            "200 OK",
            "<p>브라우저 인증을 받았어요. 모루에서 연결 결과를 확인해 주세요.</p><p>이 탭이 닫히지 않으면 직접 닫아 주세요.</p><p lang=\"en\">Browser authorization received. Return to moru to check your connection, and close this tab if it stays open.</p>",
            CLOSE,
            CLOSE_POLICY,
        ),
        Some(CallbackResult::Denied) => (
            "200 OK",
            "<p>ChatGPT 인증을 완료하지 않았어요. 이 탭을 닫고 모루로 돌아가 주세요.</p><p lang=\"en\">Sign-in was not completed. Close this tab and return to moru.</p>",
            CLOSE,
            CLOSE_POLICY,
        ),
        None => (
            "400 Bad Request",
            "<p>이 요청은 모루 로그인에 사용할 수 없어요.</p>",
            "",
            "",
        ),
    };
    let size = TOP.len() + message.len() + script.len() + END.len();
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {size}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'{policy}\r\nConnection: close\r\n\r\n{TOP}{message}{script}{END}"
    )
}

async fn read_callback(
    stream: &mut TcpStream,
    host: &str,
    state: &str,
    client: Option<&str>,
) -> Option<CallbackResult> {
    let mut request = [0; MAX_REQUEST];
    let mut used = 0;
    let mut scan = 0;
    while used < request.len() {
        let count = stream.read(&mut request[used..]).await.ok()?;
        if count == 0 {
            return None;
        }
        used += count;
        if let Some(end) = request[scan..used]
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
        {
            return parse_callback(
                std::str::from_utf8(&request[..scan + end]).ok()?,
                host,
                state,
                client,
            );
        }
        scan = used.saturating_sub(3);
    }
    None
}

pub(super) fn parse_callback(
    request: &str,
    host: &str,
    expected_state: &str,
    expected_client: Option<&str>,
) -> Option<CallbackResult> {
    let mut lines = request.split("\r\n");
    let mut start = lines.next()?.split(' ');
    if start.next()? != "GET" {
        return None;
    }
    let query = start.next()?.strip_prefix("/auth/callback?")?;
    if !query.is_ascii()
        || query.contains('#')
        || start.next()? != "HTTP/1.1"
        || start.next().is_some()
    {
        return None;
    }
    let mut hosts = 0;
    for header in lines {
        let (key, value) = header.split_once(':')?;
        if key.eq_ignore_ascii_case("host") {
            if value.trim() != host {
                return None;
            }
            hosts += 1;
        }
    }
    if hosts != 1 {
        return None;
    }
    let (mut state, mut code, mut client, mut error, mut issuer) = (None, None, None, None, None);
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let field = match key.as_ref() {
            "state" => &mut state,
            "code" => &mut code,
            "client_id" => &mut client,
            "error" => &mut error,
            "iss" => &mut issuer,
            _ => continue,
        };
        if field.replace(value).is_some() {
            return None;
        }
    }
    if state.as_deref() != Some(expected_state)
        || issuer.as_deref().is_some_and(|iss| iss != ISSUER)
    {
        return None;
    }
    if let Some(client) = client.as_deref()
        && (!valid_client(client) || expected_client.is_some_and(|expected| client != expected))
    {
        return None;
    }
    if error.is_some() {
        return code.is_none().then_some(CallbackResult::Denied);
    }
    let code = code?.into_owned();
    if !valid_token(&code, MAX_REQUEST) {
        return None;
    }
    let client = match (expected_client, client) {
        (Some(existing), _) => existing.to_owned(),
        (None, Some(issued)) => issued.into_owned(),
        _ => return None,
    };
    Some(CallbackResult::Code { code, client })
}

fn valid_client(client: &str) -> bool {
    client.strip_prefix("oaiapp_").is_some_and(|id| {
        (1..=240).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    })
}

pub(super) fn valid_token(token: &str, max: usize) -> bool {
    (1..=max).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TokenError {
    Temporary,
    InvalidCode,
    Unusable,
    InvalidClient,
    BadResponse,
}

impl From<TokenError> for Problem {
    fn from(error: TokenError) -> Self {
        let (cause, text) = match error {
            TokenError::Temporary => (
                Cause::Network,
                "ChatGPT에 연결할 수 없어요. 잠시 후 다시 시도해 주세요.",
            ),
            TokenError::InvalidCode => (
                Cause::TimedOut,
                "ChatGPT 로그인 코드가 만료됐어요. 모루에서 다시 로그인해 주세요.",
            ),
            TokenError::Unusable => (
                Cause::Expired,
                "ChatGPT 연결이 만료됐어요. 다시 로그인해 주세요.",
            ),
            TokenError::InvalidClient => (
                Cause::Unverified,
                "이 ChatGPT 연결을 확인할 수 없어요. 새 계정을 추가하듯 다시 연결해 주세요.",
            ),
            TokenError::BadResponse => (
                Cause::Unverified,
                "ChatGPT에서 로그인 응답을 확인하지 못했어요. 다시 로그인해 주세요.",
            ),
        };
        Problem::new(cause, text)
    }
}

#[derive(Deserialize)]
pub(super) struct TokenResponse {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub token_type: Option<String>,
    pub expires_in: Option<u64>,
    pub scope: Option<String>,
    earliest_refresh_at: Option<RefreshTime>,
    /// When the server answered, on its own clock.
    #[serde(skip)]
    pub served: Option<u64>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RefreshTime {
    Unix(u64),
    Rfc3339(String),
}

impl TokenResponse {
    pub(super) fn refresh_after(&self) -> u64 {
        match self.earliest_refresh_at.as_ref() {
            Some(RefreshTime::Unix(unix)) => *unix,
            Some(RefreshTime::Rfc3339(value)) => OffsetDateTime::parse(value, &Rfc3339)
                .ok()
                .and_then(|value| value.unix_timestamp().try_into().ok())
                .unwrap_or_default(),
            None => 0,
        }
    }

    pub(super) fn validate(&self, refresh: bool) -> Result<(), TokenError> {
        let valid_access = self
            .access_token
            .as_ref()
            .is_some_and(|token| valid_token(token, MAX_TOKEN))
            && self
                .token_type
                .as_ref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("Bearer"))
            && self
                .expires_in
                .is_some_and(|secs| (1..=24 * 60 * 60).contains(&secs));
        let needs_access = refresh
            || self.scope.as_ref().is_some_and(|scope| {
                scope
                    .split_ascii_whitespace()
                    .any(|scope| matches!(scope, DIRECT | "offline_access"))
            });
        if (!valid_access && (self.access_token.is_some() || needs_access))
            || (refresh && self.refresh_token.is_none())
            || self
                .refresh_token
                .as_ref()
                .is_some_and(|token| !valid_token(token, MAX_TOKEN))
            || self
                .scope
                .as_ref()
                .is_some_and(|scope| scope.len() > 4096 || !scope.is_ascii())
        {
            return Err(TokenError::BadResponse);
        }
        Ok(())
    }
}

pub(super) async fn exchange(
    remote: &Remote,
    client: &str,
    code: &str,
    redirect: &str,
    verifier: &str,
) -> Result<TokenResponse, TokenError> {
    request_tokens(
        remote,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", code),
            ("redirect_uri", redirect),
            ("code_verifier", verifier),
            ("resource", RESOURCE),
        ],
        false,
    )
    .await
}

pub(super) async fn rotate(
    remote: &Remote,
    client: &str,
    token: &str,
) -> Result<TokenResponse, TokenError> {
    request_tokens(
        remote,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", token),
            ("resource", RESOURCE),
        ],
        true,
    )
    .await
}

async fn request_tokens(
    remote: &Remote,
    fields: &[(&str, &str)],
    refresh: bool,
) -> Result<TokenResponse, TokenError> {
    let response = remote
        .http
        .post(remote.issuer(TOKEN))
        .timeout(IO_TIME)
        .form(fields)
        .send()
        .await
        .map_err(|_| TokenError::Temporary)?;
    let status = response.status();
    if status == StatusCode::OK {
        let served = server_time_ms(response.headers())
            .and_then(|ms| u64::try_from(ms).ok())
            .map(|ms| ms / 1000);
        let mut tokens: TokenResponse = read_json(response).await?;
        tokens.served = served;
        return Ok(tokens);
    }
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return Err(TokenError::Temporary);
    }
    #[derive(Deserialize)]
    struct ErrorBody {
        error: String,
    }
    let error: ErrorBody = read_json(response).await?;
    Err(match error.error.as_str() {
        "invalid_client" => TokenError::InvalidClient,
        "invalid_grant" if !refresh => TokenError::InvalidCode,
        "invalid_grant"
        | "invalid_refresh_token"
        | "token_expired"
        | "refresh_token_expired"
        | "refresh_token_invalidated"
        | "refresh_token_reused"
            if refresh =>
        {
            TokenError::Unusable
        }
        _ => TokenError::BadResponse,
    })
}

async fn read_json<T: DeserializeOwned>(mut response: Response) -> Result<T, TokenError> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_BODY as u64)
    {
        return Err(TokenError::BadResponse);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| TokenError::Temporary)? {
        if bytes.len() + chunk.len() > MAX_BODY {
            return Err(TokenError::BadResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| TokenError::BadResponse)
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    revocation_endpoint: String,
}

pub(super) async fn revoke(remote: &Remote, client: &str, token: Option<&str>) -> bool {
    let Some(token) = token.filter(|token| valid_token(token, MAX_TOKEN)) else {
        return token.is_none();
    };
    timeout(Duration::from_secs(20), async {
        for delay in [Duration::ZERO, Duration::from_millis(500)] {
            if !delay.is_zero() {
                sleep(delay).await;
            }
            match try_revoke(remote, client, token).await {
                Ok(done) => return done,
                Err(TokenError::Temporary) => {}
                Err(_) => return false,
            }
        }
        false
    })
    .await
    .unwrap_or(false)
}

async fn try_revoke(remote: &Remote, client: &str, token: &str) -> Result<bool, TokenError> {
    let metadata: Discovery = public_json(remote, DISCOVERY).await?;
    if metadata.issuer != ISSUER || metadata.revocation_endpoint != remote.issuer(REVOCATION) {
        return Err(TokenError::BadResponse);
    }
    let status = remote
        .http
        .post(metadata.revocation_endpoint)
        .timeout(IO_TIME)
        .form(&[
            ("token", token),
            ("token_type_hint", "refresh_token"),
            ("client_id", client),
        ])
        .send()
        .await
        .map_err(|_| TokenError::Temporary)?
        .status();
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return Err(TokenError::Temporary);
    }
    Ok(status == StatusCode::OK)
}

async fn public_json<T: DeserializeOwned>(remote: &Remote, path: &str) -> Result<T, TokenError> {
    let response = remote
        .http
        .get(remote.issuer(path))
        .timeout(IO_TIME)
        .send()
        .await
        .map_err(|_| TokenError::Temporary)?;
    if response.status() != StatusCode::OK {
        return Err(TokenError::Temporary);
    }
    read_json(response).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum IdentityError {
    KeysUnavailable,
    Invalid,
    /// Everything holds except the times it is good for.
    Untimely,
}

#[derive(Deserialize)]
pub(super) struct KeySet {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    kty: String,
    n: Option<String>,
    e: Option<String>,
    alg: Option<String>,
    #[serde(rename = "use")]
    key_use: Option<String>,
    key_ops: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    crit: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    azp: Option<String>,
    exp: u64,
    iat: u64,
    nbf: Option<u64>,
    nonce: Option<String>,
    sub: String,
    email: Option<String>,
    email_verified: Option<bool>,
    name: Option<String>,
}

pub(super) struct Identity {
    pub subject: String,
    pub label: Option<String>,
    pub expires: u64,
}

#[derive(Clone, Copy)]
pub(super) enum NonceProof<'a> {
    Initial(&'a str),
    Refresh(&'a str),
}

impl NonceProof<'_> {
    fn accepts(self, actual: Option<&str>) -> bool {
        match self {
            Self::Initial(expected) => actual == Some(expected),
            // RFC 6749 refresh does not send a nonce. OIDC allows the original
            // nonce to be echoed, but a new or mismatched one is invalid.
            Self::Refresh(original) => actual.is_none_or(|actual| actual == original),
        }
    }
}

/// `at`: the time to judge the token by, best the server's own.
pub(super) async fn verify(
    remote: &Remote,
    jwt: &str,
    client: &str,
    nonce: NonceProof<'_>,
    at: u64,
) -> Result<Identity, IdentityError> {
    let keys = public_json(remote, JWKS)
        .await
        .map_err(|_| IdentityError::KeysUnavailable)?;
    verify_with_keys(keys, jwt, client, nonce, at)
}

pub(super) fn verify_with_keys(
    keys: KeySet,
    jwt: &str,
    client: &str,
    nonce: NonceProof<'_>,
    at: u64,
) -> Result<Identity, IdentityError> {
    fn base64(segment: &str) -> Result<Vec<u8>, IdentityError> {
        URL_SAFE_NO_PAD
            .decode(segment.as_bytes())
            .map_err(|_| IdentityError::Invalid)
    }
    let invalid = IdentityError::Invalid;
    if jwt.len() > MAX_TOKEN || !valid_client(client) {
        return Err(invalid);
    }
    let (signed, signature) = jwt.rsplit_once('.').ok_or(invalid)?;
    let (header, claims) = signed.split_once('.').ok_or(invalid)?;
    let header: Header = serde_json::from_slice(&base64(header)?).map_err(|_| invalid)?;
    if header.alg != "RS256" || header.kid.is_empty() || header.crit.is_some() {
        return Err(invalid);
    }
    let mut keys = keys.keys.into_iter().filter(|key| key.kid == header.kid);
    let key = keys.next().ok_or(invalid)?;
    if keys.next().is_some()
        || key.kty != "RSA"
        || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
        || key.key_use.as_deref().is_some_and(|usage| usage != "sig")
        || key
            .key_ops
            .as_ref()
            .is_some_and(|uses| !uses.iter().any(|usage| usage == "verify"))
    {
        return Err(invalid);
    }
    RsaPublicKeyComponents {
        n: base64(key.n.as_deref().ok_or(invalid)?)?,
        e: base64(key.e.as_deref().ok_or(invalid)?)?,
    }
    .verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &base64(signature)?,
    )
    .map_err(|_| invalid)?;
    let claims: Claims = serde_json::from_slice(&base64(claims)?).map_err(|_| invalid)?;
    let audience = match claims.aud {
        Audience::One(aud) => aud == client,
        Audience::Many(aud) if aud.len() == 1 => aud[0] == client,
        Audience::Many(aud) => {
            claims.azp.as_deref() == Some(client) && aud.iter().any(|aud| aud == client)
        }
    };
    if claims.iss != ISSUER
        || !audience
        || claims.azp.as_deref().is_some_and(|azp| azp != client)
        || claims.exp <= claims.iat
        || !nonce.accepts(claims.nonce.as_deref())
        || claims.sub.is_empty()
        || claims.sub.len() > 255
        || claims.sub.chars().any(char::is_control)
    {
        return Err(invalid);
    }
    if claims.exp <= at
        || claims.iat > at.saturating_add(60)
        || claims.nbf.is_some_and(|nbf| nbf > at.saturating_add(60))
    {
        return Err(IdentityError::Untimely);
    }
    let label = claims
        .email
        .filter(|_| claims.email_verified == Some(true))
        .filter(|label| display_label(label))
        .or_else(|| claims.name.filter(|label| display_label(label)));
    Ok(Identity {
        subject: claims.sub,
        label,
        expires: claims.exp,
    })
}

fn display_label(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 254
        && !value.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
