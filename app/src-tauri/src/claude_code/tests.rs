//! Claude Code played by the script moru-llm tests its runner with.

use std::os::unix::fs::PermissionsExt;

use futures_util::StreamExt;
use moru_agent::ModelClient;
use moru_llm::retry::{self, Flag};
use moru_llm::{Event, Message, Request, StopReason, UserContent};
use moru_translate::TranslationModel;
use tempfile::TempDir;
use tokio::sync::mpsc;

use super::*;
use crate::models::ApprovedClient;
use crate::models::plan::is_plan;

const PLAN: &str = r#"{ "loggedIn": true, "authMethod": "claude.ai", "email": "player@example.com",
    "orgName": "player@example.com's Organization", "subscriptionType": "pro" }"#;
const CONSOLE: &str = r#"{ "loggedIn": true, "authMethod": "oauth_token" }"#;
const SIGNED_OUT: &str = r#"{ "loggedIn": false, "authMethod": "none" }"#;

struct Fake(TempDir);

impl Fake {
    fn new(status: &str) -> Fake {
        let fake = Fake(tempfile::tempdir().unwrap());
        let script = include_str!("../../../../crates/moru-llm/src/claude_code/fake.sh");
        fake.program("claude", script);
        fake.put("version", "2.1.353 (Claude Code)\n");
        fake.put("status.json", status);
        fake.put(
            "status.txt",
            "Organization: Example House · 0f0e0d0c\nEmail: worker@example.com\n",
        );
        fake
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn put(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    fn program(&self, name: &str, script: &str) {
        self.put(name, script);
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// moru as it starts: with what an earlier start left in its folder.
    fn app(&self) -> Claude {
        let work = self.path("moru");
        // What the script itself runs, and nothing else that is installed.
        let path = std::env::join_paths([self.0.path(), Path::new("/usr/bin"), Path::new("/bin")]);
        let vars = vec![("PATH".into(), path.unwrap())];
        let pick = Pick::Program(self.path("claude"));
        let code = ClaudeCode::with_environment(&work, pick, vars, None);
        Claude::with(Some((work, code)))
    }

    /// Whether Claude Code was asked for an answer.
    fn answered(&self) -> bool {
        self.path("runs").exists()
    }

    async fn until(&self, name: &str) {
        for _ in 0..500 {
            if self.path(name).exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {name}");
    }
}

fn ask(case: &str) -> Request {
    Request {
        messages: vec![Message::User(UserContent::Text(format!(
            "Compass [[{case}]]"
        )))],
        ..Request::default()
    }
}

const HAIKU: &str = "claude-haiku-5-5";

async fn job(app: &Claude) -> Result<ApprovedClient, Problem> {
    let model = app.model(HAIKU).unwrap();
    let client = app.connect(model, Some(Effort::Low)).await?;
    Ok(ApprovedClient::ClaudeCode(Box::new(client)))
}

#[tokio::test(flavor = "multi_thread")]
async fn each_state_says_what_is_missing() {
    let fake = Fake::new(SIGNED_OUT);
    let app = fake.app();
    let out = app.account().await;
    assert_eq!(out.state, ClaudeState::SignedOut);
    assert_eq!(out.version.as_deref(), Some("2.1.353"));

    fake.put("version", "2.0.9 (Claude Code)\n");
    let old = app.account().await;
    assert_eq!(old.state, ClaudeState::TooOld);
    assert_eq!(
        (old.version.as_deref(), &*old.minimum),
        (Some("2.0.9"), "2.1.325")
    );

    fake.put("version", "2.1.353 (Claude Code)\n");
    fake.put("status.json", "Something else\n");
    let failed = app.account().await;
    assert_eq!(failed.state, ClaudeState::Failed);
    assert!(failed.detail.is_some());

    fs::remove_file(fake.path("claude")).unwrap();
    assert_eq!(app.account().await.state, ClaudeState::NotInstalled);
    assert_eq!(
        app.connect(app.model(HAIKU).unwrap(), None).await.err(),
        Some(NOT_INSTALLED)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_has_no_prices_and_a_bill_names_who_gets_it() {
    let fake = Fake::new(PLAN);
    let app = fake.app();
    // Nobody was asked yet: a price too many is better than one too few.
    assert!(rated(&app.model(HAIKU).unwrap()));
    let plan = app.account().await;
    assert_eq!(plan.state, ClaudeState::Ready);
    assert_eq!(
        (plan.pays, plan.plan.as_deref()),
        (Some(ClaudePays::Plan), Some("pro"))
    );
    assert!(is_plan(&app.model(HAIKU).unwrap()));
    // The next start knows it before it asks.
    assert!(is_plan(&fake.app().model(HAIKU).unwrap()));

    fake.put("status.json", CONSOLE);
    let billed = app.account().await;
    assert_eq!(billed.pays, Some(ClaudePays::Usage));
    assert_eq!(billed.organization.as_deref(), Some("Example House"));
    let model = app.model(HAIKU).unwrap();
    assert!(rated(&model) && !is_plan(&model));
    assert!(rated(&fake.app().model(HAIKU).unwrap()));
}

#[test]
fn only_models_with_a_known_price_and_their_full_name_are_taken() {
    let fake = Fake::new(PLAN);
    let app = fake.app();
    let ids: Vec<String> = app.models().into_iter().map(|model| model.id).collect();
    assert_eq!(ids, [HAIKU, "claude-sonnet-5-5", "claude-opus-5-5"]);
    for name in ["haiku", "claude-haiku-99", "gpt-6-luna", ""] {
        assert!(app.model(name).is_none(), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn work_begun_on_a_plan_never_becomes_a_bill() {
    let fake = Fake::new(PLAN);
    let app = fake.app();
    app.account().await;
    let model = app.model(HAIKU).unwrap();
    fake.put("status.json", CONSOLE);
    app.account().await;
    let refused = app.connect(model, None).await;
    assert_eq!(refused.err(), Some(ACCOUNT_CHANGED));
    assert!(!fake.answered());

    // A run that began with the bill in sight goes on when a plan pays now.
    let model = app.model(HAIKU).unwrap();
    fake.put("status.json", PLAN);
    app.account().await;
    let client = app.connect(model, None).await.unwrap();
    assert_eq!(client.ceiling_usd(&ask("ok")), 0.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_costs_what_the_account_pays() {
    for (status, free) in [(PLAN, true), (CONSOLE, false)] {
        let fake = Fake::new(status);
        let app = fake.app();
        app.account().await;
        let client = job(&app).await.unwrap();
        assert_eq!(client.id(), "claude-code/claude-haiku-5-5");
        assert!(client.batches().is_none());
        assert_eq!(client.ceiling_usd(&ask("ok")) == 0.0, free);
        let answer = client.complete(&ask("ok")).await;
        assert_eq!(answer.text(), r#"{"1": "나침반"}"#);
        assert_eq!(answer.usage.cost.total == 0.0, free);
        assert_eq!(answer.usage.output, 40);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_that_is_about_the_account_says_so_in_its_words() {
    let fake = Fake::new(PLAN);
    let app = fake.app();
    let client = job(&app).await.unwrap();
    for (case, cause) in [
        ("signed-out", "signin-expired: "),
        ("forbidden", "signin-not-eligible: "),
        ("no-model", "signin-model: "),
        ("too-old", "signin-too-old: "),
    ] {
        let refused = client.complete(&ask(case)).await;
        let text = refused.error_message.unwrap();
        assert!(text.starts_with(cause), "{text}");
        let id = refused.error_id.unwrap();
        assert!(
            retry::is(id, Flag::ACCOUNT_POLICY | Flag::AUTH_FAILED),
            "{text}"
        );
        // The same through a stream.
        let events: Vec<Event> = client.stream(&ask(case)).collect().await;
        let Some(Event::Error { message, .. }) = events.last() else {
            panic!("{:?}", events.last());
        };
        assert!(message.error_message.as_ref().unwrap().starts_with(cause));
    }
    // What the plan or the provider says is no matter of the sign-in.
    for case in ["window", "overloaded", "offline", "refusal"] {
        let refused = client.complete(&ask(case)).await;
        assert_eq!(refused.stop_reason, StopReason::Error);
        assert!(
            !refused.error_message.unwrap().starts_with("signin-"),
            "{case}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_opens_the_browser_and_ends_when_the_person_is_back() {
    let fake = Fake::new(SIGNED_OUT);
    let app = fake.app();
    assert_eq!(
        app.connect(app.model(HAIKU).unwrap(), None).await.err(),
        Some(NEEDS_SIGN_IN)
    );
    let (send, mut steps) = mpsc::unbounded_channel();
    let login = app.login(Some(Uuid::new_v4()), move |step| {
        let _ = send.send(step);
    });
    let person = async {
        assert_eq!(steps.recv().await, Some(ClaudeStep::Browser));
        fake.until("browser").await;
        assert_eq!(app.account().await.state, ClaudeState::SigningIn);
        let second = app.login(None, |_| panic!("one at a time")).await;
        assert_eq!(second.unwrap().state, ClaudeState::SigningIn);
        fake.put("came-back", PLAN);
    };
    let (account, ()) = tokio::join!(login, person);
    let account = account.unwrap();
    assert_eq!(account.state, ClaudeState::Ready);
    assert_eq!(account.email.as_deref(), Some("player@example.com"));
    assert!(is_plan(&app.model(HAIKU).unwrap()));

    // The answer in the browser was no, and Claude Code said why.
    fake.put("status.json", SIGNED_OUT);
    fake.put("login-fails", "Login failed: the code has expired\n");
    let failed = app.login(Some(Uuid::new_v4()), |_| {}).await.unwrap_err();
    assert_eq!(failed.cause, Cause::Failed);
    assert!(failed.text.contains("the code has expired"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_can_be_given_up_before_and_while_it_waits() {
    let fake = Fake::new(SIGNED_OUT);
    let app = fake.app();
    let early = Uuid::new_v4();
    assert_eq!(
        app.cancel(early).await.unwrap().state,
        ClaudeState::SignedOut
    );
    let account = app.login(Some(early), |_| panic!("cancelled")).await;
    assert_eq!(account.unwrap().state, ClaudeState::SignedOut);

    let id = Uuid::new_v4();
    let login = app.login(Some(id), |_| {});
    let person = async {
        fake.until("browser").await;
        app.cancel(id).await
    };
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(login, person)
    });
    let (login, cancelled) = ended.await.expect("a cancel does not wait for the browser");
    assert_eq!(login.unwrap().state, ClaudeState::SignedOut);
    assert_eq!(cancelled.unwrap().state, ClaudeState::SignedOut);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picked_program_is_used_only_when_it_is_claude_code() {
    let fake = Fake::new(PLAN);
    let app = fake.app();
    fake.program("chat", "#!/bin/sh\necho 'A chat window 1.0'\n");
    let wrong = app.choose(Some(fake.path("chat"))).await;
    assert_eq!(wrong.unwrap_err().cause, Cause::Failed);
    let missing = app.choose(Some(fake.path("nothing"))).await;
    assert_eq!(missing.unwrap_err(), NOT_INSTALLED);
    assert_eq!(
        app.account().await.state,
        ClaudeState::Ready,
        "the one before stays"
    );

    let other = Fake::new(CONSOLE);
    let picked = other.path("claude");
    let (kept, account) = app.choose(Some(picked.clone())).await.unwrap();
    assert_eq!(kept, picked.to_str().unwrap());
    assert_eq!(account.pays, Some(ClaudePays::Usage));
    assert_eq!(app.account().await.path.as_deref(), picked.to_str());

    // Looking again finds the terminal's.
    let (kept, account) = app.choose(None).await.unwrap();
    assert_eq!((&*kept, account.pays), ("", Some(ClaudePays::Plan)));
    assert_eq!(account.path.as_deref(), fake.path("claude").to_str());
}

#[tokio::test]
async fn an_app_without_the_persons_programs_offers_none() {
    let dir = tempfile::tempdir().unwrap();
    let app = Claude::new(false, dir.path(), "");
    assert!(!app.configured());
    assert_eq!(app.account().await.state, ClaudeState::Unavailable);
    let login = app.login(None, |_| panic!("nothing to sign in to")).await;
    assert_eq!(login.unwrap().state, ClaudeState::Unavailable);
    let model = app.model(HAIKU).unwrap();
    assert_eq!(app.connect(model, None).await.err(), Some(UNAVAILABLE));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
