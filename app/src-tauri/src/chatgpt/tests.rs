use super::*;
use moru_llm::auth::secret::MemoryBackend;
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

    let auth = oauth::Authorization::start(Uuid::new_v4(), Some(CLIENT), None, false)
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

fn chatgpt(data: &std::path::Path, secrets: MemoryBackend, enabled: bool) -> ChatGpt {
    ChatGpt::with_store(
        enabled,
        data.to_path_buf(),
        Client::new(),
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
        app.login_manual(
            move |url| send.send(url).map_err(|_| "fixture browser closed".into()),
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
            .login_manual(
                move |_| send.send(()).map_err(|_| "fixture closed".into()),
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
        let (tokens, _) = Tokens::read(
            reply,
            1_900_000_000,
            "resource.invoke chatgpt.tokens.use.direct",
        );
        assert!(tokens.can_invoke());
        assert_eq!(tokens.refresh_after, 1_900_000_000);
    }
    let reply: TokenResponse = serde_json::from_value(serde_json::json!({
        "access_token": SECRET, "refresh_token": "test-rotation", "token_type": "Bearer",
        "expires_in": 3600, "scope": "openid profile"
    }))
    .unwrap();
    let (tokens, _) = Tokens::read(
        reply,
        1_900_000_000,
        "resource.invoke chatgpt.tokens.use.direct",
    );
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
    assert!(other.account().await.is_err());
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
    assert!(other.account().await.is_err());
}

#[tokio::test]
async fn disabled_runtime_does_not_open_browser_or_keychain() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    let chatgpt = chatgpt(dir.path(), secrets.clone(), false);
    assert!(!chatgpt.configured());
    assert_eq!(
        chatgpt
            .login_manual(|_| panic!("disabled browser"), None, true)
            .await
            .unwrap(),
        ChatGptAccount::Unavailable
    );
    assert!(chatgpt.grant().await.is_err());
    assert!(chatgpt.profiles().await.unwrap().is_empty());
    assert!(secrets.names().is_empty());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
