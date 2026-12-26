use super::*;
use crate::jobs::fixtures::reply_to;
use crate::models::{ApprovedClient, plan};
use crate::signin::fake::{Fake, Reply, Seen, come_back, query};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moru_llm::auth::secret::MemoryBackend;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::LazyLock;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;
use tokio::time::{Duration, timeout};

const HOST: &str = "127.0.0.1:54321";
const CLIENT: &str = "oaiapp_fixture";
const SUBJECT: &str = "fixture-subject";
const SECRET: &str = "test-bearer-bundle";

// Synthetic RSA fixture with no usable OpenAI credential. The signing key was
// generated in memory and discarded, and only the public key and fixture remain.
const N: &str = "uhjSUO9Ww5G6ZCwTBNGQ4BECIjSAIoIQJEDVZSHAgCXywjzHDcDblJ0v0KuS3DTWzruiwqDqZJn507eyUUcCW0eQksabm0jgm1cMf8uHggXRBEkvfpdIEB4HgWIAhs37A8A6oxS9z8XT-opd7qodP43Xypyw9v--jVRx1a7nlEU_0jqkDIwobghYezSCqWY3xoKworlLuxxnVRbk_MkX2qHllrWOpV7u7BRDdKBRSQ89_iWlLPAFLnU-tuSOkU40dAtW1jKMq_uWzDkE6HF3jne3zqsnVhoKAw_QHrXDmAnP7EgVJkARPMrWfsChs344K5C03xcWA8NLfpsuc3Ms0w";
const SIGNED: &str = concat!(
    "eyJhbGciOiJSUzI1NiIsImtpZCI6ImZpeHR1cmUta2V5In0.",
    "eyJpc3MiOiJodHRwczovL2F1dGgub3BlbmFpLmNvbSIsInN1YiI6ImZpeHR1cmUtc3ViamVjdCIsImF1ZCI6Im9haWFwcF9maXh0dXJlIiwiZXhwIjoxOTAwMDAzNjAwLCJpYXQiOjE5MDAwMDAwMDAsIm5vbmNlIjoiZml4dHVyZS1ub25jZSIsImVtYWlsIjoiZml4dHVyZUBleGFtcGxlLmludmFsaWQiLCJlbWFpbF92ZXJpZmllZCI6dHJ1ZX0.",
    "h6Xvq8TBqbpewMgCeKcYG9j-256jGe39ddFBtDHwtEgZrjAdBSajjPe1SbFNfmGjdy3kGQW_v4JTTVdCTyTPfDeiew4XIA9xPRXt91WFuc-BGkIfunJgZcLWzGnZCPk4GpdvtHPTyLbA3wvR2b4rdGWrttqmaGNmMsmqsi_RfMr0_xoVEQDSS-JqsfC1fsnPXj3OUdQhGda3bDI59jwBE7-Yx30hrKyAHSqo7Ka7LUpVjpVmK1JBkkaUuTVkcyoCJGwxiWB6uPAuAXVvplFFaRtOKiH1cQqC6Mbx-nQY_mPY7xo7AFe0nMGHhx7TWiCAQGE2IyDaY63YUYBtw08XhA",
);

fn keys() -> oauth::KeySet {
    serde_json::from_value(serde_json::json!({"keys": [{
        "kty": "RSA", "kid": "fixture-key", "use": "sig", "alg": "RS256", "n": N, "e": "AQAB"
    }]}))
    .unwrap()
}

#[test]
fn accepts_only_a_signed_identity_for_the_returned_client_and_nonce() {
    let at = 1_900_000_001;
    let nonce = oauth::NonceProof::Initial("fixture-nonce");
    let identity = oauth::verify_with_keys(keys(), SIGNED, CLIENT, nonce, at)
        .unwrap_or_else(|_| panic!("synthetic RS256 identity failed verification"));
    assert_eq!(identity.subject, SUBJECT);
    assert_eq!(identity.label.as_deref(), Some("fixture@example.invalid"));
    assert!(oauth::verify_with_keys(keys(), SIGNED, "oaiapp_other", nonce, at).is_err());
    assert!(
        oauth::verify_with_keys(
            keys(),
            SIGNED,
            CLIENT,
            oauth::NonceProof::Initial("different"),
            at
        )
        .is_err()
    );
    assert!(oauth::verify_with_keys(keys(), SIGNED, CLIENT, nonce, identity.expires).is_err());
    assert!(
        oauth::verify_with_keys(
            keys(),
            SIGNED,
            CLIENT,
            oauth::NonceProof::Refresh("fixture-nonce"),
            at
        )
        .is_ok()
    );
    assert!(
        oauth::verify_with_keys(
            keys(),
            SIGNED,
            CLIENT,
            oauth::NonceProof::Refresh("different"),
            at
        )
        .is_err()
    );
    let mut tampered = SIGNED.to_owned();
    let signature = SIGNED.rfind('.').unwrap() + 1;
    tampered.replace_range(signature..signature + 1, "a");
    assert!(oauth::verify_with_keys(keys(), &tampered, CLIENT, nonce, at).is_err());
}

fn callback(query: &str, expected_client: Option<&str>) -> Option<CallbackResult> {
    let request = format!("GET /auth/callback?{query} HTTP/1.1\r\nHost: {HOST}");
    oauth::parse_callback(&request, HOST, "fresh", expected_client)
}

#[test]
fn callback_requires_exact_state_and_issued_client_without_trusting_granted_scope() {
    assert!(
        matches!(callback("state=fresh&code=demo&client_id=oaiapp_fixture&scope=untrusted", None),
        Some(CallbackResult::Code { code, client }) if code == "demo" && client == CLIENT)
    );
    assert!(
        matches!(callback("state=fresh&code=demo", Some(CLIENT)), Some(CallbackResult::Code { client, .. }) if client == CLIENT)
    );
    assert!(matches!(
        callback("state=fresh&error=access_denied", None),
        Some(CallbackResult::Denied)
    ));
    for query in [
        "state=stale&code=demo&client_id=oaiapp_fixture",
        "state=fresh&state=stale&code=demo&client_id=oaiapp_fixture",
        "state=fresh&code=demo&code=unexpected&client_id=oaiapp_fixture",
        "state=fresh&code=demo",
        "state=fresh&code=demo&client_id=dynamic_agent_client",
        "state=fresh&code=demo&client_id=oaiapp_fixture&iss=https%3A%2F%2Fexample.invalid",
        "state=stale&error=access_denied",
        "state=fresh&error=access_denied&code=demo&client_id=oaiapp_fixture",
    ] {
        assert!(callback(query, None).is_none());
    }
    assert!(callback("state=fresh&code=demo&client_id=oaiapp_other", Some(CLIENT)).is_none());
    assert!(
        oauth::parse_callback(
            "GET /auth/callback?state=fresh&code=demo HTTP/1.1\r\nHost: localhost:54321",
            HOST,
            "fresh",
            Some(CLIENT),
        )
        .is_none()
    );
}

#[tokio::test]
async fn only_a_validated_callback_can_close_its_browser_tab() {
    async fn request(port: u16, query: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        stream
            .write_all(
                format!("GET /auth/callback?{query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    let remote = Remote::new(Client::new());
    let auth = oauth::Authorization::start(&remote, Uuid::new_v4(), Some(CLIENT), None, false)
        .await
        .unwrap();
    let port = url::Url::parse(&auth.redirect_uri).unwrap().port().unwrap();
    let state = auth
        .url
        .query_pairs()
        .find(|(key, _)| key == "state")
        .unwrap()
        .1;
    let callback = tokio::spawn(auth.callback.wait());
    let wrong = request(port, "state=not-fresh&code=fixture-code").await;
    assert!(wrong.starts_with("HTTP/1.1 400 Bad Request"));
    assert!(!wrong.contains("window.close"));
    let right = request(port, &format!("state={state}&code=fixture-code")).await;
    assert!(right.starts_with("HTTP/1.1 200 OK"));
    assert!(right.contains("window.close()"));
    assert!(right.contains("close this tab if it stays open"));
    assert!(!right.contains("fixture-code") && !right.contains(state.as_ref()));
    let (headers, body) = right.split_once("\r\n\r\n").unwrap();
    assert!(headers.contains(&format!("Content-Length: {}\r\n", body.len())));
    assert!(matches!(
        callback.await.unwrap().unwrap(),
        CallbackResult::Code { .. }
    ));
}

fn chatgpt(data: &Path, secrets: MemoryBackend, enabled: bool) -> ChatGpt {
    ChatGpt::with_store(
        enabled,
        data.to_path_buf(),
        Remote::new(Client::new()),
        Arc::new(secrets),
    )
}

fn candidate(client: &str, subject: &str, generation: Uuid, sharing: bool) -> Candidate {
    let expiry = oauth::now() + 3600;
    Candidate {
        profile: None,
        client: client.to_owned(),
        identity: oauth::Identity {
            subject: subject.to_owned(),
            label: Some("fixture@example.invalid".into()),
            expires: expiry,
        },
        session: Session {
            generation,
            id_token: Arc::from("test-id-token"),
            nonce: "fixture-nonce".into(),
            identity_expires: expiry,
            tokens: Tokens {
                access: Some(Arc::from(SECRET)),
                refresh: None,
                expires: expiry,
                refresh_after: 0,
                scopes: if sharing {
                    "openid resource.invoke chatgpt.tokens.use.direct"
                } else {
                    "openid profile"
                }
                .to_owned(),
            },
            rotation: None,
        },
    }
}

async fn accept(chatgpt: &ChatGpt, candidate: Candidate) -> AccountResult {
    let mut state = chatgpt.0.state.lock().await;
    ChatGpt::accept(chatgpt.loaded(&mut state).await?, candidate).await
}

#[tokio::test]
async fn profile_selection_is_verified_and_logout_revokes_the_generation_not_other_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    let chatgpt = chatgpt(dir.path(), secrets, true);
    let first = Uuid::new_v4();
    assert_eq!(
        accept(&chatgpt, candidate(CLIENT, SUBJECT, first, true))
            .await
            .unwrap(),
        ChatGptAccount::Connected
    );
    let grant = chatgpt.grant_for(first).await.unwrap();
    let first_profile = Uuid::parse_str(&chatgpt.profiles().await.unwrap()[0].id).unwrap();
    let second = Uuid::new_v4();
    let mut mismatch = candidate(CLIENT, "not-the-same-subject", second, true);
    mismatch.profile = Some(first_profile);
    assert!(accept(&chatgpt, mismatch).await.is_err());
    assert!(chatgpt.grant_for(first).await.is_ok());
    assert_eq!(
        accept(&chatgpt, candidate("oaiapp_second", SUBJECT, second, false))
            .await
            .unwrap(),
        ChatGptAccount::NeedsConsent
    );
    timeout(Duration::from_secs(1), grant.cancelled())
        .await
        .unwrap();
    assert!(chatgpt.grant_for(first).await.is_err());
    assert!(chatgpt.grant().await.is_err());
    assert_eq!(chatgpt.logout().await.unwrap(), ChatGptAccount::SignedOut);
    let profiles = chatgpt.profiles().await.unwrap();
    assert_eq!(profiles.len(), 2);
    assert!(!profiles[0].active && profiles[1].active);
    assert_ne!(profiles[0].label, profiles[1].label);
    let view = serde_json::to_string(&profiles).unwrap();
    assert!(!view.contains(CLIENT) && !view.contains(SUBJECT) && !view.contains(SECRET));
    let state = chatgpt.0.state.lock().await;
    assert!(
        state.loaded.as_ref().unwrap().bundle.profiles[0]
            .session
            .is_some()
    );
}

#[tokio::test]
async fn cancellation_discards_a_late_verified_result() {
    let dir = tempfile::tempdir().unwrap();
    let chatgpt = chatgpt(dir.path(), MemoryBackend::new(), true);
    chatgpt.account().await.unwrap();
    let login = Arc::new(Login::new(None));
    lock(&chatgpt.0.attempts).active = Some(Arc::clone(&login));
    login.request_cancel();
    assert_eq!(chatgpt.account().await.unwrap(), ChatGptAccount::SigningIn);
    chatgpt
        .finish_login(
            &login,
            LoginResult::Candidate(Box::new(candidate(CLIENT, SUBJECT, Uuid::new_v4(), true))),
        )
        .await;
    assert_eq!(
        login.completion.wait().await.unwrap(),
        ChatGptAccount::SignedOut
    );
    assert_eq!(chatgpt.account().await.unwrap(), ChatGptAccount::SignedOut);
    assert!(chatgpt.profiles().await.unwrap().is_empty());
}

#[tokio::test]
async fn manual_reauthorization_omits_identity_hints_and_cancels_its_listener() {
    let dir = tempfile::tempdir().unwrap();
    let chatgpt = chatgpt(dir.path(), MemoryBackend::new(), true);
    accept(&chatgpt, candidate(CLIENT, SUBJECT, Uuid::new_v4(), false))
        .await
        .unwrap();
    let (send, receive) = oneshot::channel();
    let app = chatgpt.clone();
    let login = tokio::spawn(async move {
        app.start_login(
            move |url| send.send(url).map_err(|_| "fixture browser closed".into()),
            None,
            None,
            false,
        )
        .await
    });
    let url = timeout(Duration::from_secs(2), receive)
        .await
        .unwrap()
        .unwrap();
    let query = url
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    assert_eq!(url.host_str(), Some("auth.openai.com"));
    assert_eq!(
        query.get("client_id").map(|value| value.as_ref()),
        Some(CLIENT)
    );
    assert_eq!(
        query.get("prompt").map(|value| value.as_ref()),
        Some("consent")
    );
    assert!(
        query.contains_key("nonce")
            && query.contains_key("state")
            && query.contains_key("code_challenge")
    );
    assert!(!query.contains_key("id_token_hint") && !query.contains_key("login_hint"));
    let redirect = url::Url::parse(query.get("redirect_uri").unwrap()).unwrap();
    assert_eq!(redirect.host_str(), Some("127.0.0.1"));
    assert_eq!(redirect.path(), "/auth/callback");
    assert_eq!(
        chatgpt.cancel(Uuid::new_v4()).await.unwrap(),
        ChatGptAccount::SigningIn
    );
    let attempt = lock(&chatgpt.0.attempts).active.clone().unwrap();
    attempt.request_cancel();
    assert_eq!(login.await.unwrap().unwrap(), ChatGptAccount::NeedsConsent);
    let address = (std::net::Ipv4Addr::LOCALHOST, redirect.port().unwrap());
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn dropping_a_manual_login_abandons_only_its_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let chatgpt = chatgpt(dir.path(), MemoryBackend::new(), true);
    let (send, receive) = oneshot::channel();
    let inner = chatgpt.clone();
    let task = tokio::spawn(async move {
        inner
            .start_login(
                move |_| send.send(()).map_err(|_| "fixture closed".into()),
                None,
                None,
                false,
            )
            .await
    });
    timeout(Duration::from_secs(2), receive)
        .await
        .unwrap()
        .unwrap();
    let attempt = lock(&chatgpt.0.attempts).active.clone().unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(
        timeout(Duration::from_secs(2), attempt.completion.wait())
            .await
            .unwrap()
            .unwrap(),
        ChatGptAccount::SignedOut,
    );
    assert!(attempt.cancelled());
    assert!(lock(&chatgpt.0.attempts).active.is_none());
}

#[tokio::test]
async fn scoped_cancel_prevents_delayed_launch_and_closes_the_pending_callback_port() {
    let dir = tempfile::tempdir().unwrap();
    let chatgpt = chatgpt(dir.path(), MemoryBackend::new(), true);
    let stale = Uuid::new_v4();
    assert_eq!(
        chatgpt.cancel(stale).await.unwrap(),
        ChatGptAccount::SignedOut
    );
    assert_eq!(
        chatgpt
            .start_login(
                |_| panic!("cancelled attempt must not launch"),
                Some(stale),
                None,
                false,
            )
            .await
            .unwrap(),
        ChatGptAccount::SignedOut
    );

    let id = Uuid::new_v4();
    let (send, receive) = oneshot::channel();
    let (release, block) = std::sync::mpsc::channel();
    let app = chatgpt.clone();
    let login = tokio::spawn(async move {
        app.start_login(
            move |url| {
                let redirect = url
                    .query_pairs()
                    .find(|(name, _)| name == "redirect_uri")
                    .unwrap()
                    .1;
                let port = url::Url::parse(&redirect).unwrap().port().unwrap();
                send.send(port).unwrap();
                block
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(|error| error.to_string())
            },
            Some(id),
            None,
            false,
        )
        .await
    });
    let port = timeout(Duration::from_secs(2), receive)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        chatgpt.cancel(stale).await.unwrap(),
        ChatGptAccount::SigningIn
    );
    assert_eq!(chatgpt.logout().await.unwrap_err(), SIGNING_IN);
    assert_eq!(
        timeout(Duration::from_secs(2), chatgpt.cancel(id))
            .await
            .unwrap()
            .unwrap(),
        ChatGptAccount::SignedOut
    );
    let address = (std::net::Ipv4Addr::LOCALHOST, port);
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
    release.send(()).unwrap();
    assert_eq!(login.await.unwrap().unwrap(), ChatGptAccount::SignedOut);
}

#[test]
fn rotation_scope_and_timing_are_taken_from_the_token_response() {
    for earliest in [
        serde_json::json!(1_900_000_000),
        serde_json::json!("2030-03-17T17:46:40Z"),
    ] {
        let reply: TokenResponse = serde_json::from_value(serde_json::json!({
            "access_token": SECRET, "refresh_token": "test-rotation", "token_type": "Bearer",
            "expires_in": 3600, "earliest_refresh_at": earliest
        }))
        .unwrap();
        assert!(reply.validate(true).is_ok());
        // This computer's clock is ten minutes behind the server's.
        let arrival = Arrival {
            local: 1_899_999_400,
            server: 1_900_000_000,
        };
        let (tokens, _) = Tokens::read(reply, arrival, "resource.invoke chatgpt.tokens.use.direct");
        assert!(tokens.can_invoke());
        assert_eq!(tokens.expires, arrival.local + 3600);
        assert_eq!(tokens.refresh_after, arrival.local);
    }
    let reply: TokenResponse = serde_json::from_value(serde_json::json!({
        "access_token": SECRET, "refresh_token": "test-rotation", "token_type": "Bearer",
        "expires_in": 3600, "scope": "openid profile"
    }))
    .unwrap();
    let arrival = Arrival {
        local: 1_900_000_000,
        server: 1_900_000_000,
    };
    let (tokens, _) = Tokens::read(reply, arrival, "resource.invoke chatgpt.tokens.use.direct");
    assert!(!tokens.can_invoke());
}

#[tokio::test]
async fn storage_is_ciphertext_locked_and_reusable_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    let first = chatgpt(dir.path(), secrets.clone(), true);
    let generation = Uuid::new_v4();
    accept(&first, candidate(CLIENT, SUBJECT, generation, true))
        .await
        .unwrap();
    let (path, host) = {
        let state = first.0.state.lock().await;
        let loaded = state.loaded.as_ref().unwrap();
        (loaded.store.path().to_path_buf(), loaded.bundle.host)
    };
    let bytes = std::fs::read(&path).unwrap();
    for clear in [
        SECRET,
        SUBJECT,
        CLIENT,
        "fixture@example.invalid",
        "test-id-token",
    ] {
        assert!(
            !bytes
                .windows(clear.len())
                .any(|window| window == clear.as_bytes())
        );
    }
    let other = chatgpt(dir.path(), secrets.clone(), true);
    assert_eq!(other.account().await.unwrap_err().cause, Cause::InUse);
    drop(first);
    assert_eq!(other.account().await.unwrap(), ChatGptAccount::Connected);
    assert_eq!(other.grant().await.unwrap().generation(), generation);
    assert_eq!(
        other
            .0
            .state
            .lock()
            .await
            .loaded
            .as_ref()
            .unwrap()
            .bundle
            .host,
        host
    );
    drop(other);
    let mut tampered = bytes;
    *tampered.last_mut().unwrap() ^= 1;
    std::fs::write(path, tampered).unwrap();
    let other = chatgpt(dir.path(), secrets, true);
    assert_eq!(other.account().await.unwrap_err().cause, Cause::Storage);
}

#[tokio::test]
async fn disabled_runtime_does_not_open_browser_or_keychain() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    let chatgpt = chatgpt(dir.path(), secrets.clone(), false);
    assert!(!chatgpt.configured());
    assert_eq!(
        chatgpt
            .start_login(|_| panic!("disabled browser"), None, None, true)
            .await
            .unwrap(),
        ChatGptAccount::Unavailable
    );
    assert!(chatgpt.grant().await.is_err());
    assert!(chatgpt.profiles().await.unwrap().is_empty());
    assert!(secrets.names().is_empty());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

// --- Whole sign-ins against a loopback OpenAI.

/// Signs ID tokens with a key made for this run.
struct Signer {
    key: KeyPair,
    modulus: String,
}

static SIGNER: LazyLock<Signer> = LazyLock::new(|| {
    let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
    // PKCS#1: a header of nine bytes, the modulus, then the exponent 65537.
    let public = key.public_key().as_ref();
    assert_eq!((public.len(), &public[265..]), (270, &[2, 3, 1, 0, 1][..]));
    let modulus = URL_SAFE_NO_PAD.encode(&public[9..265]);
    Signer { key, modulus }
});

/// An ID token for the fixture account, good for five minutes from `issued`.
fn id_token(nonce: &str, issued: u64) -> String {
    let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let signed = format!(
        "{}.{}",
        part(json!({"alg": "RS256", "kid": "run-key"})),
        part(json!({
            "iss": "https://auth.openai.com", "aud": CLIENT, "sub": SUBJECT, "nonce": nonce,
            "iat": issued, "nbf": issued, "exp": issued + 300,
            "email": "fixture@example.invalid", "email_verified": true,
        }))
    );
    let mut signature = vec![0; SIGNER.key.public_modulus_len()];
    SIGNER
        .key
        .sign(
            &RSA_PKCS1_SHA256,
            &aws_lc_rs::rand::SystemRandom::new(),
            signed.as_bytes(),
            &mut signature,
        )
        .unwrap();
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
}

/// OpenAI's servers with a clock `skew` seconds from this computer's, which
/// they state when `dated`.
struct OpenAi {
    skew: i64,
    dated: bool,
    /// Seconds the first access token lasts.
    lifetime: u64,
    /// The nonce ID tokens repeat in place of the one that was asked for.
    nonce: Option<&'static str>,
    /// What becomes of the answer to a token request.
    tokens: fn(Reply) -> Reply,
    models: fn() -> Reply,
    responses: Box<dyn Fn(&Seen) -> Reply + Send + Sync>,
}

impl Default for OpenAi {
    fn default() -> Self {
        Self {
            skew: 0,
            dated: true,
            lifetime: 3600,
            nonce: None,
            tokens: |reply| reply,
            models: || {
                Reply::json(
                    200,
                    json!({"models": [{
                        "slug": "gpt-6-luna", "display_name": "GPT-6 Luna", "visibility": "list",
                        "supported_reasoning_levels": [{"effort": "low"}],
                    }]}),
                )
            },
            responses: Box::new(|_| not_eligible()),
        }
    }
}

fn not_eligible() -> Reply {
    Reply::json(
        403,
        json!({"error": {
            "code": "subscription_sharing_user_not_eligible",
            "message": "This user is not eligible.",
        }}),
    )
}

const TOKEN: &str = "/api/accounts/oauth/token";
const REVOKE: &str = "/api/accounts/oauth/revoke";

impl OpenAi {
    /// The servers, and a sign-in page that comes back with an approval.
    async fn start(self) -> (Fake, impl Fn(url::Url) -> Result<(), String> + Clone) {
        let asked = Arc::new(StdMutex::new(String::new()));
        let nonce = Arc::clone(&asked);
        let fake = Fake::start(move |request| {
            let now = oauth::now().checked_add_signed(self.skew).unwrap();
            let reply = match request.path.as_str() {
                TOKEN => {
                    let renewal = request.form()["grant_type"] == "refresh_token";
                    let (access, lifetime) = if renewal {
                        ("test-renewed", 3600)
                    } else {
                        (SECRET, self.lifetime)
                    };
                    (self.tokens)(Reply::json(
                        200,
                        json!({
                            "access_token": access, "refresh_token": "test-refresh",
                            "token_type": "Bearer", "expires_in": lifetime,
                            "scope": "openid offline_access resource.invoke chatgpt.tokens.use.direct",
                            "id_token": id_token(self.nonce.unwrap_or(&lock(&nonce)), now),
                        }),
                    ))
                }
                "/.well-known/jwks.json" => Reply::json(
                    200,
                    json!({"keys": [{
                        "kty": "RSA", "kid": "run-key", "use": "sig", "alg": "RS256",
                        "n": SIGNER.modulus, "e": "AQAB",
                    }]}),
                ),
                "/.well-known/openid-configuration" => Reply::json(
                    200,
                    json!({
                        "issuer": "https://auth.openai.com",
                        "revocation_endpoint": format!("{}{REVOKE}", request.origin),
                    }),
                ),
                REVOKE => Reply::json(200, json!({})),
                "/v1/models" => (self.models)(),
                "/v1/responses" => (self.responses)(&request),
                other => panic!("unexpected request: {other}"),
            };
            if self.dated { reply.served(now) } else { reply }
        })
        .await;
        (fake, move |page: url::Url| {
            *lock(&asked) = query(&page)["nonce"].clone();
            come_back(&page, &format!("code=fixture-code&client_id={CLIENT}"));
            Ok(())
        })
    }
}

/// An app of its own whose OpenAI is at `origin` and waits `wait` for the
/// browser.
fn connecting(
    data: &Path,
    secrets: impl SecretBackend + 'static,
    origin: &str,
    wait: u64,
) -> ChatGpt {
    let remote = Remote::at(
        crate::models::transport().unwrap(),
        origin,
        Duration::from_millis(wait),
    );
    ChatGpt::with_store(true, data.to_path_buf(), remote, Arc::new(secrets))
}

const PATIENT: u64 = 10_000;

async fn sign_in(
    chatgpt: &ChatGpt,
    launch: impl FnOnce(url::Url) -> Result<(), String> + Send + 'static,
) -> AccountResult {
    chatgpt
        .start_login(launch, Some(Uuid::new_v4()), None, false)
        .await
}

#[tokio::test]
async fn a_clock_ten_minutes_off_does_not_fail_a_sign_in() {
    // The answer is judged on the server's clock, which dated it, and what it
    // allows is timed on this computer's.
    for skew in [-600, 600] {
        let dir = tempfile::tempdir().unwrap();
        let openai = OpenAi {
            skew,
            ..OpenAi::default()
        };
        let (fake, approve) = openai.start().await;
        let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
        assert_eq!(
            sign_in(&chatgpt, approve).await.unwrap(),
            ChatGptAccount::Connected,
            "{skew}"
        );
        let models = chatgpt.catalog().await.unwrap();
        assert_eq!(models[0].id, "gpt-6-luna");
        let asked = fake.seen("/v1/models");
        assert_eq!(asked[0].bearer.as_deref(), Some(SECRET));
        assert_eq!(fake.seen(TOKEN).len(), 1, "a fresh token is not renewed");
        assert_eq!(chatgpt.logout().await.unwrap(), ChatGptAccount::SignedOut);
        assert_eq!(fake.seen(REVOKE)[0].form()["token"], "test-refresh");

        // Renewing goes by the same clocks.
        let dir = tempfile::tempdir().unwrap();
        let openai = OpenAi {
            skew,
            lifetime: 30,
            ..OpenAi::default()
        };
        let (fake, approve) = openai.start().await;
        let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
        sign_in(&chatgpt, approve).await.unwrap();
        for _ in 0..2 {
            assert!(chatgpt.catalog().await.is_ok(), "{skew}");
        }
        let asked = fake.seen("/v1/models");
        assert_eq!(asked[1].bearer.as_deref(), Some("test-renewed"));
        assert_eq!(fake.seen(TOKEN).len(), 2);
    }
}

#[tokio::test]
async fn a_wrong_clock_is_named_only_when_the_answer_is_not_dated() {
    let dir = tempfile::tempdir().unwrap();
    let openai = OpenAi {
        skew: 600,
        dated: false,
        ..OpenAi::default()
    };
    let (fake, approve) = openai.start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    let problem = sign_in(&chatgpt, approve).await.unwrap_err();
    assert_eq!(problem.cause, Cause::Clock);
    assert_eq!(chatgpt.account().await.unwrap(), ChatGptAccount::SignedOut);

    let dir = tempfile::tempdir().unwrap();
    let openai = OpenAi {
        nonce: Some("another-sign-in"),
        ..OpenAi::default()
    };
    let (fake, approve) = openai.start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    let problem = sign_in(&chatgpt, approve).await.unwrap_err();
    assert_eq!(problem.cause, Cause::Unverified);
    // Tokens nobody will use are handed back.
    assert_eq!(fake.seen(REVOKE).len(), 1);
}

#[tokio::test]
async fn cancelling_while_the_answer_is_checked_leaves_nobody_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let openai = OpenAi {
        tokens: |reply| reply.late(Duration::from_millis(100)),
        ..OpenAi::default()
    };
    let (fake, approve) = openai.start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    let id = Uuid::new_v4();
    let login = chatgpt.start_login(approve, Some(id), None, false);
    let cancel = async {
        while fake.seen(TOKEN).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        chatgpt.cancel(id).await
    };
    let (login, cancelled) = tokio::join!(login, cancel);
    assert_eq!(login.unwrap(), ChatGptAccount::SignedOut);
    assert_eq!(cancelled.unwrap(), ChatGptAccount::SignedOut);
    assert_eq!(fake.seen(REVOKE).len(), 1);
    assert!(chatgpt.profiles().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_sign_in_that_ends_without_an_account_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, _) = OpenAi::default().start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, 200);
    let denied = |page: url::Url| {
        come_back(&page, "error=access_denied");
        Ok(())
    };
    let problem = sign_in(&chatgpt, denied).await.unwrap_err();
    assert_eq!(problem.cause, Cause::Denied);
    assert!(String::from(problem).starts_with("signin-denied: "));
    // The page OpenAI shows when a plan or workspace is not let in never
    // comes back.
    let problem = sign_in(&chatgpt, |_| Ok(())).await.unwrap_err();
    assert_eq!(problem.cause, Cause::TimedOut);
    let problem = sign_in(&chatgpt, |_| Err("no browser".into()))
        .await
        .unwrap_err();
    assert_eq!(problem.cause, Cause::Browser);
    // Each ended for good: the next one starts.
    assert_eq!(chatgpt.account().await.unwrap(), ChatGptAccount::SignedOut);

    let other = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    let problem = sign_in(&other, |_| panic!("nothing to sign in to"))
        .await
        .unwrap_err();
    assert_eq!(problem.cause, Cause::InUse);
}

#[tokio::test]
async fn a_server_that_does_not_answer_is_not_a_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let openai = OpenAi {
        tokens: |_| Reply::json(503, json!({"error": "overloaded"})),
        ..OpenAi::default()
    };
    let (fake, approve) = openai.start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    let problem = sign_in(&chatgpt, approve).await.unwrap_err();
    assert_eq!(problem.cause, Cause::Network);
}

struct LockedKeychain;

impl SecretBackend for LockedKeychain {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Err("locked".into())
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Err("locked".into())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Err("locked".into())
    }
}

#[tokio::test]
async fn a_locked_keychain_stops_a_sign_in_and_a_cleared_one_starts_over() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, approve) = OpenAi::default().start().await;
    let locked = connecting(dir.path(), LockedKeychain, &fake.origin, PATIENT);
    let problem = sign_in(&locked, |_| panic!("nowhere to keep the answer"))
        .await
        .unwrap_err();
    assert_eq!(problem.cause, Cause::Keychain);
    drop(locked);

    let secrets = MemoryBackend::new();
    let first = connecting(dir.path(), secrets.clone(), &fake.origin, PATIENT);
    sign_in(&first, approve.clone()).await.unwrap();
    drop(first);
    for name in secrets.names() {
        secrets.delete(&name).unwrap();
    }
    let second = connecting(dir.path(), secrets, &fake.origin, PATIENT);
    assert_eq!(second.account().await.unwrap(), ChatGptAccount::SignedOut);
    assert_eq!(
        sign_in(&second, approve).await.unwrap(),
        ChatGptAccount::Connected
    );
}

#[tokio::test]
async fn an_account_openai_does_not_let_in_is_told_apart() {
    let dir = tempfile::tempdir().unwrap();
    let openai = OpenAi {
        models: not_eligible,
        ..OpenAi::default()
    };
    let (fake, approve) = openai.start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    sign_in(&chatgpt, approve).await.unwrap();
    let Err(problem) = chatgpt.catalog().await else {
        panic!("the list was refused")
    };
    assert_eq!(problem.cause, Cause::NotEligible);
    assert!(String::from(problem).starts_with("signin-not-eligible: "));
    // Signed in all the same: the account is fine, its plan is not let in.
    assert_eq!(chatgpt.account().await.unwrap(), ChatGptAccount::Connected);
}

#[tokio::test]
async fn a_translation_request_the_account_is_refused_for_says_why() {
    let dir = tempfile::tempdir().unwrap();
    // The models are listed, and none of them runs.
    let (fake, approve) = OpenAi::default().start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    sign_in(&chatgpt, approve).await.unwrap();
    let model = moru_llm::Model::unlisted(
        crate::models::CHATGPT_PROVIDER,
        "gpt-6-luna",
        moru_llm::Protocol::OpenAiResponses,
        "",
    );
    let client = chatgpt.connect(model, None).await.unwrap();
    let request = moru_llm::Request {
        messages: vec![moru_llm::Message::User(moru_llm::UserContent::from(
            "Compass",
        ))],
        ..moru_llm::Request::default()
    };
    for _ in 0..2 {
        let text = client.complete(&request).await.error_message.unwrap();
        assert!(text.starts_with("signin-not-eligible: "), "{text}");
        assert_eq!(text.matches("signin-").count(), 1, "{text}");
    }
    assert_eq!(
        fake.seen("/v1/responses").len(),
        1,
        "a refusal is not asked for again"
    );
}

fn answered(text: &str) -> Reply {
    Reply::events(&[json!({"type": "response.completed", "response": {
        "status": "completed",
        "output": [{"type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": text}]}],
        "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15},
    }})])
}

/// A job of two lines and nine pictures, with every call through the official
/// sign-in. Words always come back translated; `seen` answers a picture. How
/// many pictures were read and were not, and the lines' translations.
async fn job_with_pictures(seen: fn() -> Reply) -> (usize, usize, Vec<String>) {
    use moru_core::glossary::{LangPair, store::RunGlossary};
    use moru_translate::pictures::{Drawn, Readings};
    use moru_translate::*;

    let dir = tempfile::tempdir().unwrap();
    let openai = OpenAi {
        responses: Box::new(move |request| {
            let asked = request.json();
            match asked["input"][0]["content"].as_str() {
                None => seen(),
                Some(text) => {
                    let asked = json!({"messages": [{}, {"content": text}]});
                    answered(&reply_to(&asked, |row| format!("{} 번역", row.text)))
                }
            }
        }),
        ..OpenAi::default()
    };
    let (fake, approve) = openai.start().await;
    let chatgpt = connecting(dir.path(), MemoryBackend::new(), &fake.origin, PATIENT);
    sign_in(&chatgpt, approve).await.unwrap();
    let model = plan::chatgpt_model("gpt-6-luna");
    let client = ApprovedClient::ChatGpt(chatgpt.connect(model, None).await.unwrap());
    assert!(client.sees());

    let record = JobRecord {
        id: "seen".into(),
        modpack: "/maps/mill".into(),
        source: "en_us".into(),
        target: "ko_kr".into(),
        model: client.id(),
        options: JobOptions::default(),
        state: JobState::Running,
        pause: None,
        usage: UsageTotals::default(),
        created_ms: 1,
        updated_ms: 1,
    };
    let mut job = JobDir::create(dir.path(), record).unwrap();
    let lines = [
        ("gate", "North Gate"),
        ("mill", "The mill is closed today."),
    ];
    let files = [LaneFile {
        path: "kubejs/assets/mill/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "mill".into(),
        source: lines.map(|(key, text)| (key.into(), text.into())).into(),
        existing: Default::default(),
    }];
    let drawn: Vec<Drawn> = (0..9)
        .map(|n| Drawn {
            id: format!("poster-{n}"),
            file: "level.dat!/pictures".into(),
            key: format!("poster-{n}"),
            also: Vec::new(),
            width: 64,
            height: 64,
            image: Arc::new(|| moru_picture::Image {
                width: 64,
                height: 64,
                pixels: vec![[255; 4]; 64 * 64],
            }),
            coarse: true,
            place: "on the walls of the map \"Mill\"".into(),
            shown: Vec::new(),
        })
        .collect();
    let outcome = run_whole_job(
        &mut job,
        WholeRun {
            files: &files,
            scenes: &[],
            pictures: Pictures {
                drawn: &drawn,
                store: None,
                redraw: None,
            },
            pack: None,
            again: false,
            glossary: JobGlossary::Fresh {
                terms: RunGlossary::new(LangPair::new("en_us", "ko_kr"), Vec::new()),
                version: None,
            },
            store: None,
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy {
                backoff_base: Duration::from_millis(2),
                backoff_max: Duration::from_millis(8),
                ..TransportPolicy::default()
            },
        },
        Crew {
            translator: &client,
            terms: Some(&client),
            reviewer: Some(&client),
            merger: Some(&client),
            pictures: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.stop, Stop::Completed);
    let readings = Readings::load(&job).unwrap();
    let translated = outcome
        .entries
        .iter()
        .filter_map(|row| row.translated_text.clone());
    (
        readings.read.len(),
        readings.unread.len(),
        translated.collect(),
    )
}

#[tokio::test]
async fn whatever_a_picture_meets_the_words_are_translated() {
    let words = ["North Gate 번역", "The mill is closed today. 번역"];
    let ways: [(&str, fn() -> Reply); 7] = [
        ("400", || {
            Reply::json(400, json!({"error": {"code": "invalid_image"}}))
        }),
        ("404", || {
            Reply::json(404, json!({"error": {"message": "Not found"}}))
        }),
        ("413", || {
            Reply::json(413, json!({"error": {"message": "Too large"}}))
        }),
        ("500", || {
            Reply::json(500, json!({"error": {"message": "Internal"}}))
        }),
        ("empty", || answered("")),
        ("chatter", || answered("I can't see a picture here.")),
        ("not in the plan", || {
            Reply::json(
                403,
                json!({"error": {"code": "subscription_sharing_unsupported_capability"}}),
            )
        }),
    ];
    for (way, seen) in ways {
        let (read, unread, translated) = job_with_pictures(seen).await;
        assert_eq!((read, unread), (0, 9), "{way}");
        assert_eq!(translated, words, "{way}");
    }
    let (read, unread, translated) =
        job_with_pictures(|| answered(r#"{"about": "a poster", "pieces": []}"#)).await;
    assert_eq!((read, unread), (9, 0));
    assert_eq!(translated, words);
}
