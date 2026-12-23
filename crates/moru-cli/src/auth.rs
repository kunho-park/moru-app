//! `moru auth`: sign in, sign out, and see which credential each provider
//! would use.

use std::fmt::Write as _;
use std::io::{BufRead, IsTerminal, Write};
use std::process::ExitCode;

use clap::Subcommand;
use moru_llm::auth::{
    AuthPrompt, AuthStore, LoginOptions, LoginSupport, NEVER_EXPIRES, ProviderStatus, SourceStatus,
};
use moru_llm::claude_code::{self, Account, ClaudeCode, Pays, Pick, Status};
use tokio::sync::mpsc;

#[derive(Subcommand)]
pub enum AuthCommand {
    /// Sign in: a browser or device-code login for subscriptions
    /// (openai-codex = ChatGPT, xai-oauth, …), the installed Claude Code's
    /// own login (claude-code), or an API key read from stdin for everything
    /// else.
    Login {
        provider: String,
        /// Store an API key (read from stdin) even if the provider has a
        /// subscription login.
        #[arg(long)]
        api_key: bool,
        /// Use the device-code login instead of the browser callback.
        #[arg(long)]
        device: bool,
        /// Print the sign-in URL instead of opening a browser.
        #[arg(long)]
        no_browser: bool,
    },
    /// Forget moru's login and stored API key for a provider.
    Logout { provider: String },
    /// Which credential each provider would use.
    Status { provider: Option<String> },
}

pub fn run(command: AuthCommand) -> Result<ExitCode, String> {
    let store = AuthStore::open().map_err(|error| error.to_string())?;
    match command {
        AuthCommand::Login { provider, .. } if provider == claude_code::PROVIDER => {
            let code = installed(&store);
            eprintln!("Claude Code opens the browser to sign in.");
            let status = runtime()?.block_on(code.login());
            status.account.as_ref().map_err(ToString::to_string)?;
            println!("{}", describe_claude_code(&status));
            Ok(ExitCode::SUCCESS)
        }
        AuthCommand::Login {
            provider,
            api_key,
            device,
            no_browser,
        } => login(&store, &provider, api_key, device, no_browser),
        AuthCommand::Logout { provider } if provider == claude_code::PROVIDER => {
            println!("Claude Code keeps its own login: `claude auth logout` ends it everywhere.");
            Ok(ExitCode::SUCCESS)
        }
        AuthCommand::Logout { provider } => logout(&store, &provider),
        AuthCommand::Status { provider } => {
            let claude = provider
                .as_deref()
                .is_none_or(|provider| provider == claude_code::PROVIDER)
                .then(|| describe_claude_code(&installed(&store).status_blocking()));
            let statuses = match provider {
                Some(provider) if provider == claude_code::PROVIDER => Vec::new(),
                Some(provider) => vec![store.status(&provider)],
                None => store.statuses(),
            };
            print!("{}", render_status(&statuses, now_ms()));
            if let Some(claude) = claude {
                println!("{}  {claude}", claude_code::PROVIDER);
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn installed(store: &AuthStore) -> ClaudeCode {
    ClaudeCode::new(
        store.data_dir().join(claude_code::PROVIDER),
        Pick::Installed,
    )
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("starting the async runtime: {error}"))
}

/// Whose money or whose plan Claude Code's answers use.
pub(crate) fn who_pays(account: &Account) -> String {
    let who = account.email.as_deref().unwrap_or("this sign-in");
    match account.pays {
        Pays::Plan => format!(
            "Claude Code: the {} plan of {who}",
            account.plan.as_deref().unwrap_or("Claude")
        ),
        Pays::Usage => format!(
            "Claude Code: every answer costs money, billed to {}",
            account.organization.as_deref().unwrap_or(who)
        ),
    }
}

fn describe_claude_code(status: &Status) -> String {
    let mut line = match &status.account {
        Ok(account) => who_pays(account),
        Err(trouble) => trouble.to_string(),
    };
    if let Some(version) = status.version.filter(|_| status.account.is_ok()) {
        let _ = write!(line, " ({version})");
    }
    if !status.ignored.is_empty() {
        let _ = write!(line, "; not used: {}", status.ignored.join(", "));
    }
    line
}

fn login(
    store: &AuthStore,
    provider: &str,
    api_key: bool,
    device: bool,
    no_browser: bool,
) -> Result<ExitCode, String> {
    let support = store.login_support(provider);
    if api_key || support == LoginSupport::ApiKey {
        return store_api_key(store, provider);
    }
    match support {
        LoginSupport::Subscription { .. } => {}
        LoginSupport::ViaCli { command } => {
            println!(
                "{provider} signs in through its official `{command}` CLI: run `{command}` and sign in there, and moru uses that login."
            );
            print!("{}", render_status(&[store.status(provider)], now_ms()));
            return Ok(ExitCode::SUCCESS);
        }
        LoginSupport::Unavailable { reason } => {
            return Err(format!("cannot sign in to `{provider}`: {reason}"));
        }
        LoginSupport::ApiKey => unreachable!("handled above"),
    }

    let interactive = std::io::stdin().is_terminal();
    let manual_input = interactive.then(|| {
        let (sender, receiver) = mpsc::unbounded_channel();
        // Blocks on stdin for the rest of the process; the login ends the
        // process either way.
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        receiver
    });
    let options = LoginOptions {
        on_auth: Box::new(move |prompt: &AuthPrompt| {
            let mut stderr = std::io::stderr();
            let _ = writeln!(stderr, "Open this page to sign in:\n\n  {}\n", prompt.url);
            if let Some(instructions) = &prompt.instructions {
                let _ = writeln!(stderr, "{instructions}");
            }
            if interactive && prompt.user_code.is_none() {
                let _ = writeln!(
                    stderr,
                    "If the browser cannot reach this machine, paste the address it ends on (or the code) here."
                );
            }
            if !no_browser {
                open_browser(&prompt.url);
            }
        }),
        on_progress: Box::new(|message: &str| eprintln!("… {message}")),
        manual_input,
        prefer_device: device,
        ..LoginOptions::default()
    };
    let summary = runtime()?
        .block_on(store.login(provider, options))
        .map_err(|error| error.to_string())?;
    let who = summary
        .email
        .or(summary.account_id)
        .map(|who| format!(" as {who}"))
        .unwrap_or_default();
    println!("Signed in to {provider}{who}.");
    Ok(ExitCode::SUCCESS)
}

fn store_api_key(store: &AuthStore, provider: &str) -> Result<ExitCode, String> {
    if std::io::stdin().is_terminal() {
        eprint!("API key for {provider} (shown as you type, then Enter): ");
        let _ = std::io::stderr().flush();
    }
    let mut key = String::new();
    std::io::stdin()
        .read_line(&mut key)
        .map_err(|error| format!("reading the key: {error}"))?;
    store
        .set_api_key(provider, &key)
        .map_err(|error| error.to_string())?;
    println!("Stored the {provider} API key in the system keychain.");
    if let Some(var) = store
        .env_vars(provider)
        .into_iter()
        .find(|var| std::env::var(var).is_ok_and(|value| !value.trim().is_empty()))
    {
        println!("{var} is set and still takes precedence.");
    }
    Ok(ExitCode::SUCCESS)
}

fn logout(store: &AuthStore, provider: &str) -> Result<ExitCode, String> {
    let login = store
        .login_meta(provider)
        .map_err(|error| error.to_string())?
        .is_some();
    let ended = runtime()?
        .block_on(store.sign_out(provider))
        .map_err(|error| error.to_string())?;
    let key = store
        .remove_api_key(provider)
        .map_err(|error| error.to_string())?;
    match (login, key) {
        (true, true) => println!("Removed the {provider} login and API key."),
        (true, false) => println!("Removed the {provider} login."),
        (false, true) => println!("Removed the {provider} API key."),
        (false, false) => println!("moru had no login or API key for {provider}."),
    }
    if !ended {
        println!(
            "{provider} did not confirm the sign-out: end the session in that account's own settings."
        );
    }
    if let Some(SourceStatus::CliLogin { cli, path, .. }) = store.status(provider).active() {
        println!(
            "{cli}'s own login ({}) is still used; sign out in {cli} to stop that.",
            path.display()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn open_browser(url: &str) {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut command = std::process::Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// `expires in 2h 5m`, `expired` …
fn expiry(expires_ms: u64, now_ms: u64) -> Option<String> {
    if expires_ms == 0 {
        return None;
    }
    if expires_ms >= NEVER_EXPIRES {
        return Some("no expiry".into());
    }
    if expires_ms <= now_ms {
        return Some("expired, refreshed on next use".into());
    }
    let minutes = (expires_ms - now_ms) / 60_000;
    Some(match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, minutes) => format!("expires in {minutes}m"),
        (0, hours, minutes) => format!("expires in {hours}h {minutes}m"),
        (days, hours, _) => format!("expires in {days}d {hours}h"),
    })
}

fn describe(source: &SourceStatus, now_ms: u64) -> String {
    let details = |parts: Vec<Option<String>>| {
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join(", "))
        }
    };
    match source {
        SourceStatus::Env { var } => format!("environment variable {var}"),
        SourceStatus::StoredKey => "API key in the keychain".into(),
        SourceStatus::Login {
            email,
            account_id,
            expires_ms,
            refused,
        } => format!(
            "moru login{}",
            details(vec![
                email.clone().or_else(|| account_id.clone()),
                if *refused {
                    Some("expired, sign in again".into())
                } else {
                    expiry(*expires_ms, now_ms)
                }
            ])
        ),
        SourceStatus::CliLogin {
            cli,
            path,
            email,
            expires_ms,
        } => format!(
            "{cli} login{} at {}",
            details(vec![email.clone(), expiry(*expires_ms, now_ms)]),
            path.display()
        ),
        SourceStatus::Agy(status) => match (&status.binary, status.signed_in()) {
            (None, _) => {
                "agy is not installed (https://antigravity.google/docs/cli/install)".into()
            }
            (Some(path), true) => format!("agy at {} (signed in)", path.display()),
            (Some(path), false) => {
                format!("agy at {} (not signed in: run `agy`)", path.display())
            }
        },
        SourceStatus::Keyless => "no key needed".into(),
    }
}

fn hint(status: &ProviderStatus) -> String {
    let provider = &status.provider;
    match &status.support {
        LoginSupport::Subscription { flow } => {
            format!("not signed in: `moru auth login {provider}` ({flow})")
        }
        LoginSupport::ApiKey => format!("no key: `moru auth login {provider}` stores one"),
        LoginSupport::ViaCli { command } => format!("sign in with `{command}`"),
        LoginSupport::Unavailable { reason } => format!("unavailable: {reason}"),
    }
}

/// One line per provider: the credential in use, then the ones behind it.
pub fn render_status(statuses: &[ProviderStatus], now_ms: u64) -> String {
    let width = statuses
        .iter()
        .map(|status| status.provider.len())
        .max()
        .unwrap_or(0)
        .max(8);
    let mut out = String::new();
    for status in statuses {
        let active = status.active();
        let headline = match active {
            Some(source) => describe(source, now_ms),
            None => match status.sources.first() {
                // agy present but signed out, or missing: say so, then how.
                Some(source) => format!("{}; {}", describe(source, now_ms), hint(status)),
                None => hint(status),
            },
        };
        let _ = writeln!(out, "{:<width$}  {headline}", status.provider);
        for source in &status.sources {
            if Some(source) != active && status.active().is_some() {
                let _ = writeln!(out, "{:<width$}    also: {}", "", describe(source, now_ms));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use moru_llm::auth::OAuthCredentials;
    use moru_llm::auth::secret::MemoryBackend;

    #[test]
    fn status_lists_each_providers_credential() {
        let data = tempfile::tempdir().expect("data dir");
        let home = tempfile::tempdir().expect("home");
        // Codex CLI signed in at its default place.
        let codex = home.path().join(".codex");
        std::fs::create_dir_all(&codex).expect("mkdir");
        let claims = serde_json::json!({
            "exp": 4_102_444_800u64,
            "https://api.openai.com/profile": {"email": "player@example.com"},
        });
        let token = format!("e30.{}.sig", base64_url(claims.to_string().as_bytes()));
        std::fs::write(
            codex.join("auth.json"),
            serde_json::json!({"tokens": {"access_token": token, "refresh_token": "r"}})
                .to_string(),
        )
        .expect("write");
        let store = AuthStore::builder()
            .secrets(MemoryBackend::new())
            .data_dir(data.path())
            .home(Some(home.path().to_owned()))
            .env(|name: &str| (name == "GROQ_API_KEY").then(|| "gsk-test".to_owned()))
            .build()
            .expect("store");
        store.set_api_key("deepseek", "sk-ds").expect("key");
        let now = 1_800_000_000_000;
        store
            .store_login(
                "xai-oauth",
                &OAuthCredentials {
                    access: "x".into(),
                    refresh: "r".into(),
                    expires_ms: now + 2 * 3_600_000 + 5 * 60_000,
                    email: Some("player@example.com".into()),
                    ..OAuthCredentials::default()
                },
            )
            .expect("login");

        let rendered = render_status(&store.statuses(), now);
        let line = |provider: &str| {
            rendered
                .lines()
                .find(|line| line.split_whitespace().next() == Some(provider))
                .unwrap_or_else(|| panic!("no line for {provider} in:\n{rendered}"))
                .to_owned()
        };
        assert!(
            line("xai-oauth").ends_with("moru login (player@example.com, expires in 2h 5m)"),
            "{rendered}"
        );
        assert!(line("anthropic").contains("no key: `moru auth login anthropic` stores one"));
        let codex_line = line("openai-codex");
        assert!(
            codex_line.contains("Codex CLI login (player@example.com, expires in"),
            "{rendered}"
        );
        assert!(codex_line.contains(&format!(".codex{}auth.json", std::path::MAIN_SEPARATOR)));
        assert!(line("deepseek").ends_with("API key in the keychain"));
        assert!(line("groq").ends_with("environment variable GROQ_API_KEY"));
        assert!(line("google").contains("no key: `moru auth login google` stores one"));
        assert!(
            line("antigravity-cli").contains("sign in with `agy`"),
            "{rendered}"
        );

        // A stored key behind an environment variable is listed as a fallback.
        store.set_api_key("groq", "gsk-stored").expect("key");
        let rendered = render_status(&[store.status("groq")], now);
        assert_eq!(
            rendered,
            "groq      environment variable GROQ_API_KEY\n            also: API key in the keychain\n"
        );
    }

    fn base64_url(bytes: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |acc, (i, byte)| {
                acc | (u32::from(*byte) << (16 - 8 * i))
            });
            for i in 0..=chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }
}
