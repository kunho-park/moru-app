//! Claude Code as moru runs it, played by `fake.sh`.

use std::os::unix::fs::symlink;

use nix::sys::signal::kill;
use nix::unistd::Pid;
use tempfile::TempDir;
use tokio::sync::{RwLock, RwLockReadGuard};

use super::*;
use crate::event::Event;
use crate::retry::{self, Flag};
use crate::types::{
    AssistantMessage, Effort, Message, Part, Request, StopReason, Tool, UserContent,
};

const PLAN: &str = r#"{
  "loggedIn": true,
  "authMethod": "claude.ai",
  "email": "person@example.com",
  "orgName": "Example House",
  "subscriptionType": "pro"
}"#;
const CONSOLE: &str = r#"{
  "loggedIn": true,
  "authMethod": "oauth_token",
  "loginExpiresAt": null
}"#;
const CONSOLE_TEXT: &str = "Profile: credentials-file · user_oauth · profile default\n\
    Organization: Example House · 0f0e0d0c-0000-4000-8000-000000000001\n\
    Email: person@example.com\n";
const SIGNED_OUT: &str = r#"{
  "loggedIn": false,
  "authMethod": "none"
}"#;

/// Only [`MOST_AT_ONCE`] run in this process; the test that counts them has
/// it to itself.
static ROOM: RwLock<()> = RwLock::const_new(());

struct Fake {
    dir: TempDir,
    code: ClaudeCode,
    _shared: Option<RwLockReadGuard<'static, ()>>,
}

impl Fake {
    async fn signed_in(status: &str) -> Fake {
        Fake {
            _shared: Some(ROOM.read().await),
            ..Fake::alone(status)
        }
    }

    fn alone(status: &str) -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("claude");
        stand_in("fake.sh", &program);
        let code = ClaudeCode::with_environment(
            dir.path().join("work"),
            Pick::Program(program),
            vec![
                ("PATH".into(), std::env::var_os("PATH").unwrap()),
                ("ANTHROPIC_API_KEY".into(), "somebody-elses".into()),
            ],
            None,
        );
        let fake = Fake {
            dir,
            code,
            _shared: None,
        };
        fake.put("version", "2.1.353 (Claude Code)\n");
        fake.put("status.json", status);
        fake.put("status.txt", CONSOLE_TEXT);
        fake
    }

    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(name)).ok()
    }

    async fn until(&self, name: &str) -> String {
        for _ in 0..500 {
            if let Some(text) = self.read(name).filter(|text| text.ends_with('\n')) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {name}");
    }

    /// The only run so far: one of its files.
    fn run(&self, name: &str) -> String {
        let mut runs = std::fs::read_dir(self.dir.path().join("runs")).unwrap();
        let run = runs.next().unwrap().unwrap().path();
        assert!(runs.next().is_none(), "one request, one run");
        std::fs::read_to_string(run.join(name)).unwrap()
    }

    async fn client(&self) -> Client {
        let account = self.code.status().await.account.unwrap();
        self.code.client(model("haiku").unwrap(), account)
    }

    async fn ask(&self, case: &str) -> AssistantMessage {
        self.client().await.complete(&ask(case)).await
    }
}

/// `script` of this folder as `program`. A link, as a file written here can't
/// be run while another test's new process still holds it open.
fn stand_in(script: &str, program: &Path) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/claude_code");
    symlink(folder.join(script), program).unwrap();
}

fn ask(case: &str) -> Request {
    Request {
        system: vec!["Translate into Korean.".into()],
        messages: vec![Message::User(UserContent::Text(format!(
            "Compass [[{case}]]"
        )))],
        max_tokens: Some(8_192),
        ..Request::default()
    }
}

fn alive(id: &str) -> bool {
    // A zombie waits for nobody but init, and runs nothing.
    let state = std::fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
    kill(Pid::from_raw(id.parse().unwrap()), None).is_ok() && !state.contains(") Z ")
}

async fn gone(ids: &str, within: Duration) {
    let deadline = Instant::now() + within;
    while ids.split_whitespace().any(alive) {
        assert!(Instant::now() < deadline, "{ids} still runs");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_comes_from_the_program_and_the_plan_pays() {
    let fake = Fake::signed_in(PLAN).await;
    let client = fake.client().await;
    assert_eq!(client.model().id, "claude-haiku-5-5");
    assert_eq!(client.ceiling_usd(&ask("ok")), 0.0);
    let mut stream = client.stream(&ask("ok"));
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event);
    }
    assert!(matches!(events.first(), Some(Event::Start)));
    assert!(events.iter().any(
        |event| matches!(event, Event::TextDelta { delta, .. } if delta == r#"{"1": "나침반"}"#)
    ));
    let Some(Event::Done { message, .. }) = events.last() else {
        panic!("{:?}", events.last());
    };
    assert_eq!(message.text(), r#"{"1": "나침반"}"#);
    assert_eq!(message.stop_reason, StopReason::Stop);
    let usage = &message.usage;
    assert_eq!(
        (
            usage.input,
            usage.output,
            usage.cache_read,
            usage.cache_write
        ),
        (120, 40, 2_000, 1_000)
    );
    assert_eq!(usage.cost.total, 0.0);

    // The texts of a pack go in a private file and through the pipe, not on
    // the command line for every program to see.
    let args = fake.run("args");
    assert!(!args.contains("Compass") && !args.contains("Translate"));
    assert_eq!(fake.run("system"), "Translate into Korean.");
    assert_eq!(fake.run("prompt"), "Compass [[ok]]");
    assert!(args.contains("--model\nclaude-haiku-5-5\n--effort\nlow\n"));
    assert!(args.contains("--tools\n\n") && args.contains("--setting-sources\n\n"));
    assert!(args.contains("--max-budget-usd\n0.000001\n"));
    let env = fake.run("env");
    for set in [
        "CLAUDE_CODE_DISABLE_ATTACHMENTS=1",
        // The answer, and what the lowest level thinks.
        "CLAUDE_CODE_MAX_OUTPUT_TOKENS=12288",
        "MAX_THINKING_TOKENS=0",
    ] {
        assert!(env.lines().any(|line| line == set), "{set}");
    }
    assert!(!env.contains("somebody-elses"));

    // Nothing of it stays but the empty folder it ran in.
    let empty = fake.dir.path().join("work/empty");
    assert_eq!(
        std::fs::canonicalize(fake.run("cwd").trim()).unwrap(),
        std::fs::canonicalize(&empty).unwrap()
    );
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
    let system = PathBuf::from(fake.run("system-path").trim());
    for _ in 0..200 {
        if !system.parent().unwrap().exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the turn's folder stays");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_console_sign_in_costs_what_claude_code_says() {
    let fake = Fake::signed_in(CONSOLE).await;
    let status = fake.code.status().await;
    let account = status.account.unwrap();
    assert_eq!(account.pays, Pays::Usage);
    assert_eq!(account.organization.as_deref(), Some("Example House"));
    assert_eq!(status.version, Some(Version(2, 1, 353)));
    assert_eq!(status.ignored, ["ANTHROPIC_API_KEY"]);
    let client = fake.client().await;
    assert!(client.ceiling_usd(&ask("ok")) > 0.0);
    let answer = client.complete(&ask("ok")).await;
    assert_eq!(answer.usage.cost.total, 0.000177);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chosen_level_and_an_earlier_exchange_go_along() {
    let fake = Fake::signed_in(PLAN).await;
    let client = fake.client().await.with_default_effort(Some(Effort::High));
    let mut turn = AssistantMessage::new(Protocol::ClaudeCode, PROVIDER, "claude-haiku-5-5");
    turn.content.push(crate::types::Block::Text {
        text: "나침반".into(),
        signature: None,
    });
    let request = Request {
        messages: vec![
            Message::User("Compass".into()),
            Message::Assistant(turn),
            Message::User("/give @p compass".into()),
        ],
        max_tokens: Some(1_000),
        ..Request::default()
    };
    assert_eq!(client.complete(&request).await.error_message, None);
    assert!(fake.run("args").contains("--effort\nhigh\n"));
    let env = fake.run("env");
    assert!(env.contains("CLAUDE_CODE_MAX_OUTPUT_TOKENS=17384\n"));
    assert!(!env.contains("MAX_THINKING_TOKENS"));
    assert_eq!(
        fake.run("prompt"),
        "<conversation>\n<user>\nCompass\n</user>\n<assistant>\n나침반\n</assistant>\n\
         </conversation>\n\n/give @p compass"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_looks_like_a_command_is_only_text() {
    let fake = Fake::signed_in(PLAN).await;
    let request = Request {
        messages: vec![Message::User("/compact [[ok]]".into())],
        ..Request::default()
    };
    fake.client().await.complete(&request).await;
    assert_eq!(fake.run("prompt"), "\n/compact [[ok]]");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_goes_through_the_pipe_with_the_text() {
    let fake = Fake::signed_in(PLAN).await;
    let picture = Part::Image {
        data: "QUJD".into(),
        mime_type: "image/png".into(),
    };
    let request = Request {
        messages: vec![Message::User(UserContent::Parts(vec![
            Part::Text("Compass [[ok]]".into()),
            picture,
        ]))],
        ..ask("ok")
    };
    let answer = fake.client().await.complete(&request).await;
    assert_eq!(answer.text(), r#"{"1": "나침반"}"#);
    let args = fake.run("args");
    assert!(args.contains("--input-format\nstream-json\n") && !args.contains("QUJD"));
    let said: serde_json::Value = serde_json::from_str(&fake.run("prompt")).unwrap();
    assert_eq!(
        said,
        serde_json::json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}},
            {"type": "text", "text": "Compass [[ok]]"},
        ]}})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_it_cannot_do_is_refused_before_it_runs() {
    let fake = Fake::signed_in(PLAN).await;
    let client = fake.client().await;
    let tool = Tool {
        name: "lookup".into(),
        description: String::new(),
        parameters: serde_json::json!({"type": "object"}),
        strict: None,
    };
    let answer = client
        .complete(&Request {
            tools: Some(vec![tool]),
            ..ask("ok")
        })
        .await;
    assert_eq!(answer.stop_reason, StopReason::Error);
    assert!(!fake.dir.path().join("runs").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_broke_off_is_read_from_its_second_start() {
    let fake = Fake::signed_in(PLAN).await;
    for (case, output) in [("broken-off", 40), ("without-events", 40), ("unpriced", 3)] {
        let answer = fake.ask(case).await;
        assert_eq!(answer.text(), r#"{"1": "나침반"}"#, "{case}");
        assert_eq!(answer.usage.output, output, "{case}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_with_the_persons_address_goes_nowhere() {
    let fake = Fake::signed_in(PLAN).await;
    let answer = fake.ask("names").await;
    assert_eq!(answer.stop_reason, StopReason::Error);
    assert!(retry::is(answer.error_id.unwrap(), Flag::CONTENT_BLOCKED));
    // Where the pack itself has it, it is a text like any other.
    let request = Request {
        messages: vec![Message::User("person@example.com [[names]]".into())],
        ..Request::default()
    };
    let answer = fake.client().await.complete(&request).await;
    assert_eq!(answer.error_message, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_stops_short_is_not_asked_for_again() {
    let fake = Fake::signed_in(PLAN).await;
    for case in ["cut", "goes-on"] {
        let cut = fake.ask(case).await;
        assert_eq!(cut.stop_reason, StopReason::Length, "{case}");
        assert_eq!(cut.text(), r#"{"1": "half of an ans"#, "{case}");
        assert_eq!((cut.usage.input, cut.usage.output), (120, 40), "{case}");
    }

    let refused = fake.ask("refusal").await;
    assert_eq!(refused.stop_reason, StopReason::Error);
    assert!(refused.error_message.unwrap().contains("Refusal"));

    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(fake.read("went-on"), None, "it went on by itself");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_goes_wrong_is_told_apart() {
    let fake = Fake::signed_in(PLAN).await;
    for (case, status, flag, refused) in [
        ("overloaded", Some(529), Flag::TRANSIENT, None),
        ("server-error", Some(500), Flag::TRANSIENT, None),
        ("throttled", Some(429), Flag::TRANSIENT, None),
        ("window", Some(429), Flag::USAGE_LIMIT, None),
        ("offline", None, Flag::TRANSIENT, None),
        ("dies", None, Flag::TRANSIENT, None),
        ("startup", None, Flag::TRANSIENT, None),
        ("too-long", Some(400), Flag::CONTEXT_OVERFLOW, None),
        (
            "signed-out",
            Some(401),
            Flag::AUTH_FAILED,
            Some(Refusal::SignedOut),
        ),
        (
            "forbidden",
            Some(403),
            Flag::ACCOUNT_POLICY,
            Some(Refusal::NotAllowed),
        ),
        (
            "no-model",
            Some(404),
            Flag::ACCOUNT_POLICY,
            Some(Refusal::Model),
        ),
        (
            "too-old",
            Some(426),
            Flag::ACCOUNT_POLICY,
            Some(Refusal::TooOld),
        ),
        (
            "flags",
            Some(426),
            Flag::ACCOUNT_POLICY,
            Some(Refusal::TooOld),
        ),
    ] {
        let answer = fake.ask(case).await;
        assert_eq!(answer.stop_reason, StopReason::Error, "{case}");
        assert_eq!(answer.error_status, status, "{case}");
        let id = answer.error_id.unwrap();
        assert!(retry::is(id, flag), "{case}: {}", retry::describe(id));
        assert_eq!(refusal(&answer), refused, "{case}");
        let text = answer.error_message.unwrap();
        assert_eq!(text.contains("usage limit"), case == "window", "{text}");
        let wait = retry::extract_retry_hint(None, Some(&text), None);
        if case == "window" {
            // The exact time it opens again, not the clock time in its words.
            let wait = wait.unwrap();
            assert!((5_390_000..=5_400_000).contains(&wait), "{wait}");
        } else {
            assert_eq!(wait, None, "{case}");
        }
        match case {
            "dies" => assert!(text.contains("Killed by something"), "{text}"),
            "startup" => assert!(text.contains("Configuration error"), "{text}"),
            _ => {}
        }
    }
    let credit = fake.ask("credit").await;
    assert_eq!(credit.error_status, Some(402));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_that_ran_out_waits_even_where_more_can_be_bought() {
    let fake = Fake::signed_in(PLAN).await;
    let client = fake.client().await;
    // Paid for already, so it is kept.
    let last = client.complete(&ask("overage")).await;
    assert_eq!(last.text(), r#"{"1": "나침반"}"#);
    let next = client.complete(&ask("ok")).await;
    assert_eq!(next.error_status, Some(429));
    let text = next.error_message.unwrap();
    assert!(text.contains("usage limit"), "{text}");
    assert!(retry::extract_retry_hint(None, Some(&text), None).unwrap() > 5_000_000);
    fake.run("prompt");

    // Who pays for every answer anyway has nothing to wait for.
    let fake = Fake::alone(CONSOLE);
    let client = fake.client().await;
    for case in ["overage", "ok"] {
        assert_eq!(client.complete(&ask(case)).await.error_message, None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_more_than_eight_run_at_once() {
    let _alone = ROOM.write().await;
    let fake = Fake::alone(PLAN);
    let client = fake.client().await;
    let request = ask("crowd");
    let answers = futures_util::future::join_all((0..20).map(|_| client.complete(&request))).await;
    for answer in answers {
        assert_eq!(answer.text(), r#"{"1": "나침반"}"#);
    }
    let peaks = fake.read("peaks").unwrap();
    let most = peaks.lines().map(|n| n.trim().parse().unwrap()).max();
    assert_eq!(most, Some(MOST_AT_ONCE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_answer_leaves_no_process() {
    let fake = Fake::signed_in(PLAN).await;
    let client = fake.client().await;
    for (case, within) in [
        ("hang", Duration::from_secs(2)),
        // One that does not listen is not asked twice.
        ("stubborn", Duration::from_secs(6)),
    ] {
        let stream = client.stream(&ask(case));
        let ids = fake.until("hanging").await;
        assert!(ids.split_whitespace().all(alive));
        drop(stream);
        gone(&ids, within).await;
        std::fs::remove_file(fake.dir.path().join("hanging")).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn work_begun_for_one_account_does_not_go_on_with_another() {
    let fake = Fake::signed_in(PLAN).await;
    let client = fake.client().await;
    assert_eq!(client.complete(&ask("ok")).await.error_message, None);
    // The plan's sign-in ran out, and Claude Code goes on with the Console's.
    for (now, refused) in [
        (CONSOLE, Some(Refusal::Switched)),
        (SIGNED_OUT, Some(Refusal::SignedOut)),
        (PLAN, None),
    ] {
        fake.put("status.json", now);
        let _ = fake.code.status().await;
        let answer = client.complete(&ask("ok")).await;
        assert_eq!(refusal(&answer), refused);
        assert_eq!(answer.error_message.is_some(), refused.is_some());
    }
    std::fs::remove_file(fake.dir.path().join("claude")).unwrap();
    let _ = fake.code.status().await;
    let answer = client.complete(&ask("ok")).await;
    assert_eq!(refusal(&answer), Some(Refusal::NotInstalled));
}

#[tokio::test]
async fn folders_a_crash_left_are_cleared_the_next_day() {
    let fake = Fake::signed_in(PLAN).await;
    let turns = fake.dir.path().join("work/turns");
    for (name, hours) in [("yesterday", 30), ("running", 1)] {
        std::fs::create_dir_all(turns.join(name)).unwrap();
        std::fs::write(turns.join(name).join("system.txt"), "").unwrap();
        let at = std::time::SystemTime::now() - Duration::from_secs(hours * 60 * 60);
        std::fs::File::open(turns.join(name))
            .unwrap()
            .set_modified(at)
            .unwrap();
    }
    let _ = fake.code.status().await;
    assert!(!turns.join("yesterday").exists() && turns.join("running").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_in_a_row_ask_once_who_is_signed_in() {
    let fake = Fake::signed_in(PLAN).await;
    let client = fake.client().await;
    for _ in 0..4 {
        client.complete(&ask("ok")).await;
    }
    assert_eq!(fake.read("asked").unwrap().lines().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_state_of_the_program_is_named() {
    let fake = Fake::signed_in(SIGNED_OUT).await;
    let account = async || fake.code.status().await.account;
    assert_eq!(account().await, Err(Trouble::SignedOut));

    fake.put("version", "2.1.41 (Claude Code)\n");
    let status = fake.code.status().await;
    assert_eq!(
        status.account,
        Err(Trouble::TooOld(Some(Version(2, 1, 41))))
    );
    assert!(status.program.is_some());

    fake.put("version", "claude 1.0: a chat window\n");
    assert!(matches!(account().await, Err(Trouble::Failed(_))));

    fake.put("version", "2.1.353 (Claude Code)\n");
    fake.put("status.json", "Something else\n");
    assert!(matches!(account().await, Err(Trouble::Failed(_))));

    let nowhere = ClaudeCode::with_environment(
        fake.dir.path().join("work"),
        Pick::Program(fake.dir.path().join("nothing")),
        Vec::new(),
        None,
    );
    let status = nowhere.status().await;
    assert_eq!(status.account, Err(Trouble::NotInstalled));
    assert_eq!(status.program, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_newest_copy_is_used_when_the_first_is_too_old() {
    let old = Fake::alone(PLAN);
    old.put("version", "2.0.9 (Claude Code)\n");
    let new = Fake::alone(PLAN);
    let path = std::env::join_paths(
        [old.dir.path().to_owned(), new.dir.path().to_owned()]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let code = ClaudeCode::with_environment(
        new.dir.path().join("work"),
        Pick::Installed,
        vec![("PATH".into(), path)],
        None,
    );
    let status = code.status().await;
    assert_eq!(
        status.program,
        Some(new.dir.path().join("claude").display().to_string())
    );
    assert!(status.account.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_waits_for_the_browser_and_can_be_given_up() {
    let fake = Fake::signed_in(SIGNED_OUT).await;
    let login = tokio::spawn({
        let code = fake.code.clone();
        async move { code.login().await }
    });
    let id = fake.until("browser").await;
    login.abort();
    gone(&id, Duration::from_secs(2)).await;
    assert_eq!(fake.code.status().await.account, Err(Trouble::SignedOut));

    std::fs::remove_file(fake.dir.path().join("browser")).unwrap();
    let login = tokio::spawn({
        let code = fake.code.clone();
        async move { code.login().await }
    });
    fake.until("browser").await;
    fake.put("came-back", PLAN);
    let account = login.await.unwrap().account.unwrap();
    assert_eq!(account.email.as_deref(), Some("person@example.com"));

    fake.put("status.json", SIGNED_OUT);
    fake.put("login-fails", "Login failed: the code has expired\n");
    let status = fake.code.login().await;
    assert_eq!(
        status.account,
        Err(Trouble::Failed("Login failed: the code has expired".into()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_code_inside_wsl_answers_and_ends_too() {
    let fake = Fake::signed_in(PLAN).await;
    let wsl = fake.dir.path().join("wsl.exe");
    stand_in("fake-wsl.sh", &wsl);
    let program = Program::Wsl {
        wsl,
        program: fake.dir.path().join("claude").display().to_string(),
    };
    let account = fake.code.account(&program).await.unwrap();
    assert_eq!(account.pays, Pays::Plan);
    let client = fake.code.client(model("haiku").unwrap(), account.clone());
    // The look finds this one from here on.
    let found = Found {
        program: Some(program),
        status: Status {
            program: None,
            version: None,
            ignored: Vec::new(),
            account: Ok(account),
        },
    };
    *fake.code.0.last.lock().await = Some((Instant::now(), found));

    let answer = client.complete(&ask("ok")).await;
    assert_eq!(answer.text(), r#"{"1": "나침반"}"#);
    assert_eq!(fake.run("system"), "Translate into Korean.");
    assert!(
        fake.run("env")
            .contains("CLAUDE_CODE_DISABLE_ATTACHMENTS=1\n")
    );

    let stream = client.stream(&ask("hang"));
    let ids = fake.until("hanging").await;
    drop(stream);
    gone(&ids, Duration::from_secs(2)).await;
    let id = ids.split_whitespace().next().unwrap();
    assert_eq!(fake.until("killed").await, format!("kill -TERM {id}\n"));
}
