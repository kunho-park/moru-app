use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moru_core::parsers::Entries;
use moru_llm::StopReason;
use moru_llm::auth::rules::{Login as Rule, Refresh, RuleValue, auth_rule};
use moru_llm::auth::secret::MemoryBackend;
use moru_llm::{Message, UserContent};
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneFile, PauseReason,
    StaticTerms, TranslationModel, TransportPolicy, run_job,
};
use serde_json::json;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

use super::*;
use crate::models::ApprovedClient;
use crate::signin::fake::{Fake, Reply, Seen, come_back};

const TOKEN: &str = "/oauth/token";
const USER_CODE: &str = "/api/accounts/deviceauth/usercode";
const DEVICE_TOKEN: &str = "/api/accounts/deviceauth/token";
const MODELS: &str = "/codex/models";
const RESPONSES: &str = "/codex/responses";
const REVOKE: &str = "/oauth/revoke";

/// An access token of `account`, told apart by `name`.
fn access(account: &str, name: &str) -> String {
    let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let claims = json!({
        "jti": name,
        "https://api.openai.com/auth": {"chatgpt_account_id": account, "chatgpt_plan_type": "Plus"},
        "https://api.openai.com/profile": {"email": "Player@example.invalid"},
    });
    format!("{}.{}.sig", part(json!({"alg": "none"})), part(claims))
}

fn tokens(access: &str, refresh: &str) -> Reply {
    Reply::json(
        200,
        json!({"access_token": access, "refresh_token": refresh, "expires_in": 864_000}),
    )
}

/// OpenAI as it answers a person whose sign-in works.
fn openai(request: &Seen) -> Reply {
    match request.path.as_str() {
        TOKEN => tokens(&access("acct-1", "first"), "refresh-1"),
        USER_CODE => Reply::json(
            200,
            json!({"device_auth_id": "device-1", "user_code": "ABCD-1234", "interval": "1"}),
        ),
        DEVICE_TOKEN => Reply::json(
            200,
            json!({"authorization_code": "device-code", "code_verifier": "verifier"}),
        ),
        MODELS => Reply::json(
            200,
            json!({"models": [
                {"slug": "gpt-6.2-sol", "display_name": "GPT-6.2-Sol", "visibility": "list", "priority": 2,
                 "supported_reasoning_levels": [{"effort": "low"}, {"effort": "high"}]},
                {"slug": "gpt-7-luna", "display_name": "GPT-7-Luna", "visibility": "list", "priority": 1,
                 "supported_reasoning_levels": [{"effort": "low"}], "context_window": 272_000},
                {"slug": "codex-auto", "display_name": "Auto", "visibility": "hide", "priority": 0},
            ]}),
        ),
        RESPONSES => Reply::events(&[
            json!({"type": "response.output_item.added", "item": {"type": "message", "id": "m1", "role": "assistant", "content": []}}),
            json!({"type": "response.content_part.added", "part": {"type": "output_text", "text": ""}}),
            json!({"type": "response.output_text.delta", "delta": "나침반"}),
            json!({"type": "response.output_item.done", "item": {"type": "message", "id": "m1", "role": "assistant",
                "content": [{"type": "output_text", "text": "나침반"}]}}),
            json!({"type": "response.completed", "response": {"id": "r1", "status": "completed",
                "usage": {"input_tokens": 12, "output_tokens": 3, "total_tokens": 15}}}),
        ]),
        REVOKE => Reply::json(200, json!({})),
        other => panic!("unexpected request: {other}"),
    }
}

/// moru-llm's sign-in rule with OpenAI at `origin` and the callback on
/// `port`; 0 takes any free one, since 1455 belongs to this computer.
fn store(data: &Path, secrets: impl SecretBackend + 'static, origin: &str, port: u16) -> AuthStore {
    let mut rule = auth_rule(CODEX_PROVIDER).unwrap().clone();
    let token = RuleValue::literal(format!("{origin}{TOKEN}"));
    let Some(Rule::OAuthCode(login)) = rule.login.as_mut() else {
        panic!("Codex signs in through the browser")
    };
    login.authorize_url = RuleValue::literal(format!("{origin}/oauth/authorize"));
    login.token.url = token.clone();
    login.callback.port = port;
    login.callback.redirect_uri = None;
    let Some(Refresh::Request(refresh)) = rule.refresh.as_mut() else {
        panic!("Codex renews its tokens")
    };
    refresh.token.url = token;
    AuthStore::builder()
        .secrets(AppKeychain(secrets))
        .data_dir(data.join("codex"))
        .home(None)
        .env(|_| None)
        .cli_logins(false)
        .http(crate::models::transport().unwrap())
        .rule(rule)
        .build()
        .unwrap()
}

fn codex_on(data: &Path, secrets: impl SecretBackend + 'static, origin: &str, port: u16) -> Codex {
    Codex::with(
        Some(store(data, secrets, origin, port)),
        crate::models::transport().unwrap(),
        origin.to_owned(),
        Duration::from_secs(10),
        Pacing {
            second: Duration::from_millis(5),
        },
    )
}

fn codex(data: &Path, secrets: &MemoryBackend, fake: &Fake) -> Codex {
    codex_on(data, secrets.clone(), &fake.origin, 0)
}

fn approve(page: Url) -> Result<(), String> {
    come_back(&page, "code=fixture-code");
    Ok(())
}

async fn sign_in(
    codex: &Codex,
    launch: impl FnOnce(Url) -> Result<(), String> + Send + 'static,
) -> AccountResult {
    codex
        .login(launch, Some(Uuid::new_v4()), false, |_| {})
        .await
}

fn connected() -> CodexAccount {
    CodexAccount {
        state: CodexState::Connected,
        email: Some("player@example.invalid".into()),
        plan: Some("plus".into()),
        unsaved: false,
    }
}

fn signed_out() -> CodexAccount {
    CodexState::SignedOut.into()
}

/// Steps as the window hears them.
fn steps() -> (
    impl Fn(CodexStep) + Send + Sync + 'static,
    UnboundedReceiver<CodexStep>,
) {
    let (send, steps) = mpsc::unbounded_channel();
    (
        move |step| {
            let _ = send.send(step);
        },
        steps,
    )
}

fn ask() -> Request {
    Request {
        messages: vec![Message::User(UserContent::from("Compass"))],
        ..Request::default()
    }
}

async fn job(codex: &Codex) -> Result<CodexClient, Problem> {
    codex
        .connect(plan::codex_model("gpt-7-luna"), Some(Effort::Low))
        .await
}

#[tokio::test]
async fn the_browser_signs_in_and_the_login_stays_in_the_keychain() {
    let fake = Fake::start(openai).await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    let app = codex(dir.path(), &secrets, &fake);
    assert_eq!(app.account().await.unwrap(), signed_out());
    let (step, mut heard) = steps();
    let account = app
        .login(approve, Some(Uuid::new_v4()), false, step)
        .await
        .unwrap();
    assert_eq!(account, connected());
    assert_eq!(heard.recv().await, Some(CodexStep::Browser));
    assert_eq!(fake.seen(TOKEN)[0].form()["code"], "fixture-code");
    // A new window reads the same login, from this app's own entry.
    let again = codex(dir.path(), &secrets, &fake);
    assert_eq!(again.account().await.unwrap(), connected());
    let entry = keychain_entry("login/openai-codex");
    assert_eq!(secrets.names(), [entry]);
    let shown = std::fs::read_dir(dir.path().join("codex"))
        .unwrap()
        .map(|file| std::fs::read_to_string(file.unwrap().path()).unwrap())
        .collect::<String>();
    assert!(!shown.contains("refresh-1") && !shown.contains(&access("acct-1", "first")));

    assert_eq!(app.logout().await.unwrap(), signed_out());
    assert_eq!(fake.seen(REVOKE)[0].json()["token"], "refresh-1");
    assert!(secrets.names().is_empty());
    assert_eq!(again.account().await.unwrap(), signed_out());
    assert_eq!(app.catalog().await.err(), Some(NEEDS_SIGN_IN));
}

#[tokio::test]
async fn signing_out_says_when_openai_did_not_confirm_it() {
    let fake = Fake::start(|request| match request.path.as_str() {
        REVOKE => Reply::json(503, json!({})),
        _ => openai(request),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    let app = codex(dir.path(), &secrets, &fake);
    sign_in(&app, approve).await.unwrap();
    assert_eq!(app.logout().await, Err(UNREVOKED));
    // It is gone from here all the same.
    assert_eq!(app.account().await.unwrap(), signed_out());
    assert!(secrets.names().is_empty());
}

/// A keychain that stops taking entries, as one that was locked meanwhile.
#[derive(Clone)]
struct Lockable(MemoryBackend, Arc<Mutex<bool>>);

impl SecretBackend for Lockable {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        self.0.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        if *lock(&self.1) {
            return Err("locked".into());
        }
        self.0.set(name, value)
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.delete(name)
    }
}

#[tokio::test]
async fn a_renewal_the_keychain_refuses_keeps_working_and_is_told() {
    let fake = Fake::start(|request| match request.path.as_str() {
        MODELS if request.bearer == Some(access("acct-1", "first")) => {
            Reply::json(401, json!({"detail": "expired"}))
        }
        TOKEN if request.form()["grant_type"] == "refresh_token" => {
            tokens(&access("acct-1", "second"), "refresh-2")
        }
        _ => openai(request),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let locked = Arc::new(Mutex::new(false));
    let secrets = Lockable(MemoryBackend::new(), Arc::clone(&locked));
    let app = codex_on(dir.path(), secrets, &fake.origin, 0);
    sign_in(&app, approve).await.unwrap();
    *lock(&locked) = true;
    assert!(app.catalog().await.is_ok());
    let told = CodexAccount {
        unsaved: true,
        ..connected()
    };
    assert_eq!(app.account().await.unwrap(), told);
    assert_eq!(
        job(&app).await.unwrap().complete(&ask()).await.text(),
        "나침반"
    );
    assert_eq!(fake.seen(TOKEN).len(), 2, "renewed once");
}

#[tokio::test]
async fn a_code_signs_in_when_the_browser_cannot_come_back() {
    let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let fake = Fake::start(openai).await;
    for (port, device) in [(port, false), (0, true)] {
        let dir = tempfile::tempdir().unwrap();
        let app = codex_on(dir.path(), MemoryBackend::new(), &fake.origin, port);
        let (step, mut heard) = steps();
        let account = app
            .login(
                |_| panic!("no page to open"),
                Some(Uuid::new_v4()),
                device,
                step,
            )
            .await
            .unwrap();
        assert_eq!(account, connected());
        assert_eq!(
            heard.recv().await,
            Some(CodexStep::Device {
                url: format!("{}/codex/device", fake.origin),
                code: "ABCD-1234".into(),
            })
        );
    }
}

#[tokio::test]
async fn an_attempt_cancels_at_every_stage_and_keeps_what_was_there() {
    /// Until `path` was asked for.
    async fn asked(fake: &Fake, path: &str) {
        while fake.seen(path).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let fake = Fake::start(|request| match request.path.as_str() {
        TOKEN => openai(request).late(Duration::from_secs(5)),
        // Nobody has entered the code yet.
        DEVICE_TOKEN => Reply::json(403, json!({})),
        _ => openai(request),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    let app = codex(dir.path(), &secrets, &fake);

    // Before it arrived: nothing opens.
    let early = Uuid::new_v4();
    assert_eq!(app.cancel(early).await.unwrap(), signed_out());
    let account = app.login(|_| panic!("cancelled"), Some(early), false, |_| {});
    assert_eq!(account.await.unwrap(), signed_out());

    // While the browser is open, the device code is out, and the answer is
    // exchanged.
    for (device, stage) in [
        (false, None),
        (true, Some(DEVICE_TOKEN)),
        (false, Some(TOKEN)),
    ] {
        let id = Uuid::new_v4();
        let (step, mut heard) = steps();
        let launch = move |page: Url| {
            if stage.is_some() {
                approve(page)?;
            }
            Ok(())
        };
        let login = app.login(launch, Some(id), device, step);
        let cancel = async {
            heard.recv().await.unwrap();
            if let Some(path) = stage {
                asked(&fake, path).await;
            }
            assert_eq!(app.account().await.unwrap().state(), CodexState::SigningIn);
            assert_eq!(app.logout().await, Err(SIGNING_IN));
            app.cancel(id).await
        };
        let ended = timeout(Duration::from_secs(2), async {
            tokio::join!(login, cancel)
        });
        let (login, cancelled) = ended.await.expect("a cancel does not wait for OpenAI");
        assert_eq!(login.unwrap(), signed_out(), "{stage:?}");
        assert_eq!(cancelled.unwrap(), signed_out(), "{stage:?}");
        assert!(secrets.names().is_empty());
    }

    // An account already there stays there.
    let fake = Fake::start(openai).await;
    let app = codex(dir.path(), &secrets, &fake);
    sign_in(&app, approve).await.unwrap();
    let id = Uuid::new_v4();
    let (step, mut heard) = steps();
    let login = app.login(|_| Ok(()), Some(id), false, step);
    let cancel = async {
        heard.recv().await.unwrap();
        app.cancel(id).await
    };
    let (login, _) = tokio::join!(login, cancel);
    assert_eq!(login.unwrap(), connected());
    assert!(app.catalog().await.is_ok());
}

#[tokio::test]
async fn a_sign_in_that_ends_without_an_account_says_why() {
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

    let fake = Fake::start(openai).await;
    let dir = tempfile::tempdir().unwrap();
    let app = codex(dir.path(), &MemoryBackend::new(), &fake);
    for (answer, expected) in [
        ("error=access_denied", DENIED),
        (
            "error=access_denied&error_description=missing_codex_entitlement",
            NOT_ELIGIBLE,
        ),
    ] {
        let launch = move |page: Url| {
            come_back(&page, answer);
            Ok(())
        };
        assert_eq!(sign_in(&app, launch).await, Err(expected));
    }
    let unopened = sign_in(&app, |_| Err("no browser".into())).await;
    assert_eq!(unopened, Err(NO_BROWSER));

    let slow = Codex::with(
        Some(store(dir.path(), MemoryBackend::new(), &fake.origin, 0)),
        reqwest::Client::new(),
        fake.origin.clone(),
        Duration::from_millis(50),
        Pacing::default(),
    );
    assert_eq!(sign_in(&slow, |_| Ok(())).await, Err(TIMED_OUT));

    let locked = codex_on(dir.path(), LockedKeychain, &fake.origin, 0);
    assert_eq!(sign_in(&locked, approve).await, Err(NO_KEYCHAIN));

    for (status, expected) in [(503, UNREACHABLE), (403, NOT_ELIGIBLE), (400, FAILED)] {
        let fake = Fake::start(move |_| Reply::json(status, json!({"error": {}}))).await;
        let app = codex(dir.path(), &MemoryBackend::new(), &fake);
        assert_eq!(sign_in(&app, approve).await, Err(expected), "{status}");
    }
    let nobody = codex_on(dir.path(), MemoryBackend::new(), "http://127.0.0.1:9", 0);
    assert_eq!(sign_in(&nobody, approve).await, Err(UNREACHABLE));
}

#[tokio::test]
async fn a_listed_model_answers_under_the_plan() {
    let fake = Fake::start(openai).await;
    let dir = tempfile::tempdir().unwrap();
    let app = codex(dir.path(), &MemoryBackend::new(), &fake);
    sign_in(&app, approve).await.unwrap();
    let models = app.catalog().await.unwrap();
    let ids: Vec<&str> = models.iter().map(|model| &*model.id).collect();
    assert_eq!(ids, ["gpt-7-luna", "gpt-6.2-sol"]);
    // A model this build has never heard of works from what the list says.
    assert_eq!(models[0].context_window, Some(272_000));

    let client = job(&app).await.unwrap();
    assert_eq!(client.model().name, "GPT-7-Luna");
    let answer = client.complete(&ask()).await;
    assert_eq!(answer.text(), "나침반");
    assert_eq!((answer.usage.input, answer.usage.cost.total), (12, 0.0));
    let sent = &fake.seen(RESPONSES)[0];
    assert_eq!(sent.bearer, Some(access("acct-1", "first")));
    assert_eq!(sent.json()["model"], "gpt-7-luna");
    assert_eq!(sent.json()["reasoning"]["effort"], "low");

    let events: Vec<Event> = futures_util::StreamExt::collect(client.stream(&ask())).await;
    assert!(matches!(events.first(), Some(Event::Start)));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::TextDelta { delta, .. } if delta == "나침반"))
    );
    assert!(
        matches!(events.last(), Some(Event::Done { message, .. }) if message.text() == "나침반")
    );

    for (id, effort) in [("gpt-6-luna", None), ("gpt-7-luna", Some(Effort::High))] {
        assert!(app.connect(plan::codex_model(id), effort).await.is_err());
    }
}

#[tokio::test]
async fn a_revoked_token_is_renewed_and_a_refused_one_asks_to_sign_in_again() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryBackend::new();
    for noticed in [MODELS, RESPONSES] {
        let fake = Fake::start(move |request| match request.path.as_str() {
            path if path == noticed && request.bearer == Some(access("acct-1", "first")) => {
                Reply::json(401, json!({"detail": "expired"}))
            }
            TOKEN if request.form()["grant_type"] == "refresh_token" => {
                assert_eq!(request.form()["refresh_token"], "refresh-1");
                tokens(&access("acct-1", "second"), "refresh-2")
            }
            _ => openai(request),
        })
        .await;
        let app = codex(dir.path(), &secrets, &fake);
        sign_in(&app, approve).await.unwrap();
        let client = job(&app).await.unwrap();
        assert_eq!(client.complete(&ask()).await.text(), "나침반", "{noticed}");
        assert_eq!(fake.seen(TOKEN).len(), 2, "renewed once");
        assert_eq!(app.account().await.unwrap(), connected());
    }

    // Signed out everywhere on ChatGPT's side.
    let fake = Fake::start(|request| match request.path.as_str() {
        TOKEN => Reply::json(401, json!({"error": {"code": "refresh_token_reused"}})),
        _ => Reply::json(401, json!({"detail": "expired"})),
    })
    .await;
    let app = codex(dir.path(), &secrets, &fake);
    assert_eq!(app.catalog().await.err(), Some(EXPIRED));
    let account = app.account().await.unwrap();
    assert_eq!(account.state(), CodexState::Expired);
    assert_eq!(account.email, connected().email, "whose login ran out");
    assert_eq!(app.catalog().await.err(), Some(EXPIRED));
    assert_eq!(fake.seen(TOKEN).len(), 1, "a refused login is not retried");
}

#[tokio::test]
async fn work_never_goes_on_with_another_account_or_after_signing_out() {
    let account = Arc::new(Mutex::new("acct-1"));
    let current = Arc::clone(&account);
    let fake = Fake::start(move |request| match request.path.as_str() {
        TOKEN => tokens(&access(*lock(&current), "token"), "refresh"),
        RESPONSES => openai(request).late(Duration::from_secs(5)),
        _ => openai(request),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let app = codex(dir.path(), &MemoryBackend::new(), &fake);
    sign_in(&app, approve).await.unwrap();
    let client = job(&app).await.unwrap();

    let question = ask();
    let call = timeout(Duration::from_secs(2), client.complete(&question));
    let out = async {
        while fake.seen(RESPONSES).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        app.logout().await
    };
    let (call, out) = tokio::join!(call, out);
    assert_eq!(out.unwrap(), signed_out());
    let stopped = call.expect("signing out stops a call that is out");
    assert_eq!(stopped.stop_reason, StopReason::Error);
    let next = client.complete(&question).await;
    assert_eq!(next.error_message, Some(NEEDS_SIGN_IN.into()));

    *lock(&account) = "acct-2";
    sign_in(&app, approve).await.unwrap();
    let other = client.complete(&question).await;
    assert_eq!(other.error_message, Some(ACCOUNT_CHANGED.into()));
    assert_eq!(fake.seen(RESPONSES).len(), 1, "nothing went out for it");
}

#[tokio::test]
async fn an_account_openai_does_not_let_in_is_told_apart() {
    let fake = Fake::start(|request| match request.path.as_str() {
        MODELS => Reply::json(
            403,
            json!({"detail": "Codex is turned off for this workspace"}),
        ),
        _ => openai(request),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let app = codex(dir.path(), &MemoryBackend::new(), &fake);
    sign_in(&app, approve).await.unwrap();
    assert_eq!(app.catalog().await.err(), Some(NOT_ELIGIBLE));
}

#[tokio::test]
async fn a_translation_request_the_account_is_refused_for_says_why() {
    let answer = Arc::new(Mutex::new((0, Value::Null)));
    let current = Arc::clone(&answer);
    let fake = Fake::start(move |request| match request.path.as_str() {
        RESPONSES => {
            let (status, body) = lock(&current).clone();
            Reply::json(status, body)
        }
        _ => openai(request),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let app = codex(dir.path(), &MemoryBackend::new(), &fake);
    sign_in(&app, approve).await.unwrap();
    let client = job(&app).await.unwrap();
    let model = "The 'gpt-7-luna' model is not supported when using Codex with a ChatGPT account.";
    for (status, body, cause) in [
        (
            403,
            json!({"detail": "Codex is turned off for this workspace"}),
            "signin-not-eligible: ",
        ),
        (401, json!({"detail": "revoked"}), "signin-expired: "),
        (400, json!({"detail": model}), "signin-model: "),
    ] {
        *lock(&answer) = (status, body);
        let refused = client.complete(&ask()).await;
        let text = refused.error_message.unwrap();
        assert!(text.starts_with(cause), "{text}");
        assert_eq!(refused.error_status, Some(status));
        let id = refused.error_id.unwrap();
        assert!(
            retry::is(id, Flag::ACCOUNT_POLICY | Flag::AUTH_FAILED),
            "{text}"
        );
        assert!(
            !retry::is(id, Flag::CONTENT_BLOCKED | Flag::TRANSIENT),
            "{text}"
        );
    }
    // What the plan or the text itself is refused for is no matter of the account.
    for (status, body) in [
        (
            429,
            json!({"error": {"type": "usage_limit_reached", "plan_type": "plus", "resets_in_seconds": 4981}}),
        ),
        (
            400,
            json!({"error": {"code": "invalid_prompt", "message": "flagged"}}),
        ),
    ] {
        *lock(&answer) = (status, body);
        let text = client.complete(&ask()).await.error_message.unwrap();
        assert!(!text.starts_with("signin-"), "{text}");
    }
}

#[tokio::test]
async fn a_job_waits_when_the_plan_refuses_it_and_keeps_only_why() {
    let answer = Arc::new(Mutex::new((0, Value::Null)));
    let current = Arc::clone(&answer);
    let fake = Fake::start(move |request| match request.path.as_str() {
        RESPONSES => {
            let (status, body) = lock(&current).clone();
            Reply::json(status, body)
        }
        _ => openai(request),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let app = codex(dir.path(), &MemoryBackend::new(), &fake);
    sign_in(&app, approve).await.unwrap();
    let client = ApprovedClient::Codex(job(&app).await.unwrap());
    let files = [LaneFile {
        path: "assets/demo/lang/en_us.json".into(),
        handler: "language".into(),
        namespace: "demo".into(),
        source: Entries::from([("item.demo.compass".to_owned(), "Compass".to_owned())]),
        existing: Entries::new(),
    }];
    for (id, status, body, reason, detail) in [
        (
            "workspace",
            403,
            json!({"detail": "Codex is turned off for this workspace"}),
            PauseReason::AccountRefused,
            "signin-not-eligible",
        ),
        (
            "window",
            429,
            json!({"error": {"type": "usage_limit_reached", "plan_type": "plus", "resets_in_seconds": 4981}}),
            PauseReason::Quota,
            "",
        ),
    ] {
        *lock(&answer) = (status, body);
        let mut job = JobDir::create(
            dir.path(),
            JobRecord {
                id: id.into(),
                modpack: "/packs/demo".into(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: client.id(),
                options: JobOptions::default(),
                state: JobState::Running,
                pause: None,
                usage: Default::default(),
                created_ms: 1,
                updated_ms: 1,
            },
        )
        .unwrap();
        let run = JobRun {
            files: &files,
            model: &client,
            terms: &StaticTerms::default(),
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy::default(),
        };
        let outcome = run_job(&mut job, run).await.unwrap();
        assert_eq!(outcome.stats.failed_entries, 0, "{:?}", outcome.entries);
        let pause = job.record.pause.expect("the job waits");
        assert_eq!((pause.reason, &*pause.detail), (reason, detail));
        assert_eq!(pause.resume_at_ms.is_some(), reason == PauseReason::Quota);
    }
}

#[tokio::test]
async fn a_host_without_a_keychain_offers_no_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let app = Codex::new(false, dir.path(), reqwest::Client::new());
    assert!(!app.configured());
    let unavailable = CodexAccount::from(CodexState::Unavailable);
    assert_eq!(app.account().await.unwrap(), unavailable);
    let login = sign_in(&app, |_| panic!("nothing to sign in to")).await;
    assert_eq!(login.unwrap(), unavailable);
    assert_eq!(app.logout().await.unwrap(), unavailable);
    assert_eq!(app.catalog().await.err(), Some(UNAVAILABLE));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
