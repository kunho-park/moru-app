//! Logins, refreshes and credential reuse against local mock authorization
//! servers. Nothing here touches the network, the OS keychain or the real
//! home directory: secrets live in a `MemoryBackend`, state and "home" in
//! temporary directories, and the environment is a map.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use moru_llm::auth::rules::{AuthRule, Login, Refresh, RuleValue, auth_rule};
use moru_llm::auth::secret::{MemoryBackend, SecretBackend};
use moru_llm::auth::{
    AuthError, AuthPrompt, AuthStore, KeySource, LoginOptions, OAuthCredentials, Pacing,
    SourceStatus, claude, pkce,
};
use moru_llm::wire::openai_codex;
use moru_llm::{Event, Message, Request, Tool, UserContent};

// --- a routing mock server

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: String,
    at: Instant,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    fn form(&self) -> HashMap<String, String> {
        form_urlencoded::parse(self.body.as_bytes())
            .into_owned()
            .collect()
    }
}

struct Reply {
    status: u16,
    content_type: &'static str,
    body: String,
    delay: Duration,
}

fn json_reply(status: u16, body: Value) -> Reply {
    Reply {
        status,
        content_type: "application/json",
        body: body.to_string(),
        delay: Duration::ZERO,
    }
}

type Handler = Arc<dyn Fn(&Seen, usize) -> Reply + Send + Sync>;

struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    async fn start(handler: impl Fn(&Seen, usize) -> Reply + Send + Sync + 'static) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let handler: Handler = Arc::new(handler);
        let log = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let handler = handler.clone();
                let log = log.clone();
                tokio::spawn(async move {
                    let Some(request) = read_request(&mut socket).await else {
                        return;
                    };
                    let index = {
                        let mut log = log.lock().expect("log");
                        log.push(request.clone());
                        log.iter().filter(|seen| seen.path == request.path).count() - 1
                    };
                    let reply = handler(&request, index);
                    tokio::time::sleep(reply.delay).await;
                    let head = format!(
                        "HTTP/1.1 {} Mock\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        reply.status,
                        reply.content_type,
                        reply.body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(reply.body.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        Mock { base, seen }
    }

    fn requests(&self, path: &str) -> Vec<Seen> {
        self.seen
            .lock()
            .expect("log")
            .iter()
            .filter(|seen| seen.path == path)
            .cloned()
            .collect()
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<Seen> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let end = loop {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let method = request_line.next()?.to_owned();
    let target = request_line.next()?.to_owned();
    let (path, query) = target
        .split_once('?')
        .map_or((target.clone(), String::new()), |(path, query)| {
            (path.to_owned(), query.to_owned())
        });
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_lowercase(), value.trim().to_owned()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(key, _)| key == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut body = buffer[end + 4..].to_vec();
    while body.len() < length {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Some(Seen {
        method,
        path,
        query,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
        at: Instant::now(),
    })
}

// --- fixtures

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64
}

/// An unsigned JWT with these claims.
fn jwt(claims: Value) -> String {
    format!(
        "{}.{}.sig",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}

fn codex_access(account: &str, exp_seconds_from_now: i64) -> String {
    let exp = (now_ms() / 1000) as i64 + exp_seconds_from_now;
    jwt(json!({
        "exp": exp,
        "https://api.openai.com/auth": {"chatgpt_account_id": account, "chatgpt_plan_type": "Pro"},
        "https://api.openai.com/profile": {"email": "Player@Example.com"},
    }))
}

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + Send + Sync + 'static {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    move |name| map.get(name).cloned()
}

fn store(dir: &Path, secrets: &MemoryBackend, rules: Vec<AuthRule>) -> AuthStore {
    let mut builder = AuthStore::builder()
        .secrets(secrets.clone())
        .data_dir(dir)
        .home(None)
        .env(env(&[]));
    for rule in rules {
        builder = builder.rule(rule);
    }
    builder.build().expect("store")
}

/// The vendored rule with every endpoint moved to `base`.
fn rule_at(provider: &str, base: &str) -> AuthRule {
    let mut rule = auth_rule(provider).expect("rule").clone();
    let local = |value: &mut RuleValue| {
        let url = value.value.clone().unwrap_or_default();
        let path = url
            .split_once("://")
            .and_then(|(_, rest)| rest.find('/').map(|at| rest[at..].to_owned()))
            .unwrap_or_default();
        *value = RuleValue::literal(format!("{base}{path}"));
    };
    match rule.login.as_mut() {
        Some(Login::OAuthCode(login)) => {
            local(&mut login.authorize_url);
            local(&mut login.token.url);
            // Any free port, so the advertised redirect follows it.
            login.callback.port = 0;
            login.callback.redirect_uri = None;
        }
        Some(Login::DeviceCode(login)) => {
            local(&mut login.device.url);
            local(&mut login.token.url);
        }
        _ => {}
    }
    if let Some(Refresh::Request(request)) = rule.refresh.as_mut() {
        let token = &mut request.token;
        local(&mut token.url);
    }
    rule
}

fn query(url: &str) -> HashMap<String, String> {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

/// Login options that hand the browser prompt to the test.
fn options(prompts: mpsc::UnboundedSender<AuthPrompt>) -> LoginOptions {
    LoginOptions {
        on_auth: Box::new(move |prompt| {
            let _ = prompts.send(prompt.clone());
        }),
        timeout: Duration::from_secs(20),
        pacing: Pacing {
            second: Duration::from_millis(10),
        },
        ..LoginOptions::default()
    }
}

fn anthropic_token_reply(access: &str, refresh: &str) -> Reply {
    json_reply(
        200,
        json!({
            "access_token": access,
            "refresh_token": refresh,
            "expires_in": 3600,
            "account": {"uuid": "acct-1", "email_address": "player@example.com"},
            "organization": {"uuid": "org-1", "name": "Max plan"},
        }),
    )
}

// --- tests

#[tokio::test]
async fn pkce_round_trip_stores_the_login() {
    let mock = Mock::start(|_, _| anthropic_token_reply("sk-ant-oat01-fresh", "refresh-1")).await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(dir.path(), &secrets, vec![rule_at("anthropic", &mock.base)]);

    let (prompts, mut prompt_rx) = mpsc::unbounded_channel();
    let login = tokio::spawn({
        let store = store.clone();
        async move { store.login("anthropic", options(prompts)).await }
    });
    let prompt = prompt_rx
        .recv()
        .await
        .expect("the login asked for the browser");
    let params = query(&prompt.url);
    assert!(
        prompt
            .url
            .starts_with(&format!("{}/oauth/authorize?", mock.base))
    );
    assert_eq!(params["response_type"], "code");
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["code"], "true");
    assert_eq!(params["client_id"], "9d1c250a-e61b-44d9-88ed-5944d1962f5e");
    assert!(params["scope"].contains("user:inference"));
    let redirect = params["redirect_uri"].clone();
    assert!(redirect.starts_with("http://localhost:") && redirect.ends_with("/callback"));

    // The browser comes back to the loopback callback.
    let page = reqwest::get(format!(
        "{redirect}?code=the-code&state={}",
        params["state"]
    ))
    .await
    .expect("callback");
    assert_eq!(page.status(), 200);
    let summary = login.await.expect("task").expect("login");
    assert_eq!(summary.email.as_deref(), Some("player@example.com"));
    assert_eq!(summary.account_id.as_deref(), Some("acct-1"));

    let token = &mock.requests("/v1/oauth/token")[0];
    assert_eq!(token.header("content-type"), Some("application/json"));
    let body = token.json();
    assert_eq!(body["grant_type"], "authorization_code");
    assert_eq!(body["code"], "the-code");
    assert_eq!(body["redirect_uri"], redirect.as_str());
    assert_eq!(body["state"], params["state"].as_str());
    let verifier = body["code_verifier"].as_str().expect("verifier");
    assert_eq!(pkce::challenge(verifier), params["code_challenge"]);

    // Tokens went to the keychain, the rest to the state file.
    assert_eq!(secrets.names(), vec!["login/anthropic"]);
    let state = std::fs::read_to_string(store.state_path()).expect("state file");
    assert!(state.contains("player@example.com"));
    assert!(!state.contains("sk-ant-oat01-fresh"));
    let resolved = store.access_token("anthropic").await.expect("token");
    assert_eq!(resolved.token, "sk-ant-oat01-fresh");
    assert!(resolved.device_id.is_some());
}

#[tokio::test]
async fn a_callback_with_the_wrong_state_is_refused() {
    let mock = Mock::start(|_, _| anthropic_token_reply("sk-ant-oat01-fresh", "refresh-1")).await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(dir.path(), &secrets, vec![rule_at("anthropic", &mock.base)]);

    let (prompts, mut prompt_rx) = mpsc::unbounded_channel();
    let (paste, pasted) = mpsc::unbounded_channel();
    let mut login_options = options(prompts);
    login_options.manual_input = Some(pasted);
    let login = tokio::spawn({
        let store = store.clone();
        async move { store.login("anthropic", login_options).await }
    });
    let prompt = prompt_rx.recv().await.expect("prompt");
    let params = query(&prompt.url);
    let redirect = &params["redirect_uri"];

    let forged = reqwest::get(format!("{redirect}?code=forged&state=not-this-login"))
        .await
        .expect("callback");
    assert_eq!(forged.status(), 400);
    // A pasted redirect from another login is ignored as well.
    paste
        .send(format!("{redirect}?code=pasted&state=other"))
        .expect("paste");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !login.is_finished(),
        "a forged callback must not end the login"
    );
    assert!(mock.requests("/v1/oauth/token").is_empty());

    let genuine = reqwest::get(format!("{redirect}?code=genuine&state={}", params["state"]))
        .await
        .expect("callback");
    assert_eq!(genuine.status(), 200);
    login.await.expect("task").expect("login");
    let exchanges = mock.requests("/v1/oauth/token");
    assert_eq!(exchanges.len(), 1);
    assert_eq!(exchanges[0].json()["code"], "genuine");
}

#[tokio::test]
async fn codex_switches_to_the_device_code_when_its_port_is_taken() {
    let access = codex_access("acct-codex", 3600);
    let id_token = jwt(json!({"https://api.openai.com/auth": {"chatgpt_plan_type": "pro"}}));
    let mock = Mock::start(move |seen, index| match seen.path.as_str() {
        "/api/accounts/deviceauth/usercode" => json_reply(
            200,
            json!({"device_auth_id": "dev-1", "user_code": "ABCD-1234", "interval": "1"}),
        ),
        "/api/accounts/deviceauth/token" if index == 0 => json_reply(403, json!({})),
        "/api/accounts/deviceauth/token" => json_reply(
            200,
            json!({"authorization_code": "device-code", "code_verifier": "device-verifier"}),
        ),
        "/oauth/token" => json_reply(
            200,
            json!({"access_token": access, "refresh_token": "r", "id_token": id_token, "expires_in": 3600}),
        ),
        _ => json_reply(404, json!({})),
    })
    .await;
    // Something else holds the one callback port OpenAI accepts.
    let blocker = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let mut rule = rule_at("openai-codex", &mock.base);
    if let Some(Login::OAuthCode(login)) = rule.login.as_mut() {
        login.callback.port = blocker.local_addr().expect("address").port();
        assert!(!login.callback.port_fallback);
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(dir.path(), &secrets, vec![rule]);

    let (prompts, mut prompt_rx) = mpsc::unbounded_channel();
    let summary = store
        .login("openai-codex", options(prompts))
        .await
        .expect("device login");
    assert_eq!(summary.account_id.as_deref(), Some("acct-codex"));
    assert_eq!(summary.email.as_deref(), Some("player@example.com"));

    let prompt = prompt_rx.recv().await.expect("prompt");
    assert_eq!(prompt.url, format!("{}/codex/device", mock.base));
    assert_eq!(prompt.user_code.as_deref(), Some("ABCD-1234"));
    assert_eq!(mock.requests("/api/accounts/deviceauth/token").len(), 2);
    let exchange = mock.requests("/oauth/token")[0].form();
    assert_eq!(exchange["grant_type"], "authorization_code");
    assert_eq!(exchange["code"], "device-code");
    assert_eq!(exchange["code_verifier"], "device-verifier");
    assert_eq!(
        exchange["redirect_uri"],
        format!("{}/deviceauth/callback", mock.base)
    );
    drop(blocker);
}

#[tokio::test]
async fn codex_browser_login_uses_the_exact_callback_and_moru_originator() {
    let access = codex_access("acct-codex", 3600);
    let mock = Mock::start(move |_, _| {
        json_reply(
            200,
            json!({"access_token": access, "refresh_token": "r", "expires_in": 3600}),
        )
    })
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(
        dir.path(),
        &secrets,
        vec![rule_at("openai-codex", &mock.base)],
    );
    let (prompts, mut prompt_rx) = mpsc::unbounded_channel();
    let login = tokio::spawn({
        let store = store.clone();
        async move { store.login("openai-codex", options(prompts)).await }
    });
    let prompt = prompt_rx.recv().await.expect("prompt");
    let params = query(&prompt.url);
    assert_eq!(params["originator"], "moru");
    assert_eq!(params["codex_cli_simplified_flow"], "true");
    assert!(params["redirect_uri"].ends_with("/auth/callback"));
    let page = reqwest::get(format!(
        "{}?code=c&state={}",
        params["redirect_uri"], params["state"]
    ))
    .await
    .expect("callback");
    assert_eq!(page.status(), 200);
    login.await.expect("task").expect("login");
    let exchange = mock.requests("/oauth/token")[0].form();
    assert_eq!(exchange["client_id"], "app_EMoamEEZ73f0CkXaXp7hrann");
}

#[tokio::test]
async fn device_code_polling_backs_off_on_slow_down() {
    let mock = Mock::start(|seen, index| match (seen.path.as_str(), index) {
        ("/device", _) => json_reply(
            200,
            json!({
                "device_code": "dc", "user_code": "WXYZ", "verification_uri": "https://example.test/activate",
                "verification_uri_complete": "https://example.test/activate?code=WXYZ",
                "interval": 1, "expires_in": 600,
            }),
        ),
        ("/token", 0) => json_reply(400, json!({"error": "authorization_pending"})),
        ("/token", 1) => json_reply(400, json!({"error": "slow_down"})),
        ("/token", _) => json_reply(
            200,
            json!({"access_token": "xai-token", "refresh_token": "xai-refresh", "expires_in": 3600}),
        ),
        _ => json_reply(404, json!({})),
    })
    .await;
    // xAI's rule with its discovery hook replaced by a fixed endpoint.
    let mut rule = auth_rule("xai-oauth").expect("rule").clone();
    if let Some(Login::DeviceCode(login)) = rule.login.as_mut() {
        login.device.url = RuleValue::literal(format!("{}/device", mock.base));
        login.token.url = RuleValue::literal(format!("{}/token", mock.base));
        login.userinfo = None;
    }
    if let Some(Refresh::Request(request)) = rule.refresh.as_mut() {
        let (token, userinfo) = (&mut request.token, &mut request.userinfo);
        token.url = RuleValue::literal(format!("{}/token", mock.base));
        *userinfo = None;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(dir.path(), &secrets, vec![rule]);

    let (prompts, mut prompt_rx) = mpsc::unbounded_channel();
    store
        .login("xai-oauth", options(prompts))
        .await
        .expect("device login");
    let prompt = prompt_rx.recv().await.expect("prompt");
    assert_eq!(prompt.url, "https://example.test/activate?code=WXYZ");
    assert_eq!(prompt.instructions.as_deref(), Some("Enter code: WXYZ"));

    let polls = mock.requests("/token");
    assert_eq!(polls.len(), 3);
    let form = polls[0].form();
    assert_eq!(
        form["grant_type"],
        "urn:ietf:params:oauth:grant-type:device_code"
    );
    assert_eq!(form["device_code"], "dc");
    // One protocol second (10 ms) before the slow_down, six after it.
    let before = polls[1].at - polls[0].at;
    let after = polls[2].at - polls[1].at;
    assert!(before >= Duration::from_millis(10), "{before:?}");
    assert!(after >= Duration::from_millis(60), "{after:?}");
    assert_eq!(
        store.access_token("xai-oauth").await.expect("token").token,
        "xai-token"
    );
}

#[tokio::test]
async fn two_processes_share_one_refresh() {
    let refreshed = codex_access("acct-codex", 3600);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let mock = Mock::start(move |_, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        Reply {
            delay: Duration::from_millis(300),
            ..json_reply(
                200,
                json!({"access_token": refreshed, "refresh_token": "r-new", "expires_in": 3600}),
            )
        }
    })
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    // Two stores on one data directory and keychain: two moru processes.
    let first = store(
        dir.path(),
        &secrets,
        vec![rule_at("openai-codex", &mock.base)],
    );
    let second = store(
        dir.path(),
        &secrets,
        vec![rule_at("openai-codex", &mock.base)],
    );
    first
        .store_login(
            "openai-codex",
            &OAuthCredentials {
                access: codex_access("acct-codex", -60),
                refresh: "r-old".into(),
                expires_ms: now_ms() - 60_000,
                account_id: Some("acct-codex".into()),
                ..OAuthCredentials::default()
            },
        )
        .expect("store login");

    let (a, b) = tokio::join!(
        first.access_token("openai-codex"),
        second.access_token("openai-codex")
    );
    let (a, b) = (a.expect("first"), b.expect("second"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "only one process refreshes"
    );
    assert_eq!(a.token, b.token);
    assert_ne!(a.token, codex_access("acct-codex", -60));
    let request = mock.requests("/oauth/token")[0].form();
    assert_eq!(request["grant_type"], "refresh_token");
    assert_eq!(request["refresh_token"], "r-old");
    assert_eq!(request["refresh_reason"], "proactive_expiry");
    let state = std::fs::read_to_string(first.state_path()).expect("state");
    assert!(!state.contains("lease"), "the lease is given back: {state}");
}

/// A login whose access token has run out.
fn expired_codex(refresh: &str) -> OAuthCredentials {
    OAuthCredentials {
        access: codex_access("acct-codex", -60),
        refresh: refresh.into(),
        expires_ms: now_ms() - 60_000,
        account_id: Some("acct-codex".into()),
        email: Some("player@example.com".into()),
        org_name: Some("plus".into()),
        ..OAuthCredentials::default()
    }
}

#[tokio::test]
async fn a_refused_refresh_ends_the_login_and_is_asked_once() {
    // What auth.openai.com answers for a dead refresh token.
    let mock = Mock::start(|_, _| {
        json_reply(
            401,
            json!({"error": {"message": "Could not validate your token.", "code": "token_expired"}}),
        )
    })
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(
        dir.path(),
        &secrets,
        vec![rule_at("openai-codex", &mock.base)],
    );
    store
        .store_login("openai-codex", &expired_codex("dead"))
        .expect("store login");
    for _ in 0..3 {
        assert!(matches!(
            store.access_token("openai-codex").await,
            Err(AuthError::Expired { .. })
        ));
    }
    assert_eq!(mock.requests("/oauth/token").len(), 1);
    // Who was signed in stays known, so the app can ask that person again.
    let meta = store
        .login_meta("openai-codex")
        .expect("readable")
        .expect("still listed");
    assert!(meta.refused);
    assert_eq!(meta.email.as_deref(), Some("player@example.com"));

    // Signing in again starts over.
    let fresh = OAuthCredentials {
        access: codex_access("acct-codex", 3600),
        expires_ms: now_ms() + 3_600_000,
        ..expired_codex("alive")
    };
    store
        .store_login("openai-codex", &fresh)
        .expect("store login");
    assert_eq!(
        store
            .access_token("openai-codex")
            .await
            .expect("token")
            .token,
        fresh.access
    );
}

#[tokio::test]
async fn a_token_server_that_is_busy_does_not_end_the_login() {
    let mock = Mock::start(|_, index| match index {
        0 => json_reply(429, json!({"error": "slow down"})),
        1 => json_reply(503, json!({})),
        2 => Reply {
            content_type: "text/html",
            body: "<title>Attention Required! | Cloudflare</title>".into(),
            ..json_reply(403, json!({}))
        },
        _ => json_reply(
            200,
            json!({"access_token": codex_access("acct-codex", 3600), "refresh_token": "next", "expires_in": 3600}),
        ),
    })
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(
        dir.path(),
        &MemoryBackend::new(),
        vec![rule_at("openai-codex", &mock.base)],
    );
    store
        .store_login("openai-codex", &expired_codex("alive"))
        .expect("store login");
    for status in [429, 503, 403] {
        assert!(matches!(
            store.access_token("openai-codex").await,
            Err(AuthError::Http { status: Some(found), .. }) if found == status
        ));
    }
    assert!(store.access_token("openai-codex").await.is_ok());
}

#[tokio::test]
async fn signing_out_during_a_refresh_stays_signed_out() {
    let mock = Mock::start(|_, _| Reply {
        delay: Duration::from_millis(300),
        ..json_reply(
            200,
            json!({"access_token": codex_access("acct-codex", 3600), "refresh_token": "next", "expires_in": 3600}),
        )
    })
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(
        dir.path(),
        &secrets,
        vec![rule_at("openai-codex", &mock.base)],
    );
    store
        .store_login("openai-codex", &expired_codex("alive"))
        .expect("store login");
    let waiting = tokio::spawn({
        let store = store.clone();
        async move { store.access_token("openai-codex").await }
    });
    while mock.requests("/oauth/token").is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(store.logout("openai-codex").expect("sign out"));
    assert!(matches!(
        waiting.await.expect("task"),
        Err(AuthError::NotLoggedIn { .. })
    ));
    assert!(secrets.names().is_empty());
    assert_eq!(store.login_meta("openai-codex").expect("readable"), None);
}

#[tokio::test]
async fn a_token_refused_early_is_replaced_once_for_every_call_that_used_it() {
    let next = codex_access("acct-codex", 7200);
    let answer = next.clone();
    let mock = Mock::start(move |_, _| {
        json_reply(
            200,
            json!({"access_token": answer, "refresh_token": "next", "expires_in": 7200}),
        )
    })
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(
        dir.path(),
        &MemoryBackend::new(),
        vec![rule_at("openai-codex", &mock.base)],
    );
    // Not run out by its own dates, but revoked.
    let revoked = OAuthCredentials {
        access: codex_access("acct-codex", 3600),
        expires_ms: now_ms() + 3_600_000,
        ..expired_codex("alive")
    };
    store
        .store_login("openai-codex", &revoked)
        .expect("store login");
    let (first, second) = tokio::join!(
        store.replaced("openai-codex", &revoked.access),
        store.replaced("openai-codex", &revoked.access)
    );
    assert_eq!(first.expect("replaced").token, next);
    assert_eq!(second.expect("replaced").token, next);
    let refreshes = mock.requests("/oauth/token");
    assert_eq!(refreshes.len(), 1);
    assert_eq!(
        refreshes[0].form()["refresh_reason"],
        "unauthorized_recovery"
    );
}

/// Counts what is read from the keychain behind it.
#[derive(Clone, Default)]
struct Counted(MemoryBackend, Arc<AtomicUsize>);

impl SecretBackend for Counted {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.set(name, value)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.delete(name)
    }
}

#[tokio::test]
async fn the_keychain_is_read_again_only_after_the_login_changed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let keychain = Counted::default();
    let open = || {
        AuthStore::builder()
            .secrets(keychain.clone())
            .data_dir(dir.path())
            .home(None)
            .env(env(&[]))
            .build()
            .expect("store")
    };
    // Two windows of one app.
    let (first, second) = (open(), open());
    let login = |account: &str| OAuthCredentials {
        access: codex_access(account, 3600),
        expires_ms: now_ms() + 3_600_000,
        ..OAuthCredentials::default()
    };
    let old = login("acct-old");
    first.store_login("openai-codex", &old).expect("store");
    for _ in 0..5 {
        let token = second.access_token("openai-codex").await.expect("token");
        assert_eq!(token.token, old.access);
    }
    assert_eq!(keychain.1.load(Ordering::SeqCst), 1);
    let new = login("acct-new");
    first.store_login("openai-codex", &new).expect("store");
    let token = second.access_token("openai-codex").await.expect("token");
    assert_eq!(token.token, new.access);
    assert_eq!(keychain.1.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn codex_lists_the_accounts_own_models() {
    let mock = Mock::start(|seen, index| match (seen.path.as_str(), index) {
        ("/backend-api/codex/models", 0) => json_reply(
            200,
            json!({"models": [{"slug": "gpt-6-luna", "visibility": "list"}]}),
        ),
        ("/backend-api/codex/models", _) => {
            json_reply(403, json!({"detail": "Workspace is not authorized."}))
        }
        _ => json_reply(404, json!({})),
    })
    .await;
    let base = format!("{}/backend-api", mock.base);
    let token = codex_access("acct-codex", 3600);
    let http = reqwest::Client::new();
    let list = openai_codex::list_models(&http, &base, &token)
        .await
        .expect("a list");
    assert_eq!(list["models"][0]["slug"], "gpt-6-luna");
    let sent = &mock.requests("/backend-api/codex/models")[0];
    assert_eq!(sent.method, "GET");
    assert!(sent.query.starts_with("client_version="));
    assert_eq!(
        sent.header("authorization"),
        Some(format!("Bearer {token}").as_str())
    );
    assert_eq!(sent.header("chatgpt-account-id"), Some("acct-codex"));
    assert_eq!(sent.header("originator"), Some("moru"));

    let refused = openai_codex::list_models(&http, &base, &token)
        .await
        .expect_err("a refusal");
    assert_eq!(refused.status, Some(403));
    assert_eq!(refused.message, "Workspace is not authorized.");
}

const TOOL_STREAM: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"_lookup\",\"input\":{}}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"term\\\":\\\"Diamond\\\"}\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":7}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
);

#[tokio::test]
async fn an_expired_login_is_refreshed_before_the_request() {
    let mock = Mock::start(|seen, _| match seen.path.as_str() {
        "/v1/oauth/token" => anthropic_token_reply("sk-ant-oat01-new", "refresh-2"),
        "/v1/messages" => Reply {
            status: 200,
            content_type: "text/event-stream",
            body: TOOL_STREAM.into(),
            delay: Duration::ZERO,
        },
        _ => json_reply(404, json!({})),
    })
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let store = store(dir.path(), &secrets, vec![rule_at("anthropic", &mock.base)]);
    store
        .store_login(
            "anthropic",
            &OAuthCredentials {
                access: "sk-ant-oat01-old".into(),
                refresh: "refresh-1".into(),
                expires_ms: now_ms() - 1_000,
                account_id: Some("acct-1".into()),
                ..OAuthCredentials::default()
            },
        )
        .expect("store login");

    let client = store
        .client("anthropic", "claude-sonnet-5")
        .base_url(&mock.base)
        .build()
        .expect("client");
    let request = Request {
        system: vec!["Translate Minecraft text into Korean.".into()],
        messages: vec![Message::User(UserContent::Text("Diamond Sword".into()))],
        tools: Some(vec![Tool {
            name: "lookup".into(),
            description: "Look a term up in the glossary.".into(),
            parameters: json!({"type": "object", "properties": {"term": {"type": "string"}}}),
            strict: None,
        }]),
        ..Request::default()
    };
    let mut stream = client.stream(&request);
    let mut done = None;
    while let Some(event) = stream.next().await {
        match event {
            Event::Done { message, .. } => done = Some(message),
            Event::Error { message, .. } => panic!("request failed: {:?}", message.error_message),
            _ => {}
        }
    }
    let message = done.expect("finished");
    let call = message.tool_calls().next().expect("tool call");
    assert_eq!(
        call.name, "lookup",
        "Claude Code's tool prefix is taken off"
    );

    // The refresh came first, with Claude Code's refresh headers.
    let refresh = &mock.requests("/v1/oauth/token")[0];
    assert_eq!(refresh.header("anthropic-beta"), Some(claude::OAUTH_BETA));
    assert_eq!(
        refresh.header("user-agent"),
        Some(
            format!(
                "anthropic-sdk-typescript/{} userOAuthProvider",
                claude::SDK_VERSION
            )
            .as_str()
        )
    );
    let body = refresh.json();
    assert_eq!(body["grant_type"], "refresh_token");
    assert_eq!(body["refresh_token"], "refresh-1");

    // The model request carries the new token and Claude Code's fingerprint.
    let sent = &mock.requests("/v1/messages")[0];
    assert!(sent.at >= refresh.at);
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.query, "beta=true");
    assert_eq!(
        sent.header("authorization"),
        Some("Bearer sk-ant-oat01-new")
    );
    assert_eq!(sent.header("x-api-key"), None);
    assert_eq!(
        sent.header("user-agent"),
        Some(claude::user_agent().as_str())
    );
    assert_eq!(sent.header("x-app"), Some("cli"));
    let betas = sent.header("anthropic-beta").expect("betas");
    assert!(betas.starts_with("claude-code-20250219,oauth-2025-04-20"));
    assert!(!betas.contains("context-1m"));
    let body = sent.json();
    let system = body["system"].as_array().expect("system");
    let billing = system[0]["text"].as_str().expect("billing line");
    assert!(billing.starts_with("x-anthropic-billing-header: cc_version="));
    assert!(
        !billing.contains("cch=00000"),
        "the attestation is filled in"
    );
    assert_eq!(system[1]["text"], claude::SYSTEM_INSTRUCTION);
    assert_eq!(system[2]["text"], "Translate Minecraft text into Korean.");
    assert_eq!(body["tools"][0]["name"], "_lookup");
    let user: Value =
        serde_json::from_str(body["metadata"]["user_id"].as_str().expect("user id")).expect("json");
    assert_eq!(user["account_uuid"], "acct-1");
    assert_eq!(user["device_id"].as_str().map(str::len), Some(64));
    // The new tokens were stored.
    assert_eq!(
        store.access_token("anthropic").await.expect("token").token,
        "sk-ant-oat01-new"
    );
}

#[tokio::test]
async fn cli_logins_are_used_in_place_and_written_back() {
    let mock =
        Mock::start(|_, _| anthropic_token_reply("sk-ant-oat01-rotated", "cli-refresh-2")).await;
    let home = tempfile::tempdir().expect("home");
    let data = tempfile::tempdir().expect("data");
    // Claude Code with CLAUDE_CONFIG_DIR, expired; Codex at its default path.
    let claude_dir = home.path().join("claude-config");
    std::fs::create_dir_all(&claude_dir).expect("mkdir");
    let claude_file = claude_dir.join(".credentials.json");
    std::fs::write(
        &claude_file,
        json!({
            "claudeAiOauth": {
                "accessToken": "sk-ant-oat01-cli",
                "refreshToken": "cli-refresh-1",
                "expiresAt": now_ms() - 1_000,
                "scopes": ["user:inference"],
                "subscriptionType": "max",
            },
            "mcpOAuth": {"server": {"token": "keep me"}},
        })
        .to_string(),
    )
    .expect("write");
    let codex_dir = home.path().join(".codex");
    std::fs::create_dir_all(&codex_dir).expect("mkdir");
    let codex_token = codex_access("acct-cli", 3600);
    std::fs::write(
        codex_dir.join("auth.json"),
        json!({"OPENAI_API_KEY": null, "tokens": {"access_token": codex_token, "refresh_token": "codex-r", "account_id": "acct-cli"}})
            .to_string(),
    )
    .expect("write");

    let claude_config = claude_dir.to_string_lossy().into_owned();
    let store = AuthStore::builder()
        .secrets(MemoryBackend::new())
        .data_dir(data.path())
        .home(Some(home.path().to_owned()))
        .env(env(&[("CLAUDE_CONFIG_DIR", &claude_config)]))
        .rule(rule_at("anthropic", &mock.base))
        .build()
        .expect("store");

    assert!(matches!(
        store.status("anthropic").active(),
        Some(SourceStatus::CliLogin {
            cli: "Claude Code",
            ..
        })
    ));
    let resolved = store.access_token("anthropic").await.expect("claude token");
    assert_eq!(resolved.token, "sk-ant-oat01-rotated");
    // The rotated grant went back into Claude Code's file, other keys intact.
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&claude_file).expect("read")).expect("json");
    let oauth = &document["claudeAiOauth"];
    assert_eq!(oauth["accessToken"], "sk-ant-oat01-rotated");
    assert_eq!(oauth["refreshToken"], "cli-refresh-2");
    assert!(oauth["expiresAt"].as_u64().expect("expiry") > now_ms() + 3_500_000);
    assert_eq!(oauth["subscriptionType"], "max");
    assert_eq!(document["mcpOAuth"]["server"]["token"], "keep me");

    // A fresh Codex login is used as it is, without a network call.
    let codex = store
        .access_token("openai-codex")
        .await
        .expect("codex token");
    assert_eq!(codex.token, codex_token);
    assert_eq!(codex.account_id.as_deref(), Some("acct-cli"));
    let status = store.status("openai-codex");
    assert!(matches!(
        status.active(),
        Some(SourceStatus::CliLogin { cli: "Codex CLI", email: Some(email), .. }) if email == "player@example.com"
    ));
    assert_eq!(mock.requests("/v1/oauth/token").len(), 1);

    // CODEX_HOME moves the file; without one at the new place there is no login.
    let elsewhere = home.path().join("codex-home");
    let moved = AuthStore::builder()
        .secrets(MemoryBackend::new())
        .data_dir(data.path())
        .home(Some(home.path().to_owned()))
        .env(env(&[("CODEX_HOME", &elsewhere.to_string_lossy())]))
        .build()
        .expect("store");
    assert!(matches!(
        moved.access_token("openai-codex").await,
        Err(AuthError::NotLoggedIn { .. })
    ));
}

#[tokio::test]
async fn api_keys_are_stored_but_the_environment_wins() {
    let dir = tempfile::tempdir().expect("temp dir");
    let secrets = MemoryBackend::new();
    let plain = store(dir.path(), &secrets, Vec::new());
    plain.set_api_key("deepseek", "  sk-stored  ").expect("set");
    assert_eq!(plain.api_key_providers().expect("list"), vec!["deepseek"]);
    assert_eq!(
        plain.api_key("deepseek").expect("key"),
        Some(("sk-stored".into(), KeySource::Stored))
    );
    let wire = plain
        .client("deepseek", "deepseek-v4-pro")
        .build()
        .expect("client")
        .wire_request(&Request {
            messages: vec![Message::User(UserContent::Text("hi".into()))],
            ..Request::default()
        })
        .expect("wire");
    assert!(
        wire.headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("authorization")
                && value == "Bearer sk-stored")
    );

    let with_env = AuthStore::builder()
        .secrets(secrets.clone())
        .data_dir(dir.path())
        .home(None)
        .env(env(&[("DEEPSEEK_API_KEY", "sk-env")]))
        .build()
        .expect("store");
    assert_eq!(
        with_env.api_key("deepseek").expect("key"),
        Some(("sk-env".into(), KeySource::Env("DEEPSEEK_API_KEY".into())))
    );

    assert!(plain.remove_api_key("deepseek").expect("remove"));
    assert!(!plain.remove_api_key("deepseek").expect("remove again"));
    assert!(plain.api_key_providers().expect("list").is_empty());
    assert!(secrets.names().is_empty());
}

#[test]
fn google_oauth_is_refused_and_antigravity_goes_through_agy() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path(), &MemoryBackend::new(), Vec::new());
    assert!(matches!(
        store.login_support("google-antigravity"),
        moru_llm::auth::LoginSupport::Unavailable { reason } if reason.contains("suspended")
    ));
    assert_eq!(
        store.login_support("antigravity-cli"),
        moru_llm::auth::LoginSupport::ViaCli { command: "agy" }
    );
    assert_eq!(
        store.login_support("google"),
        moru_llm::auth::LoginSupport::ApiKey
    );
    assert!(matches!(
        store.login_support("anthropic"),
        moru_llm::auth::LoginSupport::Subscription { .. }
    ));
    assert!(matches!(
        store.login_support("github-copilot"),
        moru_llm::auth::LoginSupport::Unavailable { .. }
    ));
}
